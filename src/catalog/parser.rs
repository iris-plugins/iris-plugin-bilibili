//! Response parsers for Bilibili catalog, search, dynamic, favorites, collections,
//! series, watchlater, UP spaces, bangumi, cheese delegation, history, and live.

use super::{
    BrowseKind,
    cards::{
        action_copy_link, action_open_directory, action_open_space, bangumi_filter,
        cheese_root_filter, compute_watched_ratio, cover_resource, favorites_filter,
        format_watch_progress, matches_subfolder_query, opt, parse_cheese_cat_tab, parse_mm_ss,
        parse_search_item, parse_season_folder, parse_video_card, parse_video_card_in_parent,
        sanitize_filter_selection, search_order_filter, search_type_filter, strip_em,
    },
    collections,
};
use crate::{
    auth::sanitize_text,
    cheese,
    route::{FolderNode, FolderRoute, sanitize_badge},
};
use iris_plugin_sdk::api::{
    SourceEntryKind, is_valid_id,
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
    if code == -101 || code == -401 {
        let route = kind.folder_route();
        return Ok(SourcePage {
            siblings: Vec::new(),
            revision: None,
            breadcrumbs: route.map(FolderRoute::breadcrumbs).unwrap_or_default(),
            source_id: source_id.into(),
            folder_id: route.and_then(FolderRoute::page_folder_id),
            parent_id: route.and_then(FolderRoute::parent_id),
            title: "需要登录哔哩哔哩".into(),
            entries: Vec::new(),
            next_page: None,
            authenticated: false,
            auth_hint: Some("当前列表需要登录账号，请点击「登录」扫码或填入 SESSDATA".into()),
            filters: Vec::new(),
        });
    }

    // Delegate Cheese (`哔哩哔哩 · 课堂`) pages directly so `wt-cheese` controls its own error messages.
    match kind {
        BrowseKind::CheeseRoot { tab, page_num } => {
            let mut page = parse_cheese_root_response(
                source_id,
                tab.as_deref(),
                *page_num,
                json,
                authenticated,
            )?;
            page.folder_id = None;
            page.parent_id = None;
            page.breadcrumbs.clear();
            page.filters = vec![cheese_root_filter(tab.as_deref())];
            finalize_source_page(&mut page)?;
            return Ok(page);
        }
        BrowseKind::CheeseSearch { keyword, page_num } => {
            let mut page =
                match cheese::parse_cheese_search_page(source_id, keyword, *page_num, json) {
                    Ok(p) => p,
                    Err(e) if e.contains("尚未接入") => {
                        if code != 0 {
                            return Err(format_bili_api_error(code, json));
                        }
                        collections::fallback_cheese_search_page(
                            source_id, keyword, *page_num, json,
                        )?
                    }
                    Err(e) => return Err(e),
                };
            page.folder_id = None;
            page.parent_id = None;
            page.breadcrumbs.clear();
            finalize_source_page(&mut page)?;
            return Ok(page);
        }
        BrowseKind::CheeseFolder {
            route,
            page_num,
            query,
        } => {
            let mut page =
                parse_cheese_folder_response(source_id, route, *page_num, query.as_deref(), json)?;
            page.folder_id = route.page_folder_id();
            page.parent_id = route.parent_id();
            if page.breadcrumbs.is_empty() {
                let leaf = (!page.title.trim().is_empty()).then_some(page.title.as_str());
                page.breadcrumbs = route.breadcrumbs_with_title(leaf);
            }
            finalize_source_page(&mut page)?;
            return Ok(page);
        }
        BrowseKind::Search(spec) if spec.search_type == "cheese" => {
            let mut page = match cheese::parse_cheese_search_page(
                source_id,
                &spec.keyword,
                spec.page_num,
                json,
            ) {
                Ok(p) => p,
                Err(e) if e.contains("尚未接入") => {
                    if code != 0 {
                        return Err(format_bili_api_error(code, json));
                    }
                    collections::fallback_cheese_search_page(
                        source_id,
                        &spec.keyword,
                        spec.page_num,
                        json,
                    )?
                }
                Err(e) => return Err(e),
            };
            page.folder_id = None;
            page.parent_id = None;
            page.breadcrumbs.clear();
            page.filters = vec![search_type_filter(
                source_id,
                spec.explicit_search_type.as_deref(),
            )];
            finalize_source_page(&mut page)?;
            return Ok(page);
        }
        _ => {}
    }

    if code != 0 {
        return Err(format_bili_api_error(code, json));
    }
    let data = json
        .get("data")
        .or_else(|| json.get("result"))
        .unwrap_or(&Value::Null);

    let mut entries = Vec::new();
    let mut next_page = None;
    let mut folder_id = None;
    let mut parent_id = None;
    let mut breadcrumbs = Vec::new();
    let mut filters = Vec::new();
    let title: String;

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
        BrowseKind::Search(spec) => {
            title = format!("搜索：{}", spec.keyword);
            filters.push(search_type_filter(
                source_id,
                spec.explicit_search_type.as_deref(),
            ));
            if spec.search_type == "video" {
                filters.push(search_order_filter(spec.explicit_order.as_deref()));
            }
            let mut raw_count = 0usize;
            if let Some(items) = data.get("result").and_then(Value::as_array) {
                raw_count = items.len();
                for item in items {
                    if let Some(entry) = parse_search_item(&spec.search_type, item) {
                        entries.push(entry);
                    }
                }
            }
            let num_pages = data.get("numPages").and_then(Value::as_u64).unwrap_or(1) as u32;
            if spec.page_num < num_pages && raw_count > 0 {
                next_page = Some((spec.page_num + 1).to_string());
            }
        }
        BrowseKind::Popular { tab, page_num } => {
            title = "B站 · 热门与排行".into();
            filters.push(sanitize_filter_selection(SourceFilter {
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
            }));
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
            query,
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
                    let author_mid = item
                        .pointer("/modules/module_author/mid")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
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
                        if author_mid > 0
                            && !entry
                                .actions
                                .iter()
                                .any(|a| a.id.starts_with("open_space_"))
                            && let Some(sp) = action_open_space(author_mid)
                        {
                            entry.actions.insert(entry.actions.len().min(1), sp);
                            entry.actions.truncate(3);
                        }
                        if matches_subfolder_query(&entry, query.as_deref()) {
                            entries.push(entry);
                        }
                    } else if let Some(pgc) = item.pointer("/modules/module_dynamic/major/pgc")
                        && let Some(epid) =
                            pgc.get("epid").and_then(Value::as_u64).filter(|&v| v > 0)
                    {
                        let ep_title = pgc
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("番剧更新");
                        let badge_txt = pgc
                            .pointer("/badge/text")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let subtitle = match (author.is_empty(), badge_txt.is_empty()) {
                            (false, false) => Some(format!("{author} · {badge_txt}")),
                            (false, true) => Some(author.to_owned()),
                            (true, false) => Some(badge_txt.to_owned()),
                            (true, true) => None,
                        };
                        let entry = SourceEntry {
                            details: None,
                            playback_id: None,
                            badge: sanitize_badge(if badge_txt.is_empty() {
                                "番剧"
                            } else {
                                badge_txt
                            }),
                            description: None,
                            watched_ratio: None,
                            actions: vec![action_open_directory(), action_copy_link()],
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
                        };
                        if matches_subfolder_query(&entry, query.as_deref()) {
                            entries.push(entry);
                        }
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
                        let mut acts = vec![action_open_directory()];
                        if let Some(sp) = action_open_space(author_mid) {
                            acts.push(sp);
                        }
                        acts.push(action_copy_link());
                        let entry = SourceEntry {
                            details: None,
                            playback_id: None,
                            badge: sanitize_badge("合集"),
                            description: None,
                            watched_ratio: None,
                            actions: acts,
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
                        };
                        if matches_subfolder_query(&entry, query.as_deref()) {
                            entries.push(entry);
                        }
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
        BrowseKind::FavFolders { tab, query } => {
            filters.push(favorites_filter(tab.as_deref()));
            let q_lower = query.as_deref().map(str::to_lowercase);
            title = match (tab.as_deref(), query.as_deref()) {
                (Some("created"), Some(q)) => format!("B站 · 创建的收藏夹（搜索：{q}）"),
                (Some("created"), None) => "B站 · 创建的收藏夹".into(),
                (_, Some(q)) => format!("B站 · 我的收藏夹（搜索：{q}）"),
                (_, None) => "B站 · 我的收藏夹".into(),
            };
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                for f in list {
                    let Some(id) = f.get("id").and_then(Value::as_u64).filter(|&v| v > 0) else {
                        continue;
                    };
                    let name = strip_em(f.get("title").and_then(Value::as_str).unwrap_or("收藏夹"));
                    if let Some(q) = q_lower.as_deref()
                        && !name.to_lowercase().contains(q)
                    {
                        continue;
                    }
                    let count = f.get("media_count").and_then(Value::as_u64).unwrap_or(0);
                    let route = FolderRoute::shorthand(FolderNode::FavFolder { media_id: id });
                    entries.push(SourceEntry {
                        details: None,
                        playback_id: None,
                        badge: sanitize_badge("收藏夹"),
                        description: None,
                        watched_ratio: None,
                        actions: vec![action_copy_link()],
                        playable_folder: true,
                        id: route.encode(),
                        name,
                        kind: SourceEntryKind::Folder,
                        size: None,
                        modified_secs: None,
                        duration: None,
                        subtitle: Some(format!("{count} 个内容")),
                        variants: Vec::new(),
                        thumbnail: cover_resource(f.get("cover").and_then(Value::as_str)),
                    });
                }
            }
        }
        BrowseKind::FavCollectedRoot { page_num, query } => {
            filters.push(favorites_filter(Some("collected")));
            title = match query.as_deref() {
                Some(q) => format!("B站 · 订阅合集与收藏（搜索：{q}）"),
                None => "B站 · 订阅合集与收藏".into(),
            };
            let raw_len = data
                .get("list")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            for entry in collections::parse_fav_collected_entries(json, None) {
                if matches_subfolder_query(&entry, query.as_deref()) {
                    entries.push(entry);
                }
            }
            let count = data.get("count").and_then(Value::as_u64).unwrap_or(0);
            let has_more = json_truthy(data.get("has_more")) || ((*page_num as u64) * 20 < count);
            if has_more && raw_len > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::WatchlaterRoot { query } => {
            filters.push(favorites_filter(Some("watchlater")));
            title = match query.as_deref() {
                Some(q) => format!("B站 · 稍后再看（搜索：{q}）"),
                None => "B站 · 稍后再看".into(),
            };
            entries = collections::parse_watchlater_entries(data, None, query.as_deref());
        }
        BrowseKind::FavItems { route, page_num } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            title = strip_em(
                data.pointer("/info/title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        route
                            .steps()
                            .last()
                            .map(|s| s.label.as_str())
                            .unwrap_or("收藏夹")
                    }),
            );
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            let current_route = route.with_leaf_label(&title);
            let mut raw_count = 0usize;
            if let Some(medias) = data.get("medias").and_then(Value::as_array) {
                raw_count = medias.len();
                for m in medias {
                    if (m.get("attr").and_then(Value::as_u64).unwrap_or(0) & 1) != 0 {
                        continue;
                    }
                    if let Some(entry) = parse_video_card_in_parent(m, Some(&current_route)) {
                        entries.push(entry);
                    }
                }
            }
            if json_truthy(data.get("has_more")) && raw_count > 0 {
                next_page = Some((page_num + 1).to_string());
            }
        }
        BrowseKind::Watchlater { route, query } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            title = "稍后再看".into();
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            let current_route = route.with_leaf_label(&title);
            entries =
                collections::parse_watchlater_entries(data, Some(&current_route), query.as_deref());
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
        BrowseKind::PgcDirectory {
            route,
            season_id,
            section_id,
            query,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries) = collections::parse_pgc_season_directory(
                data,
                route,
                *season_id,
                *section_id,
                query.as_deref(),
            )?;
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
        }
        BrowseKind::UgcPages {
            route,
            raw_folder_id,
            bvid,
            query,
        } => {
            folder_id = Some(raw_folder_id.clone());
            parent_id = route.as_deref().and_then(FolderRoute::parent_id);
            let (resolved_title, parsed_entries) = collections::parse_ugc_pages_directory(
                data,
                route.as_deref(),
                bvid,
                query.as_deref(),
            );
            title = resolved_title;
            breadcrumbs = match route.as_deref() {
                Some(r) => r.breadcrumbs_with_title(Some(&title)),
                None => vec![iris_plugin_sdk::api::v2::source::BreadcrumbItem {
                    folder_id: Some(raw_folder_id.clone()),
                    label: title.clone(),
                }],
            };
            entries = parsed_entries;
        }
        BrowseKind::UgcSeasonView {
            route,
            mid,
            season_id,
            section_id,
            query,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries) = collections::parse_ugc_season_view_directory(
                data,
                route,
                *mid,
                *season_id,
                *section_id,
                query.as_deref(),
            )?;
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
        }
        BrowseKind::UgcSeasonArchives {
            route,
            mid,
            page_num,
            query,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries, next) =
                collections::parse_seasons_archives_directory(
                    data,
                    route,
                    *mid,
                    *page_num,
                    query.as_deref(),
                );
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
            next_page = next;
        }
        BrowseKind::SeriesArchives {
            route,
            mid,
            page_num,
            query,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries, next) =
                collections::parse_series_archives_directory(
                    data,
                    route,
                    *mid,
                    *page_num,
                    query.as_deref(),
                );
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
            next_page = next;
        }
        BrowseKind::Medialist {
            route,
            space_mid,
            is_first_page,
            query,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries, next) = collections::parse_medialist_directory(
                data,
                route,
                *space_mid,
                *is_first_page,
                query.as_deref(),
            );
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
            next_page = next;
        }
        BrowseKind::SpaceWbiSearch {
            route,
            mid,
            page_num,
            keyword,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries, next) =
                collections::parse_space_wbi_search_directory(
                    data, route, *mid, *page_num, keyword,
                );
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
            next_page = next;
        }
        BrowseKind::SpaceLists {
            route,
            mid,
            page_num,
            query,
        } => {
            folder_id = route.page_folder_id();
            parent_id = route.parent_id();
            let (resolved_title, parsed_entries, next) = collections::parse_space_lists_directory(
                data,
                route,
                *mid,
                *page_num,
                query.as_deref(),
            );
            title = resolved_title;
            breadcrumbs = route.breadcrumbs_with_title(Some(&title));
            entries = parsed_entries;
            next_page = next;
        }
        BrowseKind::History {
            is_first_page,
            query,
        } => {
            title = "B站 · 观看历史".into();
            if *is_first_page {
                let wl = collections::watchlater_quick_entry(None);
                if matches_subfolder_query(&wl, query.as_deref()) {
                    entries.push(wl);
                }
            }
            let mut raw_count = 0usize;
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                raw_count = list.len();
                for item in list {
                    let hist = item.get("history").unwrap_or(&Value::Null);
                    let business = hist.get("business").and_then(Value::as_str).unwrap_or("");
                    let entry_id = match business {
                        "cheese" => hist
                            .get("epid")
                            .and_then(Value::as_u64)
                            .filter(|&v| v > 0)
                            .or_else(|| {
                                item.get("uri")
                                    .and_then(Value::as_str)
                                    .and_then(extract_ep_from_uri)
                            })
                            .map(|ep| format!("cheese:ep:{ep}")),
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
                    let name = strip_em(item.get("title").and_then(Value::as_str).unwrap_or(&id));
                    let author = item
                        .get("author_name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let author_mid = item.get("author_mid").and_then(Value::as_u64).unwrap_or(0);
                    let duration = item.get("duration").and_then(Value::as_f64);
                    let progress = item.get("progress").and_then(Value::as_i64).unwrap_or(0);
                    let progress_text = format_watch_progress(progress);
                    let watched_ratio = if business == "live" {
                        None
                    } else {
                        compute_watched_ratio(progress, duration)
                    };
                    let subtitle = match (!author.is_empty(), progress_text) {
                        (true, Some(p)) => Some(format!("{p} · {author}")),
                        (false, Some(p)) => Some(p),
                        (true, None) => Some(author.to_owned()),
                        (false, None) => None,
                    };
                    let badge = match business {
                        "cheese" => sanitize_badge("课堂"),
                        "pgc" => sanitize_badge("番剧"),
                        "live" => sanitize_badge("直播"),
                        _ => item
                            .get("badge")
                            .and_then(Value::as_str)
                            .and_then(sanitize_badge),
                    };
                    let mut actions = Vec::with_capacity(3);
                    if business != "live" {
                        actions.push(action_open_directory());
                    }
                    if let Some(sp) = action_open_space(author_mid) {
                        actions.push(sp);
                    }
                    if actions.len() < 3 {
                        actions.push(action_copy_link());
                    }
                    let entry = SourceEntry {
                        details: None,
                        playback_id: None,
                        badge,
                        description: None,
                        watched_ratio,
                        actions,
                        playable_folder: false,
                        id,
                        name,
                        kind: SourceEntryKind::Video,
                        size: None,
                        modified_secs: item
                            .get("view_at")
                            .and_then(Value::as_u64)
                            .filter(|&v| v > 0)
                            .map(WireU64),
                        duration,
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
                    };
                    if matches_subfolder_query(&entry, query.as_deref()) {
                        entries.push(entry);
                    }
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
            filters.push(sanitize_filter_selection(SourceFilter {
                required: false,
                id: "tab".into(),
                label: "频道".into(),
                selected: Some(tab.clone()),
                options: opts,
            }));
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
                    let uid = room.get("uid").and_then(Value::as_u64).unwrap_or(0);
                    let area = room
                        .get("area_name")
                        .or_else(|| room.get("area_v2_name"))
                        .or_else(|| room.get("area_v2_parent_name"))
                        .and_then(Value::as_str)
                        .unwrap_or("直播");
                    let mut actions = Vec::new();
                    if let Some(sp) = action_open_space(uid) {
                        actions.push(sp);
                    }
                    actions.push(action_copy_link());
                    entries.push(SourceEntry {
                        details: None,
                        playback_id: None,
                        badge: sanitize_badge("直播"),
                        description: None,
                        watched_ratio: None,
                        actions,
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
        BrowseKind::CheeseRoot { .. }
        | BrowseKind::CheeseSearch { .. }
        | BrowseKind::CheeseFolder { .. } => unreachable!("handled above"),
    }

    let mut page = SourcePage {
        siblings: Vec::new(),
        revision: None,
        breadcrumbs,
        source_id: source_id.into(),
        folder_id,
        parent_id,
        title,
        entries,
        next_page,
        authenticated: true,
        auth_hint: None,
        filters,
    };
    finalize_source_page(&mut page)?;
    Ok(page)
}

fn parse_cheese_root_response(
    source_id: &str,
    tab: Option<&str>,
    page_num: u32,
    json: &Value,
    authenticated: bool,
) -> Result<SourcePage, String> {
    match tab {
        None => cheese::parse_cheese_home_page(source_id, json, authenticated),
        Some("hot") => {
            let route = FolderRoute::root(FolderNode::CheeseHot { category_id: 0 }, "课堂热门榜");
            cheese::parse_cheese_hot_page(source_id, &route, page_num, None, json)
        }
        Some("paid") => {
            let route = FolderRoute::root(FolderNode::CheesePaid, "已购课程");
            cheese::parse_cheese_paid_page(source_id, &route, page_num, None, json)
        }
        Some("fav") => {
            let route = FolderRoute::root(FolderNode::CheeseFav, "收藏课程");
            cheese::parse_cheese_fav_page(source_id, &route, page_num, None, json)
        }
        Some(cat_tab) => {
            let classification_id = parse_cheese_cat_tab(cat_tab).unwrap_or(-1);
            let route =
                FolderRoute::root(FolderNode::CheeseCategory { classification_id }, "课堂分类");
            cheese::parse_cheese_category_page(source_id, &route, page_num, None, json)
        }
    }
}

fn parse_cheese_folder_response(
    source_id: &str,
    route: &FolderRoute,
    page_num: u32,
    query: Option<&str>,
    json: &Value,
) -> Result<SourcePage, String> {
    match route.leaf() {
        FolderNode::CheeseSeason { .. } | FolderNode::CheeseSection { .. } => {
            cheese::parse_cheese_season_directory(source_id, route, query, json)
        }
        FolderNode::CheeseCategory { .. } => {
            cheese::parse_cheese_category_page(source_id, route, page_num, query, json)
        }
        FolderNode::CheeseHot { .. } => {
            cheese::parse_cheese_hot_page(source_id, route, page_num, query, json)
        }
        FolderNode::CheesePaid => {
            cheese::parse_cheese_paid_page(source_id, route, page_num, query, json)
        }
        FolderNode::CheeseFav => {
            cheese::parse_cheese_fav_page(source_id, route, page_num, query, json)
        }
        FolderNode::SpaceCheese { .. } => {
            cheese::parse_cheese_space_page(source_id, route, page_num, query, json)
        }
        _ => Err("未知的哔哩哔哩课堂目录".into()),
    }
}

fn format_bili_api_error(code: i64, json: &Value) -> String {
    let msg = json
        .get("message")
        .or_else(|| json.get("msg"))
        .and_then(Value::as_str)
        .unwrap_or("请求失败");
    format!("B站接口返回错误 ({code})：{msg}")
}

fn extract_ep_from_uri(uri: &str) -> Option<u64> {
    let idx = uri.find("/ep")?;
    let digits: String = uri[idx + 3..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u64>().ok().filter(|&v| v > 0)
}

fn clean_host_text(raw: &str, max_bytes: usize) -> String {
    sanitize_text(raw, max_bytes)
}

/// Merges the default `favorites` root (`tab == None`) inline items into `page`:
/// 1. Prepends `稍后再看` (`watchlater_quick_entry(None)`) when it matches `query`.
/// 2. Appends subscribed UGC collections (`合集`) and collected folders (`订阅夹`) from
///    page 1 of `/x/v3/fav/folder/collected/list?ps=20&platform=web` when `collected_json`
///    succeeded (`code == 0`), filtered by `query` and deduplicated by `entry.id`.
/// 3. Re-runs `finalize_source_page` so every merged entry conforms to host validation invariants.
pub fn merge_favorites_root_page(
    page: &mut SourcePage,
    query: Option<&str>,
    collected_json: Option<&Value>,
) {
    let mut seen: BTreeSet<String> = page.entries.iter().map(|e| e.id.clone()).collect();
    let wl = collections::watchlater_quick_entry(None);
    if matches_subfolder_query(&wl, query) && seen.insert(wl.id.clone()) {
        page.entries.insert(0, wl);
    }
    if let Some(json) = collected_json
        && json.get("code").and_then(Value::as_i64) == Some(0)
    {
        for entry in collections::parse_fav_collected_entries(json, None) {
            if matches_subfolder_query(&entry, query) && seen.insert(entry.id.clone()) {
                page.entries.push(entry);
            }
        }
    }
    let _ = finalize_source_page(page);
}

fn finalize_source_page(page: &mut SourcePage) -> Result<(), String> {
    let clean_title = clean_host_text(&page.title, 240);
    page.title = if clean_title.is_empty() {
        page.source_id.clone()
    } else {
        clean_title
    };
    if page.next_page.as_deref().is_some_and(str::is_empty) {
        page.next_page = None;
    }
    page.breadcrumbs.truncate(crate::route::MAX_BREADCRUMBS);
    for crumb in &mut page.breadcrumbs {
        let lbl = clean_host_text(&crumb.label, 240);
        crumb.label = if lbl.is_empty() { "...".into() } else { lbl };
    }
    page.filters = std::mem::take(&mut page.filters)
        .into_iter()
        .take(16)
        .map(sanitize_filter_selection)
        .collect();
    finalize_page_entries(&mut page.entries)
}

fn finalize_page_entries(entries: &mut Vec<SourceEntry>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut total = 0usize;
    for mut entry in entries.drain(..) {
        if entry.id.is_empty() || entry.id.len() > 4096 || !seen.insert(entry.id.clone()) {
            continue;
        }
        entry.name = clean_host_text(&entry.name, 240);
        if entry.name.is_empty() {
            entry.name = clean_host_text(&entry.id, 120);
        }
        entry.subtitle = entry
            .subtitle
            .take()
            .map(|s| clean_host_text(&s, 240))
            .filter(|s| !s.is_empty());
        entry.badge = entry
            .badge
            .take()
            .map(|b| clean_host_text(&b, crate::route::MAX_BADGE_BYTES))
            .and_then(|b| crate::route::sanitize_badge(&b));
        entry.description = entry
            .description
            .take()
            .map(|d| clean_host_text(&d, 512))
            .filter(|d| !d.is_empty());
        entry.duration = entry
            .duration
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.min(604_800.0));
        entry.watched_ratio = entry
            .watched_ratio
            .filter(|r| r.is_finite())
            .map(|r| r.clamp(0.0, 1.0));
        if entry.kind != SourceEntryKind::Folder {
            entry.playable_folder = false;
        }
        if !entry.actions.is_empty() {
            let mut action_ids = BTreeSet::new();
            let mut valid_actions = Vec::with_capacity(3);
            for mut act in entry.actions.drain(..) {
                if valid_actions.len() >= 3 {
                    break;
                }
                if !is_valid_id(&act.id) || !action_ids.insert(act.id.clone()) {
                    continue;
                }
                act.label = clean_host_text(&act.label, 120);
                if act.label.is_empty() {
                    continue;
                }
                if act.icon.as_deref().is_some_and(|ic| !is_valid_id(ic)) {
                    act.icon = None;
                }
                valid_actions.push(act);
            }
            entry.actions = valid_actions;
        }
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
        BrowseKind::WatchlaterRoot { .. } | BrowseKind::Watchlater { .. } => {
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                for item in list {
                    push_cid(
                        item.get("bvid").and_then(Value::as_str),
                        item.get("cid").and_then(Value::as_u64),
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
        BrowseKind::UgcSeasonView { .. } => {
            if let Some(sections) = data
                .pointer("/ugc_season/sections")
                .and_then(Value::as_array)
            {
                for sec in sections {
                    if let Some(eps) = sec.get("episodes").and_then(Value::as_array) {
                        for ep in eps {
                            push_cid(
                                ep.get("bvid").and_then(Value::as_str),
                                ep.get("cid").and_then(Value::as_u64),
                            );
                        }
                    }
                }
            }
        }
        BrowseKind::Medialist { .. } => {
            if let Some(list) = data.get("media_list").and_then(Value::as_array) {
                for item in list {
                    let bvid = item
                        .get("bv_id")
                        .or_else(|| item.get("bvid"))
                        .and_then(Value::as_str);
                    let first_cid = item
                        .get("pages")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(|p| p.get("id").or_else(|| p.get("cid")))
                        .and_then(Value::as_u64);
                    push_cid(bvid, first_cid);
                }
            }
        }
        BrowseKind::History { .. } => {
            if let Some(list) = data.get("list").and_then(Value::as_array) {
                for item in list {
                    let hist = item.get("history").unwrap_or(&Value::Null);
                    let business = hist.get("business").and_then(Value::as_str).unwrap_or("");
                    let cid = hist.get("cid").and_then(Value::as_u64).unwrap_or(0);
                    let key = match business {
                        "cheese" => match hist
                            .get("epid")
                            .and_then(Value::as_u64)
                            .filter(|&v| v > 0)
                            .or_else(|| {
                                item.get("uri")
                                    .and_then(Value::as_str)
                                    .and_then(extract_ep_from_uri)
                            }) {
                            Some(ep) => format!("cheese:ep:{ep}"),
                            None => continue,
                        },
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
