//! Bilibili Cheese (`B站课堂` / PUGV) domain contracts, URL builders, discovery & user-library
//! catalog parsers, `/pugv/view/web/season/v2` 2-mode chapter outline parser, and
//! `/pugv/player/web/playurl` DASH + MP4 preview stream builder.
//!
//! Owned exclusively by `wt-cheese` (`src/cheese.rs` + `src/tests/cheese.rs`).

use crate::{
    auth::{Preferences, StoredSession, USER_AGENT},
    catalog::cover_resource,
    playback::VideoMeta,
    route::{FolderNode, FolderRoute, sanitize_badge},
    wbi,
};
use iris_plugin_sdk::api::{
    SourceEntryKind, SourceErrorKind,
    v2::source::{ResolvedMedia, SourceEntry, SourcePage},
};
use serde_json::Value;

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

/// Converts a [`CheeseCourseCard`] into a `playable_folder: true` [`SourceEntry`] whose
/// `entry.id` preserves `parent_route` breadcrumb ancestry when browsed from a parent folder.
pub fn course_card_to_entry(
    card: &CheeseCourseCard,
    parent_route: Option<&FolderRoute>,
) -> SourceEntry {
    let node = FolderNode::CheeseSeason {
        season_id: card.season_id,
    };
    let route = match parent_route {
        Some(parent) => parent.child(node, &card.title),
        None => FolderRoute::root(node, &card.title),
    };
    SourceEntry {
        badge: card.badge.as_deref().and_then(sanitize_badge),
        description: card.description.clone(),
        watched_ratio: None,
        actions: Vec::new(),
        playable_folder: true,
        id: route.encode(),
        name: card.title.clone(),
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: card.subtitle.clone(),
        variants: Vec::new(),
        thumbnail: cover_resource(card.cover.as_deref()),
    }
}

// ---------------------------------------------------------------------------
// Cheese Catalog & Directory Parsers (implemented in `wt-cheese`)
// ---------------------------------------------------------------------------

pub fn parse_cheese_home_page(
    _source_id: &str,
    _json: &Value,
    _authenticated: bool,
) -> Result<SourcePage, String> {
    Err("B站课堂首页解析尚未接入".into())
}

pub fn parse_cheese_category_page(
    _source_id: &str,
    _route: &FolderRoute,
    _page_num: u32,
    _query: Option<&str>,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("B站课堂分类解析尚未接入".into())
}

pub fn parse_cheese_hot_page(
    _source_id: &str,
    _route: &FolderRoute,
    _page_num: u32,
    _query: Option<&str>,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("B站课堂热门榜解析尚未接入".into())
}

pub fn parse_cheese_search_page(
    _source_id: &str,
    _keyword: &str,
    _page_num: u32,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("B站课堂搜索解析尚未接入".into())
}

pub fn parse_cheese_paid_page(
    _source_id: &str,
    _route: &FolderRoute,
    _page_num: u32,
    _query: Option<&str>,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("B站课堂已购课程解析尚未接入".into())
}

pub fn parse_cheese_fav_page(
    _source_id: &str,
    _route: &FolderRoute,
    _page_num: u32,
    _query: Option<&str>,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("B站课堂收藏课程解析尚未接入".into())
}

pub fn parse_cheese_space_page(
    _source_id: &str,
    _route: &FolderRoute,
    _page_num: u32,
    _query: Option<&str>,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("UP主课堂列表解析尚未接入".into())
}

pub fn parse_cheese_season_directory(
    _source_id: &str,
    _route: &FolderRoute,
    _query: Option<&str>,
    _json: &Value,
) -> Result<SourcePage, String> {
    Err("B站课堂课程目录解析尚未接入".into())
}

// ---------------------------------------------------------------------------
// Cheese Outline & Playback Stream Parsers (implemented in `wt-cheese`)
// ---------------------------------------------------------------------------

pub fn parse_cheese_season_outline(_json: &Value) -> Result<CheeseSeasonOutline, String> {
    Err("B站课堂课程大纲解析尚未接入".into())
}

/// Selects `target_ep` (or the first playable VOD episode in `target_section` / the course when
/// resolving a `playable_folder` `cheese:ss:*` or `CheeseSection`) and builds [`VideoMeta`] with
/// `entry_id = "cheese:ep:<ep_id>"` matching `VideoMeta.playlist` (`playable_folder` Invariant #1).
pub fn select_cheese_episode_meta(
    _outline: &CheeseSeasonOutline,
    _target_ep: Option<u64>,
    _target_section: Option<u64>,
    _source_id: &str,
) -> Result<(VideoMeta, CheeseEpisode), CheesePlayError> {
    Err(CheesePlayError {
        message: "B站课堂课时选集尚未接入".into(),
        kind: SourceErrorKind::Network,
    })
}

/// Parses `/pugv/player/web/playurl` (`data` wrapper), supporting DASH (`data.dash`),
/// 5-minute MP4 preview fallback (`data.durl` / `data.durls`, returning `is_preview = true`),
/// and locked `-403` (`SourceErrorKind::Auth`).
pub fn parse_cheese_playurl(
    _json: &Value,
    _meta: &VideoMeta,
    _requested_variant: Option<&str>,
    _prefs: &Preferences,
    _session: &StoredSession,
) -> Result<(ResolvedMedia, bool), CheesePlayError> {
    Err(CheesePlayError {
        message: "B站课堂播放流解析尚未接入".into(),
        kind: SourceErrorKind::Network,
    })
}
