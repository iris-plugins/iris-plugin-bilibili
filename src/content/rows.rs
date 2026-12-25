//! Collection rows and the comment editor widget.

use super::{Comment, ReplyTarget};
use iris_plugin_sdk::api::{
    Widget,
    content::{CollectionRow, TextContent},
    v2::WireU64,
};

/// Parsed collection row key. Keys are valid host ids and never reuse indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKey {
    /// Root comment row.
    Comment { rpid: u64 },
    /// Sub-reply row under `root`.
    SubReply { root: u64, rpid: u64 },
    /// "加载更多回复" row under `root`; its button loads `next_page`.
    MoreReplies { root: u64, next_page: u32 },
    /// Final 登录后查看完整评论 row for guests.
    GuestHint,
}

impl RowKey {
    /// Encodes the row key (a valid host id).
    pub fn encode(&self) -> String {
        String::new()
    }

    /// Decodes a key produced by [`RowKey::encode`].
    pub fn parse(_key: &str) -> Option<Self> {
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

/// Structured text of a comment message: `@uname` and URLs as accent spans,
/// pictures as clamped `InlineImage` blocks, emotes kept as `[xxx]` text.
pub fn comment_message_text(_comment: &Comment) -> TextContent {
    TextContent::plain("")
}

/// Root comment row: author/level/time label, message RichText, 置顶 / UP主觉得很赞
/// badges, and 👍 / 回复 / 展开 N 条回复 / 收起 buttons.
pub fn comment_row(comment: &Comment, revision: u64, _thread: ThreadView) -> CollectionRow {
    CollectionRow {
        key: RowKey::Comment { rpid: comment.rpid }.encode(),
        revision: WireU64(revision),
        widgets: Vec::<Widget>::new(),
    }
}

/// Sub-reply row (indented "↳" author line + message).
pub fn sub_reply_row(root: u64, reply: &Comment, revision: u64, _can_write: bool) -> CollectionRow {
    CollectionRow {
        key: RowKey::SubReply {
            root,
            rpid: reply.rpid,
        }
        .encode(),
        revision: WireU64(revision),
        widgets: Vec::new(),
    }
}

/// "加载更多回复 (remaining)" row whose button loads `next_page`.
pub fn more_replies_row(root: u64, next_page: u32, _remaining: u64) -> CollectionRow {
    CollectionRow {
        key: RowKey::MoreReplies { root, next_page }.encode(),
        revision: WireU64(1),
        widgets: Vec::new(),
    }
}

/// Final guest row: 登录后查看完整评论.
pub fn guest_hint_row() -> CollectionRow {
    CollectionRow {
        key: RowKey::GuestHint.encode(),
        revision: WireU64(1),
        widgets: Vec::new(),
    }
}

/// The 发评 `TextArea` (`submit_action = actions::SUBMIT`, `max_chars = MAX_COMMENT_CHARS`),
/// with a placeholder naming the reply target when present.
pub fn editor_widget(draft_key: &str, _target: Option<&ReplyTarget>) -> Widget {
    let mut area =
        iris_plugin_sdk::ui::text_area(super::EDITOR_WIDGET_ID, draft_key, super::actions::SUBMIT);
    if let Widget::TextArea { max_chars, .. } = &mut area {
        *max_chars = super::MAX_COMMENT_CHARS;
    }
    area
}
