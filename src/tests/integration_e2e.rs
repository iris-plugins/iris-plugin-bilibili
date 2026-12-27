//! Phase 3 full-pipeline integrated E2E `MockHost` tests verifying seamless cross-slice
//! composition across `src/cheese.rs`, `src/catalog/**`, `src/flows/**`, `src/playback.rs`,
//! `src/library.rs`, `src/actions.rs`, `src/auth.rs`, and `src/route.rs`.

use super::*;
use iris_plugin_sdk::api::{
    SidebarTab, SourceEntryKind, is_valid_id,
    v2::source::{PlaybackSnapshot, ResolvedMedia, SourcePage},
};
use route::{FolderNode, FolderRoute};

const NOW: u64 = 1_700_000_000_000;

fn load_fixture(name: &str, fallback: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name);
    std::fs::read_to_string(path).unwrap_or_else(|_| fallback.to_owned())
}

const FALLBACK_CHEESE_ZONE: &str = r#"{"code":0,"data":{"boutique_season":{"cards":[{"cover":"http://i0.hdslb.com/bfs/pugv/754.png","ep_count":199,"ep_count_show":"共199课时","id":1782129,"link":"https://www.bilibili.com/cheese/play/ss164438922","price_format":"0","price_format_show":"0 元","season_id":164438922,"stat":{"view":58525},"status_label":"已完结","subtitle":"全免费最新课程","title":"【0元抢学】颉斌斌 || 考研英语28考研早鸟班"}]},"classification_list":[{"card_list":[{"cover":"https://archive.biliimg.com/bfs/archive/cf.jpg","ep_count":22,"ep_count_show":"共22课时","link":"https://www.bilibili.com/cheese/play/ss720320633","price_format_show":"258 元","seasonId":720320633,"stat":{"view":37213},"subtitle":"哲学课堂精华","title":"程乐松的哲学课"}],"id":95,"name":"通识科普"}]}}"#;

const FALLBACK_CHEESE_SEASON_EMPTY_SEC0: &str = r#"{"code":0,"data":{"season_id":164438922,"title":"【0元抢学】颉斌斌 || 考研英语28考研早鸟班","cover":"http://i0.hdslb.com/bfs/pugv/754.png","ep_count":199,"ep_catalogue":[],"up_info":{"mid":271970833,"uname":"颉斌斌老师"},"sections":[{"id":337791,"section_type":1,"title":"默认章节","episodes":[]},{"id":338047,"section_type":0,"title":"【必修课】核心语法精讲突破","episodes":[{"aid":116904379353738,"cid":39868435207,"cover":"https://archive.biliimg.com/bfs/archive/45.jpg","duration":2465,"episode_can_view":true,"id":2705373,"index":1,"label":"全集试看","playable":true,"status":1,"title":"核心语法精讲 第1节：导学课"},{"aid":116904429684186,"cid":39868629805,"cover":"https://archive.biliimg.com/bfs/archive/59.jpg","duration":4301,"episode_can_view":true,"id":2705388,"index":2,"playable":false,"show_lock_icon":true,"status":2,"title":"核心语法精讲 第2节：前言+名词"}]},{"id":338048,"section_type":0,"title":"【必修课】66句长难句精讲","episodes":[{"aid":116905721463399,"cid":39875906412,"duration":4915,"episode_can_view":true,"id":2706107,"index":16,"playable":false,"status":2,"title":"66句长难句精讲 理论篇：第1节"}]}]}}"#;

const FALLBACK_CHEESE_PLAYURL_DASH: &str = r#"{"code":0,"data":{"code":0,"is_preview":0,"type":"DASH","quality":80,"timelength":186816,"dash":{"duration":187,"video":[{"id":120,"codecid":7,"codecs":"avc1.640034","bandwidth":11670924,"base_url":"https://upos-sz-estgoss.bilivideo.com/4k.m4s"},{"id":80,"codecid":7,"codecs":"avc1.640032","bandwidth":1545592,"base_url":"https://upos-sz-estgoss.bilivideo.com/1080p.m4s"}],"audio":[{"id":100010,"codecs":"mp4a.40.2","bandwidth":139201,"base_url":"https://upos-sz-mirrorcos.bilivideo.com/audio.m4s"}]}}}"#;

const FALLBACK_FAV_COLLECTED: &str = r#"{"code":0,"data":{"count":59,"list":[{"id":9668564,"fid":0,"mid":5568063,"attr":0,"state":0,"type":21,"title":"赛博心理图鉴","media_count":6,"view_count":1244795,"upper":{"mid":5568063,"name":"心理委员毛毛"}},{"id":2046621,"fid":0,"mid":946974,"attr":0,"state":0,"type":21,"bvid":"BV1be41127ft","title":"样片日记","media_count":26,"view_count":3335693,"upper":{"mid":946974,"name":"影视飓风"}},{"id":1513762000,"fid":15137620,"mid":426949000,"attr":22,"state":0,"type":11,"title":"色差即坏苹果001宇宙","media_count":138,"upper":{"mid":426949000,"name":"某科学的FishHave"}},{"id":1291813,"fid":0,"mid":0,"attr":1,"state":1,"type":21,"title":"该合集已失效","media_count":0}]}}"#;

const FALLBACK_UGC_VIEW_SEASON: &str = r#"{"code":0,"data":{"bvid":"BV1be41127ft","aid":238588630,"videos":1,"pic":"http://i2.hdslb.com/bfs/archive/e2.jpg","title":"零下26度的新疆，跟着影视飓风去拍样片！","owner":{"mid":946974,"name":"影视飓风"},"cid":1401371056,"season_id":2046621,"pages":[{"cid":1401371056,"page":1,"part":"零下26度的新疆","duration":974}],"ugc_season":{"id":2046621,"title":"样片日记","mid":946974,"sections":[{"season_id":2046621,"id":2350719,"title":"正片","episodes":[{"aid":238588630,"cid":1401371056,"bvid":"BV1be41127ft","title":"【新疆】5个南方人","arc":{"pic":"http://i2.hdslb.com/bfs/archive/e2.jpg","duration":974},"pages":[{"cid":1401371056,"page":1,"part":"P1","duration":974}]},{"aid":1600286896,"cid":1433109361,"bvid":"BV132421A7VN","title":"【威海】凌晨五点","arc":{"pic":"http://i2.hdslb.com/bfs/archive/a4.jpg","duration":1059},"pages":[{"cid":1433109361,"page":1,"part":"P1","duration":1059}]},{"aid":1306367060,"cid":1624444614,"bvid":"BV1ZM4m1y7aD","title":"【新疆2.0】从阿勒泰到魔鬼城","arc":{"pic":"http://i2.hdslb.com/bfs/archive/fa.jpg","duration":912},"pages":[{"cid":1624444614,"page":1,"part":"【杜比视界】正片","duration":832},{"cid":1627833902,"page":2,"part":"【画面对比】彩蛋","duration":80}]}]}]}}}"#;

