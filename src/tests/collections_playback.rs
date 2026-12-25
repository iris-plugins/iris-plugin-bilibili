//! End-to-end `MockHost` tests for multi-section + multi-P `ugc_season` playback,
//! `playable_folder` Host Invariants #1 & #2 (`SwitchVariant` on folder play),
//! UP Series / Favorites / Watchlater / UP Space / Bangumi Section resolution,
//! B站课堂 (Cheese / PUGV) flows + danmaku/subtitle/resume/`type=10` heartbeat,
//! `HostEvent::SourceEntryAction` (all 5 shared action IDs), and `open_directory`.

use super::*;
use iris_plugin_sdk::api::{
    SidebarTab,
    v2::source::{PlaybackSnapshot, PlaylistEntry, ResolvedMedia},
};

const NOW: u64 = 1_700_000_000_000;

fn load_fixture(name: &str, fallback: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name);
    std::fs::read_to_string(path).unwrap_or_else(|_| fallback.to_owned())
}

const FALLBACK_UGC_VIEW_SEASON: &str = r#"{"code":0,"data":{"bvid":"BV1be41127ft","aid":238588630,"videos":1,"pic":"http://i2.hdslb.com/bfs/archive/e2.jpg","title":"零下26度的新疆，跟着影视飓风去拍样片！","owner":{"mid":946974,"name":"影视飓风"},"cid":1401371056,"season_id":2046621,"pages":[{"cid":1401371056,"page":1,"part":"零下26度的新疆","duration":974}],"ugc_season":{"id":2046621,"title":"样片日记","mid":946974,"sections":[{"season_id":2046621,"id":2350719,"title":"正片","episodes":[{"aid":238588630,"cid":1401371056,"bvid":"BV1be41127ft","title":"【新疆】5个南方人","arc":{"pic":"http://i2.hdslb.com/bfs/archive/e2.jpg","duration":974},"pages":[{"cid":1401371056,"page":1,"part":"P1","duration":974}]},{"aid":1600286896,"cid":1433109361,"bvid":"BV132421A7VN","title":"【威海】凌晨五点","arc":{"pic":"http://i2.hdslb.com/bfs/archive/a4.jpg","duration":1059},"pages":[{"cid":1433109361,"page":1,"part":"P1","duration":1059}]},{"aid":1306367060,"cid":1624444614,"bvid":"BV1ZM4m1y7aD","title":"【新疆2.0】从阿勒泰到魔鬼城","arc":{"pic":"http://i2.hdslb.com/bfs/archive/fa.jpg","duration":912},"pages":[{"cid":1624444614,"page":1,"part":"杜比视界","duration":832},{"cid":1627833902,"page":2,"part":"画面对比","duration":80}]}]}]}}}"#;
const FALLBACK_SEASONS_ARCHIVES: &str = r#"{"code":0,"data":{"archives":[{"aid":238588630,"bvid":"BV1be41127ft","duration":974,"title":"零下26度的新疆"}],"meta":{"mid":946974,"season_id":2046621,"title":"样片日记"}}}"#;
const FALLBACK_SERIES_ARCHIVES: &str = r#"{"code":0,"data":{"archives":[{"aid":117822915217872,"bvid":"BV1b8SFz4EWN","title":"第一集","duration":773,"upMid":37974444},{"aid":117816187422225,"bvid":"BV1q6UJz4Emm","title":"第二集","duration":712,"upMid":37974444}]}}"#;
const FALLBACK_PGC_SEASON: &str = r#"{"code":0,"result":{"season_id":43164,"season_title":"孤独摇滚！","cover":"https://i0.hdslb.com/bfs/bangumi/image/c.jpg","episodes":[{"aid":944573356,"bvid":"BV1yW4y1j7Ft","cid":875212290,"duration":1415000,"ep_id":693247,"id":693247,"title":"1","long_title":"孤独的转机"}],"section":[{"id":86531,"title":"PV","episodes":[{"aid":260945221,"bvid":"BV19e411K7kP","cid":865209454,"duration":89000,"ep_id":681527,"id":681527,"title":"PV","long_title":""}]}]}}"#;
const FALLBACK_CHEESE_LOCKED: &str = r#"{"code":-403,"message":"访问权限不足"}"#;

fn warm_plugin() -> BilibiliPlugin {
    BilibiliPlugin {
        wbi: crate::auth::WbiKeys {
            img_key: "7cd084941338484aae1ad9425b84077c".into(),
            sub_key: "4932caff0ff746eab6f01bf08b70ac45".into(),
            updated_secs: NOW / 1000,
        },
        ..BilibiliPlugin::default()
    }
}

