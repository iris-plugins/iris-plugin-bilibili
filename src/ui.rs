//! Declarative UI for `community.bilibili` (Iris v0.0.25 widgets).
//!
//! - Sidebar panel: comments, intro and settings. Browsing happens in Iris's browse page, where
//!   the catalog sources show up as one row of tabs (「哔哩哔哩 · 推荐」 → 「推荐」); parts and
//!   episodes are listed by the host from the resolved playlist.
//! - Dock: a part / episode / lesson badge and a danmaku badge (Iris shows badges when the video is at
//!   least ~760 px wide) plus icon-only toolbar buttons (~620 px and wider).
//! - Modals: the intro modal, login modal (QR code polled by a modal timer, or a pasted cookie), the
//!   settings modal, and the direct-open shortcut modal.
//!
//! Every builder stays inside host validation limits (container depth <= 4, <= 512 widgets,
//! valid action ids, built-in icon names) and strips control / bidi characters from upstream
//! text.

use crate::{
    WindowState,
    auth::{PendingQr, Preferences, StoredSession},
    content::{self, CommentSort, VideoIntro},
    danmaku_settings,
    flows::content::{self as content_flow, SidebarPage},
    library::{MODAL_LOGIN, MODAL_SETTINGS, NowPlaying},
    playback::qn_label,
};
use iris_plugin_sdk::{
    api::{
        ButtonSpec, Color, PluginModal, SelectOption, SidebarPanel, StatusBadge, ToolbarButton,
        Widget,
        content::ContentScope,
        v2::{HostCommand, source::SourceDescriptor},
    },
    ui::{
        self as sdk_ui, ModalBuilder, SectionBuilder, SidebarBuilder, StatusBadgeBuilder,
        ToolbarButtonBuilder,
    },
};

const LOGIN_MODAL_WIDTH: f32 = 440.0;
const LOGIN_MODAL_MAX_HEIGHT: f32 = 720.0;
const SETTINGS_MODAL_WIDTH: f32 = 520.0;
const SETTINGS_MODAL_MAX_HEIGHT: f32 = 720.0;
const INTRO_MODAL_WIDTH: f32 = 540.0;
const INTRO_MODAL_MAX_HEIGHT: f32 = 680.0;

const IDLE_CONTENT_HINT: &str = "播放哔哩哔哩视频、番剧或课堂课程后，这里会显示视频简介与评论区。";
const SHORTCUT_HINT: &str = "在 Iris「设置 → 快捷键」里可以给哔哩哔哩命令（浏览、上一P / 下一P、打开合集/目录、弹幕）绑定按键，命令面板会显示每条命令的建议按键。";

// ---------------------------------------------------------------------------
// Window chrome: sidebar, dock badges, toolbar
// ---------------------------------------------------------------------------

pub(crate) fn window_commands(
    session: &StoredSession,
    prefs: &Preferences,
    state: &WindowState,
) -> Vec<HostCommand> {
    vec![
        HostCommand::SetSidebar {
            panel: Some(Box::new(build_sidebar(session, prefs, state))),
        },
        HostCommand::SetStatuses {
            badges: build_statuses(prefs, state),
        },
        HostCommand::SetToolbar {
            buttons: build_toolbar(prefs, state),
        },
    ]
}

