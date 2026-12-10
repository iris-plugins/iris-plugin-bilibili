//! Declarative UI for `community.bilibili` (Iris v0.0.25 widgets).
//!
//! - Sidebar: a unified header (search / BV input, 「在看 / 发现 / 我的」 switcher, settings)
//!   plus three focused pages so browsing, part picking, favorites, watch history and account
//!   management all happen in place without a pop-up library modal.
//! - Dock: a part / episode badge and a danmaku badge (Iris shows badges when the video is at
//!   least ~760 px wide) plus icon-only toolbar buttons (~620 px and wider).
//! - Modals: only the login modal (QR code polled by a modal timer, or a pasted cookie), the
//!   settings modal, and the direct-open shortcut modal.
//!
//! Every builder stays inside host validation limits (container depth <= 4, <= 512 widgets,
//! valid action ids, built-in icon names) and strips control / bidi characters from upstream
//! text.

use crate::{
    WindowState,
    auth::{PendingQr, Preferences, StoredSession, WatchHistoryEntry},
    catalog::cover_resource,
    library::{
        LibTab, LibraryView, MAX_SIDEBAR_ENTRIES, MODAL_LOGIN, MODAL_SETTINGS, NowPlaying,
        SidebarPage,
    },
    playback::qn_label,
};
use iris_plugin_sdk::{
    api::{
        ButtonSpec, Color, PluginModal, SelectOption, SidebarPanel, SourceEntryKind, StatusBadge,
        ToolbarButton, Widget,
        v2::{
            HostCommand,
            source::{SourceDescriptor, SourceEntry},
        },
    },
    ui::{ModalBuilder, SectionBuilder, SidebarBuilder, StatusBadgeBuilder, ToolbarButtonBuilder},
};

const ALERT_HEX: &str = "#FF6B76";

const LOGIN_MODAL_WIDTH: f32 = 420.0;
const LOGIN_MODAL_MAX_HEIGHT: f32 = 720.0;
const SETTINGS_MODAL_WIDTH: f32 = 520.0;
const SETTINGS_MODAL_MAX_HEIGHT: f32 = 720.0;

/// Poster geometry. Iris renders image captions in 10 px text and wraps them, so each caption
/// line is cut to `caption_units` (ASCII = 1 unit, anything else = 2) to keep posters in a
/// wrapping row at the same two-line height.
#[derive(Clone, Copy)]
struct PosterStyle {
    width: f32,
    aspect: f32,
    caption_units: usize,
}

/// Two wide 16:9 cards per row in the 304-320 px sidebar (2 × 120 + 8 = 248 px).
const SIDEBAR_VIDEO_POSTER: PosterStyle = PosterStyle {
    width: 120.0,
    aspect: 16.0 / 9.0,
    caption_units: 22,
};
/// Three portrait 3:4 season posters per row in the sidebar (3 × 76 + 2 × 8 = 244 px).
const SIDEBAR_SEASON_POSTER: PosterStyle = PosterStyle {
    width: 76.0,
    aspect: 0.75,
    caption_units: 13,
};
const SIDEBAR_POSTER_GAP: f32 = 8.0;
const POSTER_RADIUS: f32 = 6.0;
const NOW_PLAYING_COVER_WIDTH: f32 = 84.0;
/// Sidebar episode rows; the resolver already windows playlists to 48 around the current one.
const MAX_SIDEBAR_PARTS: usize = 48;
const CONTINUE_ROWS_PLAYING: usize = 3;
const CONTINUE_ROWS_IDLE: usize = 4;
const MAX_LOCAL_HISTORY_ROWS: usize = 30;
const MAX_FILTER_PILLS: usize = 8;

const PLACEHOLDER_COVER_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 90"><rect width="160" height="90" fill="#1C1E26"/><path d="M72 32 L94 45 L72 58 Z" fill="#4A4E5C"/></svg>"##;
const FOLDER_COVER_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 90"><rect width="160" height="90" fill="#1C1E26"/><path d="M58 30 h16 l6 6 h22 v26 h-44 Z" fill="#4A4E5C"/></svg>"##;

const SHORTCUT_HINT: &str = "在 Iris「设置 → 快捷键」里可以给哔哩哔哩命令（片库、上一P / 下一P、弹幕）绑定按键，命令面板会显示每条命令的建议按键。";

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

