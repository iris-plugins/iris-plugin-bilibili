//! BiliSail-aligned `playurl` resolution for UGC, Multi-Section/Multi-P Collections,
//! UP Series, Medialists, PGC (Bangumi/Cinema + Extra Sections), and Live:
//! split-track DASH `.m4s` (`DirectHttp` video + `Attachment` audio), `upos` CDN
//! preference over MCDN/PCDN, `StreamVariant` quality/codec selection, and sliding-window playlists.

pub(crate) mod dash;

use crate::{
    auth::{Preferences, StoredSession, sanitize_text},
    wbi::{PlayHint, normalize_bvid},
};
use dash::{build_dash_media, cdn_priority, collect_sorted_urls, url_port_allowed};
use iris_plugin_sdk::api::{
    SourceEntryKind,
    v2::{
        source::{PlaylistEntry, ResolvedMedia},
        stream::{RemoteResource, StreamSource, StreamSpec},
    },
};
use serde_json::Value;

/// Maximum serialized UTF-8 byte budget for `ResolvedMedia.playlist` so the full
/// `ResolveStream` IPC message never approaches Iris's 64 KiB `MESSAGE_LIMIT`.
pub const PLAYLIST_WINDOW_BYTE_BUDGET: usize = 48 * 1024;
/// Hard item cap under `iris-api`'s 1000-entry `ResolvedMedia.playlist` ceiling.
pub const PLAYLIST_WINDOW_MAX_ITEMS: usize = 960;

#[derive(Clone, Debug, Default)]
pub struct VideoMeta {
    pub bvid: String,
    pub aid: u64,
    pub cid: u64,
    pub ep_id: Option<u64>,
    pub season_id: Option<u64>,
    pub is_cheese: bool,
    pub up_mid: Option<u64>,
    pub directory_folder_id: Option<String>,
    pub title: String,
    pub source_id: String,
    pub entry_id: String,
    pub playlist: Vec<PlaylistEntry>,
    /// Video or season title without the part / episode suffix.
    pub series_title: String,
    /// Uploader name (UGC) or season type label (PGC); may be empty.
    pub owner: String,
    /// Raw cover URL from the API; validated by `catalog::cover_resource` before display.
    pub cover: String,
    /// 1-based position among all parts / episodes, and their total (1 for a single video).
    pub part_index: usize,
    pub part_count: usize,
}

/// Playable item parsed from `/x/v2/medialist/resource/list`, `/x/series/archives`,
/// `/x/v3/fav/resource/list`, or `/x/v2/history/toview/web`.
#[derive(Clone, Debug)]
pub struct CollectionListItem {
    pub bvid: String,
    pub aid: u64,
    pub title: String,
    pub duration: Option<f64>,
    /// `(cid, page_no, part_title, duration)` when `pages.len() > 1` is known upfront.
    pub parts: Vec<(u64, u64, String, Option<f64>)>,
}

/// Strips all host-disallowed bidi/BOM format characters (`\u{061C}`, `\u{200E}..=\u{200F}`,
/// `\u{202A}..=\u{202E}`, `\u{2066}..=\u{2069}`, `\u{FEFF}`) alongside control chars.
fn clean_media_text(raw: &str, max_bytes: usize) -> String {
    let filtered: String = raw
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{061C}'
                    | '\u{200E}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
        })
        .collect();
    sanitize_text(&filtered, max_bytes)
}

/// Builds a centered sliding window around `active_entry_id` within [`PLAYLIST_WINDOW_BYTE_BUDGET`]
/// and `<= 960` entries so `ResolvedMedia.playlist` always contains the active entry (`playable_folder`
/// Invariant #1) while staying safely below the 64 KiB IPC limit.
pub fn windowed_playlist(items: &[PlaylistEntry], active_entry_id: &str) -> Vec<PlaylistEntry> {
    if items.is_empty() {
        return Vec::new();
    }
    let sanitize_item = |raw: &PlaylistEntry| -> (PlaylistEntry, usize) {
        let mut clean = raw.clone();
        clean.title = clean_media_text(&clean.title, 200);
        if clean.title.is_empty() {
            clean.title = clean_media_text(&clean.entry_id, 120);
        }
        clean.subtitle = clean
            .subtitle
            .take()
            .map(|s| clean_media_text(&s, 160))
            .filter(|s| !s.is_empty());
        clean.duration = clean
            .duration
            .filter(|d| d.is_finite() && *d >= 0.0 && *d <= 604_800.0);
        let approx_bytes = clean.source_id.len()
            + clean.entry_id.len()
            + clean.title.len()
            + clean.subtitle.as_ref().map_or(0, String::len)
            + 96;
        (clean, approx_bytes)
    };

    let center = items
        .iter()
        .position(|p| p.entry_id == active_entry_id)
        .unwrap_or(0);

    let mut include = vec![false; items.len()];
    let mut cleaned: Vec<Option<PlaylistEntry>> = vec![None; items.len()];
    let mut used_bytes = 0usize;
    let mut count = 0usize;

    let mut try_add = |idx: usize| -> bool {
        if count >= PLAYLIST_WINDOW_MAX_ITEMS {
            return false;
        }
        let (item, item_bytes) = sanitize_item(&items[idx]);
        if count > 0 && used_bytes + item_bytes > PLAYLIST_WINDOW_BYTE_BUDGET {
            return false;
        }
        used_bytes += item_bytes;
        count += 1;
        include[idx] = true;
        cleaned[idx] = Some(item);
        true
    };

    let _ = try_add(center);
    let mut step = 1usize;
    while center >= step || center + step < items.len() {
        let mut progressed = false;
        if center + step < items.len() {
            if !try_add(center + step) {
                break;
            }
            progressed = true;
        }
        if center >= step {
            if !try_add(center - step) {
                break;
            }
            progressed = true;
        }
        if !progressed {
            break;
        }
        step += 1;
    }

    cleaned
        .into_iter()
        .enumerate()
        .filter_map(|(i, slot)| include[i].then_some(slot).flatten())
        .collect()
}

