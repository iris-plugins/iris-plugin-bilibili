//! Bilibili Cheese (`B站课堂` / PUGV) domain contracts, URL builders, discovery & user-library
//! catalog parsers, `/pugv/view/web/season/v2` 2-mode chapter outline parser, and
//! `/pugv/player/web/playurl` DASH + MP4 preview stream builder.
//!
//! Owned exclusively by `wt-cheese` (`src/cheese.rs` + `src/tests/cheese.rs`).

use std::collections::BTreeSet;

use crate::{
    auth::{Preferences, StoredSession, USER_AGENT, sanitize_text},
    catalog::{cover_resource, strip_em},
    playback::{
        VideoMeta,
        dash::{build_dash_media, collect_sorted_urls},
    },
    route::{FolderNode, FolderRoute, sanitize_badge},
    wbi,
};
use iris_plugin_sdk::api::{
    SourceEntryKind, SourceErrorKind, StreamVariant,
    v2::{
        source::{EntryActionSpec, PlaylistEntry, ResolvedMedia, SourceEntry, SourcePage},
        stream::{RemoteResource, StreamSource, StreamSpec},
    },
};
use serde_json::Value;

/// Base section ID offset for auto-sliced `ep_catalogue` lesson ranges (`1-50`, `51-100`, ...).
const CATALOGUE_SECTION_ID_BASE: u64 = 1_000_000;
/// Maximum `SourceEntry.duration` accepted by Iris host validation (`0..=604800` seconds).
const MAX_HOST_DURATION_SECS: f64 = 604_800.0;
/// Maximum multi-section course size where episodes are also listed inline under section folders.
const INLINE_EPISODES_MAX_COUNT: usize = 40;
/// Safe byte budget for `ResolvedMedia.playlist` windowing (well below 64 KiB IPC envelope limit).
const PLAYLIST_WINDOW_BYTE_BUDGET: usize = 36 * 1024;
/// Maximum playlist entries emitted in a single `ResolvedMedia.playlist` window.
const PLAYLIST_WINDOW_MAX_ITEMS: usize = 160;

// ---------------------------------------------------------------------------
// Shared Cheese Domain Models
// ---------------------------------------------------------------------------

/// Summary card for a Bilibili Cheese course across home, category, hot ranklist, search,
/// UP space courses, and logged-in user's purchased / favorited libraries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheeseCourseCard {
    pub season_id: u64,
    pub title: String,
    pub subtitle: Option<String>,
    /// Short badge (`<= 32` UTF-8 bytes), e.g. `"已购"`, `"免费"`, `"¥99"`.
    pub badge: Option<String>,
    pub description: Option<String>,
    pub cover: Option<String>,
    pub up_mid: Option<u64>,
    pub up_name: Option<String>,
}

/// Playback entitlement state of a single Cheese lesson from `/pugv/view/web/season/v2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheeseEpisodeAccess {
    /// `status == 1` (full trial / free) or `user_status.payed == 1`.
    Full,
    /// `status == 3` (`"部分试看"`, 5-minute MP4 preview clip when unpurchased).
    PartialPreview,
    /// `status == 2` when `user_status.payed == 0` (locked paid lesson -> `-403`).
    LockedPaid,
}

/// One lesson inside a Cheese course outline (`/pugv/view/web/season/v2`).
#[derive(Clone, Debug, PartialEq)]
pub struct CheeseEpisode {
    pub ep_id: u64,
    pub aid: u64,
    pub cid: u64,
    /// 1-based course-wide lesson index.
    pub index: u32,
    pub title: String,
    pub subtitle: Option<String>,
    pub cover: Option<String>,
    /// Lesson duration in seconds.
    pub duration_secs: u64,
    pub status: u32,
    pub playable: bool,
    /// `1` = VOD archive, `2` = live lesson, `3` = livePlayback.
    pub play_way: u32,
    pub label: Option<String>,
    pub access: CheeseEpisodeAccess,
    pub watched: bool,
    pub watched_history_secs: u64,
}

/// A chapter / lesson-range grouping inside [`CheeseSeasonOutline`].
///
/// Built from either:
/// 1. Custom `sections[]` (`sections.len() > 1`, skipping sections where `episodes.is_empty()`), or
/// 2. Auto `ep_catalogue[]` 1-based inclusive range slices when `sections.len() == 1`,
///    `sections[0].section_type == 1`, and `!ep_catalogue.is_empty()`.
#[derive(Clone, Debug, PartialEq)]
pub struct CheeseSectionGroup {
    pub section_id: u64,
    pub title: String,
    pub episodes: Vec<CheeseEpisode>,
}

/// Complete parsed course outline from `/pugv/view/web/season/v2` (with v1 `episodes[]` fallback).
#[derive(Clone, Debug, PartialEq)]
pub struct CheeseSeasonOutline {
    pub season_id: u64,
    pub title: String,
    pub subtitle: String,
    pub cover: String,
    pub up_mid: u64,
    pub up_name: String,
    pub payed: bool,
    pub price_label: Option<String>,
    pub sections: Vec<CheeseSectionGroup>,
    pub episodes: Vec<CheeseEpisode>,
}

/// Structured playback resolution failure with host recovery category (`Auth`, `NotFound`, `Network`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheesePlayError {
    pub message: String,
    pub kind: SourceErrorKind,
}

// ---------------------------------------------------------------------------
// Endpoint URL & Header Builders
// ---------------------------------------------------------------------------

pub fn cheese_home_url() -> String {
    "https://api.bilibili.com/pugv/app/web/v2/zone".into()
}

pub fn cheese_category_url(classification_id: i64, page_num: u32, page_size: u32) -> String {
    format!(
        "https://api.bilibili.com/pugv/app/web/zone/select?classification_id={classification_id}&sort_type=-1&ps={}&pn={}",
        page_size.max(1),
        page_num.max(1)
    )
}

pub fn cheese_hot_url(category_id: i64, page_num: u32, page_size: u32) -> String {
    format!(
        "https://api.bilibili.com/pugv/app/web/season/hot/list?category_id={category_id}&ps={}&pn={}",
        page_size.max(1),
        page_num.max(1)
    )
}

pub fn cheese_search_url(keyword: &str, page_num: u32, page_size: u32) -> String {
    let params = [
        ("word", keyword.trim().to_owned()),
        ("page_size", page_size.max(1).to_string()),
        ("page", page_num.max(1).to_string()),
        ("sort_type", "-1".into()),
        ("classification_id", "-1".into()),
        ("season_status", "-1".into()),
    ];
    format!(
        "https://api.bilibili.com/pugv/app/web/seasonSeek?{}",
        wbi::unsigned_query(&params)
    )
}

pub fn cheese_paid_url(page_num: u32, page_size: u32) -> String {
    format!(
        "https://api.bilibili.com/pugv/pay/web/my/paid?pn={}&ps={}",
        page_num.max(1),
        page_size.max(1)
    )
}

pub fn cheese_fav_url(mid: &str, page_num: u32, page_size: u32) -> String {
    let params = [
        ("mid", mid.trim().to_owned()),
        ("pn", page_num.max(1).to_string()),
        ("ps", page_size.max(1).to_string()),
        ("web_location", "333.1387".into()),
    ];
    format!(
        "https://api.bilibili.com/pugv/app/web/favorite/page?{}",
        wbi::unsigned_query(&params)
    )
}

pub fn cheese_space_url(mid: u64, page_num: u32, page_size: u32) -> String {
    format!(
        "https://api.bilibili.com/pugv/app/web/season/page?mid={mid}&pn={}&ps={}",
        page_num.max(1),
        page_size.max(1)
    )
}

pub fn cheese_season_v2_url_by_season(season_id: u64) -> String {
    format!("https://api.bilibili.com/pugv/view/web/season/v2?season_id={season_id}")
}

pub fn cheese_season_v2_url_by_ep(ep_id: u64) -> String {
    format!("https://api.bilibili.com/pugv/view/web/season/v2?ep_id={ep_id}")
}

pub fn cheese_playurl_url(aid: u64, cid: u64, ep_id: u64, preferred_qn: u32) -> String {
    format!(
        "https://api.bilibili.com/pugv/player/web/playurl?avid={aid}&cid={cid}&ep_id={ep_id}&qn={preferred_qn}&fnval=4048&fnver=0&fourk=1"
    )
}

pub fn cheese_referer_season(season_id: u64) -> String {
    format!("https://www.bilibili.com/cheese/play/ss{season_id}")
}

pub fn cheese_referer_ep(ep_id: u64) -> String {
    format!("https://www.bilibili.com/cheese/play/ep{ep_id}")
}