const FALLBACK_SEASONS_ARCHIVES: &str = r#"{"code":0,"data":{"archives":[{"aid":238588630,"bvid":"BV1be41127ft","duration":974,"title":"零下26度的新疆"}],"meta":{"mid":946974,"season_id":2046621,"title":"样片日记"}}}"#;

const FALLBACK_BILI_USER_SEARCH: &str = r#"{"code":0,"data":{"page":1,"numPages":5,"result":[{"type":"bili_user","mid":946974,"uname":"影视飓风","usign":"无限进步！","fans":19368791,"videos":949,"upic":"//i2.hdslb.com/bfs/face/c1.jpg","official_verify":{"type":0,"desc":"2025百大UP主、课堂优质讲师"}}]}}"#;

const FALLBACK_SPACE_SEASONS_SERIES: &str = r#"{"code":0,"data":{"items_lists":{"page":{"page_num":1,"page_size":20,"total":2},"seasons_list":[{"meta":{"mid":946974,"season_id":2046621,"name":"合集·样片日记","title":"样片日记","total":26,"cover":"https://archive.biliimg.com/bfs/archive/e2.jpg"},"archives":[{"aid":238588630,"bvid":"BV1be41127ft","title":"零下26度的新疆","duration":974}]}],"series_list":[{"meta":{"mid":946974,"series_id":5206987,"name":"器材测评系列","total":12},"recent_aids":[238588630]}]}}}"#;

fn authed_warm_plugin() -> BilibiliPlugin {
    BilibiliPlugin {
        session: crate::auth::StoredSession {
            sessdata: "sess_e2e".into(),
            bili_jct: "csrf_e2e".into(),
            dede_user_id: "293793435".into(),
            buvid3: "buvid_e2e".into(),
            ..Default::default()
        },
        wbi: crate::auth::WbiKeys {
            img_key: "7cd084941338484aae1ad9425b84077c".into(),
            sub_key: "4932caff0ff746eab6f01bf08b70ac45".into(),
            updated_secs: NOW / 1000,
        },
        ..BilibiliPlugin::default()
    }
}