/// Iris scrolls only the collection when one is mounted. Keep unbounded content
/// (rich text and settings) on their own scrollable pages, outside that layout.
pub(crate) fn build_sidebar(
    session: &StoredSession,
    prefs: &Preferences,
    state: &WindowState,
) -> SidebarPanel {
    let panel = SidebarBuilder::new("哔哩哔哩");
    let Some(subject) = state.content.subject else {
        return settings_panel(panel, session, prefs)
            .section(SectionBuilder::new("").widget(note(vec![
                plain_label(IDLE_CONTENT_HINT, true),
                plain_label(SHORTCUT_HINT, true),
            ])))
            .build();
    };

    let page = state.content.page;
    let panel = panel.section(SectionBuilder::new("").button_group(vec![
        pill(
            "评论",
            content::actions::COMMENTS,
            page == SidebarPage::Comments,
        ),
        pill("简介", content::actions::INTRO, page == SidebarPage::Intro),
        pill(
            "设置",
            content::actions::SETTINGS,
            page == SidebarPage::Settings,
        ),
    ]));
    match page {
        SidebarPage::Settings => return settings_panel(panel, session, prefs).build(),
        SidebarPage::Intro => {
            return panel
                .section(SectionBuilder::new("").widget(content::intro_widget(
                    content::INTRO_WIDGET_ID,
                    &display_intro_for(state),
                    Some(8),
                )))
                .build();
        }
        SidebarPage::Comments => {}
    }

    let comments_heading = match state.content.comments.all_count {
        Some(n) => format!("评论 · {}", compact_count(n)),
        None => "评论".into(),
    };
    let sort_sec = SectionBuilder::new(comments_heading).button_group(vec![
        pill(
            CommentSort::Hot.label(),
            content::actions::SORT_HOT,
            state.content.sort == CommentSort::Hot,
        ),
        pill(
            CommentSort::Latest.label(),
            content::actions::SORT_NEW,
            state.content.sort == CommentSort::Latest,
        ),
    ]);

    // Section 2, widget 0: fixed position so updating intro/editor/auth never unmounts the collection.
    let data_key = content_flow::effective_data_key(&subject, state.content.sort);
    let list_sec = SectionBuilder::new("").widget(sdk_ui::collection(
        content::COMMENTS_WIDGET_ID,
        data_key,
        ContentScope::Media,
    ));

    let editor_sec = if !session.is_authenticated() {
        SectionBuilder::new("").label("登录后可发表评论。", true, false)
    } else if state.content.comments.input_disabled {
        let hint = state
            .content
            .comments
            .input_hint
            .as_deref()
            .map(|h| sanitize_single_line(h, 128))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "当前评论区暂不可发表评论。".into());
        SectionBuilder::new("").label(hint, true, false)
    } else {
        let mut sec = SectionBuilder::new("");
        if let Some(target) = &state.content.reply_target {
            let who = sanitize_single_line(&target.name, 48);
            sec = sec.widget(Widget::Row {
                children: vec![
                    plain_label(
                        if who.is_empty() {
                            "回复评论".into()
                        } else {
                            format!("回复 @{who}")
                        },
                        true,
                    ),
                    button(
                        "取消回复",
                        content::actions::CANCEL_REPLY,
                        None,
                        false,
                        None,
                    ),
                ],
                gap: Some(6.0),
                wrap: true,
                visible_when: None,
            });
        }
        let draft = content_flow::effective_draft_key(state, &subject);
        sec.widget(content::editor_widget(
            &draft,
            state.content.reply_target.as_ref(),
        ))
    };

    panel
        .section(sort_sec)
        .section(list_sec)
        .section(editor_sec)
        .build()
}

fn settings_panel(
    panel: SidebarBuilder,
    session: &StoredSession,
    prefs: &Preferences,
) -> SidebarBuilder {
    let mut playback = SectionBuilder::new("播放");
    for widget in playback_widgets(prefs) {
        playback = playback.widget(widget);
    }
    let mut danmaku = SectionBuilder::new("弹幕");
    for widget in danmaku_widgets(prefs) {
        danmaku = danmaku.widget(widget);
    }
    panel
        .section(account_section(session))
        .section(playback)
        .section(danmaku)
        .section(local_history_section(prefs))
}

fn display_intro_for(state: &WindowState) -> VideoIntro {
    if let Some(intro) = &state.content.intro {
        return intro.clone();
    }
    let mut fallback = VideoIntro::default();
    if let Some(np) = &state.now_playing {
        fallback.title = if np.series_title.is_empty() {
            np.title.clone()
        } else {
            np.series_title.clone()
        };
    }
    if state.content.intro_loading {
        fallback.notes.push("正在加载视频简介…".into());
    } else if let Some(err) = &state.content.intro_error {
        fallback
            .notes
            .push(format!("简介加载失败：{}", sanitize_single_line(err, 120)));
    }
    fallback
}