fn dash_playurl_bytes() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "code": 0,
        "data": {
            "dash": {
                "duration": 180,
                "video": [
                    {
                        "id": 120,
                        "codecid": 12,
                        "codecs": "hev1.1.6.L150.90",
                        "bandwidth": 6_000_000,
                        "baseUrl": "https://upos-sz-mirrorcos.bilivideo.com/4k_hevc.m4s"
                    },
                    {
                        "id": 64,
                        "codecid": 7,
                        "codecs": "avc1.64001F",
                        "bandwidth": 1_200_000,
                        "baseUrl": "https://upos-sz-mirrorcos.bilivideo.com/720_avc.m4s"
                    }
                ],
                "audio": [
                    {
                        "id": 30280,
                        "codecs": "mp4a.40.2",
                        "bandwidth": 192_000,
                        "baseUrl": "https://upos-sz-mirrorcos.bilivideo.com/audio.m4s"
                    }
                ]
            }
        }
    }))
    .unwrap()
}

fn extract_resolved_media(cmds: &[HostCommand]) -> &ResolvedMedia {
    cmds.iter()
        .find_map(|c| match c {
            HostCommand::ResolveStream { media, .. } => Some(&**media),
            _ => None,
        })
        .expect("expected HostCommand::ResolveStream")
}

fn assert_playable_folder_invariant_1(media: &ResolvedMedia, folder_id: &str) {
    let stream_entry = media
        .stream
        .entry_id
        .as_deref()
        .expect("resolved folder stream must carry concrete child entry_id");
    assert_ne!(
        stream_entry, folder_id,
        "stream.entry_id must NEVER equal playable_folder ID ({folder_id})"
    );
    assert!(
        media.playlist.iter().any(|p| p.entry_id == stream_entry),
        "stream.entry_id ({stream_entry}) must match an item inside ResolvedMedia.playlist"
    );
}

