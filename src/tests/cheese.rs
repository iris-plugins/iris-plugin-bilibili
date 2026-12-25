//! Comprehensive unit tests for B站课堂 (`src/cheese.rs`), owned by `wt-cheese`.
//! Note: use `crate::cheese::*` (as `super::cheese` refers to this test submodule `tests::cheese`).

use std::path::Path;

use crate::{
    auth::{Preferences, StoredSession},
    cheese::{
        CheeseCourseCard, CheeseEpisodeAccess, cheese_api_headers, cheese_category_url,
        cheese_fav_url, cheese_home_url, cheese_hot_url, cheese_media_headers, cheese_paid_url,
        cheese_playurl_url, cheese_referer_ep, cheese_referer_season, cheese_search_url,
        cheese_season_v2_url_by_ep, cheese_season_v2_url_by_season, cheese_space_url,
        course_card_to_entry, parse_cheese_category_page, parse_cheese_fav_page,
        parse_cheese_home_page, parse_cheese_hot_page, parse_cheese_paid_page,
        parse_cheese_playurl, parse_cheese_search_page, parse_cheese_season_directory,
        parse_cheese_season_outline, parse_cheese_space_page, select_cheese_episode_meta,
    },
    route::{FolderNode, FolderRoute, MAX_BADGE_BYTES, MAX_FOLDER_ID_BYTES},
};
use iris_plugin_sdk::api::{
    SourceEntryKind, SourceErrorKind, v2::source::SourcePage, v2::stream::StreamSource,
};
use serde_json::{Value, json};

/// Loads a captured live JSON fixture from `../fixtures/<name>` (captured in Phase 2A),
/// falling back to an authentic inline payload if run in an isolated CI checkout without `../fixtures`.
fn load_cheese_fixture(filename: &str, fallback: Value) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(filename);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("failed to parse fixture {}: {e}", path.display()))
    } else {
        fallback
    }
}

fn is_valid_action_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn has_bidi_or_bom(s: &str) -> bool {
    s.chars().any(|ch| {
        matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
    })
}

fn assert_host_page_invariants(page: &SourcePage) {
    assert!(
        !page.title.trim().is_empty() && !has_bidi_or_bom(&page.title),
        "page title must be non-blank and bidi/BOM-free: {:?}",
        page.title
    );
    if let Some(ref fid) = page.folder_id {
        assert!(!fid.is_empty() && fid.len() <= MAX_FOLDER_ID_BYTES);
    }
    if let Some(ref next) = page.next_page {
        assert!(
            !next.trim().is_empty(),
            "next_page must never be empty string"
        );
    }
    assert!(page.breadcrumbs.len() <= 16);
    for crumb in &page.breadcrumbs {
        assert!(!crumb.label.trim().is_empty() && crumb.label.len() <= 256);
        assert!(!crumb.label.contains('\n') && !has_bidi_or_bom(&crumb.label));
    }
    for entry in &page.entries {
        assert!(!entry.id.is_empty() && entry.id.len() <= MAX_FOLDER_ID_BYTES);
        assert!(
            !entry.name.trim().is_empty()
                && !entry.name.contains('\n')
                && !has_bidi_or_bom(&entry.name)
        );
        if let Some(ref s) = entry.subtitle {
            assert!(!s.is_empty() && !has_bidi_or_bom(s));
        }
        if let Some(ref b) = entry.badge {
            assert!(
                !b.is_empty()
                    && b.len() <= MAX_BADGE_BYTES
                    && !b.contains('\n')
                    && !has_bidi_or_bom(b),
                "invalid badge {b:?} ({} bytes)",
                b.len()
            );
        }
        if let Some(ref d) = entry.description {
            assert!(!d.is_empty() && d.len() <= 512 && !has_bidi_or_bom(d));
        }
        if let Some(dur) = entry.duration {
            assert!((0.0..=604_800.0).contains(&dur));
        }
        if let Some(r) = entry.watched_ratio {
            assert!((0.0..=1.0).contains(&r));
        }
        assert!(entry.actions.len() <= 3, "inline actions must stay <= 3");
        for act in &entry.actions {
            assert!(
                is_valid_action_id(&act.id),
                "action id {:?} violates is_valid_id (no colons allowed!)",
                act.id
            );
            assert!(!act.label.is_empty() && act.label.len() <= 128);
            if let Some(ref icon) = act.icon {
                assert!(is_valid_action_id(icon));
            }
        }
    }
}