/// Full 简介 `PluginModal` opened by the `intro` command (`哔哩哔哩：视频简介`).
pub(crate) fn build_intro_modal(state: &WindowState) -> PluginModal {
    let title = state
        .content
        .intro
        .as_ref()
        .map(|i| sanitize_single_line(&i.title, 128))
        .filter(|t| !t.is_empty())
        .or_else(|| {
            state
                .now_playing
                .as_ref()
                .map(|np| {
                    let raw = if np.series_title.is_empty() {
                        &np.title
                    } else {
                        &np.series_title
                    };
                    sanitize_single_line(raw, 128)
                })
                .filter(|t| !t.is_empty())
        })
        .unwrap_or_else(|| "视频简介".into());

    let mut modal = ModalBuilder::new(content::INTRO_MODAL_ID, title)
        .subtitle("查看完整简介；评论区与互动请点击侧栏右上角「插件设置」图标打开")
        .width(INTRO_MODAL_WIDTH)
        .max_height(INTRO_MODAL_MAX_HEIGHT)
        .cancel_label("关闭");

    if let Some(intro) = &state.content.intro {
        modal = modal.widget(content::intro_widget(content::INTRO_WIDGET_ID, intro, None));
        if state.content.intro_loading {
            modal = modal.widget(note(vec![plain_label("正在加载完整简介与标签…", true)]));
        }
    } else if state.content.intro_loading {
        modal = modal.widget(note(vec![plain_label("正在加载视频简介…", true)]));
    } else if let Some(err) = &state.content.intro_error {
        modal = modal.widget(note(vec![plain_label(
            format!("加载视频简介失败：{}", sanitize_single_line(err, 200)),
            true,
        )]));
    } else {
        modal = modal.widget(note(vec![plain_label("当前视频暂无简介信息。", true)]));
    }

    modal.build()
}

fn playback_widgets(prefs: &Preferences) -> Vec<Widget> {
    vec![
        Widget::Select {
            id: "preferred_qn".into(),
            label: Some("最高画质（实际以账号权限为准）".into()),
            selected: prefs.preferred_qn.to_string(),
            options: qn_options(prefs.preferred_qn),
            action_id: Some("set_preferred_qn".into()),
            visible_when: None,
        },
        Widget::Select {
            id: "preferred_codec".into(),
            label: Some("首选视频编码".into()),
            selected: prefs.preferred_codec.clone(),
            options: vec![
                opt("hevc", "HEVC（体积小，推荐）"),
                opt("av1", "AV1"),
                opt("avc", "AVC（兼容性最好）"),
            ],
            action_id: Some("set_preferred_codec".into()),
            visible_when: None,
        },
    ]
}

fn danmaku_widgets(prefs: &Preferences) -> Vec<Widget> {
    vec![
        Widget::Toggle {
            id: "danmaku_enabled".into(),
            label: "显示弹幕".into(),
            checked: prefs.danmaku_enabled,
            action_id: Some("set_danmaku_enabled".into()),
            visible_when: None,
        },
        Widget::Slider {
            id: "danmaku_opacity".into(),
            label: "弹幕不透明度".into(),
            value: f64::from(prefs.danmaku_opacity),
            min: 20.0,
            max: 100.0,
            step: 5.0,
            unit: Some("%".into()),
            action_id: "set_danmaku_opacity".into(),
        },
        Widget::Select {
            id: "danmaku_area".into(),
            label: Some("弹幕显示区域".into()),
            selected: danmaku_settings::normalize_area(prefs.danmaku_area).to_string(),
            options: vec![
                opt("25", "上方 1/4"),
                opt("50", "上方 1/2"),
                opt("75", "上方 3/4"),
                opt("100", "全屏"),
            ],
            action_id: Some("set_danmaku_area".into()),
            visible_when: None,
        },
        Widget::Slider {
            id: "danmaku_density".into(),
            label: "弹幕密度".into(),
            value: f64::from(danmaku_settings::normalize_density(prefs.danmaku_density)),
            min: 10.0,
            max: 100.0,
            step: 10.0,
            unit: Some("%".into()),
            action_id: "set_danmaku_density".into(),
        },
        Widget::Slider {
            id: "danmaku_speed".into(),
            label: "滚动弹幕速度".into(),
            value: f64::from(danmaku_settings::normalize_speed(prefs.danmaku_speed)),
            min: 50.0,
            max: 150.0,
            step: 10.0,
            unit: Some("%".into()),
            action_id: "set_danmaku_speed".into(),
        },
    ]
}