pub(crate) fn build_sidebar(
    session: &StoredSession,
    prefs: &Preferences,
    state: &WindowState,
) -> SidebarPanel {
    let sections = match state.library.page {
        SidebarPage::Watching => watching_page(session, prefs, state),
        SidebarPage::Discover => discover_page(session, &state.library),
        SidebarPage::Mine => mine_page(session, prefs, &state.library),
    };
    let mut panel = SidebarBuilder::new("哔哩哔哩").section(header_section(&state.library));
    for section in sections {
        panel = panel.section(section);
    }
    panel.build()
}

fn header_section(lib: &LibraryView) -> SectionBuilder {
    let page = lib.page;
    let mut section = SectionBuilder::new("")
        .widget(Widget::Input {
            id: "bili_q".into(),
            label: None,
            value: sanitize_single_line(&lib.query, 128),
            placeholder: "搜索，或粘贴 BV 号 / 链接直接播放".into(),
            secret: false,
            action_id: Some("quick_open".into()),
        })
        .button_group(vec![
            tip(
                pill("在看", "page.watching", page == SidebarPage::Watching),
                "正在播放、选集和继续观看",
            ),
            tip(
                pill("发现", "page.discover", page == SidebarPage::Discover),
                "推荐、热门、番剧、直播和搜索",
            ),
            tip(
                pill("我的", "page.mine", page == SidebarPage::Mine),
                "观看记录、动态、收藏和 B站账号",
            ),
            icon_pill(
                "设置",
                "settings",
                "settings",
                false,
                "画质、编码、弹幕和账号",
            ),
        ]);
    if let Some(err) = lib
        .error
        .as_deref()
        .map(|e| sanitize_single_line(e, 200))
        .filter(|e| !e.is_empty())
    {
        section = section.widget(Widget::Row {
            children: vec![
                status_label(format!("加载失败：{err}"), true),
                button("重试", "lib.reload", Some("refresh"), false, None),
            ],
            gap: Some(8.0),
            wrap: false,
        });
    } else if lib.loading {
        section = section.label("加载中…", true, false);
    }
    section
}

// --- 在看 -------------------------------------------------------------------

fn watching_page(
    session: &StoredSession,
    prefs: &Preferences,
    state: &WindowState,
) -> Vec<SectionBuilder> {
    let mut out = Vec::new();
    match state.now_playing.as_ref() {
        Some(np) => {
            out.push(now_playing_section(prefs, np));
            if np.playlist.len() > 1 {
                out.push(parts_section(np));
            }
            if let Some(sec) =
                continue_watching_section(prefs, Some(&np.key), CONTINUE_ROWS_PLAYING)
            {
                out.push(sec);
            }
        }
        None => {
            if let Some(sec) = continue_watching_section(prefs, None, CONTINUE_ROWS_IDLE) {
                out.push(sec);
            }
            out.push(home_preview_section(&state.library));
            if !session.is_authenticated() {
                out.push(login_invite_section());
            }
        }
    }
    out
}

/// "P" for multi-part videos, "集" for seasons, "个" for UGC collections.
fn unit_word(np: &NowPlaying) -> &'static str {
    if np.is_pgc {
        "集"
    } else if np.part_count > 1 && np.playlist.iter().all(|p| p.entry_id.starts_with("ugc:")) {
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
        "集" => format!("第 {} / {} 集", np.part_index, np.part_count),
        _ => format!("{} / {}", np.part_index, np.part_count),
    }
}