#[test]
fn cheese_url_and_header_builders_match_pugv_endpoints() {
    assert_eq!(
        cheese_home_url(),
        "https://api.bilibili.com/pugv/app/web/v2/zone"
    );
    assert_eq!(
        cheese_category_url(95, 2, 20),
        "https://api.bilibili.com/pugv/app/web/zone/select?classification_id=95&sort_type=-1&ps=20&pn=2"
    );
    assert_eq!(
        cheese_hot_url(0, 1, 20),
        "https://api.bilibili.com/pugv/app/web/season/hot/list?category_id=0&ps=20&pn=1"
    );
    let search_u = cheese_search_url("人像 摄影", 1, 20);
    assert!(search_u.starts_with("https://api.bilibili.com/pugv/app/web/seasonSeek?"));
    assert!(search_u.contains("page=1"));
    assert!(search_u.contains("page_size=20"));
    assert!(search_u.contains("word="));

    assert_eq!(
        cheese_paid_url(1, 20),
        "https://api.bilibili.com/pugv/pay/web/my/paid?pn=1&ps=20"
    );
    assert_eq!(
        cheese_fav_url("293793435", 1, 20),
        "https://api.bilibili.com/pugv/app/web/favorite/page?mid=293793435&pn=1&ps=20&web_location=333.1387"
    );
    assert_eq!(
        cheese_space_url(271970833, 1, 20),
        "https://api.bilibili.com/pugv/app/web/season/page?mid=271970833&pn=1&ps=20"
    );
    assert_eq!(
        cheese_season_v2_url_by_season(367705865),
        "https://api.bilibili.com/pugv/view/web/season/v2?season_id=367705865"
    );
    assert_eq!(
        cheese_season_v2_url_by_ep(2831410),
        "https://api.bilibili.com/pugv/view/web/season/v2?ep_id=2831410"
    );
    assert_eq!(
        cheese_playurl_url(117126845171772, 41092647856, 2831410, 120),
        "https://api.bilibili.com/pugv/player/web/playurl?avid=117126845171772&cid=41092647856&ep_id=2831410&qn=120&fnval=4048&fnver=0&fourk=1"
    );
    assert_eq!(
        cheese_referer_season(367705865),
        "https://www.bilibili.com/cheese/play/ss367705865"
    );
    assert_eq!(
        cheese_referer_ep(2831410),
        "https://www.bilibili.com/cheese/play/ep2831410"
    );

    let session = StoredSession::default();
    let api_hdrs = cheese_api_headers(&session, &cheese_referer_season(367705865));
    assert!(
        api_hdrs
            .iter()
            .any(|(k, v)| k == "Referer" && v == "https://www.bilibili.com/cheese/play/ss367705865")
    );
    let media_hdrs = cheese_media_headers(2831410);
    assert!(
        media_hdrs
            .iter()
            .any(|(k, v)| k == "Referer" && v == "https://www.bilibili.com/cheese/play/ep2831410")
    );
}

#[test]
fn home_page_parses_zone_v2_deduplicates_seasons_and_avoids_banner_id_trap() {
    let fixture = load_cheese_fixture(
        "cheese_zone_v2.json",
        json!({
            "code": 0,
            "data": {
                "buy_count": 3,
                "fav_count": 5,
                "navigation_bar": [
                    {"id": -1, "name": "全部分类", "type": 0},
                    {"id": 95, "name": "通识科普", "sub_list": [{"id": 142, "name": "人文历史", "type": 2}], "type": 1}
                ],
                "boutique_season": {
                    "cards": [{
                        "id": 1782127,
                        "season_id": 367705865,
                        "title": "氛围感人像实战指南",
                        "subtitle": "从入门到出片",
                        "cover": "https://archive.biliimg.com/bfs/archive/test.jpg",
                        "ep_count": 15,
                        "ep_count_show": "共15课时",
                        "price_format": "398",
                        "coupon_price_format": "199",
                        "coupon_price_format_show": "券后 199 元起",
                        "stat": {"view": 15200}
                    }]
                },
                "classification_list": [{
                    "id": 95,
                    "name": "通识科普",
                    "card_list": [{
                        "seasonId": 720320633,
                        "title": "程乐松的哲学课",
                        "cover": "https://archive.biliimg.com/bfs/archive/p.jpg",
                        "price_format": "258",
                        "price_format_show": "258 元",
                        "stat": {"view": 37213}
                    }]
                }],
                "rank": {
                    "items": [{
                        "oid": 776311500,
                        "title": "柴荣老师28考研英语全年班",
                        "cover": "https://archive.biliimg.com/bfs/archive/r.jpg",
                        "link": "https://www.bilibili.com/cheese/play/ss776311500",
                        "update_info": "共395课时"
                    }]
                },
                "timeline": [{
                    "preview_id": 99,
                    "released": false,
                    "season_id": 0,
                    "title": "未上线预约课"
                }]
            }
        }),
    );

    // Anonymous view: omits CheesePaid / CheeseFav, exposes auth_hint + hot + categories + courses.
    let anon_page = parse_cheese_home_page("cheese", &fixture, false).expect("anon home page");
    assert_host_page_invariants(&anon_page);
    assert!(!anon_page.authenticated);
    assert!(anon_page.auth_hint.is_some());
    assert!(
        !anon_page.entries.iter().any(
            |e| FolderRoute::decode(&e.id).is_some_and(|r| r.leaf() == &FolderNode::CheesePaid)
        )
    );

    // Authenticated view: prepends CheesePaid & CheeseFav quick folders at top.
    let auth_page = parse_cheese_home_page("cheese", &fixture, true).expect("auth home page");
    assert_host_page_invariants(&auth_page);
    assert!(auth_page.authenticated);
    assert!(auth_page.auth_hint.is_none());

    let decoded_nodes: Vec<FolderNode> = auth_page
        .entries
        .iter()
        .filter_map(|e| FolderRoute::decode(&e.id).map(|r| r.leaf().clone()))
        .collect();
    assert!(decoded_nodes.contains(&FolderNode::CheesePaid));
    assert!(decoded_nodes.contains(&FolderNode::CheeseFav));
    assert!(decoded_nodes.contains(&FolderNode::CheeseHot { category_id: 0 }));
    assert!(decoded_nodes.iter().any(
        |n| matches!(n, FolderNode::CheeseCategory { classification_id } if *classification_id > 0)
    ));

    // Trap 1 check: `boutique_season.cards[0]` has marketing `id: 1782127` AND `season_id: 367705865`.
    // Must extract `367705865` (never `1782127`) and never include `season_id == 0` reservation cards!
    assert!(decoded_nodes.contains(&FolderNode::CheeseSeason {
        season_id: 367705865
    }));
    assert!(!decoded_nodes.contains(&FolderNode::CheeseSeason { season_id: 1782127 }));
    assert!(!decoded_nodes.contains(&FolderNode::CheeseSeason { season_id: 0 }));
    // `classification_list.card_list` camelCase `seasonId` and `rank.items` `oid` must also parse:
    assert!(decoded_nodes.contains(&FolderNode::CheeseSeason {
        season_id: 720320633
    }));
    assert!(decoded_nodes.contains(&FolderNode::CheeseSeason {
        season_id: 776311500
    }));

    // Navigation folders must be `playable_folder: false`; course folders must be `playable_folder: true`.
    for entry in &auth_page.entries {
        let route = FolderRoute::decode(&entry.id).expect("valid route");
        match route.leaf() {
            FolderNode::CheeseSeason { .. } => assert!(entry.playable_folder),
            _ => assert!(!entry.playable_folder),
        }
    }
}

