//! Async task completions, HTTP body buffering, WebVTT artifact staging, and danmaku windows.

mod account;
pub(crate) mod content;
mod resolve;

pub(crate) use content::{WindowContentState, is_cheese_subject};

use crate::{
    ActiveHttp, BilibiliPlugin, HttpFlow, PendingWbiBrowse, WindowState, auth::WbiKeys, catalog,
    danmaku, ui,
};
use iris_plugin_sdk::{
    api::{
        SourceErrorKind,
        v2::{
            ErrorCode, HostCommand, Id, LogLevel,
            task::Task,
            task_result::{
                ArtifactResult, ArtifactWriterResult, HttpResult, ReadResult, StoreWrite,
            },
        },
    },
    client::{Host, completed},
    error_message,
    serde_json::{self, Value},
    source::source_error,
};
use std::collections::BTreeMap;

const MAX_HTTP_BODY: usize = 8 * 1024 * 1024;
const MAX_EMPTY_BROWSE_HOPS: u8 = 4;

/// Fail-closed reaper closing any acknowledged host handle (`HttpHandle`, `Blob`,
/// `ArtifactWriter`, or `Artifact`) inside an untracked/orphaned `HostEvent::Completed` payload.
pub(crate) fn reap_orphan_completion_handles(result: &Value, host: &mut impl Host) {
    if let Ok(
        HttpResult::Response { stream_handle, .. } | HttpResult::Upload { stream_handle, .. },
    ) = completed::<HttpResult>(result.clone())
    {
        host.close(stream_handle);
    } else if let Ok(read) = completed::<ReadResult>(result.clone()) {
        host.close(read.blob);
    } else if let Ok(opened) = completed::<ArtifactWriterResult>(result.clone()) {
        host.close(opened.artifact_writer);
    } else if let Ok(done) = completed::<ArtifactResult>(result.clone()) {
        host.close(done.artifact);
    }
}

impl BilibiliPlugin {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_browse(
        &self,
        state: &mut WindowState,
        reply: Id,
        source_id: String,
        folder_id: Option<String>,
        cursor: Option<String>,
        query: Option<String>,
        filters: BTreeMap<String, String>,
        retried_wbi: bool,
        empty_hops: u8,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        if let Some(cursor) = cursor.as_deref().filter(|c| c.starts_with("local:")) {
            let target = catalog::PageTarget {
                account_epoch: self.account_epoch,
                source: source_id,
                folder: folder_id,
                query,
                filters,
            };
            let result = state
                .browse_page
                .as_mut()
                .filter(|cache| {
                    (!cache.requires_auth() || self.session.is_authenticated())
                        && cache.matches(&target, cursor)
                })
                .ok_or_else(|| "目录分页已失效，请刷新目录".to_owned())
                .and_then(catalog::PageCache::next);
            if state
                .browse_page
                .as_ref()
                .is_some_and(|cache| !cache.has_more())
            {
                state.browse_page = None;
            }
            let request_id = reply;
            return match result {
                Ok(page) => vec![HostCommand::ProvideSourcePage {
                    request_id,
                    page: Box::new(page),
                }],
                Err(message) => vec![source_error(
                    request_id,
                    message,
                    SourceErrorKind::Network,
                    None,
                )],
            };
        }
        state.browse_page = None;
        let plan = match catalog::plan_browse(
            &source_id,
            folder_id.as_deref(),
            cursor.as_deref(),
            query.as_deref(),
            &filters,
            &self.session,
            &self.wbi,
            now_secs,
        ) {
            Ok(p) => p,
            Err(message) => {
                let mut cmds = Vec::new();
                if now_secs == 0 && self.wbi.mixin().is_some() {
                    cmds.push(HostCommand::Log {
                        level: LogLevel::Error,
                        message: "bilibili: system wall clock unavailable (now_ms == 0); refusing to WBI-sign browse request".into(),
                    });
                }
                cmds.extend(self.browse_failed(reply, message));
                return cmds;
            }
        };
        if plan.needs_wbi || (plan.needs_mid && (!retried_wbi || source_id == "favorites")) {
            if plan.needs_wbi && now_secs == 0 {
                return vec![
                    HostCommand::Log {
                        level: LogLevel::Error,
                        message: "bilibili: system wall clock unavailable (now_ms == 0); refusing to WBI-sign browse request".into(),
                    },
                ]
                .into_iter()
                .chain(self.browse_failed(
                    reply,
                    "系统时钟不可用，无法生成 B站 WBI 签名".into(),
                ))
                .collect();
            }
            if retried_wbi {
                let message = if plan.needs_mid {
                    "未能获取哔哩哔哩账号 UID，请检查 SESSDATA 是否有效或重新登录"
                } else {
                    "获取 B站 WBI 签名密钥失败，请稍后重试"
                };
                return self.browse_failed(reply, message.into());
            }
            if let Err(e) = self.ensure_nav_in_flight(state, host) {
                return self.browse_failed(
                    reply,
                    format!("刷新 B站账号/WBI 状态失败：{}", error_message(e)),
                );
            }
            if state.pending_wbi_browse.len() < 8 {
                state.pending_wbi_browse.push(PendingWbiBrowse {
                    reply,
                    source_id,
                    folder_id,
                    cursor,
                    query,
                    filters,
                    retried_wbi: true,
                    empty_hops,
                });
                return Vec::new();
            }
            return self.browse_failed(reply, "待重试的 B站 目录请求过多，请稍后重试".into());
        }
        let used_mixin = self.wbi.mixin();
        if let Err(e) = self.start_http(
            state,
            "GET",
            plan.url,
            true,
            Some(reply),
            HttpFlow::Browse {
                account_epoch: self.account_epoch,
                reply,
                source_id,
                kind: plan.kind,
                retried_wbi,
                used_mixin,
                query,
                folder_id,
                cursor,
                filters,
                empty_hops,
            },
            host,
        ) {
            return self.browse_failed(reply, format!("无法发起目录请求：{}", error_message(e)));
        }
        Vec::new()
    }

