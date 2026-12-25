//! Content wiring tests (sidebar structural validation, subject derivation, cookie-less
//! comment reads, `CollectionRead` pagination + WBI retry, `ContentAction` routing +
//! guaranteed `ContentResult`, strict `ControlHttp` handle cleanup, and `intro` modal).
//!
//! Designed to run cleanly both against the Phase A `src/content/**` stubs and after
//! `wt-content` implements the real parsers/builders.

use super::*;
use crate::{
    auth::{StoredSession, WbiKeys},
    content::{
        self, Comment, CommentKind, CommentPage, CommentSort, CommentSubject, ReplyTarget,
        SubReplyPage, VideoIntro, actions,
    },
    enhance::CidRecord,
    flows::content::{CommentModel, effective_data_key, effective_draft_key},
};
use iris_plugin_sdk::api::{
    PluginModal, SidebarPanel, Widget,
    content::{
        CollectionChange, CollectionRead, CollectionReason, ContentAction, ContentInput,
        ContentOutcome, ContentScope, ContentTarget, TextAction, TextContent,
    },
    is_valid_id,
    v2::{WireU64, source::PlaybackSnapshot},
};
use std::collections::BTreeSet;

const NOW: u64 = 1_700_000_000_000;
const NOW_SECS: u64 = NOW / 1000;

/// Strict handle-tracking host that catches leaked ops/streams/blobs and double-closes.
#[derive(Default)]
struct HandleTrackHost {
    next: u64,
    tasks: VecDeque<(Id, Task)>,
    live_ops: BTreeSet<Id>,
    live_streams: BTreeSet<Id>,
    live_blobs: BTreeMap<Id, Vec<u8>>,
    closed: Vec<Id>,
}

impl HandleTrackHost {
    fn alloc_stream(&mut self) -> Id {
        self.next += 1;
        let id = Id(self.next);
        self.live_streams.insert(id);
        id
    }

