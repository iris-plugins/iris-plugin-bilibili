//! Fixture-backed unit tests for the 简介 / 评论 content domain (`src/content/**`),
//! plus host validation contract checks matching Iris v0.0.61 (`validation/{text,collection,ui}.rs`).
//! Owned by the `wt-content` worktree; fixtures live under `target/bilibili-work/fixtures/`.

use crate::{
    content::{
        COMMENTS_WIDGET_ID, Comment, CommentKind, CommentPage, CommentPicture, CommentSort,
        CommentSubject, DescSegment, EDITOR_WIDGET_ID, INTRO_MODAL_ID, INTRO_WIDGET_ID, IntroImage,
        IntroPerson, MAX_COMMENT_CHARS, ROW_WIDGET_BUDGET, ReplyTarget, RowKey, ThreadView,
        VideoIntro, actions, add_reply_form, comment_data_key, comment_message_text, comment_row,
        draft_key, editor_widget, guest_hint_row, intro_from_cheese_season, intro_from_pgc_season,
        intro_text, intro_widget, like_reply_form, main_feed_params, main_feed_url,
        map_write_response, more_replies_row, parse_added_reply, parse_main_feed,
        parse_reply_count, parse_sub_replies, parse_view_detail, reply_count_url, sub_replies_url,
        sub_reply_row, validate_comment_text, view_detail_url, write_error_message,
    },
    wbi,
};
use iris_plugin_sdk::api::{
    Widget,
    content::{
        BlockKind, COLLECTION_BATCH_ROWS, CollectionRow, ContentOutcome, TextAction, TextContent,
    },
    is_bidi_control, is_valid_id,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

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

fn assert_host_single_line(s: &str, limit: usize) {
    assert!(s.len() <= limit, "single_line exceeds {limit}: {}", s.len());
    assert!(
        !s.chars().any(|c| c.is_control() || is_bidi_control(c)),
        "disallowed control/bidi char in single_line: {s:?}"
    );
}

fn assert_host_text(s: &str, limit: usize) {
    assert!(s.len() <= limit, "text exceeds {limit}: {}", s.len());
    assert!(
        !s.chars()
            .any(|c| (c.is_control() && c != '\n' && c != '\t') || is_bidi_control(c)),
        "disallowed control/bidi char in text: {s:?}"
    );
}

fn assert_host_http_url(url: &str) {
    assert_host_single_line(url, 4096);
    assert!(
        !url.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\'),
        "disallowed byte in url: {url:?}"
    );
    let (scheme, rest) = url
        .split_once("://")
        .unwrap_or_else(|| panic!("url missing scheme: {url:?}"));
    assert!(
        matches!(scheme, "http" | "https") && !rest.starts_with(['/', '?', '#']),
        "invalid scheme/authority: {url:?}"
    );
    let parsed = url::Url::parse(url).unwrap_or_else(|e| panic!("bad url {url:?}: {e}"));
    assert!(parsed.username().is_empty() && parsed.password().is_none());
    let host_raw = parsed
        .host_str()
        .unwrap_or_else(|| panic!("missing host: {url:?}"))
        .trim_end_matches('.');
    assert!(
        !host_raw.is_empty() && host_raw.len() <= 253,
        "invalid host len: {url:?}"
    );
    if host_raw.parse::<std::net::IpAddr>().is_err() {
        match url::Host::parse(host_raw)
            .unwrap_or_else(|e| panic!("host parse failed for {url:?}: {e}"))
        {
            url::Host::Ipv4(_) | url::Host::Ipv6(_) => {}
            url::Host::Domain(domain) => {
                for label in domain.split('.') {
                    assert!(
                        !label.is_empty()
                            && label.len() <= 63
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
                        "host label rejected by normalize_host in {url:?}: {label:?}"
                    );
                }
            }
        }
    }
    assert_ne!(parsed.port_or_known_default(), Some(0));
}

/// Mirrors Iris v0.0.61 `crates/iris-plugin-host/src/validation/text.rs`.
fn assert_host_valid_rich_text(content: &TextContent) {
    match content {
        TextContent::Plain { text } => {
            assert_host_text(text, 16 * 1024);
            assert!(text.matches('\n').count() < 1024);
        }
        TextContent::Markdown { .. } => panic!("builder should produce Blocks or Plain"),
        TextContent::Blocks { blocks } => {
            assert!(blocks.len() <= 128, "too many blocks: {}", blocks.len());
            let mut spans = 0usize;
            let mut bytes = 0usize;
            let mut lines = blocks.len();
            let mut links = 0usize;
            let mut images = 0usize;
            for block in blocks {
                match block.kind {
                    BlockKind::Heading { level: 1..=6 }
                    | BlockKind::ListItem { depth: 1..=8, .. }
                    | BlockKind::Paragraph
                    | BlockKind::Code
                    | BlockKind::Quote => {}
                    BlockKind::Image => {
                        assert_eq!(block.spans.len(), 1, "Image block must hold exactly 1 span");
                        assert!(
                            block.spans[0].image.is_some(),
                            "Image block span must carry InlineImage"
                        );
                    }
                    other => panic!("invalid block kind: {other:?}"),
                }
                for span in &block.spans {
                    spans += 1;
                    assert!(spans <= 512, "too many spans: {spans}");
                    assert_host_text(&span.text, 16 * 1024);
                    bytes += span.text.len();
                    lines += span.text.matches('\n').count();
                    assert!(lines <= 1024, "too many lines: {lines}");
                    assert!(
                        !(span.style.accent && span.style.muted),
                        "accent+muted rejected by host: {span:?}"
                    );
                    if let Some(img) = &span.image {
                        images += 1;
                        assert!(images <= 32, "too many images: {images}");
                        assert!(!span.text.trim().is_empty(), "empty image alt");
                        assert_host_single_line(&span.text, 512);
                        assert!((8..=640).contains(&img.width), "bad width: {}", img.width);
                        assert!(
                            (8..=480).contains(&img.height),
                            "bad height: {}",
                            img.height
                        );
                        assert_host_http_url(&img.url);
                        bytes += img.url.len();
                    }
                    if let Some(action) = &span.action {
                        links += 1;
                        assert!(links <= 64, "too many action spans: {links}");
                        assert!(!span.text.trim().is_empty(), "empty action span text");
                        match action {
                            TextAction::Link { url } => {
                                assert_host_http_url(url);
                                bytes += url.len();
                            }
                            TextAction::Plugin { action_id } => {
                                assert!(is_valid_id(action_id));
                                bytes += action_id.len();
                            }
                            TextAction::Seek { .. } => {
                                panic!("Seek action forbidden without control_playback");
                            }
                        }
                    }
                    assert!(bytes <= 32 * 1024, "expanded bytes exceeded: {bytes}");
                }
            }
        }
    }
}

/// Mirrors Iris v0.0.61 `crates/iris-plugin-host/src/validation/collection.rs` + `ui.rs`.
fn count_and_validate_row_widgets(
    widgets: &[Widget],
    depth: usize,
    ids: &mut BTreeSet<String>,
) -> usize {
    assert!(depth <= 4, "container depth > 4");
    let mut count = widgets.len();
    for widget in widgets {
        match widget {
            Widget::Label {
                text,
                visible_when: None,
                ..
            } => assert_host_text(text, 4096),
            Widget::Stat { label, value, .. } => {
                assert_host_text(label, 4096);
                assert_host_text(value, 4096);
            }
            Widget::Progress { label, .. } => assert_host_text(label, 4096),
            Widget::RichText {
                id,
                content,
                max_lines,
                expandable,
            } => {
                assert!(is_valid_id(id), "bad widget id: {id:?}");
                assert!(ids.insert(id.clone()), "duplicate row widget id: {id:?}");
                if let Some(n) = max_lines {
                    assert!((1..=512).contains(n));
                } else {
                    assert!(!expandable, "expandable requires max_lines");
                }
                assert_host_valid_rich_text(content);
            }
            Widget::Button {
                label, action_id, ..
            } => {
                assert_host_text(label, 256);
                assert!(is_valid_id(action_id), "bad action_id: {action_id:?}");
            }
            Widget::Image {
                action_id: None, ..
            } => {}
            Widget::Badge {
                text,
                action_id: None,
                ..
            } => assert_host_single_line(text, 128),
            Widget::Divider => {}
            Widget::Row {
                children,
                visible_when: None,
                ..
            }
            | Widget::Column {
                children,
                visible_when: None,
                ..
            }
            | Widget::Card {
                children,
                visible_when: None,
                ..
            } => {
                count += count_and_validate_row_widgets(children, depth + 1, ids);
            }
            other => panic!("widget disallowed in CollectionRow: {other:?}"),
        }
    }
    count
}

fn assert_host_valid_row(row: &CollectionRow) -> usize {
    assert!(is_valid_id(&row.key), "invalid row key: {:?}", row.key);
    assert!(row.revision.0 > 0, "row revision must be > 0");
    assert!(!row.widgets.is_empty(), "row widgets must be non-empty");
    let mut ids = BTreeSet::new();
    let count = count_and_validate_row_widgets(&row.widgets, 0, &mut ids);
    assert!(
        count <= ROW_WIDGET_BUDGET,
        "row {} uses {count} widgets > budget {ROW_WIDGET_BUDGET}",
        row.key
    );
    count
}

fn assert_host_valid_batch(rows: &[CollectionRow]) {
    assert!(rows.len() <= COLLECTION_BATCH_ROWS);
    let total_widgets: usize = rows.iter().map(assert_host_valid_row).sum();
    assert!(
        total_widgets <= 512,
        "batch widget total {total_widgets} exceeds host 512 limit"
    );
}

#[test]
fn comment_subject_maps_bilibili_type_codes() {
    assert_eq!(CommentSubject::ugc(1).kind.type_code(), 1);
    assert_eq!(CommentSubject::pgc_episode(2).kind.type_code(), 1);
    assert_eq!(CommentSubject::cheese_episode(3).kind, CommentKind::Cheese);
    assert_eq!(CommentSubject::cheese_episode(3).kind.type_code(), 33);
    assert_eq!(CommentSort::Hot.mode(), 3);
    assert_eq!(CommentSort::Latest.mode(), 2);
}

#[test]
fn content_action_and_widget_ids_are_valid_host_ids() {
    for id in [
        INTRO_WIDGET_ID,
        COMMENTS_WIDGET_ID,
        EDITOR_WIDGET_ID,
        INTRO_MODAL_ID,
        actions::LIKE,
        actions::REPLY,
        actions::EXPAND,
        actions::COLLAPSE,
        actions::MORE,
        actions::SORT_HOT,
        actions::SORT_NEW,
        actions::CANCEL_REPLY,
        actions::SUBMIT,
    ] {
        assert!(is_valid_id(id), "{id}");
    }
}

#[test]
fn keys_urls_and_forms_match_live_bilibili_protocol() {
    let ugc = CommentSubject::ugc(117_841_890_117_211);
    let cheese = CommentSubject::cheese_episode(20_766);

    let k_hot = comment_data_key(&ugc, CommentSort::Hot);
    let k_new = comment_data_key(&ugc, CommentSort::Latest);
    let k_cheese = comment_data_key(&cheese, CommentSort::Hot);
    assert!(is_valid_id(&k_hot) && is_valid_id(&k_new) && is_valid_id(&k_cheese));
    assert_ne!(k_hot, k_new);
    assert_ne!(k_hot, k_cheese);

    let target = ReplyTarget {
        root: 328_088_558_640,
        parent: 328_088_558_640,
        name: "Lucky鱼乐".into(),
    };
    let d1 = draft_key(1, 10, &ugc, None);
    let d2 = draft_key(1, 10, &ugc, Some(&target));
    let d3 = draft_key(1, 11, &ugc, None);
    for d in [&d1, &d2, &d3] {
        assert!(is_valid_id(d), "bad draft_key: {d}");
    }
    assert_ne!(d1, d2);
    assert_ne!(d1, d3);

    assert_eq!(
        view_detail_url("BV1PmS4zfESM"),
        "https://api.bilibili.com/x/web-interface/view/detail?bvid=BV1PmS4zfESM"
    );

    let params_p1 = main_feed_params(&ugc, CommentSort::Hot, None);
    assert!(params_p1.contains(&("oid", "117841890117211".into())));
    assert!(params_p1.contains(&("type", "1".into())));
    assert!(params_p1.contains(&("mode", "3".into())));
    assert!(params_p1.contains(&("pagination_str", r#"{"offset":""}"#.into())));
    assert!(params_p1.contains(&("plat", "1".into())));
    assert!(params_p1.contains(&("web_location", "1315875".into())));

    let params_p2 = main_feed_params(&cheese, CommentSort::Latest, Some("CAEiAggC"));
    assert!(params_p2.contains(&("type", "33".into())));
    assert!(params_p2.contains(&("mode", "2".into())));
    assert!(params_p2.contains(&("pagination_str", r#"{"offset":"CAEiAggC"}"#.into())));

    let signed = wbi::sign_wbi_query(
        &params_p1,
        "0123456789abcdef0123456789abcdef",
        1_700_000_000,
    );
    let url = main_feed_url(&signed);
    assert!(url.starts_with("https://api.bilibili.com/x/v2/reply/wbi/main?"));
    assert!(url.contains("w_rid=") && url.contains("wts=1700000000"));

    assert_eq!(
        sub_replies_url(&cheese, 244_150_826_737, 2),
        "https://api.bilibili.com/x/v2/reply/reply?oid=20766&type=33&root=244150826737&ps=10&pn=2"
    );
    assert_eq!(
        sub_replies_url(&ugc, 10, 0),
        "https://api.bilibili.com/x/v2/reply/reply?oid=117841890117211&type=1&root=10&ps=10&pn=1"
    );
    assert_eq!(
        reply_count_url(&cheese),
        "https://api.bilibili.com/x/v2/reply/count?oid=20766&type=33"
    );

    let top_form = add_reply_form(&ugc, "你好 B站", None, "csrf_tok");
    assert!(top_form.contains("oid=117841890117211"));
    assert!(top_form.contains("type=1"));
    assert!(!top_form.contains("root="));
    assert!(!top_form.contains("parent="));
    assert!(top_form.contains("plat=1"));
    assert!(top_form.contains("csrf=csrf_tok"));

    let reply_form = add_reply_form(
        &cheese,
        "回复一下",
        Some(&ReplyTarget {
            root: 100,
            parent: 200,
            name: "u".into(),
        }),
        "csrf_tok",
    );
    assert!(reply_form.contains("type=33"));
    assert!(reply_form.contains("root=100"));
    assert!(reply_form.contains("parent=200"));

    assert_eq!(
        like_reply_form(&ugc, 999, true, "c1"),
        "oid=117841890117211&type=1&rpid=999&action=1&csrf=c1"
    );
    assert_eq!(
        like_reply_form(&cheese, 888, false, "c1"),
        "oid=20766&type=33&rpid=888&action=0&csrf=c1"
    );
}

#[test]
fn parse_view_detail_fixture_and_plain_view_fallback() {
    let fixture = load_fixture_or(
        "view_detail_sample.json",
        json!({
            "code": 0,
            "data": {
                "View": {
                    "bvid": "BV1PmS4zfESM",
                    "aid": 117841890117211_u64,
                    "title": "鸣人，师傅回来晚了……【可灵AI动画百万挑战赛】",
                    "pubdate": 1798124659,
                    "desc": "一个6年前就在脑子里的想法终于通过AI做出来了",
                    "desc_v2": [{"raw_text": "一个6年前就在脑子里的想法终于通过AI做出来了", "type": 1, "biz_id": 0}],
                    "owner": {"mid": 2075871844, "name": "Lucky鱼乐"},
                    "stat": {"view": 628968, "danmaku": 1708, "reply": 1110, "favorite": 9368, "coin": 5282, "share": 3360, "like": 36434},
                    "argue_info": {"argue_msg": "含AI生成内容"},
                    "honor_reply": {"honor": [{"desc": "热门收录"}]}
                },
                "Tags": [
                    {"tag_id": 0, "tag_name": "发现《町へ上陸 (登陆小镇)》", "tag_type": "bgm"},
                    {"tag_id": 1353747, "tag_name": "来可灵开番了", "tag_type": "topic"},
                    {"tag_id": 3939, "tag_name": "火影忍者", "tag_type": "old_channel"}
                ]
            }
        }),
    );

    let intro = parse_view_detail(&fixture).expect("parse view_detail_sample");
    assert!(intro.title.contains("鸣人"));
    assert_eq!(
        intro.owner.as_ref().map(|o| o.name.as_str()),
        Some("Lucky鱼乐")
    );
    assert_eq!(intro.owner.as_ref().map(|o| o.mid), Some(2_075_871_844));
    assert!(
        intro
            .stats
            .iter()
            .any(|(k, v)| k == "播放" && v.contains("万"))
    );
    assert!(intro.tags.iter().any(|t| t == "火影忍者"));
    assert!(intro.notes.iter().any(|n| n == "热门收录"));
    assert!(intro.notes.iter().any(|n| n == "含AI生成内容"));
    assert!(intro.pubdate.is_some());

    let content = intro_text(&intro);
    assert_host_valid_rich_text(&content);
    let rendered_text: String = content.spans().map(|s| s.text.as_str()).collect();
    assert!(rendered_text.contains("Lucky鱼乐"));
    assert!(rendered_text.contains("#火影忍者"));
    assert!(rendered_text.contains("含AI生成内容"));

    // Cached plain `/x/web-interface/view` payload (no `data.View` wrapper, per #73).
    let plain_view = load_fixture_or(
        "ugc_view_season_BV1be41127ft.json",
        json!({
            "code": 0,
            "data": {
                "bvid": "BV1be41127ft",
                "aid": 238588630,
                "title": "零下26度的新疆，跟着影视飓风去拍样片！",
                "tname": "数码",
                "pubdate": 1700000000,
                "desc": "新疆拍样片",
                "owner": {"mid": 946974, "name": "影视飓风"},
                "stat": {"view": 2000000, "like": 120000}
            }
        }),
    );
    let cached_intro = parse_view_detail(&plain_view).expect("parse plain /view fallback");
    assert!(cached_intro.title.contains("影视飓风"));
    assert_eq!(
        cached_intro.owner.as_ref().map(|o| o.name.as_str()),
        Some("影视飓风")
    );
    assert_host_valid_rich_text(&intro_text(&cached_intro));
}

#[test]
fn parse_view_detail_handles_desc_v2_mentions_rich_links_and_staff() {
    let json = json!({
        "code": 0,
        "data": {
            "View": {
                "title": "合作企划",
                "copyright": 1,
                "rights": {"no_reprint": 1},
                "owner": {"mid": 946974, "name": "影视飓风"},
                "staff": [
                    {"mid": 946974, "title": "UP主", "name": "影视飓风"},
                    {"mid": 3816626, "title": "参演", "name": "Linksphotograph"}
                ],
                "desc_v2": [
                    {
                        "raw_text": "感谢合作 https://www.bilibili.com/toy/potatoepic 空降 01:23 感谢 ",
                        "type": 1,
                        "biz_id": 0,
                        "rich_link": {
                            "https://www.bilibili.com/toy/potatoepic": {"title": "土豆史诗"}
                        }
                    },
                    {"raw_text": "-幻梦星璇-", "type": 2, "biz_id": 526060723}
                ]
            },
            "Tags": []
        }
    });
    let intro = parse_view_detail(&json).unwrap();
    assert_eq!(intro.staff.len(), 2);
    assert!(intro.desc.iter().any(|s| matches!(
        s,
        DescSegment::Mention { name, mid } if name == "-幻梦星璇-" && *mid == 526_060_723
    )));
    assert!(intro.desc.iter().any(|s| matches!(
        s,
        DescSegment::Link { text, url } if text == "土豆史诗" && url == "https://www.bilibili.com/toy/potatoepic"
    )));
    assert!(intro.notes.iter().any(|n| n.contains("禁止转载")));

    let rendered = intro_text(&intro);
    assert_host_valid_rich_text(&rendered);
    assert!(
        rendered
            .spans()
            .any(|s| s.text == "@-幻梦星璇-" && s.style.accent && s.action.is_none())
    );
    assert!(
        rendered
            .spans()
            .any(|s| s.text == "01:23" && s.style.accent && s.action.is_none())
    );
    assert!(rendered.spans().any(|s| {
        s.text == "土豆史诗"
            && matches!(&s.action, Some(TextAction::Link { url }) if url == "https://www.bilibili.com/toy/potatoepic")
    }));
}

#[test]
fn intro_from_pgc_season_fixture() {
    let fixture = load_fixture_or(
        "pgc_season_ss43164.json",
        json!({
            "code": 0,
            "result": {
                "season_title": "孤独摇滚！",
                "evaluate": "绰号“小孤独”的后藤独，是一个喜爱吉他的孤独少女。",
                "rating": {"score": 9.9, "count": 135342},
                "stat": {"views": 225544814, "favorites": 4977810, "danmakus": 1043166, "likes": 4591360, "coins": 1949126, "reply": 79973},
                "publish": {"pub_time_show": "2022年10月30日00:30", "is_finish": 1},
                "new_ep": {"desc": "已完结, 全12话"},
                "actors": "后藤独：青山吉能\n伊地知虹夏：铃代纱弓",
                "staff": "原作：滨路晶\n导演：斋藤圭一郎",
                "styles": ["漫画改", "音乐", "日常"],
                "episodes": [{"id": 693247, "aid": 944573356, "show_title": "第1话 孤独的转机", "pub_time": 1667061000}]
            }
        }),
    );

    let intro = intro_from_pgc_season(&fixture, Some(693_247)).expect("parse pgc season");
    assert_eq!(intro.title, "孤独摇滚！");
    assert_eq!(intro.subtitle.as_deref(), Some("第1话 孤独的转机"));
    assert_eq!(intro.tags, vec!["漫画改", "音乐", "日常"]);
    assert!(intro.notes.iter().any(|n| n.contains("9.9")));
    assert!(
        intro
            .notes
            .iter()
            .any(|n| n.starts_with("声优：") && n.contains("青山吉能"))
    );
    assert!(
        intro
            .notes
            .iter()
            .any(|n| n.starts_with("制作：") && n.contains("斋藤圭一郎"))
    );
    assert!(intro.pubdate.is_some());
    assert_host_valid_rich_text(&intro_text(&intro));
}

#[test]
fn intro_from_cheese_season_fixtures_clamp_brief_images() {
    let ss556 = load_fixture_or(
        "cheese_season_v2_ss556_catalogue.json",
        json!({
            "code": 0,
            "data": {
                "title": "【限时5折】法语0-B2高级班",
                "subtitle": "系统学法语，零基础直达B2高级！\n",
                "up_info": {"mid": 497519697, "uname": "法语Tina老师", "brief": "法语DALF-C2最高级", "follower": 34666},
                "cooperators": [{"mid": 498079623, "nick_name": "水木外语", "role": "机构"}],
                "stat": {"play": 5701387, "play_desc": "570.1万播放", "fav": 60281, "share": 2867},
                "release_info": "已完结 | 共602课时",
                "expiry_info_content": "长期有效",
                "faq": {"content": "Q：课程更新？\nA：长期有效"},
                "purchase_note": {"content": "1. 付费内容<br/>2. 不支持退款"},
                "brief": {"content": "", "img": [{"aspect_ratio": 0.4109375, "url": "http://i0.hdslb.com/bfs/album/e3c37bf2dbfc0b22d171c5ac1f2c7ce2497519697.jpg"}]},
                "sections": [{"episodes": [{"id": 20766, "aid": 640041584, "title": "【先导片】一起学法语吧！", "release_date": 1648436323}]}]
            }
        }),
    );

    let intro = intro_from_cheese_season(&ss556, Some(20_766)).expect("parse cheese ss556");
    assert!(intro.title.contains("法语"));
    assert_eq!(
        intro.owner.as_ref().map(|o| o.name.as_str()),
        Some("法语Tina老师")
    );
    assert_eq!(intro.images.len(), 1);
    assert!(intro.images[0].url.starts_with("https://"));
    assert!((8..=640).contains(&intro.images[0].width));
    assert!((8..=480).contains(&intro.images[0].height));
    assert!(intro.notes.iter().any(|n| n.contains("共602课时")));
    assert!(intro.notes.iter().any(|n| n.contains("购买须知")));
    assert!(intro.notes.iter().any(|n| n.contains("常见问题")));

    let rendered = intro_text(&intro);
    assert_host_valid_rich_text(&rendered);
    // Both owner (法语Tina老师) and cooperator (水木外语) must appear in rendered intro.
    let all_text: String = rendered.spans().map(|s| s.text.as_str()).collect();
    assert!(all_text.contains("法语Tina老师"));
    assert!(all_text.contains("水木外语"));
    assert!(rendered.spans().any(|s| s.image.is_some()));

    let ss367 = load_fixture_or(
        "cheese_season_v2_ss367705865.json",
        json!({
            "code": 0,
            "data": {
                "title": "【上新5折】氛围感人像实战指南：从入门到出片",
                "subtitle": "氛围感人像怎么拍？",
                "up_info": {"mid": 503847525, "uname": "肆周飞行", "brief": "人像摄影师", "follower": 143945},
                "stat": {"play": 36061, "play_desc": "3.6万播放", "fav": 955, "share": 31},
                "release_info": "已完结 | 共15课时",
                "sell_points": [{"tag_title": "零基础友好", "tag_detail": "从零基础到进阶"}],
                "brief": {"content": "", "img": [{"aspect_ratio": 2.065625, "url": "http://i0.hdslb.com/bfs/album/1219beef3da296675378aeaa19d42e39503847525.jpg"}]},
                "sections": [{"episodes": [{"id": 2831410, "aid": 117126845171772_u64, "title": "先导课", "release_date": 1787295624}]}]
            }
        }),
    );
    let intro2 = intro_from_cheese_season(&ss367, Some(2_831_410)).expect("parse cheese ss367");
    assert!(intro2.tags.iter().any(|t| t == "零基础友好"));
    assert_host_valid_rich_text(&intro_text(&intro2));
}

#[test]
fn parse_main_feed_hot_page2_and_cheese_fixtures_and_build_valid_rows() {
    let hot_json = load_fixture_or(
        "reply_wbi_main_hot.json",
        json!({
            "code": 0,
            "data": {
                "cursor": {"is_end": false, "all_count": 1110, "pagination_reply": {"next_offset": "CAEiAggC"}},
                "top_replies": [{
                    "rpid": 328088558640_u64, "mid": 2075871844, "like": 250, "rcount": 6,
                    "member": {"uname": "Lucky鱼乐", "level_info": {"current_level": 6}},
                    "content": {"message": "置顶说明[doge]"},
                    "reply_control": {"is_up_top": true, "time_desc": "4小时前发布"},
                    "up_action": {"like": false, "reply": true}
                }],
                "replies": [
                    {
                        "rpid": 328023866272_u64, "mid": 1001, "like": 100, "rcount": 7,
                        "member": {"uname": "浅笑开心就好", "level_info": {"current_level": 5}},
                        "content": {"message": "太棒了"},
                        "reply_control": {"time_desc": "22小时前发布"},
                        "up_action": {"like": true, "reply": true}
                    },
                    {
                        "rpid": 328034941360_u64, "mid": 1002, "like": 10, "rcount": 7,
                        "member": {"uname": "带图用户", "level_info": {"current_level": 4}},
                        "content": {
                            "message": "看图",
                            "pictures": [{"img_src": "http://i0.hdslb.com/bfs/new_dyn/abc.jpg", "img_width": 792, "img_height": 876}]
                        },
                        "reply_control": {"time_desc": "5小时前发布"},
                        "up_action": {"like": false, "reply": false}
                    }
                ],
                "control": {"input_disable": false, "root_input_text": "评论千万条"}
            }
        }),
    );

    let p1 = parse_main_feed(&hot_json).expect("parse hot p1");
    assert_eq!(p1.pinned.len(), 1);
    assert!(p1.pinned[0].pinned);
    assert_eq!(p1.pinned[0].rpid, 328_088_558_640);
    assert!(!p1.comments.iter().any(|c| c.rpid == p1.pinned[0].rpid));
    assert_eq!(p1.next_offset.as_deref(), Some("CAEiAggC"));
    assert!(!p1.is_end);
    assert_eq!(p1.all_count, Some(1110));
    assert!(p1.comments.iter().any(|c| c.up_liked && c.up_replied));
    let pic_comment = p1
        .comments
        .iter()
        .find(|c| !c.pictures.is_empty())
        .expect("fixture has picture comment");
    assert!(pic_comment.pictures[0].url.starts_with("https://"));

    // Build a full batch of rows (pinned + comments + guest hint) and validate against host rules.
    let mut rows = Vec::new();
    for c in p1.pinned.iter().chain(&p1.comments) {
        rows.push(comment_row(
            c,
            1,
            ThreadView {
                expanded: false,
                can_write: true,
            },
        ));
    }
    rows.push(guest_hint_row());
    assert_host_valid_batch(&rows);

    let p2_json = load_fixture_or(
        "reply_wbi_main_page2.json",
        json!({
            "code": 0,
            "data": {
                "cursor": {"is_end": false, "all_count": 1110, "pagination_reply": {"next_offset": "CAEiAggD"}},
                "top_replies": [],
                "replies": [{
                    "rpid": 324195058193_u64, "mid": 2001, "like": 5, "rcount": 0,
                    "member": {"uname": "二页用户", "level_info": {"current_level": 6}},
                    "content": {"message": "第二页"},
                    "reply_control": {"time_desc": "1天前发布"},
                    "up_action": {"like": false, "reply": false}
                }]
            }
        }),
    );
    let p2 = parse_main_feed(&p2_json).expect("parse hot p2");
    assert!(p2.pinned.is_empty());
    assert_eq!(p2.next_offset.as_deref(), Some("CAEiAggD"));
    assert!(!p2.is_end);
    assert!(!p2.comments.is_empty());

    let cheese_json = load_fixture_or(
        "reply_cheese_episode.json",
        json!({
            "code": 0,
            "data": {
                "cursor": {"is_end": false, "all_count": 843, "pagination_reply": {"next_offset": "CAEiAggC"}},
                "top_replies": [{
                    "rpid": 244150826737_u64, "mid": 497519697, "like": 99, "rcount": 10,
                    "member": {"uname": "法语Tina老师", "level_info": {"current_level": 6}},
                    "content": {"message": "欢迎大家学法语"},
                    "reply_control": {"is_up_top": true, "time_desc": "2024-01-01"},
                    "up_action": {"like": false, "reply": false}
                }],
                "replies": [{
                    "rpid": 108041107360_u64, "mid": 3001, "like": 30, "rcount": 112,
                    "member": {"uname": "fennyma", "level_info": {"current_level": 5}},
                    "content": {"message": "老师讲得很好"},
                    "reply_control": {"time_desc": "2023-05-01"},
                    "up_action": {"like": false, "reply": true}
                }]
            }
        }),
    );
    let pc = parse_main_feed(&cheese_json).expect("parse cheese comments");
    assert_eq!(pc.all_count, Some(843));
    assert_eq!(pc.pinned.len(), 1);
    assert_eq!(pc.pinned[0].rpid, 244_150_826_737);
    let cheese_rows: Vec<_> = pc
        .pinned
        .iter()
        .chain(&pc.comments)
        .map(|c| {
            comment_row(
                c,
                1,
                ThreadView {
                    expanded: false,
                    can_write: false,
                },
            )
        })
        .collect();
    assert_host_valid_batch(&cheese_rows);
}

#[test]
fn parse_main_feed_handles_empty_section_and_top_upper_fallback() {
    let empty = json!({
        "code": 0,
        "data": {
            "cursor": {"is_end": true, "pagination_reply": {}},
            "replies": [],
            "top_replies": [],
            "control": {"input_disable": true}
        }
    });
    let page: CommentPage = parse_main_feed(&empty).unwrap();
    assert!(page.is_end);
    assert_eq!(page.next_offset, None);
    assert_eq!(page.all_count, None);
    assert!(page.input_disabled);

    let upper_only = json!({
        "code": 0,
        "data": {
            "cursor": {"is_end": true, "pagination_reply": {}},
            "top": {"upper": {"rpid": 77, "mid": 1, "member": {"uname": "UP"}, "content": {"message": "top"}}},
            "top_replies": [],
            "replies": [{"rpid": 77, "mid": 1, "member": {"uname": "UP"}, "content": {"message": "top"}}]
        }
    });
    let page2 = parse_main_feed(&upper_only).unwrap();
    assert_eq!(page2.pinned.len(), 1);
    assert!(page2.pinned[0].pinned);
    assert!(
        page2.comments.is_empty(),
        "pinned must be deduped from comments"
    );

    // Intra-page duplicate rpids must be deduplicated (keep first) in pinned, comments, and sub-replies.
    let dup_main = json!({
        "code": 0,
        "data": {
            "cursor": {"is_end": true, "pagination_reply": {}},
            "top_replies": [
                {"rpid": 10, "mid": 1, "member": {"uname": "first-pin"}, "content": {"message": "p1"}},
                {"rpid": 10, "mid": 1, "member": {"uname": "dup-pin"}, "content": {"message": "p2"}}
            ],
            "replies": [
                {"rpid": 20, "mid": 2, "member": {"uname": "first-c"}, "content": {"message": "c1"}},
                {"rpid": 20, "mid": 2, "member": {"uname": "dup-c"}, "content": {"message": "c2"}},
                {"rpid": 21, "mid": 3, "member": {"uname": "second-c"}, "content": {"message": "c3"}}
            ]
        }
    });
    let deduped = parse_main_feed(&dup_main).unwrap();
    assert_eq!(deduped.pinned.len(), 1);
    assert_eq!(deduped.pinned[0].author, "first-pin");
    assert_eq!(deduped.comments.len(), 2);
    assert_eq!(deduped.comments[0].author, "first-c");
    assert_eq!(deduped.comments[1].rpid, 21);

    let dup_sub = json!({
        "code": 0,
        "data": {
            "page": {"num": 1, "size": 10, "count": 2},
            "replies": [
                {"rpid": 30, "root": 20, "parent": 20, "mid": 4, "member": {"uname": "sub-1"}, "content": {"message": "s1"}},
                {"rpid": 30, "root": 20, "parent": 20, "mid": 4, "member": {"uname": "sub-dup"}, "content": {"message": "s2"}}
            ]
        }
    });
    let sub_deduped = parse_sub_replies(&dup_sub).unwrap();
    assert_eq!(sub_deduped.replies.len(), 1);
    assert_eq!(sub_deduped.replies[0].author, "sub-1");
}

#[test]
fn parse_sub_replies_fixture_highlights_reply_mentions_and_keeps_emotes() {
    let sub_json = load_fixture_or(
        "reply_sub_replies.json",
        json!({
            "code": 0,
            "data": {
                "page": {"num": 2, "size": 10, "count": 2349},
                "root": {"rpid": 3760801399_u64, "mid": 1, "member": {"uname": "root"}, "content": {"message": "root"}},
                "replies": [
                    {
                        "rpid": 4066363586_u64, "root": 3760801399_u64, "parent": 4065967309_u64,
                        "mid": 2, "like": 3,
                        "member": {"uname": "用户A", "level_info": {"current_level": 5}},
                        "content": {"message": "回复 @惠惠Megumin_ :相 对 论", "members": [{"mid": "9", "uname": "-Megumin_"}]},
                        "reply_control": {"time_desc": "2020-12-01"}
                    },
                    {
                        "rpid": 4070566836_u64, "root": 3760801399_u64, "parent": 4031021966_u64,
                        "mid": 3, "like": 1,
                        "member": {"uname": "用户B", "level_info": {"current_level": 6}},
                        "content": {"message": "回复 @-韵- :@-韵-我好这口[妙啊]", "members": [{"mid": "10", "uname": "-祝瑜-"}]},
                        "reply_control": {"time_desc": "2020-12-02"}
                    }
                ]
            }
        }),
    );

    let sub = parse_sub_replies(&sub_json).expect("parse sub replies");
    assert_eq!(sub.page, 2);
    assert_eq!(sub.size, 10);
    assert_eq!(sub.count, 2349);
    assert_eq!(sub.remaining(), 2329);
    let root_id = sub.root.as_ref().expect("root comment").rpid;
    assert_eq!(root_id, 3_760_801_399);

    let first_text = comment_message_text(&sub.replies[0]);
    assert_host_valid_rich_text(&first_text);
    assert!(
        first_text
            .spans()
            .any(|s| s.text == "@惠惠Megumin_" && s.style.accent),
        "renamed @mention in 回复 @xxx : should render as accent span"
    );
    let second_text = comment_message_text(&sub.replies[1]);
    assert_host_valid_rich_text(&second_text);
    let joined: String = second_text.spans().map(|s| s.text.as_str()).collect();
    assert!(joined.contains("[妙啊]"), "emote must stay verbatim text");

    let mut rows: Vec<CollectionRow> = sub
        .replies
        .iter()
        .map(|r| sub_reply_row(root_id, r, 1, true))
        .collect();
    rows.push(more_replies_row(root_id, sub.page + 1, sub.remaining()));
    assert_host_valid_batch(&rows);
}

#[test]
fn parse_reply_count_and_errors() {
    assert_eq!(
        parse_reply_count(&json!({"code": 0, "data": {"count": 244253}})).unwrap(),
        244_253
    );
    assert!(parse_reply_count(&json!({"code": -404, "message": "啥都木有"})).is_err());
    assert!(parse_main_feed(&json!({"code": -352, "message": "-352"})).is_err());
}

#[test]
fn row_key_roundtrip_and_invalid_rejections() {
    let cases = [
        RowKey::Comment { rpid: 1 },
        RowKey::Comment { rpid: u64::MAX },
        RowKey::SubReply {
            root: u64::MAX,
            rpid: u64::MAX,
        },
        RowKey::MoreReplies {
            root: 117_841_890_117_211,
            next_page: u32::MAX,
        },
        RowKey::GuestHint,
    ];
    for case in cases {
        let encoded = case.encode();
        assert!(is_valid_id(&encoded), "invalid encoded RowKey: {encoded}");
        assert_eq!(RowKey::parse(&encoded), Some(case));
    }
    for bad in [
        "", "c-", "c-abc", "c-+1", "s-1", "s-1-a", "m-1-0x2", "other",
    ] {
        assert_eq!(RowKey::parse(bad), None, "should reject {bad:?}");
    }
}

#[test]
fn editor_widget_and_intro_widget_contracts() {
    let Widget::RichText {
        id,
        expandable,
        max_lines,
        content,
    } = intro_widget(INTRO_WIDGET_ID, &VideoIntro::default(), Some(8))
    else {
        panic!("intro must be a RichText");
    };
    assert_eq!(id, INTRO_WIDGET_ID);
    assert_eq!(max_lines, Some(8));
    assert!(expandable);
    assert_host_valid_rich_text(&content);

    let Widget::RichText {
        expandable: modal_exp,
        max_lines: modal_max,
        ..
    } = intro_widget(INTRO_WIDGET_ID, &VideoIntro::default(), None)
    else {
        panic!();
    };
    assert_eq!(modal_max, None);
    assert!(!modal_exp);

    // Out-of-range max_lines clamps to host's 1..=512 range.
    let Widget::RichText {
        max_lines: clamped_lo,
        expandable: exp_lo,
        ..
    } = intro_widget(INTRO_WIDGET_ID, &VideoIntro::default(), Some(0))
    else {
        panic!();
    };
    assert_eq!(clamped_lo, Some(1));
    assert!(exp_lo);
    let Widget::RichText {
        max_lines: clamped_hi,
        ..
    } = intro_widget(INTRO_WIDGET_ID, &VideoIntro::default(), Some(999))
    else {
        panic!();
    };
    assert_eq!(clamped_hi, Some(512));

    let Widget::TextArea {
        id,
        draft_key: dk,
        placeholder,
        submit_action,
        max_chars,
        ..
    } = editor_widget("d0123456789abcdef", None)
    else {
        panic!("editor must be a TextArea");
    };
    assert_eq!(id, EDITOR_WIDGET_ID);
    assert_eq!(dk, "d0123456789abcdef");
    assert_eq!(submit_action, actions::SUBMIT);
    assert_eq!(max_chars, MAX_COMMENT_CHARS);
    assert!(placeholder.contains("发表评论"));

    let Widget::TextArea {
        placeholder: p2, ..
    } = editor_widget(
        "d0123456789abcdef",
        Some(&ReplyTarget {
            root: 1,
            parent: 1,
            name: "测试\u{202E}UP".into(),
        }),
    )
    else {
        panic!();
    };
    assert_host_single_line(&p2, 256);
    assert!(p2.contains("回复 @测试UP"));
}

#[test]
fn hostile_inputs_stay_within_host_richtext_and_row_limits() {
    let mut pictures = Vec::new();
    for i in 0..50 {
        pictures.push(CommentPicture {
            url: if i % 2 == 0 {
                format!("https://i0.hdslb.com/bfs/new_dyn/img{i}.jpg")
            } else {
                "javascript:alert(1)".into()
            },
            width: if i == 0 { 0 } else { 9999 },
            height: if i == 0 { 0 } else { 1 },
        });
    }
    let overlong_label = "a".repeat(64);
    let mut big_msg = format!(
        "非法域名 https://foo_bar.com/x https://a..b.com/x https://-bad.com/x https://foo-.bar/x https://a+b.com/x https://./x https://{overlong_label}.com/x 合法IP https://1.2.3.4/ok\n"
    );
    for i in 0..80 {
        big_msg.push_str(&format!(
            "空降 01:23 https://example.com/p{i} http://user:pass@bad.example/x @用户{i} \u{202E}\x07\r\n"
        ));
    }
    big_msg.push_str(&"测".repeat(10_000));

    let hostile_comment = Comment {
        rpid: 123_456,
        author: "恶意\u{202E}\x00名".into(),
        level: 6,
        time_desc: "1分钟前".into(),
        like: 99_999,
        liked: true,
        reply_count: 42,
        message: big_msg,
        members: vec![("用户0".into(), 1)],
        pictures,
        pinned: true,
        up_liked: true,
        up_replied: true,
        ..Default::default()
    };

    // Even directly constructed (unparsed) hostile structs must pass host validation.
    let direct_row = comment_row(
        &hostile_comment,
        0,
        ThreadView {
            expanded: false,
            can_write: true,
        },
    );
    assert_eq!(direct_row.revision.0, 1);
    assert_host_valid_row(&direct_row);

    // Parsed hostile JSON path too.
    let parsed_hostile = parse_main_feed(&json!({
        "code": 0,
        "data": {
            "cursor": {"is_end": true, "pagination_reply": {}},
            "replies": [{
                "rpid": 123456,
                "mid": 9,
                "like": 99999,
                "rcount": 42,
                "member": {"uname": "恶意\u{202E}\x00名", "level_info": {"current_level": 6}},
                "content": {
                    "message": hostile_comment.message,
                    "pictures": (0..50).map(|i| json!({
                        "img_src": format!("http://i0.hdslb.com/bfs/p{i}.jpg"),
                        "img_width": 9999,
                        "img_height": 1
                    })).collect::<Vec<_>>()
                },
                "reply_control": {"is_up_top": true, "time_desc": "1分钟\n前\u{202E}"},
                "up_action": {"like": true, "reply": true}
            }]
        }
    }))
    .unwrap();
    let c = &parsed_hostile.comments[0];
    let row = comment_row(
        c,
        0, // must clamp to >= 1
        ThreadView {
            expanded: true,
            can_write: true,
        },
    );
    assert_eq!(row.revision.0, 1);
    assert_host_valid_row(&row);
    let msg_doc = comment_message_text(&hostile_comment);
    assert_host_valid_rich_text(&msg_doc);
    // None of the normalize_host-invalid domains may become TextAction::Link, while valid IP may.
    for span in msg_doc.spans() {
        if let Some(TextAction::Link { url }) = &span.action {
            for bad in [
                "foo_bar.com",
                "a..b.com",
                "-bad.com",
                "foo-.bar",
                "a+b.com",
                "https://./",
                &overlong_label,
            ] {
                assert!(
                    !url.contains(bad),
                    "host-invalid url leaked into Link: {url}"
                );
            }
        }
    }
    assert!(msg_doc.spans().any(|s| matches!(
        &s.action,
        Some(TextAction::Link { url }) if url == "https://1.2.3.4/ok"
    )));
    assert!(
        msg_doc
            .spans()
            .any(|s| s.text == "01:23" && s.style.accent && s.action.is_none()),
        "timestamps must render as accent text without Seek"
    );

    // Hostile VideoIntro with 40 images, normalize_host-invalid links, and huge text.
    let hostile_intro = VideoIntro {
        title: "标题\u{202E}".into(),
        owner: Some(IntroPerson {
            mid: 1,
            name: "UP".into(),
            role: String::new(),
        }),
        desc: vec![
            DescSegment::Text("a".repeat(20_000)),
            DescSegment::Link {
                text: "bad".into(),
                url: "file:///etc/passwd".into(),
            },
            DescSegment::Link {
                text: "bad_underscore".into(),
                url: "https://foo_bar.com/path".into(),
            },
            DescSegment::Link {
                text: "bad_dash".into(),
                url: "https://-bad.com/path".into(),
            },
        ],
        images: (0..40)
            .map(|i| IntroImage {
                url: format!("https://i0.hdslb.com/bfs/b{i}.jpg"),
                width: 4000,
                height: 2,
            })
            .collect(),
        ..Default::default()
    };
    assert_host_valid_rich_text(&intro_text(&hostile_intro));
}

#[test]
fn write_response_mapping_and_text_validation() {
    // Transport / malformed -> Unknown
    let u1 = map_write_response(None, None);
    assert_eq!(u1.outcome, ContentOutcome::Unknown);
    assert_host_single_line(u1.message.as_deref().unwrap(), 512);

    let u2 = map_write_response(None, Some(502));
    assert_eq!(u2.outcome, ContentOutcome::Unknown);
    assert!(u2.message.as_deref().unwrap().contains("502"));

    let u3 = map_write_response(Some(&json!({"not_code": true})), Some(200));
    assert_eq!(u3.outcome, ContentOutcome::Unknown);

    // Confirmed (defensive shapes for unverified live success)
    let ok1 = map_write_response(
        Some(&json!({
            "code": 0,
            "data": {
                "rpid": 999888777_u64,
                "success_toast": "发送成功",
                "reply": {
                    "rpid": 999888777_u64,
                    "mid": 42,
                    "member": {"uname": "我", "level_info": {"current_level": 6}},
                    "content": {"message": "hello"}
                }
            }
        })),
        Some(200),
    );
    assert_eq!(ok1.outcome, ContentOutcome::Confirmed);
    assert_eq!(ok1.rpid, Some(999_888_777));
    assert_eq!(ok1.message.as_deref(), Some("发送成功"));
    let added = parse_added_reply(&json!({
        "code": 0,
        "data": {"reply": {"rpid": 999888777_u64, "mid": 42, "member": {"uname": "我"}, "content": {"message": "hello"}}}
    }))
    .unwrap();
    assert_eq!(added.rpid, 999_888_777);

    let ok_like = map_write_response(Some(&json!({"code": 0, "data": null})), Some(200));
    assert_eq!(ok_like.outcome, ContentOutcome::Confirmed);
    assert_eq!(ok_like.rpid, None);

    // Known error codes -> Rejected with concise single-line Chinese message
    for code in [
        -101, -102, -111, -352, -400, -404, -509, 12002, 12006, 12015, 12016, 12025, 12035, 12051,
        65004,
    ] {
        assert!(
            write_error_message(code).is_some(),
            "missing msg for {code}"
        );
        let res = map_write_response(Some(&json!({"code": code, "message": "raw"})), Some(200));
        assert_eq!(res.outcome, ContentOutcome::Rejected);
        assert_host_single_line(res.message.as_deref().unwrap(), 512);
    }

    let unknown_err = map_write_response(
        Some(&json!({"code": 12999, "message": "自定义错误\n换行"})),
        Some(200),
    );
    assert_eq!(unknown_err.outcome, ContentOutcome::Rejected);
    assert_host_single_line(unknown_err.message.as_deref().unwrap(), 512);
    assert!(
        unknown_err
            .message
            .as_deref()
            .unwrap()
            .contains("自定义错误")
    );

    // Comment validation
    assert_eq!(
        validate_comment_text("  第一行\r\n第二行  "),
        Ok("第一行\n第二行".into())
    );
    assert!(validate_comment_text("   \n\t  ").is_err());
    assert!(validate_comment_text("bad\x00char").is_err());
    assert!(validate_comment_text("bidi\u{202E}text").is_err());
    assert!(validate_comment_text(&"字".repeat(MAX_COMMENT_CHARS as usize)).is_ok());
    assert!(validate_comment_text(&"字".repeat(MAX_COMMENT_CHARS as usize + 1)).is_err());
}