#[test]
fn category_hot_and_search_pages_handle_camelcase_hot_keys_and_em_tags() {
    let _classifications = load_cheese_fixture(
        "cheese_classifications.json",
        json!({"code": 0, "data": {"classification_list": [{"id": 95, "name": "通识科普"}]}}),
    );
    let zone_select = load_cheese_fixture(
        "cheese_zone_select.json",
        json!({
            "code": 0,
            "data": {
                "items": [{
                    "seasonId": 603491682,
                    "title": "陈怀安资料实战500题",
                    "subtitle": "资料实战500题",
                    "cover": "https://archive.biliimg.com/bfs/archive/c.jpg",
                    "ep_count": 20,
                    "ep_count_show": "共20课时",
                    "price_format": "17.32",
                    "price_format_show": "17.32 元",
                    "stat": {"view": 123474}
                }],
                "page": {"next": true, "num": 1, "size": 5, "total": 100}
            }
        }),
    );

    let cat_route = FolderRoute::root(
        FolderNode::CheeseCategory {
            classification_id: -1,
        },
        "分类 · 全部",
    );
    let cat_page =
        parse_cheese_category_page("cheese", &cat_route, 1, None, &zone_select).expect("cat page");
    assert_host_page_invariants(&cat_page);
    assert_eq!(cat_page.folder_id, cat_route.page_folder_id());
    assert_eq!(cat_page.parent_id, None);
    assert_eq!(cat_page.breadcrumbs.len(), 1);
    assert_eq!(cat_page.next_page.as_deref(), Some("2"));
    assert!(!cat_page.entries.is_empty());
    let first_child_route =
        FolderRoute::decode(&cat_page.entries[0].id).expect("depth-2 child route");
    assert_eq!(first_child_route.depth(), 2);
    assert_eq!(
        first_child_route.parent_id().as_deref(),
        Some(cat_route.raw_folder_id())
    );

    // Subfolder search (`query: Some(...)`) must filter entries while preserving `folder_id` & `breadcrumbs`.
    let cat_filtered = parse_cheese_category_page(
        "cheese",
        &cat_route,
        1,
        Some("__nonexistent_course_kw__"),
        &zone_select,
    )
    .expect("filtered cat page");
    assert_eq!(cat_filtered.folder_id, cat_route.page_folder_id());
    assert_eq!(cat_filtered.breadcrumbs.len(), 1);
    assert!(cat_filtered.entries.is_empty());

    // Hot ranklist uses `season_title`, `season_cover`, `stat_view`, `up_name`, and has no `page` cursor.
    let hot_json = load_cheese_fixture(
        "cheese_hot_list.json",
        json!({
            "code": 0,
            "data": {
                "category_id": 0,
                "season_hot_list": [{
                    "season_id": 776311500,
                    "season_title": "柴荣老师28考研英语全年班",
                    "season_cover": "https://archive.biliimg.com/bfs/archive/h.jpg",
                    "ep_count": 395,
                    "hot_rank": 1,
                    "stat_view": 89001,
                    "up_name": "柴荣老师"
                }]
            }
        }),
    );
    let hot_route = FolderRoute::root(FolderNode::CheeseHot { category_id: 0 }, "课堂热门榜");
    let hot_page =
        parse_cheese_hot_page("cheese", &hot_route, 1, None, &hot_json).expect("hot page");
    assert_host_page_invariants(&hot_page);
    assert_eq!(hot_page.next_page, None);
    assert!(hot_page.entries[0].name.contains("柴荣老师"));
    assert_eq!(hot_page.entries[0].badge.as_deref(), Some("TOP 1"));
    assert!(
        hot_page.entries[0]
            .subtitle
            .as_deref()
            .is_some_and(|s| s.contains("柴荣老师"))
    );

    // Search (`seasonSeek`) wraps keywords in `<em class="keyword">...</em>` and uses `seasonId`.
    let seek_json = load_cheese_fixture(
        "cheese_seek.json",
        json!({
            "code": 0,
            "data": {
                "items": [
                    {
                        "seasonId": 698306867,
                        "title": "教你玩转app_log",
                        "cover": "https://archive.biliimg.com/bfs/archive/s1.jpg",
                        "price_format": "999999",
                        "up_name": "颐安教剪辑",
                        "ep_count": 8
                    },
                    {
                        "seasonId": 540039168,
                        "title": "【上新5折】林海音的人像<em class=\"keyword\">摄影</em>实战课",
                        "cover": "https://archive.biliimg.com/bfs/archive/s2.jpg",
                        "price_format": "199",
                        "price_format_show": "199 元",
                        "up_name": "林海音",
                        "ep_count": 16
                    }
                ],
                "page": {"next": true, "num": 1, "size": 5, "total": 885}
            }
        }),
    );
    let search_page =
        parse_cheese_search_page("cheese", "摄影", 1, &seek_json).expect("cheese search");
    assert_host_page_invariants(&search_page);
    assert_eq!(search_page.folder_id, None);
    assert_eq!(search_page.next_page.as_deref(), Some("2"));
    assert!(
        search_page
            .entries
            .iter()
            .all(|e| !e.name.contains("<em") && !e.name.contains("</em>")),
        "HTML highlight tags must be stripped from seasonSeek titles"
    );
    // Placeholder `"999999"` price must not leak as a literal price badge.
    assert!(
        search_page
            .entries
            .iter()
            .all(|e| e.badge.as_deref().is_none_or(|b| !b.contains("999999")))
    );
}

