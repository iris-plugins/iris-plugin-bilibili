//! Video/season/live/user card parsers, inline row actions, source filters,
//! cover thumbnail helpers, and text/progress formatting.

use crate::{
    auth::{REFERER, USER_AGENT, sanitize_text},
    route::{FolderNode, FolderRoute, sanitize_badge},
    wbi,
};
use iris_plugin_sdk::api::{
    SelectOption, SourceEntryKind, is_valid_id,
    v2::{
        WireU64,
        source::{EntryActionSpec, SourceEntry, SourceFilter},
        stream::RemoteResource,
    },
};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Shared Inline Row Action Builders (SHARED ACTION ID CONTRACT, <= 3 per row)
// ---------------------------------------------------------------------------

pub(crate) fn action_open_directory() -> EntryActionSpec {
    EntryActionSpec {
        id: "open_directory".into(),
        label: "查看合集 / 目录".into(),
        icon: Some("layers".into()),
    }
}

pub(crate) fn action_open_season(mid: u64, season_id: u64) -> Option<EntryActionSpec> {
    if season_id == 0 {
        return None;
    }
    let id = format!("open_season_{mid}_{season_id}");
    is_valid_id(&id).then(|| EntryActionSpec {
        id,
        label: "查看所属合集".into(),
        icon: Some("layers".into()),
    })
}

pub(crate) fn action_open_pages(bvid: &str) -> Option<EntryActionSpec> {
    let clean = wbi::normalize_bvid(bvid)?;
    let id = format!("open_pages_{clean}");
    is_valid_id(&id).then(|| EntryActionSpec {
        id,
        label: "查看分P目录".into(),
        icon: Some("folder-open".into()),
    })
}

pub(crate) fn action_open_space(mid: u64) -> Option<EntryActionSpec> {
    if mid == 0 {
        return None;
    }
    let id = format!("open_space_{mid}");
    is_valid_id(&id).then(|| EntryActionSpec {
        id,
        label: "UP主空间".into(),
        icon: Some("globe".into()),
    })
}

pub(crate) fn action_copy_link() -> EntryActionSpec {
    EntryActionSpec {
        id: "copy_link".into(),
        label: "复制链接".into(),
        icon: Some("link".into()),
    }
}

/// Builds up to 3 deduplicated inline actions for a video/multi-P card.
pub(crate) fn video_card_actions(
    bvid: Option<&str>,
    videos: u64,
    up_mid: Option<u64>,
    season_id: Option<u64>,
    in_season_dir: bool,
) -> Vec<EntryActionSpec> {
    let mut actions = Vec::with_capacity(3);
    let mid = up_mid.unwrap_or(0);
    if videos > 1
        && let Some(bv) = bvid
        && let Some(act) = action_open_pages(bv)
    {
        actions.push(act);
    } else if !in_season_dir {
        if let Some(sid) = season_id.filter(|&v| v > 0)
            && let Some(act) = action_open_season(mid, sid)
        {
            actions.push(act);
        } else {
            actions.push(action_open_directory());
        }
    }
    if let Some(act) = action_open_space(mid) {
        actions.push(act);
    }
    if actions.len() < 3 {
        actions.push(action_copy_link());
    }
    actions.truncate(3);
    actions
}

// ---------------------------------------------------------------------------
// Subfolder Search Matcher & Watch Progress Helpers
// ---------------------------------------------------------------------------

/// Case-insensitive multi-token matcher for `SourceBrowse.query` inside subfolders.
pub(crate) fn matches_subfolder_query(entry: &SourceEntry, query: Option<&str>) -> bool {
    let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let name_l = entry.name.to_lowercase();
    let sub_l = entry.subtitle.as_deref().unwrap_or("").to_lowercase();
    let badge_l = entry.badge.as_deref().unwrap_or("").to_lowercase();
    let desc_l = entry.description.as_deref().unwrap_or("").to_lowercase();
    let id_l = entry.id.to_lowercase();
    q.split_whitespace().all(|tok| {
        let t = tok.to_lowercase();
        name_l.contains(&t)
            || sub_l.contains(&t)
            || badge_l.contains(&t)
            || desc_l.contains(&t)
            || id_l.contains(&t)
    })
}