fn now_playing_section(prefs: &Preferences, np: &NowPlaying) -> SectionBuilder {
    let series = sanitize_single_line(&np.series_title, 200);
    let title = sanitize_single_line(&np.title, 200);
    let headline = if series.is_empty() { &title } else { &series };
    let mut meta = Vec::new();
    let owner = sanitize_single_line(&np.owner, 64);
    if !owner.is_empty() {
        meta.push(owner);
    }
    if np.is_live || np.part_count > 1 {
        meta.push(position_text(np));
    }
    let mut column = vec![styled_label(
        truncate_chars(headline, 36),
        false,
        true,
        Some(13.0),
        None,
    )];
    if !series.is_empty() && !title.is_empty() && title != series && np.part_count > 1 {
        column.push(plain_label(truncate_chars(&title, 36), false));
    }
    if !meta.is_empty() {
        column.push(plain_label(meta.join(" · "), true));
    }
    let card = Widget::Row {
        children: vec![
            cover_image(
                &np.cover,
                NOW_PLAYING_COVER_WIDTH,
                16.0 / 9.0,
                None,
                (np.playlist.len() > 1).then(|| "focus_parts".to_owned()),
            ),
            Widget::Column {
                children: column,
                gap: Some(4.0),
            },
        ],
        gap: Some(10.0),
        wrap: false,
    };

    let mut buttons = Vec::new();
    if !np.is_live && np.playlist.len() > 1 {
        let unit = unit_word(np);
        let (prev, next) = match unit {
            "P" => ("上一P", "下一P"),
            "集" => ("上一集", "下一集"),
            _ => ("上一个", "下一个"),
        };
        buttons.push(ButtonSpec {
            disabled: np.neighbor(-1).is_none(),
            ..icon_pill(prev, "prev_part", "prev", false, prev)
        });
        buttons.push(ButtonSpec {
            disabled: np.neighbor(1).is_none(),
            ..icon_pill(next, "next_part", "next", true, next)
        });
    }
    if !np.is_live {
        buttons.push(tip(
            pill(
                if prefs.danmaku_enabled {
                    "弹幕 开"
                } else {
                    "弹幕 关"
                },
                "toggle_danmaku",
                prefs.danmaku_enabled,
            ),
            "开关哔哩哔哩弹幕",
        ));
        buttons.push(icon_pill(
            "刷新弹幕",
            "reload_danmaku",
            "refresh",
            false,
            "重新加载这个视频的弹幕和字幕",
        ));
    }
    let mut section = SectionBuilder::new("正在播放").widget(card);
    if !buttons.is_empty() {
        section = section.button_group(buttons);
    }
    section
}

fn parts_section(np: &NowPlaying) -> SectionBuilder {
    let heading = match unit_word(np) {
        "P" => format!("分P（{}）", np.part_count),
        "集" => format!("选集（{}）", np.part_count),
        _ => format!("合集（{}）", np.part_count),
    };
    let mut section = SectionBuilder::new(heading).collapsible(true);
    for (idx, entry) in np.playlist.iter().enumerate().take(MAX_SIDEBAR_PARTS) {
        let active = np.current == Some(idx);
        section = section.widget(Widget::ListItem {
            id: format!("bili_part_{idx}"),
            title: truncate_chars(&sanitize_single_line(&entry.title, 200), 48),
            subtitle: None,
            badge: active.then(|| "播放中".to_owned()),
            active,
            action_id: format!("part.{}.{idx}", np.serial),
            thumbnail: None,
            badge_color: None,
            secondary_action: None,
        });
    }
    section
}

fn continue_watching_section(
    prefs: &Preferences,
    skip_key: Option<&str>,
    max_rows: usize,
) -> Option<SectionBuilder> {
    let entries: Vec<(usize, &WatchHistoryEntry)> = prefs
        .history
        .iter()
        .enumerate()
        .filter(|(_, h)| skip_key != Some(h.key.as_str()))
        .collect();
    if entries.is_empty() {
        return None;
    }
    let mut section = SectionBuilder::new("继续观看");
    for (idx, entry) in entries.iter().take(max_rows) {
        section = section.widget(history_list_item("bili_cw", *idx, entry));
    }
    if entries.len() > max_rows {
        section = section.button_group(vec![pill(
            format!("全部记录 · {}", prefs.history.len()),
            "mine.local",
            false,
        )]);
    }
    Some(section)
}

fn home_preview_section(lib: &LibraryView) -> SectionBuilder {
    let mut section = SectionBuilder::new("推荐视频");
    let posters: Vec<Widget> = lib
        .home_preview
        .iter()
        .enumerate()
        .take(6)
        .map(|(idx, entry)| {
            entry_poster(entry, format!("home.open.{}.{idx}", lib.home_preview_gen))
        })
        .collect();
    if posters.is_empty() {
        let hint = if lib.loading {
            "正在加载首页推荐…"
        } else {
            "点「更多视频」或「换一批」浏览 B站推荐内容。"
        };
        section = section.label(hint, true, false);
    } else {
        section = section.widget(Widget::Row {
            children: posters,
            gap: Some(SIDEBAR_POSTER_GAP),
            wrap: true,
        });
    }
    section.button_group(vec![
        tip(pill("换一批", "lib.home.refresh", false), "刷新首页推荐"),
        tip(
            pill("更多视频", "page.discover", false),
            "去「发现」看推荐、热门、番剧和直播",
        ),
    ])
}