pub fn cheese_api_headers(session: &StoredSession, referer: &str) -> Vec<(String, String)> {
    vec![
        ("User-Agent".into(), USER_AGENT.into()),
        ("Referer".into(), referer.into()),
        ("Origin".into(), "https://www.bilibili.com".into()),
        ("Accept".into(), "application/json, text/plain, */*".into()),
        ("Cookie".into(), session.cookie_header()),
    ]
}

pub fn cheese_media_headers(ep_id: u64) -> Vec<(String, String)> {
    vec![
        ("User-Agent".into(), USER_AGENT.into()),
        ("Referer".into(), cheese_referer_ep(ep_id)),
    ]
}

/// Strips all host-forbidden Unicode bidi / BOM format characters (`\u{061C}`, `\u{200E}..=\u{200F}`,
/// `\u{202A}..=\u{202E}`, `\u{2066}..=\u{2069}`, `\u{FEFF}`) before applying `sanitize_text`.
fn clean_text(raw: &str, max_bytes: usize) -> String {
    if raw.chars().any(|ch| {
        matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
    }) {
        let stripped: String = raw
            .chars()
            .filter(|ch| {
                !matches!(
                    ch,
                    '\u{061C}'
                        | '\u{200E}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                )
            })
            .collect();
        sanitize_text(&stripped, max_bytes)
    } else {
        sanitize_text(raw, max_bytes)
    }
}

fn clean_badge(raw: &str) -> Option<String> {
    let cleaned = clean_text(raw, 32);
    sanitize_badge(&cleaned)
}

fn clean_breadcrumbs(
    route: &FolderRoute,
    leaf_title: Option<&str>,
) -> Vec<iris_plugin_sdk::api::v2::source::BreadcrumbItem> {
    let clean_leaf = leaf_title.map(|t| clean_text(t, 240));
    let mut crumbs = route.breadcrumbs_with_title(clean_leaf.as_deref());
    for crumb in &mut crumbs {
        let cleaned = clean_text(&crumb.label, 240);
        crumb.label = if cleaned.is_empty() {
            "课堂目录".into()
        } else {
            cleaned
        };
    }
    crumbs
}

/// Builds inline row actions adhering strictly to the shared `is_valid_id` action contract
/// (`[A-Za-z0-9._-]`, `<= 64 B`, no `:` colons, `<= 3` actions per row).
fn build_cheese_actions(up_mid: Option<u64>) -> Vec<EntryActionSpec> {
    let mut actions = Vec::with_capacity(2);
    if let Some(mid) = up_mid.filter(|&m| m > 0) {
        actions.push(EntryActionSpec {
            id: format!("open_space_{mid}"),
            label: "UP主空间".into(),
            icon: Some("globe".into()),
        });
    }
    actions.push(EntryActionSpec {
        id: "copy_link".into(),
        label: "复制链接".into(),
        icon: Some("link".into()),
    });
    actions
}

/// Converts a [`CheeseCourseCard`] into a `playable_folder: true` [`SourceEntry`] whose
/// `entry.id` preserves `parent_route` breadcrumb ancestry when browsed from a parent folder.
pub fn course_card_to_entry(
    card: &CheeseCourseCard,
    parent_route: Option<&FolderRoute>,
) -> SourceEntry {
    let clean_title = {
        let s = clean_text(&card.title, 240);
        if s.is_empty() {
            format!("课程 ss{}", card.season_id)
        } else {
            s
        }
    };
    let node = FolderNode::CheeseSeason {
        season_id: card.season_id,
    };
    let route = match parent_route {
        Some(parent) => parent.child(node, &clean_title),
        None => FolderRoute::root(node, &clean_title),
    };
    SourceEntry {
        details: None,
        playback_id: None,
        badge: card.badge.as_deref().and_then(clean_badge),
        description: card
            .description
            .as_deref()
            .map(|d| clean_text(d, 512))
            .filter(|d| !d.is_empty()),
        watched_ratio: None,
        actions: build_cheese_actions(card.up_mid),
        playable_folder: true,
        id: route.encode(),
        name: clean_title,
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: card
            .subtitle
            .as_deref()
            .map(|s| clean_text(s, 240))
            .filter(|s| !s.is_empty()),
        variants: Vec::new(),
        thumbnail: cover_resource(card.cover.as_deref()),
    }
}

// ---------------------------------------------------------------------------
// Unified Cheese Card Extraction & Sanitization Helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardContext {
    /// Discovery / Category / Hot / Search / Fav / Space: NEVER read `item.id` (which is a banner ID on `/v2/zone`).
    Discovery,
    /// `/pugv/app/web/season/hot/list`: adds `"TOP N"` rank badge when `hot_rank > 0`.
    HotList,
    /// `/pugv/app/web/favorite/page`: defaults badge to `"已收藏"`.
    FavoriteLibrary,
    /// `/pugv/pay/web/my/paid`: `item.id` IS `season_id`, plus `user_progress` & `is_expired`.
    PaidLibrary,
}

fn as_u64_positive(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        .filter(|&n| n > 0)
}

fn extract_ss_id_from_link(link: &str) -> Option<u64> {
    let idx = link.find("/cheese/play/ss")?;
    let after = &link[idx + "/cheese/play/ss".len()..];
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u64>().ok().filter(|&n| n > 0)
}

fn format_count(n: u64) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿", n as f64 / 100_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

fn format_duration_brief(secs: u64) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    if mins >= 60 {
        format!("{}:{:02}:{:02}", mins / 60, mins % 60, rem)
    } else {
        format!("{mins}:{rem:02}")
    }
}

fn format_paid_progress(item: &Value) -> (Option<String>, Option<f32>) {
    let Some(prog) = item
        .get("user_progress")
        .or_else(|| item.get("watch_progress"))
        .filter(|v| v.is_object())
    else {
        return (None, None);
    };
    let last_time = prog
        .get("last_time")
        .or_else(|| prog.get("last_ep_progress"))
        .and_then(Value::as_i64);
    if last_time == Some(-1) {
        return (Some("已学完".into()), Some(1.0));
    }
    if let Some(ep_idx_val) = prog
        .get("last_ep_index")
        .or_else(|| prog.get("last_ep_index_title"))
    {
        if let Some(n) = ep_idx_val.as_u64().filter(|&n| n > 0) {
            return (Some(format!("已学至第{n}集")), None);
        }
        if let Some(s) = ep_idx_val
            .as_str()
            .map(|raw| clean_text(raw, 48))
            .filter(|s| !s.is_empty())
        {
            if s.contains('第') || s.contains("集") || s.contains("节") || s.contains("期") {
                return (Some(format!("已学至{s}")), None);
            }
            return (Some(format!("已学至第{s}集")), None);
        }
    }
    if let Some(ep_id) = prog.get("last_ep_id").and_then(as_u64_positive) {
        return (Some(format!("上次学到 ep{ep_id}")), None);
    }
    (None, None)
}

fn extract_price_badge(item: &Value) -> Option<String> {
    if let Some(status_label) = item
        .get("status_label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return clean_badge(status_label);
    }
    let price_fmt = item
        .get("price_format")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if matches!(price_fmt, "0" | "0.0" | "0.00") {
        return clean_badge("免费");
    }
    let coupon_fmt = item
        .get("coupon_price_format")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !coupon_fmt.is_empty() && coupon_fmt != "999999" {
        if matches!(coupon_fmt, "0" | "0.0" | "0.00") {
            return clean_badge("免费");
        }
        if let Some(show) = item
            .get("coupon_price_format_show")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 24)
        {
            return clean_badge(show);
        }
        return clean_badge(&format!("券后¥{coupon_fmt}"));
    }
    if !price_fmt.is_empty() && price_fmt != "999999" {
        if let Some(show) = item
            .get("price_format_show")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 24)
        {
            return clean_badge(show);
        }
        return clean_badge(&format!("¥{price_fmt}"));
    }
    if let Some(trial) = item
        .get("first_ep_label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return clean_badge(trial);
    }
    None
}

