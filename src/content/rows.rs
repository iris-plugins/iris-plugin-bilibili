//! Collection rows and the comment editor widget.

use super::{
    Comment, EDITOR_WIDGET_ID, MAX_COMMENT_CHARS, ReplyTarget, actions, clean_line,
    intro::format_count,
    text::{TextDocBuilder, tokenize_inline, tokens_to_spans},
};
use iris_plugin_sdk::api::{
    Color, Widget,
    content::{BlockKind, CollectionRow, TextContent},
    v2::WireU64,
};

/// Parsed collection row key. Keys are valid host ids (`is_valid_id`) and never reuse indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKey {
    /// Root comment row: `c-{rpid}`.
    Comment { rpid: u64 },
    /// Sub-reply row under `root`: `s-{root}-{rpid}`.
    SubReply { root: u64, rpid: u64 },
    /// "加载更多回复" row under `root`; its button loads `next_page`: `m-{root}-{next_page}`.
    MoreReplies { root: u64, next_page: u32 },
    /// Final 登录后查看完整评论 row for guests: `guest-hint`.
    GuestHint,
}

fn parse_digits_u64(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn parse_digits_u32(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

impl RowKey {
    /// Encodes the row key (always a valid host id: 1..=43 chars from `[a-z0-9-]`).
    pub fn encode(&self) -> String {
        match self {
            Self::Comment { rpid } => format!("c-{rpid}"),
            Self::SubReply { root, rpid } => format!("s-{root}-{rpid}"),
            Self::MoreReplies { root, next_page } => format!("m-{root}-{next_page}"),
            Self::GuestHint => "guest-hint".to_owned(),
        }
    }

    /// Decodes a key produced by [`RowKey::encode`].
    pub fn parse(key: &str) -> Option<Self> {
        if key == "guest-hint" {
            return Some(Self::GuestHint);
        }
        if let Some(rest) = key.strip_prefix("c-") {
            return Some(Self::Comment {
                rpid: parse_digits_u64(rest)?,
            });
        }
        if let Some(rest) = key.strip_prefix("s-") {
            let (root, rpid) = rest.split_once('-')?;
            return Some(Self::SubReply {
                root: parse_digits_u64(root)?,
                rpid: parse_digits_u64(rpid)?,
            });
        }
        if let Some(rest) = key.strip_prefix("m-") {
            let (root, next_page) = rest.split_once('-')?;
            return Some(Self::MoreReplies {
                root: parse_digits_u64(root)?,
                next_page: parse_digits_u32(next_page)?,
            });
        }
        None
    }
}

/// Per-thread view state for a root comment row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadView {
    /// Sub-replies are currently inserted after the root row.
    pub expanded: bool,
    /// The user is logged in and the area accepts input (show 回复 / 👍).
    pub can_write: bool,
}

/// Structured text of a comment message: `@uname`, URLs, and timestamps as accent spans
/// (never `TextAction::Seek`), pictures as clamped `InlineImage` blocks, emotes kept as `[xxx]`.
pub fn comment_message_text(comment: &Comment) -> TextContent {
    let mut doc = TextDocBuilder::new();
    let mut known_members: Vec<String> = comment
        .members
        .iter()
        .map(|(name, _)| name.clone())
        .filter(|n| !n.is_empty())
        .collect();
    // Match longer usernames before shorter prefixes.
    known_members.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

    if !comment.message.trim().is_empty() {
        let tokens = tokenize_inline(&comment.message, &known_members, true);
        let spans = tokens_to_spans(tokens, true);
        doc.push_block(BlockKind::Paragraph, spans);
    }

    for (idx, pic) in comment.pictures.iter().enumerate() {
        doc.push_image(
            &pic.url,
            &format!("评论图片 {}", idx + 1),
            f64::from(pic.width),
            f64::from(pic.height),
            240,
            240,
        );
    }

    if doc.is_empty() {
        return TextContent::plain("");
    }
    doc.build()
}

fn author_label(comment: &Comment, prefix: &str) -> String {
    let cleaned = clean_line(&comment.author, 128);
    let name = if cleaned.is_empty() {
        "匿名用户"
    } else {
        cleaned.as_str()
    };
    if comment.level > 0 {
        format!("{prefix}{name} · Lv{}", comment.level)
    } else {
        format!("{prefix}{name}")
    }
}

fn like_label(comment: &Comment) -> String {
    if comment.like > 0 {
        format!("👍 {}", format_count(comment.like))
    } else {
        "👍".to_owned()
    }
}

fn label_widget(text: String, bold: bool, muted: bool) -> Widget {
    Widget::Label {
        text,
        muted,
        mono: false,
        color: None,
        size: None,
        bold,
        visible_when: None,
    }
}

fn badge_widget(text: &str, accent: bool) -> Widget {
    Widget::Badge {
        text: text.to_owned(),
        color: accent.then_some(Color::Accent),
        bg: None,
        icon: None,
        action_id: None,
    }
}

fn button_widget(label: String, action_id: &str, accent: bool) -> Widget {
    Widget::Button {
        label,
        action_id: action_id.to_owned(),
        icon: None,
        accent,
        color: None,
        disabled: false,
        tooltip: None,
    }
}

/// Root comment row: author/level/time label, message RichText, 置顶 / UP主觉得很赞
/// badges, and 👍 / 回复 / 展开 N 条回复 / 收起 buttons.
pub fn comment_row(comment: &Comment, revision: u64, thread: ThreadView) -> CollectionRow {
    let mut header = vec![label_widget(author_label(comment, ""), true, false)];
    let time_desc = clean_line(&comment.time_desc, 64);
    if !time_desc.is_empty() {
        header.push(label_widget(time_desc, false, true));
    }
    if comment.pinned {
        header.push(badge_widget("置顶", true));
    }
    if comment.up_liked {
        header.push(badge_widget("UP主觉得很赞", false));
    }
    if comment.up_replied {
        header.push(badge_widget("UP主回复", false));
    }

    let mut action_bar = Vec::new();
    if thread.can_write {
        action_bar.push(button_widget(
            like_label(comment),
            actions::LIKE,
            comment.liked,
        ));
        action_bar.push(button_widget("回复".to_owned(), actions::REPLY, false));
    } else if comment.like > 0 {
        action_bar.push(label_widget(like_label(comment), false, true));
    }
    if thread.expanded {
        action_bar.push(button_widget("收起".to_owned(), actions::COLLAPSE, false));
    } else if comment.reply_count > 0 {
        action_bar.push(button_widget(
            format!("展开 {} 条回复", comment.reply_count),
            actions::EXPAND,
            false,
        ));
    }

    let mut widgets = vec![
        Widget::Row {
            children: header,
            gap: Some(6.0),
            wrap: true,
            visible_when: None,
        },
        Widget::RichText {
            id: "msg".to_owned(),
            content: comment_message_text(comment),
            max_lines: Some(8),
            expandable: true,
        },
    ];
    if !action_bar.is_empty() {
        widgets.push(Widget::Row {
            children: action_bar,
            gap: Some(6.0),
            wrap: true,
            visible_when: None,
        });
    }
    widgets.push(Widget::Divider);

    CollectionRow {
        key: RowKey::Comment { rpid: comment.rpid }.encode(),
        revision: WireU64(revision.max(1)),
        widgets,
    }
}

/// Sub-reply row (indented "↳" author line + message + optional 👍 / 回复).
pub fn sub_reply_row(root: u64, reply: &Comment, revision: u64, can_write: bool) -> CollectionRow {
    let mut header = vec![label_widget(author_label(reply, "↳ "), true, false)];
    let time_desc = clean_line(&reply.time_desc, 64);
    if !time_desc.is_empty() {
        header.push(label_widget(time_desc, false, true));
    }
    if reply.up_liked {
        header.push(badge_widget("UP主觉得很赞", false));
    }

    let mut action_bar = Vec::new();
    if can_write {
        action_bar.push(button_widget(like_label(reply), actions::LIKE, reply.liked));
        action_bar.push(button_widget("回复".to_owned(), actions::REPLY, false));
    } else if reply.like > 0 {
        action_bar.push(label_widget(like_label(reply), false, true));
    }

    let mut widgets = vec![
        Widget::Row {
            children: header,
            gap: Some(6.0),
            wrap: true,
            visible_when: None,
        },
        Widget::RichText {
            id: "msg".to_owned(),
            content: comment_message_text(reply),
            max_lines: Some(6),
            expandable: true,
        },
    ];
    if !action_bar.is_empty() {
        widgets.push(Widget::Row {
            children: action_bar,
            gap: Some(6.0),
            wrap: true,
            visible_when: None,
        });
    }

    CollectionRow {
        key: RowKey::SubReply {
            root,
            rpid: reply.rpid,
        }
        .encode(),
        revision: WireU64(revision.max(1)),
        widgets,
    }
}

/// "加载更多回复 (remaining)" row whose button loads `next_page`.
pub fn more_replies_row(root: u64, next_page: u32, remaining: u64) -> CollectionRow {
    let next_page = next_page.max(1);
    let label = if remaining > 0 {
        format!("↳ 加载更多回复（还有 {remaining} 条）")
    } else {
        "↳ 加载更多回复".to_owned()
    };
    CollectionRow {
        key: RowKey::MoreReplies { root, next_page }.encode(),
        revision: WireU64(1),
        widgets: vec![button_widget(label, actions::MORE, false)],
    }
}

/// Final guest row: 登录后查看完整评论.
pub fn guest_hint_row() -> CollectionRow {
    CollectionRow {
        key: RowKey::GuestHint.encode(),
        revision: WireU64(1),
        widgets: vec![label_widget("登录后查看完整评论".to_owned(), false, true)],
    }
}

/// The 发评 `TextArea` (`submit_action = actions::SUBMIT`, `max_chars = MAX_COMMENT_CHARS`),
/// with a placeholder naming the reply target when present.
pub fn editor_widget(draft_key: &str, target: Option<&ReplyTarget>) -> Widget {
    let mut area = iris_plugin_sdk::ui::text_area(EDITOR_WIDGET_ID, draft_key, actions::SUBMIT);
    if let Widget::TextArea {
        placeholder,
        min_rows,
        max_rows,
        max_chars,
        ..
    } = &mut area
    {
        *placeholder = match target
            .map(|t| clean_line(&t.name, 64))
            .filter(|n| !n.is_empty())
        {
            Some(name) => format!("回复 @{name}…"),
            None => "发表评论…（Ctrl/Cmd+Enter 发送）".to_owned(),
        };
        *min_rows = 2;
        *max_rows = 5;
        *max_chars = MAX_COMMENT_CHARS;
    }
    area
}