fn login_invite_section() -> SectionBuilder {
    SectionBuilder::new("登录哔哩哔哩")
        .label(
            "登录后可看 1080P+ 高画质、关注动态、收藏夹，并自动同步云端观看进度。",
            true,
            false,
        )
        .button_group(vec![tip(
            pill("扫码登录", "login", true),
            "用哔哩哔哩手机 App 扫码登录",
        )])
}

// --- 发现 -------------------------------------------------------------------

fn discover_page(session: &StoredSession, lib: &LibraryView) -> Vec<SectionBuilder> {
    let mut section = SectionBuilder::new("发现");
    let folder = lib.folder();
    if let Some(crumb) = folder {
        section = section.widget(folder_header(crumb));
    } else {
        let mut tabs: Vec<ButtonSpec> = LibTab::DISCOVER_TABS
            .iter()
            .map(|tab| {
                pill(
                    tab.label(),
                    format!("lib.tab.{}", tab.key()),
                    *tab == lib.tab,
                )
            })
            .collect();
        if lib.tab == LibTab::Search {
            tabs.push(pill("搜索结果", "lib.tab.search", true));
        }
        section = section.button_group(tabs);
    }
    if lib.tab == LibTab::Search && folder.is_none() {
        let q = sanitize_single_line(&lib.query, 64);
        if !q.is_empty() {
            section = section.widget(Widget::Row {
                children: vec![
                    plain_label(format!("「{}」的结果", truncate_chars(&q, 14)), true),
                    button(
                        "清除",
                        "lib.search.clear",
                        None,
                        false,
                        Some("清除搜索，回到推荐"),
                    ),
                ],
                gap: Some(8.0),
                wrap: false,
            });
        }
    }
    for widget in feed_body_widgets(lib, session.is_authenticated(), true) {
        section = section.widget(widget);
    }
    vec![section]
}

// --- 我的 -------------------------------------------------------------------

fn mine_page(
    session: &StoredSession,
    prefs: &Preferences,
    lib: &LibraryView,
) -> Vec<SectionBuilder> {
    let auth = session.is_authenticated();
    let mut section = SectionBuilder::new("我的");
    if let Some(crumb) = lib.folder() {
        section = section.widget(folder_header(crumb));
    } else {
        let local_active = lib.mine_local;
        let tabs = vec![
            pill(
                format!("本机 · {}", prefs.history.len()),
                "mine.local",
                local_active,
            ),
            pill(
                "动态",
                "lib.tab.dynamic",
                !local_active && lib.tab == LibTab::Dynamic,
            ),
            pill(
                "收藏",
                "lib.tab.favorites",
                !local_active && lib.tab == LibTab::Favorites,
            ),
            pill(
                "云端历史",
                "lib.tab.history",
                !local_active && lib.tab == LibTab::History,
            ),
        ];
        section = section.button_group(tabs);
    }
    if lib.mine_local && lib.folder().is_none() {
        if prefs.history.is_empty() {
            section = section.label("还没有本机观看记录。", true, false);
        } else {
            for (idx, entry) in prefs
                .history
                .iter()
                .enumerate()
                .take(MAX_LOCAL_HISTORY_ROWS)
            {
                section = section.widget(history_list_item("bili_hist", idx, entry));
            }
            section = section.widget(button(
                "清空本机观看记录",
                "hist.clear",
                None,
                false,
                Some("清空本机保存的 B站观看进度，不影响 B站云端历史"),
            ));
        }
    } else {
        for widget in feed_body_widgets(lib, auth, false) {
            section = section.widget(widget);
        }
    }
    vec![account_section(session), section]
}

fn folder_header(crumb: &crate::library::Crumb) -> Widget {
    let mut header = vec![button("返回", "lib.back", Some("prev"), false, None)];
    if crumb.id.starts_with("ss:") {
        header.push(button(
            "从头播放",
            "lib.playall",
            Some("play"),
            true,
            Some("从第一集开始播放，全部剧集会进入播放列表"),
        ));
    }
    header.push(styled_label(
        truncate_chars(&crumb.title, 22),
        false,
        true,
        Some(12.0),
        None,
    ));
    Widget::Row {
        children: header,
        gap: Some(6.0),
        wrap: true,
    }
}