fn parse_cheese_card(item: &Value, ctx: CardContext) -> Option<(CheeseCourseCard, Option<f32>)> {
    // Unreleased reservation-only timeline items have `released: false` and `season_id: 0`.
    if item.get("released").and_then(Value::as_bool) == Some(false) {
        return None;
    }

    let season_id = match ctx {
        CardContext::PaidLibrary => {
            if item.get("status").and_then(Value::as_i64) == Some(-3) {
                return None;
            }
            item.get("season_id")
                .and_then(as_u64_positive)
                .or_else(|| item.get("seasonId").and_then(as_u64_positive))
                .or_else(|| item.get("id").and_then(as_u64_positive))
                .or_else(|| {
                    item.get("link")
                        .and_then(Value::as_str)
                        .and_then(extract_ss_id_from_link)
                })?
        }
        CardContext::Discovery | CardContext::HotList | CardContext::FavoriteLibrary => item
            .get("season_id")
            .and_then(as_u64_positive)
            .or_else(|| item.get("seasonId").and_then(as_u64_positive))
            .or_else(|| item.get("oid").and_then(as_u64_positive))
            .or_else(|| {
                item.get("link")
                    .and_then(Value::as_str)
                    .and_then(extract_ss_id_from_link)
            })?,
    };

    let raw_title = item
        .get("title")
        .or_else(|| item.get("season_title"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let title = {
        let cleaned = clean_text(&strip_em(raw_title), 240);
        if cleaned.is_empty() {
            format!("课程 ss{season_id}")
        } else {
            cleaned
        }
    };

    let cover = item
        .get("cover")
        .or_else(|| item.get("season_cover"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let up_mid = item
        .get("up_mid")
        .or_else(|| item.pointer("/up_info/mid"))
        .and_then(as_u64_positive);
    let up_name = item
        .get("up_name")
        .or_else(|| item.pointer("/up_info/uname"))
        .and_then(Value::as_str)
        .map(|s| clean_text(&strip_em(s), 80))
        .filter(|s| !s.is_empty());

    let views = item
        .pointer("/stat/view")
        .and_then(Value::as_u64)
        .or_else(|| item.get("stat_view").and_then(Value::as_u64))
        .or_else(|| item.get("play").and_then(Value::as_u64));

    let ep_info = item
        .get("ep_count_show")
        .or_else(|| item.get("update_info"))
        .and_then(Value::as_str)
        .map(|s| clean_text(s, 64))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.get("status")
                .and_then(Value::as_str)
                .map(|s| clean_text(s, 64))
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            item.get("ep_count")
                .and_then(Value::as_u64)
                .filter(|&c| c > 0)
                .map(|c| format!("共{c}课时"))
        });

    let (paid_progress, watched_ratio) = if ctx == CardContext::PaidLibrary {
        format_paid_progress(item)
    } else {
        (None, None)
    };

    let badge = match ctx {
        CardContext::PaidLibrary => {
            if item.get("is_expired").and_then(Value::as_bool) == Some(true) {
                clean_badge("已过期")
            } else {
                clean_badge("已购")
            }
        }
        CardContext::FavoriteLibrary => extract_price_badge(item).or_else(|| clean_badge("已收藏")),
        CardContext::HotList => item
            .get("hot_rank")
            .and_then(Value::as_u64)
            .filter(|&r| r > 0)
            .and_then(|r| clean_badge(&format!("TOP {r}")))
            .or_else(|| extract_price_badge(item)),
        CardContext::Discovery => extract_price_badge(item),
    };

    let raw_desc = item
        .get("sub_title")
        .or_else(|| item.get("subtitle"))
        .and_then(Value::as_str)
        .map(|s| clean_text(&strip_em(s), 512))
        .filter(|s| !s.is_empty() && *s != title);

    let first_ep_hint = item
        .get("first_ep_title")
        .and_then(Value::as_str)
        .map(|s| clean_text(&strip_em(s), 120))
        .filter(|s| !s.is_empty())
        .map(
            |t| match item.get("first_ep_label").and_then(Value::as_str) {
                Some(lbl) if !lbl.trim().is_empty() => format!("{}：{t}", clean_text(lbl, 24)),
                _ => format!("首节：{t}"),
            },
        );

    let mut sub_parts = Vec::new();
    if let Some(prog) = paid_progress {
        sub_parts.push(prog);
    }
    if let Some(ref name) = up_name {
        sub_parts.push(name.clone());
    }
    if let Some(ep) = ep_info {
        sub_parts.push(ep);
    }
    if let Some(v) = views.filter(|&v| v > 0) {
        sub_parts.push(format!("{}学习", format_count(v)));
    }
    if let Some(rank_msg) = item
        .pointer("/season_hot_rank/hot_rank_message")
        .and_then(Value::as_str)
        .map(|s| clean_text(s, 48))
        .filter(|s| !s.is_empty())
    {
        sub_parts.push(rank_msg);
    } else if sub_parts.len() < 2
        && let Some(ref desc) = raw_desc
    {
        sub_parts.push(clean_text(desc, 80));
    }

    let description = raw_desc.or(first_ep_hint);

    Some((
        CheeseCourseCard {
            season_id,
            title,
            subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
            badge,
            description,
            cover,
            up_mid,
            up_name,
        },
        watched_ratio,
    ))
}

fn check_pugv_envelope<'a>(json: &'a Value, default_err: &str) -> Result<&'a Value, String> {
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json
            .get("message")
            .or_else(|| json.get("msg"))
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 200))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_err.to_owned());
        if matches!(code, -101 | -401) {
            return Err(format!("请先登录哔哩哔哩账号（{msg}）"));
        }
        return Err(format!("{default_err}：{msg} (code={code})"));
    }
    json.get("data")
        .or_else(|| json.get("result"))
        .ok_or_else(|| format!("{default_err}：响应缺少 data"))
}

fn non_empty_query(query: Option<&str>) -> Option<String> {
    query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}

fn entry_matches_query(entry: &SourceEntry, q_lower: &str) -> bool {
    entry.name.to_lowercase().contains(q_lower)
        || entry
            .subtitle
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains(q_lower))
        || entry
            .description
            .as_deref()
            .is_some_and(|d| d.to_lowercase().contains(q_lower))
        || entry
            .badge
            .as_deref()
            .is_some_and(|b| b.to_lowercase().contains(q_lower))
}

fn sanitize_entries(entries: &mut Vec<SourceEntry>) {
    let mut seen = BTreeSet::new();
    entries.retain_mut(|entry| {
        if entry.id.is_empty() || entry.id.len() > 4096 || !seen.insert(entry.id.clone()) {
            return false;
        }
        entry.name = clean_text(&entry.name, 240);
        if entry.name.is_empty() {
            entry.name = clean_text(&entry.id, 120);
        }
        entry.subtitle = entry
            .subtitle
            .take()
            .map(|s| clean_text(&s, 240))
            .filter(|s| !s.is_empty());
        entry.description = entry
            .description
            .take()
            .map(|d| clean_text(&d, 512))
            .filter(|d| !d.is_empty());
        entry.badge = entry.badge.take().and_then(|b| clean_badge(&b));
        if let Some(dur) = entry.duration {
            entry.duration = Some(dur.clamp(0.0, MAX_HOST_DURATION_SECS));
        }
        if let Some(r) = entry.watched_ratio {
            entry.watched_ratio = Some(r.clamp(0.0, 1.0));
        }
        true
    });
}

fn compute_has_more(data: &Value, page_num: u32, raw_count: usize, default_ps: u64) -> bool {
    if raw_count == 0 {
        return false;
    }
    if let Some(page_obj) = data.get("page").filter(|v| v.is_object()) {
        if let Some(next) = page_obj.get("next").and_then(Value::as_bool) {
            return next;
        }
        let ps = page_obj
            .get("size")
            .or_else(|| page_obj.get("ps"))
            .and_then(Value::as_u64)
            .unwrap_or(default_ps)
            .max(1);
        if let Some(total) = page_obj.get("total").and_then(Value::as_u64) {
            return (page_num.max(1) as u64) * ps < total;
        }
    }
    if let Some(total) = data.get("total").and_then(Value::as_u64) {
        return (page_num.max(1) as u64) * default_ps.max(1) < total;
    }
    false
}

fn nav_folder_entry(
    node: FolderNode,
    name: &str,
    subtitle: Option<String>,
    badge: &str,
) -> SourceEntry {
    let clean_name = clean_text(name, 240);
    let route = FolderRoute::root(node, &clean_name);
    SourceEntry {
        details: None,
        playback_id: None,
        badge: clean_badge(badge),
        description: None,
        watched_ratio: None,
        actions: Vec::new(),
        playable_folder: false,
        id: route.encode(),
        name: clean_name,
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: subtitle
            .map(|s| clean_text(&s, 240))
            .filter(|s| !s.is_empty()),
        variants: Vec::new(),
        thumbnail: None,
    }
}

// ---------------------------------------------------------------------------
// Cheese Catalog & Directory Parsers
// ---------------------------------------------------------------------------