#[test]
fn multi_section_and_multi_p_ugc_season_flattens_playlist_and_slides_large_windows() {
    // 1. Live fixture `BV1be41127ft` has 1 section with 3 episodes where episode 3 (`BV1ZM4m1y7aD`) is 2-P -> 4 total playable entries!
    let raw_ugc_view = load_fixture(
        "ugc_view_season_BV1be41127ft.json",
        FALLBACK_UGC_VIEW_SEASON,
    );
    let fixture_json: Value = serde_json::from_str(&raw_ugc_view).unwrap();
    let meta1 = playback::parse_ugc_view(&fixture_json, None, 1, "recommend").unwrap();
    assert_eq!(meta1.season_id, Some(2046621));
    assert_eq!(meta1.up_mid, Some(946974));
    assert_eq!(
        meta1.directory_folder_id.as_deref(),
        Some("season:946974:2046621:BV1be41127ft")
    );
    let ids: Vec<&str> = meta1.playlist.iter().map(|p| p.entry_id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "BV1be41127ft",
            "BV132421A7VN",
            "ugc:BV1ZM4m1y7aD:1624444614",
            "ugc:BV1ZM4m1y7aD:1627833902",
        ]
    );

    // 2. Multi-section `ugc_season` (with an empty section 0 + 2 populated sections + multi-P episode being played directly on P2).
    let multi_sec_view = json!({
        "code": 0,
        "data": {
            "bvid": "BV1ZM4m1y7aD",
            "aid": 1306367060u64,
            "cid": 1624444614u64,
            "title": "新疆2.0多P正片",
            "pic": "https://i0.hdslb.com/bfs/archive/cover.jpg",
            "owner": {"mid": 946974, "name": "影视飓风"},
            "pages": [
                {"cid": 1624444614u64, "page": 1, "part": "杜比正片", "duration": 832},
                {"cid": 1627833902u64, "page": 2, "part": "画面对比", "duration": 80}
            ],
            "ugc_season": {
                "id": 2046621,
                "mid": 946974,
                "title": "样片日记",
                "sections": [
                    {"id": 10, "title": "空章节", "episodes": []},
                    {
                        "id": 11,
                        "title": "第一章",
                        "episodes": [
                            {"bvid": "BV1be41127ft", "aid": 238588630, "cid": 1401371056, "title": "新疆篇"},
                            {
                                "bvid": "BV1ZM4m1y7aD",
                                "aid": 1306367060u64,
                                "cid": 1624444614u64,
                                "title": "阿勒泰篇",
                                "pages": [
                                    {"cid": 1624444614u64, "page": 1, "part": "杜比正片", "duration": 832},
                                    {"cid": 1627833902u64, "page": 2, "part": "画面对比", "duration": 80}
                                ]
                            }
                        ]
                    },
                    {
                        "id": 12,
                        "title": "幕后花絮",
                        "episodes": [
                            {"bvid": "BV132421A7VN", "aid": 1600286896, "cid": 1433109361, "title": "威海日出"}
                        ]
                    }
                ]
            }
        }
    });

    let mut plugin = warm_plugin();
    let mut host = MockHost::default();
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(101),
                source_id: "recommend".into(),
                folder_id: None,
                entry_id: "ugc:BV1ZM4m1y7aD:1627833902".into(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();

    // Because `cid` (`1627833902`) is known upfront on `ugc:BV...:cid` and WBI is warm,
    // `view` and `wbi/playurl` fire concurrently in parallel!
    let (view_op, view_task) = host.pop();
    let (play_op, play_task) = host.pop();
    assert!(
        matches!(view_task, Task::HttpStart { url, .. } if url.contains("/x/web-interface/view"))
    );
    assert!(
        matches!(play_task, Task::HttpStart { url, .. } if url.contains("/x/player/wbi/playurl") && url.contains("cid=1627833902"))
    );
    let early = feed_http(
        &mut plugin,
        &mut host,
        view_op,
        200,
        vec![],
        &serde_json::to_vec(&multi_sec_view).unwrap(),
    );
    assert!(early.is_empty());
    let cmds = feed_http(
        &mut plugin,
        &mut host,
        play_op,
        200,
        vec![],
        &dash_playurl_bytes(),
    );
    let media = extract_resolved_media(&cmds);
    assert_eq!(
        media.stream.entry_id.as_deref(),
        Some("ugc:BV1ZM4m1y7aD:1627833902")
    );
    let titles: Vec<&str> = media.playlist.iter().map(|p| p.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "[第一章] 新疆篇",
            "[第一章] 阿勒泰篇 · P1 杜比正片",
            "[第一章] 阿勒泰篇 · P2 画面对比",
            "[幕后花絮] 威海日出",
        ]
    );

    // Adopt NowPlaying and verify `next_part` crosses from Section 1 P2 straight into Section 2!
    plugin
        .event(
            win(HostEvent::MediaOpened {
                generation: Generation::default(),
                snapshot: PlaybackSnapshot {
                    media: Some(Id(1)),
                    uri: Some(
                        "iris-plugin://community.bilibili/recommend/ugc%3ABV1ZM4m1y7aD%3A1627833902"
                            .into(),
                    ),
                    ..Default::default()
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    host.tasks.clear();
    let next_cmds = plugin
        .event(
            win(HostEvent::Command {
                id: "next_part".into(),
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(next_cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceEntry { entry_id, .. } if entry_id == "BV132421A7VN"
    )));

    // 3. Large 700-episode sliding window keeps all 700 in NowPlaying while bounding IPC envelope < 64 KiB
    // and stripping all bidi/BOM characters + out-of-range durations.
    let huge_list: Vec<PlaylistEntry> = (1..=700)
        .map(|i| PlaylistEntry {
            details: None,
            variants: Vec::new(),
            source_id: "cheese".into(),
            entry_id: format!("cheese:ep:{}", 2_800_000 + i),
            title: format!(
                "\u{FEFF}[第{}章]\u{200E} P{i} 深入理解计算机系统与现代编译器架构实战精讲课时",
                (i - 1) / 50 + 1
            ),
            kind: None,
            duration: Some(if i == 550 { 999_999.0 } else { 1200.0 }),
            subtitle: Some("B站课堂\u{061C} · 高清课时".into()),
        })
        .collect();
    let active_id = "cheese:ep:2800550";
    let huge_meta = playback::VideoMeta {
        aid: 100,
        cid: 200,
        ep_id: Some(2_800_550),
        season_id: Some(556),
        is_cheese: true,
        title: "\u{FEFF}课时 550\u{200F}".into(),
        source_id: "cheese".into(),
        entry_id: active_id.into(),
        playlist: huge_list,
        part_index: 550,
        part_count: 700,
        ..playback::VideoMeta::default()
    };
    let np = crate::library::NowPlaying::from_meta(&huge_meta);
    assert_eq!(np.playlist.len(), 700);
    assert_eq!(np.neighbor(1).unwrap().entry_id, "cheese:ep:2800551");
    assert_eq!(np.neighbor(-1).unwrap().entry_id, "cheese:ep:2800549");

    let play_val: Value = serde_json::from_slice(&dash_playurl_bytes()).unwrap();
    let resolved = playback::build_vod_media(
        &play_val,
        &huge_meta,
        None,
        &Preferences::default(),
        &StoredSession::default(),
    )
    .unwrap();
    assert_eq!(resolved.stream.title.as_deref(), Some("课时 550"));
    let active_item = resolved
        .playlist
        .iter()
        .find(|p| p.entry_id == active_id)
        .expect("centered window must retain active item #550");
    assert!(!active_item.title.contains('\u{FEFF}') && !active_item.title.contains('\u{200E}'));
    assert!(
        !active_item
            .subtitle
            .as_deref()
            .unwrap_or("")
            .contains('\u{061C}')
    );
    assert_eq!(
        active_item.duration, None,
        "duration > 604800s must be stripped for host validation safety"
    );

    let ipc_cmd = HostCommand::ResolveStream {
        request_id: Id(999),
        media: Box::new(resolved),
    };
    let ipc_len = serde_json::to_vec(&ipc_cmd).unwrap().len();
    assert!(
        ipc_len < 62 * 1024,
        "ResolveStream envelope ({ipc_len} B) must stay safely under 64 KiB MESSAGE_LIMIT"
    );
}

#[test]
fn playable_folder_invariants_1_and_2_hold_for_seasons_series_favs_watchlater_space_and_pgc_sections()
 {
    let raw_seasons_arch = load_fixture("seasons_archives_2046621.json", FALLBACK_SEASONS_ARCHIVES);
    let raw_ugc_view = load_fixture(
        "ugc_view_season_BV1be41127ft.json",
        FALLBACK_UGC_VIEW_SEASON,
    );
    let raw_series_arch = load_fixture("series_archives_5206987.json", FALLBACK_SERIES_ARCHIVES);
    let raw_pgc_season = load_fixture("pgc_season_ss43164.json", FALLBACK_PGC_SEASON);

    let mut plugin = warm_plugin();
    plugin.session =
        StoredSession::parse_cookie_input("SESSDATA=logged_in; DedeUserID=946974", "buvid_dev")
            .unwrap();
    let mut host = MockHost::default();

    // A. `UgcSeason` playable folder without `bvid_hint` (nested depth-2 FolderRoute!) chains
    // `seasons_archives_list` (with Space Referer) -> `view` -> `playurl`, AND honors `SwitchVariant`!
    let nested_season_route =
        route::FolderRoute::root(route::FolderNode::Space { mid: 946974 }, "影视飓风")
            .child(
                route::FolderNode::UgcSeason {
                    mid: 946974,
                    season_id: 2046621,
                    bvid_hint: None,
                },
                "合集·样片日记",
            )
            .encode();

    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(201),
                source_id: "favorites".into(),
                folder_id: None,
                entry_id: nested_season_route.clone(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (arch_op, arch_task) = host.pop();
    let Task::HttpStart { url, headers, .. } = arch_task else {
        panic!("expected seasons_archives_list HttpStart");
    };
    assert!(url.contains("/x/polymer/web-space/seasons_archives_list"));
    assert!(url.contains("season_id=2046621"));
    assert!(
        headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("referer") && v == "https://space.bilibili.com/")
    );

    feed_http(
        &mut plugin,
        &mut host,
        arch_op,
        200,
        vec![],
        raw_seasons_arch.as_bytes(),
    );
    let (view_op, view_task) = host.pop();
    assert!(matches!(view_task, Task::HttpStart { url, .. } if url.contains("bvid=BV1be41127ft")));
    feed_http(
        &mut plugin,
        &mut host,
        view_op,
        200,
        vec![],
        raw_ugc_view.as_bytes(),
    );
    let (play_op, _) = host.pop();
    let cmds = feed_http(
        &mut plugin,
        &mut host,
        play_op,
        200,
        vec![],
        &dash_playurl_bytes(),
    );
    let media = extract_resolved_media(&cmds);
    assert_playable_folder_invariant_1(media, &nested_season_route);
    assert_eq!(media.stream.entry_id.as_deref(), Some("BV1be41127ft"));
    assert_eq!(media.stream.active_variant.as_deref(), Some("v.120.hevc"));

    // Host Invariant #2: `SwitchVariant` on episode 1 re-sends `entry_id = nested_season_route` with `variant = Some("v.64.avc")`!
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(202),
                source_id: "favorites".into(),
                folder_id: None,
                entry_id: nested_season_route.clone(),
                variant: Some("v.64.avc".into()),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (arch_op2, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        arch_op2,
        200,
        vec![],
        raw_seasons_arch.as_bytes(),
    );
    // `/view` hits `view_cache` immediately (0 extra view HTTP!) and goes straight to `playurl`!
    let (play_op2, play_task2) = host.pop();
    assert!(
        matches!(play_task2, Task::HttpStart { url, .. } if url.contains("/x/player/wbi/playurl"))
    );
    let cmds2 = feed_http(
        &mut plugin,
        &mut host,
        play_op2,
        200,
        vec![],
        &dash_playurl_bytes(),
    );
    let media2 = extract_resolved_media(&cmds2);
    assert_playable_folder_invariant_1(media2, &nested_season_route);
    assert_eq!(
        media2.stream.active_variant.as_deref(),
        Some("v.64.avc"),
        "SwitchVariant on playable_folder must forward requested variant to episode 1"
    );

    // B. UP Series URL with `?bvid=BV1q6UJz4Emm` PlayHint selects the hinted video inside the series playlist!
    plugin
        .event(
            win(HostEvent::ResolveUrl {
                request_id: Id(203),
                url: "https://www.bilibili.com/list/37974444?sid=5206987&bvid=BV1q6UJz4Emm".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (sr_op, sr_task) = host.pop();
    assert!(
        matches!(sr_task, Task::HttpStart { url, .. } if url.contains("medialist/resource/list?type=5&biz_id=5206987"))
    );
    feed_http(
        &mut plugin,
        &mut host,
        sr_op,
        200,
        vec![],
        raw_series_arch.as_bytes(),
    );
    let (sr_view_op, sr_view_task) = host.pop();
    assert!(
        matches!(sr_view_task, Task::HttpStart { url, .. } if url.contains("bvid=BV1q6UJz4Emm"))
    );
    feed_http(
        &mut plugin,
        &mut host,
        sr_view_op,
        200,
        vec![],
        r#"{"code":0,"data":{"bvid":"BV1q6UJz4Emm","aid":117816187422225,"cid":998877,"title":"系列第二集","owner":{"mid":37974444,"name":"虎哥"},"pages":[{"cid":998877,"page":1,"part":"P1"}]}}"#.as_bytes(),
    );
    let (sr_play_op, _) = host.pop();
    let sr_cmds = feed_http(
        &mut plugin,
        &mut host,
        sr_play_op,
        200,
        vec![],
        &dash_playurl_bytes(),
    );
    let sr_media = extract_resolved_media(&sr_cmds);
    assert_eq!(sr_media.stream.entry_id.as_deref(), Some("BV1q6UJz4Emm"));
    assert_eq!(sr_media.playlist.len(), 2);
    assert_eq!(sr_media.playlist[0].entry_id, "BV1b8SFz4EWN");
    assert_eq!(sr_media.playlist[1].entry_id, "BV1q6UJz4Emm");

    // C. Bangumi Extra Section (`PgcSection` `ss:43164:sec:86531`) resolves PV `ep:681527` cleanly!
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(204),
                source_id: "bangumi".into(),
                folder_id: None,
                entry_id: "ss:43164:sec:86531".into(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (pgc_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        pgc_op,
        200,
        vec![],
        raw_pgc_season.as_bytes(),
    );
    let (pgc_play_op, pgc_play_task) = host.pop();
    assert!(
        matches!(pgc_play_task, Task::HttpStart { url, .. } if url.contains("ep_id=681527") && url.contains("cid=865209454"))
    );
    let pgc_cmds = feed_http(
        &mut plugin,
        &mut host,
        pgc_play_op,
        200,
        vec![],
        &dash_playurl_bytes(),
    );
    let pgc_media = extract_resolved_media(&pgc_cmds);
    assert_playable_folder_invariant_1(pgc_media, "ss:43164:sec:86531");
    assert_eq!(pgc_media.stream.entry_id.as_deref(), Some("ep:681527"));

    // D. Watchlater requires auth when logged out, and resolves `/x/v2/history/toview/web` when logged in!
    let mut anon_plugin = warm_plugin();
    let anon_cmds = anon_plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(205),
                source_id: "favorites".into(),
                folder_id: None,
                entry_id: "watchlater".into(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        anon_cmds.as_slice(),
        [HostCommand::SourceError {
            kind: SourceErrorKind::Auth,
            ..
        }]
    ));

    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(206),
                source_id: "favorites".into(),
                folder_id: None,
                entry_id: "watchlater".into(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (wl_op, wl_task) = host.pop();
    assert!(
        matches!(wl_task, Task::HttpStart { url, .. } if url.contains("/x/v2/history/toview/web"))
    );
    feed_http(
        &mut plugin,
        &mut host,
        wl_op,
        200,
        vec![],
        r#"{"code":0,"data":{"count":1,"list":[{"aid":500,"bvid":"BV1WL411c7mD","cid":601,"title":"稍后再看多P","duration":300,"videos":2}]}}"#.as_bytes(),
    );
    let (wl_view_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        wl_view_op,
        200,
        vec![],
        r#"{"code":0,"data":{"bvid":"BV1WL411c7mD","aid":500,"cid":601,"title":"稍后再看多P","owner":{"mid":88,"name":"UP"},"pages":[{"cid":601,"page":1,"part":"上"},{"cid":602,"page":2,"part":"下"}]}}"#.as_bytes(),
    );
    let (wl_play_op, _) = host.pop();
    let wl_cmds = feed_http(
        &mut plugin,
        &mut host,
        wl_play_op,
        200,
        vec![],
        &dash_playurl_bytes(),
    );
    let wl_media = extract_resolved_media(&wl_cmds);
    // Multi-P first item in Watchlater splices `ugc:BV1WL411c7mD:601` into playlist so Invariant #1 holds!
    assert_playable_folder_invariant_1(wl_media, "watchlater");
    assert_eq!(
        wl_media.stream.entry_id.as_deref(),
        Some("ugc:BV1WL411c7mD:601")
    );
    assert_eq!(wl_media.playlist.len(), 2);
}

#[test]
fn cheese_resolve_referer_404_403_danmaku_aid_subtitles_resume_and_type10_heartbeat_work() {
    let raw_cheese_locked = load_fixture(
        "cheese_playurl_locked_ep2832255.json",
        FALLBACK_CHEESE_LOCKED,
    );

    let mut plugin = warm_plugin();
    plugin.session = StoredSession::parse_cookie_input(
        "SESSDATA=cheese_sess; bili_jct=csrf_cheese; DedeUserID=42",
        "buvid_dev",
    )
    .unwrap();
    let mut host = MockHost::default();

    // 1. `ResolveUrl` on `/cheese/play/ss367705865` hits PUGV `season/v2` with Cheese Referer (NOT Bangumi!)
    plugin
        .event(
            win(HostEvent::ResolveUrl {
                request_id: Id(301),
                url: "https://www.bilibili.com/cheese/play/ss367705865".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (cs_op, cs_task) = host.pop();
    let Task::HttpStart { url, headers, .. } = cs_task else {
        panic!("expected Cheese season/v2 HttpStart");
    };
    assert_eq!(
        url,
        "https://api.bilibili.com/pugv/view/web/season/v2?season_id=367705865"
    );
    assert!(headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("referer") && v == "https://www.bilibili.com/cheese/play/ss367705865"
    }));
    let not_found = feed_http(
        &mut plugin,
        &mut host,
        cs_op,
        200,
        vec![],
        r#"{"code":-404,"message":"啥都木有"}"#.as_bytes(),
    );
    assert!(matches!(
        not_found.as_slice(),
        [HostCommand::SourceError {
            request_id: Id(301),
            kind: SourceErrorKind::NotFound,
            ..
        }]
    ));

    // `-403` locked response maps cleanly to `SourceErrorKind::Auth`.
    plugin
        .event(
            win(HostEvent::ResolveUrl {
                request_id: Id(302),
                url: "https://www.bilibili.com/cheese/play/ep2832255".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (locked_op, locked_task) = host.pop();
    assert!(
        matches!(locked_task, Task::HttpStart { url, .. } if url.contains("/pugv/view/web/season/v2?ep_id=2832255"))
    );
    let auth_err = feed_http(
        &mut plugin,
        &mut host,
        locked_op,
        200,
        vec![],
        raw_cheese_locked.as_bytes(),
    );
    assert!(matches!(
        auth_err.as_slice(),
        [HostCommand::SourceError {
            request_id: Id(302),
            kind: SourceErrorKind::Auth,
            ..
        }]
    ));

    // 2. Cheese lesson opened in player (`bvid` empty, 48-bit `aid`, `cid`, `ep_id`, `season_id`):
    // verifies CidCache, dock "节" badge, XML danmaku, `aid`-signed WBI `player/wbi/v2` subtitles,
    // `cheese:ep:<id>` watch resume, `type=10` cloud heartbeat, and `open_directory` command!
    let cheese_meta = playback::VideoMeta {
        bvid: String::new(),
        aid: 117_126_845_171_772,
        cid: 41_092_647_856,
        ep_id: Some(2_831_410),
        season_id: Some(367_705_865),
        is_cheese: true,
        up_mid: Some(12345),
        directory_folder_id: Some("cheese:ss:367705865".into()),
        title: "先导课：课程体系导学".into(),
        source_id: "cheese".into(),
        entry_id: "cheese:ep:2831410".into(),
        playlist: vec![
            PlaylistEntry {
                details: None,
                variants: Vec::new(),
                source_id: "cheese".into(),
                entry_id: "cheese:ep:2831410".into(),
                title: "P1 先导课".into(),
                kind: None,
                duration: Some(600.0),
                subtitle: None,
            },
            PlaylistEntry {
                details: None,
                variants: Vec::new(),
                source_id: "cheese".into(),
                entry_id: "cheese:ep:2832258".into(),
                title: "P2 试看课".into(),
                kind: None,
                duration: Some(1200.0),
                subtitle: None,
            },
        ],
        series_title: "人像摄影实战课".into(),
        owner: "讲师甲".into(),
        cover: "https://archive.biliimg.com/bfs/archive/c.jpg".into(),
        part_index: 1,
        part_count: 15,
    };
    {
        let mut st = plugin.windows.remove(&Id(1)).unwrap_or_default();
        plugin.remember_cid(&mut st, &cheese_meta, "cheese:ss:367705865");
        plugin.windows.insert(Id(1), st);
    }

    let opened_cmds = plugin
        .event(
            win(HostEvent::MediaOpened {
                generation: Generation::default(),
                snapshot: PlaybackSnapshot {
                    media: Some(Id(88)),
                    uri: Some(
                        "iris-plugin://community.bilibili/cheese/cheese%3Aep%3A2831410".into(),
                    ),
                    duration: 600.0,
                    ..Default::default()
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();

    // Dock badge renders "第 1 / 15 节".
    let badges = opened_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::SetStatuses { badges } => Some(badges),
            _ => None,
        })
        .expect("expected SetStatuses");
    assert_eq!(badges[0].text, "第 1 / 15 节");

    // XML danmaku + `aid`-only WBI `/x/player/wbi/v2` both fire cleanly!
    let (_dm_op, dm_task) = host.pop();
    let (_pv2_op, pv2_task) = host.pop();
    assert!(matches!(dm_task, Task::HttpStart { url, .. } if url.contains("oid=41092647856")));
    assert!(
        matches!(pv2_task, Task::HttpStart { url, .. } if url.contains("/x/player/wbi/v2?") && url.contains("aid=117126845171772") && url.contains("cid=41092647856") && url.contains("w_rid=") && !url.contains("bvid="))
    );

    // Tick at 75s saves `cheese:ep:2831410` locally and sends `type=10` Cheese heartbeat!
    plugin
        .event(
            win(HostEvent::Tick {
                generation: Generation::default(),
                position: 75.0,
                duration: 600.0,
                paused: false,
            }),
            &mut host,
            NOW + 75_000,
        )
        .unwrap();
    assert_eq!(
        plugin.resume_position_for("cheese:ep:2831410", 41_092_647_856),
        Some(75.0)
    );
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
        .expect("expected Cheese heartbeat POST");
    assert!(hb_body.contains("type=10&sub_type=0"));
    assert!(hb_body.contains("aid=117126845171772"));
    assert!(hb_body.contains("cid=41092647856"));
    assert!(hb_body.contains("sid=367705865"));
    assert!(hb_body.contains("epid=2831410"));
    assert!(hb_body.contains("played_time=75"));
    assert!(hb_body.contains("csrf=csrf_cheese"));

    // `open_directory` command opens `cheese:ss:367705865` on source `"cheese"`!
    let dir_cmds = plugin
        .event(
            win(HostEvent::Command {
                id: "open_directory".into(),
                snapshot: None,
            }),
            &mut host,
            NOW + 76_000,
        )
        .unwrap();
    assert!(matches!(
        dir_cmds.as_slice(),
        [
            HostCommand::FocusSidebar {
                open: Some(true),
                mode: Some(SidebarTab::Browse),
            },
            HostCommand::OpenSourceFolder {
                source_id,
                folder_id: Some(fid),
            },
        ] if source_id == "cheese" && fid == "cheese:ss:367705865"
    ));
}

#[test]
fn source_entry_actions_cover_all_five_shared_action_ids_and_inspect_uncached_cards() {
    let raw_ugc_view = load_fixture(
        "ugc_view_season_BV1be41127ft.json",
        FALLBACK_UGC_VIEW_SEASON,
    );

    let mut plugin = warm_plugin();
    let mut host = MockHost::default();

    // 1. `copy_link`
    let copy_cmds = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "cheese".into(),
                folder_id: None,
                entry_id: "cheese:ep:2831410".into(),
                action_id: "copy_link".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(copy_cmds.iter().any(|c| matches!(
        c,
        HostCommand::CopyToClipboard { text } if text == "https://www.bilibili.com/cheese/play/ep2831410"
    )));

    // 2. `open_space_<mid>` (at root and nested inside `fav:99` preserving FolderRoute ancestry!)
    let sp_root = plugin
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
    assert!(sp_root.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder { source_id, folder_id: Some(fid) }
            if source_id == "recommend" && fid == "space:946974"
    )));

    let sp_nested = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "favorites".into(),
                folder_id: Some("fav:99".into()),
                entry_id: "BV1be41127ft".into(),
                action_id: "open_space_946974".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let nested_fid = sp_nested
        .iter()
        .find_map(|c| match c {
            HostCommand::OpenSourceFolder {
                folder_id: Some(fid),
                ..
            } => Some(fid.clone()),
            _ => None,
        })
        .unwrap();
    let decoded = route::FolderRoute::decode(&nested_fid).unwrap();
    assert_eq!(decoded.depth(), 2);
    assert_eq!(decoded.leaf(), &route::FolderNode::Space { mid: 946974 });

    // 3. `open_pages_<bvid>`
    let pages_cmds = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "popular".into(),
                folder_id: None,
                entry_id: "BV1ZM4m1y7aD".into(),
                action_id: "open_pages_BV1ZM4m1y7aD".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(pages_cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder { source_id, folder_id: Some(fid) }
            if source_id == "popular" && fid == "ugc:BV1ZM4m1y7aD"
    )));

    // 4. `open_season_<mid>_<season_id>` attaches `bvid_hint` from `entry_id`!
    let season_cmds = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "recommend".into(),
                folder_id: None,
                entry_id: "BV1be41127ft".into(),
                action_id: "open_season_946974_2046621".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(season_cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder { source_id, folder_id: Some(fid) }
            if source_id == "recommend" && fid == "season:946974:2046621:BV1be41127ft"
    )));

    // 5. `open_directory` on an uncached `BV1be41127ft` card fetches `/view`, discovers `ugc_season`,
    // caches `/view`, and emits `OpenSourceFolder`; a second click resolves instantaneously with 0 HTTP!
    let pending = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "recommend".into(),
                folder_id: None,
                entry_id: "BV1be41127ft".into(),
                action_id: "open_directory".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(pending.is_empty());
    let (insp_op, insp_task) = host.pop();
    assert!(
        matches!(insp_task, Task::HttpStart { url, .. } if url.contains("/x/web-interface/view?bvid=BV1be41127ft"))
    );
    let resolved_dir = feed_http(
        &mut plugin,
        &mut host,
        insp_op,
        200,
        vec![],
        raw_ugc_view.as_bytes(),
    );
    assert!(resolved_dir.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder { source_id, folder_id: Some(fid) }
            if source_id == "recommend" && fid == "season:946974:2046621:BV1be41127ft"
    )));

    let cached_dir = plugin
        .event(
            win(HostEvent::SourceEntryAction {
                source_id: "recommend".into(),
                folder_id: None,
                entry_id: "BV1be41127ft".into(),
                action_id: "open_directory".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(
        host.tasks.is_empty(),
        "second open_directory must hit view_cache"
    );
    assert!(cached_dir.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceFolder { folder_id: Some(fid), .. }
            if fid == "season:946974:2046621:BV1be41127ft"
    )));
}
