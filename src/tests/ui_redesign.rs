//! Settings-only sidebar panel, host-side browsing via sources, now-playing state, progress
//! resume, fast resolve, dock and toolbar.

use super::*;
use iris_plugin_sdk::api::{PluginModal, SidebarPanel, SidebarTab, Widget, is_valid_id};

const NOW: u64 = 1_700_000_000_000;

fn act(plugin: &mut BilibiliPlugin, host: &mut MockHost, id: &str) -> Vec<HostCommand> {
    act_value(plugin, host, id, None)
}

fn act_value(
    plugin: &mut BilibiliPlugin,
    host: &mut MockHost,
    id: &str,
    value: Option<&str>,
) -> Vec<HostCommand> {
    plugin
        .event(
            win(HostEvent::Action {
                id: id.into(),
                value: value.map(str::to_owned),
                snapshot: None,
            }),
            host,
            NOW,
        )
        .unwrap()
}

fn json_body(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}

/// Mirrors the host limits the plugin must respect: container depth <= 4, <= 512 widgets,
/// valid action ids, and exactly one image source.
fn check_widgets(widgets: &[Widget], depth: usize, count: &mut usize) {
    assert!(depth <= 4, "widget nesting deeper than 4");
    for widget in widgets {
        *count += 1;
        match widget {
            Widget::Row { children, .. } | Widget::Column { children, .. } => {
                check_widgets(children, depth + 1, count);
            }
            Widget::Card { children, .. } => check_widgets(children, depth + 1, count),
            Widget::Button { action_id, .. } | Widget::Slider { action_id, .. } => {
                assert!(is_valid_id(action_id), "invalid action id {action_id}");
            }
            Widget::ButtonGroup { buttons } => {
                for b in buttons {
                    assert!(
                        is_valid_id(&b.action_id),
                        "invalid action id {}",
                        b.action_id
                    );
                }
            }
            Widget::ListItem { id, action_id, .. } => {
                assert!(
                    is_valid_id(id) && is_valid_id(action_id),
                    "invalid list item ids"
                );
            }
            Widget::Input { id, action_id, .. } => {
                assert!(is_valid_id(id));
                assert!(action_id.as_deref().is_none_or(is_valid_id));
            }
            Widget::Image {
                remote,
                svg,
                action_id,
                ..
            } => {
                assert!(remote.is_some() != svg.is_some(), "image needs one source");
                assert!(action_id.as_deref().is_none_or(is_valid_id));
            }
            _ => {}
        }
    }
    assert!(*count <= 512, "more than 512 widgets");
}

fn check_modal(modal: &PluginModal) {
    let mut count = 0;
    check_widgets(&modal.widgets, 1, &mut count);
}

fn check_sidebar(panel: &SidebarPanel) {
    let mut count = 0;
    for section in &panel.sections {
        check_widgets(&section.widgets, 1, &mut count);
    }
}

fn sidebar(cmds: &[HostCommand]) -> Option<&SidebarPanel> {
    cmds.iter().rev().find_map(|c| match c {
        HostCommand::SetSidebar { panel: Some(p) } => Some(&**p),
        _ => None,
    })
}

fn panel_headings(panel: &SidebarPanel) -> Vec<&str> {
    panel.sections.iter().map(|s| s.heading.as_str()).collect()
}

fn popular_page() -> Vec<u8> {
    json_body(json!({"code":0,"data":{"no_more":false,"list":[
        {"bvid":"BV1aa411c7aa","cid":101,"title":"单P视频","owner":{"name":"UP甲"},"stat":{"view":12345},"videos":1,"duration":95,"pic":"https://i0.hdslb.com/bfs/archive/a.jpg"},
        {"bvid":"BV1bb411c7bb","cid":201,"title":"三P合集","owner":{"name":"UP乙"},"stat":{"view":9},"videos":3,"duration":600,"pic":"http://i0.hdslb.com/bfs/archive/b.jpg"}
    ]}}))
}