pub fn parse_ugc_view(
    json: &Value,
    requested_cid: Option<u64>,
    requested_page: usize,
    source_id: &str,
) -> Result<VideoMeta, String> {
    parse_ugc_view_with_options(
        json,
        requested_cid,
        requested_page,
        None,
        &PlayHint::default(),
        false,
        None,
        None,
        source_id,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn parse_ugc_view_with_options(
    json: &Value,
    requested_cid: Option<u64>,
    requested_page: usize,
    target_section_id: Option<u64>,
    hint: &PlayHint,
    prefer_season_start: bool,
    playlist_override: Option<&[PlaylistEntry]>,
    directory_override: Option<&str>,
    source_id: &str,
) -> Result<VideoMeta, String> {
    if json.get("code").and_then(Value::as_i64) != Some(0) {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("无法获取稿件信息");
        return Err(msg.to_owned());
    }
    let data = json.get("data").ok_or_else(|| "缺少视频详情".to_owned())?;
    let view_bvid = data
        .get("bvid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "缺少 bvid".to_owned())?
        .to_owned();
    let view_aid = data.get("aid").and_then(Value::as_u64).unwrap_or(0);
    let view_title = data
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&view_bvid)
        .to_owned();
    let owner_name = data
        .pointer("/owner/name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let owner_mid = data
        .pointer("/owner/mid")
        .and_then(Value::as_u64)
        .filter(|&m| m > 0);
    let view_cover = data
        .get("pic")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let view_pages = data
        .get("pages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Parse complete multi-section + multi-P `ugc_season` when present and no external list override is active.
    if playlist_override.is_none()
        && let Some(ugc_season) = data.get("ugc_season")
        && let Some(raw_sections) = ugc_season.get("sections").and_then(Value::as_array)
    {
        let season_id = ugc_season
            .get("id")
            .or_else(|| data.get("season_id"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let season_mid = ugc_season
            .get("mid")
            .and_then(Value::as_u64)
            .filter(|&m| m > 0)
            .or(owner_mid)
            .unwrap_or(0);
        let season_title = ugc_season
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&view_title)
            .to_owned();

        let non_empty_sections: Vec<&Value> = raw_sections
            .iter()
            .filter(|sec| {
                sec.get("episodes")
                    .and_then(Value::as_array)
                    .is_some_and(|eps| {
                        eps.iter().any(|e| {
                            e.get("bvid")
                                .and_then(Value::as_str)
                                .is_some_and(|b| !b.is_empty())
                        })
                    })
            })
            .collect();

        if !non_empty_sections.is_empty() {
            struct ExpandedSeasonEntry {
                section_id: u64,
                bvid: String,
                aid: u64,
                cid: u64,
                page_no: usize,
                is_multi_page: bool,
                ep_title: String,
                part_title: String,
                cover: String,
                playlist_entry: PlaylistEntry,
            }

            let multi_section = non_empty_sections.len() > 1;
            let mut expanded: Vec<ExpandedSeasonEntry> = Vec::new();

            for sec in &non_empty_sections {
                let sec_id = sec.get("id").and_then(Value::as_u64).unwrap_or(0);
                let sec_title = sec
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let Some(eps) = sec.get("episodes").and_then(Value::as_array) else {
                    continue;
                };
                for ep in eps {
                    let Some(ep_bvid) = ep
                        .get("bvid")
                        .and_then(Value::as_str)
                        .and_then(normalize_bvid)
                    else {
                        continue;
                    };
                    let ep_aid = ep
                        .get("aid")
                        .or_else(|| ep.pointer("/arc/aid"))
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| if ep_bvid == view_bvid { view_aid } else { 0 });
                    let ep_title = ep
                        .get("title")
                        .or_else(|| ep.pointer("/arc/title"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&ep_bvid)
                        .to_owned();
                    let ep_cover = ep
                        .pointer("/arc/pic")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&view_cover)
                        .to_owned();

                    let ep_pages_slice: Vec<Value> = if ep_bvid == view_bvid && view_pages.len() > 1
                    {
                        let inline = ep
                            .get("pages")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                        if inline >= view_pages.len() {
                            ep.get("pages")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            view_pages.clone()
                        }
                    } else {
                        ep.get("pages")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default()
                    };

                    if ep_pages_slice.len() > 1 {
                        for (p_idx, p) in ep_pages_slice.iter().enumerate() {
                            let Some(p_cid) =
                                p.get("cid").and_then(Value::as_u64).filter(|&c| c > 0)
                            else {
                                continue;
                            };
                            let page_no = p
                                .get("page")
                                .and_then(Value::as_u64)
                                .map(|n| n as usize)
                                .unwrap_or(p_idx + 1)
                                .max(1);
                            let part = p.get("part").and_then(Value::as_str).unwrap_or("").trim();
                            let item_title = match (
                                multi_section.then_some(sec_title).flatten(),
                                part.is_empty() || part == ep_title,
                            ) {
                                (Some(st), true) => format!("[{st}] {ep_title} · P{page_no}"),
                                (Some(st), false) => {
                                    format!("[{st}] {ep_title} · P{page_no} {part}")
                                }
                                (None, true) => format!("{ep_title} · P{page_no}"),
                                (None, false) => format!("{ep_title} · P{page_no} {part}"),
                            };
                            let entry_id = format!("ugc:{ep_bvid}:{p_cid}");
                            expanded.push(ExpandedSeasonEntry {
                                section_id: sec_id,
                                bvid: ep_bvid.clone(),
                                aid: ep_aid,
                                cid: p_cid,
                                page_no,
                                is_multi_page: true,
                                ep_title: ep_title.clone(),
                                part_title: part.to_owned(),
                                cover: ep_cover.clone(),
                                playlist_entry: PlaylistEntry {
                                    details: None,
                                    variants: Vec::new(),
                                    kind: Some(SourceEntryKind::Video),
                                    duration: p.get("duration").and_then(Value::as_f64),
                                    subtitle: None,
                                    source_id: source_id.into(),
                                    entry_id,
                                    title: item_title,
                                },
                            });
                        }
                    } else {
                        let ep_cid = ep
                            .get("cid")
                            .or_else(|| ep.pointer("/page/cid"))
                            .or_else(|| ep_pages_slice.first().and_then(|p| p.get("cid")))
                            .and_then(Value::as_u64)
                            .unwrap_or_else(|| {
                                if ep_bvid == view_bvid {
                                    data.get("cid").and_then(Value::as_u64).unwrap_or(0)
                                } else {
                                    0
                                }
                            });
                        if ep_cid == 0 {
                            continue;
                        }
                        let duration = ep
                            .pointer("/arc/duration")
                            .or_else(|| ep.pointer("/page/duration"))
                            .and_then(Value::as_f64);
                        let item_title =
                            if let Some(st) = multi_section.then_some(sec_title).flatten() {
                                format!("[{st}] {ep_title}")
                            } else {
                                ep_title.clone()
                            };
                        expanded.push(ExpandedSeasonEntry {
                            section_id: sec_id,
                            bvid: ep_bvid.clone(),
                            aid: ep_aid,
                            cid: ep_cid,
                            page_no: 1,
                            is_multi_page: false,
                            ep_title,
                            part_title: String::new(),
                            cover: ep_cover,
                            playlist_entry: PlaylistEntry {
                                details: None,
                                variants: Vec::new(),
                                kind: Some(SourceEntryKind::Video),
                                duration,
                                subtitle: None,
                                source_id: source_id.into(),
                                entry_id: ep_bvid,
                                title: item_title,
                            },
                        });
                    }
                }
            }

            if !expanded.is_empty() {
                let want_page = hint.page.unwrap_or(requested_page).max(1);
                let selected_idx = if let Some(cid) = requested_cid {
                    expanded
                        .iter()
                        .position(|e| e.bvid == view_bvid && e.cid == cid)
                        .or_else(|| expanded.iter().position(|e| e.cid == cid))
                } else if let Some(ref h_bv) = hint.bvid {
                    expanded
                        .iter()
                        .position(|e| &e.bvid == h_bv && e.page_no == want_page)
                        .or_else(|| expanded.iter().position(|e| &e.bvid == h_bv))
                } else if let Some(h_oid) = hint.oid {
                    expanded
                        .iter()
                        .position(|e| e.aid == h_oid && e.page_no == want_page)
                        .or_else(|| expanded.iter().position(|e| e.aid == h_oid))
                } else if let Some(sec_id) = target_section_id {
                    expanded.iter().position(|e| e.section_id == sec_id)
                } else if prefer_season_start {
                    Some(0)
                } else {
                    expanded
                        .iter()
                        .position(|e| e.bvid == view_bvid && e.page_no == want_page)
                        .or_else(|| expanded.iter().position(|e| e.bvid == view_bvid))
                }
                .unwrap_or(0);

                let sel = &expanded[selected_idx];
                let full_title = if sel.is_multi_page
                    && !sel.part_title.is_empty()
                    && sel.part_title != sel.ep_title
                {
                    format!("{} · {}", sel.ep_title, sel.part_title)
                } else if sel.bvid == view_bvid && !sel.is_multi_page {
                    view_title.clone()
                } else {
                    sel.ep_title.clone()
                };
                let dir_fid = directory_override.map(str::to_owned).or_else(|| {
                    if season_id > 0 {
                        if let Some(sec_id) = target_section_id {
                            Some(format!(
                                "season:{season_mid}:{season_id}:sec:{sec_id}:{}",
                                sel.bvid
                            ))
                        } else {
                            Some(format!("season:{season_mid}:{season_id}:{}", sel.bvid))
                        }
                    } else {
                        None
                    }
                });
                let playlist: Vec<PlaylistEntry> =
                    expanded.iter().map(|e| e.playlist_entry.clone()).collect();
                let part_count = playlist.len();
                return Ok(VideoMeta {
                    bvid: sel.bvid.clone(),
                    aid: sel.aid,
                    cid: sel.cid,
                    ep_id: None,
                    season_id: (season_id > 0).then_some(season_id),
                    is_cheese: false,
                    up_mid: (season_mid > 0).then_some(season_mid).or(owner_mid),
                    directory_folder_id: dir_fid,
                    title: full_title,
                    source_id: source_id.into(),
                    entry_id: sel.playlist_entry.entry_id.clone(),
                    playlist,
                    series_title: season_title,
                    owner: owner_name,
                    cover: sel.cover.clone(),
                    part_index: selected_idx + 1,
                    part_count,
                });
            }
        }
    }

    // Standalone video (1-P or Multi-P), or video resolved inside an external list (`playlist_override`).
    let mut chosen_cid = data.get("cid").and_then(Value::as_u64).unwrap_or(0);
    let mut part_title = String::new();
    if let Some(cid) = requested_cid {
        if let Some(p) = view_pages
            .iter()
            .find(|p| p.get("cid").and_then(Value::as_u64) == Some(cid))
        {
            chosen_cid = cid;
            part_title = p
                .get("part")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
        }
    } else if let Some(p) = view_pages.get(requested_page.saturating_sub(1))
        && let Some(cid) = p.get("cid").and_then(Value::as_u64)
    {
        chosen_cid = cid;
        if view_pages.len() > 1 {
            part_title = p
                .get("part")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
        }
    }
    if chosen_cid == 0 {
        return Err("未能解析视频分P cid".into());
    }

    let entry_id = if view_pages.len() > 1 {
        format!("ugc:{view_bvid}:{chosen_cid}")
    } else {
        view_bvid.clone()
    };
    let full_title = if part_title.is_empty() || part_title == view_title {
        view_title.clone()
    } else {
        format!("{view_title} · {part_title}")
    };

    if let Some(ext_playlist) = playlist_override {
        let mut playlist = Vec::with_capacity(ext_playlist.len() + view_pages.len());
        let already_has_entry = ext_playlist.iter().any(|p| p.entry_id == entry_id);
        for item in ext_playlist {
            if !already_has_entry && view_pages.len() > 1 && item.entry_id == view_bvid {
                for p in &view_pages {
                    if let Some(cid) = p.get("cid").and_then(Value::as_u64) {
                        let no = p.get("page").and_then(Value::as_u64).unwrap_or(1);
                        let part = p.get("part").and_then(Value::as_str).unwrap_or("");
                        playlist.push(PlaylistEntry {
                            details: None,
                            variants: Vec::new(),
                            kind: Some(SourceEntryKind::Video),
                            duration: p.get("duration").and_then(Value::as_f64),
                            subtitle: None,
                            source_id: source_id.into(),
                            entry_id: format!("ugc:{view_bvid}:{cid}"),
                            title: if part.is_empty() {
                                format!("{view_title} · P{no}")
                            } else {
                                format!("{view_title} · P{no} {part}")
                            },
                        });
                    }
                }
            } else {
                playlist.push(PlaylistEntry {
                    source_id: source_id.into(),
                    ..item.clone()
                });
            }
        }
        if !playlist.iter().any(|p| p.entry_id == entry_id) {
            playlist.insert(
                0,
                PlaylistEntry {
                    details: None,
                    variants: Vec::new(),
                    kind: Some(SourceEntryKind::Video),
                    duration: data.get("duration").and_then(Value::as_f64),
                    subtitle: None,
                    source_id: source_id.into(),
                    entry_id: entry_id.clone(),
                    title: full_title.clone(),
                },
            );
        }
        let idx = playlist
            .iter()
            .position(|p| p.entry_id == entry_id)
            .unwrap_or(0);
        let part_count = playlist.len();
        return Ok(VideoMeta {
            bvid: view_bvid,
            aid: view_aid,
            cid: chosen_cid,
            ep_id: None,
            season_id: None,
            is_cheese: false,
            up_mid: owner_mid,
            directory_folder_id: directory_override
                .map(str::to_owned)
                .or_else(|| owner_mid.map(|m| format!("space:{m}"))),
            title: full_title,
            source_id: source_id.into(),
            entry_id,
            playlist,
            series_title: view_title,
            owner: owner_name,
            cover: view_cover,
            part_index: idx + 1,
            part_count,
        });
    }

    let mut playlist = Vec::new();
    let (part_index, part_count, directory_folder_id) = if view_pages.len() > 1 {
        let idx = view_pages
            .iter()
            .position(|p| p.get("cid").and_then(Value::as_u64) == Some(chosen_cid))
            .unwrap_or(0);
        for p in &view_pages {
            if let Some(cid) = p.get("cid").and_then(Value::as_u64) {
                let no = p.get("page").and_then(Value::as_u64).unwrap_or(1);
                let part = p.get("part").and_then(Value::as_str).unwrap_or("");
                playlist.push(PlaylistEntry {
                    details: None,
                    variants: Vec::new(),
                    kind: Some(SourceEntryKind::Video),
                    duration: p.get("duration").and_then(Value::as_f64),
                    subtitle: None,
                    source_id: source_id.into(),
                    entry_id: format!("ugc:{view_bvid}:{cid}"),
                    title: if part.is_empty() {
                        format!("P{no}")
                    } else {
                        format!("P{no} · {part}")
                    },
                });
            }
        }
        (
            idx + 1,
            playlist.len().max(1),
            directory_override
                .map(str::to_owned)
                .or_else(|| Some(format!("ugc:{view_bvid}"))),
        )
    } else {
        (
            1,
            1,
            directory_override
                .map(str::to_owned)
                .or_else(|| owner_mid.map(|m| format!("space:{m}"))),
        )
    };

    Ok(VideoMeta {
        bvid: view_bvid,
        aid: view_aid,
        cid: chosen_cid,
        ep_id: None,
        season_id: None,
        is_cheese: false,
        up_mid: owner_mid,
        directory_folder_id,
        title: full_title,
        source_id: source_id.into(),
        entry_id,
        playlist,
        series_title: view_title,
        owner: owner_name,
        cover: view_cover,
        part_index,
        part_count,
    })
}

pub fn parse_pgc_season(
    json: &Value,
    target_ep: Option<u64>,
    source_id: &str,
) -> Result<VideoMeta, String> {
    parse_pgc_season_with_section(json, target_ep, None, source_id)
}

pub fn parse_pgc_season_with_section(
    json: &Value,
    target_ep: Option<u64>,
    target_section: Option<u64>,
    source_id: &str,
) -> Result<VideoMeta, String> {
    if json.get("code").and_then(Value::as_i64) != Some(0) {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("无法获取番剧详情");
        return Err(msg.to_owned());
    }
    let result = json
        .get("result")
        .or_else(|| json.get("data"))
        .ok_or_else(|| "缺少番剧 result".to_owned())?;
    let season_id = result
        .get("season_id")
        .and_then(Value::as_u64)
        .filter(|&s| s > 0);
    let up_mid = result
        .pointer("/up_info/mid")
        .and_then(Value::as_u64)
        .filter(|&m| m > 0);
    let season_title = result
        .get("season_title")
        .or_else(|| result.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("番剧");

    let playable_ep = |e: &&Value| -> bool {
        e.get("cid").and_then(Value::as_u64).is_some_and(|c| c > 0)
            && e.get("ep_id")
                .or_else(|| e.get("id"))
                .and_then(Value::as_u64)
                .is_some_and(|id| id > 0)
    };

    let mut active_section_id: Option<u64> = None;
    let eps_pool: Vec<&Value> = if let Some(want_sec) = target_section {
        let sec = result
            .get("section")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|s| s.get("id").and_then(Value::as_u64) == Some(want_sec))
            })
            .ok_or_else(|| "未找到该番剧花絮/特别篇分组".to_owned())?;
        active_section_id = Some(want_sec);
        sec.get("episodes")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter(playable_ep).collect())
            .unwrap_or_default()
    } else {
        let main_eps: Vec<&Value> = result
            .get("episodes")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter(playable_ep).collect())
            .unwrap_or_default();
        if let Some(want_ep) = target_ep
            && !main_eps.iter().any(|e| {
                e.get("ep_id")
                    .or_else(|| e.get("id"))
                    .and_then(Value::as_u64)
                    == Some(want_ep)
            })
            && let Some(sections) = result.get("section").and_then(Value::as_array)
            && let Some(sec) = sections.iter().find(|s| {
                s.get("episodes")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| {
                        arr.iter().filter(playable_ep).any(|e| {
                            e.get("ep_id")
                                .or_else(|| e.get("id"))
                                .and_then(Value::as_u64)
                                == Some(want_ep)
                        })
                    })
            })
        {
            active_section_id = sec.get("id").and_then(Value::as_u64);
            sec.get("episodes")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter(playable_ep).collect())
                .unwrap_or_default()
        } else if !main_eps.is_empty() {
            main_eps
        } else {
            // Fallback for PV-only / upcoming seasons that only populate `section[]`.
            result
                .get("section")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|s| s.get("episodes").and_then(Value::as_array))
                .flatten()
                .filter(playable_ep)
                .collect()
        }
    };

    if eps_pool.is_empty() {
        return Err("该番剧暂无可播放正片或花絮剧集".into());
    }

    let chosen_idx = target_ep
        .and_then(|want| {
            eps_pool.iter().position(|e| {
                e.get("ep_id")
                    .or_else(|| e.get("id"))
                    .and_then(Value::as_u64)
                    == Some(want)
            })
        })
        .unwrap_or(0);
    let ep = eps_pool[chosen_idx];
    let ep_id = ep
        .get("ep_id")
        .or_else(|| ep.get("id"))
        .and_then(Value::as_u64)
        .ok_or_else(|| "缺少 ep_id".to_owned())?;
    let cid = ep
        .get("cid")
        .and_then(Value::as_u64)
        .ok_or_else(|| "缺少剧集 cid".to_owned())?;
    let aid = ep.get("aid").and_then(Value::as_u64).unwrap_or(0);
    let bvid = ep
        .get("bvid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let short = ep.get("title").and_then(Value::as_str).unwrap_or("");
    let long = ep.get("long_title").and_then(Value::as_str).unwrap_or("");
    let is_numeric_idx = !short.is_empty() && short.chars().all(|c| c.is_ascii_digit());
    let title = if long.is_empty() {
        if is_numeric_idx {
            format!("{season_title} · 第 {short} 话")
        } else {
            format!("{season_title} · {short}")
        }
    } else {
        format!("{season_title} · {short} {long}")
    };

    let mut playlist = Vec::with_capacity(eps_pool.len());
    for item in &eps_pool {
        if let Some(id) = item
            .get("ep_id")
            .or_else(|| item.get("id"))
            .and_then(Value::as_u64)
        {
            let s = item.get("title").and_then(Value::as_str).unwrap_or("");
            let l = item.get("long_title").and_then(Value::as_str).unwrap_or("");
            let s_num = !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
            let duration = item.get("duration").and_then(Value::as_u64).map(|ms| {
                if ms > 10_000 {
                    ms as f64 / 1000.0
                } else {
                    ms as f64
                }
            });
            playlist.push(PlaylistEntry {
                details: None,
                variants: Vec::new(),
                kind: Some(SourceEntryKind::Video),
                duration,
                subtitle: None,
                source_id: source_id.into(),
                entry_id: format!("ep:{id}"),
                title: if l.is_empty() {
                    if s_num {
                        format!("第 {s} 话")
                    } else if s.is_empty() {
                        format!("ep{id}")
                    } else {
                        s.to_owned()
                    }
                } else {
                    format!("{s} · {l}")
                },
            });
        }
    }

    let directory_folder_id = match (season_id, active_section_id) {
        (Some(sid), Some(sec)) => Some(format!("ss:{sid}:sec:{sec}")),
        (Some(sid), None) => Some(format!("ss:{sid}")),
        _ => None,
    };

    Ok(VideoMeta {
        bvid,
        aid,
        cid,
        ep_id: Some(ep_id),
        season_id,
        is_cheese: false,
        up_mid,
        directory_folder_id,
        title,
        source_id: source_id.into(),
        entry_id: format!("ep:{ep_id}"),
        playlist,
        series_title: season_title.to_owned(),
        owner: result
            .get("type_name")
            .or_else(|| result.pointer("/up_info/uname"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        cover: result
            .get("cover")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        part_index: chosen_idx + 1,
        part_count: eps_pool.len(),
    })
}

/// Parses a playable list payload from `/x/v2/medialist/resource/list`, `/x/series/archives`,
/// `/x/v3/fav/resource/list`, or `/x/v2/history/toview/web` into ordered [`CollectionListItem`]s.
pub fn parse_collection_list_items(
    json: &Value,
) -> Result<(Vec<CollectionListItem>, Option<u64>), String> {
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json
            .get("message")
            .or_else(|| json.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("无法读取列表内容");
        return Err(format!("B站列表接口返回错误 ({code})：{msg}"));
    }
    let data = json
        .get("data")
        .ok_or_else(|| "列表响应缺少 data".to_owned())?;

    let mut discovered_mid = data
        .pointer("/info/upper/mid")
        .or_else(|| data.pointer("/meta/mid"))
        .and_then(Value::as_u64)
        .filter(|&m| m > 0);

    let items_arr = data
        .get("media_list")
        .or_else(|| data.get("medias"))
        .or_else(|| data.get("list"))
        .or_else(|| data.get("archives"))
        .and_then(Value::as_array)
        .ok_or_else(|| "该列表为空或暂无可播放视频".to_owned())?;

    let mut out = Vec::with_capacity(items_arr.len());
    for item in items_arr {
        // Skip invalid/deleted favorites rows where `(attr & 1) != 0`.
        if (item.get("attr").and_then(Value::as_u64).unwrap_or(0) & 1) != 0 {
            continue;
        }
        let Some(bvid) = item
            .get("bvid")
            .or_else(|| item.get("bv_id"))
            .and_then(Value::as_str)
            .and_then(normalize_bvid)
        else {
            continue;
        };
        let aid = item
            .get("aid")
            .or_else(|| item.get("id"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if discovered_mid.is_none() {
            discovered_mid = item
                .pointer("/upper/mid")
                .or_else(|| item.pointer("/owner/mid"))
                .or_else(|| item.get("upMid"))
                .and_then(Value::as_u64)
                .filter(|&m| m > 0);
        }
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&bvid)
            .to_owned();
        let duration = item.get("duration").and_then(Value::as_f64);
        let mut parts = Vec::new();
        if let Some(pages) = item.get("pages").and_then(Value::as_array)
            && pages.len() > 1
        {
            for (idx, p) in pages.iter().enumerate() {
                let Some(cid) = p
                    .get("cid")
                    .or_else(|| p.get("id"))
                    .and_then(Value::as_u64)
                    .filter(|&c| c > 0)
                else {
                    continue;
                };
                let page_no = p
                    .get("page")
                    .and_then(Value::as_u64)
                    .unwrap_or((idx + 1) as u64)
                    .max(1);
                let part_title = p
                    .get("part")
                    .or_else(|| p.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                let part_dur = p.get("duration").and_then(Value::as_f64);
                parts.push((cid, page_no, part_title, part_dur));
            }
        }
        out.push(CollectionListItem {
            bvid,
            aid,
            title,
            duration,
            parts,
        });
    }
    Ok((out, discovered_mid))
}

/// Builds a `Vec<PlaylistEntry>` across [`CollectionListItem`]s, expanding multi-P items when known.
pub fn build_collection_playlist(
    items: &[CollectionListItem],
    source_id: &str,
) -> Vec<PlaylistEntry> {
    let mut playlist = Vec::with_capacity(items.len());
    for item in items {
        if item.parts.len() > 1 {
            for (cid, page_no, part_title, dur) in &item.parts {
                let title = if part_title.is_empty() || part_title == &item.title {
                    format!("{} · P{page_no}", item.title)
                } else {
                    format!("{} · P{page_no} {part_title}", item.title)
                };
                playlist.push(PlaylistEntry {
                    details: None,
                    variants: Vec::new(),
                    kind: Some(SourceEntryKind::Video),
                    duration: *dur,
                    subtitle: None,
                    source_id: source_id.into(),
                    entry_id: format!("ugc:{}:{cid}", item.bvid),
                    title,
                });
            }
        } else {
            playlist.push(PlaylistEntry {
                details: None,
                variants: Vec::new(),
                kind: Some(SourceEntryKind::Video),
                duration: item.duration,
                subtitle: None,
                source_id: source_id.into(),
                entry_id: item.bvid.clone(),
                title: item.title.clone(),
            });
        }
    }
    playlist
}

/// Derives the canonical directory `FolderRoute` shorthand from a raw `/x/web-interface/view` payload:
/// `ugc_season` (`season:<mid>:<sid>:<bvid>`) -> multi-P (`ugc:<bvid>`) -> UP space (`space:<mid>`).
pub fn directory_folder_from_view(json: &Value) -> Option<String> {
    let data = json.get("data")?;
    let bvid = data
        .get("bvid")
        .and_then(Value::as_str)
        .and_then(normalize_bvid);
    let owner_mid = data
        .pointer("/owner/mid")
        .and_then(Value::as_u64)
        .filter(|&m| m > 0);
    if let Some(season_id) = data
        .pointer("/ugc_season/id")
        .or_else(|| data.get("season_id"))
        .and_then(Value::as_u64)
        .filter(|&id| id > 0)
    {
        let mid = data
            .pointer("/ugc_season/mid")
            .and_then(Value::as_u64)
            .filter(|&m| m > 0)
            .or(owner_mid)
            .unwrap_or(0);
        return Some(match bvid {
            Some(bv) => format!("season:{mid}:{season_id}:{bv}"),
            None => format!("season:{mid}:{season_id}"),
        });
    }
    if let Some(ref bv) = bvid
        && data
            .get("pages")
            .and_then(Value::as_array)
            .is_some_and(|p| p.len() > 1)
    {
        return Some(format!("ugc:{bv}"));
    }
    owner_mid.map(|mid| format!("space:{mid}"))
}

pub fn build_vod_media(
    json: &Value,
    meta: &VideoMeta,
    requested_variant: Option<&str>,
    prefs: &Preferences,
    session: &StoredSession,
) -> Result<ResolvedMedia, String> {
    if json.get("code").and_then(Value::as_i64) != Some(0) {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("无法获取播放地址");
        return Err(format!("获取播放流失败：{msg}"));
    }
    let root = json
        .pointer("/result/video_info")
        .or_else(|| json.get("result"))
        .or_else(|| json.get("data"))
        .ok_or_else(|| "播放响应缺少数据节点".to_owned())?;

    let headers = if meta.is_cheese
        && let Some(ep_id) = meta.ep_id
    {
        crate::cheese::cheese_media_headers(ep_id)
    } else {
        session.media_headers(false)
    };
    if let Some(dash) = root.get("dash") {
        let mut media = build_dash_media(dash, meta, requested_variant, prefs, &headers)?;
        let clean_title = clean_media_text(&meta.title, 400);
        if !clean_title.is_empty() {
            media.stream.title = Some(clean_title);
        }
        media.playlist = windowed_playlist(&meta.playlist, &meta.entry_id);
        return Ok(media);
    }
    let durl_node = root
        .get("durl")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .or_else(|| {
            root.get("durls").and_then(Value::as_array).and_then(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.get("durl")
                            .and_then(Value::as_array)
                            .and_then(|a| a.first())
                            .or(Some(item))
                    })
                    .next()
            })
        });
    if let Some(first) = durl_node {
        let urls = collect_sorted_urls(first);
        if urls.is_empty() {
            return Err("durl 未包含有效媒体地址".into());
        }
        let variants: Vec<iris_plugin_sdk::api::StreamVariant> = urls
            .iter()
            .take(6)
            .enumerate()
            .map(|(i, _)| iris_plugin_sdk::api::StreamVariant {
                id: format!("line.{i}"),
                label: format!("MP4 · 线路 {}", i + 1),
            })
            .collect();
        let chosen_idx = requested_variant
            .and_then(|v| v.strip_prefix("line."))
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&i| i < urls.len().min(6))
            .unwrap_or(0);
        let clean_title = clean_media_text(&meta.title, 400);
        return Ok(ResolvedMedia {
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
                title: Some(if clean_title.is_empty() {
                    if !meta.bvid.is_empty() {
                        meta.bvid.clone()
                    } else {
                        meta.entry_id.clone()
                    }
                } else {
                    clean_title
                }),
                kind: Some(SourceEntryKind::Video),
                is_live: false,
                source: StreamSource::DirectHttp {
                    primary: RemoteResource {
                        url: urls[chosen_idx].clone(),
                        headers,
                        origin_grant: None,
                    },
                    fallback_urls: Vec::new(),
                    identity: None,
                },
                variants: if variants.len() > 1 {
                    variants
                } else {
                    Vec::new()
                },
                active_variant: (urls.len() > 1).then(|| format!("line.{chosen_idx}")),
                audio_tracks: Vec::new(),
                subtitles: Vec::new(),
            },
            playlist: windowed_playlist(&meta.playlist, &meta.entry_id),
        });
    }
    Err("未找到可播放的 DASH 或 MP4 流（可能需要大会员或地区权限）".into())
}

