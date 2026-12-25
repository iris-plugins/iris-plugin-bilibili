//! Response parsers for Bilibili catalog, search, dynamic, favorites, bangumi, history, and live.

use super::{
    BrowseKind,
    cards::{
        bangumi_filter, cover_resource, opt, parse_mm_ss, parse_search_item, parse_season_folder,
        parse_video_card, strip_em,
    },
};
use crate::auth::sanitize_text;
use iris_plugin_sdk::api::{
    SourceEntryKind,
    v2::{
        WireU64,
        source::{SourceEntry, SourceFilter, SourcePage},
    },
};
use serde_json::Value;
use std::collections::BTreeSet;

fn json_truthy(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.as_bool() == Some(true) || v.as_u64() == Some(1))
}

fn json_id_str(value: Option<&Value>) -> Option<String> {
    let v = value?;
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_owned());
    }
    v.as_u64()
        .filter(|&n| n > 0)
        .map(|n| n.to_string())
        .or_else(|| v.as_i64().filter(|&n| n > 0).map(|n| n.to_string()))
}

pub fn parse_browse_response(
    source_id: &str,
    kind: &BrowseKind,
    json: &Value,
    authenticated: bool,
) -> Result<SourcePage, String> {
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code == -101 {
        return Ok(SourcePage {
            breadcrumbs: Vec::new(),
            source_id: source_id.into(),
            folder_id: None,
            parent_id: None,
            title: "需要登录哔哩哔哩".into(),
            entries: Vec::new(),
            next_page: None,
            authenticated: false,
            auth_hint: Some("当前列表需要登录账号，请点击「登录」扫码或填入 SESSDATA".into()),
            filters: Vec::new(),
        });
    }
    if code != 0 {
        let msg = json
            .get("message")
            .or_else(|| json.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("请求失败");
        return Err(format!("B站接口返回错误 ({code})：{msg}"));
    }
    let data = json
        .get("data")
        .or_else(|| json.get("result"))
        .unwrap_or(&Value::Null);

    let mut entries = Vec::new();
    let mut next_page = None;
    let mut folder_id = None;
    let mut parent_id = None;
    let mut filters = Vec::new();
    let title;

    match kind {
        BrowseKind::Recommend { page_num } => {
            title = "B站 · 首页推荐".into();
            let mut raw_count = 0usize;
            if let Some(items) = data.get("item").and_then(Value::as_array) {
                raw_count = items.len();
                for item in items {
                    if let Some(entry) = parse_video_card(item) {
                        entries.push(entry);
                    }
                }
            }
            if raw_count > 0 && *page_num < 50 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::Search {
            search_type,
            order,
            page_num,
            keyword,
        } => {
            title = format!("搜索：{keyword}");
            filters.push(SourceFilter {
                required: false,
                id: "search_type".into(),
                label: "类型".into(),
                selected: Some(search_type.clone()),
                options: vec![
                    opt("video", "视频"),
                    opt("media_bangumi", "番剧"),
                    opt("media_ft", "影视"),
                    opt("live_room", "直播"),
                ],
            });
            filters.push(SourceFilter {
                required: false,
                id: "order".into(),
                label: "排序".into(),
                selected: Some(order.clone()),
                options: vec![
                    opt("totalrank", "综合"),
                    opt("click", "最多播放"),
                    opt("pubdate", "最新发布"),
                    opt("dm", "最多弹幕"),
                ],
            });
            let mut raw_count = 0usize;
            if let Some(items) = data.get("result").and_then(Value::as_array) {
                raw_count = items.len();
                for item in items {
                    if let Some(entry) = parse_search_item(search_type, item) {
                        entries.push(entry);
                    }
                }
            }
            let num_pages = data.get("numPages").and_then(Value::as_u64).unwrap_or(1) as u32;
            if *page_num < num_pages && raw_count > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::Popular { tab, page_num } => {
            title = "B站 · 热门与排行".into();
            filters.push(SourceFilter {
                required: false,
                id: "tab".into(),
                label: "榜单".into(),
                selected: Some(tab.clone()),
                options: vec![
                    opt("popular", "综合热门"),
                    opt("precious", "入站必刷"),
                    opt("rank_0", "全站排行"),
                    opt("rank_1", "动画排行"),
                    opt("rank_3", "音乐排行"),
                    opt("rank_4", "游戏排行"),
                    opt("rank_188", "科技数码"),
                    opt("rank_181", "影视排行"),
                ],
            });
            let mut raw_count = 0usize;
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                raw_count = list.len();
                for item in list {
                    if let Some(entry) = parse_video_card(item) {
                        entries.push(entry);
                    }
                }
            }
            if tab == "popular" && !json_truthy(data.get("no_more")) && raw_count > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::Dynamic {
            page_num,
            prev_offset,
        } => {
            title = "B站 · 关注动态".into();
            let mut last_item_id = None;
            if let Some(items) = data.get("items").and_then(Value::as_array) {
                for item in items {
                    if let Some(id_str) = json_id_str(item.get("id_str")) {
                        last_item_id = Some(id_str);
                    }
                    let author = item
                        .pointer("/modules/module_author/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let pub_ts = item
                        .pointer("/modules/module_author/pub_ts")
                        .and_then(Value::as_u64)
                        .filter(|&ts| ts > 0)
                        .map(WireU64);
                    if let Some(archive) = item.pointer("/modules/module_dynamic/major/archive")
                        && let Some(mut entry) = parse_video_card(archive)
                    {
                        if entry.modified_secs.is_none() {
                            entry.modified_secs = pub_ts;
                        }
                        if !author.is_empty() {
                            entry.subtitle = Some(match entry.subtitle {
                                Some(sub) => format!("{author} · {sub}"),
                                None => author.to_owned(),
                            });
                        }
                        entries.push(entry);
                    } else if let Some(pgc) = item.pointer("/modules/module_dynamic/major/pgc")
                        && let Some(epid) =
                            pgc.get("epid").and_then(Value::as_u64).filter(|&v| v > 0)
                    {
                        let ep_title = pgc
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("番剧更新");
                        let badge = pgc
                            .pointer("/badge/text")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let subtitle = match (author.is_empty(), badge.is_empty()) {
                            (false, false) => Some(format!("{author} · {badge}")),
                            (false, true) => Some(author.to_owned()),
                            (true, false) => Some(badge.to_owned()),
                            (true, true) => None,
                        };
                        entries.push(SourceEntry {
                            badge: None,
                            description: None,
                            watched_ratio: None,
                            actions: Vec::new(),
                            playable_folder: false,
                            id: format!("ep:{epid}"),
                            name: strip_em(ep_title),
                            kind: SourceEntryKind::Video,
                            size: None,
                            modified_secs: pub_ts,
                            duration: pgc
                                .get("duration_text")
                                .and_then(Value::as_str)
                                .and_then(parse_mm_ss),
                            subtitle,
                            variants: Vec::new(),
                            thumbnail: cover_resource(pgc.get("cover").and_then(Value::as_str)),
                        });
                    } else if let Some(season) =
                        item.pointer("/modules/module_dynamic/major/ugc_season")
                        && let Some(aid) =
                            season.get("aid").and_then(Value::as_u64).filter(|&v| v > 0)
                    {
                        let title_text = season
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("合集更新");
                        entries.push(SourceEntry {
                            badge: None,
                            description: None,
                            watched_ratio: None,
                            actions: Vec::new(),
                            playable_folder: false,
                            id: format!("av{aid}"),
                            name: strip_em(title_text),
                            kind: SourceEntryKind::Video,
                            size: None,
                            modified_secs: pub_ts,
                            duration: season
                                .get("duration_text")
                                .and_then(Value::as_str)
                                .and_then(parse_mm_ss),
                            subtitle: (!author.is_empty()).then(|| format!("{author} · 合集")),
                            variants: Vec::new(),
                            thumbnail: cover_resource(season.get("cover").and_then(Value::as_str)),
                        });
                    }
                }
            }
            if json_truthy(data.get("has_more"))
                && let Some(offset) = json_id_str(data.get("offset")).or(last_item_id)
                && prev_offset.as_deref() != Some(offset.as_str())
                && *page_num < 100
            {
                next_page = Some(format!("{}:{offset}", page_num + 1));
            }
        }
        BrowseKind::FavFolders { query } => {
            let q_lower = query.as_deref().map(str::to_lowercase);
            title = match query.as_deref() {
                Some(q) => format!("B站 · 我的收藏夹（搜索：{q}）"),
                None => "B站 · 我的收藏夹".into(),
            };
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                for f in list {
                    let Some(id) = f.get("id").and_then(Value::as_u64) else {
                        continue;
                    };
                    let name = f.get("title").and_then(Value::as_str).unwrap_or("收藏夹");
                    if let Some(q) = q_lower.as_deref()
                        && !name.to_lowercase().contains(q)
                    {
                        continue;
                    }
                    let count = f.get("media_count").and_then(Value::as_u64).unwrap_or(0);
                    entries.push(SourceEntry {
                        badge: None,
                        description: None,
                        watched_ratio: None,
                        actions: Vec::new(),
                        playable_folder: false,
                        id: format!("fav:{id}"),
                        name: name.to_owned(),
                        kind: SourceEntryKind::Folder,
                        size: None,
                        modified_secs: None,
                        duration: None,
                        subtitle: Some(format!("{count} 个内容")),
                        variants: Vec::new(),
                        thumbnail: None,
                    });
                }
            }
        }
        BrowseKind::FavItems {
            folder_id: fid,
            page_num,
            ..
        } => {
            folder_id = Some(fid.clone());
            parent_id = Some(String::new());
            title = data
                .pointer("/info/title")
                .and_then(Value::as_str)
                .unwrap_or("收藏夹")
                .to_owned();
            let mut raw_count = 0usize;
            if let Some(medias) = data.get("medias").and_then(Value::as_array) {
                raw_count = medias.len();
                for m in medias {
                    if (m.get("attr").and_then(Value::as_u64).unwrap_or(0) & 1) != 0 {
                        continue;
                    }
                    let bvid = m.get("bvid").and_then(Value::as_str).unwrap_or("");
                    if bvid.is_empty() {
                        continue;
                    }
                    let name = strip_em(m.get("title").and_then(Value::as_str).unwrap_or(bvid));
                    let upper = m
                        .pointer("/upper/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let page_cnt = m.get("page").and_then(Value::as_u64).unwrap_or(1);
                    entries.push(SourceEntry {
                        badge: None,
                        description: None,
                        watched_ratio: None,
                        actions: Vec::new(),
                        playable_folder: false,
                        id: if page_cnt > 1 {
                            format!("ugc:{bvid}")
                        } else {
                            bvid.to_owned()
                        },
                        name,
                        kind: if page_cnt > 1 {
                            SourceEntryKind::Folder
                        } else {
                            SourceEntryKind::Video
                        },
                        size: None,
                        modified_secs: m.get("pubtime").and_then(Value::as_u64).map(WireU64),
                        duration: m.get("duration").and_then(Value::as_f64),
                        subtitle: Some(if page_cnt > 1 {
                            format!("{upper} · {page_cnt}P 合集")
                        } else {
                            upper.to_owned()
                        }),
                        variants: Vec::new(),
                        thumbnail: cover_resource(m.get("cover").and_then(Value::as_str)),
                    });
                }
            }
            if json_truthy(data.get("has_more")) && raw_count > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::BangumiFollow {
            follow_type,
            page_num,
        } => {
            title = "B站 · 番剧与影视".into();
            filters.push(bangumi_filter(
                &format!("follow_{follow_type}"),
                authenticated,
            ));
            let mut raw_count = 0usize;
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                raw_count = list.len();
                for s in list {
                    if let Some(entry) = parse_season_folder(s) {
                        entries.push(entry);
                    }
                }
            }
            let total = data.get("total").and_then(Value::as_u64).unwrap_or(0) as u32;
            if page_num * 20 < total && raw_count > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::BangumiIndex {
            season_type,
            page_num,
        } => {
            title = "B站 · 番剧与影视".into();
            filters.push(bangumi_filter(
                &format!("index_{season_type}"),
                authenticated,
            ));
            let mut raw_count = 0usize;
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                raw_count = list.len();
                for s in list {
                    if let Some(entry) = parse_season_folder(s) {
                        entries.push(entry);
                    }
                }
            }
            if json_truthy(data.get("has_next")) && raw_count > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::SeasonEpisodes { folder_id: fid } => {
            folder_id = Some(fid.clone());
            parent_id = Some(String::new());
            title = data
                .get("season_title")
                .or_else(|| data.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("剧集列表")
                .to_owned();
            if let Some(eps) = data.get("episodes").and_then(Value::as_array) {
                for ep in eps {
                    let Some(ep_id) = ep
                        .get("ep_id")
                        .or_else(|| ep.get("id"))
                        .and_then(Value::as_u64)
                    else {
                        continue;
                    };
                    let idx_title = ep.get("title").and_then(Value::as_str).unwrap_or("");
                    let long_title = ep.get("long_title").and_then(Value::as_str).unwrap_or("");
                    let badge = ep.get("badge").and_then(Value::as_str).unwrap_or("");
                    let name = if long_title.is_empty() {
                        format!("第 {idx_title} 话")
                    } else {
                        format!("{idx_title} · {long_title}")
                    };
                    entries.push(SourceEntry {
                        badge: None,
                        description: None,
                        watched_ratio: None,
                        actions: Vec::new(),
                        playable_folder: false,
                        id: format!("ep:{ep_id}"),
                        name,
                        kind: SourceEntryKind::Video,
                        size: None,
                        modified_secs: ep
                            .get("pub_time")
                            .and_then(Value::as_u64)
                            .map(iris_plugin_sdk::api::v2::WireU64),
                        duration: ep.get("duration").and_then(Value::as_u64).map(|ms| {
                            if ms > 10_000 {
                                ms as f64 / 1000.
                            } else {
                                ms as f64
                            }
                        }),
                        subtitle: (!badge.is_empty()).then(|| badge.to_owned()),
                        variants: Vec::new(),
                        thumbnail: cover_resource(ep.get("cover").and_then(Value::as_str)),
                    });
                }
            }
        }
        BrowseKind::UgcPages {
            folder_id: fid,
            bvid,
        } => {
            folder_id = Some(fid.clone());
            parent_id = Some(String::new());
            title = data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(bvid)
                .to_owned();
            let pic = data.get("pic").and_then(Value::as_str);
            if let Some(pages) = data.get("pages").and_then(Value::as_array) {
                for p in pages {
                    let Some(cid) = p.get("cid").and_then(Value::as_u64) else {
                        continue;
                    };
                    let page_no = p.get("page").and_then(Value::as_u64).unwrap_or(1);
                    let part = p.get("part").and_then(Value::as_str).unwrap_or("");
                    entries.push(SourceEntry {
                        badge: None,
                        description: None,
                        watched_ratio: None,
                        actions: Vec::new(),
                        playable_folder: false,
                        id: format!("ugc:{bvid}:{cid}"),
                        name: if part.is_empty() {
                            format!("P{page_no}")
                        } else {
                            format!("P{page_no} · {part}")
                        },
                        kind: SourceEntryKind::Video,
                        size: None,
                        modified_secs: None,
                        duration: p.get("duration").and_then(Value::as_f64),
                        subtitle: Some(bvid.clone()),
                        variants: Vec::new(),
                        thumbnail: cover_resource(
                            p.get("first_frame").and_then(Value::as_str).or(pic),
                        ),
                    });
                }
            }
        }
        BrowseKind::History => {
            title = "B站 · 观看历史".into();
            let mut raw_count = 0usize;
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                raw_count = list.len();
                for item in list {
                    let hist = item.get("history").unwrap_or(&Value::Null);
                    let business = hist.get("business").and_then(Value::as_str).unwrap_or("");
                    let entry_id = match business {
                        "pgc" => hist
                            .get("epid")
                            .and_then(Value::as_u64)
                            .filter(|&v| v > 0)
                            .map(|ep| format!("ep:{ep}")),
                        "live" => hist
                            .get("oid")
                            .and_then(Value::as_u64)
                            .filter(|&v| v > 0)
                            .map(|r| format!("live:{r}")),
                        _ => hist
                            .get("bvid")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                    };
                    let Some(id) = entry_id else { continue };
                    let name = item
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_owned();
                    let author = item
                        .get("author_name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let progress = item.get("progress").and_then(Value::as_i64).unwrap_or(0);
                    let progress_text = if progress < 0 {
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
                    };
                    let subtitle = match (!author.is_empty(), progress_text) {
                        (true, Some(p)) => Some(format!("{p} · {author}")),
                        (false, Some(p)) => Some(p),
                        (true, None) => Some(author.to_owned()),
                        (false, None) => None,
                    };
                    entries.push(SourceEntry {
                        badge: None,
                        description: None,
                        watched_ratio: None,
                        actions: Vec::new(),
                        playable_folder: false,
                        id,
                        name,
                        kind: SourceEntryKind::Video,
                        size: None,
                        modified_secs: item.get("view_at").and_then(Value::as_u64).map(WireU64),
                        duration: item.get("duration").and_then(Value::as_f64),
                        subtitle,
                        variants: Vec::new(),
                        thumbnail: cover_resource(
                            item.get("cover").and_then(Value::as_str).or_else(|| {
                                item.get("covers")
                                    .and_then(Value::as_array)
                                    .and_then(|a| a.first())
                                    .and_then(Value::as_str)
                            }),
                        ),
                    });
                }
            }
            if let Some(cur) = data.get("cursor") {
                let max = cur.get("max").and_then(Value::as_u64).unwrap_or(0);
                let view_at = cur.get("view_at").and_then(Value::as_u64).unwrap_or(0);
                let biz = cur
                    .get("business")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if max > 0 && view_at > 0 && raw_count > 0 {
                    next_page = Some(if biz.is_empty() {
                        format!("{max}:{view_at}")
                    } else {
                        format!("{max}:{view_at}:{biz}")
                    });
                }
            }
        }
        BrowseKind::Live { tab, page_num } => {
            title = "B站 · 哔哩直播".into();
            let mut opts = vec![opt("hot", "热门直播")];
            if authenticated {
                opts.push(opt("following", "关注开播"));
            }
            filters.push(SourceFilter {
                required: false,
                id: "tab".into(),
                label: "频道".into(),
                selected: Some(tab.clone()),
                options: opts,
            });
            let mut raw_count = 0usize;
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                raw_count = list.len();
                for room in list {
                    if tab == "following"
                        && room.get("live_status").and_then(Value::as_u64) != Some(1)
                    {
                        continue;
                    }
                    let Some(room_id) = room
                        .get("roomid")
                        .or_else(|| room.get("room_id"))
                        .and_then(Value::as_u64)
                    else {
                        continue;
                    };
                    let room_title = room
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("直播间");
                    let uname = room.get("uname").and_then(Value::as_str).unwrap_or("");
                    let area = room
                        .get("area_name")
                        .or_else(|| room.get("area_v2_name"))
                        .or_else(|| room.get("area_v2_parent_name"))
                        .and_then(Value::as_str)
                        .unwrap_or("直播");
                    entries.push(SourceEntry {
                        badge: None,
                        description: None,
                        watched_ratio: None,
                        actions: Vec::new(),
                        playable_folder: false,
                        id: format!("live:{room_id}"),
                        name: strip_em(room_title),
                        kind: SourceEntryKind::Video,
                        size: None,
                        modified_secs: None,
                        duration: None,
                        subtitle: Some(format!("{uname} · {area}")),
                        variants: Vec::new(),
                        thumbnail: cover_resource(
                            room.get("room_cover")
                                .or_else(|| room.get("cover"))
                                .or_else(|| room.get("user_cover"))
                                .or_else(|| room.get("keyframe"))
                                .or_else(|| room.get("system_cover"))
                                .and_then(Value::as_str),
                        ),
                    });
                }
            }
            let has_more = if tab == "following" {
                match data.get("totalPage").and_then(Value::as_u64) {
                    Some(total_pages) => (*page_num as u64) < total_pages && *page_num < 50,
                    None => raw_count > 0 && *page_num < 30,
                }
            } else {
                match data.get("count").and_then(Value::as_u64) {
                    Some(count) => {
                        (*page_num as u64) * 20 < count && raw_count > 0 && *page_num < 50
                    }
                    None => raw_count > 0 && *page_num < 30,
                }
            };
            if has_more {
                next_page = Some((page_num + 1).to_string());
            }
        }
    }

    let title = sanitize_text(&title, 240);
    finalize_page_entries(&mut entries)?;
    Ok(SourcePage {
        breadcrumbs: Vec::new(),
        source_id: source_id.into(),
        folder_id,
        parent_id,
        title: if title.is_empty() {
            source_id.into()
        } else {
            title
        },
        entries,
        next_page,
        authenticated: true,
        auth_hint: None,
        filters,
    })
}

fn finalize_page_entries(entries: &mut Vec<SourceEntry>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut total = 0usize;
    for mut entry in entries.drain(..) {
        if entry.id.is_empty() || entry.id.len() > 4096 || !seen.insert(entry.id.clone()) {
            continue;
        }
        entry.name = sanitize_text(&entry.name, 240);
        if entry.name.is_empty() {
            entry.name = sanitize_text(&entry.id, 120);
        }
        entry.subtitle = entry
            .subtitle
            .take()
            .map(|s| sanitize_text(&s, 240))
            .filter(|s| !s.is_empty());
        entry.badge = entry
            .badge
            .take()
            .and_then(|b| crate::route::sanitize_badge(&b));
        entry.description = entry
            .description
            .take()
            .map(|d| sanitize_text(&d, 512))
            .filter(|d| !d.is_empty());
        let len = serde_json::to_vec(&entry).map(|v| v.len()).unwrap_or(1024);
        if total + len + 1 > 8 * 1024 * 1024 || out.len() >= 10_000 {
            return Err("目录大小超过缓存限制，请缩小查询范围".into());
        }
        total += len + 1;
        out.push(entry);
    }
    *entries = out;
    Ok(())
}

/// Cloud watch-progress record extracted from Bilibili's `/x/web-interface/history/cursor`.
#[derive(Clone, Debug)]
pub struct CloudHistoryHint {
    pub key: String,
    pub cid: u64,
    pub position_secs: u64,
    pub duration_secs: u64,
    pub view_at_secs: u64,
}

/// Auxiliary metadata extracted from browse JSON to speed up playback resolution and resume.
#[derive(Default, Debug)]
pub struct BrowseHints {
    /// Known `(bvid, cid)` pairs so video open can fire `view` and `playurl` in parallel.
    pub cids: Vec<(String, u64)>,
    /// Cloud watch-progress hints from history pages.
    pub history: Vec<CloudHistoryHint>,
}

/// Extracts `(bvid, cid)` and cloud watch-progress hints from a raw Bilibili browse payload.
pub fn extract_browse_hints(kind: &BrowseKind, json: &Value) -> BrowseHints {
    let mut hints = BrowseHints::default();
    if json.get("code").and_then(Value::as_i64) != Some(0) {
        return hints;
    }
    let data = json
        .get("data")
        .or_else(|| json.get("result"))
        .unwrap_or(&Value::Null);

    let mut push_cid = |bvid: Option<&str>, cid: Option<u64>| {
        if let (Some(bv), Some(c)) = (bvid.filter(|s| !s.is_empty()), cid.filter(|&c| c > 0)) {
            hints.cids.push((bv.to_owned(), c));
        }
    };

    match kind {
        BrowseKind::Recommend { .. } => {
            if let Some(items) = data.get("item").and_then(Value::as_array) {
                for item in items {
                    push_cid(
                        item.get("bvid").and_then(Value::as_str),
                        item.get("cid").and_then(Value::as_u64),
                    );
                }
            }
        }
        BrowseKind::Popular { .. } => {
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                for item in list {
                    push_cid(
                        item.get("bvid").and_then(Value::as_str),
                        item.get("cid").and_then(Value::as_u64),
                    );
                }
            }
        }
        BrowseKind::Dynamic { .. } => {
            if let Some(items) = data.get("items").and_then(Value::as_array) {
                for item in items {
                    if let Some(archive) = item.pointer("/modules/module_dynamic/major/archive") {
                        push_cid(
                            archive.get("bvid").and_then(Value::as_str),
                            archive.get("cid").and_then(Value::as_u64),
                        );
                    }
                }
            }
        }
        BrowseKind::FavItems { .. } => {
            if let Some(medias) = data.get("medias").and_then(Value::as_array) {
                for m in medias {
                    push_cid(
                        m.get("bvid").and_then(Value::as_str),
                        m.pointer("/ugc/first_cid")
                            .and_then(Value::as_u64)
                            .or_else(|| m.get("cid").and_then(Value::as_u64)),
                    );
                }
            }
        }
        BrowseKind::UgcPages { bvid, .. } => {
            if let Some(first) = data
                .get("pages")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            {
                push_cid(
                    Some(bvid.as_str()),
                    first.get("cid").and_then(Value::as_u64),
                );
            }
        }
        BrowseKind::History => {
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                for item in list {
                    let hist = item.get("history").unwrap_or(&Value::Null);
                    let business = hist.get("business").and_then(Value::as_str).unwrap_or("");
                    let cid = hist.get("cid").and_then(Value::as_u64).unwrap_or(0);
                    let key = match business {
                        "pgc" => {
                            match hist.get("epid").and_then(Value::as_u64).filter(|&v| v > 0) {
                                Some(ep) => format!("ep:{ep}"),
                                None => continue,
                            }
                        }
                        "live" => continue,
                        _ => match hist
                            .get("bvid")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            Some(bv) => {
                                push_cid(Some(bv), (cid > 0).then_some(cid));
                                bv.to_owned()
                            }
                            None => continue,
                        },
                    };
                    let duration_secs = item.get("duration").and_then(Value::as_u64).unwrap_or(0);
                    let raw_progress = item.get("progress").and_then(Value::as_i64).unwrap_or(0);
                    let position_secs = if raw_progress < 0 {
                        duration_secs
                    } else {
                        raw_progress as u64
                    };
                    let view_at_secs = item.get("view_at").and_then(Value::as_u64).unwrap_or(0);
                    hints.history.push(CloudHistoryHint {
                        key,
                        cid,
                        position_secs,
                        duration_secs,
                        view_at_secs,
                    });
                }
            }
        }
        _ => {}
    }

    hints
}