/// The panel is the plugin's settings page in Iris's new sidebar: account and settings only,
/// no feeds, tabs, posters or search box. Content is served through the host's sources.
#[test]
fn sidebar_panel_holds_only_account_and_settings() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = MockHost::default();

    let cmds = act(&mut plugin, &mut host, "toggle_danmaku");
    let panel = sidebar(&cmds).expect("panel re-renders");
    check_sidebar(panel);
    assert_eq!(
        panel_headings(panel),
        ["账号", "播放", "弹幕", "本机观看记录", ""]
    );
    let all: Vec<&Widget> = panel.sections.iter().flat_map(|s| &s.widgets).collect();
    assert!(!all.iter().any(|w| matches!(
        w,
        Widget::Image { .. } | Widget::Input { .. } | Widget::ListItem { .. }
    )));
    assert!(all.iter().any(|w| matches!(
        w,
        Widget::ButtonGroup { buttons } if buttons.iter().any(|b| b.action_id == "login")
    )));
    assert!(all.iter().any(|w| matches!(
        w,
        Widget::Select { id, .. } if id == "preferred_qn"
    )));
    // Settings changed from the panel re-render the panel itself.
    let cmds = act_value(&mut plugin, &mut host, "set_preferred_codec", Some("av1"));
    let panel = sidebar(&cmds).expect("panel follows the change");
    assert!(
        panel
            .sections
            .iter()
            .flat_map(|s| &s.widgets)
            .any(|w| matches!(
                w,
                Widget::Select { id, selected, .. } if id == "preferred_codec" && selected == "av1"
            ))
    );
    // No sidebar action reaches the network (only preference writes are submitted).
    assert!(
        host.tasks
            .iter()
            .all(|(_, t)| matches!(t, Task::StateWrite { .. }))
    );
}