#[test]
fn paid_fav_and_space_pages_preserve_progress_auth_errors_and_ancestry() {
    let paid_route = FolderRoute::shorthand(FolderNode::CheesePaid);
    let unauth_json = json!({"code": -401, "message": "非法访问"});
    let err = parse_cheese_paid_page("cheese", &paid_route, 1, None, &unauth_json)
        .expect_err("must fail on -401");
    assert!(err.contains("登录"));

    let paid_json = json!({
        "code": 0,
        "data": {
            "total": 25,
            "data": [
                {
                    "id": 367705865,
                    "title": "人像摄影实战课",
                    "sub_title": "从入门到出片",
                    "cover": "//archive.biliimg.com/bfs/archive/p1.jpg",
                    "update_info": "已完结 · 共15课时",
                    "status": 0,
                    "is_expired": false,
                    "up_mid": 123456,
                    "up_name": "摄影师A",
                    "user_progress": {"last_ep_id": 2831410, "last_ep_index": 4, "last_time": 120}
                },
                {
                    "id": 1459,
                    "title": "政治学通识课",
                    "sub_title": "通识系列",
                    "cover": "http://archive.biliimg.com/bfs/archive/p2.jpg",
                    "update_info": "共23课时",
                    "status": 0,
                    "is_expired": false,
                    "user_progress": {"last_time": -1}
                },
                {
                    "id": 9999,
                    "title": "已下架失效课",
                    "status": -3
                }
            ]
        }
    });

    let paid_page =
        parse_cheese_paid_page("cheese", &paid_route, 1, None, &paid_json).expect("paid page");
    assert_host_page_invariants(&paid_page);
    assert_eq!(paid_page.folder_id.as_deref(), Some("cheese:paid"));
    assert_eq!(paid_page.entries.len(), 2, "status == -3 must be skipped");
    assert_eq!(paid_page.next_page.as_deref(), Some("2"));
    assert!(
        paid_page.entries[0]
            .subtitle
            .as_deref()
            .is_some_and(|s| s.contains("已学至第4集"))
    );
    assert!(
        paid_page.entries[0]
            .actions
            .iter()
            .any(|a| a.id == "open_space_123456")
    );
    assert!(
        paid_page.entries[1]
            .subtitle
            .as_deref()
            .is_some_and(|s| s.contains("已学完"))
    );
    assert_eq!(paid_page.entries[1].watched_ratio, Some(1.0));

    // Space -> SpaceCheese -> CheeseSeason depth-3 ancestry check
    let space_route = FolderRoute::root(FolderNode::Space { mid: 271970833 }, "颉斌斌老师")
        .child(FolderNode::SpaceCheese { mid: 271970833 }, "TA的课堂");
    let space_json = json!({
        "code": 0,
        "data": {
            "items": [{
                "season_id": 164438922,
                "title": "28考研英语早鸟班",
                "subtitle": "核心语法精讲",
                "cover": "https://archive.biliimg.com/bfs/archive/k.jpg",
                "ep_count": 199,
                "status": "已更新199课时",
                "play": 21367
            }],
            "page": {"pn": 1, "ps": 20, "total": 1}
        }
    });
    let sp_page = parse_cheese_space_page("recommend", &space_route, 1, None, &space_json)
        .expect("space cheese page");
    assert_host_page_invariants(&sp_page);
    assert_eq!(sp_page.breadcrumbs.len(), 2);
    assert!(sp_page.parent_id.is_some());
    let child_course = FolderRoute::decode(&sp_page.entries[0].id).expect("depth-3 course route");
    assert_eq!(child_course.depth(), 3);

    let fav_route = FolderRoute::shorthand(FolderNode::CheeseFav);
    let fav_page =
        parse_cheese_fav_page("cheese", &fav_route, 1, None, &space_json).expect("fav page");
    assert_host_page_invariants(&fav_page);
    assert_eq!(fav_page.entries[0].badge.as_deref(), Some("已收藏"));
}

