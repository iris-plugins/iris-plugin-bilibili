//! Playback target resolution flows across UGC view, Multi-Section/Multi-P Collections,
//! UP Series, Medialists, Favorites, Watchlater, UP Space, PGC Bangumi (+ Extra Sections),
//! B站课堂 Cheese (PUGV `season/v2` + `playurl`), WBI `playurl`, Live, and directory inspection.

use crate::{
    BilibiliPlugin, CollectionDirTemplate, HttpFlow, InspectDirectoryKind, PendingWbiPlayurl,
    WindowState,
    auth::WbiKeys,
    cheese, library,
    playback::{self, VideoMeta},
    route::FolderRoute,
    ui,
    wbi::{self, PlayHint},
};
use iris_plugin_sdk::{
    api::{
        SourceErrorKind,
        v2::{HostCommand, Id, LogLevel, source::PlaylistEntry},
    },
    client::Host,
    error_message,
    serde_json::Value,
    source::source_error,
};

impl BilibiliPlugin {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_resolve_pgc_season(
        &self,
        state: &mut WindowState,
        request_id: Id,
        source_id: &str,
        requested_entry_id: String,
        season_id: Option<u64>,
        target_ep: Option<u64>,
        target_section: Option<u64>,
        variant: Option<String>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let cached = target_ep
            .and_then(|ep| self.lookup_season_by_ep(ep))
            .or_else(|| season_id.and_then(|sid| self.lookup_season_by_id(sid)));
        if let Some(cached_json) = cached
            && let Ok(meta) = playback::parse_pgc_season_with_section(
                &cached_json,
                target_ep,
                target_section,
                source_id,
            )
        {
            return self.request_vod_playurl(
                state,
                request_id,
                requested_entry_id,
                meta,
                variant,
                false,
                host,
                now_secs,
            );
        }
        let url = if let Some(ep_id) = target_ep {
            format!("https://api.bilibili.com/pgc/view/web/season?ep_id={ep_id}")
        } else if let Some(sid) = season_id {
            format!("https://api.bilibili.com/pgc/view/web/season?season_id={sid}")
        } else {
            return vec![source_error(
                request_id,
                "缺少番剧 season_id 或 ep_id",
                SourceErrorKind::NotFound,
                None,
            )];
        };
        if let Err(e) = self.start_http(
            state,
            "GET",
            url,
            true,
            Some(request_id),
            HttpFlow::ResolveSeason {
                request_id,
                source_id: source_id.into(),
                requested_entry_id,
                target_ep,
                target_section,
                variant,
            },
            host,
        ) {
            vec![source_error(
                request_id,
                format!("无法提交解析任务：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )]
        } else {
            Vec::new()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_resolve_cheese(
        &self,
        state: &mut WindowState,
        request_id: Id,
        source_id: &str,
        requested_entry_id: String,
        season_id: Option<u64>,
        target_ep: Option<u64>,
        target_section: Option<u64>,
        variant: Option<String>,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        let cached = target_ep
            .and_then(|ep| self.lookup_cheese_by_ep(ep))
            .or_else(|| season_id.and_then(|sid| self.lookup_cheese_by_season(sid)));
        if let Some(cached_json) = cached
            && let Ok(outline) = cheese::parse_cheese_season_outline(&cached_json)
        {
            return match cheese::select_cheese_episode_meta(
                &outline,
                target_ep,
                target_section,
                source_id,
            ) {
                Ok((mut meta, ep)) => {
                    if target_section.is_some() {
                        meta.directory_folder_id = Some(requested_entry_id.clone());
                    }
                    self.request_cheese_playurl(
                        state,
                        request_id,
                        requested_entry_id,
                        meta,
                        ep.ep_id,
                        variant,
                        host,
                    )
                }
                Err(err) => vec![source_error(request_id, err.message, err.kind, None)],
            };
        }

        let url = if let Some(ep_id) = target_ep {
            cheese::cheese_season_v2_url_by_ep(ep_id)
        } else if let Some(sid) = season_id {
            cheese::cheese_season_v2_url_by_season(sid)
        } else {
            return vec![source_error(
                request_id,
                "缺少 B站课堂 season_id 或 ep_id",
                SourceErrorKind::NotFound,
                None,
            )];
        };
        if let Err(e) = self.start_http(
            state,
            "GET",
            url,
            true,
            Some(request_id),
            HttpFlow::ResolveCheeseSeason {
                request_id,
                source_id: source_id.into(),
                requested_entry_id,
                season_id,
                target_ep,
                target_section,
                variant,
            },
            host,
        ) {
            vec![source_error(
                request_id,
                format!("无法请求 B站课堂课程详情：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )]
        } else {
            Vec::new()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request_cheese_playurl(
        &self,
        state: &mut WindowState,
        request_id: Id,
        requested_entry_id: String,
        meta: VideoMeta,
        ep_id: u64,
        variant: Option<String>,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        let url = cheese::cheese_playurl_url(meta.aid, meta.cid, ep_id, self.prefs.preferred_qn);
        if let Err(e) = self.start_http(
            state,
            "GET",
            url,
            true,
            Some(request_id),
            HttpFlow::ResolveCheesePlay {
                request_id,
                requested_entry_id,
                ep_id,
                meta: Box::new(meta),
                variant,
            },
            host,
        ) {
            vec![source_error(
                request_id,
                format!("无法请求 B站课堂播放流：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )]
        } else {
            Vec::new()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_resolve_ugc_season(
        &self,
        state: &mut WindowState,
        request_id: Id,
        source_id: &str,
        requested_entry_id: String,
        mid: u64,
        season_id: u64,
        bvid_hint: Option<String>,
        target_section: Option<u64>,
        hint: PlayHint,
        variant: Option<String>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let view_bvid = hint.bvid.clone().or(bvid_hint);
        let prefer_season_start = hint.is_empty() && target_section.is_none();
        if let Some(bvid) = view_bvid {
            return self.dispatch_view_for_collection(
                state,
                request_id,
                source_id,
                requested_entry_id,
                &bvid,
                hint.page.unwrap_or(1),
                target_section,
                hint,
                prefer_season_start,
                None,
                None,
                variant,
                host,
                now_secs,
            );
        }
        if let Some(oid) = hint.oid {
            let res = self.start_http(
                state,
                "GET",
                format!("https://api.bilibili.com/x/web-interface/view?aid={oid}"),
                true,
                Some(request_id),
                HttpFlow::ResolveView {
                    request_id,
                    source_id: source_id.into(),
                    requested_entry_id,
                    cid: None,
                    page: hint.page.unwrap_or(1),
                    target_section,
                    hint,
                    prefer_season_start: false,
                    playlist_override: None,
                    directory_override: None,
                    variant,
                },
                host,
            );
            return match res {
                Ok(()) => Vec::new(),
                Err(e) => vec![source_error(
                    request_id,
                    format!("无法提交合集稿件解析任务：{}", error_message(e)),
                    SourceErrorKind::Network,
                    None,
                )],
            };
        }
        let url = format!(
            "https://api.bilibili.com/x/polymer/web-space/seasons_archives_list?mid={mid}&season_id={season_id}&sort_reverse=false&page_num=1&page_size=30"
        );
        match self.start_http(
            state,
            "GET",
            url,
            true,
            Some(request_id),
            HttpFlow::ResolveSeasonArchives {
                request_id,
                source_id: source_id.into(),
                requested_entry_id,
                target_section,
                hint,
                variant,
            },
            host,
        ) {
            Ok(()) => Vec::new(),
            Err(e) => vec![source_error(
                request_id,
                format!("无法读取合集目录：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_resolve_collection_list(
        &self,
        state: &mut WindowState,
        request_id: Id,
        source_id: &str,
        requested_entry_id: String,
        url: String,
        directory_template: CollectionDirTemplate,
        hint: PlayHint,
        variant: Option<String>,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        match self.start_http(
            state,
            "GET",
            url,
            true,
            Some(request_id),
            HttpFlow::ResolveCollectionList {
                request_id,
                source_id: source_id.into(),
                requested_entry_id,
                directory_template,
                hint,
                variant,
            },
            host,
        ) {
            Ok(()) => Vec::new(),
            Err(e) => vec![source_error(
                request_id,
                format!("无法读取播单/系列内容：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_view_for_collection(
        &self,
        state: &mut WindowState,
        request_id: Id,
        source_id: &str,
        requested_entry_id: String,
        bvid: &str,
        page: usize,
        target_section: Option<u64>,
        hint: PlayHint,
        prefer_season_start: bool,
        playlist_override: Option<Vec<PlaylistEntry>>,
        directory_override: Option<String>,
        variant: Option<String>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        if let Some(cached) = self.lookup_view_json(bvid)
            && let Ok(meta) = playback::parse_ugc_view_with_options(
                &cached,
                None,
                page,
                target_section,
                &hint,
                prefer_season_start,
                playlist_override.as_deref(),
                directory_override.as_deref(),
                source_id,
            )
        {
            return self.request_vod_playurl(
                state,
                request_id,
                requested_entry_id,
                meta,
                variant,
                false,
                host,
                now_secs,
            );
        }
        let res = self.start_http(
            state,
            "GET",
            format!(
                "https://api.bilibili.com/x/web-interface/view?bvid={}",
                wbi::encode_query_component(bvid)
            ),
            true,
            Some(request_id),
            HttpFlow::ResolveView {
                request_id,
                source_id: source_id.into(),
                requested_entry_id,
                cid: None,
                page,
                target_section,
                hint,
                prefer_season_start,
                playlist_override,
                directory_override,
                variant,
            },
            host,
        );
        match res {
            Ok(()) => Vec::new(),
            Err(e) => vec![source_error(
                request_id,
                format!("无法提交稿件解析任务：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )],
        }
    }

    pub(super) fn finish_resolve_json_flow(
        &mut self,
        state: &mut WindowState,
        flow: HttpFlow,
        json: &Value,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        match flow {
            HttpFlow::ResolveView {
                request_id,
                source_id,
                requested_entry_id,
                cid,
                page,
                target_section,
                hint,
                prefer_season_start,
                playlist_override,
                directory_override,
                variant,
            } => match playback::parse_ugc_view_with_options(
                json,
                cid,
                page,
                target_section,
                &hint,
                prefer_season_start,
                playlist_override.as_deref(),
                directory_override.as_deref(),
                &source_id,
            ) {
                Ok(meta) => {
                    self.cache_bvid_cid(&meta.bvid, meta.cid);
                    if let Some(view_bv) = json
                        .pointer("/data/bvid")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        self.cache_view_json(view_bv, json.clone());
                    } else {
                        self.cache_view_json(&meta.bvid, json.clone());
                    }
                    if let Some(pr) = state.parallel_resolves.get_mut(&request_id) {
                        if pr.prefetched_cid == meta.cid && !pr.play_needs_wbi_retry {
                            if let Some(play_json) = pr.play_json.take() {
                                state.parallel_resolves.remove(&request_id);
                                return self.finish_vod_media(
                                    state,
                                    request_id,
                                    &requested_entry_id,
                                    &meta,
                                    &play_json,
                                    variant.as_deref(),
                                );
                            }
                            if pr.play_in_flight {
                                pr.meta = Some(meta);
                                return Vec::new();
                            }
                        }
                        state.parallel_resolves.remove(&request_id);
                        state.cancel_request_http_jobs(request_id, host);
                    }
                    self.request_vod_playurl(
                        state,
                        request_id,
                        requested_entry_id,
                        meta,
                        variant,
                        false,
                        host,
                        now_secs,
                    )
                }
                Err(message) => {
                    state.parallel_resolves.remove(&request_id);
                    state.cancel_request_http_jobs(request_id, host);
                    vec![source_error(
                        request_id,
                        message,
                        SourceErrorKind::Network,
                        None,
                    )]
                }
            },
            HttpFlow::ResolveSeason {
                request_id,
                source_id,
                requested_entry_id,
                target_ep,
                target_section,
                variant,
            } => match playback::parse_pgc_season_with_section(
                json,
                target_ep,
                target_section,
                &source_id,
            ) {
                Ok(meta) => {
                    self.cache_season_json(json.clone());
                    self.request_vod_playurl(
                        state,
                        request_id,
                        requested_entry_id,
                        meta,
                        variant,
                        false,
                        host,
                        now_secs,
                    )
                }
                Err(message) => vec![source_error(
                    request_id,
                    message,
                    SourceErrorKind::Network,
                    None,
                )],
            },
            HttpFlow::ResolveCheeseSeason {
                request_id,
                source_id,
                requested_entry_id,
                target_ep,
                target_section,
                variant,
                ..
            } => {
                let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
                if code == -404 {
                    return vec![source_error(
                        request_id,
                        "未找到该 B站课堂 课程或课程已下架",
                        SourceErrorKind::NotFound,
                        None,
                    )];
                }
                match cheese::parse_cheese_season_outline(json) {
                    Ok(outline) => {
                        self.cache_cheese_json(json.clone());
                        match cheese::select_cheese_episode_meta(
                            &outline,
                            target_ep,
                            target_section,
                            &source_id,
                        ) {
                            Ok((mut meta, ep)) => {
                                if target_section.is_some() {
                                    meta.directory_folder_id = Some(requested_entry_id.clone());
                                }
                                self.request_cheese_playurl(
                                    state,
                                    request_id,
                                    requested_entry_id,
                                    meta,
                                    ep.ep_id,
                                    variant,
                                    host,
                                )
                            }
                            Err(err) => vec![source_error(request_id, err.message, err.kind, None)],
                        }
                    }
                    Err(message) => {
                        let kind = if code == -101 || code == -401 || code == -403 {
                            SourceErrorKind::Auth
                        } else {
                            SourceErrorKind::Network
                        };
                        vec![source_error(request_id, message, kind, None)]
                    }
                }
            }
            HttpFlow::ResolveCheesePlay {
                request_id,
                requested_entry_id,
                meta,
                variant,
                ..
            } => self.finish_cheese_media(
                state,
                request_id,
                &requested_entry_id,
                &meta,
                json,
                variant.as_deref(),
            ),
            HttpFlow::ResolveSeasonArchives {
                request_id,
                source_id,
                requested_entry_id,
                target_section,
                hint,
                variant,
            } => {
                if json.get("code").and_then(Value::as_i64) != Some(0) {
                    let msg = json
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("无法获取合集稿件列表");
                    return vec![source_error(
                        request_id,
                        format!("读取合集失败：{msg}"),
                        SourceErrorKind::Network,
                        None,
                    )];
                }
                let Some(first_bvid) = json
                    .pointer("/data/archives")
                    .and_then(Value::as_array)
                    .and_then(|arr| {
                        arr.iter().find_map(|a| {
                            a.get("bvid")
                                .and_then(Value::as_str)
                                .and_then(wbi::normalize_bvid)
                        })
                    })
                else {
                    return vec![source_error(
                        request_id,
                        "该合集暂无可播放视频",
                        SourceErrorKind::NotFound,
                        None,
                    )];
                };
                let prefer_season_start = hint.is_empty() && target_section.is_none();
                self.dispatch_view_for_collection(
                    state,
                    request_id,
                    &source_id,
                    requested_entry_id,
                    &first_bvid,
                    hint.page.unwrap_or(1),
                    target_section,
                    hint,
                    prefer_season_start,
                    None,
                    None,
                    variant,
                    host,
                    now_secs,
                )
            }
            HttpFlow::ResolveCollectionList {
                request_id,
                source_id,
                requested_entry_id,
                directory_template,
                hint,
                variant,
            } => {
                let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
                if code == -101 || code == -401 {
                    return vec![source_error(
                        request_id,
                        "请先登录哔哩哔哩账号后播放此列表",
                        SourceErrorKind::Auth,
                        None,
                    )];
                }
                let (items, discovered_mid) = match playback::parse_collection_list_items(json) {
                    Ok(res) => res,
                    Err(msg) => {
                        return vec![source_error(
                            request_id,
                            msg,
                            SourceErrorKind::Network,
                            None,
                        )];
                    }
                };
                if items.is_empty() {
                    return vec![source_error(
                        request_id,
                        "该列表中暂无可播放的视频",
                        SourceErrorKind::NotFound,
                        None,
                    )];
                }
                let chosen = if let Some(ref want_bv) = hint.bvid {
                    items.iter().find(|i| &i.bvid == want_bv)
                } else if let Some(want_oid) = hint.oid {
                    items.iter().find(|i| i.aid == want_oid)
                } else {
                    None
                }
                .unwrap_or(&items[0]);
                let chosen_bvid = chosen.bvid.clone();
                let playlist = playback::build_collection_playlist(&items, &source_id);
                let dir_fid = if FolderRoute::decode(&requested_entry_id).is_some() {
                    requested_entry_id.clone()
                } else {
                    directory_template.resolve(discovered_mid)
                };
                self.dispatch_view_for_collection(
                    state,
                    request_id,
                    &source_id,
                    requested_entry_id,
                    &chosen_bvid,
                    hint.page.unwrap_or(1),
                    None,
                    PlayHint::default(),
                    false,
                    Some(playlist),
                    Some(dir_fid),
                    variant,
                    host,
                    now_secs,
                )
            }
            HttpFlow::InspectDirectory {
                source_id,
                parent_folder_id,
                kind,
            } => self.finish_inspect_directory(json, &source_id, parent_folder_id.as_deref(), kind),
            HttpFlow::ResolveParallelPlay {
                request_id,
                cid,
                used_mixin,
            } => {
                let Some(pr) = state.parallel_resolves.get_mut(&request_id) else {
                    return Vec::new();
                };
                pr.play_in_flight = false;
                if pr.prefetched_cid != cid {
                    return Vec::new();
                }
                if json.get("code").and_then(Value::as_i64) == Some(-403) {
                    if let Some(meta) = pr.meta.take() {
                        let requested_entry_id = pr.requested_entry_id.clone();
                        let variant = pr.variant.clone();
                        state.parallel_resolves.remove(&request_id);
                        return self.handle_playurl_wbi_retry(
                            state,
                            request_id,
                            requested_entry_id,
                            meta,
                            variant,
                            used_mixin,
                            host,
                            now_secs,
                        );
                    }
                    pr.play_needs_wbi_retry = true;
                    return Vec::new();
                }
                if let Some(meta) = pr.meta.take() {
                    let requested_entry_id = pr.requested_entry_id.clone();
                    let variant = pr.variant.clone();
                    state.parallel_resolves.remove(&request_id);
                    return self.finish_vod_media(
                        state,
                        request_id,
                        &requested_entry_id,
                        &meta,
                        json,
                        variant.as_deref(),
                    );
                }
                pr.play_json = Some(json.clone());
                Vec::new()
            }
            HttpFlow::ResolveVodPlay {
                request_id,
                requested_entry_id,
                meta,
                variant,
                retried_wbi,
                used_mixin,
            } => {
                if json.get("code").and_then(Value::as_i64) == Some(-403)
                    && meta.ep_id.is_none()
                    && !retried_wbi
                {
                    return self.handle_playurl_wbi_retry(
                        state,
                        request_id,
                        requested_entry_id,
                        *meta,
                        variant,
                        used_mixin,
                        host,
                        now_secs,
                    );
                }
                self.finish_vod_media(
                    state,
                    request_id,
                    &requested_entry_id,
                    &meta,
                    json,
                    variant.as_deref(),
                )
            }
            HttpFlow::ResolveLivePlay {
                request_id,
                room_id,
                source_id,
                variant,
            } => match playback::build_live_media(
                json,
                room_id,
                variant.as_deref(),
                None,
                &source_id,
                &self.session,
            ) {
                Ok(media) => {
                    state.last_resolved_cid = None;
                    state.stash_now_playing(crate::library::NowPlaying::live(room_id));
                    vec![HostCommand::ResolveStream {
                        request_id,
                        media: Box::new(media),
                    }]
                }
                Err(message) => vec![source_error(
                    request_id,
                    message,
                    SourceErrorKind::Network,
                    None,
                )],
            },
            _ => Vec::new(),
        }
    }

    fn finish_inspect_directory(
        &mut self,
        json: &Value,
        source_id: &str,
        parent_folder_id: Option<&str>,
        kind: InspectDirectoryKind,
    ) -> Vec<HostCommand> {
        let resolved_shorthand = match kind {
            InspectDirectoryKind::Ugc => {
                if let Some(bv) = json
                    .pointer("/data/bvid")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.cache_view_json(bv, json.clone());
                }
                playback::directory_folder_from_view(json)
            }
            InspectDirectoryKind::PgcEp => {
                self.cache_season_json(json.clone());
                json.pointer("/result/season_id")
                    .or_else(|| json.pointer("/data/season_id"))
                    .and_then(Value::as_u64)
                    .filter(|&s| s > 0)
                    .map(|sid| format!("ss:{sid}"))
            }
            InspectDirectoryKind::CheeseEp => {
                self.cache_cheese_json(json.clone());
                json.pointer("/data/season_id")
                    .or_else(|| json.pointer("/result/season_id"))
                    .and_then(Value::as_u64)
                    .filter(|&s| s > 0)
                    .map(|sid| format!("cheese:ss:{sid}"))
            }
        };
        let Some(shorthand) = resolved_shorthand else {
            return vec![ui::toast("未找到该条目对应的合集或目录")];
        };
        let target_source = library::preferred_source_for_folder(&shorthand, source_id);
        let final_fid = if target_source == source_id
            && let Some(parent) = parent_folder_id.and_then(FolderRoute::decode)
            && let Some(leaf_route) = FolderRoute::decode(&shorthand)
        {
            parent
                .child(leaf_route.leaf().clone(), leaf_route.leaf().default_label())
                .encode()
        } else {
            shorthand
        };
        Self::open_folder_commands(target_source, Some(final_fid))
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_playurl_wbi_retry(
        &mut self,
        state: &mut WindowState,
        request_id: Id,
        requested_entry_id: String,
        meta: VideoMeta,
        variant: Option<String>,
        used_mixin: Option<String>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let current_mixin = self.wbi.mixin();
        if current_mixin.is_some() && current_mixin != used_mixin {
            return self.request_vod_playurl(
                state,
                request_id,
                requested_entry_id,
                meta,
                variant,
                true,
                host,
                now_secs,
            );
        }
        self.wbi = WbiKeys::default();
        if let Err(e) = self.ensure_nav_in_flight(state, host) {
            return vec![source_error(
                request_id,
                format!("刷新 B站 WBI 签名密钥失败：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )];
        }
        if state.pending_wbi_playurl.len() < 8 {
            state.pending_wbi_playurl.push(PendingWbiPlayurl {
                request_id,
                requested_entry_id,
                meta,
                variant,
            });
            return Vec::new();
        }
        vec![source_error(
            request_id,
            "待重试的 B站 解析请求过多，请稍后重试",
            SourceErrorKind::Network,
            None,
        )]
    }

    pub(crate) fn finish_cheese_media(
        &mut self,
        state: &mut WindowState,
        request_id: Id,
        requested_entry_id: &str,
        meta: &VideoMeta,
        json: &Value,
        variant: Option<&str>,
    ) -> Vec<HostCommand> {
        match cheese::parse_cheese_playurl(json, meta, variant, &self.prefs, &self.session) {
            Ok((mut media, is_preview)) => {
                // Enforce playable_folder Invariant #1: stream entry_id MUST match playlist entry!
                if !meta.source_id.is_empty() {
                    media.stream.source_id = Some(meta.source_id.clone());
                }
                if !meta.entry_id.is_empty() {
                    media.stream.entry_id = Some(meta.entry_id.clone());
                }
                if let Some(ref mut t) = media.stream.title {
                    let clean = ui::sanitize_single_line(t, 400);
                    if !clean.is_empty() {
                        *t = clean;
                    }
                }
                if !meta.playlist.is_empty() {
                    media.playlist = playback::windowed_playlist(&meta.playlist, &meta.entry_id);
                }
                if variant.is_none() && !is_preview {
                    let key = meta
                        .ep_id
                        .map(|ep| format!("cheese:ep:{ep}"))
                        .unwrap_or_else(|| meta.entry_id.clone());
                    if let Some(pos) = self.resume_position_for(&key, meta.cid) {
                        media.start_position_secs = Some(pos);
                    }
                }
                self.remember_cid(state, meta, requested_entry_id);
                let mut cmds = vec![HostCommand::ResolveStream {
                    request_id,
                    media: Box::new(media),
                }];
                if is_preview {
                    cmds.push(ui::toast(
                        "当前为 B站课堂 试看片段，完整课时需在 B站 购买/报名",
                    ));
                }
                cmds
            }
            Err(err) => vec![source_error(request_id, err.message, err.kind, None)],
        }
    }

    fn finish_vod_media(
        &mut self,
        state: &mut WindowState,
        request_id: Id,
        requested_entry_id: &str,
        meta: &VideoMeta,
        json: &Value,
        variant: Option<&str>,
    ) -> Vec<HostCommand> {
        match playback::build_vod_media(json, meta, variant, &self.prefs, &self.session) {
            Ok(mut media) => {
                if variant.is_none() {
                    let key = if let Some(ep) = meta.ep_id {
                        if meta.is_cheese {
                            format!("cheese:ep:{ep}")
                        } else {
                            format!("ep:{ep}")
                        }
                    } else if !meta.bvid.is_empty() {
                        meta.bvid.clone()
                    } else if meta.aid > 0 {
                        format!("av{}", meta.aid)
                    } else {
                        String::new()
                    };
                    if let Some(pos) = self.resume_position_for(&key, meta.cid) {
                        media.start_position_secs = Some(pos);
                    }
                }
                self.remember_cid(state, meta, requested_entry_id);
                vec![HostCommand::ResolveStream {
                    request_id,
                    media: Box::new(media),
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
    pub(crate) fn request_vod_playurl(
        &self,
        state: &mut WindowState,
        request_id: Id,
        requested_entry_id: String,
        meta: VideoMeta,
        variant: Option<String>,
        retried_wbi: bool,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        if meta.is_cheese
            && let Some(ep_id) = meta.ep_id
        {
            return self.request_cheese_playurl(
                state,
                request_id,
                requested_entry_id,
                meta,
                ep_id,
                variant,
                host,
            );
        }
        let qn = self.prefs.preferred_qn.to_string();
        let (url, used_mixin) = if let Some(ep_id) = meta.ep_id {
            (
                format!(
                    "https://api.bilibili.com/pgc/player/web/v2/playurl?ep_id={ep_id}&cid={}&qn={qn}&fnval=4048&fnver=0&fourk=1",
                    meta.cid
                ),
                None,
            )
        } else {
            if now_secs == 0 {
                return vec![
                    HostCommand::Log {
                        level: LogLevel::Error,
                        message: "bilibili: system wall clock unavailable (now_ms == 0); refusing to WBI-sign playurl request".into(),
                    },
                    HostCommand::SourceError {
                        request_id,
                        message: "系统时钟不可用，无法生成 B站 WBI 签名".into(),
                        kind: SourceErrorKind::Config,
                        focus_field: None,
                    },
                ];
            }
            let Some(mixin) = self.wbi.mixin() else {
                if retried_wbi {
                    return vec![source_error(
                        request_id,
                        "获取 B站 WBI 签名密钥失败，请稍后重试",
                        SourceErrorKind::Network,
                        None,
                    )];
                }
                if let Err(e) = self.ensure_nav_in_flight(state, host) {
                    return vec![source_error(
                        request_id,
                        format!("刷新 B站 WBI 签名密钥失败：{}", error_message(e)),
                        SourceErrorKind::Network,
                        None,
                    )];
                }
                if state.pending_wbi_playurl.len() < 8 {
                    state.pending_wbi_playurl.push(PendingWbiPlayurl {
                        request_id,
                        requested_entry_id,
                        meta,
                        variant,
                    });
                    return Vec::new();
                }
                return vec![source_error(
                    request_id,
                    "待重试的 B站 解析请求过多，请稍后重试",
                    SourceErrorKind::Network,
                    None,
                )];
            };
            let mut params = vec![
                ("cid", meta.cid.to_string()),
                ("qn", qn),
                ("fnval", "4048".into()),
                ("fnver", "0".into()),
                ("fourk", "1".into()),
            ];
            if !meta.bvid.is_empty() {
                params.push(("bvid", meta.bvid.clone()));
            } else {
                params.push(("aid", meta.aid.to_string()));
            }
            let query = wbi::sign_wbi_query(&params, &mixin, now_secs);
            (
                format!("https://api.bilibili.com/x/player/wbi/playurl?{query}"),
                Some(mixin),
            )
        };
        if let Err(e) = self.start_http(
            state,
            "GET",
            url,
            true,
            Some(request_id),
            HttpFlow::ResolveVodPlay {
                request_id,
                requested_entry_id,
                meta: Box::new(meta),
                variant,
                retried_wbi,
                used_mixin,
            },
            host,
        ) {
            vec![source_error(
                request_id,
                format!("无法请求播放流：{}", error_message(e)),
                SourceErrorKind::Network,
                None,
            )]
        } else {
            Vec::new()
        }
    }
}
