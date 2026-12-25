//! Sidebar/command actions, inline `SourceEntryAction` handlers, and modal submission
//! handlers for `community.bilibili`.

use crate::{
    BilibiliPlugin, HttpFlow, InspectDirectoryKind, WindowState,
    auth::StoredSession,
    cheese,
    content::{self, CommentSort},
    danmaku_settings,
    flows::content::SidebarPage,
    library::{self, MODAL_LOGIN, MODAL_SETTINGS},
    playback,
    route::{FolderNode, FolderRoute},
    ui,
    wbi::{self, BiliTarget},
};
use iris_plugin_sdk::{
    api::{
        SidebarTab,
        v2::{
            ErrorCode, HostCommand,
            task::{CredentialBucket, Task},
        },
    },
    client::Host,
    error_message, serde_json,
};
use std::collections::BTreeMap;

impl BilibiliPlugin {
    pub(crate) fn handle_action(
        &mut self,
        state: &mut WindowState,
        id: &str,
        value: Option<String>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if let Some(cmds) = self.part_action(state, id) {
            return Ok(cmds);
        }
        let mut cmds = Vec::new();
        match id {
            "login" => {
                // The QR code lives only in the login modal; fetch one as the modal opens.
                if state.qr.is_none() && !state.qr_loading() {
                    cmds.extend(self.start_qr(state, host));
                }
                cmds.push(self.login_modal(state));
            }
            "start_qr" | "modal_start_qr" => {
                cmds.extend(self.start_qr(state, host));
                cmds.push(self.login_modal(state));
            }
            "poll_qr" | "modal_poll_qr" | "auto_poll_qr" | "auto_modal_poll_qr" => {
                let manual = matches!(id, "poll_qr" | "modal_poll_qr");
                let open_modal = true;
                let in_flight = state
                    .http_jobs
                    .values()
                    .any(|j| matches!(j.flow, HttpFlow::QrPoll { .. }));
                if let Some(qr) = &state.qr {
                    if !in_flight {
                        let url = format!(
                            "https://passport.bilibili.com/x/passport-login/web/qrcode/poll?qrcode_key={}",
                            wbi::encode_query_component(&qr.qrcode_key)
                        );
                        let account_epoch = self.account_epoch;
                        if let Err(e) = self.start_http(
                            state,
                            "GET",
                            url,
                            false,
                            None,
                            HttpFlow::QrPoll {
                                account_epoch,
                                open_modal,
                                manual,
                            },
                            host,
                        ) && manual
                        {
                            cmds.extend(self.fail_http_flow(
                                state,
                                HttpFlow::QrPoll {
                                    account_epoch,
                                    open_modal,
                                    manual,
                                },
                                e,
                                host,
                            ));
                        }
                    }
                } else if manual {
                    cmds.push(ui::toast("请先生成登录二维码"));
                }
            }
            "logout" => {
                cmds.extend(state.abort_content_jobs_for_account_change(host));
                cmds.extend(self.reset_account(state, host));
                state.submit_logout_secret(self.account_epoch, host);
                cmds.extend(self.maybe_sync_sources());
                cmds.push(ui::toast("已退出哔哩哔哩账号"));
            }
            "open_target" => {
                cmds.push(HostCommand::OpenModal {
                    modal: Box::new(ui::build_target_modal()),
                });
            }
            "open_directory" => {
                let target_dir = state
                    .now_playing
                    .as_ref()
                    .and_then(|np| np.target_directory());
                let fallback_inspect = state
                    .now_playing
                    .as_ref()
                    .filter(|np| !np.is_live && !np.key.is_empty())
                    .map(|np| {
                        let src = if np.source_id.is_empty() {
                            "recommend".to_owned()
                        } else {
                            np.source_id.clone()
                        };
                        let eid = if np.entry_id.is_empty() {
                            np.key.clone()
                        } else {
                            np.entry_id.clone()
                        };
                        (src, eid)
                    });
                if let Some((source_id, folder_id)) = target_dir {
                    cmds.extend(Self::open_folder_commands(source_id, Some(folder_id)));
                } else if let Some((src, eid)) = fallback_inspect {
                    cmds.extend(self.inspect_entry_directory(state, &src, None, &eid, host));
                } else if state.now_playing.is_some() {
                    cmds.push(ui::toast("当前播放内容没有可浏览的合集或目录"));
                } else {
                    cmds.push(ui::toast("当前未在播放哔哩哔哩点播视频"));
                }
            }
            "library" => cmds.extend(Self::open_library()),
            "hist.clear" => cmds.extend(self.clear_local_history(state, host)),
            "settings" => {
                state.settings_open = true;
                cmds.push(self.settings_modal());
            }
            // Parts and episodes are listed by the host in the playlist page.
            "focus_parts" => cmds.push(HostCommand::FocusSidebar {
                open: Some(true),
                mode: Some(SidebarTab::Playlist),
            }),
            "toggle_danmaku" | "set_danmaku_enabled" => {
                self.prefs.danmaku_enabled = match value.as_deref() {
                    Some("true") => true,
                    Some("false") => false,
                    _ => !self.prefs.danmaku_enabled,
                };
                self.persist_prefs(host);
                if self.prefs.danmaku_enabled {
                    cmds.extend(self.push_danmaku_window(state, host));
                    cmds.push(ui::toast("哔哩哔哩弹幕已开启"));
                } else if let Some(media) = state.active_media {
                    cmds.push(HostCommand::ClearTimedOverlay {
                        media,
                        generation: state.overlay_gen,
                        track: "danmaku".into(),
                    });
                    cmds.push(ui::toast("哔哩哔哩弹幕已关闭"));
                }
                cmds.extend(self.sync_ui(state));
                cmds.extend(self.settings_refresh(state));
            }
            "set_danmaku_opacity" => {
                if let Some(v) = value.and_then(|s| s.parse::<f64>().ok()) {
                    self.prefs.danmaku_opacity = (v.round() as i32).clamp(20, 100) as u8;
                    self.persist_prefs(host);
                    cmds.extend(self.push_danmaku_window(state, host));
                    cmds.extend(self.sync_ui(state));
                    cmds.extend(self.settings_refresh(state));
                }
            }
            "set_danmaku_area" => {
                if let Some(area) = value
                    .and_then(|s| s.parse::<u8>().ok())
                    .filter(|area| matches!(area, 25 | 50 | 75 | 100))
                {
                    self.prefs.danmaku_area = area;
                    self.persist_prefs(host);
                    cmds.extend(self.push_danmaku_window(state, host));
                    cmds.extend(self.sync_ui(state));
                    cmds.extend(self.settings_refresh(state));
                }
            }
            "cycle_danmaku_area" => {
                self.prefs.danmaku_area = danmaku_settings::next_area(self.prefs.danmaku_area);
                self.persist_prefs(host);
                cmds.extend(self.push_danmaku_window(state, host));
                cmds.extend(self.sync_ui(state));
                cmds.extend(self.settings_refresh(state));
            }
            "set_danmaku_density" => {
                if let Some(value) = value.and_then(|s| s.parse::<f64>().ok()) {
                    self.prefs.danmaku_density =
                        danmaku_settings::normalize_density(value.round().clamp(0.0, 100.0) as u8);
                    self.persist_prefs(host);
                    cmds.extend(self.push_danmaku_window(state, host));
                    cmds.extend(self.sync_ui(state));
                    cmds.extend(self.settings_refresh(state));
                }
            }
            "set_danmaku_speed" => {
                if let Some(value) = value.and_then(|s| s.parse::<f64>().ok()) {
                    self.prefs.danmaku_speed =
                        danmaku_settings::normalize_speed(value.round().clamp(0.0, 255.0) as u8);
                    self.persist_prefs(host);
                    cmds.extend(self.push_danmaku_window(state, host));
                    cmds.extend(self.sync_ui(state));
                    cmds.extend(self.settings_refresh(state));
                }
            }
            "set_preferred_qn" => {
                if let Some(qn) = value.and_then(|s| s.parse::<u32>().ok()) {
                    self.prefs.preferred_qn = qn;
                    self.persist_prefs(host);
                    cmds.extend(self.sync_ui(state));
                    cmds.extend(self.settings_refresh(state));
                    cmds.push(ui::toast(format!(
                        "默认最高画质已设为 {}",
                        playback::qn_label(qn)
                    )));
                }
            }
            "set_preferred_codec" => {
                if let Some(c) = value.filter(|c| matches!(c.as_str(), "hevc" | "av1" | "avc")) {
                    self.prefs.preferred_codec = c.clone();
                    self.persist_prefs(host);
                    cmds.extend(self.sync_ui(state));
                    cmds.extend(self.settings_refresh(state));
                    cmds.push(ui::toast(format!(
                        "首选视频编码已设为 {}",
                        c.to_uppercase()
                    )));
                }
            }
            "intro" => cmds.extend(self.handle_intro_command(state, host)),
            content::actions::COMMENTS => {
                cmds.extend(self.switch_sidebar_page(state, SidebarPage::Comments, host))
            }
            content::actions::INTRO => {
                cmds.extend(self.switch_sidebar_page(state, SidebarPage::Intro, host))
            }
            content::actions::SETTINGS => {
                cmds.extend(self.switch_sidebar_page(state, SidebarPage::Settings, host))
            }
            content::actions::SORT_HOT => {
                cmds.extend(self.handle_sort_switch(state, CommentSort::Hot, host));
            }
            content::actions::SORT_NEW => {
                cmds.extend(self.handle_sort_switch(state, CommentSort::Latest, host));
            }
            content::actions::CANCEL_REPLY => {
                if state.content.reply_target.take().is_some() {
                    cmds.extend(self.sync_ui(state));
                }
            }
            "reload_danmaku" => {
                if let (Some(media), Some(cid)) = (state.active_media, state.active_cid) {
                    let bvid = state.active_bvid.clone();
                    let aid = state.active_aid;
                    cmds.extend(
                        self.fetch_enhancements(state, media, &bvid, aid, cid, host, now_secs),
                    );
                    cmds.push(ui::toast("正在刷新当前视频弹幕与字幕…"));
                } else {
                    cmds.push(ui::toast("当前未在播放哔哩哔哩点播视频"));
                }
            }
            _ => {}
        }
        Ok(cmds)
    }