fn feed_body_widgets(lib: &LibraryView, authenticated: bool, show_login_btn: bool) -> Vec<Widget> {
    let mut out = Vec::new();
    let at_root = lib.folder().is_none();
    if at_root && lib.tab.requires_login() && !authenticated {
        let msg = if show_login_btn {
            format!("登录后可查看你的{}。", lib.tab.label())
        } else {
            format!(
                "登录后可查看你的{}，请点上方「扫码登录」。",
                lib.tab.label()
            )
        };
        out.push(plain_label(msg, true));
        if show_login_btn {
            out.push(button("扫码登录", "login", None, true, None));
        }
        return out;
    }
    if let Some(hint) = lib
        .auth_hint
        .as_deref()
        .map(|h| sanitize_single_line(h, 200))
        .filter(|h| !h.is_empty())
    {
        out.push(plain_label(hint, true));
        if show_login_btn {
            out.push(button("扫码登录", "login", None, true, None));
        }
    }

    for (fi, filter) in lib.page_filters.iter().enumerate() {
        if filter.options.len() < 2 {
            continue;
        }
        let selected = lib
            .filters
            .get(&filter.id)
            .or(filter.selected.as_ref())
            .map(String::as_str);
        let buttons = filter
            .options
            .iter()
            .enumerate()
            .take(MAX_FILTER_PILLS)
            .map(|(oi, option)| {
                pill(
                    sanitize_single_line(&option.label, 24),
                    format!("lib.f.{fi}.{oi}"),
                    selected == Some(option.value.as_str()),
                )
            })
            .collect();
        out.push(Widget::ButtonGroup { buttons });
    }

    let posters: Vec<Widget> = lib
        .entries
        .iter()
        .enumerate()
        .take(MAX_SIDEBAR_ENTRIES)
        .map(|(idx, entry)| entry_poster(entry, format!("lib.open.{}.{idx}", lib.list_gen)))
        .collect();
    if posters.is_empty() {
        if !lib.loading && lib.error.is_none() && lib.auth_hint.is_none() {
            let hint = if lib.search_pending() {
                "在上方输入框输入关键词按回车搜索。"
            } else if lib.tab == LibTab::Search {
                "没有找到相关内容，换个关键词或类型试试。"
            } else {
                "这里暂时没有内容。"
            };
            out.push(plain_label(hint, true));
            if lib.loaded && !lib.search_pending() {
                out.push(button("刷新", "lib.reload", Some("refresh"), false, None));
            }
        }
        return out;
    }
    out.push(Widget::Row {
        children: posters,
        gap: Some(SIDEBAR_POSTER_GAP),
        wrap: true,
    });
    if !lib.loading && lib.next_page.is_some() {
        out.push(button("加载更多", "lib.more", None, false, None));
    }
    out
}

fn history_list_item(prefix: &str, idx: usize, entry: &WatchHistoryEntry) -> Widget {
    let mut sub_parts = Vec::new();
    if entry.position_secs >= 5 {
        sub_parts.push(format!(
            "看到 {}",
            format_duration(entry.position_secs as f64)
        ));
    }
    let owner = sanitize_single_line(&entry.owner, 48);
    if !owner.is_empty() {
        sub_parts.push(owner);
    }
    let badge = if entry.part_count > 1 {
        Some(format!("P{}/{}", entry.part_index.max(1), entry.part_count))
    } else if entry.duration_secs > 0 {
        Some(format_duration(entry.duration_secs as f64))
    } else {
        None
    };
    Widget::ListItem {
        id: format!("{prefix}_{idx}"),
        title: truncate_chars(
            &sanitize_single_line(
                if entry.title.is_empty() {
                    &entry.entry_id
                } else {
                    &entry.title
                },
                160,
            ),
            40,
        ),
        subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
        badge,
        active: false,
        action_id: format!("hist.open.{idx}"),
        thumbnail: cover_resource(Some(&entry.cover)),
        badge_color: None,
        secondary_action: None,
    }
}

