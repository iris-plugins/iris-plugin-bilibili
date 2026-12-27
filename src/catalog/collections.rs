//! Collection, Series, Subscribed Favorites, Watchlater, Bangumi Sections, Multi-P,
//! and UP Space directory planners and parsers (owned by `wt-catalog`).

use super::cards::{
    action_copy_link, action_open_directory, action_open_pages, action_open_season,
    action_open_space, compute_watched_ratio, cover_resource, format_count, format_watch_progress,
    matches_subfolder_query, parse_video_card_in_parent, strip_em,
};
use crate::{
    auth::sanitize_text,
    route::{FolderNode, FolderRoute, sanitize_badge},
    wbi,
};
use iris_plugin_sdk::api::{
    SourceEntryKind,
    v2::{
        WireU64,
        source::{SourceEntry, SourcePage},
    },
};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Subscribed Collections & Collected Fav Folders (`/x/v3/fav/folder/collected/list`)
// ---------------------------------------------------------------------------

/// Builds the URL for a user's subscribed UGC collections (`type == 21`) and collected
/// favorite folders (`type == 11`).
///
/// Always uses `ps=20` (`<= 50`) and `platform=web` so Bilibili's internal 50-ID season
/// hydration batch never overflows into false `attr == 1` (`"该合集已失效"`).
pub fn fav_collected_url(mid: &str, page_num: u32) -> String {
    let params = [
        ("pn", page_num.max(1).to_string()),
        ("ps", "20".into()),
        ("up_mid", mid.trim().to_owned()),
        ("platform", "web".into()),
    ];
    format!(
        "https://api.bilibili.com/x/v3/fav/folder/collected/list?{}",
        wbi::unsigned_query(&params)
    )
}

/// Parses `data.list[]` from `/x/v3/fav/folder/collected/list?platform=web`:
/// - `type == 21` (`attr == 0 && state == 0`) -> `FolderNode::UgcSeason` (`badge: "合集"`, `playable_folder: true`)
/// - `type == 11` (`state == 0 && (attr & 1) == 0`) -> `FolderNode::FavFolder` (`badge: "订阅夹"`, `playable_folder: true`)
pub fn parse_fav_collected_entries(json: &Value, parent: Option<&FolderRoute>) -> Vec<SourceEntry> {
    let data = json.get("data").unwrap_or(json);
    let Some(list) = data.get("list").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut entries = Vec::with_capacity(list.len());
    for item in list {
        let Some(id) = item.get("id").and_then(Value::as_u64).filter(|&v| v > 0) else {
            continue;
        };
        let item_type = item.get("type").and_then(Value::as_u64).unwrap_or(0);
        let attr = item.get("attr").and_then(Value::as_u64).unwrap_or(0);
        let state = item.get("state").and_then(Value::as_u64).unwrap_or(0);
        let fid = item.get("fid").and_then(Value::as_u64).unwrap_or(0);
        let up_mid = item
            .get("mid")
            .and_then(Value::as_u64)
            .filter(|&v| v > 0)
            .or_else(|| {
                item.pointer("/upper/mid")
                    .and_then(Value::as_u64)
                    .filter(|&v| v > 0)
            })
            .unwrap_or(0);
        let upper_name = item
            .pointer("/upper/name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let media_count = item.get("media_count").and_then(Value::as_u64).unwrap_or(0);
        let view_count = item.get("view_count").and_then(Value::as_u64).unwrap_or(0);
        let intro = item
            .get("intro")
            .and_then(Value::as_str)
            .map(|s| sanitize_text(s, 512))
            .filter(|s| !s.is_empty());
        let modified_secs = item
            .get("mtime")
            .or_else(|| item.get("ctime"))
            .and_then(Value::as_u64)
            .filter(|&v| v > 0)
            .map(WireU64);
        let cover = cover_resource(item.get("cover").and_then(Value::as_str));

        let mut actions = Vec::new();
        if let Some(act) = action_open_space(up_mid) {
            actions.push(act);
        }
        actions.push(action_copy_link());

        if item_type == 21 {
            if attr == 1 || state == 1 {
                continue;
            }
            let title = strip_em(
                item.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("订阅合集"),
            );
            let bvid_hint = item
                .get("bvid")
                .and_then(Value::as_str)
                .and_then(wbi::normalize_bvid);
            let node = FolderNode::UgcSeason {
                mid: up_mid,
                season_id: id,
                bvid_hint,
            };
            let route = match parent {
                Some(p) => p.child(node, &title),
                None => FolderRoute::root(node, &title),
            };
            let mut sub_parts = Vec::new();
            if !upper_name.is_empty() {
                sub_parts.push(upper_name.to_owned());
            }
            sub_parts.push(format!("{media_count}个视频"));
            if view_count > 0 {
                sub_parts.push(format!("{}播放", format_count(view_count)));
            }
            entries.push(SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("合集"),
                description: intro,
                watched_ratio: None,
                actions,
                playable_folder: true,
                id: route.encode(),
                name: title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs,
                duration: None,
                subtitle: Some(sub_parts.join(" · ")),
                variants: Vec::new(),
                thumbnail: cover,
            });
        } else if item_type == 11 || fid > 0 {
            if state == 1 || (attr & 1) != 0 {
                continue;
            }
            let title = strip_em(
                item.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("订阅收藏夹"),
            );
            let node = FolderNode::FavFolder { media_id: id };
            let route = match parent {
                Some(p) => p.child(node, &title),
                None => FolderRoute::root(node, &title),
            };
            let mut sub_parts = Vec::new();
            if !upper_name.is_empty() {
                sub_parts.push(upper_name.to_owned());
            }
            sub_parts.push(format!("{media_count}个内容"));
            entries.push(SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("订阅夹"),
                description: intro,
                watched_ratio: None,
                actions,
                playable_folder: true,
                id: route.encode(),
                name: title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs,
                duration: None,
                subtitle: Some(sub_parts.join(" · ")),
                variants: Vec::new(),
                thumbnail: cover,
            });
        }
    }
    entries
}