    /// Handles inline `SourceEntry.actions` clicks under the SHARED ACTION ID CONTRACT:
    /// `open_directory`, `open_season_<mid>_<season_id>`, `open_pages_<bvid>`, `open_space_<mid>`, `copy_link`.
    pub(crate) fn handle_source_entry_action(
        &self,
        state: &mut WindowState,
        source_id: &str,
        parent_folder_id: Option<&str>,
        entry_id: &str,
        action_id: &str,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if action_id == "copy_link" {
            if let Some(url) = wbi::canonical_target_url(entry_id) {
                return vec![
                    HostCommand::CopyToClipboard { text: url },
                    ui::toast("已复制哔哩哔哩链接"),
                ];
            }
            return vec![ui::toast("无法生成该条目的分享链接")];
        }

        if let Some(mid_str) = action_id.strip_prefix("open_space_")
            && let Ok(mid) = mid_str.parse::<u64>()
            && mid > 0
        {
            return Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::Space { mid },
            );
        }

        if let Some(raw_bv) = action_id.strip_prefix("open_pages_")
            && let Some(bvid) = wbi::normalize_bvid(raw_bv)
        {
            return Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::UgcPages { bvid },
            );
        }

        if let Some(rest) = action_id.strip_prefix("open_season_")
            && let Some((mid_s, sid_s)) = rest.split_once('_')
            && let (Ok(mid), Ok(season_id)) = (mid_s.parse::<u64>(), sid_s.parse::<u64>())
            && season_id > 0
        {
            let bvid_hint = match wbi::parse_target(entry_id) {
                Some(BiliTarget::Bvid { bvid, .. } | BiliTarget::UgcPart { bvid, .. }) => {
                    Some(bvid)
                }
                _ => None,
            };
            return Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::UgcSeason {
                    mid,
                    season_id,
                    bvid_hint,
                },
            );
        }

        if action_id == "open_directory" {
            return self.inspect_entry_directory(
                state,
                source_id,
                parent_folder_id,
                entry_id,
                host,
            );
        }

        Vec::new()
    }

    fn open_child_or_root_node(
        source_id: &str,
        parent_folder_id: Option<&str>,
        node: FolderNode,
    ) -> Vec<HostCommand> {
        let shorthand = FolderRoute::shorthand(node.clone()).encode();
        let target_source = library::preferred_source_for_folder(&shorthand, source_id);
        let folder_id = if target_source == source_id
            && let Some(parent) = parent_folder_id.and_then(FolderRoute::decode)
        {
            parent.child(node.clone(), node.default_label()).encode()
        } else {
            shorthand
        };
        Self::open_folder_commands(target_source, Some(folder_id))
    }

    fn inspect_entry_directory(
        &self,
        state: &mut WindowState,
        source_id: &str,
        parent_folder_id: Option<&str>,
        entry_id: &str,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if let Some(route) = FolderRoute::decode(entry_id) {
            let target_source =
                library::preferred_source_for_folder(route.raw_folder_id(), source_id);
            return Self::open_folder_commands(
                target_source,
                Some(route.raw_folder_id().to_owned()),
            );
        }

        let Some(target) = wbi::parse_target(entry_id) else {
            return vec![ui::toast("无法识别该条目所属的合集或目录")];
        };

        match target {
            BiliTarget::CheeseSeason(season_id) => Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::CheeseSeason { season_id },
            ),
            BiliTarget::CheeseEpisode(ep_id) => {
                if let Some(cached) = self.lookup_cheese_by_ep(ep_id)
                    && let Some(season_id) = cached
                        .pointer("/data/season_id")
                        .or_else(|| cached.pointer("/result/season_id"))
                        .and_then(serde_json::Value::as_u64)
                        .filter(|&s| s > 0)
                {
                    return Self::open_child_or_root_node(
                        source_id,
                        parent_folder_id,
                        FolderNode::CheeseSeason { season_id },
                    );
                }
                match self.start_http(
                    state,
                    "GET",
                    cheese::cheese_season_v2_url_by_ep(ep_id),
                    true,
                    None,
                    HttpFlow::InspectDirectory {
                        source_id: source_id.into(),
                        parent_folder_id: parent_folder_id.map(str::to_owned),
                        kind: InspectDirectoryKind::CheeseEp,
                    },
                    host,
                ) {
                    Ok(()) => Vec::new(),
                    Err(e) => vec![ui::toast(format!("无法查询课程目录：{}", error_message(e)))],
                }
            }
            BiliTarget::Season(season_id) => Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::PgcSeason { season_id },
            ),
            BiliTarget::Episode(ep_id) => {
                if let Some(cached) = self.lookup_season_by_ep(ep_id)
                    && let Some(season_id) = cached
                        .pointer("/result/season_id")
                        .or_else(|| cached.pointer("/data/season_id"))
                        .and_then(serde_json::Value::as_u64)
                        .filter(|&s| s > 0)
                {
                    return Self::open_child_or_root_node(
                        source_id,
                        parent_folder_id,
                        FolderNode::PgcSeason { season_id },
                    );
                }
                match self.start_http(
                    state,
                    "GET",
                    format!("https://api.bilibili.com/pgc/view/web/season?ep_id={ep_id}"),
                    true,
                    None,
                    HttpFlow::InspectDirectory {
                        source_id: source_id.into(),
                        parent_folder_id: parent_folder_id.map(str::to_owned),
                        kind: InspectDirectoryKind::PgcEp,
                    },
                    host,
                ) {
                    Ok(()) => Vec::new(),
                    Err(e) => vec![ui::toast(format!("无法查询番剧目录：{}", error_message(e)))],
                }
            }
            BiliTarget::Bvid { bvid, .. } | BiliTarget::UgcPart { bvid, .. } => {
                if let Some(cached) = self.lookup_view_json(&bvid)
                    && let Some(shorthand) = playback::directory_folder_from_view(&cached)
                    && let Some(route) = FolderRoute::decode(&shorthand)
                {
                    return Self::open_child_or_root_node(
                        source_id,
                        parent_folder_id,
                        route.leaf().clone(),
                    );
                }
                match self.start_http(
                    state,
                    "GET",
                    format!(
                        "https://api.bilibili.com/x/web-interface/view?bvid={}",
                        wbi::encode_query_component(&bvid)
                    ),
                    true,
                    None,
                    HttpFlow::InspectDirectory {
                        source_id: source_id.into(),
                        parent_folder_id: parent_folder_id.map(str::to_owned),
                        kind: InspectDirectoryKind::Ugc,
                    },
                    host,
                ) {
                    Ok(()) => Vec::new(),
                    Err(e) => vec![ui::toast(format!(
                        "无法查询视频所属合集：{}",
                        error_message(e)
                    ))],
                }
            }
            BiliTarget::Aid { aid, .. } => match self.start_http(
                state,
                "GET",
                format!("https://api.bilibili.com/x/web-interface/view?aid={aid}"),
                true,
                None,
                HttpFlow::InspectDirectory {
                    source_id: source_id.into(),
                    parent_folder_id: parent_folder_id.map(str::to_owned),
                    kind: InspectDirectoryKind::Ugc,
                },
                host,
            ) {
                Ok(()) => Vec::new(),
                Err(e) => vec![ui::toast(format!(
                    "无法查询视频所属合集：{}",
                    error_message(e)
                ))],
            },
            BiliTarget::UgcSeason {
                mid,
                season_id,
                bvid_hint,
                section_id,
            } => {
                let node = match section_id {
                    Some(sec_id) => FolderNode::UgcSeasonSection {
                        mid,
                        season_id,
                        section_id: sec_id,
                        bvid_hint,
                    },
                    None => FolderNode::UgcSeason {
                        mid,
                        season_id,
                        bvid_hint,
                    },
                };
                Self::open_child_or_root_node(source_id, parent_folder_id, node)
            }
            BiliTarget::Series { mid, series_id } => Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::Series { mid, series_id },
            ),
            BiliTarget::FavFolder { media_id } => Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::FavFolder { media_id },
            ),
            BiliTarget::Watchlater => {
                Self::open_child_or_root_node(source_id, parent_folder_id, FolderNode::Watchlater)
            }
            BiliTarget::Space { mid } => Self::open_child_or_root_node(
                source_id,
                parent_folder_id,
                FolderNode::Space { mid },
            ),
            BiliTarget::LiveRoom(_) | BiliTarget::ShortUrl(_) => {
                vec![ui::toast("直播间或短链接没有可展开的目录")]
            }
        }
    }

    fn start_qr(&self, state: &mut WindowState, host: &mut impl Host) -> Vec<HostCommand> {
        let flow = HttpFlow::QrGenerate { open_modal: true };
        match self.start_http(
            state,
            "GET",
            "https://passport.bilibili.com/x/passport-login/web/qrcode/generate".into(),
            true,
            None,
            HttpFlow::QrGenerate { open_modal: true },
            host,
        ) {
            Ok(()) => {
                state.qr = None;
                Vec::new()
            }
            Err(e) => self.fail_http_flow(state, flow, e, host),
        }
    }

    pub(crate) fn login_modal(&self, state: &WindowState) -> HostCommand {
        HostCommand::OpenModal {
            modal: Box::new(ui::build_login_modal(state.qr.as_ref(), state.qr_loading())),
        }
    }

    fn settings_modal(&self) -> HostCommand {
        HostCommand::OpenModal {
            modal: Box::new(ui::build_settings_modal(&self.session, &self.prefs)),
        }
    }

    /// Re-renders the settings modal after a change, if it is open.
    pub(crate) fn settings_refresh(&self, state: &WindowState) -> Vec<HostCommand> {
        if state.settings_open {
            vec![self.settings_modal()]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn handle_modal_submit(
        &mut self,
        state: &mut WindowState,
        modal_id: &str,
        values: &BTreeMap<String, String>,
        host: &mut impl Host,
        _now_secs: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        match modal_id {
            MODAL_SETTINGS => {
                state.settings_open = false;
                Ok(vec![HostCommand::CloseModal {
                    id: Some(MODAL_SETTINGS.into()),
                }])
            }
            content::INTRO_MODAL_ID => {
                state.content.intro_modal_open = false;
                Ok(vec![HostCommand::CloseModal {
                    id: Some(content::INTRO_MODAL_ID.into()),
                }])
            }
            MODAL_LOGIN => {
                let raw = values.get("cookie").map(String::as_str).unwrap_or("");
                let parsed = match StoredSession::parse_cookie_input(raw, &self.session.buvid3) {
                    Ok(s) => s,
                    Err(msg) => return Ok(vec![ui::toast(msg)]),
                };
                let encoded = serde_json::to_string(&parsed).map_err(|_| ErrorCode::Internal)?;
                match host.submit(&Task::SecretWrite {
                    bucket: CredentialBucket::Plugin,
                    key: "bili.session".into(),
                    value: Some(encoded),
                }) {
                    Ok(op) => {
                        state.set_secret_write(op, self.account_epoch, parsed, true, host);
                        Ok(Vec::new())
                    }
                    Err(e) => Ok(vec![ui::toast(format!(
                        "保存凭据失败：{}",
                        error_message(e)
                    ))]),
                }
            }
            "bili.open_target" => {
                let target = values
                    .get("target")
                    .map(String::as_str)
                    .unwrap_or("")
                    .trim();
                if let Some(parsed) = wbi::parse_target(target) {
                    let source_id = match parsed {
                        BiliTarget::CheeseSeason(_) | BiliTarget::CheeseEpisode(_) => "cheese",
                        BiliTarget::Season(_) | BiliTarget::Episode(_) => "bangumi",
                        BiliTarget::LiveRoom(_) => "live",
                        BiliTarget::FavFolder { .. } | BiliTarget::Watchlater => "favorites",
                        _ => "recommend",
                    };
                    return Ok(vec![
                        HostCommand::OpenSourceEntry {
                            start: None,
                            source_id: source_id.into(),
                            entry_id: target.to_owned(),
                            variant: None,
                            title: None,
                        },
                        HostCommand::CloseModal {
                            id: Some("bili.open_target".into()),
                        },
                    ]);
                }
                if let Some(route) = FolderRoute::decode(target) {
                    let source_id =
                        library::preferred_source_for_folder(route.raw_folder_id(), "recommend");
                    let mut cmds = Self::open_folder_commands(
                        source_id,
                        Some(route.raw_folder_id().to_owned()),
                    );
                    cmds.push(HostCommand::CloseModal {
                        id: Some("bili.open_target".into()),
                    });
                    return Ok(cmds);
                }
                Ok(vec![ui::toast(
                    "请输入有效的 BV / av / ep / 课堂 / 合集 / 播单 / UP主或链接",
                )])
            }
            _ => Ok(Vec::new()),
        }
    }
}