fn entry_poster(entry: &SourceEntry, action_id: String) -> Widget {
    let is_season = entry.id.starts_with("ss:");
    let style = if is_season {
        SIDEBAR_SEASON_POSTER
    } else {
        SIDEBAR_VIDEO_POSTER
    };
    let mut meta = entry
        .subtitle
        .as_deref()
        .map(|s| sanitize_single_line(s, 96))
        .unwrap_or_default();
    if let Some(duration) = entry.duration.filter(|d| *d >= 1.0)
        && entry.kind == SourceEntryKind::Video
    {
        let text = format_duration(duration);
        meta = if meta.is_empty() {
            text
        } else {
            format!("{text} · {meta}")
        };
    }
    let caption = format!(
        "{}\n{}",
        caption_line(&sanitize_single_line(&entry.name, 160), style.caption_units),
        caption_line(&meta, style.caption_units)
    );
    let mut remote = entry.thumbnail.clone();
    if is_season && let Some(thumb) = remote.as_mut() {
        thumb.url = thumb.url.replace("@320w_180h_1c", "@240w_320h_1c");
    }
    let svg = remote.is_none().then(|| {
        if entry.id.starts_with("fav:") {
            FOLDER_COVER_SVG.to_owned()
        } else {
            PLACEHOLDER_COVER_SVG.to_owned()
        }
    });
    Widget::Image {
        remote,
        svg,
        width: Some(style.width),
        height: None,
        aspect_ratio: Some(style.aspect),
        radius: Some(POSTER_RADIUS),
        caption: Some(caption),
        action_id: Some(action_id),
    }
}

fn account_section(session: &StoredSession) -> SectionBuilder {
    let section = SectionBuilder::new("B站账号");
    if !session.is_authenticated() {
        return section
            .label(
                "登录后可以看 1080P 以上画质、关注动态、收藏夹和云端历史。",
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
        })
        .button_group(vec![
            tip(pill("切换账号", "login", false), "重新扫码登录另一个账号"),
            tip(
                pill("退出登录", "logout", false),
                "退出并清除本机保存的凭据",
            ),
        ])
}