/// `library` opens the browse page on the recommend source; browsing itself is a host
/// `SourceBrowse` and still harvests CID hints for the parallel resolve.
#[test]
fn library_opens_the_recommend_source_and_host_browse_harvests_cids() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = MockHost::default();

    let cmds = act(&mut plugin, &mut host, "library");
    assert!(matches!(
        cmds.as_slice(),
        [
            HostCommand::FocusSidebar {
                open: Some(true),
                mode: Some(SidebarTab::Browse),
            },
            HostCommand::OpenSourceFolder { source_id, folder_id: None },
        ] if source_id == "recommend"
    ));
    assert!(host.tasks.is_empty());

    plugin
        .event(
            win(HostEvent::SourceBrowse {
                request_id: Id(5),
                source_id: "popular".into(),
                folder_id: None,
                page: None,
                query: None,
                filters: BTreeMap::new(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (op, task) = host.pop();
    let Task::HttpStart { url, .. } = task else {
        panic!("expected HttpStart");
    };
    assert!(url.contains("/x/web-interface/popular"));
    let cmds = feed_http(&mut plugin, &mut host, op, 200, vec![], &popular_page());
    assert!(cmds.iter().any(|c| matches!(
        c,
        HostCommand::ProvideSourcePage { request_id: Id(5), page } if page.entries.len() == 2
    )));
    assert_eq!(plugin.lookup_bvid_cid("BV1aa411c7aa"), Some(101));
    assert_eq!(plugin.lookup_bvid_cid("BV1bb411c7bb"), Some(201));
}

#[test]
fn now_playing_card_parts_list_dock_and_part_navigation() {
    let mut plugin = BilibiliPlugin::default();
    plugin.prefs.danmaku_enabled = true;
    let mut host = MockHost::default();

    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(77),
                source_id: "popular".into(),
                folder_id: None,
                entry_id: "ugc:BV1uv411q7Mv:556".into(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (view_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        view_op,
        200,
        vec![],
        r#"{"code":0,"data":{"bvid":"BV1uv411q7Mv","aid":100,"cid":555,"title":"三P教程","pic":"https://i0.hdslb.com/bfs/archive/p.jpg","owner":{"name":"UP丙"},"pages":[{"cid":555,"page":1,"part":"开头"},{"cid":556,"page":2,"part":"中间"},{"cid":557,"page":3,"part":"结尾"}]}}"#.as_bytes(),
    );
    // The playurl request waits for the WBI keys.
    let (nav_op, _) = host.pop();
    feed_http(
        &mut plugin,
        &mut host,
        nav_op,
        200,
        vec![],
        br#"{"code":0,"data":{"isLogin":false,"wbi_img":{"img_url":"https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png","sub_url":"https://i0.hdslb.com/bfs/wbi/4932caff0ff746eab6f01bf08b70ac45.png"}}}"#,
    );
    let (play_op, _) = host.pop();
    let resolved = feed_http(
        &mut plugin,
        &mut host,
        play_op,
        200,
        vec![],
        br#"{"code":0,"data":{"dash":{"duration":120,"video":[{"id":80,"codecid":12,"codecs":"hev1.1.6.L120.90","bandwidth":2000000,"width":1920,"height":1080,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/v.m4s","SegmentBase":{"Initialization":"0-999","indexRange":"1000-1499"}}],"audio":[{"id":30280,"codecs":"mp4a.40.2","bandwidth":192000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/a.m4s","SegmentBase":{"Initialization":"0-599","indexRange":"600-999"}},{"id":30232,"codecs":"mp4a.40.2","bandwidth":128000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/a128.m4s"},{"id":30216,"codecs":"mp4a.40.2","bandwidth":64000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/a64.m4s"}]}}}"#,
    );
    let [HostCommand::ResolveStream { media, .. }] = resolved.as_slice() else {
        panic!("expected ResolveStream");
    };
    // Lower-bitrate AAC duplicates are omitted so the host only probes 1 audio track.
    assert_eq!(media.stream.audio_tracks.len(), 1);
    assert_eq!(media.stream.audio_tracks[0].label, "192kbps AAC");

    let opened = plugin
        .event(
            win(HostEvent::MediaOpened {
                generation: Generation::default(),
                snapshot: iris_plugin_sdk::api::v2::source::PlaybackSnapshot {
                    media: Some(Id(70)),
                    uri: Some(
                        "iris-plugin://community.bilibili/popular/ugc%3ABV1uv411q7Mv%3A556".into(),
                    ),
                    duration: 120.0,
                    ..Default::default()
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let np = plugin.windows[&Id(1)].now_playing.clone().expect("card");
    assert_eq!((np.part_index, np.part_count, np.current), (2, 3, Some(1)));
    assert_eq!(np.series_title, "三P教程");
    assert_eq!(np.owner, "UP丙");

    // Active UGC media turns the sidebar panel into 简介 + 评论 Collection + 发评提示 above
    // the collapsible account/settings sections.
    let panel = sidebar(&opened).expect("sidebar");
    check_sidebar(panel);
    assert_eq!(
        panel_headings(panel),
        [
            "简介",
            "评论",
            "",
            "",
            "账号",
            "播放",
            "弹幕",
            "本机观看记录",
        ]
    );
    assert!(
        panel.sections[4..8]
            .iter()
            .all(|s| s.collapsible && s.collapsed),
        "account/settings sections should collapse while viewing 简介/评论"
    );

    let badges = opened
        .iter()
        .find_map(|c| match c {
            HostCommand::SetStatuses { badges } => Some(badges),
            _ => None,
        })
        .expect("dock badges");
    assert_eq!(badges[0].text, "P2 / 3");
    assert_eq!(badges[0].action_id.as_deref(), Some("focus_parts"));
    assert_eq!(badges[1].text, "弹幕 开");
    let toolbar = opened
        .iter()
        .find_map(|c| match c {
            HostCommand::SetToolbar { buttons } => Some(buttons),
            _ => None,
        })
        .expect("toolbar");
    let ids: Vec<_> = toolbar.iter().map(|b| b.action_id.as_str()).collect();
    assert_eq!(ids, ["library"]);

    let cmds = act(&mut plugin, &mut host, "next_part");
    assert!(cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceEntry { source_id, entry_id, .. }
            if source_id == "popular" && entry_id == "ugc:BV1uv411q7Mv:557"
    )));
    let cmds = act(&mut plugin, &mut host, "prev_part");
    assert!(cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenSourceEntry { entry_id, .. } if entry_id == "ugc:BV1uv411q7Mv:555"
    )));
    // The dock badge and the toolbar's 选集 jump to the host playlist page.
    assert!(matches!(
        act(&mut plugin, &mut host, "focus_parts").as_slice(),
        [HostCommand::FocusSidebar {
            open: Some(true),
            mode: Some(SidebarTab::Playlist),
        }]
    ));

    // Progress ticks save watch position and reopen resumes from it via cached view (1 HTTP call!).
    plugin
        .event(
            win(HostEvent::Tick {
                generation: Generation::default(),
                position: 42.0,
                duration: 120.0,
                paused: false,
            }),
            &mut host,
            NOW + 42_000,
        )
        .unwrap();
    assert_eq!(plugin.prefs.history.len(), 1);
    assert_eq!(plugin.prefs.history[0].position_secs, 42);

    let closed = plugin
        .event(
            win(HostEvent::MediaClosed {
                generation: Generation::default(),
            }),
            &mut host,
            NOW + 43_000,
        )
        .unwrap();
    assert!(plugin.windows[&Id(1)].now_playing.is_none());
    assert!(closed.iter().any(|c| matches!(
        c,
        HostCommand::SetToolbar { buttons } if buttons.len() == 1
    )));
    // The settings panel reports the saved progress and offers to clear it.
    let idle_panel = sidebar(&closed).expect("idle sidebar");
    check_sidebar(idle_panel);
    assert!(
        idle_panel
            .sections
            .iter()
            .flat_map(|s| &s.widgets)
            .any(|w| matches!(
                w,
                Widget::Button { action_id, .. } if action_id == "hist.clear"
            ))
    );

    // Reopening the same part hits view_cache (skips /view HTTP) and sets start_position_secs=42.
    host.tasks.clear();
    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(78),
                source_id: "popular".into(),
                folder_id: None,
                entry_id: "ugc:BV1uv411q7Mv:556".into(),
                variant: None,
            }),
            &mut host,
            NOW + 44_000,
        )
        .unwrap();
    let (play_op2, play_task2) = host.pop();
    assert!(matches!(
        play_task2,
        Task::HttpStart { ref url, .. } if url.contains("/x/player/wbi/playurl")
    ));
    let resolved2 = feed_http(
        &mut plugin,
        &mut host,
        play_op2,
        200,
        vec![],
        br#"{"code":0,"data":{"dash":{"duration":120,"video":[{"id":80,"codecid":12,"codecs":"hev1.1.6.L120.90","bandwidth":2000000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/v.m4s"}],"audio":[{"id":30280,"bandwidth":192000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/a.m4s"}]}}}"#,
    );
    let [HostCommand::ResolveStream { media, .. }] = resolved2.as_slice() else {
        panic!("expected ResolveStream");
    };
    assert_eq!(media.start_position_secs, Some(42.0));
}

#[test]
fn parallel_view_and_playurl_fires_when_cid_is_known_and_wbi_is_warm() {
    let mut plugin = BilibiliPlugin {
        wbi: crate::auth::WbiKeys {
            img_key: "7cd084941338484aae1ad9425b84077c".into(),
            sub_key: "4932caff0ff746eab6f01bf08b70ac45".into(),
            updated_secs: NOW / 1000,
        },
        ..BilibiliPlugin::default()
    };
    plugin.cache_bvid_cid("BV1par11c7aa", 9001);
    let mut host = MockHost::default();

    plugin
        .event(
            win(HostEvent::SourceResolve {
                request_id: Id(90),
                source_id: "recommend".into(),
                folder_id: None,
                entry_id: "BV1par11c7aa".into(),
                variant: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    // Both /view AND /wbi/playurl are submitted immediately in parallel!
    let (view_op, view_task) = host.pop();
    let (play_op, play_task) = host.pop();
    assert!(matches!(
        view_task,
        Task::HttpStart { ref url, .. } if url.contains("/x/web-interface/view")
    ));
    assert!(matches!(
        play_task,
        Task::HttpStart { ref url, .. } if url.contains("/x/player/wbi/playurl") && url.contains("cid=9001")
    ));

    // Even if playurl returns BEFORE view, ResolveStream fires immediately once view lands.
    let early = feed_http(
        &mut plugin,
        &mut host,
        play_op,
        200,
        vec![],
        br#"{"code":0,"data":{"dash":{"duration":60,"video":[{"id":80,"codecid":12,"codecs":"hev1.1.6.L120.90","bandwidth":1500000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/v.m4s"}],"audio":[{"id":30280,"bandwidth":192000,"baseUrl":"https://upos-sz-mirrorcos.bilivideo.com/a.m4s"}]}}}"#,
    );
    assert!(early.is_empty());

    let done = feed_http(
        &mut plugin,
        &mut host,
        view_op,
        200,
        vec![],
        r#"{"code":0,"data":{"bvid":"BV1par11c7aa","aid":500,"cid":9001,"title":"并行秒开测试","owner":{"name":"UP丁"},"pages":[{"cid":9001,"page":1,"part":"P1"}]}}"#.as_bytes(),
    );
    assert!(matches!(
        done.as_slice(),
        [HostCommand::ResolveStream { .. }]
    ));
}

#[test]
fn login_opens_the_qr_modal_and_settings_follow_changes() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = MockHost::default();

    let cmds = act(&mut plugin, &mut host, "login");
    let (_, task) = host.pop();
    let Task::HttpStart { url, .. } = task else {
        panic!("expected QR generate request");
    };
    assert!(url.contains("qrcode/generate"));
    let modal = cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::OpenModal { modal } if modal.id == "bili.login" => Some(modal),
            _ => None,
        })
        .unwrap();
    check_modal(modal);
    assert!(modal.widgets.iter().any(|w| matches!(
        w,
        Widget::Column { children, .. } if children.iter().any(|c| matches!(c, Widget::Label { text, .. } if text.contains("正在获取二维码")))
    )));
    // A second click does not start another QR request while one is in flight.
    act(&mut plugin, &mut host, "login");
    assert!(host.tasks.is_empty());

    let cmds = act(&mut plugin, &mut host, "settings");
    let modal = cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::OpenModal { modal } if modal.id == "bili.settings" => Some(modal),
            _ => None,
        })
        .unwrap();
    check_modal(modal);
    check_modal(&crate::ui::build_target_modal());
    let cmds = act_value(&mut plugin, &mut host, "set_preferred_codec", Some("av1"));
    assert!(cmds.iter().any(|c| matches!(
        c,
        HostCommand::OpenModal { modal } if modal.id == "bili.settings"
            && modal.widgets.iter().any(|w| matches!(w, Widget::Select { id, selected, .. } if id == "preferred_codec" && selected == "av1"))
    )));
    plugin
        .event(
            win(HostEvent::ModalCancel {
                id: "bili.settings".into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let cmds = act(&mut plugin, &mut host, "toggle_danmaku");
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, HostCommand::OpenModal { .. }))
    );
}