fn local_history_section(prefs: &Preferences) -> SectionBuilder {
    let section = SectionBuilder::new("本机观看记录");
    if prefs.history.is_empty() {
        return section.label("还没有本机观看记录。", true, false);
    }
    section
        .label(
            format!(
                "保存了 {} 个视频的观看进度，再次打开时从上次的位置继续。",
                prefs.history.len()
            ),
            true,
            false,
        )
        .widget(button(
            "清空本机观看记录",
            "hist.clear",
            None,
            false,
            Some("清空本机保存的 B站观看进度，不影响 B站云端历史"),
        ))
}

fn account_section(session: &StoredSession) -> SectionBuilder {
    let section = SectionBuilder::new("账号");
    if !session.is_authenticated() {
        return section
            .label(
                "登录后可以看 1080P 以上画质、关注动态、收藏夹、订阅合集、稍后再看、已购课堂和云端历史。",
                true,
                false,
            )
            .button_group(vec![tip(
                pill("扫码登录", "login", true),
                "用哔哩哔哩手机 App 扫码登录",
            )]);
    }
    let name = sanitize_single_line(session.uname.as_deref().unwrap_or(""), 64);
    let mut lines = vec![styled_label(
        if name.is_empty() {
            "已登录".to_owned()
        } else {
            name
        },
        false,
        true,
        None,
        None,
    )];
    if let Some(vip) = session
        .vip_label
        .as_deref()
        .map(|v| sanitize_single_line(v, 32))
        .filter(|v| !v.is_empty())
    {
        lines.push(plain_label(vip, true));
    }
    section
        .widget(Widget::Column {
            children: lines,
            gap: Some(2.0),
            visible_when: None,
        })
        .button_group(vec![
            tip(pill("切换账号", "login", false), "重新扫码登录另一个账号"),
            tip(
                pill("退出登录", "logout", false),
                "退出并清除本机保存的凭据",
            ),
        ])
}

/// "节" for Cheese courses, "集" for PGC seasons, "P" for single multi-part videos, "个" for collections.
fn unit_word(np: &NowPlaying) -> &'static str {
    if np.is_cheese {
        "节"
    } else if np.is_pgc {
        "集"
    } else if np.part_count > 1
        && np
            .directory_folder_id
            .as_deref()
            .is_none_or(|d| d.starts_with("ugc:"))
        && np.playlist.iter().all(|p| p.entry_id.starts_with("ugc:"))
    {
        "P"
    } else {
        "个"
    }
}

fn position_text(np: &NowPlaying) -> String {
    if np.is_live {
        return "直播中".into();
    }
    match unit_word(np) {
        "P" => format!("P{} / {}", np.part_index, np.part_count),
        "节" => format!("第 {} / {} 节", np.part_index, np.part_count),
        "集" => format!("第 {} / {} 集", np.part_index, np.part_count),
        _ => format!("{} / {}", np.part_index, np.part_count),
    }
}