pub fn parse_cheese_home_page(
    source_id: &str,
    json: &Value,
    authenticated: bool,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "无法加载 B站课堂 首页")?;
    let mut entries = Vec::new();

    if authenticated {
        let buy_sub = match data.get("buy_count").and_then(Value::as_u64) {
            Some(c) if c > 0 => format!("已购 / 报名 {c} 门课程 · 点击查看学习进度"),
            _ => "查看已购买或免费报名的课堂课程".into(),
        };
        entries.push(nav_folder_entry(
            FolderNode::CheesePaid,
            "已购课程",
            Some(buy_sub),
            "我的",
        ));

        let fav_sub = match data.get("fav_count").and_then(Value::as_u64) {
            Some(c) if c > 0 => format!("已收藏 {c} 门课堂课程"),
            _ => "查看收藏的课堂课程".into(),
        };
        entries.push(nav_folder_entry(
            FolderNode::CheeseFav,
            "收藏课程",
            Some(fav_sub),
            "收藏",
        ));
    }

    entries.push(nav_folder_entry(
        FolderNode::CheeseHot { category_id: 0 },
        "课堂热门榜",
        Some("全站热门好课实时排行".into()),
        "榜单",
    ));

    // Extract deduplicated top-level course categories from `navigation_bar` and `classification_list`.
    let mut seen_cats = BTreeSet::new();
    for arr_key in ["navigation_bar", "classification_list"] {
        if let Some(arr) = data.get(arr_key).and_then(Value::as_array) {
            for cat in arr {
                let Some(cat_id) = cat.get("id").and_then(Value::as_i64).filter(|&id| id > 0)
                else {
                    continue;
                };
                if !seen_cats.insert(cat_id) {
                    continue;
                }
                let Some(name) = cat
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|s| clean_text(s, 64))
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let sub_names: Vec<String> = cat
                    .get("sub_list")
                    .and_then(Value::as_array)
                    .map(|subs| {
                        subs.iter()
                            .filter(|s| s.get("id").and_then(Value::as_i64).unwrap_or(-1) > 0)
                            .filter_map(|s| s.get("name").and_then(Value::as_str))
                            .map(|s| clean_text(s, 32))
                            .filter(|s| !s.is_empty())
                            .take(6)
                            .collect()
                    })
                    .unwrap_or_default();
                let sub = if sub_names.is_empty() {
                    Some(format!("浏览「{name}」分区全部课程"))
                } else {
                    Some(sub_names.join(" / "))
                };
                entries.push(nav_folder_entry(
                    FolderNode::CheeseCategory {
                        classification_id: cat_id,
                    },
                    &format!("分类 · {name}"),
                    sub,
                    "分类",
                ));
            }
        }
    }

    // Collect featured courses across boutique_season, new_season, rank, classification_list, and released timeline.
    let mut seen_seasons = BTreeSet::new();
    let mut push_cards = |items: Option<&Vec<Value>>| {
        if let Some(list) = items {
            for item in list {
                if let Some((card, _)) = parse_cheese_card(item, CardContext::Discovery)
                    && seen_seasons.insert(card.season_id)
                {
                    entries.push(course_card_to_entry(&card, None));
                }
            }
        }
    };

    push_cards(
        data.pointer("/boutique_season/cards")
            .and_then(Value::as_array),
    );
    push_cards(data.pointer("/new_season/cards").and_then(Value::as_array));
    push_cards(data.pointer("/rank/items").and_then(Value::as_array));
    if let Some(cls_list) = data.get("classification_list").and_then(Value::as_array) {
        for cls in cls_list {
            push_cards(cls.get("card_list").and_then(Value::as_array));
        }
    }
    push_cards(data.get("timeline").and_then(Value::as_array));

    sanitize_entries(&mut entries);
    Ok(SourcePage {
        siblings: Vec::new(),
        revision: None,
        breadcrumbs: Vec::new(),
        source_id: source_id.into(),
        folder_id: None,
        parent_id: None,
        title: "哔哩哔哩 · 课堂".into(),
        entries,
        next_page: None,
        authenticated,
        auth_hint: (!authenticated)
            .then(|| "登录后可查看已购课程、收藏课程并解锁已购付费课时".into()),
        filters: Vec::new(),
    })
}

fn build_routed_course_list_page(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    items: &[Value],
    ctx: CardContext,
    has_more: bool,
) -> SourcePage {
    let clean_title = {
        let t = clean_text(&route_display_label(route), 240);
        if t.is_empty() {
            route.leaf().default_label()
        } else {
            t
        }
    };
    let active_route = route.with_leaf_label(&clean_title);
    let mut entries = Vec::with_capacity(items.len());
    let mut seen_seasons = BTreeSet::new();
    for item in items {
        if let Some((card, ratio)) = parse_cheese_card(item, ctx)
            && seen_seasons.insert(card.season_id)
        {
            let mut entry = course_card_to_entry(&card, Some(&active_route));
            entry.watched_ratio = ratio;
            entries.push(entry);
        }
    }
    if let Some(q_lower) = non_empty_query(query) {
        entries.retain(|e| entry_matches_query(e, &q_lower));
    }
    sanitize_entries(&mut entries);
    let next_page = has_more.then(|| (page_num.max(1) + 1).to_string());
    SourcePage {
        siblings: Vec::new(),
        revision: None,
        breadcrumbs: clean_breadcrumbs(route, Some(&clean_title)),
        source_id: source_id.into(),
        folder_id: route.page_folder_id(),
        parent_id: route.parent_id(),
        title: clean_title,
        entries,
        next_page,
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
    }
}

fn route_display_label(route: &FolderRoute) -> String {
    route
        .steps()
        .last()
        .map(|s| s.label.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| route.leaf().default_label())
}

pub fn parse_cheese_category_page(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "无法加载课堂分类列表")?;
    let empty = Vec::new();
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let has_more = compute_has_more(data, page_num, items.len(), 20);
    Ok(build_routed_course_list_page(
        source_id,
        route,
        page_num,
        query,
        items,
        CardContext::Discovery,
        has_more,
    ))
}

pub fn parse_cheese_hot_page(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "无法加载课堂热门榜")?;
    let empty = Vec::new();
    let items = data
        .get("season_hot_list")
        .or_else(|| data.get("items"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    // `/pugv/app/web/season/hot/list` returns the full ranking in one payload unless `page` is present.
    let has_more = data.get("page").is_some() && compute_has_more(data, page_num, items.len(), 20);
    Ok(build_routed_course_list_page(
        source_id,
        route,
        page_num,
        query,
        items,
        CardContext::HotList,
        has_more,
    ))
}

pub fn parse_cheese_search_page(
    source_id: &str,
    keyword: &str,
    page_num: u32,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "课堂搜索失败")?;
    let empty = Vec::new();
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let mut entries = Vec::with_capacity(items.len());
    let mut seen_seasons = BTreeSet::new();
    for item in items {
        if let Some((card, _)) = parse_cheese_card(item, CardContext::Discovery)
            && seen_seasons.insert(card.season_id)
        {
            entries.push(course_card_to_entry(&card, None));
        }
    }
    sanitize_entries(&mut entries);
    let has_more = compute_has_more(data, page_num, items.len(), 20);
    let clean_kw = clean_text(keyword, 120);
    let title = if clean_kw.is_empty() {
        "课堂搜索".into()
    } else {
        format!("课堂搜索：{clean_kw}")
    };
    Ok(SourcePage {
        siblings: Vec::new(),
        revision: None,
        breadcrumbs: Vec::new(),
        source_id: source_id.into(),
        folder_id: None,
        parent_id: None,
        title,
        entries,
        next_page: has_more.then(|| (page_num.max(1) + 1).to_string()),
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
    })
}