pub fn build_live_media(
    json: &Value,
    room_id: u64,
    requested_variant: Option<&str>,
    fallback_title: Option<&str>,
    source_id: &str,
    session: &StoredSession,
) -> Result<ResolvedMedia, String> {
    if json.get("code").and_then(Value::as_i64) != Some(0) {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("无法获取直播间流信息");
        return Err(msg.to_owned());
    }
    let data = json
        .get("data")
        .ok_or_else(|| "直播响应缺少 data".to_owned())?;
    if data.get("live_status").and_then(Value::as_u64) != Some(1) {
        return Err("该主播当前未开播".into());
    }
    let streams = data
        .pointer("/playurl_info/playurl/stream")
        .and_then(Value::as_array)
        .ok_or_else(|| "未返回可用直播流".to_owned())?;

    let mut fmp4_urls = Vec::new();
    let mut ts_urls = Vec::new();
    let mut flv_urls = Vec::new();
    for proto in streams {
        let pname = proto
            .get("protocol_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(formats) = proto.get("format").and_then(Value::as_array) else {
            continue;
        };
        for fmt in formats {
            let urls = match pname {
                "http_hls" if fmt["format_name"] == "fmp4" => &mut fmp4_urls,
                "http_hls" => &mut ts_urls,
                "http_stream" => &mut flv_urls,
                _ => continue,
            };
            let Some(codecs) = fmt.get("codec").and_then(Value::as_array) else {
                continue;
            };
            for c in codecs {
                let base_url = c.get("base_url").and_then(Value::as_str).unwrap_or("");
                if base_url.is_empty() {
                    continue;
                }
                if let Some(infos) = c.get("url_info").and_then(Value::as_array) {
                    for info in infos {
                        let host = info.get("host").and_then(Value::as_str).unwrap_or("");
                        let extra = info.get("extra").and_then(Value::as_str).unwrap_or("");
                        if host.starts_with("http://") || host.starts_with("https://") {
                            let full = format!("{host}{base_url}{extra}");
                            if url_port_allowed(&full) {
                                urls.push(full);
                            }
                        }
                    }
                }
            }
        }
    }
    let priority = |url: &str| (!url.starts_with("https://"), cdn_priority(url));
    for urls in [&mut fmp4_urls, &mut ts_urls, &mut flv_urls] {
        urls.sort_by_key(|u| priority(u));
        urls.dedup();
    }
    // Keep line IDs local to each format across room re-resolutions.
    // On comparable CDNs, continuous FLV avoids paying a round trip for
    // every short live segment and playlist refresh.
    let mut candidates = Vec::new();
    for (id, label, urls, limit) in [
        ("flv", "FLV", flv_urls, 2),
        ("hls.fmp4", "HLS fMP4", fmp4_urls, 4),
        ("hls.ts", "HLS TS", ts_urls, 4),
    ] {
        for (i, url) in urls.into_iter().take(limit).enumerate() {
            candidates.push((
                format!("{id}.{i}"),
                format!("{label} · 线路 {}", i + 1),
                url,
            ));
        }
    }
    candidates.sort_by_key(|(_, _, url)| priority(url));
    if candidates.is_empty() {
        return Err("未解析到直播播放地址".into());
    }
    let chosen_idx = requested_variant
        .and_then(|want| candidates.iter().position(|(id, _, _)| id == want))
        .unwrap_or(0);
    let variants: Vec<iris_plugin_sdk::api::StreamVariant> = if candidates.len() > 1 {
        candidates
            .iter()
            .map(|(id, label, _)| iris_plugin_sdk::api::StreamVariant {
                id: id.clone(),
                label: label.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let active_variant = (candidates.len() > 1).then(|| candidates[chosen_idx].0.clone());
    let headers = session.media_headers(false);
    Ok(ResolvedMedia {
        default_start: None,
        details: None,
        playlist_index: None,
        start_position_secs: None,
        chapters: Vec::new(),
        heat: Vec::new(),
        skip: Vec::new(),
        stream: StreamSpec {
            source_id: (!source_id.is_empty()).then(|| source_id.into()),
            entry_id: Some(format!("live:{room_id}")),
            title: Some(
                fallback_title
                    .map(|s| clean_media_text(s, 400))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("哔哩直播 · {room_id}")),
            ),
            kind: Some(SourceEntryKind::Video),
            is_live: true,
            source: StreamSource::DirectHttp {
                primary: RemoteResource {
                    url: candidates[chosen_idx].2.clone(),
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
        playlist: Vec::new(),
    })
}

pub fn qn_label(qn: u32) -> &'static str {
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
        _ => "自动画质",
    }
}