#[test]
fn season_outline_and_directory_handle_trial_statuses_empty_sec0_and_ep_catalogue() {
    // 1. Single-section course with status 1 (Full Trial), 2 (Locked Paid), and 3 (Partial Preview)
    let ss367_json = load_cheese_fixture(
        "cheese_season_v2_ss367705865.json",
        json!({
            "code": 0,
            "data": {
                "season_id": 367705865,
                "title": "氛围感人像实战指南",
                "subtitle": "人像摄影体系",
                "cover": "https://archive.biliimg.com/bfs/archive/c.jpg",
                "up_info": {"mid": 1001, "uname": "摄影讲师"},
                "payment": {"price": 398.0, "price_format": "398", "price_unit": "元"},
                "user_status": {"payed": 0},
                "sections": [{
                    "id": 1,
                    "title": "默认章节",
                    "section_type": 1,
                    "episodes": [
                        {"id": 2831410, "aid": 117126845171772u64, "cid": 41092647856u64, "index": 1, "title": "先导课", "duration": 187, "status": 1, "playable": true, "play_way": 1, "label": "全集试看", "watched": false, "watchedHistory": 90},
                        {"id": 2832255, "aid": 117126861949080u64, "cid": 41093499567u64, "index": 2, "title": "审美构建", "duration": 1527, "status": 2, "playable": false, "play_way": 1, "watched": false, "watchedHistory": 0},
                        {"id": 2832258, "aid": 117126861948993u64, "cid": 41093565400u64, "index": 5, "title": "光线运用", "duration": 1204, "status": 3, "playable": true, "play_way": 1, "label": "部分试看", "watched": false, "watchedHistory": 0}
                    ]
                }]
            }
        }),
    );

    let outline_367 = parse_cheese_season_outline(&ss367_json).expect("ss367 outline");
    assert_eq!(outline_367.season_id, 367705865);
    assert_eq!(outline_367.sections.len(), 1);
    let ep_trial = outline_367
        .episodes
        .iter()
        .find(|e| e.ep_id == 2831410)
        .expect("ep2831410");
    assert_eq!(ep_trial.access, CheeseEpisodeAccess::Full);
    let ep_locked = outline_367
        .episodes
        .iter()
        .find(|e| e.ep_id == 2832255)
        .expect("ep2832255");
    assert_eq!(ep_locked.access, CheeseEpisodeAccess::LockedPaid);
    let ep_preview = outline_367
        .episodes
        .iter()
        .find(|e| e.ep_id == 2832258)
        .expect("ep2832258");
    assert_eq!(ep_preview.access, CheeseEpisodeAccess::PartialPreview);

    let route_367 = FolderRoute::shorthand(FolderNode::CheeseSeason {
        season_id: 367705865,
    });
    let dir_367 =
        parse_cheese_season_directory("cheese", &route_367, None, &ss367_json).expect("dir 367");
    assert_host_page_invariants(&dir_367);
    assert_eq!(dir_367.folder_id.as_deref(), Some("cheese:ss:367705865"));
    assert!(
        dir_367
            .entries
            .iter()
            .any(|e| e.id == "cheese:ep:2831410" && e.badge.as_deref() == Some("全集试看"))
    );
    assert!(
        dir_367
            .entries
            .iter()
            .any(|e| e.id == "cheese:ep:2832255" && e.badge.as_deref() == Some("需购买"))
    );
    assert!(
        dir_367
            .entries
            .iter()
            .any(|e| e.id == "cheese:ep:2832258" && e.badge.as_deref() == Some("部分试看"))
    );

    // 2. Multi-section course with empty `sections[0]` ("默认章节", 0 episodes) -> `ss164438922`
    let ss164_json = load_cheese_fixture(
        "cheese_season_v2_ss164438922_empty_sec0.json",
        json!({
            "code": 0,
            "data": {
                "season_id": 164438922,
                "title": "28考研英语早鸟班",
                "subtitle": "核心语法",
                "cover": "https://archive.biliimg.com/bfs/archive/k.jpg",
                "up_info": {"mid": 271970833, "uname": "颉斌斌老师"},
                "payment": {"price": 0.0, "price_format": "0", "price_unit": "元"},
                "user_status": {"payed": 0},
                "sections": [
                    {"id": 10, "title": "默认章节", "section_type": 1, "episodes": []},
                    {"id": 11, "title": "【必修课】核心语法精讲突破", "section_type": 0, "episodes": [
                        {"id": 2705373, "aid": 116904379353738u64, "cid": 39868435207u64, "index": 1, "title": "导学课", "duration": 2465, "status": 1, "playable": true, "play_way": 1, "label": "全集试看"}
                    ]},
                    {"id": 12, "title": "【选修课】核心词汇精讲", "section_type": 0, "episodes": [
                        {"id": 2705999, "aid": 116904379353799u64, "cid": 39868435299u64, "index": 2, "title": "词根词缀法", "duration": 1800, "status": 2, "playable": false, "play_way": 1}
                    ]}
                ]
            }
        }),
    );

    let outline_164 = parse_cheese_season_outline(&ss164_json).expect("ss164 outline");
    assert_eq!(outline_164.price_label.as_deref(), Some("免费"));
    assert!(
        outline_164.sections.iter().all(|s| !s.episodes.is_empty()),
        "empty sections[0] '默认章节' must be skipped"
    );
    assert!(outline_164.sections.len() >= 2);

    let route_164 = FolderRoute::root(
        FolderNode::CheeseSeason {
            season_id: 164438922,
        },
        "早鸟班",
    );
    let dir_164 =
        parse_cheese_season_directory("cheese", &route_164, None, &ss164_json).expect("dir 164");
    assert_host_page_invariants(&dir_164);
    // First entry must be "全部课时" (`CheeseSection { section_id: 0 }`, `playable_folder: true`).
    let all_sec_route = FolderRoute::decode(&dir_164.entries[0].id).expect("all lessons route");
    assert_eq!(
        all_sec_route.leaf(),
        &FolderNode::CheeseSection {
            season_id: 164438922,
            section_id: 0
        }
    );
    assert!(dir_164.entries[0].playable_folder);

    // Drilling into a specific section folder lists that section's episodes with 2-crumb ancestry.
    let sec1_route = FolderRoute::decode(&dir_164.entries[1].id).expect("section 1 route");
    let sec1_page = parse_cheese_season_directory("cheese", &sec1_route, None, &ss164_json)
        .expect("sec1 directory");
    assert_host_page_invariants(&sec1_page);
    assert_eq!(sec1_page.breadcrumbs.len(), 2);
    assert!(
        sec1_page
            .entries
            .iter()
            .all(|e| e.kind == SourceEntryKind::Video && e.id.starts_with("cheese:ep:"))
    );

    // Searching inside `CheeseSeason` searches across ALL sections!
    let search_in_164 =
        parse_cheese_season_directory("cheese", &route_164, Some("词汇"), &ss164_json)
            .expect("in-season search");
    assert_host_page_invariants(&search_in_164);
    assert_eq!(search_in_164.folder_id, route_164.page_folder_id());
    assert!(!search_in_164.entries.is_empty());
    assert!(
        search_in_164
            .entries
            .iter()
            .all(|e| e.kind == SourceEntryKind::Video)
    );

    // 3. Single default section + `ep_catalogue` 1-based range slicing (`ss556` + 65-lesson expansion)
    let mut ss556_json = load_cheese_fixture(
        "cheese_season_v2_ss556_catalogue.json",
        json!({
            "code": 0,
            "data": {
                "season_id": 556,
                "title": "法语0-B2高级班",
                "subtitle": "零基础直达B2",
                "cover": "https://archive.biliimg.com/bfs/archive/f.jpg",
                "up_info": {"mid": 888, "uname": "法语老师"},
                "payment": {"price": 1999.0, "price_format": "1999", "price_unit": "B币"},
                "user_status": {"payed": 0},
                "ep_catalogue": [
                    {"index": 1, "title": "1-50", "start_ep_index": 1, "end_ep_index": 50},
                    {"index": 2, "title": "51-100", "start_ep_index": 51, "end_ep_index": 100}
                ],
                "sections": [{"id": 77, "title": "默认章节", "section_type": 1, "episodes": []}]
            }
        }),
    );
    // Populate 65 episodes so both `1-50` and `51-100` catalogue ranges slice non-empty groups and `total > 40`.
    let synthetic_eps: Vec<Value> = (1..=65u64)
        .map(|i| {
            json!({
                "id": 500_000 + i,
                "aid": 900_000 + i,
                "cid": 800_000 + i,
                "index": i,
                "title": format!("法语精讲 第{i}课"),
                "duration": 900,
                "status": if i <= 2 { 1 } else { 2 },
                "playable": i <= 2,
                "play_way": 1
            })
        })
        .collect();
    ss556_json["data"]["sections"][0]["episodes"] = Value::Array(synthetic_eps);

    let outline_556 = parse_cheese_season_outline(&ss556_json).expect("ss556 outline");
    assert_eq!(outline_556.sections.len(), 2);
    assert_eq!(outline_556.sections[0].section_id, 1_000_001);
    assert_eq!(outline_556.sections[0].episodes.len(), 50);
    assert_eq!(outline_556.sections[1].section_id, 1_000_002);
    assert_eq!(outline_556.sections[1].episodes.len(), 15);

    let route_556 = FolderRoute::shorthand(FolderNode::CheeseSeason { season_id: 556 });
    let dir_556 =
        parse_cheese_season_directory("cheese", &route_556, None, &ss556_json).expect("dir 556");
    assert_host_page_invariants(&dir_556);
    // Because 65 > 40, only "全部课时" + 2 range folders are shown at top level (no inline 65-item flood).
    assert_eq!(dir_556.entries.len(), 3);
    assert!(
        dir_556
            .entries
            .iter()
            .all(|e| e.kind == SourceEntryKind::Folder && e.playable_folder)
    );
}

