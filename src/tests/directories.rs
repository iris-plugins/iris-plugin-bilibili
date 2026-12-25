//! Fixture-backed unit tests for hierarchical directories, collections, series, subscribed
//! favorites, watchlater, UP spaces, Bangumi sections/seasons, and Cheese catalog routing
//! (`src/catalog/**`), owned by `wt-catalog`.

use super::*;
use iris_plugin_sdk::api::{SourceEntryKind, is_valid_id, v2::source::SourcePage};
use route::{FolderNode, FolderRoute};
use serde_json::{Value, json};

fn load_fixture_or(name: &str, fallback: Value) -> Value {
    let external = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name);
    if let Ok(raw) = std::fs::read_to_string(&external) {
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("invalid JSON in {name}: {e}"))
    } else {
        fallback
    }
}

fn assert_host_page_contract(page: &SourcePage, expected_folder_id: Option<&str>) {
    assert_eq!(page.folder_id.as_deref(), expected_folder_id);
    if expected_folder_id.is_none() {
        assert!(page.parent_id.is_none());
        assert!(page.breadcrumbs.is_empty());
    } else {
        assert!(!page.breadcrumbs.is_empty());
        assert!(page.breadcrumbs.len() <= 16);
        for crumb in &page.breadcrumbs {
            assert!(!crumb.label.trim().is_empty());
            assert!(crumb.label.len() <= 256);
            assert_ne!(crumb.label, "哔哩哔哩");
        }
    }
    if let Some(cur) = &page.next_page {
        assert!(!cur.is_empty());
        assert!(cur.len() <= 4096);
    }
    for f in &page.filters {
        assert!(is_valid_id(&f.id));
        assert!(
            !f.options
                .iter()
                .any(|o| matches!(o.label.as_str(), "不限" | "全部"))
        );
        if let Some(sel) = &f.selected {
            assert!(
                f.options.iter().any(|o| &o.value == sel),
                "selected {sel} missing from filter {} options",
                f.id
            );
        }
    }
    for entry in &page.entries {
        assert!(!entry.id.is_empty() && entry.id.len() <= 4096);
        assert!(!entry.name.trim().is_empty() && entry.name.len() <= 1024);
        if let Some(b) = &entry.badge {
            assert!(b.len() <= 32, "badge `{b}` exceeds 32 UTF-8 bytes");
        }
        if let Some(r) = entry.watched_ratio {
            assert!((0.0..=1.0).contains(&r));
        }
        if entry.kind != SourceEntryKind::Folder {
            assert!(!entry.playable_folder);
        }
        assert!(entry.actions.len() <= 3);
        for act in &entry.actions {
            assert!(
                is_valid_id(&act.id),
                "invalid EntryActionSpec.id `{}`",
                act.id
            );
            if let Some(ic) = &act.icon {
                assert!(is_valid_id(ic), "invalid EntryActionSpec.icon `{ic}`");
            }
        }
    }
}

fn authed_session() -> auth::StoredSession {
    auth::StoredSession {
        sessdata: "test_sessdata".into(),
        bili_jct: "test_csrf".into(),
        dede_user_id: "293793435".into(),
        buvid3: "test_buvid3".into(),
        ..Default::default()
    }
}

fn ready_wbi() -> auth::WbiKeys {
    auth::WbiKeys {
        img_key: "7cd084941338484aae1ad9425b84077c".into(),
        sub_key: "4932caff0ff746eab6f01bf08b70ac45".into(),
        ..Default::default()
    }
}