#[test]
fn manifest_declares_the_redesigned_entry_points() {
    let manifest: iris_plugin_sdk::api::v2::Manifest =
        serde_json::from_str(include_str!("../../plugin.json")).unwrap();
    manifest.validate().unwrap();
    assert_eq!(manifest.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(manifest.settings_command_id.as_deref(), Some("settings"));
    for ev in ["media_ended", "media_closed"] {
        assert!(
            manifest.subscribe_events.iter().any(|e| e == ev),
            "missing subscribe_event {ev}"
        );
    }
    assert!(
        manifest
            .permissions
            .contains(&iris_plugin_sdk::api::v2::Capability::UiToolbar)
    );
    for id in [
        "library",
        "prev_part",
        "next_part",
        "settings",
        "login",
        "toggle_danmaku",
        "open_directory",
    ] {
        assert!(
            manifest.commands.iter().any(|c| c.id == id),
            "missing command {id}"
        );
    }
}

/// Iris's new sidebar shows one entry per plugin and turns its sources into tabs labelled
/// with the text after the last 「 · 」, in manifest order. Ids stay stable (persisted state
/// refers to them); the manifest and the runtime `SetSources` must agree.
#[test]
fn sources_are_named_as_sidebar_tabs_in_design_order() {
    let manifest: iris_plugin_sdk::api::v2::Manifest =
        serde_json::from_str(include_str!("../../plugin.json")).unwrap();
    let expected = [
        ("recommend", "推荐"),
        ("popular", "热门"),
        ("bangumi", "番剧"),
        ("cheese", "课堂"),
        ("live", "直播"),
        ("dynamic", "关注"),
        ("favorites", "收藏"),
        ("history", "历史"),
    ];
    let declared: Vec<(String, String)> = manifest
        .sources
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    let HostCommand::SetSources { sources } = crate::ui::sync_sources(false) else {
        panic!("expected SetSources");
    };
    let runtime: Vec<(String, String)> = sources
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    let want: Vec<(String, String)> = expected
        .iter()
        .map(|(id, tab)| ((*id).to_owned(), format!("{} · {tab}", manifest.name)))
        .collect();
    assert_eq!(declared, want);
    assert_eq!(runtime, want);

    // Context-menu commands become the playlist page's button row; the host strips the
    // 「插件名：」 prefix, so every title must carry it.
    let row: Vec<&str> = manifest
        .commands
        .iter()
        .filter(|c| c.context_menu)
        .map(|c| c.title.as_str())
        .collect();
    assert_eq!(
        row,
        [
            "哔哩哔哩：弹幕 开/关",
            "哔哩哔哩：刷新弹幕",
            "哔哩哔哩：打开当前合集 / 目录",
            "哔哩哔哩：视频简介",
        ]
    );
    assert!(
        row.iter()
            .all(|t| t.starts_with(&format!("{}：", manifest.name)))
    );
}

/// "B站模式" owns the sidebar (Iris v0.0.26+ `layout.exclusive_sidebar`): while it is active the
/// host hides Files/Sources/Queue and every other plugin. The pinned SDK predates the field, so
/// it is checked on the raw JSON; older hosts ignore the key and keep the normal sidebar.
#[test]
fn bili_mode_preset_claims_an_exclusive_sidebar() {
    let manifest: iris_plugin_sdk::api::v2::Manifest =
        serde_json::from_str(include_str!("../../plugin.json")).unwrap();
    assert_eq!(manifest.api_version.as_deref(), Some("0.1.3"));
    let preset = manifest.preset.as_ref().expect("bili-mode preset");
    assert_eq!(preset.name, "B站模式");
    assert_eq!(preset.open_source_id.as_deref(), Some("recommend"));
    assert!(manifest.sources.iter().any(|s| s.id == "recommend"));
    let layout = preset.layout.as_ref().unwrap();
    assert_eq!(
        layout.sidebar_mode,
        Some(iris_plugin_sdk::api::SidebarTab::Browse)
    );
    assert_eq!(layout.directory_open, Some(true));
    assert_eq!(layout.exclusive_sidebar, Some(true));

    let raw: serde_json::Value = serde_json::from_str(include_str!("../../plugin.json")).unwrap();
    assert_eq!(
        raw["preset"]["layout"]["exclusive_sidebar"],
        serde_json::Value::Bool(true)
    );
}