#[test]
fn playurl_supports_dash_mp4_preview_variants_locked_403_and_large_playlist_windowing() {
    let ss367_json = load_cheese_fixture(
        "cheese_season_v2_ss367705865.json",
        json!({
            "code": 0,
            "data": {
                "season_id": 367705865,
                "title": "氛围感人像实战指南",
                "subtitle": "人像摄影",
                "cover": "https://archive.biliimg.com/bfs/archive/c.jpg",
                "up_info": {"mid": 1001, "uname": "摄影讲师"},
                "payment": {"price": 398.0, "price_format": "398", "price_unit": "元"},
                "user_status": {"payed": 0},
                "sections": [{
                    "id": 1,
                    "title": "默认章节",
                    "section_type": 1,
                    "episodes": [
                        {"id": 2831410, "aid": 117126845171772u64, "cid": 41092647856u64, "index": 1, "title": "先导课", "duration": 187, "status": 1, "playable": true, "play_way": 1, "label": "全集试看"},
                        {"id": 2832255, "aid": 117126861949080u64, "cid": 41093499567u64, "index": 2, "title": "审美构建", "duration": 1527, "status": 2, "playable": false, "play_way": 1},
                        {"id": 2832258, "aid": 117126861948993u64, "cid": 41093565400u64, "index": 5, "title": "光线运用", "duration": 1204, "status": 3, "playable": true, "play_way": 1, "label": "部分试看"}
                    ]
                }]
            }
        }),
    );
    let outline = parse_cheese_season_outline(&ss367_json).expect("outline");
    let prefs = Preferences::default();
    let session = StoredSession::default();

    // 1. Folder play (`target_ep: None`) picks first playable episode & satisfies Host Invariant #1!
    let (meta_trial, chosen_trial) =
        select_cheese_episode_meta(&outline, None, None, "cheese").expect("select folder default");
    assert_eq!(chosen_trial.ep_id, 2831410);
    assert!(meta_trial.is_cheese);
    assert_eq!(meta_trial.season_id, Some(367705865));
    assert_eq!(
        meta_trial.directory_folder_id.as_deref(),
        Some("cheese:ss:367705865")
    );
    assert_eq!(meta_trial.entry_id, "cheese:ep:2831410");

    let dash_json = load_cheese_fixture(
        "cheese_playurl_dash_ep2831410.json",
        json!({
            "code": 0,
            "message": "success",
            "data": {
                "is_preview": 0,
                "quality": 120,
                "dash": {
                    "duration": 187,
                    "video": [
                        {"id": 120, "codecid": 7, "codecs": "avc1.640034", "bandwidth": 11670924, "base_url": "https://upos-sz-mirrorcos.bilivideo.com/v120.m4s"},
                        {"id": 80, "codecid": 7, "codecs": "avc1.640028", "bandwidth": 3000000, "base_url": "https://upos-sz-mirrorcos.bilivideo.com/v80.m4s"}
                    ],
                    "audio": [
                        {"id": 30280, "bandwidth": 192000, "base_url": "https://upos-sz-mirrorcos.bilivideo.com/a192.m4s"}
                    ]
                }
            }
        }),
    );

    let (dash_media, is_preview) =
        parse_cheese_playurl(&dash_json, &meta_trial, None, &prefs, &session).expect("dash media");
    assert!(!is_preview);
    assert_eq!(
        dash_media.stream.entry_id.as_deref(),
        Some("cheese:ep:2831410")
    );
    assert!(
        dash_media
            .playlist
            .iter()
            .any(|p| p.entry_id == "cheese:ep:2831410"),
        "playable_folder Invariant #1: resolved entry_id MUST exist in ResolvedMedia.playlist"
    );
    assert!(!dash_media.stream.audio_tracks.is_empty());
    match &dash_media.stream.source {
        StreamSource::DirectHttp { primary, .. } => {
            assert!(
                primary.headers.iter().any(|(k, v)| k == "Referer"
                    && v == "https://www.bilibili.com/cheese/play/ep2831410")
            );
        }
        other => panic!("expected DirectHttp, got {other:?}"),
    }

    // Host Invariant #2: `requested_variant` threads through to DASH stream selection.
    if dash_media
        .stream
        .variants
        .iter()
        .any(|v| v.id == "v.80.avc")
    {
        let (switched, _) =
            parse_cheese_playurl(&dash_json, &meta_trial, Some("v.80.avc"), &prefs, &session)
                .expect("switched dash variant");
        assert_eq!(switched.stream.active_variant.as_deref(), Some("v.80.avc"));
    }

    // 2. Partial Preview (`status == 3`, `is_preview == 1`, `durls` + `durl` MP4 without `dash`)
    let (meta_prev, _) = select_cheese_episode_meta(&outline, Some(2832258), None, "cheese")
        .expect("select preview ep");
    let prev_json = load_cheese_fixture(
        "cheese_playurl_preview_ep2832258.json",
        json!({
            "code": 0,
            "message": "success",
            "data": {
                "is_preview": 1,
                "type": "MP4",
                "quality": 80,
                "durl": [{"url": "https://upos-sz-mirrorcos.bilivideo.com/p80.mp4", "length": 299990}],
                "durls": [
                    {"quality": 120, "durl": [{"url": "https://upos-sz-mirrorhw.bilivideo.com/p120.mp4", "length": 299990}]},
                    {"quality": 116, "durl": [{"url": "https://upos-sz-estgcos.bilivideo.com/p116.mp4", "length": 299990}]}
                ]
            }
        }),
    );
    let (prev_media, prev_flag) =
        parse_cheese_playurl(&prev_json, &meta_prev, None, &prefs, &session)
            .expect("preview mp4 media");
    assert!(
        prev_flag,
        "status=3 partial preview must return is_preview=true"
    );
    assert_eq!(
        prev_media.stream.entry_id.as_deref(),
        Some("cheese:ep:2832258")
    );
    assert!(prev_media.stream.variants.len() >= 2);
    assert_eq!(prev_media.stream.active_variant.as_deref(), Some("mp4.120"));
    match &prev_media.stream.source {
        StreamSource::DirectHttp {
            primary,
            fallback_urls,
            identity,
        } => {
            assert!(
                fallback_urls.is_empty() && identity.is_none(),
                "RemoteFactory::direct rejects non-empty fallback_urls when identity is None"
            );
            assert!(
                primary.headers.iter().any(|(k, v)| k == "Referer"
                    && v == "https://www.bilibili.com/cheese/play/ep2832258")
            );
        }
        other => panic!("expected DirectHttp for MP4 preview, got {other:?}"),
    }

    let (prev_switched, _) =
        parse_cheese_playurl(&prev_json, &meta_prev, Some("mp4.116"), &prefs, &session)
            .expect("switch preview mp4 variant");
    assert_eq!(
        prev_switched.stream.active_variant.as_deref(),
        Some("mp4.116")
    );

    // 3. Locked Paid (`status == 2` -> `SourceErrorKind::Auth` with neutral wording covering logged-out & unpaid)
    let locked_sel_err = select_cheese_episode_meta(&outline, Some(2832255), None, "cheese")
        .expect_err("unpurchased status=2 must fail with Auth");
    assert_eq!(locked_sel_err.kind, SourceErrorKind::Auth);
    assert!(
        locked_sel_err.message.contains("购买") && locked_sel_err.message.contains("登录已购账号"),
        "expected neutral auth wording, got: {}",
        locked_sel_err.message
    );

    let locked_json = load_cheese_fixture(
        "cheese_playurl_locked_ep2832255.json",
        json!({"code": -403, "message": "访问权限不足"}),
    );
    let locked_play_err = parse_cheese_playurl(&locked_json, &meta_trial, None, &prefs, &session)
        .expect_err("-403 playurl must fail with Auth");
    assert_eq!(locked_play_err.kind, SourceErrorKind::Auth);

    // 4. Sliding playlist window on a 650-episode course picking episode #520
    let big_eps: Vec<Value> = (1..=650u64)
        .map(|i| {
            json!({
                "id": 700_000 + i,
                "aid": 800_000 + i,
                "cid": 900_000 + i,
                "index": i,
                "title": format!("韩语0-6级全程班 第{i}讲"),
                "duration": 1200,
                "status": 1,
                "playable": true,
                "play_way": 1
            })
        })
        .collect();
    let big_outline = parse_cheese_season_outline(&json!({
        "code": 0,
        "data": {
            "season_id": 708,
            "title": "韩语0-6级全程班",
            "subtitle": "全程精讲",
            "cover": "https://archive.biliimg.com/bfs/archive/kr.jpg",
            "up_info": {"mid": 777, "uname": "汪波教授"},
            "payment": {"price": 0.0, "price_format": "0"},
            "user_status": {"payed": 1},
            "sections": [{"id": 1, "title": "全部", "section_type": 1, "episodes": big_eps}]
        }
    }))
    .expect("650-ep outline");
    let (big_meta, _) = select_cheese_episode_meta(&big_outline, Some(700_520), None, "cheese")
        .expect("select ep #520");
    assert_eq!(
        big_meta.playlist.len(),
        650,
        "VideoMeta.playlist keeps full 650 lessons for NowPlaying prev/next stepping"
    );
    let (big_media, _) = parse_cheese_playurl(&dash_json, &big_meta, None, &prefs, &session)
        .expect("windowed 650-ep media");
    assert!(big_media.playlist.len() <= 160);
    assert!(
        big_media
            .playlist
            .iter()
            .any(|p| p.entry_id == "cheese:ep:700520"),
        "sliding playlist window MUST contain active episode #520"
    );
    let wire_bytes = serde_json::to_vec(&big_media).expect("serialize").len();
    assert!(
        wire_bytes < 56 * 1024,
        "ResolvedMedia JSON ({wire_bytes} B) must stay well under 64 KiB IPC limit"
    );
}