pub(crate) fn build_statuses(prefs: &Preferences, state: &WindowState) -> Vec<StatusBadge> {
    let Some(np) = state.now_playing.as_ref() else {
        return vec![
            StatusBadgeBuilder::new("bili_np", "哔哩哔哩")
                .tooltip("打开哔哩哔哩发现页")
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
    let mut badges = Vec::with_capacity(2);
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
        format!("弹幕 {}", compact_count(state.danmaku.len()))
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
    badges
}

pub(crate) fn build_toolbar(prefs: &Preferences, state: &WindowState) -> Vec<ToolbarButton> {
    let np = state.now_playing.as_ref().filter(|np| !np.is_live);
    let has_parts = np.is_some_and(|np| np.playlist.len() > 1);
    let mut buttons = vec![
        ToolbarButtonBuilder::new("bili_tb_lib", "发现", "library")
            .icon("filmstrip")
            .tooltip("在侧栏打开哔哩哔哩发现页")
            .build(),
    ];
    if has_parts {
        buttons.push(
            ToolbarButtonBuilder::new("bili_tb_prev", "上一个", "prev_part")
                .icon("prev")
                .tooltip("上一P / 上一集")
                .build(),
        );
        buttons.push(
            ToolbarButtonBuilder::new("bili_tb_next", "下一个", "next_part")
                .icon("next")
                .accent(true)
                .tooltip("下一P / 下一集")
                .build(),
        );
        buttons.push(
            ToolbarButtonBuilder::new("bili_tb_parts", "选集", "focus_parts")
                .icon("layers")
                .tooltip("在侧栏查看全部分P / 选集")
                .build(),
        );
    }
    if np.is_some() {
        buttons.push(
            ToolbarButtonBuilder::new("bili_tb_dm", "弹幕", "toggle_danmaku")
                .icon("subtitles")
                .active(prefs.danmaku_enabled)
                .accent(prefs.danmaku_enabled)
                .tooltip(if prefs.danmaku_enabled {
                    "关闭弹幕"
                } else {
                    "打开弹幕"
                })
                .build(),
        );
    }
    buttons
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
    modal
        .divider()
        .widget(Widget::Select {
            id: "preferred_qn".into(),
            label: Some("最高画质（实际以账号权限为准）".into()),
            selected: prefs.preferred_qn.to_string(),
            options: qn_options(prefs.preferred_qn),
            action_id: Some("set_preferred_qn".into()),
        })
        .widget(Widget::Select {
            id: "preferred_codec".into(),
            label: Some("首选视频编码".into()),
            selected: prefs.preferred_codec.clone(),
            options: vec![
                opt("hevc", "HEVC（体积小，推荐）"),
                opt("av1", "AV1"),
                opt("avc", "AVC（兼容性最好）"),
            ],
            action_id: Some("set_preferred_codec".into()),
        })
        .divider()
        .widget(Widget::Toggle {
            id: "danmaku_enabled".into(),
            label: "显示弹幕".into(),
            checked: prefs.danmaku_enabled,
            action_id: Some("set_danmaku_enabled".into()),
        })
        .widget(Widget::Slider {
            id: "danmaku_opacity".into(),
            label: "弹幕不透明度".into(),
            value: f64::from(prefs.danmaku_opacity),
            min: 20.0,
            max: 100.0,
            step: 5.0,
            unit: Some("%".into()),
            action_id: "set_danmaku_opacity".into(),
        })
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
    ModalBuilder::new("bili.open_target", "打开哔哩哔哩视频 / 番剧 / 直播")
        .subtitle("支持 BV 号、av 号、ep / ss 号、live:房间号，以及 bilibili.com / b23.tv 链接")
        .width(LOGIN_MODAL_WIDTH)
        .widget(Widget::Input {
            id: "target".into(),
            label: None,
            value: String::new(),
            placeholder: "BV1xx411c7mD / ep123456 / live:6 / https://b23.tv/…".into(),
            secret: false,
            action_id: None,
        })
        .submit_label("播放")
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
                "B站 · 首页推荐",
                "个性化推荐与全网视频/番剧/直播搜索",
                true,
                false,
            ),
            src(
                "popular",
                "B站 · 热门与排行",
                "综合热门、入站必刷与分区排行榜",
                true,
                false,
            ),
            src(
                "dynamic",
                "B站 · 关注动态",
                "已关注 UP 主最新视频动态",
                false,
                true,
            ),
            src(
                "favorites",
                "B站 · 我的收藏",
                "云端收藏夹列表与夹内检索",
                true,
                true,
            ),
            src(
                "bangumi",
                "B站 · 番剧与影视",
                "追番追剧与番剧国创索引",
                true,
                false,
            ),
            src(
                "history",
                "B站 · 观看历史",
                "云端观看历史游标浏览",
                false,
                true,
            ),
            src(
                "live",
                "B站 · 哔哩直播",
                "热门直播与关注开播房间",
                true,
                false,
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
        "dynamic",
        "favorites",
        "bangumi",
        "history",
        "live",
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

fn cover_image(
    url: &str,
    width: f32,
    aspect: f32,
    caption: Option<String>,
    action_id: Option<String>,
) -> Widget {
    let remote = cover_resource(Some(url));
    let svg = remote.is_none().then(|| PLACEHOLDER_COVER_SVG.to_owned());
    Widget::Image {
        remote,
        svg,
        width: Some(width),
        height: None,
        aspect_ratio: Some(aspect),
        radius: Some(POSTER_RADIUS),
        caption,
        action_id,
    }
}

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
    }
}

fn status_label(text: impl Into<String>, alert: bool) -> Widget {
    styled_label(
        text,
        !alert,
        false,
        None,
        alert.then(|| Color::Hex(ALERT_HEX.to_owned())),
    )
}

/// Wraps text widgets in a column; Iris boxes top-level modal labels, nested ones stay plain.
fn note(children: Vec<Widget>) -> Widget {
    Widget::Column {
        children,
        gap: Some(4.0),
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

fn icon_pill(label: &str, action_id: &str, icon: &str, accent: bool, tooltip: &str) -> ButtonSpec {
    ButtonSpec {
        icon: Some(icon.to_owned()),
        ..tip(pill(label, action_id, accent), tooltip)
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

fn format_duration(secs: f64) -> String {
    let total = secs.round() as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn compact_count(n: usize) -> String {
    if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

fn caption_line(text: &str, max_units: usize) -> String {
    let units = |c: char| if c.is_ascii() { 1 } else { 2 };
    if text.chars().map(units).sum::<usize>() <= max_units {
        return text.to_owned();
    }
    let budget = max_units.saturating_sub(2);
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        let u = units(c);
        if used + u > budget {
            break;
        }
        used += u;
        out.push(c);
    }
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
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

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