pub fn parse_cheese_paid_page(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "无法加载已购课程")?;
    let empty = Vec::new();
    let items = data
        .get("data")
        .or_else(|| data.get("items"))
        .or_else(|| data.get("list"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let has_more = compute_has_more(data, page_num, items.len(), 20);
    Ok(build_routed_course_list_page(
        source_id,
        route,
        page_num,
        query,
        items,
        CardContext::PaidLibrary,
        has_more,
    ))
}

pub fn parse_cheese_fav_page(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "无法加载收藏课程")?;
    let empty = Vec::new();
    let items = data
        .get("items")
        .or_else(|| data.get("list"))
        .or_else(|| data.get("data"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let has_more = compute_has_more(data, page_num, items.len(), 20);
    Ok(build_routed_course_list_page(
        source_id,
        route,
        page_num,
        query,
        items,
        CardContext::FavoriteLibrary,
        has_more,
    ))
}

pub fn parse_cheese_space_page(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = check_pugv_envelope(json, "无法加载 UP 主课堂列表")?;
    let empty = Vec::new();
    let items = data
        .get("items")
        .or_else(|| data.get("list"))
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let has_more = compute_has_more(data, page_num, items.len(), 20);
    Ok(build_routed_course_list_page(
        source_id,
        route,
        page_num,
        query,
        items,
        CardContext::Discovery,
        has_more,
    ))
}

// ---------------------------------------------------------------------------
// Cheese Course Outline (`/pugv/view/web/season/v2`) & Directory Rendering
// ---------------------------------------------------------------------------

fn parse_cheese_episode(ep_val: &Value, payed: bool, fallback_idx: u32) -> Option<CheeseEpisode> {
    let ep_id = ep_val
        .get("id")
        .or_else(|| ep_val.get("ep_id"))
        .and_then(as_u64_positive)?;
    let aid = ep_val.get("aid").and_then(Value::as_u64).unwrap_or(0);
    let cid = ep_val.get("cid").and_then(Value::as_u64).unwrap_or(0);
    let index = ep_val
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(fallback_idx.max(1));
    let raw_title = ep_val.get("title").and_then(Value::as_str).unwrap_or("");
    let title = {
        let t = clean_text(&strip_em(raw_title), 240);
        if t.is_empty() {
            format!("第 {index} 节")
        } else {
            t
        }
    };
    let subtitle = ep_val
        .get("subtitle")
        .and_then(Value::as_str)
        .map(|s| clean_text(s, 200))
        .filter(|s| !s.is_empty());
    let cover = ep_val
        .get("cover")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let duration_secs = ep_val.get("duration").and_then(Value::as_u64).unwrap_or(0);
    let status = ep_val
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(2);
    let play_way = ep_val
        .get("play_way")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(1);
    let label = ep_val
        .get("label")
        .and_then(Value::as_str)
        .map(|s| clean_text(s, 32))
        .filter(|s| !s.is_empty());
    let playable = ep_val
        .get("playable")
        .and_then(Value::as_bool)
        .or_else(|| ep_val.get("episode_can_view").and_then(Value::as_bool))
        .unwrap_or(payed || status == 1 || status == 3);

    let access = if payed || status == 1 {
        CheeseEpisodeAccess::Full
    } else if status == 3
        || (playable
            && label
                .as_deref()
                .is_some_and(|l| l.contains("部分") || l.contains("片段")))
    {
        CheeseEpisodeAccess::PartialPreview
    } else if playable {
        CheeseEpisodeAccess::Full
    } else {
        CheeseEpisodeAccess::LockedPaid
    };

    let watched = ep_val
        .get("watched")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let watched_history_secs = ep_val
        .get("watchedHistory")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    Some(CheeseEpisode {
        ep_id,
        aid,
        cid,
        index,
        title,
        subtitle,
        cover,
        duration_secs,
        status,
        playable,
        play_way,
        label,
        access,
        watched,
        watched_history_secs,
    })
}

fn parse_payment_label(payment: Option<&Value>) -> Option<String> {
    let pay = payment?;
    let price = pay.get("price").and_then(Value::as_f64);
    let price_fmt = pay
        .get("price_format")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if price == Some(0.0) || matches!(price_fmt, "0" | "0.0" | "0.00") {
        return Some("免费".into());
    }
    if !price_fmt.is_empty() && price_fmt != "999999" {
        let unit = pay
            .get("price_unit")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("元");
        return if unit == "B币" {
            Some(format!("{price_fmt} B币"))
        } else {
            Some(format!("¥{price_fmt}"))
        };
    }
    if let Some(p) = price.filter(|&p| p > 0.0) {
        return Some(format!("¥{p}"));
    }
    None
}

pub fn parse_cheese_season_outline(json: &Value) -> Result<CheeseSeasonOutline, String> {
    let data = check_pugv_envelope(json, "无法加载 B站课堂 课程详情")?;
    let season_id = data
        .get("season_id")
        .and_then(as_u64_positive)
        .ok_or_else(|| "课程详情缺少有效 season_id".to_owned())?;

    let title = {
        let t = clean_text(data.get("title").and_then(Value::as_str).unwrap_or(""), 240);
        if t.is_empty() {
            format!("课程 ss{season_id}")
        } else {
            t
        }
    };
    let subtitle = clean_text(
        data.get("subtitle").and_then(Value::as_str).unwrap_or(""),
        360,
    );
    let cover = data
        .get("cover")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let up_mid = data
        .pointer("/up_info/mid")
        .and_then(as_u64_positive)
        .unwrap_or(0);
    let up_name = clean_text(
        data.pointer("/up_info/uname")
            .and_then(Value::as_str)
            .unwrap_or(""),
        120,
    );
    let payed = data
        .pointer("/user_status/payed")
        .and_then(Value::as_u64)
        .is_some_and(|v| v >= 1);
    let price_label = parse_payment_label(data.get("payment"));

    let mut sections: Vec<CheeseSectionGroup> = Vec::new();
    if let Some(raw_sections) = data.get("sections").and_then(Value::as_array)
        && !raw_sections.is_empty()
    {
        let single_default_section = raw_sections.len() == 1
            && raw_sections[0]
                .get("section_type")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                == 1;
        let ep_catalogue = data
            .get("ep_catalogue")
            .and_then(Value::as_array)
            .filter(|c| !c.is_empty());

        if single_default_section && let Some(catalogue) = ep_catalogue {
            let base_eps: Vec<CheeseEpisode> = raw_sections[0]
                .get("episodes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .enumerate()
                        .filter_map(|(i, e)| parse_cheese_episode(e, payed, (i + 1) as u32))
                        .collect()
                })
                .unwrap_or_default();

            for (idx, cat) in catalogue.iter().enumerate() {
                let start_1 = cat
                    .get("start_ep_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let end_1 = cat.get("end_ep_index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let start = start_1.saturating_sub(1);
                let end = end_1.min(base_eps.len());
                if start >= end {
                    continue;
                }
                let cat_idx = cat
                    .get("index")
                    .and_then(Value::as_u64)
                    .filter(|&v| v > 0)
                    .unwrap_or((idx + 1) as u64);
                let sec_title = {
                    let raw = cat.get("title").and_then(Value::as_str).unwrap_or("");
                    let clean = clean_text(raw, 120);
                    if clean.is_empty() {
                        format!("课时 {}-{}", start + 1, end)
                    } else {
                        format!("课时 {clean}")
                    }
                };
                sections.push(CheeseSectionGroup {
                    section_id: CATALOGUE_SECTION_ID_BASE + cat_idx,
                    title: sec_title,
                    episodes: base_eps[start..end].to_vec(),
                });
            }

            // Fallback if `ep_catalogue` indices produced no slice (e.g. out-of-range metadata).
            if sections.is_empty() && !base_eps.is_empty() {
                let sec_id = raw_sections[0]
                    .get("id")
                    .and_then(as_u64_positive)
                    .unwrap_or(1);
                let sec_title = {
                    let t = clean_text(
                        raw_sections[0]
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        120,
                    );
                    if t.is_empty() {
                        "全部课时".into()
                    } else {
                        t
                    }
                };
                sections.push(CheeseSectionGroup {
                    section_id: sec_id,
                    title: sec_title,
                    episodes: base_eps,
                });
            }
        } else {
            let mut running_idx = 1u32;
            let mut used_sec_ids = BTreeSet::new();
            for (sec_pos, sec_val) in raw_sections.iter().enumerate() {
                let Some(raw_eps) = sec_val.get("episodes").and_then(Value::as_array) else {
                    continue;
                };
                let mut parsed_eps = Vec::with_capacity(raw_eps.len());
                for ep_val in raw_eps {
                    if let Some(ep) = parse_cheese_episode(ep_val, payed, running_idx) {
                        running_idx = ep.index.saturating_add(1);
                        parsed_eps.push(ep);
                    }
                }
                // Skip empty default/placeholder sections (e.g. `ss164438922` empty `sections[0]`).
                if parsed_eps.is_empty() {
                    continue;
                }
                let mut sec_id = sec_val
                    .get("id")
                    .and_then(as_u64_positive)
                    .unwrap_or((sec_pos + 1) as u64);
                while sec_id == 0 || !used_sec_ids.insert(sec_id) {
                    sec_id = sec_id.saturating_add(1);
                }
                let sec_title = {
                    let t = clean_text(
                        sec_val.get("title").and_then(Value::as_str).unwrap_or(""),
                        120,
                    );
                    if t.is_empty() {
                        format!("第 {} 章", sections.len() + 1)
                    } else {
                        t
                    }
                };
                sections.push(CheeseSectionGroup {
                    section_id: sec_id,
                    title: sec_title,
                    episodes: parsed_eps,
                });
            }
        }
    } else if let Some(v1_eps) = data.get("episodes").and_then(Value::as_array) {
        // Legacy `/pugv/view/web/season` v1 flat `episodes[]` fallback.
        let parsed_eps: Vec<CheeseEpisode> = v1_eps
            .iter()
            .enumerate()
            .filter_map(|(i, e)| parse_cheese_episode(e, payed, (i + 1) as u32))
            .collect();
        if !parsed_eps.is_empty() {
            sections.push(CheeseSectionGroup {
                section_id: 1,
                title: "全部课时".into(),
                episodes: parsed_eps,
            });
        }
    }

    let mut episodes = Vec::new();
    let mut seen_eps = BTreeSet::new();
    for sec in &sections {
        for ep in &sec.episodes {
            if seen_eps.insert(ep.ep_id) {
                episodes.push(ep.clone());
            }
        }
    }

    Ok(CheeseSeasonOutline {
        season_id,
        title,
        subtitle,
        cover,
        up_mid,
        up_name,
        payed,
        price_label,
        sections,
        episodes,
    })
}

fn episode_badge(outline: &CheeseSeasonOutline, ep: &CheeseEpisode) -> Option<String> {
    if ep.play_way == 2 {
        return clean_badge("直播课");
    }
    if outline.payed {
        return clean_badge("已购");
    }
    match ep.access {
        CheeseEpisodeAccess::Full => ep.label.as_deref().and_then(clean_badge).or_else(|| {
            if outline.price_label.as_deref() == Some("免费") {
                clean_badge("免费")
            } else {
                clean_badge("全集试看")
            }
        }),
        CheeseEpisodeAccess::PartialPreview => ep
            .label
            .as_deref()
            .and_then(clean_badge)
            .or_else(|| clean_badge("部分试看")),
        CheeseEpisodeAccess::LockedPaid => clean_badge("需购买"),
    }
}

fn episode_watched_ratio(ep: &CheeseEpisode) -> Option<f32> {
    if ep.watched
        && (ep.watched_history_secs == 0
            || ep.duration_secs == 0
            || ep.watched_history_secs >= ep.duration_secs)
    {
        Some(1.0)
    } else if ep.watched_history_secs > 0 && ep.duration_secs > 0 {
        Some(((ep.watched_history_secs as f32) / (ep.duration_secs as f32)).clamp(0.0, 1.0))
    } else {
        None
    }
}

fn episode_to_entry(
    outline: &CheeseSeasonOutline,
    ep: &CheeseEpisode,
    section_prefix: Option<&str>,
) -> SourceEntry {
    let mut sub_parts = Vec::new();
    if let Some(sec_name) = section_prefix.filter(|s| !s.is_empty()) {
        sub_parts.push(format!("[{sec_name}]"));
    }
    if let Some(ref sub) = ep.subtitle {
        sub_parts.push(sub.clone());
    } else if ep.duration_secs > 0 {
        sub_parts.push(format_duration_brief(ep.duration_secs));
    }
    if !outline.up_name.is_empty() {
        sub_parts.push(outline.up_name.clone());
    }
    if ep.watched_history_secs > 0
        && ep.duration_secs > 0
        && ep.watched_history_secs < ep.duration_secs
    {
        sub_parts.push(format!(
            "已看 {}",
            format_duration_brief(ep.watched_history_secs)
        ));
    } else if ep.watched {
        sub_parts.push("已看完".into());
    }

    let cover = ep
        .cover
        .as_deref()
        .or((!outline.cover.is_empty()).then_some(outline.cover.as_str()));

    SourceEntry {
        details: None,
        playback_id: None,
        badge: episode_badge(outline, ep),
        description: (!outline.subtitle.is_empty()).then(|| clean_text(&outline.subtitle, 512)),
        watched_ratio: episode_watched_ratio(ep),
        actions: build_cheese_actions((outline.up_mid > 0).then_some(outline.up_mid)),
        playable_folder: false,
        id: format!("cheese:ep:{}", ep.ep_id),
        name: format!("P{} · {}", ep.index, ep.title),
        kind: SourceEntryKind::Video,
        size: None,
        modified_secs: None,
        duration: (ep.duration_secs > 0)
            .then_some((ep.duration_secs as f64).min(MAX_HOST_DURATION_SECS)),
        subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
        variants: Vec::new(),
        thumbnail: cover_resource(cover),
    }
}

fn section_folder_entry(
    outline: &CheeseSeasonOutline,
    season_route: &FolderRoute,
    section_id: u64,
    title: &str,
    episodes: &[CheeseEpisode],
    badge_text: &str,
) -> SourceEntry {
    let child_route = season_route.child(
        FolderNode::CheeseSection {
            season_id: outline.season_id,
            section_id,
        },
        title,
    );
    let trial_count = episodes
        .iter()
        .filter(|e| e.access != CheeseEpisodeAccess::LockedPaid)
        .count();
    let mut sub_parts = vec![format!("共 {} 课时", episodes.len())];
    if outline.payed {
        sub_parts.push("已购解锁".into());
    } else if trial_count > 0 {
        sub_parts.push(format!("{trial_count} 节可试看"));
    } else if let Some(ref price) = outline.price_label {
        sub_parts.push(price.clone());
    }
    if !outline.up_name.is_empty() {
        sub_parts.push(outline.up_name.clone());
    }

    let cover = episodes
        .first()
        .and_then(|e| e.cover.as_deref())
        .or((!outline.cover.is_empty()).then_some(outline.cover.as_str()));

    SourceEntry {
        details: None,
        playback_id: None,
        badge: clean_badge(badge_text),
        description: (!outline.subtitle.is_empty()).then(|| clean_text(&outline.subtitle, 512)),
        watched_ratio: None,
        actions: build_cheese_actions((outline.up_mid > 0).then_some(outline.up_mid)),
        playable_folder: true,
        id: child_route.encode(),
        name: clean_text(title, 240),
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: Some(sub_parts.join(" · ")),
        variants: Vec::new(),
        thumbnail: cover_resource(cover),
    }
}

pub fn parse_cheese_season_directory(
    source_id: &str,
    route: &FolderRoute,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    let outline = parse_cheese_season_outline(json)?;
    let multi_sec = outline.sections.len() > 1;
    let q_lower = non_empty_query(query);

    match route.leaf() {
        FolderNode::CheeseSection { section_id, .. } => {
            let target_sec_id = *section_id;
            let mut entries = Vec::new();
            let leaf_title = if target_sec_id == 0 {
                for sec in &outline.sections {
                    let prefix = multi_sec.then_some(sec.title.as_str());
                    for ep in &sec.episodes {
                        entries.push(episode_to_entry(&outline, ep, prefix));
                    }
                }
                "全部课时".to_owned()
            } else {
                let sec = outline
                    .sections
                    .iter()
                    .find(|s| s.section_id == target_sec_id)
                    .ok_or_else(|| format!("未找到课程章节 {target_sec_id}"))?;
                for ep in &sec.episodes {
                    entries.push(episode_to_entry(&outline, ep, None));
                }
                sec.title.clone()
            };

            if let Some(ref q) = q_lower {
                entries.retain(|e| entry_matches_query(e, q));
            }
            sanitize_entries(&mut entries);

            Ok(SourcePage {
                siblings: Vec::new(),
                revision: None,
                breadcrumbs: clean_breadcrumbs(route, Some(&leaf_title)),
                source_id: source_id.into(),
                folder_id: route.page_folder_id(),
                parent_id: route.parent_id(),
                title: leaf_title,
                entries,
                next_page: None,
                authenticated: true,
                auth_hint: None,
                filters: Vec::new(),
            })
        }
        _ => {
            let season_route = route.with_leaf_label(&outline.title);
            let mut entries = Vec::new();

            if let Some(ref q) = q_lower {
                // Search across ALL episodes in all sections when inside `CheeseSeason`.
                for sec in &outline.sections {
                    let prefix = multi_sec.then_some(sec.title.as_str());
                    for ep in &sec.episodes {
                        let entry = episode_to_entry(&outline, ep, prefix);
                        if entry_matches_query(&entry, q) {
                            entries.push(entry);
                        }
                    }
                }
            } else if multi_sec {
                entries.push(section_folder_entry(
                    &outline,
                    &season_route,
                    0,
                    "全部课时",
                    &outline.episodes,
                    "全部",
                ));
                for sec in &outline.sections {
                    let badge = format!("{}课时", sec.episodes.len());
                    entries.push(section_folder_entry(
                        &outline,
                        &season_route,
                        sec.section_id,
                        &sec.title,
                        &sec.episodes,
                        &badge,
                    ));
                }
                if outline.episodes.len() <= INLINE_EPISODES_MAX_COUNT {
                    for sec in &outline.sections {
                        for ep in &sec.episodes {
                            entries.push(episode_to_entry(&outline, ep, Some(&sec.title)));
                        }
                    }
                }
            } else {
                for ep in &outline.episodes {
                    entries.push(episode_to_entry(&outline, ep, None));
                }
            }

            sanitize_entries(&mut entries);
            Ok(SourcePage {
                siblings: Vec::new(),
                revision: None,
                breadcrumbs: clean_breadcrumbs(route, Some(&outline.title)),
                source_id: source_id.into(),
                folder_id: route.page_folder_id(),
                parent_id: route.parent_id(),
                title: outline.title,
                entries,
                next_page: None,
                authenticated: true,
                auth_hint: None,
                filters: Vec::new(),
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Cheese Episode Selection & `/pugv/player/web/playurl` Stream Builder
// ---------------------------------------------------------------------------

fn locked_paid_message(outline_title: &str, ep_title: &str, is_free_enroll: bool) -> String {
    let c_outline = clean_text(outline_title, 200);
    let c_ep = clean_text(ep_title, 200);
    if is_free_enroll {
        format!("课时「{c_ep}」需登录并在 B站 免费报名课程《{c_outline}》后观看")
    } else {
        format!("课时「{c_ep}」需购买课程《{c_outline}》或登录已购账号后观看")
    }
}

/// Selects `target_ep` (or the first playable VOD episode in `target_section` / the course when
/// resolving a `playable_folder` `cheese:ss:*` or `CheeseSection`) and builds [`VideoMeta`] with
/// `entry_id = "cheese:ep:<ep_id>"` matching `VideoMeta.playlist` (`playable_folder` Invariant #1).
pub fn select_cheese_episode_meta(
    outline: &CheeseSeasonOutline,
    target_ep: Option<u64>,
    target_section: Option<u64>,
    source_id: &str,
) -> Result<(VideoMeta, CheeseEpisode), CheesePlayError> {
    if outline.episodes.is_empty() {
        return Err(CheesePlayError {
            message: format!("课程《{}》暂无可播放课时", outline.title),
            kind: SourceErrorKind::NotFound,
        });
    }

    let chosen = if let Some(want_ep) = target_ep {
        outline
            .episodes
            .iter()
            .find(|e| e.ep_id == want_ep)
            .cloned()
            .ok_or_else(|| CheesePlayError {
                message: format!("在课程《{}》中未找到课时 ep{want_ep}", outline.title),
                kind: SourceErrorKind::NotFound,
            })?
    } else {
        let pool: &[CheeseEpisode] = match target_section.filter(|&id| id > 0) {
            Some(sec_id) => {
                let sec = outline
                    .sections
                    .iter()
                    .find(|s| s.section_id == sec_id)
                    .ok_or_else(|| CheesePlayError {
                        message: format!("未找到课程章节 {sec_id}"),
                        kind: SourceErrorKind::NotFound,
                    })?;
                &sec.episodes
            }
            None => &outline.episodes,
        };
        if pool.is_empty() {
            return Err(CheesePlayError {
                message: format!("课程《{}》所选章节暂无课时", outline.title),
                kind: SourceErrorKind::NotFound,
            });
        }
        pool.iter()
            .find(|e| e.play_way != 2 && e.cid > 0 && e.access != CheeseEpisodeAccess::LockedPaid)
            .or_else(|| pool.iter().find(|e| e.play_way != 2 && e.cid > 0))
            .unwrap_or(&pool[0])
            .clone()
    };

    if chosen.play_way == 2 {
        return Err(CheesePlayError {
            message: format!(
                "课时「{}」为直播课，暂未生成点播视频，请前往 B站课堂 观看",
                chosen.title
            ),
            kind: SourceErrorKind::NotFound,
        });
    }
    if chosen.access == CheeseEpisodeAccess::LockedPaid && !outline.payed {
        let is_free_enroll = outline.price_label.as_deref() == Some("免费");
        return Err(CheesePlayError {
            message: locked_paid_message(&outline.title, &chosen.title, is_free_enroll),
            kind: SourceErrorKind::Auth,
        });
    }
    if chosen.cid == 0 {
        return Err(CheesePlayError {
            message: format!("课时「{}」缺少有效视频流 cid", chosen.title),
            kind: SourceErrorKind::NotFound,
        });
    }

    let multi_sec = outline.sections.len() > 1;
    let mut playlist = Vec::with_capacity(outline.episodes.len());
    let mut seen_vod = BTreeSet::new();
    let mut chosen_sec_title: Option<&str> = None;

    for sec in &outline.sections {
        for ep in &sec.episodes {
            if ep.ep_id == chosen.ep_id && multi_sec {
                chosen_sec_title = Some(sec.title.as_str());
            }
            if ep.play_way == 2 || ep.cid == 0 || !seen_vod.insert(ep.ep_id) {
                continue;
            }
            let pl_title = if multi_sec {
                format!("[{}] P{} · {}", sec.title, ep.index, ep.title)
            } else {
                format!("P{} · {}", ep.index, ep.title)
            };
            let pl_sub = episode_badge(outline, ep);
            playlist.push(PlaylistEntry {
                details: None,
                variants: Vec::new(),
                kind: Some(SourceEntryKind::Video),
                duration: (ep.duration_secs > 0)
                    .then_some((ep.duration_secs as f64).min(MAX_HOST_DURATION_SECS)),
                subtitle: pl_sub,
                source_id: source_id.to_owned(),
                entry_id: format!("cheese:ep:{}", ep.ep_id),
                title: clean_text(&pl_title, 240),
            });
        }
    }

    let entry_id = format!("cheese:ep:{}", chosen.ep_id);
    let active_pos = playlist
        .iter()
        .position(|p| p.entry_id == entry_id)
        .unwrap_or(0);
    let part_count = playlist.len().max(1);
    let full_title = match chosen_sec_title {
        Some(sec_t) => format!(
            "{} · [{}] P{} {}",
            outline.title, sec_t, chosen.index, chosen.title
        ),
        None => format!("{} · P{} {}", outline.title, chosen.index, chosen.title),
    };
    let cover = chosen
        .cover
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| outline.cover.clone());

    let meta = VideoMeta {
        bvid: String::new(),
        aid: chosen.aid,
        cid: chosen.cid,
        ep_id: Some(chosen.ep_id),
        season_id: Some(outline.season_id),
        is_cheese: true,
        up_mid: (outline.up_mid > 0).then_some(outline.up_mid),
        directory_folder_id: Some(format!("cheese:ss:{}", outline.season_id)),
        title: clean_text(&full_title, 400),
        source_id: source_id.to_owned(),
        entry_id,
        playlist,
        series_title: outline.title.clone(),
        owner: outline.up_name.clone(),
        cover,
        part_index: active_pos + 1,
        part_count,
    };

    Ok((meta, chosen))
}

/// Centers a bounded `ResolvedMedia.playlist` window around `active_entry_id` so large courses
/// (e.g. 600–838 lessons) stay well below Iris's 64 KiB IPC limit while guaranteeing
/// `playable_folder` Invariant #1 (`active_entry_id` is always inside `ResolvedMedia.playlist`).
fn window_cheese_playlist(items: &[PlaylistEntry], active_entry_id: &str) -> Vec<PlaylistEntry> {
    if items.is_empty() {
        return Vec::new();
    }
    let active_idx = items
        .iter()
        .position(|p| p.entry_id == active_entry_id)
        .unwrap_or(0);
    let half = PLAYLIST_WINDOW_MAX_ITEMS / 2;
    let mut start = active_idx.saturating_sub(half);
    let end = (start + PLAYLIST_WINDOW_MAX_ITEMS).min(items.len());
    if end - start < PLAYLIST_WINDOW_MAX_ITEMS {
        start = end.saturating_sub(PLAYLIST_WINDOW_MAX_ITEMS);
    }

    let mut out: Vec<PlaylistEntry> = Vec::with_capacity(end - start);
    let mut bytes = 0usize;
    for item in &items[start..end] {
        let mut clean = item.clone();
        clean.title = clean_text(&clean.title, 200);
        if clean.title.is_empty() {
            clean.title = clean.entry_id.clone();
        }
        clean.subtitle = clean
            .subtitle
            .take()
            .map(|s| clean_text(&s, 96))
            .filter(|s| !s.is_empty());
        let est = clean.source_id.len()
            + clean.entry_id.len()
            + clean.title.len()
            + clean.subtitle.as_ref().map_or(0, String::len)
            + 72;
        if bytes + est > PLAYLIST_WINDOW_BYTE_BUDGET
            && out.iter().any(|p| p.entry_id == active_entry_id)
        {
            break;
        }
        bytes += est;
        out.push(clean);
    }
    out
}

fn mp4_qn_label(qn: u32) -> &'static str {
    match qn {
        127 => "8K 超高清",
        126 => "杜比视界",
        125 => "HDR 真彩",
        120 => "4K 超清",
        116 => "1080P 60帧",
        112 => "1080P 高码率",
        80 => "1080P 高清",
        74 => "720P 60帧",
        64 => "720P 高清",
        32 => "480P 清晰",
        16 => "360P 流畅",
        _ => "MP4",
    }
}

struct Mp4Candidate {
    variant_id: String,
    label: String,
    qn: u32,
    urls: Vec<String>,
}

fn extract_cheese_mp4_candidates(root: &Value, is_preview: bool) -> Vec<Mp4Candidate> {
    let mut by_qn: Vec<(u32, Vec<String>)> = Vec::new();
    let mut push_qn_urls = |qn: u32, seg_arr: &[Value]| {
        let Some(first_seg) = seg_arr.first() else {
            return;
        };
        let urls = collect_sorted_urls(first_seg);
        if urls.is_empty() {
            return;
        }
        if let Some((_, existing)) = by_qn.iter_mut().find(|(q, _)| *q == qn) {
            for u in urls {
                if !existing.contains(&u) {
                    existing.push(u);
                }
            }
        } else {
            by_qn.push((qn, urls));
        }
    };

    // 1. Quality-grouped `durls: [{ quality, durl: [{ url, backup_url }] }]` (present on PUGV MP4 previews!).
    if let Some(durls) = root.get("durls").and_then(Value::as_array) {
        for group in durls {
            let qn = group.get("quality").and_then(Value::as_u64).unwrap_or(80) as u32;
            if let Some(inner) = group.get("durl").and_then(Value::as_array) {
                push_qn_urls(qn, inner);
            } else {
                push_qn_urls(qn, std::slice::from_ref(group));
            }
        }
    }

    // 2. Top-level `durl: [{ url, backup_url }]` with `root.quality`.
    if let Some(durl) = root.get("durl").and_then(Value::as_array) {
        let qn = root.get("quality").and_then(Value::as_u64).unwrap_or(80) as u32;
        push_qn_urls(qn, durl);
    }

    by_qn.sort_by_key(|a| std::cmp::Reverse(a.0));
    let suffix = if is_preview {
        " · MP4 试看"
    } else {
        " · MP4"
    };

    if by_qn.len() == 1 && by_qn[0].1.len() > 1 {
        // Single quality with multiple CDN mirrors: expose both quality ID and mirror line variants.
        let (qn, ref urls) = by_qn[0];
        urls.iter()
            .take(6)
            .enumerate()
            .map(|(idx, u)| Mp4Candidate {
                variant_id: if idx == 0 {
                    format!("mp4.{qn}")
                } else {
                    format!("line.{idx}")
                },
                label: format!("{}{} (线路 {})", mp4_qn_label(qn), suffix, idx + 1),
                qn,
                urls: vec![u.clone()],
            })
            .collect()
    } else {
        by_qn
            .into_iter()
            .take(12)
            .map(|(qn, urls)| Mp4Candidate {
                variant_id: format!("mp4.{qn}"),
                label: format!("{}{suffix}", mp4_qn_label(qn)),
                qn,
                urls,
            })
            .collect()
    }
}

/// Parses `/pugv/player/web/playurl` (`data` wrapper), supporting DASH (`data.dash`),
/// 5-minute MP4 preview fallback (`data.durl` / `data.durls`, returning `is_preview = true`),
/// and locked `-403` (`SourceErrorKind::Auth`).
pub fn parse_cheese_playurl(
    json: &Value,
    meta: &VideoMeta,
    requested_variant: Option<&str>,
    prefs: &Preferences,
    session: &StoredSession,
) -> Result<(ResolvedMedia, bool), CheesePlayError> {
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let raw_msg = {
            let m = json
                .get("message")
                .or_else(|| json.get("msg"))
                .and_then(Value::as_str)
                .map(|s| clean_text(s, 200))
                .filter(|s| !s.is_empty());
            m.unwrap_or_else(|| "无法获取课堂播放地址".into())
        };
        return match code {
            -403 | -10403 => {
                let raw_title = if meta.series_title.is_empty() {
                    &meta.title
                } else {
                    &meta.series_title
                };
                let title = clean_text(raw_title, 200);
                let message = if session.is_authenticated() {
                    format!("该课堂课时需购买或报名《{title}》后观看（{raw_msg}）")
                } else {
                    format!(
                        "该课堂课时为付费/报名内容，请先登录已购账号后观看《{title}》（{raw_msg}）"
                    )
                };
                Err(CheesePlayError {
                    message,
                    kind: SourceErrorKind::Auth,
                })
            }
            -101 | -401 => Err(CheesePlayError {
                message: format!("请先登录哔哩哔哩账号后观看课堂课时（{raw_msg}）"),
                kind: SourceErrorKind::Auth,
            }),
            -404 => Err(CheesePlayError {
                message: format!("课堂课时不存在或已下架（{raw_msg}）"),
                kind: SourceErrorKind::NotFound,
            }),
            _ => Err(CheesePlayError {
                message: format!("获取课堂播放流失败：{raw_msg} (code={code})"),
                kind: SourceErrorKind::Network,
            }),
        };
    }

    let root = json
        .get("data")
        .or_else(|| json.pointer("/result/video_info"))
        .or_else(|| json.get("result"))
        .ok_or_else(|| CheesePlayError {
            message: "课堂播放响应缺少 data 节点".into(),
            kind: SourceErrorKind::Network,
        })?;

    let is_preview = root
        .get("is_preview")
        .and_then(Value::as_u64)
        .is_some_and(|v| v >= 1)
        || root
            .get("is_preview")
            .and_then(Value::as_bool)
            .unwrap_or(false);

    let ep_id = meta
        .ep_id
        .or_else(|| {
            meta.entry_id
                .strip_prefix("cheese:ep:")
                .and_then(|s| s.parse::<u64>().ok())
        })
        .unwrap_or(0);
    let headers = cheese_media_headers(ep_id);
    let clean_title = {
        let t = clean_text(&meta.title, 400);
        if t.is_empty() {
            format!("课堂课时 ep{ep_id}")
        } else {
            t
        }
    };

    if let Some(dash) = root.get("dash").filter(|v| v.is_object()) {
        let mut media =
            build_dash_media(dash, meta, requested_variant, prefs, &headers).map_err(|e| {
                CheesePlayError {
                    message: format!("解析课堂 DASH 视频流失败：{e}"),
                    kind: SourceErrorKind::Network,
                }
            })?;
        media.stream.title = Some(clean_title);
        media.playlist = window_cheese_playlist(&meta.playlist, &meta.entry_id);
        return Ok((media, is_preview));
    }

    let candidates = extract_cheese_mp4_candidates(root, is_preview);
    if !candidates.is_empty() {
        let chosen_idx = requested_variant
            .and_then(|want| candidates.iter().position(|c| c.variant_id == want))
            .or_else(|| candidates.iter().position(|c| c.qn <= prefs.preferred_qn))
            .unwrap_or(0);
        let chosen = &candidates[chosen_idx];
        let variants: Vec<StreamVariant> = if candidates.len() > 1 {
            candidates
                .iter()
                .map(|c| StreamVariant {
                    id: c.variant_id.clone(),
                    label: c.label.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        let active_variant = (candidates.len() > 1).then(|| chosen.variant_id.clone());

        let media = ResolvedMedia {
            default_start: None,
            details: None,
            playlist_index: None,
            start_position_secs: None,
            chapters: Vec::new(),
            heat: Vec::new(),
            skip: Vec::new(),
            stream: StreamSpec {
                source_id: (!meta.source_id.is_empty()).then(|| meta.source_id.clone()),
                entry_id: (!meta.entry_id.is_empty()).then(|| meta.entry_id.clone()),
                title: Some(clean_title),
                kind: Some(SourceEntryKind::Video),
                is_live: false,
                source: StreamSource::DirectHttp {
                    primary: RemoteResource {
                        url: chosen.urls[0].clone(),
                        headers,
                        origin_grant: None,
                    },
                    fallback_urls: Vec::new(),
                    identity: None,
                },
                variants,
                active_variant,
                audio_tracks: Vec::new(),
                subtitles: Vec::new(),
            },
            playlist: window_cheese_playlist(&meta.playlist, &meta.entry_id),
        };
        return Ok((media, is_preview));
    }

    Err(CheesePlayError {
        message: if session.is_authenticated() {
            "未返回可播放的课堂视频流，请确认当前账号已购买或报名该课程".into()
        } else {
            "未返回可播放的课堂视频流，请先登录已购账号后重试".into()
        },
        kind: SourceErrorKind::Auth,
    })
}