#[test]
fn subscribed_collections_and_favorites_filters_handle_type21_type11_and_deleted() {
    let url = catalog::fav_collected_url("293793435", 1);
    assert!(url.contains("ps=20"));
    assert!(url.contains("platform=web"));
    assert!(url.contains("up_mid=293793435"));

    let fixture = load_fixture_or(
        "fav_collected_293793435.json",
        json!({
            "code": 0,
            "data": {
                "count": 59,
                "has_more": true,
                "list": [
                    {"id": 9668564, "fid": 0, "mid": 5568063, "attr": 0, "state": 0, "type": 21, "title": "赛博心理图鉴", "media_count": 6, "view_count": 1244795, "upper": {"mid": 5568063, "name": "心理委员毛毛"}},
                    {"id": 9465322, "fid": 0, "mid": 3747575452667567u64, "attr": 0, "state": 0, "type": 21, "title": "电网深处", "media_count": 17, "view_count": 594044, "upper": {"mid": 3747575452667567u64, "name": "频谱之外"}},
                    {"id": 1513762000, "fid": 15137620, "mid": 426949000, "attr": 22, "state": 0, "type": 11, "title": "色差即坏苹果001宇宙", "media_count": 138, "upper": {"mid": 426949000, "name": "某科学的FishHave"}},
                    {"id": 1465910361, "fid": 14659103, "mid": 91511461, "attr": 2, "state": 0, "type": 11, "title": "摆年好活第二宇宙", "media_count": 1000, "upper": {"mid": 91511461, "name": "四勿猴"}},
                    {"id": 1291813, "fid": 0, "mid": 0, "attr": 1, "state": 1, "type": 21, "title": "该合集已失效", "media_count": 0}
                ]
            }
        }),
    );

    let mut filters = BTreeMap::new();
    filters.insert("tab".into(), "collected".into());
    let plan = catalog::plan_browse(
        "favorites",
        None,
        None,
        None,
        &filters,
        &authed_session(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let page = catalog::parse_browse_response("favorites", &plan.kind, &fixture, true).unwrap();
    assert_host_page_contract(&page, None);
    assert_eq!(page.filters[0].selected.as_deref(), Some("collected"));
    assert_eq!(page.next_page.as_deref(), Some("2"));
    assert_eq!(
        page.entries.len(),
        4,
        "deleted attr=1 season must be skipped"
    );
    assert_eq!(page.entries[0].name, "赛博心理图鉴");
    assert_eq!(page.entries[0].badge.as_deref(), Some("合集"));
    assert!(page.entries[0].playable_folder);
    assert_eq!(
        FolderRoute::decode(&page.entries[0].id).unwrap().leaf(),
        &FolderNode::UgcSeason {
            mid: 5568063,
            season_id: 9668564,
            bvid_hint: None,
        }
    );
    assert_eq!(page.entries[2].name, "色差即坏苹果001宇宙");
    assert_eq!(page.entries[2].badge.as_deref(), Some("订阅夹"));
    assert!(page.entries[2].playable_folder);
    assert_eq!(
        FolderRoute::decode(&page.entries[2].id).unwrap().leaf(),
        &FolderNode::FavFolder {
            media_id: 1513762000
        }
    );

    // Default `favorites` root exposes `collected`/`created`/`watchlater` filters + created folders (`fav:<id>`).
    let root_plan = catalog::plan_browse(
        "favorites",
        None,
        None,
        None,
        &BTreeMap::new(),
        &authed_session(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let root_page = catalog::parse_browse_response(
        "favorites",
        &root_plan.kind,
        &json!({"code": 0, "data": {"list": [{"id": 3466573969u64, "title": "默认收藏夹", "media_count": 53}]}}),
        true,
    )
    .unwrap();
    assert_host_page_contract(&root_page, None);
    assert_eq!(root_page.filters[0].selected, None);
    assert!(
        root_page.filters[0]
            .options
            .iter()
            .any(|o| o.value == "watchlater")
    );
    assert!(
        root_page.filters[0]
            .options
            .iter()
            .any(|o| o.value == "collected")
    );
    assert_eq!(root_page.entries[0].id, "fav:3466573969");
    assert!(root_page.entries[0].playable_folder);
    assert_eq!(root_page.entries[0].badge.as_deref(), Some("收藏夹"));
}

#[test]
fn ugc_season_3_level_hierarchy_nested_multip_and_subfolder_search_work() {
    let fixture = load_fixture_or(
        "ugc_view_season_BV1be41127ft.json",
        json!({
            "code": 0,
            "data": {
                "bvid": "BV1be41127ft",
                "title": "零下26度的新疆",
                "owner": {"mid": 946974, "name": "影视飓风"},
                "ugc_season": {
                    "id": 2046621,
                    "title": "样片日记",
                    "mid": 946974,
                    "sections": [{
                        "id": 2350719,
                        "title": "正片",
                        "episodes": [
                            {"bvid": "BV1be41127ft", "cid": 1401371056, "title": "【新疆】5个南方人在新疆拍样片", "arc": {"duration": 974, "stat": {"view": 3335693}}, "pages": [{"cid": 1401371056, "page": 1, "part": "P1", "duration": 974}]},
                            {"bvid": "BV132421A7VN", "cid": 1433109361, "title": "【威海】凌晨五点威海的第一缕阳光", "arc": {"duration": 1059, "stat": {"view": 2310382}}, "pages": [{"cid": 1433109361, "page": 1, "part": "P1", "duration": 1059}]},
                            {"bvid": "BV1ZM4m1y7aD", "cid": 1624444614, "title": "【新疆2.0】从阿勒泰到魔鬼城", "arc": {"duration": 912, "stat": {"view": 6647892}}, "pages": [
                                {"cid": 1624444614, "page": 1, "part": "【杜比视界】正片", "duration": 832},
                                {"cid": 1627833902, "page": 2, "part": "【画面对比】彩蛋", "duration": 80}
                            ]}
                        ]
                    }]
                }
            }
        }),
    );

    let season_fid = "season:946974:2046621:BV1be41127ft";
    let plan = catalog::plan_browse(
        "recommend",
        Some(season_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let page = catalog::parse_browse_response("recommend", &plan.kind, &fixture, false).unwrap();
    assert_host_page_contract(&page, Some(season_fid));
    assert_eq!(page.parent_id, None, "depth-1 parent_id must be None");
    assert_eq!(page.breadcrumbs.len(), 1);
    assert_eq!(page.breadcrumbs[0].label, "样片日记");
    assert_eq!(page.entries.len(), 3);
    assert_eq!(page.entries[0].id, "BV1be41127ft");
    assert_eq!(page.entries[0].kind, SourceEntryKind::Video);

    // Nested 2-P episode `BV1ZM4m1y7aD` becomes a depth-2 playable folder with `open_pages_BV1ZM4m1y7aD`!
    let multip_entry = &page.entries[2];
    assert_eq!(multip_entry.kind, SourceEntryKind::Folder);
    assert!(multip_entry.playable_folder);
    assert_eq!(multip_entry.badge.as_deref(), Some("2P"));
    assert!(
        multip_entry
            .actions
            .iter()
            .any(|a| a.id == "open_pages_BV1ZM4m1y7aD")
    );

    // Drilling into that nested 2-P child route preserves depth-2 breadcrumbs & parent_id!
    let child_fid = &multip_entry.id;
    let child_plan = catalog::plan_browse(
        "recommend",
        Some(child_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let child_view_json = json!({
        "code": 0,
        "data": {
            "bvid": "BV1ZM4m1y7aD",
            "title": "【新疆2.0】从阿勒泰到魔鬼城",
            "owner": {"mid": 946974, "name": "影视飓风"},
            "season_id": 2046621,
            "pages": [
                {"cid": 1624444614u64, "page": 1, "part": "【杜比视界】正片", "duration": 832},
                {"cid": 1627833902u64, "page": 2, "part": "【画面对比】彩蛋", "duration": 80}
            ]
        }
    });
    let child_page =
        catalog::parse_browse_response("recommend", &child_plan.kind, &child_view_json, false)
            .unwrap();
    assert_host_page_contract(&child_page, Some(child_fid));
    assert!(child_page.parent_id.is_some());
    assert_eq!(child_page.breadcrumbs.len(), 2);
    assert_eq!(child_page.breadcrumbs[0].label, "样片日记");
    assert_eq!(child_page.entries.len(), 2);
    assert_eq!(child_page.entries[0].id, "ugc:BV1ZM4m1y7aD:1624444614");
    assert_eq!(child_page.entries[1].id, "ugc:BV1ZM4m1y7aD:1627833902");

    // Subfolder search (`query: Some("威海")`) filters items and echoes exact `folder_id`!
    let search_plan = catalog::plan_browse(
        "recommend",
        Some(season_fid),
        None,
        Some("威海"),
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let search_page =
        catalog::parse_browse_response("recommend", &search_plan.kind, &fixture, false).unwrap();
    assert_host_page_contract(&search_page, Some(season_fid));
    assert_eq!(search_page.entries.len(), 1);
    assert_eq!(search_page.entries[0].id, "BV132421A7VN");
}

#[test]
fn multi_section_ugc_season_seasons_archives_and_series_directories_work() {
    // 1. Multi-section `ugc_season` (skipping empty section)
    let multi_sec_json = json!({
        "code": 0,
        "data": {
            "bvid": "BV1be41127ft",
            "owner": {"mid": 946974, "name": "影视飓风"},
            "ugc_season": {
                "id": 2046621,
                "title": "进阶摄影合集",
                "mid": 946974,
                "sections": [
                    {"id": 100, "title": "空章节", "episodes": []},
                    {"id": 101, "title": "第一章 基础", "episodes": [
                        {"bvid": "BV1be41127ft", "cid": 11, "title": "曝光三要素", "arc": {"duration": 600}, "pages": [{"cid": 11, "page": 1}]}
                    ]},
                    {"id": 102, "title": "第二章 进阶", "episodes": [
                        {"bvid": "BV132421A7VN", "cid": 22, "title": "布光实战", "arc": {"duration": 800}, "pages": [{"cid": 22, "page": 1}]}
                    ]}
                ]
            }
        }
    });
    let fid = "season:946974:2046621:BV1be41127ft";
    let plan = catalog::plan_browse(
        "recommend",
        Some(fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let page =
        catalog::parse_browse_response("recommend", &plan.kind, &multi_sec_json, false).unwrap();
    assert_host_page_contract(&page, Some(fid));
    assert_eq!(page.entries[0].name, "第一章 基础");
    assert_eq!(page.entries[0].badge.as_deref(), Some("章节"));
    assert!(page.entries[0].playable_folder);
    assert_eq!(page.entries[1].name, "第二章 进阶");

    // Drill into section 102
    let sec_fid = &page.entries[1].id;
    let sec_plan = catalog::plan_browse(
        "recommend",
        Some(sec_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let sec_page =
        catalog::parse_browse_response("recommend", &sec_plan.kind, &multi_sec_json, false)
            .unwrap();
    assert_host_page_contract(&sec_page, Some(sec_fid));
    assert_eq!(sec_page.breadcrumbs.len(), 2);
    assert_eq!(sec_page.breadcrumbs[0].label, "进阶摄影合集");
    assert_eq!(sec_page.breadcrumbs[1].label, "第二章 进阶");
    assert_eq!(sec_page.entries.len(), 1);
    assert_eq!(sec_page.entries[0].id, "BV132421A7VN");

    // 2. `seasons_archives_list` (`bvid_hint: None`, `mid == 0` supported)
    let archives_fixture = load_fixture_or(
        "seasons_archives_2046621.json",
        json!({
            "code": 0,
            "data": {
                "meta": {"mid": 946974, "season_id": 2046621, "title": "样片日记", "total": 26},
                "page": {"page_num": 1, "page_size": 5, "total": 26},
                "archives": [
                    {"aid": 238588630, "bvid": "BV1be41127ft", "title": "零下26度的新疆", "duration": 974, "stat": {"view": 3335693}}
                ]
            }
        }),
    );
    let no_hint_fid = "season:0:2046621";
    let arch_plan = catalog::plan_browse(
        "favorites",
        Some(no_hint_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(
        arch_plan
            .url
            .contains("seasons_archives_list?mid=0&season_id=2046621")
    );
    let arch_page =
        catalog::parse_browse_response("favorites", &arch_plan.kind, &archives_fixture, false)
            .unwrap();
    assert_host_page_contract(&arch_page, Some(no_hint_fid));
    assert_eq!(arch_page.title, "样片日记");
    assert_eq!(arch_page.next_page.as_deref(), Some("2"));
    assert!(
        arch_page.entries[0]
            .actions
            .iter()
            .any(|a| a.id == "open_space_946974")
    );

    // 3. `series_archives_5206987.json` (`mid > 0`) & `mid == 0` medialist fallback
    let series_fixture = load_fixture_or(
        "series_archives_5206987.json",
        json!({
            "code": 0,
            "data": {
                "page": {"num": 1, "size": 5, "total": 2},
                "archives": [
                    {"aid": 117822915217872u64, "bvid": "BV1b8SFz4EWN", "title": "AI走进孩子脑海的世界", "duration": 773, "upMid": 37974444, "stat": {"view": 7958}}
                ]
            }
        }),
    );
    let series_fid = "series:37974444:5206987";
    let sr_plan = catalog::plan_browse(
        "recommend",
        Some(series_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(
        sr_plan
            .url
            .contains("/x/series/archives?mid=37974444&series_id=5206987")
    );
    let sr_page =
        catalog::parse_browse_response("recommend", &sr_plan.kind, &series_fixture, false).unwrap();
    assert_host_page_contract(&sr_page, Some(series_fid));
    assert!(!sr_page.entries.is_empty());
    assert_eq!(sr_page.entries[0].id, "BV1b8SFz4EWN");

    let sr_zero_plan = catalog::plan_browse(
        "recommend",
        Some("series:0:5206987"),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(
        sr_zero_plan
            .url
            .contains("/x/v2/medialist/resource/list?type=5&biz_id=5206987")
    );
}

#[test]
fn bili_user_search_up_space_and_space_lists_drilldown_work() {
    // 1. `bili_user` search on `recommend`
    let user_fixture = load_fixture_or(
        "bili_user_search.json",
        json!({
            "code": 0,
            "data": {
                "page": 1,
                "numPages": 5,
                "result": [
                    {"type": "bili_user", "mid": 946974, "uname": "影视飓风", "usign": "无限进步！", "fans": 19368791, "videos": 949, "upic": "//i2.hdslb.com/bfs/face/test.jpg", "official_verify": {"type": 0, "desc": "百大UP主"}}
                ]
            }
        }),
    );
    let mut filters = BTreeMap::new();
    filters.insert("search_type".into(), "bili_user".into());
    let u_plan = catalog::plan_browse(
        "recommend",
        None,
        None,
        Some("影视飓风"),
        &filters,
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(u_plan.url.contains("search_type=bili_user"));
    let u_page =
        catalog::parse_browse_response("recommend", &u_plan.kind, &user_fixture, false).unwrap();
    assert_host_page_contract(&u_page, None);
    assert_eq!(u_page.filters[0].selected.as_deref(), Some("bili_user"));
    assert_eq!(u_page.entries[0].name, "影视飓风");
    assert_eq!(u_page.entries[0].badge.as_deref(), Some("UP主"));
    assert!(u_page.entries[0].playable_folder);

    // 2. Drill into `Space { mid: 946974 }`
    let space_fid = &u_page.entries[0].id;
    let sp_plan = catalog::plan_browse(
        "recommend",
        Some(space_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(
        sp_plan
            .url
            .contains("/x/v2/medialist/resource/list?type=1&biz_id=946974")
    );
    let medialist_json = json!({
        "code": 0,
        "data": {
            "has_more": true,
            "media_list": [
                {"id": 117845749012376u64, "bv_id": "BV1knSMzvEic", "title": "徒步三天", "duration": 3877, "page": 1, "pages": [{"id": 9991, "page": 1}], "upper": {"mid": 946974, "name": "影视飓风"}, "cnt_info": {"play": 478551}}
            ]
        }
    });
    let sp_page =
        catalog::parse_browse_response("recommend", &sp_plan.kind, &medialist_json, false).unwrap();
    assert_host_page_contract(&sp_page, Some(space_fid));
    assert_eq!(sp_page.entries[0].name, "合集与系列");
    assert_eq!(sp_page.entries[1].name, "课堂课程");
    assert_eq!(sp_page.entries[2].id, "BV1knSMzvEic");
    assert_eq!(sp_page.next_page.as_deref(), Some("117845749012376"));

    // 3. Drill into `SpaceLists { mid: 946974 }` -> `space_seasons_series_946974.json`
    let lists_fid = &sp_page.entries[0].id;
    let lists_fixture = load_fixture_or(
        "space_seasons_series_946974.json",
        json!({
            "code": 0,
            "data": {
                "items_lists": {
                    "page": {"page_num": 1, "page_size": 3, "total": 32},
                    "seasons_list": [{
                        "meta": {"mid": 946974, "season_id": 2046621, "title": "样片日记", "total": 26},
                        "archives": [{"bvid": "BV1be41127ft", "title": "新疆"}]
                    }],
                    "series_list": []
                }
            }
        }),
    );
    let sl_plan = catalog::plan_browse(
        "recommend",
        Some(lists_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let sl_page =
        catalog::parse_browse_response("recommend", &sl_plan.kind, &lists_fixture, false).unwrap();
    assert_host_page_contract(&sl_page, Some(lists_fid));
    assert_eq!(sl_page.breadcrumbs.len(), 2);
    assert_eq!(sl_page.breadcrumbs[0].label, "影视飓风");
    assert_eq!(sl_page.breadcrumbs[1].label, "合集与系列");
    assert_eq!(sl_page.entries[0].name, "样片日记");
    assert!(sl_page.entries[0].playable_folder);
    // Extracted `bvid_hint` from `archives[0].bvid` so opening uses `/view` 3-level hierarchy!
    assert_eq!(
        FolderRoute::decode(&sl_page.entries[0].id).unwrap().leaf(),
        &FolderNode::UgcSeason {
            mid: 946974,
            season_id: 2046621,
            bvid_hint: Some("BV1be41127ft".into()),
        }
    );

    // 4. Search inside `Space { mid: 946974 }` plans WBI `/x/space/wbi/arc/search` with `dm_*` params!
    let sp_search_plan = catalog::plan_browse(
        "recommend",
        Some(space_fid),
        None,
        Some("新疆"),
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(sp_search_plan.url.contains("/x/space/wbi/arc/search?"));
    assert!(sp_search_plan.url.contains("dm_img_str="));
    assert!(sp_search_plan.url.contains("w_rid="));
}

#[test]
fn bangumi_pgc_season_sections_related_seasons_and_ms_durations_work() {
    let pgc_fixture = load_fixture_or(
        "pgc_season_ss43164.json",
        json!({
            "code": 0,
            "result": {
                "season_id": 43164,
                "season_title": "孤独摇滚！",
                "episodes": [
                    {"ep_id": 693247, "cid": 875212290, "title": "1", "long_title": "孤独的转机", "duration": 1415000, "badge": ""},
                    {"ep_id": 693248, "cid": 949870270, "title": "2", "long_title": "明天见", "duration": 1425048, "badge": "会员"}
                ],
                "section": [{
                    "id": 86531,
                    "title": "PV",
                    "episodes": [
                        {"ep_id": 681527, "cid": 865209454, "title": "PV", "long_title": "", "duration": 89000, "badge": ""},
                        {"ep_id": 999999, "cid": 0, "title": "外链宣传", "duration": 0}
                    ]
                }],
                "seasons": [
                    {"season_id": 43164, "season_title": "TV", "badge": "独家", "new_ep": {"index_show": "全12话"}},
                    {"season_id": 89735, "season_title": "孤独摇滚（上）", "badge": "大会员", "new_ep": {"index_show": "2025年上映"}}
                ]
            }
        }),
    );

    let ss_fid = "ss:43164";
    let plan = catalog::plan_browse(
        "bangumi",
        Some(ss_fid),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let page = catalog::parse_browse_response("bangumi", &plan.kind, &pgc_fixture, false).unwrap();
    assert_host_page_contract(&page, Some(ss_fid));
    assert_eq!(page.title, "孤独摇滚！");
    assert_eq!(page.entries[0].id, "ep:693247");
    assert_eq!(page.entries[0].duration, Some(1415.0));
    assert_eq!(page.entries[1].badge.as_deref(), Some("会员"));

    let pv_folder = page
        .entries
        .iter()
        .find(|e| e.badge.as_deref() == Some("花絮/PV"))
        .expect("expected PV section folder");
    assert!(pv_folder.playable_folder);
    assert_eq!(pv_folder.name, "PV");

    let rel_season = page
        .entries
        .iter()
        .find(|e| e.badge.as_deref() == Some("系列季"))
        .expect("expected related season switcher");
    assert!(rel_season.playable_folder);
    assert_eq!(
        FolderRoute::decode(&rel_season.id).unwrap().depth(),
        1,
        "sibling season switcher keeps breadcrumb depth flat"
    );

    // Drill into PV section -> `cid == 0` promo card filtered out, 89000 ms -> 89.0s!
    let pv_plan = catalog::plan_browse(
        "bangumi",
        Some(&pv_folder.id),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let pv_page =
        catalog::parse_browse_response("bangumi", &pv_plan.kind, &pgc_fixture, false).unwrap();
    assert_host_page_contract(&pv_page, Some(&pv_folder.id));
    assert_eq!(pv_page.breadcrumbs.len(), 2);
    assert_eq!(pv_page.breadcrumbs[0].label, "孤独摇滚！");
    assert_eq!(pv_page.breadcrumbs[1].label, "PV");
    assert_eq!(pv_page.entries.len(), 1);
    assert_eq!(pv_page.entries[0].id, "ep:681527");
    assert_eq!(pv_page.entries[0].duration, Some(89.0));
}

#[test]
fn cheese_catalog_routing_watchlater_and_history_cheese_entries_work() {
    // 1. `cheese` source root, tabs, & search (`cheese_seek.json`)
    let home_plan = catalog::plan_browse(
        "cheese",
        None,
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert_eq!(
        home_plan.url,
        "https://api.bilibili.com/pugv/app/web/v2/zone"
    );

    let mut cat_filters = BTreeMap::new();
    cat_filters.insert("tab".into(), "cat_95".into());
    let cat_plan = catalog::plan_browse(
        "cheese",
        None,
        None,
        None,
        &cat_filters,
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    assert!(cat_plan.url.contains("classification_id=95"));

    let mut paid_filters = BTreeMap::new();
    paid_filters.insert("tab".into(), "paid".into());
    assert!(
        catalog::plan_browse(
            "cheese",
            None,
            None,
            None,
            &paid_filters,
            &auth::StoredSession::default(),
            &ready_wbi(),
            1_700_000_000,
        )
        .is_err(),
        "logged-out paid tab must prompt login"
    );

    // Search `search_type == "cheese"` on `recommend` routes to `/pugv/app/web/seasonSeek` (No WBI!)
    let seek_fixture = load_fixture_or(
        "cheese_seek.json",
        json!({
            "code": 0,
            "data": {
                "page": {"next": true, "num": 1, "size": 5, "total": 20},
                "items": [
                    {"seasonId": 367705865, "title": "林海音的人像<em class=\"keyword\">摄影</em>实战课", "subtitle": "零基础出片", "up_name": "林海音", "ep_count_show": "共15课时", "coupon_price_format_show": "券后 199 元起"}
                ]
            }
        }),
    );
    let mut rec_cheese = BTreeMap::new();
    rec_cheese.insert("search_type".into(), "cheese".into());
    let rec_seek_plan = catalog::plan_browse(
        "recommend",
        None,
        None,
        Some("摄影"),
        &rec_cheese,
        &auth::StoredSession::default(),
        &auth::WbiKeys::default(),
        0,
    )
    .unwrap();
    assert!(!rec_seek_plan.needs_wbi);
    assert!(rec_seek_plan.url.contains("/pugv/app/web/seasonSeek?"));
    let rec_seek_page =
        catalog::parse_browse_response("recommend", &rec_seek_plan.kind, &seek_fixture, false)
            .unwrap();
    assert_host_page_contract(&rec_seek_page, None);
    assert_eq!(rec_seek_page.filters[0].selected.as_deref(), Some("cheese"));
    assert!(
        !rec_seek_page.entries[0].name.contains("<em"),
        "HTML highlight tags must be stripped"
    );
    assert!(rec_seek_page.entries[0].playable_folder);

    // 2. Watchlater subfolder (`watched_ratio` + multi-P child folder)
    let wl_plan = catalog::plan_browse(
        "favorites",
        Some("watchlater"),
        None,
        None,
        &BTreeMap::new(),
        &authed_session(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let wl_json = json!({
        "code": 0,
        "data": {
            "count": 2,
            "list": [
                {"bvid": "BV1be41127ft", "cid": 1401371056, "title": "新疆样片", "duration": 1000, "videos": 1, "progress": 500, "owner": {"mid": 946974, "name": "影视飓风"}},
                {"bvid": "BV1ZM4m1y7aD", "cid": 1624444614, "title": "多P样片", "duration": 900, "videos": 2, "progress": -1, "owner": {"mid": 946974, "name": "影视飓风"}}
            ]
        }
    });
    let wl_page =
        catalog::parse_browse_response("favorites", &wl_plan.kind, &wl_json, true).unwrap();
    assert_host_page_contract(&wl_page, Some("watchlater"));
    assert_eq!(wl_page.entries[0].watched_ratio, Some(0.5));
    assert_eq!(wl_page.entries[1].kind, SourceEntryKind::Folder);
    assert!(wl_page.entries[1].playable_folder);

    // 3. History parses `business == "cheese"` -> `cheese:ep:<epid>` + `watched_ratio` + cloud progress hint!
    let hist_plan = catalog::plan_browse(
        "history",
        None,
        None,
        None,
        &BTreeMap::new(),
        &authed_session(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let hist_json = json!({
        "code": 0,
        "data": {
            "cursor": {"max": 123, "view_at": 1700000000, "business": "cheese"},
            "list": [{
                "title": "第一课 曝光入门",
                "author_name": "林海音",
                "author_mid": 12345,
                "duration": 1200,
                "progress": 300,
                "view_at": 1700000000,
                "uri": "https://www.bilibili.com/cheese/play/ep2831410",
                "history": {"business": "cheese", "epid": 2831410, "cid": 41092647856u64, "bvid": ""}
            }]
        }
    });
    let hints = catalog::extract_browse_hints(&hist_plan.kind, &hist_json);
    assert_eq!(hints.history.len(), 1);
    assert_eq!(hints.history[0].key, "cheese:ep:2831410");
    assert_eq!(hints.history[0].position_secs, 300);

    let hist_page =
        catalog::parse_browse_response("history", &hist_plan.kind, &hist_json, true).unwrap();
    assert_host_page_contract(&hist_page, None);
    assert_eq!(hist_page.entries[0].id, "watchlater");
    assert_eq!(hist_page.entries[1].id, "cheese:ep:2831410");
    assert_eq!(hist_page.entries[1].badge.as_deref(), Some("课堂"));
    assert_eq!(hist_page.entries[1].watched_ratio, Some(0.25));

    // 4. Bidi format characters (`\u{FEFF}`, `\u{200E}`, `\u{200F}`, `\u{061C}`) are stripped
    // so host `validate_single_line` / `validate_text` never reject a page!
    let bidi_json = json!({
        "code": 0,
        "data": {
            "bvid": "BV1be41127ft",
            "title": "\u{FEFF}测试\u{200E}分P\u{200F}标题\u{061C}",
            "pages": [
                {"cid": 1001, "page": 1, "part": "\u{FEFF}第一讲\u{200E}", "duration": 120}
            ]
        }
    });
    let bidi_plan = catalog::plan_browse(
        "recommend",
        Some("ugc:BV1be41127ft"),
        None,
        None,
        &BTreeMap::new(),
        &auth::StoredSession::default(),
        &ready_wbi(),
        1_700_000_000,
    )
    .unwrap();
    let bidi_page =
        catalog::parse_browse_response("recommend", &bidi_plan.kind, &bidi_json, false).unwrap();
    assert_host_page_contract(&bidi_page, Some("ugc:BV1be41127ft"));
    assert_eq!(bidi_page.title, "测试分P标题");
    assert_eq!(bidi_page.breadcrumbs[0].label, "测试分P标题");
    assert_eq!(bidi_page.entries[0].name, "P1 · 第一讲");
    iris_plugin_sdk::api::validate_single_line(&bidi_page.breadcrumbs[0].label, 256).unwrap();
    iris_plugin_sdk::api::validate_text(&bidi_page.entries[0].name, 1024).unwrap();
}
