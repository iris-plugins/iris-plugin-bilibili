//! Sidebar/command actions and modal submission handlers for `community.bilibili`.

use crate::{
    BilibiliPlugin, HttpFlow, WindowState,
    auth::StoredSession,
    danmaku_settings,
    library::{MODAL_LOGIN, MODAL_SETTINGS},
    playback, ui, wbi,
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
                                &HttpFlow::QrPoll {
                                    account_epoch,
                                    open_modal,
                                    manual,
                                },
                                e,
                            ));
                        }
                    }
                } else if manual {
                    cmds.push(ui::toast("请先生成登录二维码"));
                }
            }
            "logout" => {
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
                    self.prefs.danmaku_density = crate::danmaku_settings::normalize_density(
                        value.round().clamp(0.0, 100.0) as u8,
                    );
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
            Err(e) => self.fail_http_flow(state, &flow, e),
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
                if wbi::parse_target(target).is_none() {
                    return Ok(vec![ui::toast(
                        "请输入有效的 BV / av / ep / 直播间号或链接",
                    )]);
                }
                Ok(vec![
                    HostCommand::OpenSourceEntry {
                        source_id: "recommend".into(),
                        entry_id: target.to_owned(),
                        variant: None,
                        title: None,
                    },
                    HostCommand::CloseModal {
                        id: Some("bili.open_target".into()),
                    },
                ])
            }
            _ => Ok(Vec::new()),
        }
    }
}