pub(crate) fn build_statuses(prefs: &Preferences, state: &WindowState) -> Vec<StatusBadge> {
    let Some(np) = state.now_playing.as_ref() else {
        return vec![
            StatusBadgeBuilder::new("bili_np", "哔哩哔哩")
                .tooltip("浏览哔哩哔哩推荐")
                .action("library")
                .build(),
        ];
    };
    let mut tooltip = sanitize_single_line(
        if np.series_title.is_empty() {
            &np.title
        } else {
            &np.series_title
        },
        120,
    );
    let mut badges = Vec::with_capacity(3);
    if np.is_live {
        badges.push(
            StatusBadgeBuilder::new("bili_np", "直播")
                .tooltip(tooltip)
                .accent(true)
                .action("library")
                .build(),
        );
        return badges;
    }
    let (text, action) = if np.playlist.len() > 1 {
        tooltip.push_str(" · 点击查看选集");
        (position_text(np), "focus_parts")
    } else {
        tooltip.push_str(" · 点击浏览更多视频");
        ("B站".to_owned(), "library")
    };
    badges.push(
        StatusBadgeBuilder::new("bili_np", text)
            .tooltip(tooltip)
            .accent(true)
            .action(action)
            .build(),
    );
    let dm_text = if !prefs.danmaku_enabled {
        "弹幕 关".to_owned()
    } else if state.active_cid.is_some() && !state.danmaku.is_empty() {
        format!("弹幕 {}", compact_count(state.danmaku.len() as u64))
    } else {
        "弹幕 开".to_owned()
    };
    badges.push(
        StatusBadgeBuilder::new("bili_dm", dm_text)
            .tooltip("点击开关哔哩哔哩弹幕")
            .accent(prefs.danmaku_enabled)
            .action("toggle_danmaku")
            .build(),
    );
    let area = danmaku_settings::normalize_area(prefs.danmaku_area);
    let area_label = danmaku_settings::area_short_label(area);
    let area_description = if area == 100 {
        "当前全屏".to_owned()
    } else {
        format!("当前上方 {area_label}")
    };
    badges.push(
        StatusBadgeBuilder::new("bili_dm_area", area_label)
            .tooltip(format!("点击切换弹幕显示区域（{area_description}）"))
            .action("cycle_danmaku_area")
            .build(),
    );
    badges
}

/// The dock toolbar keeps only 浏览. Iris already draws ⏮ / ⏭ for the list being played,
/// so look-alike 上一P / 下一P buttons read as duplicates; 选集 and 弹幕 duplicate the
/// `bili_np` / `bili_dm` status badges. 上一P / 下一P stay in the palette and can be bound to keys.
pub(crate) fn build_toolbar(_prefs: &Preferences, _state: &WindowState) -> Vec<ToolbarButton> {
    vec![
        ToolbarButtonBuilder::new("bili_tb_lib", "浏览", "library")
            .icon("filmstrip")
            .tooltip("在侧栏浏览哔哩哔哩推荐")
            .build(),
    ]
}

// ---------------------------------------------------------------------------
// Login and settings modals
// ---------------------------------------------------------------------------

pub(crate) fn build_login_modal(qr: Option<&PendingQr>, qr_loading: bool) -> PluginModal {
    let mut modal = ModalBuilder::new(MODAL_LOGIN, "登录哔哩哔哩")
        .subtitle("凭据只保存在系统钥匙串 / 凭据管理器里，不写进文件或日志")
        .width(LOGIN_MODAL_WIDTH)
        .max_height(LOGIN_MODAL_MAX_HEIGHT);
    if let Some(qr) = qr {
        modal = modal
            .timer(2_000, "auto_modal_poll_qr")
            .widget(Widget::PixelGrid {
                label: "用哔哩哔哩手机 App 扫码".into(),
                rows: qr.matrix.clone(),
                copy_text: None,
                caption: Some(sanitize_single_line(&qr.status_hint, 120)),
            })
            .button_group(vec![
                tip(
                    pill("我已确认", "modal_poll_qr", true),
                    "在手机上确认后点这里立即检查",
                ),
                ButtonSpec {
                    icon: Some("refresh".into()),
                    ..tip(
                        pill("刷新二维码", "modal_start_qr", false),
                        "二维码过期时重新获取",
                    )
                },
            ]);
    } else if qr_loading {
        modal = modal.widget(note(vec![plain_label("正在获取二维码…", true)]));
    } else {
        modal = modal.widget(button("获取登录二维码", "modal_start_qr", None, true, None));
    }
    modal
        .divider()
        .widget(note(vec![
            styled_label("也可以粘贴 Cookie 登录", false, true, None, None),
            plain_label(
                "从浏览器复制包含 SESSDATA 的 Cookie，或只填 SESSDATA 的值。",
                true,
            ),
        ]))
        .widget(Widget::Input {
            id: "cookie".into(),
            label: None,
            value: String::new(),
            placeholder: "SESSDATA=…; bili_jct=…; DedeUserID=…".into(),
            secret: true,
            action_id: None,
            visible_when: None,
        })
        .submit_label("用 Cookie 登录")
        .cancel_label("关闭")
        .build()
}