pub(crate) fn compute_watched_ratio(progress: i64, duration_secs: Option<f64>) -> Option<f32> {
    if progress < 0 {
        return Some(1.0);
    }
    if progress > 0
        && let Some(dur) = duration_secs.filter(|&d| d.is_finite() && d > 0.0)
    {
        return Some(((progress as f64 / dur) as f32).clamp(0.0, 1.0));
    }
    None
}

pub(crate) fn format_watch_progress(progress: i64) -> Option<String> {
    if progress < 0 {
        Some("已看完".to_owned())
    } else if progress >= 5 {
        let p = progress as u64;
        let (h, m, s) = (p / 3600, (p / 60) % 60, p % 60);
        Some(if h > 0 {
            format!("看到 {h}:{m:02}:{s:02}")
        } else {
            format!("看到 {m}:{s:02}")
        })
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Card Parsers
// ---------------------------------------------------------------------------

pub(super) fn parse_video_card(item: &Value) -> Option<SourceEntry> {
    parse_video_card_in_parent(item, None)
}

pub(crate) fn parse_video_card_in_parent(
    item: &Value,
    parent_route: Option<&FolderRoute>,
) -> Option<SourceEntry> {
    let raw_bvid = item
        .get("bvid")
        .or_else(|| item.get("bv_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let bvid = wbi::normalize_bvid(raw_bvid).unwrap_or_else(|| raw_bvid.to_owned());
    let title = strip_em(item.get("title").and_then(Value::as_str).unwrap_or(&bvid));
    let owner = item
        .pointer("/owner/name")
        .or_else(|| item.pointer("/upper/name"))
        .or_else(|| item.get("author"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let up_mid = item
        .pointer("/owner/mid")
        .or_else(|| item.pointer("/upper/mid"))
        .or_else(|| item.get("mid"))
        .or_else(|| item.get("upMid"))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0);
    let season_id = item
        .get("season_id")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0);
    let views = item
        .pointer("/stat/view")
        .and_then(Value::as_u64)
        .or_else(|| item.get("play").and_then(Value::as_u64))
        .or_else(|| item.pointer("/stat/play").and_then(Value::as_u64))
        .or_else(|| item.pointer("/cnt_info/play").and_then(Value::as_u64));
    let views_text = if views.is_none() {
        item.pointer("/stat/play")
            .or_else(|| item.get("play"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "-")
    } else {
        None
    };
    let videos = item
        .get("videos")
        .or_else(|| item.get("page"))
        .and_then(Value::as_u64)
        .or_else(|| {
            item.get("pages")
                .and_then(Value::as_array)
                .map(|a| a.len() as u64)
        })
        .unwrap_or(1);
    let duration = item
        .get("duration")
        .and_then(Value::as_f64)
        .or_else(|| {
            item.get("duration")
                .and_then(Value::as_str)
                .and_then(parse_mm_ss)
        })
        .or_else(|| {
            item.get("length")
                .and_then(Value::as_str)
                .and_then(parse_mm_ss)
        })
        .or_else(|| {
            item.get("duration_text")
                .and_then(Value::as_str)
                .and_then(parse_mm_ss)
        });
    let progress = item
        .get("playback_position")
        .or_else(|| item.get("progress"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let watched_ratio = if videos > 1 {
        None
    } else {
        compute_watched_ratio(progress, duration)
    };
    let mut sub_parts = Vec::new();
    if !owner.is_empty() {
        sub_parts.push(owner.to_owned());
    }
    if let Some(v) = views {
        sub_parts.push(format!("{}播放", format_count(v)));
    } else if let Some(text) = views_text {
        if let Ok(parsed_n) = text.parse::<u64>() {
            sub_parts.push(format!("{}播放", format_count(parsed_n)));
        } else if text.ends_with("播放") {
            sub_parts.push(text.to_owned());
        } else {
            sub_parts.push(format!("{text}播放"));
        }
    }
    if videos > 1 {
        sub_parts.push(format!("{videos}P"));
    }
    if let Some(p_txt) = format_watch_progress(progress) {
        sub_parts.push(p_txt);
    }

    let is_multi_p = videos > 1;
    let id = if is_multi_p {
        match parent_route {
            Some(parent) => parent
                .child(FolderNode::UgcPages { bvid: bvid.clone() }, &title)
                .encode(),
            None => format!("ugc:{bvid}"),
        }
    } else {
        bvid.clone()
    };
    let badge = if is_multi_p {
        sanitize_badge(&format!("{videos}P"))
    } else if season_id.is_some() {
        sanitize_badge("合集")
    } else {
        None
    };
    let desc = item
        .get("desc")
        .or_else(|| item.get("description"))
        .and_then(Value::as_str)
        .map(|s| sanitize_text(s, 512))
        .filter(|s| !s.is_empty());

    let in_season_dir = parent_route.is_some_and(|r| {
        matches!(
            r.leaf(),
            FolderNode::UgcSeason { .. } | FolderNode::UgcSeasonSection { .. }
        )
    });
    let actions = video_card_actions(Some(&bvid), videos, up_mid, season_id, in_season_dir);

    Some(SourceEntry {
        details: None,
        playback_id: None,
        badge,
        description: desc,
        watched_ratio,
        actions,
        playable_folder: is_multi_p,
        id,
        name: title,
        kind: if is_multi_p {
            SourceEntryKind::Folder
        } else {
            SourceEntryKind::Video
        },
        size: None,
        modified_secs: item
            .get("pubdate")
            .or_else(|| item.get("pubtime"))
            .or_else(|| item.get("created"))
            .and_then(Value::as_u64)
            .filter(|&v| v > 0)
            .map(WireU64),
        duration,
        subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
        variants: Vec::new(),
        thumbnail: cover_resource(
            item.get("pic")
                .or_else(|| item.get("cover"))
                .and_then(Value::as_str),
        ),
    })
}

pub(crate) fn parse_bili_user_card(item: &Value) -> Option<SourceEntry> {
    let mid = item.get("mid").and_then(Value::as_u64).filter(|&v| v > 0)?;
    let uname = strip_em(item.get("uname").and_then(Value::as_str).unwrap_or("UP主"));
    let fans = item.get("fans").and_then(Value::as_u64).unwrap_or(0);
    let videos = item.get("videos").and_then(Value::as_u64).unwrap_or(0);
    let usign = item.get("usign").and_then(Value::as_str).unwrap_or("");
    let verify_desc = item
        .pointer("/official_verify/desc")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let mut sub_parts = vec![
        format!("{}粉丝", format_count(fans)),
        format!("{videos}投稿"),
    ];
    if !verify_desc.is_empty() {
        sub_parts.push(verify_desc.to_owned());
    }
    let route = FolderRoute::root(FolderNode::Space { mid }, &uname);
    Some(SourceEntry {
        details: None,
        playback_id: None,
        badge: sanitize_badge("UP主"),
        description: (!usign.trim().is_empty()).then(|| sanitize_text(usign, 512)),
        watched_ratio: None,
        actions: vec![action_copy_link()],
        playable_folder: true,
        id: route.encode(),
        name: uname,
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: Some(sub_parts.join(" · ")),
        variants: Vec::new(),
        thumbnail: cover_resource(item.get("upic").and_then(Value::as_str)),
    })
}

pub(super) fn parse_search_item(search_type: &str, item: &Value) -> Option<SourceEntry> {
    match search_type {
        "bili_user" => parse_bili_user_card(item),
        "media_bangumi" | "media_ft" => parse_season_folder(item),
        "live_room" => {
            let room_id = item.get("roomid").and_then(Value::as_u64)?;
            let title = strip_em(
                item.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("直播间"),
            );
            let uname = item.get("uname").and_then(Value::as_str).unwrap_or("");
            let uid = item.get("uid").and_then(Value::as_u64).unwrap_or(0);
            let mut actions = Vec::new();
            if let Some(act) = action_open_space(uid) {
                actions.push(act);
            }
            actions.push(action_copy_link());
            Some(SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("直播"),
                description: None,
                watched_ratio: None,
                actions,
                playable_folder: false,
                id: format!("live:{room_id}"),
                name: title,
                kind: SourceEntryKind::Video,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: (!uname.is_empty()).then(|| uname.to_owned()),
                variants: Vec::new(),
                thumbnail: cover_resource(
                    item.get("user_cover")
                        .or_else(|| item.get("cover"))
                        .and_then(Value::as_str),
                ),
            })
        }
        _ => parse_video_card(item),
    }
}

pub(super) fn parse_season_folder(item: &Value) -> Option<SourceEntry> {
    let season_id = item.get("season_id").and_then(Value::as_u64)?;
    let title = strip_em(
        item.get("title")
            .or_else(|| item.get("season_title"))
            .and_then(Value::as_str)
            .unwrap_or("番剧"),
    );
    let progress = item
        .get("new_ep")
        .and_then(|v| v.get("index_show"))
        .or_else(|| item.get("index_show"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let badge_raw = item.get("badge").and_then(Value::as_str).unwrap_or("");
    let subtitle = match (badge_raw.is_empty(), progress.is_empty()) {
        (false, false) => Some(format!("{badge_raw} · {progress}")),
        (false, true) => Some(badge_raw.to_owned()),
        (true, false) => Some(progress.to_owned()),
        (true, true) => None,
    };
    Some(SourceEntry {
        details: None,
        playback_id: None,
        badge: sanitize_badge(badge_raw),
        description: item
            .get("desc")
            .or_else(|| item.get("evaluate"))
            .and_then(Value::as_str)
            .map(|s| sanitize_text(s, 512))
            .filter(|s| !s.is_empty()),
        watched_ratio: None,
        actions: vec![action_copy_link()],
        playable_folder: true,
        id: format!("ss:{season_id}"),
        name: title,
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle,
        variants: Vec::new(),
        thumbnail: cover_resource(item.get("cover").and_then(Value::as_str)),
    })
}

// ---------------------------------------------------------------------------
// SourceFilter Builders (No duplicate "不限" / "全部" options; strict selected validation)
// ---------------------------------------------------------------------------

pub(crate) fn sanitize_filter_selection(mut filter: SourceFilter) -> SourceFilter {
    if let Some(sel) = filter.selected.as_deref()
        && !filter.options.iter().any(|o| o.value == sel)
    {
        filter.selected = None;
    }
    filter
}

pub(super) fn bangumi_filter(selected: &str, authenticated: bool) -> SourceFilter {
    let mut options = Vec::new();
    if authenticated {
        options.push(opt("follow_1", "我的追番"));
        options.push(opt("follow_2", "我的追剧"));
    }
    options.push(opt("index_1", "热门番剧"));
    options.push(opt("index_4", "热门国创"));
    sanitize_filter_selection(SourceFilter {
        required: false,
        id: "tab".into(),
        label: "分类".into(),
        selected: Some(selected.into()),
        options,
    })
}

pub(crate) fn favorites_filter(selected: Option<&str>) -> SourceFilter {
    sanitize_filter_selection(SourceFilter {
        required: false,
        id: "tab".into(),
        label: "分类".into(),
        selected: selected.map(str::to_owned),
        options: vec![
            opt("collected", "订阅合集与收藏"),
            opt("created", "创建的收藏夹"),
            opt("watchlater", "稍后再看"),
        ],
    })
}

pub(crate) fn cheese_root_filter(selected: Option<&str>) -> SourceFilter {
    let mut options = vec![
        opt("hot", "热门榜单"),
        opt("paid", "已购课程"),
        opt("fav", "收藏课程"),
        opt("cat_95", "通识科普"),
        opt("cat_94", "兴趣生活"),
        opt("cat_93", "语言学习"),
        opt("cat_88", "考研"),
        opt("cat_136", "摄影"),
        opt("cat_142", "人文历史"),
        opt("cat_144", "商业财经"),
    ];
    if let Some(sel) = selected
        && let Some(cat_id) = parse_cheese_cat_tab(sel)
    {
        let canonical = format!("cat_{cat_id}");
        if !options
            .iter()
            .any(|o| o.value == sel || o.value == canonical)
        {
            options.push(opt(sel, &format!("分类 {cat_id}")));
        }
    }
    sanitize_filter_selection(SourceFilter {
        required: false,
        id: "tab".into(),
        label: "栏目".into(),
        selected: selected.map(str::to_owned),
        options,
    })
}

pub(crate) fn parse_cheese_cat_tab(tab: &str) -> Option<i64> {
    tab.strip_prefix("cat_").unwrap_or(tab).parse::<i64>().ok()
}

pub(crate) fn search_type_filter(source_id: &str, selected: Option<&str>) -> SourceFilter {
    let mut options = Vec::new();
    if matches!(source_id, "bangumi" | "live") {
        options.push(opt("video", "视频"));
    }
    options.push(opt("bili_user", "UP主"));
    options.push(opt("cheese", "课堂"));
    options.push(opt("media_bangumi", "番剧"));
    options.push(opt("media_ft", "影视"));
    options.push(opt("live_room", "直播"));
    sanitize_filter_selection(SourceFilter {
        required: false,
        id: "search_type".into(),
        label: "类型".into(),
        selected: selected.map(str::to_owned),
        options,
    })
}

pub(crate) fn search_order_filter(selected: Option<&str>) -> SourceFilter {
    sanitize_filter_selection(SourceFilter {
        required: false,
        id: "order".into(),
        label: "排序".into(),
        selected: selected.map(str::to_owned),
        options: vec![
            opt("click", "最多播放"),
            opt("pubdate", "最新发布"),
            opt("dm", "最多弹幕"),
        ],
    })
}

pub(super) fn opt(value: &str, label: &str) -> SelectOption {
    SelectOption {
        value: value.into(),
        label: label.into(),
    }
}

pub fn cover_resource(raw: Option<&str>) -> Option<RemoteResource> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = raw.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        raw.to_owned()
    };
    if !normalized.starts_with("https://") || normalized.len() > 2048 {
        return None;
    }
    let compact = if normalized.contains("hdslb.com/bfs/") && !normalized.contains('@') {
        format!("{normalized}@320w_180h_1c.webp")
    } else {
        normalized
    };
    Some(RemoteResource {
        url: compact,
        headers: vec![
            ("User-Agent".into(), USER_AGENT.into()),
            ("Referer".into(), REFERER.into()),
        ],
        origin_grant: None,
    })
}

pub fn strip_em(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            '\u{061C}'
            | '\u{200E}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}' => {}
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

pub(super) fn parse_mm_ss(raw: &str) -> Option<f64> {
    let mut parts = raw.rsplit(':');
    let secs: f64 = parts.next()?.parse().ok()?;
    let mins: f64 = parts.next()?.parse().ok()?;
    let hours: f64 = parts.next().and_then(|h| h.parse().ok()).unwrap_or(0.);
    Some(hours * 3600. + mins * 60. + secs)
}

pub(crate) fn format_count(n: u64) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿", n as f64 / 100_000_000.)
    } else if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.)
    } else {
        n.to_string()
    }
}