fn extract_page(cmds: &[HostCommand]) -> &SourcePage {
    cmds.iter()
        .find_map(|c| match c {
            HostCommand::ProvideSourcePage { page, .. } => Some(&**page),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected ProvideSourcePage, got {cmds:?}"))
}

fn extract_resolved(cmds: &[HostCommand]) -> &ResolvedMedia {
    cmds.iter()
        .find_map(|c| match c {
            HostCommand::ResolveStream { media, .. } => Some(&**media),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected ResolveStream, got {cmds:?}"))
}

fn assert_valid_host_page(page: &SourcePage, expected_folder_id: Option<&str>) {
    assert_eq!(page.folder_id.as_deref(), expected_folder_id);
    if expected_folder_id.is_none() {
        assert!(page.parent_id.is_none());
        assert!(page.breadcrumbs.is_empty());
    } else {
        assert!(!page.breadcrumbs.is_empty());
        assert!(page.breadcrumbs.len() <= 16);
    }
    for e in &page.entries {
        assert!(!e.id.is_empty() && e.id.len() <= 4096);
        if let Some(b) = &e.badge {
            assert!(b.len() <= 32, "badge `{b}` exceeds 32 bytes");
        }
        assert!(e.actions.len() <= 3);
        for a in &e.actions {
            assert!(is_valid_id(&a.id), "invalid action id `{}`", a.id);
        }
    }
}

#[test]
fn sanitize_text_strips_all_13_host_bidi_and_bom_codepoints() {
    let all_13_bidi = concat!(
        "\u{061C}",
        "\u{200E}\u{200F}",
        "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}",
        "\u{2066}\u{2067}\u{2068}\u{2069}",
        "\u{FEFF}",
    );
    let dirty = format!("{all_13_bidi}哔哩哔哩{all_13_bidi}课堂 & 合集{all_13_bidi}");
    let cleaned = auth::sanitize_text(&dirty, 128);
    assert_eq!(cleaned, "哔哩哔哩课堂 & 合集");
    for ch in cleaned.chars() {
        assert!(
            !matches!(
                ch,
                '\u{061C}'
                    | '\u{200E}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            ),
            "leaked bidi/BOM codepoint U+{:04X}",
            ch as u32
        );
    }
}

#[test]
fn full_pipeline_cheese_browse_chapter_drilldown_playable_folder_variant_switch_enhance_and_heartbeat()
 {
    let mut plugin = authed_warm_plugin();
    let mut host = MockHost::default();

    let raw_zone = load_fixture("cheese_zone_v2.json", FALLBACK_CHEESE_ZONE);
    let raw_season = load_fixture(
        "cheese_season_v2_ss164438922_empty_sec0.json",
        FALLBACK_CHEESE_SEASON_EMPTY_SEC0,
    );
    let raw_playurl = load_fixture(
        "cheese_playurl_dash_ep2831410.json",
        FALLBACK_CHEESE_PLAYURL_DASH,
    );

    // 1. Browse `cheese` root -> verify course cards & filters.
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(1001),
                source_id: "cheese".into(),
                folder_id: None,
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (zone_op, zone_task) = host.pop();
    assert!(
        matches!(zone_task, Task::HttpStart { url, .. } if url.contains("/pugv/app/web/v2/zone"))
    );
    let zone_cmds = feed_http(
        &mut plugin,
        &mut host,
        zone_op,
        200,
        vec![],
        raw_zone.as_bytes(),
    );
    let zone_page = extract_page(&zone_cmds);
    assert_valid_host_page(zone_page, None);
    let course_entry = zone_page
        .entries
        .iter()
        .find(|e| {
            FolderRoute::decode(&e.id).is_some_and(|r| {
                r.leaf()
                    == &FolderNode::CheeseSeason {
                        season_id: 164438922,
                    }
            })
        })
        .expect("expected ss164438922 course folder on cheese root");
    assert_eq!(course_entry.kind, SourceEntryKind::Folder);
    assert!(course_entry.playable_folder);
    let season_fid = course_entry.id.clone();

    // 2. Drill into `CheeseSeason` (`ss164438922`) -> empty section 0 skipped, chapters rendered.
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(1002),
                source_id: "cheese".into(),
                folder_id: Some(season_fid.clone()),
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (sec_op, sec_task) = host.pop();
    assert!(
        matches!(sec_task, Task::HttpStart { url, .. } if url.contains("/pugv/view/web/season/v2?season_id=164438922"))
    );
    let season_cmds = feed_http(
        &mut plugin,
        &mut host,
        sec_op,
        200,
        vec![],
        raw_season.as_bytes(),
    );
    let season_page = extract_page(&season_cmds);
    assert_valid_host_page(season_page, Some(&season_fid));
    assert_eq!(season_page.parent_id, None);
    assert_eq!(season_page.breadcrumbs.len(), 1);
    assert!(
        !season_page
            .entries
            .iter()
            .any(|e| e.name.contains("默认章节")),
        "empty section 0 must be skipped"
    );
    let chapter_entry = season_page
        .entries
        .iter()
        .find(|e| {
            FolderRoute::decode(&e.id).is_some_and(|r| {
                r.leaf()
                    == &FolderNode::CheeseSection {
                        season_id: 164438922,
                        section_id: 338047,
                    }
            })
        })
        .expect("expected non-empty CheeseSection 338047");
    assert!(chapter_entry.playable_folder);
    let chapter_fid = chapter_entry.id.clone();

    // 3. Drill into `CheeseSection` (`338047`) -> depth-2 breadcrumbs & parent_id + lesson items.
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(1003),
                source_id: "cheese".into(),
                folder_id: Some(chapter_fid.clone()),
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (ch_op, _) = host.pop();
    let ch_cmds = feed_http(
        &mut plugin,
        &mut host,
        ch_op,
        200,
        vec![],
        raw_season.as_bytes(),
    );
    let ch_page = extract_page(&ch_cmds);
    assert_valid_host_page(ch_page, Some(&chapter_fid));
    assert!(ch_page.parent_id.is_some());
    assert_eq!(ch_page.breadcrumbs.len(), 2);
    assert_eq!(ch_page.entries[0].id, "cheese:ep:2705373");
    assert!(
        ch_page.entries[0]
            .actions
            .iter()
            .any(|a| a.id == "open_space_271970833")
    );

    // 4. `SourceResolve` directly on `CheeseSection` playable_folder -> Host Invariant #1 & #2.
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(1004),
                source_id: "cheese".into(),
                folder_id: Some(season_fid.clone()),
                entry_id: chapter_fid.clone(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (res_season_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        res_season_op,
        200,
        vec![],
        raw_season.as_bytes(),
    );
    let (play_op, play_task) = host.pop();
    let Task::HttpStart { url, headers, .. } = play_task else {
        panic!("expected Cheese playurl HttpStart");
    };
    assert!(url.contains("/pugv/player/web/playurl?"));
    assert!(url.contains("avid=116904379353738"));
    assert!(url.contains("ep_id=2705373"));
    assert!(url.contains("cid=39868435207"));
    assert!(
        headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("referer")
                && v == "https://www.bilibili.com/cheese/play/ep2705373")
    );
    let res_cmds = feed_http(
        &mut plugin,
        &mut host,
        play_op,
        200,
        vec![],
        raw_playurl.as_bytes(),
    );
    let media = extract_resolved(&res_cmds);
    assert_eq!(media.stream.entry_id.as_deref(), Some("cheese:ep:2705373"));
    assert!(
        media
            .playlist
            .iter()
            .any(|p| p.entry_id == "cheese:ep:2705373")
    );
    assert_eq!(media.stream.active_variant.as_deref(), Some("v.120.avc"));

    // Host Invariant #2: `SwitchVariant` on episode 1 re-sends `entry_id = chapter_fid` + `variant: Some("v.80.avc")`
    // and hits `cheese_cache` with 0 extra `season/v2` HTTP!
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(1005),
                source_id: "cheese".into(),
                folder_id: Some(season_fid),
                entry_id: chapter_fid.clone(),
                variant: Some("v.80.avc".into()),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (play_op2, play_task2) = host.pop();
    assert!(
        matches!(play_task2, Task::HttpStart { url, .. } if url.contains("/pugv/player/web/playurl?")),
        "SwitchVariant on Cheese folder must hit cheese_cache and go straight to playurl"
    );
    let res_cmds2 = feed_http(
        &mut plugin,
        &mut host,
        play_op2,
        200,
        vec![],
        raw_playurl.as_bytes(),
    );
    let media2 = extract_resolved(&res_cmds2);
    assert_eq!(media2.stream.entry_id.as_deref(), Some("cheese:ep:2705373"));
    assert_eq!(media2.stream.active_variant.as_deref(), Some("v.80.avc"));

    // 5. `MediaOpened` -> XML danmaku + `aid`-only WBI `/x/player/wbi/v2` chapters/subtitles.
    plugin
        .event(
            win(HostEvent::MediaOpened {
                generation: Generation::default(),
                snapshot: PlaybackSnapshot {
                    media: Some(Id(77)),
                    uri: Some(
                        "iris-plugin://community.bilibili/cheese/cheese%3Aep%3A2705373".into(),
                    ),
                    duration: 2465.0,
                    ..Default::default()
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (dm_op, dm_task) = host.pop();
    let (pv2_op, pv2_task) = host.pop();
    let (heat_op, heat_task) = host.pop();
    assert!(
        matches!(heat_task, Task::HttpStart { url, headers, .. } if url == "https://bvc.bilivideo.com/pbp/data?aid=116904379353738&cid=39868435207&r=loader" && !headers.iter().any(|(k,_)| k.eq_ignore_ascii_case("cookie")))
    );
    assert!(matches!(dm_task, Task::HttpStart { url, .. } if url.contains("oid=39868435207")));
    assert!(
        matches!(pv2_task, Task::HttpStart { url, .. } if url.contains("/x/player/wbi/v2?") && url.contains("aid=116904379353738") && url.contains("cid=39868435207") && !url.contains("bvid="))
    );
    plugin
        .event(
            win(HostEvent::OverlayWindowChanged {
                media: Id(77),
                generation: Generation::default(),
                window: iris_plugin_sdk::api::v2::enhance::OverlayWindow {
                    revision: Id(1),
                    start_ms: iris_plugin_sdk::api::v2::WireU64(0),
                    end_ms: iris_plugin_sdk::api::v2::WireU64(60_000),
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let dm_cmds = feed_http(
        &mut plugin,
        &mut host,
        dm_op,
        200,
        vec![],
        r#"<i><d p="12.5,1,25,16777215,0,0,0,0">考研加油</d></i>"#.as_bytes(),
    );
    assert!(
        dm_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::SetTimedOverlay { .. }))
    );
    let pv2_cmds = feed_http(
        &mut plugin,
        &mut host,
        pv2_op,
        200,
        vec![],
        r#"{"code":0,"data":{"view_points":[{"type":2,"from":0,"to":300,"content":"导学框架"}],"subtitle":{"subtitles":[]}}}"#
            .as_bytes(),
    );
    assert!(pv2_cmds.iter().any(
        |c| matches!(c, HostCommand::SetTimelineMeta { chapters, .. } if chapters.len() == 1)
    ));

    let heat_cmds = feed_http(&mut plugin, &mut host, heat_op, 200, vec![], b"{}");
    assert!(heat_cmds.is_empty());
    assert!(pv2_cmds.iter().any(|c| matches!(c,HostCommand::SetTimelineMeta{chapters,activity,..} if chapters.len()==1 && activity.len()==1 && activity[0].preview=="考研加油")));
    // 6. `open_directory` command navigates back to the active Cheese folder, and `MediaEnded` reports `type=10` heartbeat.
    let open_dir_cmds = plugin
        .event(
            win(HostEvent::Command {
                id: "open_directory".into(),
                snapshot: None,
            }),
            &mut host,
            NOW + 1_000,
        )
        .unwrap();
    assert!(open_dir_cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder {
            source_id,
            folder_id: Some(fid),
        } if source_id == "cheese" && fid == &chapter_fid
    )));

    plugin
        .event(
            win(HostEvent::Tick {
                generation: Generation::default(),
                position: 120.0,
                duration: 2465.0,
                paused: false,
            }),
            &mut host,
            NOW + 35_000,
        )
        .unwrap();
    plugin
        .event(
            win(HostEvent::MediaEnded {
                generation: Generation::default(),
            }),
            &mut host,
            NOW + 75_000,
        )
        .unwrap();
    let hb_body = host
        .tasks
        .iter()
        .find_map(|(_, t)| match t {
            Task::HttpStart {
                method,
                url,
                body_handle: Some(blob),
                ..
            } if method == "POST" && url.contains("/x/click-interface/web/heartbeat") => {
                Some(String::from_utf8(host.blobs[blob].clone()).unwrap())
            }
            _ => None,
        })
        .expect("expected type=10 Cheese heartbeat on MediaEnded");
    assert!(hb_body.contains("type=10&sub_type=0"));
    assert!(hb_body.contains("epid=2705373"));
    assert!(hb_body.contains("sid=164438922"));
}

#[test]
fn full_pipeline_favorites_root_inline_merge_graceful_fallback_and_3_level_ugc_season_drilldown() {
    let mut plugin = authed_warm_plugin();
    let mut host = MockHost::default();

    let raw_fav_collected = load_fixture("fav_collected_293793435.json", FALLBACK_FAV_COLLECTED);
    let raw_ugc_view = load_fixture(
        "ugc_view_season_BV1be41127ft.json",
        FALLBACK_UGC_VIEW_SEASON,
    );
    let raw_seasons_arch = load_fixture("seasons_archives_2046621.json", FALLBACK_SEASONS_ARCHIVES);

    // 1. Browse `favorites` root (`filters: {}`) -> chains `created/list-all` + `collected/list`
    // and merges `稍后再看` + created folders + subscribed collections (`合集`) + collected folders (`订阅夹`).
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(2001),
                source_id: "favorites".into(),
                folder_id: None,
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (created_op, created_task) = host.pop();
    assert!(matches!(
        created_task,
        Task::HttpStart { url, .. } if url.contains("/x/v3/fav/folder/created/list-all?up_mid=293793435")
    ));
    assert!(
        feed_http(
            &mut plugin,
            &mut host,
            created_op,
            200,
            vec![],
            r#"{"code":0,"data":{"list":[{"id":3466573969,"title":"默认收藏夹","media_count":53}]}}"#
                .as_bytes(),
        )
        .is_empty()
    );
    let (col_op, col_task) = host.pop();
    assert!(matches!(
        col_task,
        Task::HttpStart { url, .. }
            if url.contains("/x/v3/fav/folder/collected/list?")
                && url.contains("ps=20")
                && url.contains("platform=web")
                && url.contains("up_mid=293793435")
    ));
    let root_cmds = feed_http(
        &mut plugin,
        &mut host,
        col_op,
        200,
        vec![],
        raw_fav_collected.as_bytes(),
    );
    let root_page = extract_page(&root_cmds);
    assert_valid_host_page(root_page, None);
    assert_eq!(root_page.entries[0].id, "watchlater");
    assert_eq!(root_page.entries[0].name, "稍后再看");
    assert!(root_page.entries[0].playable_folder);
    assert_eq!(root_page.entries[1].id, "fav:3466573969");
    assert_eq!(root_page.entries[1].badge.as_deref(), Some("收藏夹"));
    assert!(
        root_page
            .entries
            .iter()
            .any(|e| e.badge.as_deref() == Some("合集") && e.name == "赛博心理图鉴")
    );
    assert!(
        root_page
            .entries
            .iter()
            .any(|e| e.badge.as_deref() == Some("订阅夹") && e.name == "色差即坏苹果001宇宙")
    );
    assert!(
        !root_page.entries.iter().any(|e| e.name.contains("已失效")),
        "deleted attr=1 season must be omitted"
    );

    // 2. Graceful fallback when secondary `collected/list` returns HTTP 500 or non-zero code:
    // created folders + `稍后再看` still succeed cleanly!
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(2002),
                source_id: "favorites".into(),
                folder_id: None,
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (created_op2, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        created_op2,
        200,
        vec![],
        r#"{"code":0,"data":{"list":[{"id":3466573969,"title":"默认收藏夹","media_count":53}]}}"#
            .as_bytes(),
    );
    let (col_op2, _) = host.pop();
    let fallback_cmds = feed_http(&mut plugin, &mut host, col_op2, 502, vec![], b"Bad Gateway");
    let fallback_page = extract_page(&fallback_cmds);
    assert_eq!(fallback_page.entries.len(), 2);
    assert_eq!(fallback_page.entries[0].id, "watchlater");
    assert_eq!(fallback_page.entries[1].id, "fav:3466573969");

    // 3. Drill into subscribed `UgcSeason` -> nested 2-P `UgcPages` -> resolve flattened 4-item playlist!
    let subscribed_season_fid = FolderRoute::root(
        FolderNode::UgcSeason {
            mid: 946974,
            season_id: 2046621,
            bvid_hint: Some("BV1be41127ft".into()),
        },
        "样片日记",
    )
    .encode();
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(2003),
                source_id: "favorites".into(),
                folder_id: Some(subscribed_season_fid.clone()),
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (sv_op, _) = host.pop();
    let sv_cmds = feed_http(
        &mut plugin,
        &mut host,
        sv_op,
        200,
        vec![],
        raw_ugc_view.as_bytes(),
    );
    let sv_page = extract_page(&sv_cmds);
    assert_valid_host_page(sv_page, Some(&subscribed_season_fid));
    let multip_ep = sv_page
        .entries
        .iter()
        .find(|e| e.badge.as_deref() == Some("2P"))
        .expect("expected nested 2-P episode folder");
    assert!(multip_ep.playable_folder);
    let multip_fid = multip_ep.id.clone();

    // Drill into depth-2 `UgcPages` inside `UgcSeason`
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(2004),
                source_id: "favorites".into(),
                folder_id: Some(multip_fid.clone()),
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (mp_op, _) = host.pop();
    let mp_cmds = feed_http(
        &mut plugin,
        &mut host,
        mp_op,
        200,
        vec![],
        r#"{"code":0,"data":{"bvid":"BV1ZM4m1y7aD","title":"【新疆2.0】从阿勒泰到魔鬼城","owner":{"mid":946974,"name":"影视飓风"},"season_id":2046621,"pages":[{"cid":1624444614,"page":1,"part":"【杜比视界】正片","duration":832},{"cid":1627833902,"page":2,"part":"【画面对比】彩蛋","duration":80}]}}"#
            .as_bytes(),
    );
    let mp_page = extract_page(&mp_cmds);
    assert_valid_host_page(mp_page, Some(&multip_fid));
    assert!(mp_page.parent_id.is_some());
    assert_eq!(mp_page.breadcrumbs.len(), 2);
    assert_eq!(mp_page.breadcrumbs[0].label, "样片日记");
    assert_eq!(mp_page.entries.len(), 2);
    assert_eq!(mp_page.entries[0].id, "ugc:BV1ZM4m1y7aD:1624444614");
    assert_eq!(mp_page.entries[1].id, "ugc:BV1ZM4m1y7aD:1627833902");

    // Resolve a no-hint subscribed `UgcSeason` (`season:946974:2046621`) from `favorites` -> chains `seasons_archives_list` -> `view` -> `playurl`
    let no_hint_season = FolderRoute::root(
        FolderNode::UgcSeason {
            mid: 946974,
            season_id: 2046621,
            bvid_hint: None,
        },
        "样片日记",
    )
    .encode();
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(2005),
                source_id: "favorites".into(),
                folder_id: None,
                entry_id: no_hint_season.clone(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (arch_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        arch_op,
        200,
        vec![],
        raw_seasons_arch.as_bytes(),
    );
    let (view_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        view_op,
        200,
        vec![],
        raw_ugc_view.as_bytes(),
    );
    let (play_op, _) = host.pop();
    let play_cmds = feed_http(
        &mut plugin,
        &mut host,
        play_op,
        200,
        vec![],
        r#"{"code":0,"data":{"dash":{"duration":974,"video":[{"id":80,"codecid":7,"codecs":"avc1.640032","bandwidth":1500000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/v.m4s"}],"audio":[{"id":30280,"codecs":"mp4a.40.2","bandwidth":192000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/a.m4s"}]}}}"#
            .as_bytes(),
    );
    let resolved = extract_resolved(&play_cmds);
    assert_eq!(resolved.stream.entry_id.as_deref(), Some("BV1be41127ft"));
    let playlist_ids: Vec<&str> = resolved
        .playlist
        .iter()
        .map(|p| p.entry_id.as_str())
        .collect();
    assert_eq!(
        playlist_ids,
        [
            "BV1be41127ft",
            "BV132421A7VN",
            "ugc:BV1ZM4m1y7aD:1624444614",
            "ugc:BV1ZM4m1y7aD:1627833902",
        ]
    );
}

#[test]
fn full_pipeline_bili_user_search_up_space_lists_cheese_and_inline_actions() {
    let mut plugin = authed_warm_plugin();
    let mut host = MockHost::default();

    let raw_user_search = load_fixture("bili_user_search.json", FALLBACK_BILI_USER_SEARCH);
    let raw_space_lists = load_fixture(
        "space_seasons_series_946974.json",
        FALLBACK_SPACE_SEASONS_SERIES,
    );

    // 1. Search `recommend` with `search_type=bili_user` -> UP主 playable folder card.
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(3001),
                source_id: "recommend".into(),
                folder_id: None,
                page: None,
                query: Some("影视飓风".into()),
                filters: BTreeMap::from([("search_type".into(), "bili_user".into())]),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (search_op, search_task) = host.pop();
    assert!(matches!(
        search_task,
        Task::HttpStart { url, .. }
            if url.contains("/x/web-interface/wbi/search/type?")
                && url.contains("search_type=bili_user")
    ));
    let search_cmds = feed_http(
        &mut plugin,
        &mut host,
        search_op,
        200,
        vec![],
        raw_user_search.as_bytes(),
    );
    let search_page = extract_page(&search_cmds);
    assert_valid_host_page(search_page, None);
    let up_card = search_page
        .entries
        .iter()
        .find(|e| {
            FolderRoute::decode(&e.id)
                .is_some_and(|r| r.leaf() == &FolderNode::Space { mid: 946974 })
        })
        .expect("expected Space { mid: 946974 } card");
    assert!(up_card.playable_folder);
    let space_fid = up_card.id.clone();

    // 2. Drill into `Space { mid: 946974 }` -> exposes `SpaceLists` (`合集与系列`) + `SpaceCheese` (`UP主课堂`).
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(3002),
                source_id: "recommend".into(),
                folder_id: Some(space_fid.clone()),
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (sp_op, sp_task) = host.pop();
    assert!(matches!(
        sp_task,
        Task::HttpStart { url, .. }
            if url.contains("/x/v2/medialist/resource/list?") && url.contains("biz_id=946974")
    ));
    let sp_cmds = feed_http(
        &mut plugin,
        &mut host,
        sp_op,
        200,
        vec![],
        r#"{"code":0,"data":{"has_more":false,"media_list":[{"id":238588630,"bv_id":"BV1be41127ft","title":"零下26度的新疆","duration":974,"upper":{"mid":946974,"name":"影视飓风"},"cnt_info":{"play":3335693}}]}}"#
            .as_bytes(),
    );
    let sp_page = extract_page(&sp_cmds);
    assert_valid_host_page(sp_page, Some(&space_fid));
    let lists_entry = sp_page
        .entries
        .iter()
        .find(|e| {
            FolderRoute::decode(&e.id)
                .is_some_and(|r| r.leaf() == &FolderNode::SpaceLists { mid: 946974 })
        })
        .expect("expected SpaceLists sub-folder inside UP Space");
    assert!(
        sp_page.entries.iter().any(|e| {
            FolderRoute::decode(&e.id)
                .is_some_and(|r| r.leaf() == &FolderNode::SpaceCheese { mid: 946974 })
        }),
        "expected SpaceCheese sub-folder inside UP Space"
    );
    let lists_fid = lists_entry.id.clone();

    // 3. Drill into `SpaceLists { mid: 946974 }` -> depth-2 breadcrumbs & playable collection/series cards.
    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(3003),
                source_id: "recommend".into(),
                folder_id: Some(lists_fid.clone()),
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (sl_op, sl_task) = host.pop();
    assert!(matches!(
        sl_task,
        Task::HttpStart { url, .. }
            if url.contains("/x/polymer/web-space/seasons_series_list?")
                && url.contains("mid=946974")
    ));
    let sl_cmds = feed_http(
        &mut plugin,
        &mut host,
        sl_op,
        200,
        vec![],
        raw_space_lists.as_bytes(),
    );
    let sl_page = extract_page(&sl_cmds);
    assert_valid_host_page(sl_page, Some(&lists_fid));
    assert!(sl_page.parent_id.is_some());
    assert_eq!(sl_page.breadcrumbs.len(), 2);
    let season_card = sl_page
        .entries
        .iter()
        .find(|e| e.name.contains("样片日记"))
        .expect("expected 样片日记 UgcSeason inside SpaceLists");
    assert!(season_card.playable_folder);

    // 4. Inline row action `copy_link` copies canonical HTTPS URL to clipboard, and `open_space_946974` opens UP Space.
    let copy_cmds = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "recommend".into(),
                folder_id: Some(lists_fid.clone()),
                entry_id: season_card.id.clone(),
                action_id: "copy_link".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(copy_cmds.iter().any(|c| matches!(
        c,
        HostCommand::CopyToClipboard { text } if text.starts_with("https://") && text.contains("bilibili.com")
    )));

    let open_sp_cmds = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "recommend".into(),
                folder_id: None,
                entry_id: "BV1be41127ft".into(),
                action_id: "open_space_946974".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(open_sp_cmds.iter().any(|c| matches!(
        c,
        HostCommand::FocusSidebar {
            open: Some(true),
            mode: Some(SidebarTab::Browse),
        }
    )));
    assert!(open_sp_cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder {
            source_id,
            folder_id: Some(fid),
        } if source_id == "recommend" && fid == "space:946974"
    )));
}

/// Host-accurate `ControlHttp` (`max = 8`) & handle-accounting mock reproducing
/// `iris_plugin_host::NetworkExecutor::new_control` (`http_context_scoped = true`) where
/// `HttpStart`/`HttpRead` handles survive `generation.media` and `generation.seek` advances
/// and stay reserved in `Ledger` until explicitly closed by the guest via `host.close(...)`.
#[derive(Default)]
struct LedgerMockHost {
    next: u64,
    tasks: VecDeque<(Id, Task)>,
    pending_http_starts: BTreeSet<Id>,
    live_http_streams: BTreeSet<Id>,
    closed_streams_once: BTreeSet<Id>,
    live_blobs: BTreeMap<Id, Vec<u8>>,
    live_artifact_ops: BTreeSet<Id>,
    live_artifact_writers: BTreeSet<Id>,
    peak_control_http: usize,
}

impl LedgerMockHost {
    const CONTROL_HTTP_QUOTA: usize = 8;

    fn fresh_id(&mut self) -> Id {
        self.next += 1;
        Id(self.next)
    }

    fn live_control_http(&self) -> usize {
        self.pending_http_starts.len() + self.live_http_streams.len()
    }

    fn record_peak(&mut self) {
        self.peak_control_http = self.peak_control_http.max(self.live_control_http());
    }

    /// Simulates `scope.cancel` on `media` or `seek` advance: revokes `ArtifactBegin`/`ArtifactWrite`
    /// handles ONLY; `pending_http_starts` and `live_http_streams` are `context_scoped` and remain live!
    fn on_host_media_or_seek_advance(&mut self) {
        self.live_artifact_ops.clear();
        self.live_artifact_writers.clear();
    }

    /// Delivers `HttpResult::Response { stream_handle }` for `start_op`, transferring the
    /// `ControlHttp` reservation from `start_op` to the acknowledged `stream_handle`.
    fn deliver_http_response(
        &mut self,
        plugin: &mut BilibiliPlugin,
        cur_gen: Generation,
        start_op: Id,
        status: u16,
    ) -> (Id, Vec<HostCommand>) {
        // Note: if the guest already called `host.close(start_op)` before delivery, the host
        // may still race a queued completion; simulate acknowledged stream_handle allocation!
        self.pending_http_starts.remove(&start_op);
        assert!(
            self.live_control_http() < Self::CONTROL_HTTP_QUOTA,
            "ControlHttp quota 8/8 exceeded on response delivery"
        );
        let stream_handle = self.fresh_id();
        self.live_http_streams.insert(stream_handle);
        self.record_peak();
        let cmds = plugin
            .event(
                HostEvent::Window {
                    window: Id(1),
                    generation: cur_gen,
                    body: Box::new(HostEvent::Completed {
                        operation_id: start_op,
                        generation: cur_gen,
                        result: json!({
                            "ok": {
                                "state": "response",
                                "stream_handle": stream_handle.0.to_string(),
                                "status": status,
                                "url": "https://api.bilibili.com/mock",
                                "headers": [],
                                "written": null
                            }
                        }),
                    }),
                },
                self,
                NOW,
            )
            .unwrap();
        (stream_handle, cmds)
    }

    fn deliver_http_read_eof(
        &mut self,
        plugin: &mut BilibiliPlugin,
        cur_gen: Generation,
        read_op: Id,
        body: &[u8],
    ) -> Vec<HostCommand> {
        let blob = self.blob(body).unwrap();
        plugin
            .event(
                HostEvent::Window {
                    window: Id(1),
                    generation: cur_gen,
                    body: Box::new(HostEvent::Completed {
                        operation_id: read_op,
                        generation: cur_gen,
                        result: json!({
                            "ok": {
                                "eof": true,
                                "blob": blob.0.to_string()
                            }
                        }),
                    }),
                },
                self,
                NOW,
            )
            .unwrap()
    }
}

impl Host for LedgerMockHost {
    fn submit(&mut self, task: &Task) -> Result<Id, ErrorCode> {
        match task {
            Task::HttpStart { .. } => {
                if self.live_control_http() >= Self::CONTROL_HTTP_QUOTA {
                    return Err(ErrorCode::QuotaExceeded);
                }
                let id = self.fresh_id();
                self.pending_http_starts.insert(id);
                self.record_peak();
                self.tasks.push_back((id, task.clone()));
                Ok(id)
            }
            Task::ArtifactBegin { .. } | Task::ArtifactWrite { .. } => {
                let id = self.fresh_id();
                self.live_artifact_ops.insert(id);
                self.tasks.push_back((id, task.clone()));
                Ok(id)
            }
            _ => {
                let id = self.fresh_id();
                self.tasks.push_back((id, task.clone()));
                Ok(id)
            }
        }
    }

    fn blob(&mut self, bytes: &[u8]) -> Result<Id, ErrorCode> {
        let id = self.fresh_id();
        self.live_blobs.insert(id, bytes.to_vec());
        Ok(id)
    }

    fn take_blob(&mut self, id: Id) -> Result<Vec<u8>, ErrorCode> {
        self.live_blobs.remove(&id).ok_or(ErrorCode::StaleHandle)
    }

    fn close(&mut self, id: Id) {
        if self.pending_http_starts.remove(&id) {
            return;
        }
        if self.live_http_streams.remove(&id) {
            assert!(
                self.closed_streams_once.insert(id),
                "double-close on stream_handle {id:?}"
            );
            return;
        }
        assert!(
            !self.closed_streams_once.contains(&id),
            "double-close on already closed stream_handle {id:?}"
        );
        if self.live_blobs.remove(&id).is_some() {
            return;
        }
        if self.live_artifact_ops.remove(&id) {
            return;
        }
        let _ = self.live_artifact_writers.remove(&id);
    }

    fn random(&mut self, bytes: &mut [u8]) -> Result<(), ErrorCode> {
        bytes.fill(0x5A);
        Ok(())
    }
}

#[test]
fn rapid_media_switches_seeks_closes_and_account_resets_never_leak_control_http_or_exceed_quota() {
    let mut plugin = authed_warm_plugin();
    let mut host = LedgerMockHost::default();

    // Seed 25 distinct BV -> cid mappings so `MediaOpened` immediately fires `DanmakuXml` + `PlayerV2`.
    for cycle in 1..=25u64 {
        let bvid = format!("BV1{:09}", cycle);
        let meta = playback::VideoMeta {
            bvid: bvid.clone(),
            aid: 10_000 + cycle,
            cid: 90_000 + cycle,
            title: format!("压力测试视频 {cycle}"),
            source_id: "recommend".into(),
            entry_id: bvid.clone(),
            ..Default::default()
        };
        let mut st = plugin.windows.remove(&Id(1)).unwrap_or_default();
        plugin.remember_cid(&mut st, &meta, &bvid);
        plugin.windows.insert(Id(1), st);
    }

    let mut cur_gen = Generation::default();

    // Start a long-lived `SourceBrowse` (`popular`) before rapid video switching begins.
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: cur_gen,
                body: Box::new(HostEvent::SourceBrowse {
                    request_id: Id(9000),
                    source_id: "popular".into(),
                    folder_id: None,
                    page: None,
                    query: None,
                    filters: BTreeMap::new(),
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (browse_start_op, browse_task) = host.tasks.pop_front().unwrap();
    assert!(matches!(browse_task, Task::HttpStart { url, .. } if url.contains("/popular")));

    let mut late_orphans: Vec<Id> = Vec::new();
    let mut seek_counter = 0u64;

    for cycle in 1..=25u64 {
        cur_gen.media = Id(cycle);
        host.on_host_media_or_seek_advance();
        let bvid = format!("BV1{:09}", cycle);

        // Open video `cycle` -> cancels previous cycle's enhancement HTTP jobs immediately!
        plugin
            .event(
                HostEvent::Window {
                    window: Id(1),
                    generation: cur_gen,
                    body: Box::new(HostEvent::MediaOpened {
                        generation: cur_gen,
                        snapshot: PlaybackSnapshot {
                            media: Some(Id(500 + cycle)),
                            uri: Some(format!("iris-plugin://community.bilibili/recommend/{bvid}")),
                            duration: 300.0,
                            ..Default::default()
                        },
                    }),
                },
                &mut host,
                NOW + cycle * 1000,
            )
            .unwrap();

        // Drain any late orphaned `HttpStart` from the previous cycle to verify `reap_orphan_completion_handles`!
        for orphan_op in std::mem::take(&mut late_orphans) {
            let (orphan_stream, _) =
                host.deliver_http_response(&mut plugin, cur_gen, orphan_op, 200);
            assert!(
                !host.live_http_streams.contains(&orphan_stream),
                "reap_orphan_completion_handles must immediately close late stream_handle"
            );
            // Also verify late orphaned `ReadResult` blob is immediately closed.
            let orphan_blob = host.blob(b"late-chunk").unwrap();
            plugin
                .event(
                    HostEvent::Window {
                        window: Id(1),
                        generation: cur_gen,
                        body: Box::new(HostEvent::Completed {
                            operation_id: Id(999_000 + cycle),
                            generation: cur_gen,
                            result: json!({
                                "ok": {
                                    "eof": false,
                                    "blob": orphan_blob.0.to_string()
                                }
                            }),
                        }),
                    },
                    &mut host,
                    NOW + cycle * 1000,
                )
                .unwrap();
            assert!(
                !host.live_blobs.contains_key(&orphan_blob),
                "reap_orphan_completion_handles must immediately close late ReadResult blob"
            );
        }

        let mut dm_op_opt = None;
        let mut pv2_op_opt = None;
        let mut hb_ops = Vec::new();
        while let Some((tid, t)) = host.tasks.pop_front() {
            match t {
                Task::HttpStart { url, .. } if url.contains("/pbp/data?") => {}
                Task::HttpStart { url, .. } if url.contains("/x/v1/dm/list.so") => {
                    dm_op_opt = Some(tid);
                }
                Task::HttpStart { url, .. } if url.contains("/x/player/wbi/v2") => {
                    pv2_op_opt = Some(tid);
                }
                Task::HttpStart { url, .. } if url.contains("/heartbeat") => {
                    hb_ops.push(tid);
                }
                Task::StateWrite { .. } => {}
                other => panic!("unexpected task after MediaOpened: {other:?}"),
            }
        }
        for hb_op in hb_ops {
            let (_hb_s, _) = host.deliver_http_response(&mut plugin, cur_gen, hb_op, 200);
            let (hb_r, _) = host.tasks.pop_front().unwrap();
            host.deliver_http_read_eof(&mut plugin, cur_gen, hb_r, br#"{"code":0}"#);
        }
        let dm_op = dm_op_opt.expect("expected DanmakuXml");
        let pv2_op = pv2_op_opt.expect("expected PlayerV2");

        // Advance `DanmakuXml` into `HttpRead` (`stream_handle` allocated!) BEFORE switching or seeking.
        let (dm_stream, _) = host.deliver_http_response(&mut plugin, cur_gen, dm_op, 200);
        let (_dm_read_op, dm_read_task) =
            host.tasks.pop_front().expect("expected Danmaku HttpRead");
        assert!(matches!(dm_read_task, Task::HttpRead { handle, .. } if handle == dm_stream));
        assert!(host.live_http_streams.contains(&dm_stream));

        if cycle % 2 == 0 {
            // Complete `PlayerV2` with a subtitle track -> starts `SubtitleBcc` -> `ArtifactBegin`,
            // then SEEK mid-`ArtifactBegin` and verify subtitle re-stages & attaches cleanly!
            let (_pv2_stream, _) = host.deliver_http_response(&mut plugin, cur_gen, pv2_op, 200);
            let (pv2_read_op, _) = host.tasks.pop_front().unwrap();
            host.deliver_http_read_eof(
                &mut plugin,
                cur_gen,
                pv2_read_op,
                r#"{"code":0,"data":{"subtitle":{"subtitles":[{"lan":"zh-CN","lan_doc":"中文","subtitle_url":"https://aisubtitle.hdslb.com/bfs/subtitle/test.json"}]}}}"#
                    .as_bytes(),
            );
            let (sub_http_op, _) = host
                .tasks
                .pop_front()
                .expect("expected SubtitleBcc HttpStart");
            let (_sub_stream, _) =
                host.deliver_http_response(&mut plugin, cur_gen, sub_http_op, 200);
            let (sub_read_op, _) = host.tasks.pop_front().unwrap();
            host.deliver_http_read_eof(
                &mut plugin,
                cur_gen,
                sub_read_op,
                r#"{"body":[{"from":1.0,"to":3.5,"content":"测试字幕"}]}"#.as_bytes(),
            );
            let (_art_begin_old, art_task) =
                host.tasks.pop_front().expect("expected ArtifactBegin");
            assert!(matches!(art_task, Task::ArtifactBegin { .. }));

            // Seek advances `generation.seek`! Host revokes `ArtifactBegin`, keeps `dm_stream` alive.
            seek_counter += 1;
            cur_gen.seek = Id(seek_counter);
            host.on_host_media_or_seek_advance();
            plugin
                .event(
                    HostEvent::Window {
                        window: Id(1),
                        generation: cur_gen,
                        body: Box::new(HostEvent::Tick {
                            generation: cur_gen,
                            position: 40.0,
                            duration: 300.0,
                            paused: false,
                        }),
                    },
                    &mut host,
                    NOW + cycle * 1000 + 500,
                )
                .unwrap();
            assert!(
                host.live_http_streams.contains(&dm_stream),
                "seek must NOT drop current-media DanmakuXml stream_handle"
            );
            // `on_seek_changed_in_media` re-staged `ArtifactBegin`, and `Tick` also fired a `StateWrite` + `Heartbeat`!
            let mut restaged_art_op = None;
            while let Some((tid, t)) = host.tasks.pop_front() {
                match t {
                    Task::ArtifactBegin { .. } => restaged_art_op = Some(tid),
                    Task::HttpStart { url, .. } if url.contains("/heartbeat") => {
                        let (_hb_s, _) = host.deliver_http_response(&mut plugin, cur_gen, tid, 200);
                        let (hb_r, _) = host.tasks.pop_front().unwrap();
                        host.deliver_http_read_eof(&mut plugin, cur_gen, hb_r, br#"{"code":0}"#);
                    }
                    _ => {}
                }
            }
            let art_begin_new =
                restaged_art_op.expect("seek must re-stage interrupted subtitle ArtifactBegin");
            let writer_id = host.fresh_id();
            host.live_artifact_writers.insert(writer_id);
            plugin
                .event(
                    HostEvent::Window {
                        window: Id(1),
                        generation: cur_gen,
                        body: Box::new(HostEvent::Completed {
                            operation_id: art_begin_new,
                            generation: cur_gen,
                            result: json!({
                                "ok": { "artifact_writer": writer_id.0.to_string() }
                            }),
                        }),
                    },
                    &mut host,
                    NOW + cycle * 1000 + 600,
                )
                .unwrap();
            let (art_write_op, _) = host.tasks.pop_front().expect("expected ArtifactWrite");
            // Host consumes `writer_id` on `finish: true` and returns `artifact_id`.
            host.live_artifact_writers.remove(&writer_id);
            let artifact_id = host.fresh_id();
            let sub_cmds = plugin
                .event(
                    HostEvent::Window {
                        window: Id(1),
                        generation: cur_gen,
                        body: Box::new(HostEvent::Completed {
                            operation_id: art_write_op,
                            generation: cur_gen,
                            result: json!({
                                "ok": {
                                    "artifact": artifact_id.0.to_string(),
                                    "bytes": "64",
                                    "format": "web_vtt"
                                }
                            }),
                        }),
                    },
                    &mut host,
                    NOW + cycle * 1000 + 700,
                )
                .unwrap();
            assert!(
                sub_cmds
                    .iter()
                    .any(|c| matches!(c, HostCommand::AttachSubtitle { .. })),
                "re-staged subtitle after seek must attach cleanly"
            );
        } else {
            // Leave `pv2_op` in-flight when the next `MediaOpened` arrives to test orphan reaping!
            late_orphans.push(pv2_op);
        }

        assert!(
            host.live_control_http() <= 6,
            "cycle {cycle}: live ControlHttp {} exceeded plugin cap 6 (< 8)",
            host.live_control_http()
        );
    }

    // `MediaClosed` immediately cancels cycle 25's in-flight `DanmakuXml` `stream_handle` + `PlayerV2`!
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: cur_gen,
                body: Box::new(HostEvent::MediaClosed {
                    generation: cur_gen,
                }),
            },
            &mut host,
            NOW + 90_000,
        )
        .unwrap();
    late_orphans.clear();
    while let Some((tid, t)) = host.tasks.pop_front() {
        if let Task::HttpStart { url, .. } = t
            && url.contains("/heartbeat")
        {
            let (_hb_s, _) = host.deliver_http_response(&mut plugin, cur_gen, tid, 200);
            let (hb_r, _) = host.tasks.pop_front().unwrap();
            host.deliver_http_read_eof(&mut plugin, cur_gen, hb_r, br#"{"code":0}"#);
        }
    }

    // And the original `popular` `SourceBrowse` from before all 25 media switches & seeks STILL completes!
    assert!(
        host.pending_http_starts.contains(&browse_start_op),
        "long-lived context-scoped Browse must survive 25 media switches & seeks"
    );
    let (_b_stream, _) = host.deliver_http_response(&mut plugin, cur_gen, browse_start_op, 200);
    let (b_read, _) = host.tasks.pop_front().unwrap();
    let browse_cmds = host.deliver_http_read_eof(
        &mut plugin,
        cur_gen,
        b_read,
        r#"{"code":0,"data":{"list":[{"bvid":"BV1xx411c7mD","title":"热门视频"}],"no_more":true}}"#
            .as_bytes(),
    );
    assert!(
        browse_cmds.iter().any(|c| matches!(
            c,
            HostCommand::ProvideSourcePage {
                request_id: Id(9000),
                ..
            }
        )),
        "context-scoped Browse must deliver ProvideSourcePage after 25 media switches"
    );

    // Also verify cross-window `logout` (`account_reset`) combined with a simultaneous `media` advance
    // in Window 1 closes Window 1's active `HttpRead` `stream_handle` without leaking!
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: cur_gen,
                body: Box::new(HostEvent::SourceBrowse {
                    request_id: Id(9001),
                    source_id: "favorites".into(),
                    folder_id: None,
                    page: None,
                    query: None,
                    filters: BTreeMap::new(),
                }),
            },
            &mut host,
            NOW + 91_000,
        )
        .unwrap();
    let (fav_start, _) = host.tasks.pop_front().unwrap();
    let (fav_stream, _) = host.deliver_http_response(&mut plugin, cur_gen, fav_start, 200);
    let (_fav_read, _) = host.tasks.pop_front().unwrap();
    assert!(host.live_http_streams.contains(&fav_stream));

    // Window 2 logs out while Window 1 advances `generation.media` in the SAME `context`.
    plugin
        .event(
            HostEvent::Window {
                window: Id(2),
                generation: Generation::default(),
                body: Box::new(HostEvent::Action {
                    id: "logout".into(),
                    value: None,
                    snapshot: None,
                }),
            },
            &mut host,
            NOW + 92_000,
        )
        .unwrap();
    let _ = host.tasks.pop_front(); // logout SecretWrite
    cur_gen.media = Id(99);
    host.on_host_media_or_seek_advance();
    let reset_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: cur_gen,
                body: Box::new(HostEvent::StateChanged {
                    generation: cur_gen,
                    snapshot: Default::default(),
                }),
            },
            &mut host,
            NOW + 93_000,
        )
        .unwrap();
    assert!(
        !host.live_http_streams.contains(&fav_stream),
        "flush_account_reset after same-context media advance must close active stream_handle"
    );
    assert!(reset_cmds.iter().any(|c| matches!(
        c,
        HostCommand::SourceError {
            request_id: Id(9001),
            ..
        }
    )));

    assert_eq!(
        host.live_control_http(),
        0,
        "zero ControlHttp handles may remain leaked after completion"
    );
    assert!(
        host.live_blobs.is_empty(),
        "zero ReadResult blobs may remain leaked"
    );
    assert!(
        host.live_artifact_writers.is_empty(),
        "zero ArtifactWriters may remain leaked"
    );
    assert!(
        host.peak_control_http <= 6,
        "peak ControlHttp ({}) must stay strictly below Ledger cap 8",
        host.peak_control_http
    );
}