#[test]
fn course_card_to_entry_strips_bidi_bom_and_clamps_field_budgets() {
    let long_desc = "课程亮点介绍：".repeat(60); // > 1000 UTF-8 bytes
    let card = CheeseCourseCard {
        season_id: 367705865,
        title: "\u{FEFF}人像\u{200E}摄影\u{200F}实战\u{061C}\n指南".into(),
        subtitle: Some("\u{FEFF}共15课时\u{200E} · 1.5万学习".into()),
        badge: Some("\u{FEFF}超长优惠角标测试超过三十二字节上限验证".into()),
        description: Some(format!("\u{200F}{long_desc}")),
        cover: Some("//archive.biliimg.com/bfs/archive/test.jpg".into()),
        up_mid: Some(946974),
        up_name: Some("影视飓风".into()),
    };
    let entry = course_card_to_entry(&card, None);
    assert_eq!(entry.name, "人像摄影实战 指南");
    assert!(
        !entry
            .name
            .chars()
            .any(|c| matches!(c, '\u{061C}' | '\u{200E}'..='\u{200F}' | '\u{FEFF}'))
    );
    let badge = entry.badge.as_deref().expect("clamped badge");
    assert!(badge.len() <= MAX_BADGE_BYTES);
    let desc = entry.description.as_deref().expect("clamped description");
    assert!(desc.len() <= 512);
    assert_eq!(entry.actions.len(), 2);
    assert_eq!(entry.actions[0].id, "open_space_946974");
    assert_eq!(entry.actions[1].id, "copy_link");

    // Also verify `SourcePage.title`, `breadcrumbs`, and `CheesePlayError.message` strip bidi/BOM:
    let search_page = parse_cheese_search_page(
        "cheese",
        "\u{FEFF}摄影\u{200E}",
        1,
        &json!({"code": 0, "data": {"items": [], "page": {"next": false, "num": 1, "size": 20, "total": 0}}}),
    )
    .expect("search page with bidi keyword");
    assert_host_page_invariants(&search_page);
    assert_eq!(search_page.title, "课堂搜索：摄影");

    let parent = FolderRoute::root(FolderNode::CheesePaid, "\u{FEFF}已购\u{200E}课程");
    let course_route = parent.child(
        FolderNode::CheeseSeason { season_id: 901 },
        "\u{200F}测试课",
    );
    let bidi_season_json = json!({
        "code": 0,
        "data": {
            "season_id": 901,
            "title": "\u{FEFF}高阶\u{200E}算法\u{061C}课",
            "subtitle": "\u{200F}系统掌握核心算法",
            "cover": "https://archive.biliimg.com/bfs/archive/a.jpg",
            "up_info": {"mid": 42, "uname": "\u{FEFF}算法讲师"},
            "payment": {"price": 99.0, "price_format": "99"},
            "user_status": {"payed": 0},
            "sections": [{
                "id": 1,
                "title": "\u{FEFF}第一章\u{200E}",
                "section_type": 0,
                "episodes": [{
                    "id": 90101,
                    "aid": 10001,
                    "cid": 20001,
                    "index": 1,
                    "title": "\u{FEFF}复杂度\u{200F}分析",
                    "duration": 600,
                    "status": 2,
                    "playable": false,
                    "play_way": 1
                }]
            }]
        }
    });
    let bidi_dir = parse_cheese_season_directory("cheese", &course_route, None, &bidi_season_json)
        .expect("bidi season directory");
    assert_host_page_invariants(&bidi_dir);
    assert_eq!(bidi_dir.title, "高阶算法课");

    let bidi_outline = parse_cheese_season_outline(&bidi_season_json).expect("bidi outline");
    let bidi_err = select_cheese_episode_meta(&bidi_outline, Some(90101), None, "cheese")
        .expect_err("locked ep");
    assert!(!has_bidi_or_bom(&bidi_err.message));
}