// ---------------------------------------------------------------------------
// Watchlater (`稍后再看`)
// ---------------------------------------------------------------------------

pub(crate) fn watchlater_quick_entry(parent: Option<&FolderRoute>) -> SourceEntry {
    let route = match parent {
        Some(p) => p.child(FolderNode::Watchlater, "稍后再看"),
        None => FolderRoute::shorthand(FolderNode::Watchlater),
    };
    SourceEntry {
        details: None,
        playback_id: None,
        badge: sanitize_badge("播单"),
        description: Some("浏览或一键连播哔哩哔哩「稍后再看」待看视频列表".into()),
        watched_ratio: None,
        actions: vec![action_copy_link()],
        playable_folder: true,
        id: route.encode(),
        name: "稍后再看".into(),
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: Some("待看视频播单".into()),
        variants: Vec::new(),
        thumbnail: None,
    }
}

pub(crate) fn parse_watchlater_entries(
    data: &Value,
    parent_route: Option<&FolderRoute>,
    query: Option<&str>,
) -> Vec<SourceEntry> {
    let Some(list) = data.get("list").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut entries = Vec::with_capacity(list.len());
    for item in list {
        let Some(raw_bvid) = item
            .get("bvid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let bvid = wbi::normalize_bvid(raw_bvid).unwrap_or_else(|| raw_bvid.to_owned());
        let title = strip_em(item.get("title").and_then(Value::as_str).unwrap_or(&bvid));
        let owner = item
            .pointer("/owner/name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let up_mid = item
            .pointer("/owner/mid")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let videos = item.get("videos").and_then(Value::as_u64).unwrap_or(1);
        let duration = item.get("duration").and_then(Value::as_f64);
        let progress = item.get("progress").and_then(Value::as_i64).unwrap_or(0);
        let add_at = item
            .get("add_at")
            .or_else(|| item.get("pubdate"))
            .and_then(Value::as_u64)
            .filter(|&v| v > 0)
            .map(WireU64);

        let mut sub_parts = Vec::new();
        if !owner.is_empty() {
            sub_parts.push(owner.to_owned());
        }
        if videos > 1 {
            sub_parts.push(format!("{videos}P"));
        }
        if let Some(p_text) = format_watch_progress(progress) {
            sub_parts.push(p_text);
        }

        let is_multi_p = videos > 1;
        let id = if is_multi_p {
            match parent_route {
                Some(p) => p
                    .child(FolderNode::UgcPages { bvid: bvid.clone() }, &title)
                    .encode(),
                None => format!("ugc:{bvid}"),
            }
        } else {
            bvid.clone()
        };

        let mut actions = Vec::with_capacity(3);
        if is_multi_p {
            if let Some(act) = action_open_pages(&bvid) {
                actions.push(act);
            }
        } else {
            actions.push(action_open_directory());
        }
        if let Some(act) = action_open_space(up_mid) {
            actions.push(act);
        }
        if actions.len() < 3 {
            actions.push(action_copy_link());
        }

        let entry = SourceEntry {
            details: None,
            playback_id: None,
            badge: is_multi_p
                .then(|| format!("{videos}P"))
                .as_deref()
                .and_then(sanitize_badge),
            description: item
                .get("desc")
                .and_then(Value::as_str)
                .map(|s| sanitize_text(s, 512))
                .filter(|s| !s.is_empty()),
            watched_ratio: if is_multi_p {
                None
            } else {
                compute_watched_ratio(progress, duration)
            },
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
            modified_secs: add_at,
            duration,
            subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
            variants: Vec::new(),
            thumbnail: cover_resource(item.get("pic").and_then(Value::as_str)),
        };
        if matches_subfolder_query(&entry, query) {
            entries.push(entry);
        }
    }
    entries
}

// ---------------------------------------------------------------------------
// Multi-P Video Directory (`/x/web-interface/view` -> `pages[]`)
// ---------------------------------------------------------------------------

pub(crate) fn parse_ugc_pages_directory(
    data: &Value,
    route: Option<&FolderRoute>,
    bvid: &str,
    query: Option<&str>,
) -> (String, Vec<SourceEntry>) {
    let title = strip_em(
        data.get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(bvid),
    );
    let pic = data.get("pic").and_then(Value::as_str);
    let up_mid = data
        .pointer("/owner/mid")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let owner_name = data
        .pointer("/owner/name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let parent_season_id = data
        .pointer("/ugc_season/id")
        .or_else(|| data.get("season_id"))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0);
    let already_in_season = route.is_some_and(|r| {
        r.steps().iter().any(|s| {
            matches!(
                s.node,
                FolderNode::UgcSeason { .. } | FolderNode::UgcSeasonSection { .. }
            )
        })
    });

    let mut row_actions = Vec::with_capacity(3);
    if !already_in_season
        && let Some(sid) = parent_season_id
        && let Some(act) = action_open_season(up_mid, sid)
    {
        row_actions.push(act);
    }
    if let Some(act) = action_open_space(up_mid) {
        row_actions.push(act);
    }
    if row_actions.len() < 3 {
        row_actions.push(action_copy_link());
    }

    let mut entries = Vec::new();
    if let Some(pages) = data.get("pages").and_then(Value::as_array) {
        let total = pages.len();
        for p in pages {
            let Some(cid) = p.get("cid").and_then(Value::as_u64).filter(|&v| v > 0) else {
                continue;
            };
            let page_no = p.get("page").and_then(Value::as_u64).unwrap_or(1);
            let part = strip_em(p.get("part").and_then(Value::as_str).unwrap_or(""));
            let sub = if !owner_name.is_empty() {
                format!("{owner_name} · {bvid} · 第 {page_no}/{total} P")
            } else {
                format!("{bvid} · 第 {page_no}/{total} P")
            };
            let entry = SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge(&format!("P{page_no}")),
                description: None,
                watched_ratio: None,
                actions: row_actions.clone(),
                playable_folder: false,
                id: format!("ugc:{bvid}:{cid}"),
                name: if part.is_empty() {
                    format!("P{page_no}")
                } else {
                    format!("P{page_no} · {part}")
                },
                kind: SourceEntryKind::Video,
                size: None,
                modified_secs: p
                    .get("ctime")
                    .and_then(Value::as_u64)
                    .filter(|&v| v > 0)
                    .map(WireU64),
                duration: p.get("duration").and_then(Value::as_f64),
                subtitle: Some(sub),
                variants: Vec::new(),
                thumbnail: cover_resource(p.get("first_frame").and_then(Value::as_str).or(pic)),
            };
            if matches_subfolder_query(&entry, query) {
                entries.push(entry);
            }
        }
    }
    (title, entries)
}

// ---------------------------------------------------------------------------
// UGC Season 3-Level Directory (`/x/web-interface/view` -> `ugc_season`)
// & Flat Fallback (`/x/polymer/web-space/seasons_archives_list`)
// ---------------------------------------------------------------------------

pub(crate) fn parse_ugc_season_view_directory(
    data: &Value,
    route: &FolderRoute,
    fallback_mid: u64,
    fallback_season_id: u64,
    target_section_id: Option<u64>,
    query: Option<&str>,
) -> Result<(String, Vec<SourceEntry>), String> {
    let Some(ugc_season) = data.get("ugc_season").filter(|v| v.is_object()) else {
        // Fallback if the hinted BVID no longer belongs to a ugc_season: render its pages/video.
        let bvid = data.get("bvid").and_then(Value::as_str).unwrap_or_default();
        if !bvid.is_empty() {
            let (title, entries) = parse_ugc_pages_directory(data, Some(route), bvid, query);
            if !entries.is_empty() {
                return Ok((title, entries));
            }
        }
        return Err("该稿件未包含合集信息".into());
    };

    let season_id = ugc_season
        .get("id")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .unwrap_or(fallback_season_id);
    let season_title = strip_em(
        ugc_season
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("视频合集"),
    );
    let owner_mid = ugc_season
        .get("mid")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .or_else(|| data.pointer("/owner/mid").and_then(Value::as_u64))
        .unwrap_or(fallback_mid);
    let owner_name = data
        .pointer("/owner/name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let root_bvid = data
        .get("bvid")
        .and_then(Value::as_str)
        .and_then(wbi::normalize_bvid);

    let raw_sections = ugc_season
        .get("sections")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let non_empty_sections: Vec<&Value> = raw_sections
        .iter()
        .filter(|sec| {
            sec.get("episodes")
                .and_then(Value::as_array)
                .is_some_and(|eps| !eps.is_empty())
        })
        .collect();

    if let Some(sec_id) = target_section_id {
        let matched = non_empty_sections
            .iter()
            .copied()
            .find(|sec| sec.get("id").and_then(Value::as_u64) == Some(sec_id));
        let Some(sec) = matched else {
            // `section_id == 0` -> "全部章节剧集"
            if sec_id == 0 {
                let leaf_title = "全部剧集".to_owned();
                let current_route = route.with_leaf_label(&leaf_title);
                let mut entries = Vec::new();
                let multi_sec = non_empty_sections.len() > 1;
                for s in &non_empty_sections {
                    let s_title = s.get("title").and_then(Value::as_str).unwrap_or("正片");
                    if let Some(eps) = s.get("episodes").and_then(Value::as_array) {
                        for ep in eps {
                            if let Some(entry) = parse_ugc_season_episode(
                                ep,
                                &current_route,
                                owner_mid,
                                owner_name,
                                multi_sec.then_some(s_title),
                            ) && matches_subfolder_query(&entry, query)
                            {
                                entries.push(entry);
                            }
                        }
                    }
                }
                return Ok((leaf_title, entries));
            }
            return Err("未找到对应的合集章节".into());
        };

        let sec_title = strip_em(
            sec.get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("合集章节"),
        );
        let current_route = route.with_leaf_label(&sec_title);
        let mut entries = Vec::new();
        if let Some(eps) = sec.get("episodes").and_then(Value::as_array) {
            for ep in eps {
                if let Some(entry) =
                    parse_ugc_season_episode(ep, &current_route, owner_mid, owner_name, None)
                    && matches_subfolder_query(&entry, query)
                {
                    entries.push(entry);
                }
            }
        }
        return Ok((sec_title, entries));
    }

    // Top-level `UgcSeason` view:
    let current_route = route.with_leaf_label(&season_title);
    let mut entries = Vec::new();
    let multi_sec = non_empty_sections.len() > 1;
    let total_eps: usize = non_empty_sections
        .iter()
        .filter_map(|s| s.get("episodes").and_then(Value::as_array))
        .map(Vec::len)
        .sum();

    if query.map(str::trim).is_some_and(|q| !q.is_empty()) {
        for sec in &non_empty_sections {
            let sec_title = sec.get("title").and_then(Value::as_str).unwrap_or("正片");
            if let Some(eps) = sec.get("episodes").and_then(Value::as_array) {
                for ep in eps {
                    if let Some(entry) = parse_ugc_season_episode(
                        ep,
                        &current_route,
                        owner_mid,
                        owner_name,
                        multi_sec.then_some(sec_title),
                    ) && matches_subfolder_query(&entry, query)
                    {
                        entries.push(entry);
                    }
                }
            }
        }
        return Ok((season_title, entries));
    }

    if multi_sec {
        for sec in &non_empty_sections {
            let Some(sec_id) = sec.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let sec_title = strip_em(
                sec.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("章节"),
            );
            let eps = sec
                .get("episodes")
                .and_then(Value::as_array)
                .expect("non-empty section");
            let first_bvid = eps
                .first()
                .and_then(|e| e.get("bvid"))
                .and_then(Value::as_str)
                .and_then(wbi::normalize_bvid)
                .or_else(|| root_bvid.clone());
            let first_cover = eps
                .first()
                .and_then(|e| e.pointer("/arc/pic"))
                .and_then(Value::as_str);
            let child = current_route.child(
                FolderNode::UgcSeasonSection {
                    mid: owner_mid,
                    season_id,
                    section_id: sec_id,
                    bvid_hint: first_bvid,
                },
                &sec_title,
            );
            entries.push(SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("章节"),
                description: None,
                watched_ratio: None,
                actions: vec![action_copy_link()],
                playable_folder: true,
                id: child.encode(),
                name: sec_title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: Some(format!("共 {} 个视频", eps.len())),
                variants: Vec::new(),
                thumbnail: cover_resource(first_cover),
            });
        }
    }

    if !multi_sec || total_eps <= 60 {
        for sec in &non_empty_sections {
            let sec_title = sec.get("title").and_then(Value::as_str).unwrap_or("正片");
            if let Some(eps) = sec.get("episodes").and_then(Value::as_array) {
                for ep in eps {
                    if let Some(entry) = parse_ugc_season_episode(
                        ep,
                        &current_route,
                        owner_mid,
                        owner_name,
                        multi_sec.then_some(sec_title),
                    ) {
                        entries.push(entry);
                    }
                }
            }
        }
    }

    Ok((season_title, entries))
}

fn parse_ugc_season_episode(
    ep: &Value,
    parent_route: &FolderRoute,
    owner_mid: u64,
    owner_name: &str,
    section_prefix: Option<&str>,
) -> Option<SourceEntry> {
    let raw_bvid = ep
        .get("bvid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let bvid = wbi::normalize_bvid(raw_bvid).unwrap_or_else(|| raw_bvid.to_owned());
    let ep_title = strip_em(
        ep.get("title")
            .or_else(|| ep.pointer("/arc/title"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&bvid),
    );
    let pages = ep.get("pages").and_then(Value::as_array);
    let page_count = pages.map_or(1, Vec::len);
    let is_multi_p = page_count > 1;
    let duration = ep
        .pointer("/arc/duration")
        .or_else(|| ep.pointer("/page/duration"))
        .and_then(Value::as_f64);
    let pubdate = ep
        .pointer("/arc/pubdate")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .map(WireU64);
    let views = ep.pointer("/arc/stat/view").and_then(Value::as_u64);
    let ep_author = ep
        .pointer("/arc/author/name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(owner_name);

    let mut sub_parts = Vec::new();
    if let Some(sec) = section_prefix.filter(|s| !s.trim().is_empty()) {
        sub_parts.push(format!("[{}]", strip_em(sec)));
    }
    if !ep_author.is_empty() {
        sub_parts.push(ep_author.to_owned());
    }
    if let Some(v) = views {
        sub_parts.push(format!("{}播放", format_count(v)));
    }
    if is_multi_p {
        sub_parts.push(format!("{page_count}P"));
    }

    let id = if is_multi_p {
        parent_route
            .child(FolderNode::UgcPages { bvid: bvid.clone() }, &ep_title)
            .encode()
    } else {
        bvid.clone()
    };

    let mut actions = Vec::with_capacity(3);
    if is_multi_p && let Some(act) = action_open_pages(&bvid) {
        actions.push(act);
    }
    if let Some(act) = action_open_space(owner_mid) {
        actions.push(act);
    }
    if actions.len() < 3 {
        actions.push(action_copy_link());
    }

    Some(SourceEntry {
        details: None,
        playback_id: None,
        badge: is_multi_p
            .then(|| format!("{page_count}P"))
            .as_deref()
            .and_then(sanitize_badge),
        description: ep
            .pointer("/arc/desc")
            .and_then(Value::as_str)
            .map(|s| sanitize_text(s, 512))
            .filter(|s| !s.is_empty()),
        watched_ratio: None,
        actions,
        playable_folder: is_multi_p,
        id,
        name: ep_title,
        kind: if is_multi_p {
            SourceEntryKind::Folder
        } else {
            SourceEntryKind::Video
        },
        size: None,
        modified_secs: pubdate,
        duration,
        subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
        variants: Vec::new(),
        thumbnail: cover_resource(ep.pointer("/arc/pic").and_then(Value::as_str)),
    })
}

pub(crate) fn parse_seasons_archives_directory(
    data: &Value,
    route: &FolderRoute,
    fallback_mid: u64,
    page_num: u32,
    query: Option<&str>,
) -> (String, Vec<SourceEntry>, Option<String>) {
    let title = strip_em(
        data.pointer("/meta/title")
            .or_else(|| data.pointer("/meta/name"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                route
                    .steps()
                    .last()
                    .map(|s| s.label.as_str())
                    .unwrap_or("视频合集")
            }),
    );
    let real_mid = data
        .pointer("/meta/mid")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .unwrap_or(fallback_mid);
    let current_route = route.with_leaf_label(&title);

    let mut entries = Vec::new();
    let mut raw_count = 0usize;
    if let Some(archives) = data.get("archives").and_then(Value::as_array) {
        raw_count = archives.len();
        for arc in archives {
            let Some(mut entry) = parse_video_card_in_parent(arc, Some(&current_route)) else {
                continue;
            };
            // Ensure UP space & directory inspection actions are attached even when `archives[]` omits `owner`.
            if entry.actions.is_empty() || real_mid > 0 {
                let mut acts = vec![action_open_directory()];
                if let Some(sp) = action_open_space(real_mid) {
                    acts.push(sp);
                }
                acts.push(action_copy_link());
                acts.truncate(3);
                entry.actions = acts;
            }
            if matches_subfolder_query(&entry, query) {
                entries.push(entry);
            }
        }
    }

    let total = data
        .pointer("/page/total")
        .or_else(|| data.pointer("/meta/total"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let page_size = data
        .pointer("/page/page_size")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .max(1);
    let next_page = if (page_num as u64) * page_size < total && raw_count > 0 {
        Some((page_num + 1).to_string())
    } else {
        None
    };

    (title, entries, next_page)
}

// ---------------------------------------------------------------------------
// UP Series (`/x/series/archives` & `/x/v2/medialist/resource/list?type=5`)
// ---------------------------------------------------------------------------

pub(crate) fn parse_series_archives_directory(
    data: &Value,
    route: &FolderRoute,
    fallback_mid: u64,
    page_num: u32,
    query: Option<&str>,
) -> (String, Vec<SourceEntry>, Option<String>) {
    let title = route
        .steps()
        .last()
        .map(|s| s.label.clone())
        .unwrap_or_else(|| route.leaf().default_label());
    let current_route = route.with_leaf_label(&title);
    let mut entries = Vec::new();
    let mut raw_count = 0usize;
    if let Some(archives) = data.get("archives").and_then(Value::as_array) {
        raw_count = archives.len();
        for arc in archives {
            let Some(mut entry) = parse_video_card_in_parent(arc, Some(&current_route)) else {
                continue;
            };
            let up_mid = arc
                .get("upMid")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
                .unwrap_or(fallback_mid);
            if up_mid > 0 {
                let mut acts = vec![action_open_directory()];
                if let Some(sp) = action_open_space(up_mid) {
                    acts.push(sp);
                }
                acts.push(action_copy_link());
                entry.actions = acts;
            }
            if matches_subfolder_query(&entry, query) {
                entries.push(entry);
            }
        }
    }
    let total = data
        .pointer("/page/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let page_size = data
        .pointer("/page/size")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .max(1);
    let next_page = if (page_num as u64) * page_size < total && raw_count > 0 {
        Some((page_num + 1).to_string())
    } else {
        None
    };
    (title, entries, next_page)
}

// ---------------------------------------------------------------------------
// UP Space (`/x/v2/medialist/resource/list?type=1`, `/x/space/wbi/arc/search`,
// and `/x/polymer/web-space/seasons_series_list`)
// ---------------------------------------------------------------------------

pub(crate) fn medialist_resource_url(
    list_type: u32,
    biz_id: u64,
    cursor_oid: Option<&str>,
) -> String {
    let mut params = vec![
        ("type", list_type.to_string()),
        ("biz_id", biz_id.to_string()),
        ("otype", "2".into()),
        ("ps", "20".into()),
        ("direction", "false".into()),
        ("desc", "true".into()),
        ("sort_field", "1".into()),
        ("tid", "0".into()),
        ("with_current", "false".into()),
    ];
    if let Some(oid) = cursor_oid
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        params.push(("oid", oid.to_owned()));
    }
    format!(
        "https://api.bilibili.com/x/v2/medialist/resource/list?{}",
        wbi::unsigned_query(&params)
    )
}

pub(crate) fn space_wbi_search_params(
    mid: u64,
    keyword: &str,
    page_num: u32,
) -> Vec<(&'static str, String)> {
    vec![
        ("mid", mid.to_string()),
        ("ps", "20".into()),
        ("tid", "0".into()),
        ("pn", page_num.max(1).to_string()),
        ("keyword", keyword.trim().to_owned()),
        ("order", "pubdate".into()),
        ("platform", "web".into()),
        ("web_location", "1550101".into()),
        ("order_avoided", "true".into()),
        ("dm_img_list", "[]".into()),
        (
            "dm_img_str",
            "V2ViR0wgMS4wIChPcGVuR0wgRVMgMi4wIENocm9taXVtKQ".into(),
        ),
        (
            "dm_cover_img_str",
            "QU5HTEUgKEludGVsLCBJbnRlbChSKSBVSEQgR3JhcGhpY3MgNjMwIERpcmVjdDNEMTEgdnNfNV8wIHBzXzVfMCwgRDNEMTEpR29vZ2xlIEluYy4gKEludGVsKQ".into(),
        ),
        (
            "dm_img_inter",
            r#"{"ds":[],"wh":[0,0,0],"of":[0,0,0]}"#.into(),
        ),
    ]
}

pub(crate) fn parse_medialist_directory(
    data: &Value,
    route: &FolderRoute,
    space_mid: Option<u64>,
    is_first_page: bool,
    query: Option<&str>,
) -> (String, Vec<SourceEntry>, Option<String>) {
    let media_list = data.get("media_list").and_then(Value::as_array);
    let inferred_up_name = media_list
        .and_then(|list| list.first())
        .and_then(|item| item.pointer("/upper/name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let default_label = route
        .steps()
        .last()
        .map(|s| s.label.clone())
        .unwrap_or_else(|| route.leaf().default_label());
    let title = if let Some(mid) = space_mid {
        if let Some(name) = inferred_up_name {
            name.to_owned()
        } else if default_label.starts_with("UP主 ") {
            format!("UP主 {mid}")
        } else {
            default_label
        }
    } else {
        default_label
    };
    let current_route = route.with_leaf_label(&title);
    let mut entries = Vec::new();

    if let Some(mid) = space_mid
        && is_first_page
        && query.map(str::trim).is_none_or(str::is_empty)
    {
        let lists_route = current_route.child(FolderNode::SpaceLists { mid }, "合集与系列");
        entries.push(SourceEntry {
            details: None,
            playback_id: None,
            badge: sanitize_badge("合集/系列"),
            description: Some("浏览该 UP 主创建的全部视频合集与系列列表".into()),
            watched_ratio: None,
            actions: vec![action_copy_link()],
            playable_folder: false,
            id: lists_route.encode(),
            name: "合集与系列".into(),
            kind: SourceEntryKind::Folder,
            size: None,
            modified_secs: None,
            duration: None,
            subtitle: Some("视频合集与系列目录".into()),
            variants: Vec::new(),
            thumbnail: None,
        });

        let cheese_route = current_route.child(FolderNode::SpaceCheese { mid }, "课堂课程");
        entries.push(SourceEntry {
            details: None,
            playback_id: None,
            badge: sanitize_badge("课堂"),
            description: Some("浏览该 UP 主在 B站课堂 发布的课程".into()),
            watched_ratio: None,
            actions: vec![action_copy_link()],
            playable_folder: false,
            id: cheese_route.encode(),
            name: "课堂课程".into(),
            kind: SourceEntryKind::Folder,
            size: None,
            modified_secs: None,
            duration: None,
            subtitle: Some("TA 发布的 B站课堂 课程".into()),
            variants: Vec::new(),
            thumbnail: None,
        });
    }

    let mut last_oid = None;
    let mut raw_count = 0usize;
    if let Some(list) = media_list {
        raw_count = list.len();
        for item in list {
            if let Some(oid) = item.get("id").and_then(Value::as_u64).filter(|&v| v > 0) {
                last_oid = Some(oid);
            }
            if let Some(entry) = parse_video_card_in_parent(item, Some(&current_route))
                && matches_subfolder_query(&entry, query)
            {
                entries.push(entry);
            }
        }
    }

    let has_more = data
        .get("has_more")
        .is_some_and(|v| v.as_bool() == Some(true) || v.as_u64() == Some(1));
    let next_page = if has_more && raw_count > 0 {
        last_oid.map(|id| id.to_string())
    } else {
        None
    };

    (title, entries, next_page)
}

pub(crate) fn parse_space_wbi_search_directory(
    data: &Value,
    route: &FolderRoute,
    mid: u64,
    page_num: u32,
    keyword: &str,
) -> (String, Vec<SourceEntry>, Option<String>) {
    let vlist = data.pointer("/list/vlist").and_then(Value::as_array);
    let author_name = vlist
        .and_then(|l| l.first())
        .and_then(|v| v.get("author"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let base_label = author_name.map(str::to_owned).unwrap_or_else(|| {
        route
            .steps()
            .last()
            .map(|s| s.label.clone())
            .unwrap_or_else(|| format!("UP主 {mid}"))
    });
    let current_route = route.with_leaf_label(&base_label);
    let title = format!("{base_label}（搜索：{keyword}）");

    let mut entries = Vec::new();
    let mut raw_count = 0usize;
    if let Some(list) = vlist {
        raw_count = list.len();
        for item in list {
            if let Some(entry) = parse_video_card_in_parent(item, Some(&current_route)) {
                entries.push(entry);
            }
        }
    }
    let count = data
        .pointer("/page/count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ps = data
        .pointer("/page/ps")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .max(1);
    let next_page = if (page_num as u64) * ps < count && raw_count > 0 {
        Some((page_num + 1).to_string())
    } else {
        None
    };
    (title, entries, next_page)
}

pub(crate) fn parse_space_lists_directory(
    data: &Value,
    route: &FolderRoute,
    mid: u64,
    page_num: u32,
    query: Option<&str>,
) -> (String, Vec<SourceEntry>, Option<String>) {
    let lists = data.get("items_lists").unwrap_or(data);
    let title = "合集与系列".to_owned();
    let current_route = route.with_leaf_label(&title);
    let mut entries = Vec::new();
    let mut raw_count = 0usize;

    if let Some(seasons) = lists.get("seasons_list").and_then(Value::as_array) {
        raw_count += seasons.len();
        for item in seasons {
            let meta = item.get("meta").unwrap_or(item);
            let Some(season_id) = meta
                .get("season_id")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
            else {
                continue;
            };
            let season_mid = meta
                .get("mid")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
                .unwrap_or(mid);
            let s_title = strip_em(
                meta.get("title")
                    .or_else(|| meta.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("视频合集"),
            );
            let total = meta.get("total").and_then(Value::as_u64).unwrap_or(0);
            let bvid_hint = item
                .get("archives")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|v| v.get("bvid"))
                .and_then(Value::as_str)
                .and_then(wbi::normalize_bvid);
            let cover = meta
                .get("cover")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    item.get("archives")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(|v| v.get("pic"))
                        .and_then(Value::as_str)
                });
            let desc = meta
                .get("description")
                .and_then(Value::as_str)
                .map(|s| sanitize_text(s, 512))
                .filter(|s| !s.is_empty());
            let ptime = meta
                .get("ptime")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
                .map(WireU64);

            let child = current_route.child(
                FolderNode::UgcSeason {
                    mid: season_mid,
                    season_id,
                    bvid_hint,
                },
                &s_title,
            );
            let entry = SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("合集"),
                description: desc,
                watched_ratio: None,
                actions: vec![action_copy_link()],
                playable_folder: true,
                id: child.encode(),
                name: s_title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs: ptime,
                duration: None,
                subtitle: Some(format!("共 {total} 个视频")),
                variants: Vec::new(),
                thumbnail: cover_resource(cover),
            };
            if matches_subfolder_query(&entry, query) {
                entries.push(entry);
            }
        }
    }

    if let Some(series_list) = lists.get("series_list").and_then(Value::as_array) {
        raw_count += series_list.len();
        for item in series_list {
            let meta = item.get("meta").unwrap_or(item);
            let Some(series_id) = meta
                .get("series_id")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
            else {
                continue;
            };
            let series_mid = meta
                .get("mid")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
                .unwrap_or(mid);
            let s_title = strip_em(
                meta.get("name")
                    .or_else(|| meta.get("title"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("视频系列"),
            );
            let total = meta.get("total").and_then(Value::as_u64).unwrap_or(0);
            let cover = meta
                .get("cover")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    item.get("archives")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(|v| v.get("pic"))
                        .and_then(Value::as_str)
                });
            let desc = meta
                .get("description")
                .and_then(Value::as_str)
                .map(|s| sanitize_text(s, 512))
                .filter(|s| !s.is_empty());
            let mtime = meta
                .get("mtime")
                .or_else(|| meta.get("ctime"))
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
                .map(WireU64);

            let child = current_route.child(
                FolderNode::Series {
                    mid: series_mid,
                    series_id,
                },
                &s_title,
            );
            let entry = SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("系列"),
                description: desc,
                watched_ratio: None,
                actions: vec![action_copy_link()],
                playable_folder: true,
                id: child.encode(),
                name: s_title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs: mtime,
                duration: None,
                subtitle: Some(format!("共 {total} 个视频")),
                variants: Vec::new(),
                thumbnail: cover_resource(cover),
            };
            if matches_subfolder_query(&entry, query) {
                entries.push(entry);
            }
        }
    }

    let total = lists
        .pointer("/page/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let page_size = lists
        .pointer("/page/page_size")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .max(1);
    let next_page = if (page_num as u64) * page_size < total && raw_count > 0 {
        Some((page_num + 1).to_string())
    } else {
        None
    };

    (title, entries, next_page)
}

// ---------------------------------------------------------------------------
// Bangumi / OGV Directory (`/pgc/view/web/season` -> `episodes[]`, `section[]`, `seasons[]`)
// ---------------------------------------------------------------------------

pub(crate) fn parse_pgc_season_directory(
    data: &Value,
    route: &FolderRoute,
    season_id: u64,
    target_section_id: Option<u64>,
    query: Option<&str>,
) -> Result<(String, Vec<SourceEntry>), String> {
    let season_title = strip_em(
        data.get("season_title")
            .or_else(|| data.get("title"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("剧集列表"),
    );

    if let Some(sec_id) = target_section_id {
        let sections = data
            .get("section")
            .and_then(Value::as_array)
            .ok_or_else(|| "该番剧未包含花絮/特别篇章节".to_owned())?;
        let sec = sections
            .iter()
            .find(|s| s.get("id").and_then(Value::as_u64) == Some(sec_id))
            .ok_or_else(|| "未找到对应的番剧花絮章节".to_owned())?;
        let sec_title = strip_em(
            sec.get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("花絮与特别篇"),
        );
        let mut entries = Vec::new();
        if let Some(eps) = sec.get("episodes").and_then(Value::as_array) {
            for ep in eps {
                if ep.get("cid").and_then(Value::as_u64).unwrap_or(0) == 0 {
                    continue;
                }
                if let Some(entry) = parse_pgc_episode_entry(ep, Some(&sec_title))
                    && matches_subfolder_query(&entry, query)
                {
                    entries.push(entry);
                }
            }
        }
        return Ok((sec_title, entries));
    }

    let current_route = route.with_leaf_label(&season_title);
    let mut entries = Vec::new();
    let searching = query.map(str::trim).is_some_and(|q| !q.is_empty());

    // 1. Main positive episodes
    if let Some(eps) = data.get("episodes").and_then(Value::as_array) {
        for ep in eps {
            if let Some(entry) = parse_pgc_episode_entry(ep, None)
                && matches_subfolder_query(&entry, query)
            {
                entries.push(entry);
            }
        }
    }

    // 2. Extra sections (PV / OP / ED / SP), filtering `ep.cid > 0`
    if let Some(sections) = data.get("section").and_then(Value::as_array) {
        for sec in sections {
            let Some(sec_id) = sec.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let sec_title = strip_em(
                sec.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("花絮/PV"),
            );
            let valid_eps: Vec<&Value> = sec
                .get("episodes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter(|ep| ep.get("cid").and_then(Value::as_u64).unwrap_or(0) > 0)
                        .collect()
                })
                .unwrap_or_default();
            if valid_eps.is_empty() {
                continue;
            }
            if searching {
                for ep in valid_eps {
                    if let Some(entry) = parse_pgc_episode_entry(ep, Some(&sec_title))
                        && matches_subfolder_query(&entry, query)
                    {
                        entries.push(entry);
                    }
                }
            } else {
                let first_cover = valid_eps
                    .first()
                    .and_then(|ep| ep.get("cover"))
                    .and_then(Value::as_str);
                let child = current_route.child(
                    FolderNode::PgcSection {
                        season_id,
                        section_id: sec_id,
                    },
                    &sec_title,
                );
                entries.push(SourceEntry {
                    details: None,
                    playback_id: None,
                    badge: sanitize_badge("花絮/PV"),
                    description: None,
                    watched_ratio: None,
                    actions: vec![action_copy_link()],
                    playable_folder: true,
                    id: child.encode(),
                    name: sec_title,
                    kind: SourceEntryKind::Folder,
                    size: None,
                    modified_secs: None,
                    duration: None,
                    subtitle: Some(format!("{} 个视频", valid_eps.len())),
                    variants: Vec::new(),
                    thumbnail: cover_resource(first_cover),
                });
            }
        }
    }

    // 3. Related seasons switcher (`result.seasons[]` when `seasons.len() > 1`)
    if let Some(seasons) = data.get("seasons").and_then(Value::as_array)
        && seasons.len() > 1
    {
        for s in seasons {
            let Some(rel_sid) = s
                .get("season_id")
                .and_then(Value::as_u64)
                .filter(|&id| id > 0 && id != season_id)
            else {
                continue;
            };
            let rel_title = strip_em(
                s.get("season_title")
                    .or_else(|| s.get("title"))
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or("关联季"),
            );
            let index_show = s
                .pointer("/new_ep/index_show")
                .and_then(Value::as_str)
                .unwrap_or("");
            let s_badge = s.get("badge").and_then(Value::as_str).unwrap_or("");
            let mut sub_parts = Vec::new();
            if !s_badge.is_empty() {
                sub_parts.push(s_badge.to_owned());
            }
            if !index_show.is_empty() {
                sub_parts.push(index_show.to_owned());
            }
            let sibling_route =
                current_route.sibling(FolderNode::PgcSeason { season_id: rel_sid }, &rel_title);
            let entry = SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge("系列季"),
                description: None,
                watched_ratio: None,
                actions: vec![action_copy_link()],
                playable_folder: true,
                id: sibling_route.encode(),
                name: rel_title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
                variants: Vec::new(),
                thumbnail: cover_resource(s.get("cover").and_then(Value::as_str)),
            };
            if matches_subfolder_query(&entry, query) {
                entries.push(entry);
            }
        }
    }

    Ok((season_title, entries))
}

fn parse_pgc_episode_entry(ep: &Value, section_prefix: Option<&str>) -> Option<SourceEntry> {
    let ep_id = ep
        .get("ep_id")
        .or_else(|| ep.get("id"))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)?;
    let idx_title = strip_em(ep.get("title").and_then(Value::as_str).unwrap_or(""));
    let long_title = strip_em(ep.get("long_title").and_then(Value::as_str).unwrap_or(""));
    let show_title = strip_em(ep.get("show_title").and_then(Value::as_str).unwrap_or(""));
    let badge_raw = ep.get("badge").and_then(Value::as_str).unwrap_or("");

    let base_name = if !long_title.is_empty() && !idx_title.is_empty() {
        if idx_title.chars().all(|c| c.is_ascii_digit()) {
            format!("第 {idx_title} 话 · {long_title}")
        } else {
            format!("{idx_title} · {long_title}")
        }
    } else if !show_title.is_empty() {
        show_title
    } else if !idx_title.is_empty() {
        if idx_title.chars().all(|c| c.is_ascii_digit()) {
            format!("第 {idx_title} 话")
        } else {
            idx_title
        }
    } else {
        format!("ep{ep_id}")
    };

    // `/pgc/view/web/season` `duration` is in MILLISECONDS (e.g. `1415000` = `1415s`, `89000` = `89s`).
    let duration = ep
        .get("duration")
        .and_then(Value::as_u64)
        .filter(|&d| d > 0)
        .map(|raw| {
            if raw >= 1000 {
                raw as f64 / 1000.0
            } else {
                raw as f64
            }
        });

    let mut sub_parts = Vec::new();
    if let Some(sec) = section_prefix.filter(|s| !s.is_empty()) {
        sub_parts.push(format!("[{sec}]"));
    }
    if !badge_raw.is_empty() {
        sub_parts.push(badge_raw.to_owned());
    }
    if let Some(share_copy) = ep
        .get("share_copy")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sub_parts.push(strip_em(share_copy));
    }

    Some(SourceEntry {
        details: None,
        playback_id: None,
        badge: sanitize_badge(badge_raw),
        description: None,
        watched_ratio: None,
        actions: vec![action_copy_link()],
        playable_folder: false,
        id: format!("ep:{ep_id}"),
        name: base_name,
        kind: SourceEntryKind::Video,
        size: None,
        modified_secs: ep
            .get("pub_time")
            .and_then(Value::as_u64)
            .filter(|&v| v > 0)
            .map(WireU64),
        duration,
        subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
        variants: Vec::new(),
        thumbnail: cover_resource(ep.get("cover").and_then(Value::as_str)),
    })
}

// ---------------------------------------------------------------------------
// Cheese Fallback Search/Home Card Helper (only used if `wt-cheese` stub is active)
// ---------------------------------------------------------------------------

pub(crate) fn fallback_cheese_search_page(
    source_id: &str,
    keyword: &str,
    page_num: u32,
    json: &Value,
) -> Result<SourcePage, String> {
    let data = json.get("data").unwrap_or(&Value::Null);
    let mut entries = Vec::new();
    let mut raw_count = 0usize;
    if let Some(items) = data.get("items").and_then(Value::as_array) {
        raw_count = items.len();
        for item in items {
            let Some(season_id) = item
                .get("season_id")
                .or_else(|| item.get("seasonId"))
                .or_else(|| item.get("oid"))
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
            else {
                continue;
            };
            let title = strip_em(
                item.get("title")
                    .or_else(|| item.get("season_title"))
                    .and_then(Value::as_str)
                    .unwrap_or("课堂课程"),
            );
            let up_name = item.get("up_name").and_then(Value::as_str).unwrap_or("");
            let ep_show = item
                .get("ep_count_show")
                .and_then(Value::as_str)
                .unwrap_or("");
            let price_show = item
                .get("coupon_price_format_show")
                .or_else(|| item.get("price_format_show"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut sub_parts = Vec::new();
            if !up_name.is_empty() {
                sub_parts.push(up_name.to_owned());
            }
            if !ep_show.is_empty() {
                sub_parts.push(ep_show.to_owned());
            }
            let route = FolderRoute::root(FolderNode::CheeseSeason { season_id }, &title);
            entries.push(SourceEntry {
                details: None,
                playback_id: None,
                badge: sanitize_badge(if price_show.is_empty() {
                    "课堂"
                } else {
                    price_show
                }),
                description: item
                    .get("subtitle")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_text(s, 512))
                    .filter(|s| !s.is_empty()),
                watched_ratio: None,
                actions: vec![action_copy_link()],
                playable_folder: true,
                id: route.encode(),
                name: title,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: (!sub_parts.is_empty()).then(|| sub_parts.join(" · ")),
                variants: Vec::new(),
                thumbnail: cover_resource(
                    item.get("cover")
                        .or_else(|| item.get("season_cover"))
                        .and_then(Value::as_str),
                ),
            });
        }
    }
    let has_next = data
        .pointer("/page/next")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(SourcePage {
        siblings: Vec::new(),
        revision: None,
        breadcrumbs: Vec::new(),
        source_id: source_id.into(),
        folder_id: None,
        parent_id: None,
        title: sanitize_text(&format!("课堂搜索：{keyword}"), 240),
        entries,
        next_page: (has_next && raw_count > 0).then(|| (page_num + 1).to_string()),
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
    })
}