    fn deliver_response(
        &mut self,
        plugin: &mut BilibiliPlugin,
        g: Generation,
        op: Id,
        status: u16,
    ) -> (Id, Vec<HostCommand>) {
        self.live_ops.remove(&op);
        let stream = self.alloc_stream();
        let cmds = plugin
            .event(
                HostEvent::Window {
                    window: Id(1),
                    generation: g,
                    body: Box::new(HostEvent::Completed {
                        operation_id: op,
                        generation: g,
                        result: json!({
                            "ok": {
                                "state": "response",
                                "stream_handle": stream.0.to_string(),
                                "status": status,
                                "url": "https://api.bilibili.com/ok",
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
        (stream, cmds)
    }

    fn deliver_read_eof(
        &mut self,
        plugin: &mut BilibiliPlugin,
        g: Generation,
        read_op: Id,
        body: &[u8],
    ) -> Vec<HostCommand> {
        self.live_ops.remove(&read_op);
        let blob = self.blob(body).unwrap();
        plugin
            .event(
                HostEvent::Window {
                    window: Id(1),
                    generation: g,
                    body: Box::new(HostEvent::Completed {
                        operation_id: read_op,
                        generation: g,
                        result: json!({
                            "ok": {
                                "eof": true,
                                "text": null,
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

    fn deliver_err(
        &mut self,
        plugin: &mut BilibiliPlugin,
        g: Generation,
        op: Id,
        code: &str,
    ) -> Vec<HostCommand> {
        self.live_ops.remove(&op);
        plugin
            .event(
                HostEvent::Window {
                    window: Id(1),
                    generation: g,
                    body: Box::new(HostEvent::Completed {
                        operation_id: op,
                        generation: g,
                        result: json!({"err": code}),
                    }),
                },
                self,
                NOW,
            )
            .unwrap()
    }

    fn assert_zero_live_handles(&self) {
        assert!(
            self.live_ops.is_empty(),
            "leaked live ops: {:?}",
            self.live_ops
        );
        assert!(
            self.live_streams.is_empty(),
            "leaked live http streams: {:?}",
            self.live_streams
        );
        assert!(
            self.live_blobs.is_empty(),
            "leaked live blobs: {:?}",
            self.live_blobs
        );
    }
}

impl Host for HandleTrackHost {
    fn submit(&mut self, task: &Task) -> Result<Id, ErrorCode> {
        self.next += 1;
        let id = Id(self.next);
        self.tasks.push_back((id, task.clone()));
        if matches!(task, Task::HttpStart { .. } | Task::HttpRead { .. }) {
            self.live_ops.insert(id);
        }
        Ok(id)
    }

    fn blob(&mut self, bytes: &[u8]) -> Result<Id, ErrorCode> {
        self.next += 1;
        let id = Id(self.next);
        self.live_blobs.insert(id, bytes.to_vec());
        Ok(id)
    }

    fn take_blob(&mut self, id: Id) -> Result<Vec<u8>, ErrorCode> {
        self.live_blobs.remove(&id).ok_or(ErrorCode::StaleHandle)
    }

    fn close(&mut self, id: Id) {
        self.live_ops.remove(&id);
        self.live_streams.remove(&id);
        self.live_blobs.remove(&id);
        self.closed.push(id);
    }

    fn random(&mut self, bytes: &mut [u8]) -> Result<(), ErrorCode> {
        bytes.fill(0x5A);
        Ok(())
    }
}

/// Mirrors `crates/iris-plugin-host/src/validation/ui.rs` strict content-panel rules:
/// unique widget ids, <= 1 collection at depth 0 inside a non-collapsible/expanded section,
/// valid RichText/TextArea bounds, zero `TextAction::Seek`, depth <= 4, count <= 512.
fn assert_host_valid_sidebar(panel: &SidebarPanel) -> usize {
    assert!(panel.sections.len() <= 64);
    let mut ids = BTreeSet::new();
    let mut collections = 0usize;
    let mut count = 0usize;
    for section in &panel.sections {
        let collection_allowed = !section.collapsible && !section.collapsed;
        validate_widgets_strict(
            &section.widgets,
            0,
            collection_allowed,
            &mut collections,
            &mut ids,
            &mut count,
        );
    }
    assert!(count <= 512, "panel exceeded 512 widgets: {count}");
    assert!(
        collections <= 1,
        "at most 1 collection allowed per sidebar, got {collections}"
    );
    collections
}

fn assert_host_valid_modal(modal: &PluginModal) {
    assert!(is_valid_id(&modal.id), "invalid modal id: {}", modal.id);
    assert!(!modal.title.is_empty() && modal.title.len() <= 256);
    if let Some(w) = modal.width {
        assert!((320.0..=920.0).contains(&w));
    }
    if let Some(h) = modal.max_height {
        assert!((240.0..=820.0).contains(&h));
    }
    let mut ids = BTreeSet::new();
    let mut collections = 0usize;
    let mut count = 0usize;
    validate_widgets_strict(
        &modal.widgets,
        0,
        false,
        &mut collections,
        &mut ids,
        &mut count,
    );
    assert_eq!(collections, 0, "modal must never contain a Collection");
    assert!(count <= 512);
}

fn validate_widgets_strict(
    widgets: &[Widget],
    depth: usize,
    collection_allowed: bool,
    collections: &mut usize,
    ids: &mut BTreeSet<String>,
    count: &mut usize,
) {
    assert!(depth <= 4, "widget depth exceeded 4");
    for w in widgets {
        *count += 1;
        match w {
            Widget::RichText {
                id,
                content,
                max_lines,
                expandable,
            } => {
                assert!(is_valid_id(id), "invalid RichText id: {id}");
                assert!(ids.insert(id.clone()), "duplicate widget id: {id}");
                if let Some(n) = max_lines {
                    assert!((1..=512).contains(n), "invalid max_lines: {n}");
                }
                assert!(
                    !*expandable || max_lines.is_some(),
                    "expandable RichText requires max_lines"
                );
                if let TextContent::Blocks { blocks } = content {
                    for b in blocks {
                        for span in &b.spans {
                            assert!(
                                !matches!(span.action, Some(TextAction::Seek { .. })),
                                "plugin lacks control_playback; TextAction::Seek forbidden"
                            );
                        }
                    }
                }
            }
            Widget::Collection { id, data_key, .. } => {
                assert!(
                    collection_allowed && depth == 0,
                    "Collection must be at depth 0 inside a non-collapsible, expanded section"
                );
                *collections += 1;
                assert!(is_valid_id(id), "invalid Collection id: {id}");
                assert!(ids.insert(id.clone()), "duplicate widget id: {id}");
                assert!(
                    is_valid_id(data_key),
                    "invalid Collection data_key: {data_key}"
                );
            }
            Widget::TextArea {
                id,
                draft_key,
                min_rows,
                max_rows,
                max_chars,
                submit_action,
                attachments,
                ..
            } => {
                assert!(is_valid_id(id), "invalid TextArea id: {id}");
                assert!(ids.insert(id.clone()), "duplicate widget id: {id}");
                assert!(is_valid_id(draft_key), "invalid draft_key: {draft_key}");
                assert!(
                    is_valid_id(submit_action),
                    "invalid submit_action: {submit_action}"
                );
                assert!(*min_rows >= 1 && max_rows >= min_rows && *max_rows <= 24);
                assert!((1..=32768).contains(max_chars));
                assert!(attachments.is_none(), "plugin lacks upload_selection");
            }
            Widget::Select { id, .. }
            | Widget::Toggle { id, .. }
            | Widget::Slider { id, .. }
            | Widget::Input { id, .. } => {
                assert!(is_valid_id(id), "invalid widget id: {id}");
                assert!(ids.insert(id.clone()), "duplicate widget id: {id}");
            }
            Widget::Button { action_id, .. } => {
                assert!(is_valid_id(action_id), "invalid action_id: {action_id}");
            }
            Widget::ButtonGroup { buttons } => {
                for b in buttons {
                    assert!(is_valid_id(&b.action_id));
                }
            }
            Widget::Row { children, .. }
            | Widget::Column { children, .. }
            | Widget::Card { children, .. } => {
                validate_widgets_strict(children, depth + 1, false, collections, ids, count);
            }
            _ => {}
        }
    }
}

fn find_sidebar(cmds: &[HostCommand]) -> Option<&SidebarPanel> {
    cmds.iter().rev().find_map(|c| match c {
        HostCommand::SetSidebar { panel: Some(p) } => Some(&**p),
        _ => None,
    })
}

fn sample_comment(rpid: u64, author: &str, message: &str, reply_count: u64) -> Comment {
    Comment {
        rpid,
        root: 0,
        parent: 0,
        mid: 1000 + rpid,
        author: author.into(),
        level: 5,
        time_desc: "1小时前".into(),
        like: 10,
        liked: false,
        reply_count,
        reply_entry_text: (reply_count > 0).then(|| format!("共{reply_count}条回复")),
        message: message.into(),
        members: Vec::new(),
        pictures: Vec::new(),
        pinned: false,
        up_liked: false,
        up_replied: false,
    }
}

fn seed_wbi(plugin: &mut BilibiliPlugin) {
    plugin.wbi = WbiKeys {
        img_key: "7cd084941338484aae1ad9425b84077c".into(),
        sub_key: "4932caff0ff746eab6f01bf08b70ac45".into(),
        updated_secs: NOW_SECS,
    };
}

fn open_ugc_media(
    plugin: &mut BilibiliPlugin,
    host: &mut impl Host,
    g: Generation,
    bvid: &str,
    aid: u64,
    cid: u64,
) -> Vec<HostCommand> {
    plugin.cid_lookup.insert(
        format!("recommend/{bvid}"),
        CidRecord {
            bvid: bvid.into(),
            aid,
            cid,
            ep_id: None,
            season_id: None,
            is_cheese: false,
        },
    );
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaOpened {
                    generation: g,
                    snapshot: PlaybackSnapshot {
                        media: Some(Id(100 + g.media.0)),
                        uri: Some(format!("iris-plugin://community.bilibili/recommend/{bvid}")),
                        title: Some("测试视频".into()),
                        duration: 300.0,
                        ..Default::default()
                    },
                }),
            },
            host,
            NOW,
        )
        .unwrap()
}

#[test]
fn comment_cookie_header_omits_buvid3_and_is_never_empty() {
    let guest = StoredSession {
        buvid3: "ABC-BUVID3-INFOC".into(),
        ..Default::default()
    };
    assert!(guest.cookie_header().contains("buvid3=ABC-BUVID3-INFOC"));
    assert_eq!(guest.comment_cookie_header(), "CURRENT_FNVAL=4048");
    assert!(!guest.comment_cookie_header().contains("buvid3"));

    let authed = StoredSession {
        buvid3: "ABC-BUVID3-INFOC".into(),
        sessdata: "sess_tok".into(),
        bili_jct: "csrf_tok".into(),
        dede_user_id: "42".into(),
        ..Default::default()
    };
    let hdr = authed.comment_cookie_header();
    assert!(!hdr.contains("buvid3"));
    assert!(hdr.contains("CURRENT_FNVAL=4048"));
    assert!(hdr.contains("SESSDATA=sess_tok"));
    assert!(hdr.contains("bili_jct=csrf_tok"));
    assert!(hdr.contains("DedeUserID=42"));
}

#[test]
fn sidebar_snapshot_passes_strict_host_content_validation_rules() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = HandleTrackHost::default();
    let g = Generation::default();

    // 1. Idle (no media): 0 collections, exact idle headings.
    let open_cmds = plugin
        .event(
            win(HostEvent::WindowOpened { snapshot: None }),
            &mut host,
            NOW,
        )
        .unwrap();
    let idle = find_sidebar(&open_cmds).expect("idle sidebar");
    assert_eq!(assert_host_valid_sidebar(idle), 0);
    assert_eq!(
        idle.sections
            .iter()
            .map(|s| s.heading.as_str())
            .collect::<Vec<_>>(),
        ["账号", "播放", "弹幕", "本机观看记录", ""]
    );

    // 2. Active UGC media, guest: 1 collection at (2, 0), no TextArea, no inline settings.
    let ugc_cmds = open_ugc_media(
        &mut plugin,
        &mut host,
        g,
        "BV1PmS4zfESM",
        117_841_890_117_211,
        9001,
    );
    let guest_panel = find_sidebar(&ugc_cmds).expect("guest active sidebar");
    assert_eq!(assert_host_valid_sidebar(guest_panel), 1);
    assert!(matches!(
        &guest_panel.sections[2].widgets[0],
        Widget::Collection {
            id,
            scope: ContentScope::Media,
            ..
        } if id == content::COMMENTS_WIDGET_ID
    ));
    assert!(!guest_panel.sections[2].collapsible && !guest_panel.sections[2].collapsed);
    assert_eq!(guest_panel.sections.len(), 4);
    assert!(
        !guest_panel
            .sections
            .iter()
            .flat_map(|s| &s.widgets)
            .any(|w| matches!(w, Widget::RichText { .. } | Widget::Slider { .. }))
    );
    assert!(
        !guest_panel
            .sections
            .iter()
            .flat_map(|s| &s.widgets)
            .any(|w| matches!(w, Widget::TextArea { .. })),
        "guest must not see TextArea editor"
    );

    // 3. Logged in: TextArea appears with valid draft_key; Collection remains at (2, 0).
    plugin.session.sessdata = "tok".into();
    plugin.session.bili_jct = "csrf".into();
    let authed_panel = ui::build_sidebar(&plugin.session, &plugin.prefs, &plugin.windows[&Id(1)]);
    assert_eq!(assert_host_valid_sidebar(&authed_panel), 1);
    assert!(matches!(
        &authed_panel.sections[2].widgets[0],
        Widget::Collection { .. }
    ));
    let top_draft = authed_panel.sections[3]
        .widgets
        .iter()
        .find_map(|w| match w {
            Widget::TextArea {
                id,
                draft_key,
                submit_action,
                ..
            } => {
                assert_eq!(id, content::EDITOR_WIDGET_ID);
                assert_eq!(submit_action, actions::SUBMIT);
                Some(draft_key.clone())
            }
            _ => None,
        })
        .expect("logged-in user must see TextArea");

    // 4. Reply target set: shows 回复 @Alice + 取消回复 + fresh draft_key, Collection still (2, 0).
    plugin.windows.get_mut(&Id(1)).unwrap().content.reply_target = Some(ReplyTarget {
        root: 888,
        parent: 888,
        name: "Alice".into(),
    });
    let reply_panel = ui::build_sidebar(&plugin.session, &plugin.prefs, &plugin.windows[&Id(1)]);
    assert_eq!(assert_host_valid_sidebar(&reply_panel), 1);
    assert!(matches!(
        &reply_panel.sections[2].widgets[0],
        Widget::Collection { .. }
    ));
    let reply_draft = reply_panel.sections[3]
        .widgets
        .iter()
        .find_map(|w| match w {
            Widget::TextArea { draft_key, .. } => Some(draft_key.clone()),
            _ => None,
        })
        .expect("reply TextArea");
    assert_ne!(
        top_draft, reply_draft,
        "setting reply_target must produce a fresh draft_key"
    );
    let has_cancel = reply_panel.sections[3].widgets.iter().any(|w| match w {
        Widget::Row { children, .. } => children.iter().any(|c| match c {
            Widget::Button { action_id, .. } => action_id == actions::CANCEL_REPLY,
            _ => false,
        }),
        _ => false,
    });
    assert!(has_cancel, "reply banner must include 取消回复 button");

    // 5. input_disabled hides TextArea.
    plugin
        .windows
        .get_mut(&Id(1))
        .unwrap()
        .content
        .comments
        .input_disabled = true;
    let disabled_panel = ui::build_sidebar(&plugin.session, &plugin.prefs, &plugin.windows[&Id(1)]);
    assert_eq!(assert_host_valid_sidebar(&disabled_panel), 1);
    assert!(
        !disabled_panel
            .sections
            .iter()
            .flat_map(|s| &s.widgets)
            .any(|w| matches!(w, Widget::TextArea { .. }))
    );

    // 6. Live room has no comment subject -> idle layout (0 collections).
    let live_cmds = plugin
        .event(
            win(HostEvent::MediaOpened {
                generation: g,
                snapshot: PlaybackSnapshot {
                    media: Some(Id(200)),
                    uri: Some("iris-plugin://community.bilibili/live/live%3A6".into()),
                    is_live: true,
                    ..Default::default()
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let live_panel = find_sidebar(&live_cmds).expect("live sidebar");
    assert_eq!(assert_host_valid_sidebar(live_panel), 0);
}

#[test]
fn sidebar_pages_isolate_scroll_and_retire_only_the_old_comment_read() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = HandleTrackHost::default();
    seed_wbi(&mut plugin);
    plugin.session.sessdata = "tok".into();
    plugin.session.bili_jct = "csrf".into();
    open_ugc_media(
        &mut plugin,
        &mut host,
        Generation::default(),
        "BV1uv411q7Mv",
        555,
        666,
    );
    let state = plugin.windows.get_mut(&Id(1)).unwrap();
    state.content.sort = CommentSort::Latest;
    state.content.reply_target = Some(ReplyTarget {
        root: 1,
        parent: 2,
        name: "Alice".into(),
    });
    let subject = state.content.subject.unwrap();
    let draft = effective_draft_key(state, &subject);
    let read = || {
        win(HostEvent::CollectionRead {
            request: CollectionRead {
                mount_id: Id(99),
                request_id: Id(8),
                id: content::COMMENTS_WIDGET_ID.into(),
                data_key: effective_data_key(&subject, CommentSort::Latest),
                base_revision: WireU64(0),
                before: false,
                after: false,
                reason: CollectionReason::Initial,
                anchor: None,
                byte_budget: 65_536,
            },
        })
    };
    plugin.event(read(), &mut host, NOW).unwrap();
    let op = host
        .tasks
        .iter()
        .find_map(|(op, t)| match t {
            Task::HttpStart { url, .. } if url.contains("/reply/wbi/main") => Some(*op),
            _ => None,
        })
        .unwrap();
    let switch = |id: &str| {
        win(HostEvent::Action {
            id: id.into(),
            value: None,
            snapshot: None,
        })
    };
    for id in [actions::SETTINGS, actions::INTRO, actions::COMMENTS] {
        let out = plugin.event(switch(id), &mut host, NOW).unwrap();
        let panel = find_sidebar(&out).unwrap();
        let lists = assert_host_valid_sidebar(panel);
        let Widget::ButtonGroup { buttons } = &panel.sections[0].widgets[0] else {
            panic!("missing navigation")
        };
        assert_eq!(
            buttons
                .iter()
                .filter(|b| b.accent)
                .map(|b| b.action_id.as_str())
                .collect::<Vec<_>>(),
            [id]
        );
        let mut widgets = panel.sections.iter().flat_map(|s| &s.widgets);
        match id {
            actions::SETTINGS => {
                assert_eq!(lists, 0);
                assert!(host.closed.contains(&op));
                assert!(out.iter().any(|c| matches!(
                    c,
                    HostCommand::CollectionError {
                        mount_id: Id(99),
                        request_id: Id(8),
                        ..
                    }
                )));
                assert!(widgets.any(|w| matches!(w,Widget::Slider{id,..} if id=="danmaku_speed")));
                assert!(matches!(
                    plugin.event(read(), &mut host, NOW).unwrap().as_slice(),
                    [HostCommand::CollectionError { .. }]
                ));
            }
            actions::INTRO => {
                assert_eq!(lists, 0);
                assert!(widgets.any(|w| matches!(
                    w,
                    Widget::RichText {
                        expandable: true,
                        ..
                    }
                )));
            }
            _ => {
                assert_eq!(lists, 1);
                assert!(
                    widgets
                        .any(|w| matches!(w,Widget::TextArea{draft_key,..} if draft_key==&draft))
                );
                assert_eq!(plugin.windows[&Id(1)].content.sort, CommentSort::Latest);
            }
        }
    }
}

#[test]
fn subject_derivation_maps_ugc_pgc_and_cheese_type_33_and_uses_cookieless_headers() {
    let mut plugin = BilibiliPlugin::default();
    plugin.session.buvid3 = "SHOULD-NOT-BE-SENT-ON-COMMENTS".into();
    seed_wbi(&mut plugin);
    let mut host = HandleTrackHost::default();
    let mut g = Generation::default();

    // 1. UGC (48-bit aid -> type=1, oid=aid)
    open_ugc_media(
        &mut plugin,
        &mut host,
        g,
        "BV1PmS4zfESM",
        117_841_890_117_211,
        9001,
    );
    assert_eq!(
        plugin.windows[&Id(1)].content.subject,
        Some(CommentSubject::ugc(117_841_890_117_211))
    );
    host.tasks.clear();

    // 2. PGC (ep_id=754321, aid=502 -> type=1, oid=502)
    g.media = Id(2);
    plugin.cid_lookup.insert(
        "bangumi/ep:754321".into(),
        CidRecord {
            bvid: "BV1bb411c7bb".into(),
            aid: 502,
            cid: 602,
            ep_id: Some(754_321),
            season_id: Some(43_164),
            is_cheese: false,
        },
    );
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaOpened {
                    generation: g,
                    snapshot: PlaybackSnapshot {
                        media: Some(Id(102)),
                        uri: Some("iris-plugin://community.bilibili/bangumi/ep%3A754321".into()),
                        ..Default::default()
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert_eq!(
        plugin.windows[&Id(1)].content.subject,
        Some(CommentSubject::pgc_episode(502))
    );
    host.tasks.clear();

    // 3. Cheese (ep_id=2831410, aid=117_126_845_171_772 -> MUST be type=33, oid=2831410, NOT aid!)
    g.media = Id(3);
    plugin.cid_lookup.insert(
        "cheese/cheese:ep:2831410".into(),
        CidRecord {
            bvid: String::new(),
            aid: 117_126_845_171_772,
            cid: 41_092_647_856,
            ep_id: Some(2_831_410),
            season_id: Some(367_705_865),
            is_cheese: true,
        },
    );
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaOpened {
                    generation: g,
                    snapshot: PlaybackSnapshot {
                        media: Some(Id(103)),
                        uri: Some(
                            "iris-plugin://community.bilibili/cheese/cheese%3Aep%3A2831410".into(),
                        ),
                        ..Default::default()
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let cheese_subject = plugin.windows[&Id(1)].content.subject.unwrap();
    assert_eq!(cheese_subject.kind, CommentKind::Cheese);
    assert_eq!(cheese_subject.kind.type_code(), 33);
    assert_eq!(cheese_subject.oid, 2_831_410);
    host.tasks.clear();

    // Trigger CollectionRead(Initial) on Cheese -> verify Cookie has NO buvid3 and Cheese Referer!
    let data_key = effective_data_key(&cheese_subject, CommentSort::Hot);
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(10),
                        request_id: Id(11),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key,
                        base_revision: WireU64(0),
                        before: false,
                        after: false,
                        reason: CollectionReason::Initial,
                        anchor: None,
                        byte_budget: 65_536,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (_, comment_task) = host.tasks.pop_front().expect("expected CommentMain HTTP");
    let Task::HttpStart { headers, .. } = comment_task else {
        panic!("expected HttpStart");
    };
    let cookie = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .expect("Cookie header");
    assert_eq!(cookie, "CURRENT_FNVAL=4048");
    assert!(!cookie.contains("buvid3"));
    let referer = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("referer"))
        .map(|(_, v)| v.as_str())
        .expect("Referer header");
    assert_eq!(referer, "https://www.bilibili.com/cheese/play/ep2831410");
}

#[test]
fn collection_read_queues_for_wbi_retries_403_and_answers_before_empty() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = HandleTrackHost::default();
    let g = Generation::default();

    open_ugc_media(&mut plugin, &mut host, g, "BV1uv411q7Mv", 555, 666);
    // Drain DanmakuXml + Nav (triggered by fetch_enhancements when WBI missing)
    let mut nav_op = None;
    while let Some((op, task)) = host.tasks.pop_front() {
        if let Task::HttpStart { url, .. } = task
            && url.contains("/x/web-interface/nav")
        {
            nav_op = Some(op);
        }
    }
    let nav_op = nav_op.expect("Nav in flight");
    let subject = CommentSubject::ugc(555);
    let data_key = effective_data_key(&subject, CommentSort::Hot);

    // 1. Before returns empty batch synchronously (echoing after=true, clearing before=false).
    let before_cmds = plugin
        .event(
            win(HostEvent::CollectionRead {
                request: CollectionRead {
                    mount_id: Id(1),
                    request_id: Id(1),
                    id: content::COMMENTS_WIDGET_ID.into(),
                    data_key: data_key.clone(),
                    base_revision: WireU64(3),
                    before: true,
                    after: true,
                    reason: CollectionReason::Before,
                    anchor: Some("row-1".into()),
                    byte_budget: 65_536,
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        before_cmds.as_slice(),
        [HostCommand::CollectionBatch { batch }]
            if batch.changes.is_empty() && !batch.before && batch.after && batch.revision.0 == 4
    ));

    // 2. Initial without WBI queues behind Nav (does not emit CollectionError yet).
    let init_cmds = plugin
        .event(
            win(HostEvent::CollectionRead {
                request: CollectionRead {
                    mount_id: Id(1),
                    request_id: Id(2),
                    id: content::COMMENTS_WIDGET_ID.into(),
                    data_key: data_key.clone(),
                    base_revision: WireU64(0),
                    before: false,
                    after: false,
                    reason: CollectionReason::Initial,
                    anchor: None,
                    byte_budget: 65_536,
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(init_cmds.is_empty());
    assert!(plugin.windows[&Id(1)].content.pending_wbi_read.is_some());
    // Lazy IntroDetail was submitted; drain it first.
    host.tasks.clear();

    // 3. Complete Nav -> replays CommentMain automatically!
    let (_s, _) = host.deliver_response(&mut plugin, g, nav_op, 200);
    let (nav_read, _) = host.tasks.pop_front().unwrap();
    host.deliver_read_eof(
        &mut plugin,
        g,
        nav_read,
        br#"{"code":0,"data":{"isLogin":false,"wbi_img":{"img_url":"https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png","sub_url":"https://i0.hdslb.com/bfs/wbi/4932caff0ff746eab6f01bf08b70ac45.png"}}}"#,
    );
    assert!(plugin.windows[&Id(1)].content.pending_wbi_read.is_none());
    let comment_op = host
        .tasks
        .iter()
        .find_map(|(op, t)| {
            matches!(t, Task::HttpStart { url, .. } if !url.contains("/x/player/wbi/v2"))
                .then_some(*op)
        })
        .expect("expected replayed CommentMain HttpStart");
    host.tasks.clear();

    // 4. Server responds -403 -> invalidates WBI, triggers Nav, queues retry once!
    let (_s2, _) = host.deliver_response(&mut plugin, g, comment_op, 200);
    let (r2, _) = host.tasks.pop_front().unwrap();
    let retry_cmds = host.deliver_read_eof(&mut plugin, g, r2, br#"{"code":-403,"message":"err"}"#);
    assert!(retry_cmds.is_empty());
    assert!(plugin.windows[&Id(1)].content.pending_wbi_read.is_some());
    let nav2_op = host
        .tasks
        .iter()
        .find_map(|(op, t)| {
            matches!(t, Task::HttpStart { url, .. } if url.contains("/x/web-interface/nav"))
                .then_some(*op)
        })
        .expect("expected Nav refresh after -403");
    host.tasks.clear();

    // 5. Complete second Nav -> retries CommentMain once; a second -403 gives CollectionError (no loop).
    let (_s3, _) = host.deliver_response(&mut plugin, g, nav2_op, 200);
    let (r3, _) = host.tasks.pop_front().unwrap();
    host.deliver_read_eof(
        &mut plugin,
        g,
        r3,
        br#"{"code":0,"data":{"isLogin":false,"wbi_img":{"img_url":"https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png","sub_url":"https://i0.hdslb.com/bfs/wbi/4932caff0ff746eab6f01bf08b70ac45.png"}}}"#,
    );
    let (comment_op2, _) = host.tasks.pop_front().expect("retried CommentMain");
    let (_s4, _) = host.deliver_response(&mut plugin, g, comment_op2, 200);
    let (r4, _) = host.tasks.pop_front().unwrap();
    let final_err = host.deliver_read_eof(&mut plugin, g, r4, br#"{"code":-403,"message":"err"}"#);
    assert!(matches!(
        final_err.as_slice(),
        [HostCommand::CollectionError {
            mount_id: Id(1),
            request_id: Id(2),
            retryable: true,
        }]
    ));
}

#[test]
fn comment_model_pagination_guest_hint_expand_collapse_like_and_add_work() {
    let mut model = CommentModel::default();
    let subject = CommentSubject::ugc(123);
    let data_key = effective_data_key(&subject, CommentSort::Hot);

    let mk_read = |req_id: u64,
                   reason: CollectionReason,
                   base: u64,
                   before: bool,
                   after: bool,
                   anchor: Option<&str>| CollectionRead {
        mount_id: Id(1),
        request_id: Id(req_id),
        id: content::COMMENTS_WIDGET_ID.into(),
        data_key: data_key.clone(),
        base_revision: WireU64(base),
        before,
        after,
        reason,
        anchor: anchor.map(str::to_owned),
        byte_budget: 65_536,
    };

    // Page 1 (guest, has more -> no guest hint yet; pinned appears first & deduped).
    let page1 = CommentPage {
        pinned: vec![sample_comment(10, "UP主", "置顶评论", 0)],
        comments: vec![
            sample_comment(10, "UP主", "置顶评论", 0), // duplicate of pinned -> deduped
            sample_comment(20, "小甲", "第一条普通评论", 2),
        ],
        next_offset: Some("cursor-p2".into()),
        is_end: false,
        all_count: Some(50),
        input_disabled: false,
        input_hint: None,
    };
    let b1 = model.apply_first_page(
        &mk_read(1, CollectionReason::Initial, 0, false, false, None),
        page1,
        false,
    );
    let HostCommand::CollectionBatch { batch: b1 } = b1 else {
        panic!("expected batch 1");
    };
    assert_eq!(b1.revision.0, 1);
    assert!(!b1.before && b1.after);
    assert!(!model.show_guest_hint);
    assert_eq!(model.threads.len(), 2);
    assert!(model.threads[0].comment.pinned);
    assert_eq!(model.threads[0].comment.rpid, 10);
    assert_eq!(model.threads[1].comment.rpid, 20);
    assert!(matches!(
        b1.changes.as_slice(),
        [CollectionChange::Reset { rows }] if rows.len() == 2
    ));

    // Page 2 (`After`, reaches end -> guest_hint_row appended, echoes before=true).
    let page2 = CommentPage {
        pinned: vec![],
        comments: vec![sample_comment(30, "小乙", "第二页评论", 0)],
        next_offset: None,
        is_end: true,
        all_count: Some(50),
        input_disabled: false,
        input_hint: None,
    };
    let last_key = model.emitted_keys.last().unwrap().0.clone();
    let b2 = model.apply_after_page(
        &mk_read(2, CollectionReason::After, 1, true, true, Some(&last_key)),
        page2,
        false,
    );
    let HostCommand::CollectionBatch { batch: b2 } = b2 else {
        panic!("expected batch 2");
    };
    assert_eq!(b2.revision.0, 2);
    assert!(b2.before && !b2.after);
    assert!(model.show_guest_hint);
    assert!(matches!(
        b2.changes.as_slice(),
        [CollectionChange::Insert { rows, .. }] if rows.len() == 2 // rpid 30 + guest_hint_row
    ));

    // Expand thread 20 with 1 of 2 sub-replies -> sub_has_more=true, local_dirty=true.
    let sub1 = SubReplyPage {
        root: None,
        replies: vec![sample_comment(201, "回复A", "楼中楼1", 0)],
        page: 1,
        size: 10,
        count: 2,
    };
    assert!(model.apply_sub_page(20, sub1, 1));
    assert!(model.threads[1].expanded && model.threads[1].sub_has_more);
    assert!(model.local_dirty);
    let rev_after_expand = model.threads[1].revision;

    // Collapse thread 20 -> bumps revision strictly higher.
    assert!(model.collapse_thread(20));
    assert!(!model.threads[1].expanded);
    assert!(model.threads[1].revision > rev_after_expand);

    // Like confirmed on thread 20 -> toggles liked, increments like, bumps revision.
    let rev_before_like = model.threads[1].revision;
    assert!(model.apply_like_confirmed(20, true));
    assert!(model.threads[1].comment.liked);
    assert_eq!(model.threads[1].comment.like, 11);
    assert!(model.threads[1].revision > rev_before_like);

    // Add confirmed top-level comment -> inserted right after pinned (index 1).
    assert!(model.apply_add_confirmed(999, "我".into(), 42, "新评论".into(), None));
    assert_eq!(model.threads[0].comment.rpid, 10); // pinned stays 0
    assert_eq!(model.threads[1].comment.rpid, 999); // new comment at 1
    assert_eq!(model.all_count, Some(51));

    // Logged-in truncation fallback (#64): is_end with <=3 items while all_count > 3 shows hint;
    // normal logged-in feed (all_count == 2) does NOT show hint.
    let mut authed_trunc = CommentModel::default();
    authed_trunc.apply_first_page(
        &mk_read(3, CollectionReason::Initial, 0, false, false, None),
        CommentPage {
            pinned: vec![],
            comments: vec![sample_comment(1, "A", "x", 0)],
            next_offset: None,
            is_end: true,
            all_count: Some(25),
            ..Default::default()
        },
        true,
    );
    assert!(authed_trunc.show_guest_hint);

    let mut authed_full = CommentModel::default();
    authed_full.apply_first_page(
        &mk_read(4, CollectionReason::Initial, 0, false, false, None),
        CommentPage {
            pinned: vec![],
            comments: vec![
                sample_comment(1, "A", "x", 0),
                sample_comment(2, "B", "y", 0),
            ],
            next_offset: None,
            is_end: true,
            all_count: Some(2),
            ..Default::default()
        },
        true,
    );
    assert!(!authed_full.show_guest_hint);
}

#[test]
fn content_actions_always_emit_content_result_and_enforce_auth_and_draft_guard() {
    let mut plugin = BilibiliPlugin::default();
    let mut host = HandleTrackHost::default();
    let g = Generation::default();

    open_ugc_media(&mut plugin, &mut host, g, "BV1uv411q7Mv", 555, 666);
    host.tasks.clear();

    let subject = CommentSubject::ugc(555);
    let draft = effective_draft_key(&plugin.windows[&Id(1)], &subject);

    // 1. Unauthenticated editor submit -> Rejected (请先登录), 0 HTTP tasks.
    let res = plugin
        .event(
            win(HostEvent::ContentAction {
                action: ContentAction {
                    invocation_id: Id(101),
                    action_id: actions::SUBMIT.into(),
                    target: ContentTarget::Editor {
                        id: content::EDITOR_WIDGET_ID.into(),
                        draft_key: draft.clone(),
                        modal_id: None,
                    },
                    input: Some(ContentInput {
                        text: "hello".into(),
                        revision: WireU64(1),
                        attachments: Vec::new(),
                    }),
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        res.as_slice(),
        [HostCommand::ContentResult {
            invocation_id: Id(101),
            outcome: ContentOutcome::Rejected,
            message: Some(msg),
        }] if msg.contains("登录")
    ));
    assert!(host.tasks.is_empty());

    // 2. Logged in with stale draft_key -> Rejected, 0 HTTP tasks.
    plugin.session.sessdata = "tok".into();
    plugin.session.bili_jct = "csrf".into();
    let stale_res = plugin
        .event(
            win(HostEvent::ContentAction {
                action: ContentAction {
                    invocation_id: Id(102),
                    action_id: actions::SUBMIT.into(),
                    target: ContentTarget::Editor {
                        id: content::EDITOR_WIDGET_ID.into(),
                        draft_key: "stale-draft".into(),
                        modal_id: None,
                    },
                    input: Some(ContentInput {
                        text: "hello".into(),
                        revision: WireU64(1),
                        attachments: Vec::new(),
                    }),
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        stale_res.as_slice(),
        [HostCommand::ContentResult {
            invocation_id: Id(102),
            outcome: ContentOutcome::Rejected,
            ..
        }]
    ));
    assert!(host.tasks.is_empty());

    // 3. Stale mount_id on Row action -> Rejected.
    let row_res = plugin
        .event(
            win(HostEvent::ContentAction {
                action: ContentAction {
                    invocation_id: Id(103),
                    action_id: actions::LIKE.into(),
                    target: ContentTarget::Row {
                        mount_id: Id(999),
                        key: "c.1".into(),
                        revision: WireU64(1),
                        widget_id: None,
                    },
                    input: None,
                },
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        row_res.as_slice(),
        [HostCommand::ContentResult {
            invocation_id: Id(103),
            outcome: ContentOutcome::Rejected,
            ..
        }]
    ));

    // 4. Sort switch changes data_key and re-sends SetSidebar.
    let hot_key = effective_data_key(&subject, CommentSort::Hot);
    let sort_cmds = plugin
        .event(
            win(HostEvent::Action {
                id: actions::SORT_NEW.into(),
                value: None,
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert_eq!(plugin.windows[&Id(1)].content.sort, CommentSort::Latest);
    let panel = find_sidebar(&sort_cmds).expect("sort switch sidebar");
    let Widget::Collection {
        data_key: new_key, ..
    } = &panel.sections[2].widgets[0]
    else {
        panic!("expected Collection");
    };
    assert_ne!(hot_key, *new_key);

    // 5. CANCEL_REPLY clears reply_target and re-sends SetSidebar.
    plugin.windows.get_mut(&Id(1)).unwrap().content.reply_target = Some(ReplyTarget {
        root: 1,
        parent: 1,
        name: "Bob".into(),
    });
    let cancel_cmds = plugin
        .event(
            win(HostEvent::Action {
                id: actions::CANCEL_REPLY.into(),
                value: None,
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(plugin.windows[&Id(1)].content.reply_target.is_none());
    assert!(find_sidebar(&cancel_cmds).is_some());
}

#[test]
fn handle_cleanup_closes_all_content_http_handles_on_media_change_close_context_and_logout() {
    let mut plugin = BilibiliPlugin::default();
    plugin.session.sessdata = "tok".into();
    plugin.session.bili_jct = "csrf".into();
    plugin.session.buvid3 = "BUV".into();
    seed_wbi(&mut plugin);
    let mut host = HandleTrackHost::default();
    let mut g = Generation {
        media: Id(1),
        seek: Id(0),
        context: Id(1),
    };

    // Open media 1 and drain enhancement tasks so only content jobs remain.
    open_ugc_media(&mut plugin, &mut host, g, "BV1uv411q7Mv", 555, 666);
    for (op, _) in std::mem::take(&mut host.tasks) {
        let _ = host.deliver_err(&mut plugin, g, op, "cancelled");
    }
    host.assert_zero_live_handles();

    // Start CollectionRead (starts CommentMain + lazy IntroDetail).
    let subject = CommentSubject::ugc(555);
    let data_key = effective_data_key(&subject, CommentSort::Hot);
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(10),
                        request_id: Id(20),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key,
                        base_revision: WireU64(0),
                        before: false,
                        after: false,
                        reason: CollectionReason::Initial,
                        anchor: None,
                        byte_budget: 65_536,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (comment_op, _) = host.tasks.pop_front().expect("CommentMain op");
    let (intro_op, _) = host.tasks.pop_front().expect("IntroDetail op");
    // Advance CommentMain into HttpRead so a live stream_handle is allocated!
    let (_stream, _) = host.deliver_response(&mut plugin, g, comment_op, 200);
    let (_read_op, _) = host.tasks.pop_front().expect("CommentMain HttpRead");

    // Also start an in-flight CommentAdd POST via start_http_post (verifies blob is closed on submit!).
    {
        let mut st = plugin.windows.remove(&Id(1)).unwrap();
        plugin
            .start_http_post(
                &mut st,
                content::REPLY_ADD_URL.into(),
                "oid=555&type=1&message=hi&csrf=csrf",
                HttpFlow::CommentAdd {
                    invocation_id: Id(777),
                    subject,
                    mount_id: Some(Id(10)),
                    target: None,
                    message: "hi".into(),
                    account_epoch: plugin.account_epoch,
                },
                &mut host,
            )
            .unwrap();
        plugin.windows.insert(Id(1), st);
    }
    // Verify POST write carries full api_headers (with buvid3).
    let (_, add_task) = host.tasks.pop_front().expect("CommentAdd POST");
    let Task::HttpStart {
        headers: post_headers,
        ..
    } = add_task
    else {
        panic!("expected POST HttpStart");
    };
    let post_cookie = post_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap();
    assert!(
        post_cookie.contains("buvid3=BUV"),
        "writes must keep buvid3 in Cookie"
    );
    assert!(
        host.live_blobs.is_empty(),
        "start_http_post must close body blob immediately after submit"
    );
    assert!(!host.live_ops.is_empty() && !host.live_streams.is_empty());

    // 1. Advance `generation.media` within same context -> cancels ALL content ops & streams,
    // emits ContentResult(Unknown) for CommentAdd and CollectionError for CommentMain!
    g.media = Id(2);
    let switch_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaClosed { generation: g }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let _ = intro_op;
    host.assert_zero_live_handles();
    assert!(switch_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(777),
            outcome: ContentOutcome::Unknown,
            ..
        }
    )));
    assert!(switch_cmds.iter().any(|c| matches!(
        c,
        HostCommand::CollectionError {
            mount_id: Id(10),
            request_id: Id(20),
            ..
        }
    )));

    // 2. Context advance does NOT call host.close on revoked handles, still resolves CommentLike as Unknown.
    open_ugc_media(&mut plugin, &mut host, g, "BV1uv411q7Mv", 555, 666);
    for (op, _) in std::mem::take(&mut host.tasks) {
        let _ = host.deliver_err(&mut plugin, g, op, "cancelled");
    }
    let like_op = {
        let mut st = plugin.windows.remove(&Id(1)).unwrap();
        plugin
            .start_http_post(
                &mut st,
                content::REPLY_ACTION_URL.into(),
                "oid=555&type=1&rpid=1&action=1&csrf=csrf",
                HttpFlow::CommentLike {
                    invocation_id: Id(888),
                    subject,
                    mount_id: Id(10),
                    rpid: 1,
                    like: true,
                    account_epoch: plugin.account_epoch,
                },
                &mut host,
            )
            .unwrap();
        plugin.windows.insert(Id(1), st);
        host.tasks.pop_front().unwrap().0
    };
    host.closed.clear();
    g.context = Id(2);
    let ctx_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::Tick {
                    generation: g,
                    position: 1.0,
                    duration: 300.0,
                    paused: false,
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(
        !host.closed.contains(&like_op),
        "must not close host-revoked handle after context advance"
    );
    assert!(ctx_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(888),
            outcome: ContentOutcome::Unknown,
            ..
        }
    )));

    // 3. Transport failure on CommentLike -> ContentResult(Unknown); on CommentSub -> Rejected.
    host.live_ops.clear();
    let (like_op2, sub_op) = {
        let mut st = plugin.windows.remove(&Id(1)).unwrap();
        plugin
            .start_http_post(
                &mut st,
                content::REPLY_ACTION_URL.into(),
                "oid=555&type=1&rpid=1&action=1&csrf=csrf",
                HttpFlow::CommentLike {
                    invocation_id: Id(901),
                    subject,
                    mount_id: Id(10),
                    rpid: 1,
                    like: true,
                    account_epoch: plugin.account_epoch,
                },
                &mut host,
            )
            .unwrap();
        let l = host.tasks.pop_front().unwrap().0;
        plugin
            .start_http(
                &mut st,
                "GET",
                "https://api.bilibili.com/x/v2/reply/reply?oid=555&type=1&root=1&ps=10&pn=1".into(),
                true,
                None,
                HttpFlow::CommentSub {
                    invocation_id: Id(902),
                    subject,
                    mount_id: Id(10),
                    root: 1,
                    page: 1,
                },
                &mut host,
            )
            .unwrap();
        let s = host.tasks.pop_front().unwrap().0;
        plugin.windows.insert(Id(1), st);
        (l, s)
    };
    let like_fail = host.deliver_err(&mut plugin, g, like_op2, "network");
    assert!(matches!(
        like_fail.as_slice(),
        [HostCommand::ContentResult {
            invocation_id: Id(901),
            outcome: ContentOutcome::Unknown,
            ..
        }]
    ));
    let sub_fail = host.deliver_err(&mut plugin, g, sub_op, "network");
    assert!(matches!(
        sub_fail.as_slice(),
        [HostCommand::ContentResult {
            invocation_id: Id(902),
            outcome: ContentOutcome::Rejected,
            ..
        }]
    ));
    host.assert_zero_live_handles();

    // 4. Logout cancels in-flight write, resolves as Unknown, clears reply_target, triggers refresh.
    {
        let mut st = plugin.windows.remove(&Id(1)).unwrap();
        st.content.comments.mount_id = Some(Id(10));
        st.content.reply_target = Some(ReplyTarget {
            root: 1,
            parent: 1,
            name: "Alice".into(),
        });
        plugin
            .start_http_post(
                &mut st,
                content::REPLY_ADD_URL.into(),
                "oid=555&type=1&message=bye&csrf=csrf",
                HttpFlow::CommentAdd {
                    invocation_id: Id(903),
                    subject,
                    mount_id: Some(Id(10)),
                    target: None,
                    message: "bye".into(),
                    account_epoch: plugin.account_epoch,
                },
                &mut host,
            )
            .unwrap();
        plugin.windows.insert(Id(1), st);
        host.tasks.clear();
    }
    let logout_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::Action {
                    id: "logout".into(),
                    value: None,
                    snapshot: None,
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    host.assert_zero_live_handles();
    assert!(plugin.windows[&Id(1)].content.reply_target.is_none());
    assert!(logout_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(903),
            outcome: ContentOutcome::Unknown,
            ..
        }
    )));
    assert!(
        logout_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::CollectionChanged { mount_id: Id(10) }))
    );
}

#[test]
fn intro_command_opens_valid_modal_immediately_and_respects_cancel() {
    let mut plugin = BilibiliPlugin::default();
    seed_wbi(&mut plugin);
    let mut host = HandleTrackHost::default();
    let g = Generation::default();

    // 1. Without media -> toast, no modal.
    let idle_cmds = plugin
        .event(
            win(HostEvent::Command {
                id: "intro".into(),
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(
        idle_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::ShowToast { .. }))
    );
    assert!(
        !idle_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::OpenModal { .. }))
    );

    // 2. With active UGC media -> opens valid modal immediately AND fires lazy IntroDetail fetch.
    open_ugc_media(&mut plugin, &mut host, g, "BV1PmS4zfESM", 555, 666);
    host.tasks.clear();
    let cmds = plugin
        .event(
            win(HostEvent::Command {
                id: "intro".into(),
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let modal = cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::OpenModal { modal } if modal.id == content::INTRO_MODAL_ID => {
                Some(&**modal)
            }
            _ => None,
        })
        .expect("expected intro OpenModal");
    assert_host_valid_modal(modal);
    assert!(
        modal
            .subtitle
            .as_deref()
            .is_some_and(|s| s.contains("插件设置")),
        "intro modal subtitle must guide user to 插件设置 for comments"
    );
    let (intro_op, _) = host.tasks.pop_front().expect("lazy IntroDetail fetch");

    // 3. Closing modal before IntroDetail completes prevents popping it back open!
    plugin
        .event(
            win(HostEvent::ModalCancel {
                id: content::INTRO_MODAL_ID.into(),
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(!plugin.windows[&Id(1)].content.intro_modal_open);

    let (_s, _) = host.deliver_response(&mut plugin, g, intro_op, 200);
    let (read_op, _) = host.tasks.pop_front().unwrap();
    let finish_cmds = host.deliver_read_eof(&mut plugin, g, read_op, br#"{"code":0,"data":{}}"#);
    assert!(
        !finish_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::OpenModal { .. })),
        "closed intro modal must not reopen when async fetch completes"
    );
    assert!(find_sidebar(&finish_cmds).is_some());

    // 4. Pre-loaded intro renders RichText directly inside modal.
    plugin.windows.get_mut(&Id(1)).unwrap().content.intro = Some(VideoIntro {
        title: "完整标题".into(),
        ..Default::default()
    });
    plugin.windows.get_mut(&Id(1)).unwrap().content.intro_loaded = true;
    let ready_cmds = plugin
        .event(
            win(HostEvent::Command {
                id: "intro".into(),
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let ready_modal = ready_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::OpenModal { modal } => Some(&**modal),
            _ => None,
        })
        .expect("ready intro modal");
    assert_host_valid_modal(ready_modal);
    assert_eq!(ready_modal.title, "完整标题");
    assert!(ready_modal.widgets.iter().any(|w| matches!(
        w,
        Widget::RichText {
            id,
            max_lines: None,
            expandable: false,
            ..
        } if id == content::INTRO_WIDGET_ID
    )));
}

fn mock_row(key: &str, rev: u64) -> iris_plugin_sdk::api::content::CollectionRow {
    iris_plugin_sdk::api::content::CollectionRow {
        key: key.to_owned(),
        revision: WireU64(rev),
        widgets: vec![Widget::Label {
            text: format!("row {key} r{rev}"),
            muted: false,
            mono: false,
            color: None,
            size: None,
            bold: false,
            visible_when: None,
        }],
    }
}

#[test]
fn restore_subwindow_supports_before_after_and_scoped_local_diff_without_snapping() {
    let mk_read = |req_id: u64,
                   reason: CollectionReason,
                   base: u64,
                   before: bool,
                   after: bool,
                   anchor: Option<&str>| CollectionRead {
        mount_id: Id(1),
        request_id: Id(req_id),
        id: content::COMMENTS_WIDGET_ID.into(),
        data_key: "c1-123-3".into(),
        base_revision: WireU64(base),
        before,
        after,
        reason,
        anchor: anchor.map(str::to_owned),
        byte_budget: 262_144,
    };

    let rows_80: Vec<_> = (0..80).map(|i| mock_row(&format!("c-{i}"), 1)).collect();
    let mut model = CommentModel {
        is_end: true,
        loaded: true,
        mount_id: Some(Id(1)),
        ..Default::default()
    };

    // 1. Restore around c-48 -> emits 32 rows [c-32..c-64], before=true, after=true.
    let restore = model.build_restore_from_rows(
        rows_80.clone(),
        &mk_read(1, CollectionReason::Restore, 0, false, false, Some("c-48")),
        Some("c-48"),
    );
    let HostCommand::CollectionBatch { batch: r_batch } = restore else {
        panic!("expected Restore batch");
    };
    assert!(r_batch.before && r_batch.after);
    assert_eq!(model.emitted_keys.len(), 32);
    assert_eq!(model.emitted_keys.first().unwrap().0, "c-32");
    assert_eq!(model.emitted_keys.last().unwrap().0, "c-63");

    // 2. Before from c-32 -> prepends c-8..c-32 (24 rows, before=true), then c-0..c-8 (before=false).
    let b1 = model.build_before_from_rows(
        rows_80.clone(),
        &mk_read(2, CollectionReason::Before, 1, true, true, Some("c-32")),
    );
    let HostCommand::CollectionBatch { batch: b1 } = b1 else {
        panic!("expected Before batch 1");
    };
    assert!(b1.before && b1.after);
    assert!(matches!(
        b1.changes.as_slice(),
        [CollectionChange::Insert { after: None, rows }]
            if rows.len() == 24 && rows[0].key == "c-8" && rows[23].key == "c-31"
    ));
    assert_eq!(model.emitted_keys.first().unwrap().0, "c-8");

    let b2 = model.build_before_from_rows(
        rows_80.clone(),
        &mk_read(3, CollectionReason::Before, 2, true, true, Some("c-8")),
    );
    let HostCommand::CollectionBatch { batch: b2 } = b2 else {
        panic!("expected Before batch 2");
    };
    assert!(!b2.before && b2.after);
    assert!(matches!(
        b2.changes.as_slice(),
        [CollectionChange::Insert { after: None, rows }]
            if rows.len() == 8 && rows[0].key == "c-0" && rows[7].key == "c-7"
    ));

    // At index 0, Before returns empty batch with before=false.
    let b3 = model.build_before_from_rows(
        rows_80.clone(),
        &mk_read(4, CollectionReason::Before, 3, false, true, Some("c-0")),
    );
    assert!(matches!(
        b3,
        HostCommand::CollectionBatch { batch } if batch.changes.is_empty() && !batch.before
    ));

    // 3. Cached After from c-63 serves remaining cached suffix c-64..c-80 synchronously!
    let a1 = model
        .try_build_cached_after_from_rows(
            rows_80.clone(),
            &mk_read(5, CollectionReason::After, 3, false, true, Some("c-63")),
        )
        .expect("cached After must serve c-64..c-80");
    let HostCommand::CollectionBatch { batch: a1 } = a1 else {
        panic!("expected After batch");
    };
    assert!(!a1.after); // reached end of cached rows and is_end=true
    assert!(matches!(
        a1.changes.as_slice(),
        [CollectionChange::Insert { after: Some(k), rows }]
            if k == "c-63" && rows.len() == 16 && rows[0].key == "c-64" && rows[15].key == "c-79"
    ));

    // 4. Local diff while mid-window [c-32..c-64] only touches changed rows inside the window
    // and keeps before=true, after=true accurate!
    model.build_restore_from_rows(
        rows_80.clone(),
        &mk_read(6, CollectionReason::Restore, 4, false, false, Some("c-48")),
        Some("c-48"),
    );
    let mut mutated = rows_80.clone();
    mutated[40] = mock_row("c-40", 2);
    mutated.insert(41, mock_row("s-40-1", 1));
    let diff = model.build_local_diff_from_rows(
        mutated,
        &mk_read(7, CollectionReason::Refresh, 5, true, true, None),
    );
    let HostCommand::CollectionBatch { batch: d_batch } = diff else {
        panic!("expected local diff batch");
    };
    assert!(d_batch.before && d_batch.after);
    assert_eq!(d_batch.changes.len(), 2);
    assert!(matches!(
        &d_batch.changes[0],
        CollectionChange::Replace { row } if row.key == "c-40" && row.revision.0 == 2
    ));
    assert!(matches!(
        &d_batch.changes[1],
        CollectionChange::Insert { after: Some(k), rows }
            if k == "c-40" && rows.len() == 1 && rows[0].key == "s-40-1"
    ));
    assert_eq!(model.emitted_keys.first().unwrap().0, "c-32");
    assert_eq!(model.emitted_keys.last().unwrap().0, "c-63");

    // 5. Overflow fallback during Refresh with anchor=None preserves mid-window anchor (no snap to 0)!
    let mut huge_mut = rows_80;
    for i in 0..70 {
        huge_mut.insert(41 + i, mock_row(&format!("s-40-{i}"), 1));
    }
    let overflow = model.build_local_diff_from_rows(
        huge_mut,
        &mk_read(8, CollectionReason::Refresh, 6, true, true, None),
    );
    let HostCommand::CollectionBatch { batch: o_batch } = overflow else {
        panic!("expected overflow restore batch");
    };
    assert!(
        o_batch.before,
        "overflow fallback must not snap back to row 0"
    );
    assert!(matches!(
        o_batch.changes.as_slice(),
        [CollectionChange::Reset { rows }] if rows[0].key != "c-0"
    ));
}

#[test]
fn duplicate_sub_reply_delivery_preserves_has_more_and_bumps_more_row_revision() {
    let mut model = CommentModel::default();
    let mk_read = CollectionRead {
        mount_id: Id(1),
        request_id: Id(1),
        id: content::COMMENTS_WIDGET_ID.into(),
        data_key: "c1-123-3".into(),
        base_revision: WireU64(0),
        before: false,
        after: false,
        reason: CollectionReason::Initial,
        anchor: None,
        byte_budget: 65_536,
    };
    model.apply_first_page(
        &mk_read,
        CommentPage {
            comments: vec![sample_comment(20, "小甲", "主评", 5)],
            is_end: true,
            all_count: Some(1),
            ..Default::default()
        },
        true,
    );

    // First page 1 delivery sets expanded=true, sub_has_more=true, bumps more_row_revision.
    let sub_p1 = SubReplyPage {
        root: None,
        replies: vec![sample_comment(201, "A", "回复1", 0)],
        page: 1,
        size: 10,
        count: 5,
    };
    assert!(model.apply_sub_page(20, sub_p1.clone(), 1));
    assert!(model.threads[0].sub_has_more);
    let more_rev_1 = model.threads[0].more_row_revision;

    // Duplicate delivery of page 1 (added == 0, fetched_page <= prev_page) MUST NOT clear sub_has_more!
    assert!(model.apply_sub_page(20, sub_p1, 1));
    assert!(
        model.threads[0].sub_has_more,
        "duplicate page-1 delivery must not wipe out 加载更多回复"
    );
    let more_rev_2 = model.threads[0].more_row_revision;
    assert!(
        more_rev_2 > more_rev_1,
        "more_row_revision must strictly increase on updates"
    );

    // Adding a local sub-reply while sub_has_more=true also bumps more_row_revision,
    // and flatten_rows attaches that revision to the more_replies_row.
    assert!(model.apply_add_confirmed(
        202,
        "我".into(),
        42,
        "新楼中楼".into(),
        Some(&ReplyTarget {
            root: 20,
            parent: 20,
            name: "小甲".into(),
        }),
    ));
    let more_rev_3 = model.threads[0].more_row_revision;
    assert!(more_rev_3 > more_rev_2);
    let flat = model.flatten_rows(true);
    assert_eq!(flat.last().unwrap().revision.0, more_rev_3);
}

#[test]
fn uncached_pgc_intro_backfills_comment_subject_from_season_response() {
    let mut plugin = BilibiliPlugin::default();
    seed_wbi(&mut plugin);
    let mut host = HandleTrackHost::default();
    let g = Generation::default();

    // Open PGC episode ep:754321 with no cached season and aid=0.
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaOpened {
                    generation: g,
                    snapshot: PlaybackSnapshot {
                        media: Some(Id(300)),
                        uri: Some("iris-plugin://community.bilibili/bangumi/ep%3A754321".into()),
                        title: Some("番剧第1话".into()),
                        ..Default::default()
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(plugin.windows[&Id(1)].content.subject.is_none());
    host.tasks.clear();

    // Invoke `intro` -> triggers lazy IntroPgcSeason fetch.
    plugin
        .event(
            win(HostEvent::Command {
                id: "intro".into(),
                snapshot: None,
            }),
            &mut host,
            NOW,
        )
        .unwrap();
    let (season_op, task) = host.tasks.pop_front().expect("IntroPgcSeason fetch");
    assert!(
        matches!(task, Task::HttpStart { url, .. } if url.contains("/pgc/view/web/season?ep_id=754321"))
    );

    // Deliver season JSON with episodes[].aid -> backfills CommentSubject::pgc_episode(998877)!
    let (_s, _) = host.deliver_response(&mut plugin, g, season_op, 200);
    let (read_op, _) = host.tasks.pop_front().unwrap();
    let cmds = host.deliver_read_eof(
        &mut plugin,
        g,
        read_op,
        r#"{"code":0,"result":{"season_id":43164,"title":"测试番剧","episodes":[{"id":754321,"aid":998877,"cid":602,"title":"1"}]}}"#.as_bytes(),
    );
    assert_eq!(
        plugin.windows[&Id(1)].content.subject,
        Some(CommentSubject::pgc_episode(998_877))
    );
    let panel = find_sidebar(&cmds).expect("sidebar updated with Collection");
    assert_eq!(assert_host_valid_sidebar(panel), 1);
    host.assert_zero_live_handles();
}

fn load_fixture_bytes(name: &str, fallback: Value) -> Vec<u8> {
    let external = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name);
    if let Ok(raw) = std::fs::read(&external) {
        raw
    } else {
        serde_json::to_vec(&fallback).unwrap()
    }
}

/// Mirrors `crates/iris-plugin-host/src/validation/collection.rs` row widget & batch limits.
fn assert_host_valid_collection_rows(rows: &[iris_plugin_sdk::api::content::CollectionRow]) {
    assert!(
        rows.len() <= iris_plugin_sdk::api::content::COLLECTION_BATCH_ROWS,
        "batch exceeds 64 rows: {}",
        rows.len()
    );
    let mut keys = BTreeSet::new();
    let mut total_widgets = 0usize;
    for row in rows {
        assert!(is_valid_id(&row.key), "invalid row key: {:?}", row.key);
        assert!(
            keys.insert(row.key.clone()),
            "duplicate row key: {}",
            row.key
        );
        assert!(row.revision.0 > 0, "row revision must be > 0");
        assert!(!row.widgets.is_empty(), "row widgets must be non-empty");
        let mut row_ids = BTreeSet::new();
        let mut collections = 0usize;
        validate_widgets_strict(
            &row.widgets,
            0,
            false,
            &mut collections,
            &mut row_ids,
            &mut total_widgets,
        );
        assert_eq!(collections, 0);
        assert_allowed_row_widgets(&row.widgets);
    }
    assert!(
        total_widgets <= 512,
        "batch exceeds 512 widgets: {total_widgets}"
    );
}

fn assert_allowed_row_widgets(widgets: &[Widget]) {
    for w in widgets {
        match w {
            Widget::Label {
                visible_when: None, ..
            }
            | Widget::Stat { .. }
            | Widget::Progress { .. }
            | Widget::RichText { .. }
            | Widget::Button { .. }
            | Widget::Image {
                action_id: None, ..
            }
            | Widget::Badge {
                action_id: None, ..
            }
            | Widget::Divider => {}
            Widget::Card {
                children,
                visible_when: None,
                ..
            }
            | Widget::Column {
                children,
                visible_when: None,
                ..
            }
            | Widget::Row {
                children,
                visible_when: None,
                ..
            } => {
                assert_allowed_row_widgets(children);
            }
            other => panic!("disallowed widget inside CollectionRow: {other:?}"),
        }
    }
}

fn fixture_reply_stub(rpid: u64, uname: &str, msg: &str, rcount: u64, top: bool) -> Value {
    json!({
        "rpid": rpid,
        "rpid_str": rpid.to_string(),
        "oid": 117_841_890_117_211u64,
        "type": 1,
        "mid": 2000 + rpid % 1000,
        "root": 0,
        "parent": 0,
        "count": rcount,
        "rcount": rcount,
        "ctime": 1_700_000_000,
        "like": 42,
        "action": 0,
        "member": {
            "mid": (2000 + rpid % 1000).to_string(),
            "uname": uname,
            "level_info": { "current_level": 6 }
        },
        "content": { "message": msg, "members": [] },
        "reply_control": {
            "time_desc": "1天前发布",
            "is_up_top": top,
            "sub_reply_entry_text": if rcount > 0 { format!("共{rcount}条回复") } else { String::new() }
        },
        "up_action": { "like": top, "reply": false }
    })
}

#[test]
fn e2e_ugc_full_pipeline_real_fixtures_intro_paging_expand_like_reply_modal_and_cleanup() {
    let view_detail_bytes = load_fixture_bytes(
        "view_detail_sample.json",
        json!({
            "code": 0,
            "data": {
                "View": {
                    "bvid": "BV1PmS4zfESM",
                    "aid": 117_841_890_117_211u64,
                    "title": "集成测试视频标题",
                    "desc": "普通简介",
                    "desc_v2": [
                        { "raw_text": "感谢 ", "type": 1, "biz_id": 0 },
                        { "raw_text": "合作UP", "type": 2, "biz_id": 999 }
                    ],
                    "pubdate": 1_700_000_000,
                    "owner": { "mid": 1001, "name": "测试作者" },
                    "stat": { "view": 123456, "danmaku": 456, "reply": 1110, "like": 9999, "coin": 888, "favorite": 777 }
                },
                "Tags": [
                    { "tag_id": 1, "tag_name": "动画", "tag_type": "old_channel" },
                    { "tag_id": 2, "tag_name": "测试话题", "tag_type": "topic" }
                ]
            }
        }),
    );
    let main_hot_bytes = load_fixture_bytes(
        "reply_wbi_main_hot.json",
        json!({
            "code": 0,
            "data": {
                "cursor": {
                    "is_begin": true,
                    "is_end": false,
                    "all_count": 1110,
                    "pagination_reply": { "next_offset": "CAEiAggC" }
                },
                "top_replies": [fixture_reply_stub(328_088_558_640, "作者本人", "置顶说明", 0, true)],
                "replies": [
                    fixture_reply_stub(328_023_866_272, "观众甲", "第一条热评 @合作UP", 15, false),
                    fixture_reply_stub(328_050_518_208, "观众乙", "第二条热评", 0, false)
                ]
            }
        }),
    );
    let main_page2_bytes = load_fixture_bytes(
        "reply_wbi_main_page2.json",
        json!({
            "code": 0,
            "data": {
                "cursor": {
                    "is_begin": false,
                    "is_end": true,
                    "all_count": 1110,
                    "pagination_reply": {}
                },
                "replies": [fixture_reply_stub(324_195_058_193, "观众丙", "第二页热评", 0, false)]
            }
        }),
    );
    let sub_replies_bytes = load_fixture_bytes(
        "reply_sub_replies.json",
        json!({
            "code": 0,
            "data": {
                "page": { "num": 1, "size": 10, "count": 25 },
                "root": fixture_reply_stub(328_023_866_272, "观众甲", "第一条热评", 25, false),
                "replies": [
                    fixture_reply_stub(4_066_363_586, "楼中楼1", "回复内容一", 0, false),
                    fixture_reply_stub(4_070_566_836, "楼中楼2", "回复内容二", 0, false)
                ]
            }
        }),
    );

    let mut plugin = BilibiliPlugin::default();
    plugin.session.buvid3 = "GUEST-BUVID3-E2E".into();
    seed_wbi(&mut plugin);
    let mut host = HandleTrackHost::default();
    let g = Generation {
        media: Id(1),
        seek: Id(0),
        context: Id(1),
    };

    // 1. Open UGC video (48-bit aid) and drain enhancement tasks.
    let aid = 117_841_890_117_211u64;
    let opened = open_ugc_media(&mut plugin, &mut host, g, "BV1PmS4zfESM", aid, 28_000_001);
    assert_eq!(assert_host_valid_sidebar(find_sidebar(&opened).unwrap()), 1);
    for (op, _) in std::mem::take(&mut host.tasks) {
        let _ = host.deliver_err(&mut plugin, g, op, "cancelled");
    }
    host.assert_zero_live_handles();

    let subject = CommentSubject::ugc(aid);
    let data_key = content::comment_data_key(&subject, CommentSort::Hot);
    assert_eq!(data_key, format!("c1-{aid}-hot"));

    // 2. CollectionRead(Initial) -> fires cookie-less CommentMain + lazy view/detail!
    let init_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(10),
                        request_id: Id(101),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key: data_key.clone(),
                        base_revision: WireU64(0),
                        before: false,
                        after: false,
                        reason: CollectionReason::Initial,
                        anchor: None,
                        byte_budget: 262_144,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(init_cmds.is_empty());
    let (main1_op, main1_task) = host.tasks.pop_front().expect("CommentMain page 1");
    let (detail_op, detail_task) = host.tasks.pop_front().expect("lazy IntroDetail");
    let Task::HttpStart {
        url: main1_url,
        headers: main1_headers,
        ..
    } = main1_task
    else {
        panic!("expected CommentMain HttpStart");
    };
    assert!(main1_url.starts_with("https://api.bilibili.com/x/v2/reply/wbi/main?"));
    assert!(main1_url.contains(&format!("oid={aid}")));
    assert!(
        main1_url.contains("type=1")
            && main1_url.contains("mode=3")
            && main1_url.contains("w_rid=")
    );
    let main1_cookie = main1_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap();
    assert_eq!(
        main1_cookie, "CURRENT_FNVAL=4048",
        "guest comment read must omit buvid3 while staying non-empty"
    );
    assert!(matches!(
        detail_task,
        Task::HttpStart { url, .. } if url == "https://api.bilibili.com/x/web-interface/view/detail?bvid=BV1PmS4zfESM"
    ));

    // 3. Lazy view/detail hydrates the intro without mounting it over the comment list.
    let (_s, _) = host.deliver_response(&mut plugin, g, detail_op, 200);
    let (detail_read, _) = host.tasks.pop_front().unwrap();
    let detail_cmds = host.deliver_read_eof(&mut plugin, g, detail_read, &view_detail_bytes);
    let intro_panel = find_sidebar(&detail_cmds).expect("comment sidebar after intro hydration");
    assert_eq!(assert_host_valid_sidebar(intro_panel), 1);
    assert!(plugin.windows[&Id(1)].content.intro_loaded);
    let loaded_intro = plugin.windows[&Id(1)].content.intro.as_ref().unwrap();
    assert!(!loaded_intro.tags.is_empty());
    assert!(!loaded_intro.desc.is_empty());

    // 4. Complete CommentMain page 1 -> pinned comment first, valid host rows, count heading updated!
    let (_s, _) = host.deliver_response(&mut plugin, g, main1_op, 200);
    let (main1_read, _) = host.tasks.pop_front().unwrap();
    let main1_cmds = host.deliver_read_eof(&mut plugin, g, main1_read, &main_hot_bytes);
    let b1 = main1_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::CollectionBatch { batch } => Some(batch),
            _ => None,
        })
        .expect("page 1 CollectionBatch");
    assert_eq!(b1.revision.0, 1);
    assert!(!b1.before && b1.after);
    let [CollectionChange::Reset { rows: p1_rows }] = b1.changes.as_slice() else {
        panic!("expected Reset on page 1");
    };
    assert_host_valid_collection_rows(p1_rows);
    let pinned_rpid = plugin.windows[&Id(1)].content.comments.threads[0]
        .comment
        .rpid;
    assert!(
        plugin.windows[&Id(1)].content.comments.threads[0]
            .comment
            .pinned
    );
    assert_eq!(p1_rows[0].key, format!("c-{pinned_rpid}"));
    let count_panel = find_sidebar(&main1_cmds).expect("count heading sidebar update");
    assert_eq!(assert_host_valid_sidebar(count_panel), 1);
    assert!(count_panel.sections[1].heading.contains("评论 ·"));

    // 5. CollectionRead(After) -> sends pagination_str with next_offset (still no buvid3) -> page 2 Insert!
    let last_p1_key = p1_rows.last().unwrap().key.clone();
    let expected_offset = plugin.windows[&Id(1)]
        .content
        .comments
        .next_offset
        .clone()
        .expect("next_offset");
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(10),
                        request_id: Id(102),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key: data_key.clone(),
                        base_revision: WireU64(1),
                        before: false,
                        after: true,
                        reason: CollectionReason::After,
                        anchor: Some(last_p1_key.clone()),
                        byte_budget: 262_144,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (main2_op, main2_task) = host.tasks.pop_front().expect("CommentMain page 2");
    let Task::HttpStart {
        url: main2_url,
        headers: main2_headers,
        ..
    } = main2_task
    else {
        panic!("expected page 2 HttpStart");
    };
    assert!(main2_url.contains("pagination_str=") && main2_url.contains(&expected_offset));
    let main2_cookie = main2_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap();
    assert!(!main2_cookie.contains("buvid3"));
    let (_s, _) = host.deliver_response(&mut plugin, g, main2_op, 200);
    let (main2_read, _) = host.tasks.pop_front().unwrap();
    let main2_cmds = host.deliver_read_eof(&mut plugin, g, main2_read, &main_page2_bytes);
    let b2 = main2_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::CollectionBatch { batch } => Some(batch),
            _ => None,
        })
        .expect("page 2 CollectionBatch");
    assert_eq!(b2.revision.0, 2);
    let [
        CollectionChange::Insert {
            after,
            rows: p2_rows,
        },
    ] = b2.changes.as_slice()
    else {
        panic!("expected Insert on page 2");
    };
    assert_eq!(after.as_deref(), Some(last_p1_key.as_str()));
    assert_host_valid_collection_rows(p2_rows);

    // 6. ContentAction(EXPAND) on a thread with replies -> fetches reply/reply (no buvid3),
    // blocks duplicate in-flight click, then Refresh diff inserts sub-replies + more_replies_row!
    let expand_rpid = plugin.windows[&Id(1)]
        .content
        .comments
        .threads
        .iter()
        .find(|t| t.comment.reply_count > 0)
        .unwrap()
        .comment
        .rpid;
    let expand_key = format!("c-{expand_rpid}");
    let exp_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::ContentAction {
                    action: ContentAction {
                        invocation_id: Id(201),
                        action_id: actions::EXPAND.into(),
                        target: ContentTarget::Row {
                            mount_id: Id(10),
                            key: expand_key.clone(),
                            revision: WireU64(1),
                            widget_id: None,
                        },
                        input: None,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(exp_cmds.is_empty());
    let (sub_op, sub_task) = host.tasks.pop_front().expect("CommentSub GET");
    let Task::HttpStart {
        url: sub_url,
        headers: sub_headers,
        ..
    } = sub_task
    else {
        panic!("expected CommentSub HttpStart");
    };
    assert!(sub_url.starts_with("https://api.bilibili.com/x/v2/reply/reply?"));
    assert!(sub_url.contains(&format!("root={expand_rpid}")) && sub_url.contains("pn=1"));
    assert!(
        !sub_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
            .unwrap()
            .1
            .contains("buvid3")
    );
    // Duplicate EXPAND click while in flight is rejected cleanly with 0 new HTTP tasks.
    let dup_exp = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::ContentAction {
                    action: ContentAction {
                        invocation_id: Id(202),
                        action_id: actions::EXPAND.into(),
                        target: ContentTarget::Row {
                            mount_id: Id(10),
                            key: expand_key.clone(),
                            revision: WireU64(1),
                            widget_id: None,
                        },
                        input: None,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        dup_exp.as_slice(),
        [HostCommand::ContentResult {
            invocation_id: Id(202),
            outcome: ContentOutcome::Rejected,
            ..
        }]
    ));
    assert!(host.tasks.is_empty());

    let (_s, _) = host.deliver_response(&mut plugin, g, sub_op, 200);
    let (sub_read, _) = host.tasks.pop_front().unwrap();
    let sub_cmds = host.deliver_read_eof(&mut plugin, g, sub_read, &sub_replies_bytes);
    assert!(sub_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(201),
            outcome: ContentOutcome::Confirmed,
            ..
        }
    )));
    assert!(
        sub_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::CollectionChanged { mount_id: Id(10) }))
    );

    let refresh1 = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(10),
                        request_id: Id(103),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key: data_key.clone(),
                        base_revision: WireU64(2),
                        before: false,
                        after: b2.after,
                        reason: CollectionReason::Refresh,
                        anchor: None,
                        byte_budget: 262_144,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let [HostCommand::CollectionBatch { batch: exp_batch }] = refresh1.as_slice() else {
        panic!("expected Refresh batch after expand");
    };
    assert_eq!(exp_batch.revision.0, 3);
    assert!(exp_batch.changes.iter().any(|ch| matches!(
        ch,
        CollectionChange::Replace { row } if row.key == expand_key && row.revision.0 == 2
    )));
    let inserted_subs = exp_batch
        .changes
        .iter()
        .find_map(|ch| match ch {
            CollectionChange::Insert { after, rows }
                if after.as_deref() == Some(expand_key.as_str()) =>
            {
                Some(rows)
            }
            _ => None,
        })
        .expect("expected inserted sub-reply rows");
    assert_host_valid_collection_rows(inserted_subs);
    assert!(
        inserted_subs[0]
            .key
            .starts_with(&format!("s-{expand_rpid}-"))
    );
    assert!(
        inserted_subs
            .last()
            .unwrap()
            .key
            .starts_with(&format!("m-{expand_rpid}-"))
    );

    // 7. Sign in and ContentAction(LIKE) -> POST reply/action with buvid3 + SESSDATA + csrf!
    plugin.session.sessdata = "SESS_E2E".into();
    plugin.session.bili_jct = "CSRF_E2E".into();
    plugin.session.dede_user_id = "42".into();
    plugin.session.uname = Some("测试用户".into());

    let pinned_key = format!("c-{pinned_rpid}");
    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::ContentAction {
                    action: ContentAction {
                        invocation_id: Id(203),
                        action_id: actions::LIKE.into(),
                        target: ContentTarget::Row {
                            mount_id: Id(10),
                            key: pinned_key.clone(),
                            revision: WireU64(1),
                            widget_id: None,
                        },
                        input: None,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (like_op, like_task) = host.tasks.pop_front().expect("CommentLike POST");
    let Task::HttpStart {
        method,
        url: like_url,
        headers: like_headers,
        ..
    } = like_task
    else {
        panic!("expected LIKE HttpStart");
    };
    assert_eq!(method, "POST");
    assert_eq!(like_url, content::REPLY_ACTION_URL);
    let like_cookie = like_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .unwrap()
        .1
        .as_str();
    assert!(
        like_cookie.contains("buvid3=GUEST-BUVID3-E2E")
            && like_cookie.contains("SESSDATA=SESS_E2E")
            && like_cookie.contains("bili_jct=CSRF_E2E")
    );
    let (_s, _) = host.deliver_response(&mut plugin, g, like_op, 200);
    let (like_read, _) = host.tasks.pop_front().unwrap();
    let like_cmds = host.deliver_read_eof(
        &mut plugin,
        g,
        like_read,
        br#"{"code":0,"message":"0","data":null}"#,
    );
    assert!(like_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(203),
            outcome: ContentOutcome::Confirmed,
            ..
        }
    )));
    assert!(
        like_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::CollectionChanged { mount_id: Id(10) }))
    );

    // 8. ContentAction(REPLY) -> sets target + fresh draft_key -> ContentAction(SUBMIT) -> Confirmed!
    let reply_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::ContentAction {
                    action: ContentAction {
                        invocation_id: Id(204),
                        action_id: actions::REPLY.into(),
                        target: ContentTarget::Row {
                            mount_id: Id(10),
                            key: pinned_key.clone(),
                            revision: WireU64(2),
                            widget_id: None,
                        },
                        input: None,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert!(reply_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(204),
            outcome: ContentOutcome::Confirmed,
            ..
        }
    )));
    let reply_panel = find_sidebar(&reply_cmds).expect("reply sidebar");
    assert_eq!(assert_host_valid_sidebar(reply_panel), 1);
    let active_draft = reply_panel.sections[3]
        .widgets
        .iter()
        .find_map(|w| match w {
            Widget::TextArea { draft_key, .. } => Some(draft_key.clone()),
            _ => None,
        })
        .expect("reply TextArea");

    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::ContentAction {
                    action: ContentAction {
                        invocation_id: Id(205),
                        action_id: actions::SUBMIT.into(),
                        target: ContentTarget::Editor {
                            id: content::EDITOR_WIDGET_ID.into(),
                            draft_key: active_draft,
                            modal_id: None,
                        },
                        input: Some(ContentInput {
                            text: "这是一条集成测试回复".into(),
                            revision: WireU64(1),
                            attachments: Vec::new(),
                        }),
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (add_op, add_task) = host.tasks.pop_front().expect("CommentAdd POST");
    assert!(matches!(
        add_task,
        Task::HttpStart { method, url, .. } if method == "POST" && url == content::REPLY_ADD_URL
    ));
    let (_s, _) = host.deliver_response(&mut plugin, g, add_op, 200);
    let (add_read, _) = host.tasks.pop_front().unwrap();
    let add_cmds = host.deliver_read_eof(
        &mut plugin,
        g,
        add_read,
        r#"{"code":0,"data":{"rpid":99990001,"success_toast":"发送成功"}}"#.as_bytes(),
    );
    assert!(add_cmds.iter().any(|c| matches!(
        c,
        HostCommand::ContentResult {
            invocation_id: Id(205),
            outcome: ContentOutcome::Confirmed,
            message: Some(m),
        } if m == "发送成功"
    )));
    assert!(plugin.windows[&Id(1)].content.reply_target.is_none());
    assert!(
        add_cmds
            .iter()
            .any(|c| matches!(c, HostCommand::CollectionChanged { mount_id: Id(10) }))
    );

    // Refresh after like + add -> verifies new sub-reply s-{pinned_rpid}-99990001 is emitted cleanly!
    let refresh2 = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(10),
                        request_id: Id(104),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key,
                        base_revision: WireU64(3),
                        before: false,
                        after: b2.after,
                        reason: CollectionReason::Refresh,
                        anchor: None,
                        byte_budget: 262_144,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let [HostCommand::CollectionBatch { batch: add_batch }] = refresh2.as_slice() else {
        panic!("expected Refresh batch after add");
    };
    let expected_sub_key = format!("s-{pinned_rpid}-99990001");
    assert!(add_batch.changes.iter().any(|ch| matches!(
        ch,
        CollectionChange::Insert { rows, .. } if rows.iter().any(|r| r.key == expected_sub_key)
    )));

    // 9. Command("intro") -> OpenModal with full RichText passing strict host modal validation.
    let intro_modal_cmds = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::Command {
                    id: "intro".into(),
                    snapshot: None,
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let intro_modal = intro_modal_cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::OpenModal { modal } if modal.id == content::INTRO_MODAL_ID => {
                Some(&**modal)
            }
            _ => None,
        })
        .expect("intro modal");
    assert_host_valid_modal(intro_modal);

    // 10. MediaClosed -> idle sidebar (0 collections) + zero leaked handles!
    let closed = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaClosed { generation: g }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert_eq!(assert_host_valid_sidebar(find_sidebar(&closed).unwrap()), 0);
    host.assert_zero_live_handles();
}

#[test]
fn e2e_cheese_type_33_real_fixture_comments_and_cookieless_headers() {
    let cheese_reply_bytes = load_fixture_bytes(
        "reply_cheese_episode.json",
        json!({
            "code": 0,
            "data": {
                "cursor": {
                    "is_begin": true,
                    "is_end": true,
                    "all_count": 843,
                    "pagination_reply": {}
                },
                "top_replies": [fixture_reply_stub(244_150_826_737, "课程助教", "课堂置顶答疑", 3, true)],
                "replies": [fixture_reply_stub(108_041_107_360, "学员甲", "这节课讲得很清楚", 0, false)]
            }
        }),
    );

    let mut plugin = BilibiliPlugin::default();
    plugin.session.buvid3 = "CHEESE-GUEST-BUV".into();
    seed_wbi(&mut plugin);
    let mut host = HandleTrackHost::default();
    let g = Generation::default();

    // Open Cheese ep:20766 with a deliberately distinct aid (999_888_777_666) to prove oid=ep_id!
    plugin.cid_lookup.insert(
        "cheese/cheese:ep:20766".into(),
        CidRecord {
            bvid: String::new(),
            aid: 999_888_777_666,
            cid: 55_555_555,
            ep_id: Some(20_766),
            season_id: Some(556),
            is_cheese: true,
        },
    );
    let opened = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaOpened {
                    generation: g,
                    snapshot: PlaybackSnapshot {
                        media: Some(Id(400)),
                        uri: Some(
                            "iris-plugin://community.bilibili/cheese/cheese%3Aep%3A20766".into(),
                        ),
                        title: Some("课堂第1节".into()),
                        ..Default::default()
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    assert_eq!(assert_host_valid_sidebar(find_sidebar(&opened).unwrap()), 1);
    for (op, _) in std::mem::take(&mut host.tasks) {
        let _ = host.deliver_err(&mut plugin, g, op, "cancelled");
    }

    let subject = CommentSubject::cheese_episode(20_766);
    let data_key = content::comment_data_key(&subject, CommentSort::Hot);
    assert_eq!(data_key, "c33-20766-hot");

    plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::CollectionRead {
                    request: CollectionRead {
                        mount_id: Id(30),
                        request_id: Id(301),
                        id: content::COMMENTS_WIDGET_ID.into(),
                        data_key,
                        base_revision: WireU64(0),
                        before: false,
                        after: false,
                        reason: CollectionReason::Initial,
                        anchor: None,
                        byte_budget: 262_144,
                    },
                }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    let (main_op, main_task) = host.tasks.pop_front().expect("Cheese CommentMain");
    let (_intro_op, intro_task) = host.tasks.pop_front().expect("lazy Cheese Intro");
    assert!(matches!(
        intro_task,
        Task::HttpStart { url, .. } if url.contains("/pugv/view/web/season/v2?ep_id=20766")
    ));
    let Task::HttpStart { url, headers, .. } = main_task else {
        panic!("expected Cheese CommentMain HttpStart");
    };
    assert!(
        url.contains("type=33") && url.contains("oid=20766") && !url.contains("999888777666"),
        "Cheese comments MUST use type=33 & oid=ep_id (never aid): {url}"
    );
    assert_eq!(
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
            .unwrap()
            .1,
        "CURRENT_FNVAL=4048"
    );
    assert_eq!(
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("referer"))
            .unwrap()
            .1,
        "https://www.bilibili.com/cheese/play/ep20766"
    );

    let (_s, _) = host.deliver_response(&mut plugin, g, main_op, 200);
    let (read_op, _) = host.tasks.pop_front().unwrap();
    let cmds = host.deliver_read_eof(&mut plugin, g, read_op, &cheese_reply_bytes);
    let batch = cmds
        .iter()
        .find_map(|c| match c {
            HostCommand::CollectionBatch { batch } => Some(batch),
            _ => None,
        })
        .expect("Cheese CollectionBatch");
    let [CollectionChange::Reset { rows }] = batch.changes.as_slice() else {
        panic!("expected Cheese Reset");
    };
    assert_host_valid_collection_rows(rows);
    assert!(rows.len() >= 2);
    assert!(
        plugin.windows[&Id(1)].content.comments.threads[0]
            .comment
            .pinned
    );
    assert_eq!(plugin.windows[&Id(1)].content.comments.all_count, Some(843));

    // Close media and drain lazy Cheese season fetch -> zero leaked handles.
    let _ = plugin
        .event(
            HostEvent::Window {
                window: Id(1),
                generation: g,
                body: Box::new(HostEvent::MediaClosed { generation: g }),
            },
            &mut host,
            NOW,
        )
        .unwrap();
    host.assert_zero_live_handles();
}