pub(crate) fn build_settings_modal(session: &StoredSession, prefs: &Preferences) -> PluginModal {
    let mut modal = ModalBuilder::new(MODAL_SETTINGS, "哔哩哔哩设置")
        .subtitle("画质、编码、弹幕和账号；改动立即生效")
        .width(SETTINGS_MODAL_WIDTH)
        .max_height(SETTINGS_MODAL_MAX_HEIGHT);
    modal = if session.is_authenticated() {
        let name = sanitize_single_line(session.uname.as_deref().unwrap_or(""), 64);
        let mut value = if name.is_empty() {
            "已登录".to_owned()
        } else {
            name
        };
        if let Some(vip) = session
            .vip_label
            .as_deref()
            .map(|v| sanitize_single_line(v, 32))
            .filter(|v| !v.is_empty())
        {
            value.push_str(" · ");
            value.push_str(&vip);
        }
        modal.stat("账号", value, true).button_group(vec![
            tip(pill("切换账号", "login", false), "重新扫码登录另一个账号"),
            tip(
                pill("退出登录", "logout", false),
                "退出并清除本机保存的凭据",
            ),
        ])
    } else {
        modal.stat("账号", "未登录", false).button_group(vec![tip(
            pill("扫码登录", "login", true),
            "用哔哩哔哩手机 App 扫码登录",
        )])
    };
    modal = modal.divider();
    for widget in playback_widgets(prefs) {
        modal = modal.widget(widget);
    }
    modal = modal.divider();
    for widget in danmaku_widgets(prefs) {
        modal = modal.widget(widget);
    }
    modal
        .divider()
        .widget(note(vec![plain_label(SHORTCUT_HINT, true)]))
        .submit_label("完成")
        .cancel_label("关闭")
        .build()
}

fn qn_options(current: u32) -> Vec<SelectOption> {
    let mut options: Vec<SelectOption> = [127u32, 120, 116, 80, 64, 32]
        .into_iter()
        .map(|qn| opt(&qn.to_string(), qn_label(qn)))
        .collect();
    if !options.iter().any(|o| o.value == current.to_string()) {
        options.push(opt(&current.to_string(), qn_label(current)));
    }
    options
}

pub(crate) fn build_target_modal() -> PluginModal {
    ModalBuilder::new(
        "bili.open_target",
        "打开哔哩哔哩视频 / 番剧 / 课堂 / 合集 / 播单 / 直播",
    )
    .subtitle(
        "支持视频、番剧、B站课堂、合集与系列、收藏夹、稍后再看、UP主空间及 b23.tv 短链",
    )
    .width(LOGIN_MODAL_WIDTH)
    .widget(note(vec![
        plain_label("示例：BV1be41127ft?p=1 · ep693247 · live:6", true),
        plain_label(
            "课堂：cheese:ss367705865 · https://www.bilibili.com/cheese/play/ep2831410",
            true,
        ),
        plain_label(
            "合集/播单/UP主：space.bilibili.com/946974/lists/2046621 · watchlater · ml3466573969 · uid:946974",
            true,
        ),
    ]))
    .widget(Widget::Input {
        id: "target".into(),
        label: None,
        value: String::new(),
        placeholder: "BV1be41127ft / cheese/play/ss367705865 / watchlater / ml… / uid:…".into(),
        secret: false,
        action_id: None,
        visible_when: None,
    })
    .submit_label("打开")
    .cancel_label("取消")
    .build()
}

// ---------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------