    /// Answers a failed browse with a `SourceError` for the host.
    pub(crate) fn browse_failed(&self, reply: Id, message: String) -> Vec<HostCommand> {
        let kind = if message.contains("登录") || message.contains("SESSDATA") {
            SourceErrorKind::Auth
        } else {
            SourceErrorKind::Network
        };
        vec![source_error(reply, message, kind, None)]
    }

    pub(crate) fn persist_prefs(&self, host: &mut impl Host) {
        if let Ok(raw) = serde_json::to_string(&self.prefs) {
            let _ = host.submit(&Task::StateWrite {
                key: "prefs".into(),
                value: Some(raw),
            });
        }
    }

    pub(super) fn handle_completed(
        &mut self,
        state: &mut WindowState,
        op: Id,
        result: Value,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if state.logout_secret_op.is_some_and(|(id, _)| id == op) {
            state.logout_secret_op = None;
            return Ok(Vec::new());
        }
        if state.background_secret_ops.remove(&op) {
            if state.background_secret_ops.is_empty() {
                state.background_secret_epoch = None;
            }
            return Ok(Vec::new());
        }
        if state
            .secret_write_op
            .as_ref()
            .is_some_and(|(id, ..)| *id == op)
        {
            let (_, account_epoch, next_session, close_modal) =
                state.secret_write_op.take().unwrap();
            if account_epoch != self.account_epoch {
                return Ok(Vec::new());
            }
            if completed::<StoreWrite>(result).is_ok_and(|w| w.stored) {
                let mut cmds = state.abort_content_jobs_for_account_change(host);
                cmds.extend(self.commit_session(state, next_session, host));
                let nav_pending_mid = self.session.dede_user_id.is_empty()
                    && self.ensure_nav_in_flight(state, host).is_ok();
                if !nav_pending_mid {
                    let _ = self.ensure_nav_in_flight(state, host);
                }
                cmds.extend(self.sync_ui(state));
                cmds.extend(self.settings_refresh(state));
                cmds.extend(self.maybe_sync_sources());
                if close_modal {
                    cmds.push(HostCommand::CloseModal {
                        id: Some("bili.login".into()),
                    });
                }
                for cmd in ui::refresh_all_sources() {
                    if nav_pending_mid
                        && matches!(&cmd, HostCommand::RefreshSource { source_id } if matches!(source_id.as_str(), "favorites" | "bangumi"))
                    {
                        continue;
                    }
                    cmds.push(cmd);
                }
                cmds.push(ui::toast("哔哩哔哩登录成功"));
                return Ok(cmds);
            }
            return Ok(vec![ui::toast("系统凭据存储未能写入，请稍后重试")]);
        }

        if let Some(sub_job) = state.sub_jobs.remove(&op) {
            return Ok(self.handle_sub_artifact_completed(state, sub_job, result, host));
        }

        let Some(mut job) = state.http_jobs.remove(&op) else {
            reap_orphan_completion_handles(&result, host);
            return Ok(Vec::new());
        };
        if job.stream.is_none() {
            match completed::<HttpResult>(result) {
                Ok(HttpResult::Response {
                    stream_handle,
                    status,
                    url,
                    headers,
                    ..
                }) => {
                    job.status = status;
                    job.final_url = url;
                    job.headers = headers;
                    if matches!(job.flow, HttpFlow::ShortRedirect { .. }) {
                        host.close(stream_handle);
                        return Ok(self.finish_http(state, job, host, now_secs));
                    }
                    match host.submit(&Task::HttpRead {
                        handle: stream_handle,
                        len: 256 * 1024,
                    }) {
                        Ok(read_op) => {
                            job.op = read_op;
                            job.stream = Some(stream_handle);
                            state.http_jobs.insert(read_op, job);
                            return Ok(Vec::new());
                        }
                        Err(e) => {
                            host.close(stream_handle);
                            if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                                self.pump_next_subtitle(state, host);
                            }
                            return Ok(self.fail_http_flow(state, job.flow, e, host));
                        }
                    }
                }
                Ok(HttpResult::Upload { stream_handle, .. }) => {
                    host.close(stream_handle);
                    if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                        self.pump_next_subtitle(state, host);
                    }
                    return Ok(self.fail_http_flow(state, job.flow, ErrorCode::BadState, host));
                }
                Err(e) => {
                    if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                        self.pump_next_subtitle(state, host);
                    }
                    return Ok(self.fail_http_flow(state, job.flow, e, host));
                }
            }
        }

        match completed::<ReadResult>(result) {
            Ok(read) => {
                let chunk = host.take_blob(read.blob)?;
                if job.body.len() + chunk.len() > MAX_HTTP_BODY {
                    if let Some(s) = job.stream.take() {
                        host.close(s);
                    }
                    if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                        self.pump_next_subtitle(state, host);
                    }
                    return Ok(self.fail_http_flow(
                        state,
                        job.flow,
                        ErrorCode::QuotaExceeded,
                        host,
                    ));
                }
                job.body.extend_from_slice(&chunk);
                if read.eof {
                    if let Some(s) = job.stream.take() {
                        host.close(s);
                    }
                    return Ok(self.finish_http(state, job, host, now_secs));
                }
                let handle = job.stream.unwrap();
                match host.submit(&Task::HttpRead {
                    handle,
                    len: 256 * 1024,
                }) {
                    Ok(read_op) => {
                        job.op = read_op;
                        state.http_jobs.insert(read_op, job);
                        Ok(Vec::new())
                    }
                    Err(e) => {
                        host.close(handle);
                        if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                            self.pump_next_subtitle(state, host);
                        }
                        Ok(self.fail_http_flow(state, job.flow, e, host))
                    }
                }
            }
            Err(e) => {
                if let Some(s) = job.stream.take() {
                    host.close(s);
                }
                if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                    self.pump_next_subtitle(state, host);
                }
                Ok(self.fail_http_flow(state, job.flow, e, host))
            }
        }
    }

    pub(crate) fn fail_http_flow(
        &self,
        state: &mut WindowState,
        flow: HttpFlow,
        code: ErrorCode,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        let denied_hint = "（请在设置 → 插件中确认已授予哔哩哔哩网络访问权限）";
        match flow {
            HttpFlow::HighEnergy { media, cid } => state.finish_heat(media, cid, None),
            HttpFlow::Nav { .. } => {
                let message = format!("刷新 B站 WBI 签名密钥失败 ({})", error_message(code));
                let mut cmds = Vec::new();
                for item in std::mem::take(&mut state.pending_wbi_browse) {
                    cmds.extend(self.browse_failed(item.reply, message.clone()));
                }
                cmds.extend(
                    std::mem::take(&mut state.pending_wbi_playurl)
                        .into_iter()
                        .map(|item| {
                            source_error(
                                item.request_id,
                                message.clone(),
                                SourceErrorKind::Network,
                                None,
                            )
                        }),
                );
                if let Some(pending) = state.content.pending_wbi_read.take() {
                    cmds.push(HostCommand::CollectionError {
                        mount_id: pending.request.mount_id,
                        request_id: pending.request.request_id,
                        retryable: true,
                    });
                }
                cmds
            }
            HttpFlow::Browse { reply, .. } => {
                let message = if code == ErrorCode::Denied {
                    format!(
                        "哔哩哔哩网络请求被拒绝：{}{denied_hint}",
                        error_message(code)
                    )
                } else {
                    format!("哔哩哔哩网络请求失败 ({})", error_message(code))
                };
                self.browse_failed(reply, message)
            }
            HttpFlow::BrowseFavCollected {
                account_epoch,
                reply,
                source_id,
                query,
                folder_id,
                cursor,
                filters,
                requires_auth,
                mut base_page,
                ..
            } => {
                if account_epoch != self.account_epoch {
                    return self.browse_failed(reply, "账号状态已变更，请刷新目录重试".into());
                }
                catalog::merge_favorites_root_page(&mut base_page, query.as_deref(), None);
                self.deliver_browse_page(
                    state,
                    reply,
                    source_id,
                    folder_id,
                    cursor,
                    query,
                    filters,
                    requires_auth,
                    *base_page,
                )
            }
            HttpFlow::ResolveParallelPlay { request_id, .. } => {
                if let Some(pr) = state.parallel_resolves.get_mut(&request_id) {
                    pr.play_in_flight = false;
                    if pr.meta.is_some() {
                        state.parallel_resolves.remove(&request_id);
                        return vec![source_error(
                            request_id,
                            if code == ErrorCode::Denied {
                                format!(
                                    "哔哩哔哩网络请求被拒绝：{}{denied_hint}",
                                    error_message(code)
                                )
                            } else {
                                format!("哔哩哔哩网络请求失败 ({})", error_message(code))
                            },
                            SourceErrorKind::Network,
                            None,
                        )];
                    }
                }
                Vec::new()
            }
            HttpFlow::ShortRedirect { request_id, .. }
            | HttpFlow::ResolveView { request_id, .. }
            | HttpFlow::ResolveSeason { request_id, .. }
            | HttpFlow::ResolveCheeseSeason { request_id, .. }
            | HttpFlow::ResolveCheesePlay { request_id, .. }
            | HttpFlow::ResolveSeasonArchives { request_id, .. }
            | HttpFlow::ResolveCollectionList { request_id, .. }
            | HttpFlow::ResolveVodPlay { request_id, .. }
            | HttpFlow::ResolveLivePlay { request_id, .. } => {
                state.parallel_resolves.remove(&request_id);
                state.cancel_request_http_jobs(request_id, host);
                vec![source_error(
                    request_id,
                    if code == ErrorCode::Denied {
                        format!(
                            "哔哩哔哩网络请求被拒绝：{}{denied_hint}",
                            error_message(code)
                        )
                    } else {
                        format!("哔哩哔哩网络请求失败 ({})", error_message(code))
                    },
                    SourceErrorKind::Network,
                    None,
                )]
            }
            HttpFlow::InspectDirectory { .. } => {
                vec![ui::toast(format!(
                    "查询条目所属目录失败：{}",
                    error_message(code)
                ))]
            }
            HttpFlow::QrGenerate { .. } | HttpFlow::QrPoll { manual: true, .. } => {
                vec![ui::toast(if code == ErrorCode::Denied {
                    format!("通行证请求失败：{}{denied_hint}", error_message(code))
                } else {
                    format!("通行证请求失败：{}", error_message(code))
                })]
            }
            flow if flow.is_content_flow() => self.fail_content_http_flow(state, flow, code, None),
            _ => Vec::new(),
        }
    }

    fn finish_http(
        &mut self,
        state: &mut WindowState,
        job: ActiveHttp,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        if matches!(job.flow, HttpFlow::BrowseFavCollected { .. }) && job.status >= 400 {
            return self.fail_http_flow(state, job.flow, ErrorCode::BadState, host);
        }
        if !matches!(job.flow, HttpFlow::ShortRedirect { .. }) {
            let decoded = match danmaku::decode_http_body(&job.headers, &job.body, MAX_HTTP_BODY) {
                Ok(bytes) => bytes,
                Err(_) => {
                    if matches!(job.flow, HttpFlow::SubtitleBcc { .. }) {
                        self.pump_next_subtitle(state, host);
                    }
                    return self.fail_http_flow(state, job.flow, ErrorCode::Unsupported, host);
                }
            };
            return self.finish_decoded_http(
                state,
                job.flow,
                job.status,
                job.headers,
                decoded,
                host,
                now_secs,
            );
        }
        let HttpFlow::ShortRedirect {
            request_id,
            source_id,
            variant,
        } = job.flow
        else {
            return Vec::new();
        };
        let loc = job
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("location"))
            .map(|(_, v)| v.clone())
            .unwrap_or(job.final_url);
        if loc.contains("b23.tv") {
            vec![source_error(
                request_id,
                "短链接未跳转到有效的 bilibili 地址",
                SourceErrorKind::NotFound,
                None,
            )]
        } else {
            self.begin_resolve_target(state, request_id, &source_id, &loc, variant, host, now_secs)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_decoded_http(
        &mut self,
        state: &mut WindowState,
        flow: HttpFlow,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        match flow {
            HttpFlow::HighEnergy { media, cid } => {
                let samples = (status == 200)
                    .then(|| crate::heat::native(&body))
                    .flatten();
                state.finish_heat(media, cid, samples)
            }
            HttpFlow::DanmakuXml { media, cid } => {
                if state.active_media != Some(media) || state.active_cid != Some(cid) {
                    return Vec::new();
                }
                let Ok(xml) = std::str::from_utf8(&body) else {
                    return Vec::new();
                };
                state.danmaku = danmaku::parse_danmaku_xml(xml);
                state.danmaku_schedule = None;
                let mut cmds = self.push_danmaku_window(state, host);
                cmds.extend(state.update_activity());
                cmds.extend(self.sync_ui(state));
                cmds
            }
            HttpFlow::SubtitleBcc { media, sub } => {
                self.stage_subtitle_bcc(state, media, sub, &body, host);
                Vec::new()
            }
            other => {
                let Ok(json) = serde_json::from_slice::<Value>(&body) else {
                    if other.is_content_flow() {
                        return self.fail_content_http_flow(
                            state,
                            other,
                            ErrorCode::InvalidArgument,
                            Some(status),
                        );
                    }
                    return self.fail_http_flow(state, other, ErrorCode::InvalidArgument, host);
                };
                self.finish_json_flow(state, other, status, &json, &headers, host, now_secs)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_browse_page(
        &self,
        state: &mut WindowState,
        reply: Id,
        source_id: String,
        folder_id: Option<String>,
        cursor: Option<String>,
        query: Option<String>,
        filters: BTreeMap<String, String>,
        requires_auth: bool,
        mut page: iris_plugin_sdk::api::v2::source::SourcePage,
    ) -> Vec<HostCommand> {
        // Authentication and root pages must echo the same view identity.
        page.folder_id = folder_id.clone();
        let request_id = reply;
        catalog::dedup_browse_page(
            &mut state.browse_seen,
            &mut state.browse_cursors,
            &source_id,
            folder_id.as_deref(),
            query.as_deref(),
            &filters,
            cursor.as_deref(),
            &mut page,
        );
        let target = catalog::PageTarget {
            account_epoch: self.account_epoch,
            source: source_id,
            folder: folder_id,
            query,
            filters,
        };
        let mut cache = catalog::PageCache::new(target, request_id, requires_auth, page);
        match cache.next() {
            Ok(page) => {
                state.browse_page = cache.has_more().then_some(cache);
                vec![HostCommand::ProvideSourcePage {
                    request_id,
                    page: Box::new(page),
                }]
            }
            Err(message) => vec![source_error(
                request_id,
                message,
                SourceErrorKind::Network,
                None,
            )],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_json_flow(
        &mut self,
        state: &mut WindowState,
        flow: HttpFlow,
        status: u16,
        json: &Value,
        headers: &[(String, String)],
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        match flow {
            flow @ (HttpFlow::Nav { .. }
            | HttpFlow::QrGenerate { .. }
            | HttpFlow::QrPoll { .. }) => {
                self.finish_account_json_flow(state, flow, json, headers, host, now_secs)
            }
            HttpFlow::Browse {
                account_epoch,
                reply,
                source_id,
                kind,
                retried_wbi,
                used_mixin,
                query,
                folder_id,
                cursor,
                filters,
                empty_hops,
            } => {
                if account_epoch != self.account_epoch {
                    return self.browse_failed(reply, "账号状态已变更，请刷新目录重试".into());
                }
                if json.get("code").and_then(Value::as_i64) == Some(-403) && !retried_wbi {
                    let current_mixin = self.wbi.mixin();
                    if current_mixin.is_some() && current_mixin != used_mixin {
                        return self.begin_browse(
                            state, reply, source_id, folder_id, cursor, query, filters, true,
                            empty_hops, host, now_secs,
                        );
                    }
                    self.wbi = WbiKeys::default();
                    if let Err(e) = self.ensure_nav_in_flight(state, host) {
                        return self.browse_failed(
                            reply,
                            format!("刷新 B站 WBI 签名密钥失败：{}", error_message(e)),
                        );
                    }
                    if state.pending_wbi_browse.len() < 8 {
                        state.pending_wbi_browse.push(PendingWbiBrowse {
                            reply,
                            source_id,
                            folder_id,
                            cursor,
                            query,
                            filters,
                            retried_wbi: true,
                            empty_hops,
                        });
                        return Vec::new();
                    }
                    return self
                        .browse_failed(reply, "待重试的 B站 目录请求过多，请稍后重试".into());
                }
                let requires_auth = kind.requires_auth();
                let hints = catalog::extract_browse_hints(&kind, json);
                for (bvid, cid) in hints.cids {
                    self.cache_bvid_cid(&bvid, cid);
                }
                if !hints.history.is_empty() {
                    for h in hints.history {
                        self.cloud_progress.insert(
                            h.key,
                            (h.cid, h.position_secs, h.duration_secs, h.view_at_secs),
                        );
                    }
                }
                let mut page = match catalog::parse_browse_response(
                    &source_id,
                    &kind,
                    json,
                    self.session.is_authenticated(),
                ) {
                    Ok(page) => page,
                    Err(message) => return self.browse_failed(reply, message),
                };
                if page.authenticated
                    && matches!(&kind, catalog::BrowseKind::FavFolders { tab: None, .. })
                    && cursor.is_none()
                {
                    let collected_url = catalog::fav_collected_url(&self.session.dede_user_id, 1);
                    if self
                        .start_http(
                            state,
                            "GET",
                            collected_url,
                            true,
                            Some(reply),
                            HttpFlow::BrowseFavCollected {
                                account_epoch,
                                reply,
                                source_id: source_id.clone(),
                                retried_wbi,
                                query: query.clone(),
                                folder_id: folder_id.clone(),
                                cursor: cursor.clone(),
                                filters: filters.clone(),
                                empty_hops,
                                requires_auth,
                                base_page: Box::new(page.clone()),
                            },
                            host,
                        )
                        .is_ok()
                    {
                        return Vec::new();
                    }
                    catalog::merge_favorites_root_page(&mut page, query.as_deref(), None);
                    return self.deliver_browse_page(
                        state,
                        reply,
                        source_id,
                        folder_id,
                        cursor,
                        query,
                        filters,
                        requires_auth,
                        page,
                    );
                }
                // Authentication and root pages must echo the same view identity.
                page.folder_id = folder_id.clone();
                catalog::dedup_browse_page(
                    &mut state.browse_seen,
                    &mut state.browse_cursors,
                    &source_id,
                    folder_id.as_deref(),
                    query.as_deref(),
                    &filters,
                    cursor.as_deref(),
                    &mut page,
                );
                if page.entries.is_empty()
                    && let Some(next_cursor) = page.next_page.clone()
                {
                    if empty_hops < MAX_EMPTY_BROWSE_HOPS {
                        return self.begin_browse(
                            state,
                            reply,
                            source_id,
                            folder_id,
                            Some(next_cursor),
                            query,
                            filters,
                            retried_wbi,
                            empty_hops + 1,
                            host,
                            now_secs,
                        );
                    }
                    page.next_page = None;
                }
                let request_id = reply;
                let target = catalog::PageTarget {
                    account_epoch: self.account_epoch,
                    source: source_id,
                    folder: folder_id,
                    query,
                    filters,
                };
                let mut cache = catalog::PageCache::new(target, request_id, requires_auth, page);
                match cache.next() {
                    Ok(page) => {
                        state.browse_page = cache.has_more().then_some(cache);
                        vec![HostCommand::ProvideSourcePage {
                            request_id,
                            page: Box::new(page),
                        }]
                    }
                    Err(message) => vec![source_error(
                        request_id,
                        message,
                        SourceErrorKind::Network,
                        None,
                    )],
                }
            }
            HttpFlow::BrowseFavCollected {
                account_epoch,
                reply,
                source_id,
                query,
                folder_id,
                cursor,
                filters,
                requires_auth,
                mut base_page,
                ..
            } => {
                if account_epoch != self.account_epoch {
                    return self.browse_failed(reply, "账号状态已变更，请刷新目录重试".into());
                }
                catalog::merge_favorites_root_page(&mut base_page, query.as_deref(), Some(json));
                self.deliver_browse_page(
                    state,
                    reply,
                    source_id,
                    folder_id,
                    cursor,
                    query,
                    filters,
                    requires_auth,
                    *base_page,
                )
            }
            flow @ (HttpFlow::ResolveView { .. }
            | HttpFlow::ResolveSeason { .. }
            | HttpFlow::ResolveCheeseSeason { .. }
            | HttpFlow::ResolveCheesePlay { .. }
            | HttpFlow::ResolveSeasonArchives { .. }
            | HttpFlow::ResolveCollectionList { .. }
            | HttpFlow::InspectDirectory { .. }
            | HttpFlow::ResolveVodPlay { .. }
            | HttpFlow::ResolveParallelPlay { .. }
            | HttpFlow::ResolveLivePlay { .. }) => {
                self.finish_resolve_json_flow(state, flow, json, host, now_secs)
            }
            HttpFlow::PlayerV2 {
                media,
                cid,
                retried_wbi,
                used_mixin,
            } => {
                if state.active_media != Some(media) || state.active_cid != Some(cid) {
                    return Vec::new();
                }
                if json.get("code").and_then(Value::as_i64) == Some(-403) && !retried_wbi {
                    let current_mixin = self.wbi.mixin();
                    if current_mixin.is_some() && current_mixin != used_mixin {
                        let (bvid, aid) = (state.active_bvid.clone(), state.active_aid);
                        return self.request_player_v2(
                            state, media, &bvid, aid, cid, true, host, now_secs,
                        );
                    }
                    self.wbi = WbiKeys::default();
                    state.needs_wbi_player_v2 = true;
                    let _ = self.ensure_nav_in_flight(state, host);
                    return Vec::new();
                }
                let (chapters, subtitles) = danmaku::parse_player_v2_info(json);
                if !subtitles.is_empty() {
                    state.needs_wbi_player_v2 = false;
                }
                state.pending_subtitles = subtitles
                    .into_iter()
                    .take(4)
                    .map(|sub| (media, sub))
                    .collect();
                self.pump_next_subtitle(state, host);
                if !chapters.is_empty() {
                    state.timeline.chapters = chapters;
                    state.timeline_commands()
                } else {
                    Vec::new()
                }
            }
            flow if flow.is_content_flow() => {
                self.finish_content_json_flow(state, flow, status, json, host, now_secs)
            }
            _ => Vec::new(),
        }
    }
}