pub fn sync_sources(authenticated: bool) -> HostCommand {
    let src = |id: &str, name: &str, subtitle: &str, search: bool, auth: bool| SourceDescriptor {
        id: id.into(),
        name: name.into(),
        subtitle: Some(subtitle.into()),
        icon: Some("video".into()),
        badge: Some("B站".into()),
        supports_search: search,
        requires_auth: auth && !authenticated,
        auth_command_id: auth.then(|| "login".into()),
        configurable: false,
        removable: false,
    };
    HostCommand::SetSources {
        sources: vec![
            src(
                "recommend",
                "哔哩哔哩 · 推荐",
                "个性化推荐与全网视频/番剧/课堂/直播/UP主搜索",
                true,
                false,
            ),
            src(
                "popular",
                "哔哩哔哩 · 热门",
                "综合热门、入站必刷与分区排行榜",
                true,
                false,
            ),
            src(
                "bangumi",
                "哔哩哔哩 · 番剧",
                "追番追剧、番剧国创索引与多季花絮目录",
                true,
                false,
            ),
            src(
                "cheese",
                "哔哩哔哩 · 课堂",
                "精品课程、分类榜单、已购/收藏课程与课堂搜索",
                true,
                false,
            ),
            src(
                "live",
                "哔哩哔哩 · 直播",
                "热门直播与关注开播房间",
                true,
                false,
            ),
            src(
                "dynamic",
                "哔哩哔哩 · 关注",
                "已关注 UP 主最新视频与合集动态",
                false,
                true,
            ),
            src(
                "favorites",
                "哔哩哔哩 · 收藏",
                "云端收藏夹、订阅合集、稍后再看与夹内检索",
                true,
                true,
            ),
            src(
                "history",
                "哔哩哔哩 · 历史",
                "云端观看历史游标浏览（含视频、番剧与课堂）",
                false,
                true,
            ),
        ],
    }
}

pub fn toast(msg: impl Into<String>) -> HostCommand {
    HostCommand::ShowToast {
        message: msg.into(),
    }
}

pub fn refresh_all_sources() -> Vec<HostCommand> {
    [
        "recommend",
        "popular",
        "bangumi",
        "cheese",
        "live",
        "dynamic",
        "favorites",
        "history",
    ]
    .into_iter()
    .map(|sid| HostCommand::RefreshSource {
        source_id: sid.into(),
    })
    .collect()
}

// ---------------------------------------------------------------------------
// Widget helpers
// ---------------------------------------------------------------------------

fn plain_label(text: impl Into<String>, muted: bool) -> Widget {
    styled_label(text, muted, false, None, None)
}

fn styled_label(
    text: impl Into<String>,
    muted: bool,
    bold: bool,
    size: Option<f32>,
    color: Option<Color>,
) -> Widget {
    Widget::Label {
        text: text.into(),
        muted,
        mono: false,
        color,
        size,
        bold,
        visible_when: None,
    }
}

/// Wraps text widgets in a column; Iris boxes top-level modal labels, nested ones stay plain.
fn note(children: Vec<Widget>) -> Widget {
    Widget::Column {
        children,
        gap: Some(4.0),
        visible_when: None,
    }
}

fn button(
    label: impl Into<String>,
    action_id: &str,
    icon: Option<&str>,
    accent: bool,
    tooltip: Option<&str>,
) -> Widget {
    Widget::Button {
        label: label.into(),
        action_id: action_id.to_owned(),
        icon: icon.map(str::to_owned),
        accent,
        color: None,
        disabled: false,
        tooltip: tooltip.map(str::to_owned),
    }
}

fn pill(label: impl Into<String>, action_id: impl Into<String>, accent: bool) -> ButtonSpec {
    ButtonSpec {
        label: label.into(),
        action_id: action_id.into(),
        icon: None,
        accent,
        color: None,
        disabled: false,
        tooltip: None,
    }
}

fn tip(spec: ButtonSpec, tooltip: impl Into<String>) -> ButtonSpec {
    ButtonSpec {
        tooltip: Some(tooltip.into()),
        ..spec
    }
}

fn opt(value: &str, label: &str) -> SelectOption {
    SelectOption {
        value: value.into(),
        label: label.into(),
    }
}

// ---------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------

fn compact_count(n: u64) -> String {
    if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200E}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// One line of display text: control characters become spaces, bidi controls are dropped,
/// runs of spaces collapse, and the result is cut to `max_bytes` on a char boundary.
pub(crate) fn sanitize_single_line(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    let mut prev_space = false;
    for ch in raw.chars() {
        if is_bidi_control(ch) {
            continue;
        }
        let mapped = if ch.is_control() || ch.is_whitespace() {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if prev_space || out.is_empty() {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if out.len() + mapped.len_utf8() > max_bytes {
            break;
        }
        out.push(mapped);
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}
