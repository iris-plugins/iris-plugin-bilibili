//! Comment feed parsing: `x/v2/reply/wbi/main`, `x/v2/reply/reply`, `x/v2/reply/count`.

use iris_plugin_sdk::serde_json::Value;

/// A picture attached to a comment (`content.pictures[]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentPicture {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// One normalized reply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comment {
    pub rpid: u64,
    /// Thread root rpid (0 for a root comment).
    pub root: u64,
    /// Direct parent rpid (0 for a root comment).
    pub parent: u64,
    pub mid: u64,
    pub author: String,
    /// `member.level_info.current_level`.
    pub level: u8,
    /// `reply_control.time_desc` (e.g. "3天前发布").
    pub time_desc: String,
    pub like: u64,
    /// The signed-in user liked it (`action == 1`).
    pub liked: bool,
    /// Total sub-replies (`rcount`).
    pub reply_count: u64,
    /// `reply_control.sub_reply_entry_text` (e.g. "共12条回复").
    pub reply_entry_text: Option<String>,
    /// `content.message`, emotes kept as `[xxx]` text.
    pub message: String,
    /// `content.members[]` as `(uname, mid)`; `@uname` occurrences render as accent text.
    pub members: Vec<(String, u64)>,
    pub pictures: Vec<CommentPicture>,
    /// Pinned by the uploader (`reply_control.is_up_top` / `top_replies`).
    pub pinned: bool,
    /// UP主觉得很赞 (`up_action.like`).
    pub up_liked: bool,
    /// UP主回复了 (`up_action.reply`).
    pub up_replied: bool,
}

/// One `wbi/main` page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentPage {
    /// `top_replies[]` (only meaningful on the first page; not repeated in `comments`).
    pub pinned: Vec<Comment>,
    pub comments: Vec<Comment>,
    /// `cursor.pagination_reply.next_offset`, absent at the end.
    pub next_offset: Option<String>,
    pub is_end: bool,
    /// `cursor.all_count`, absent on an empty section.
    pub all_count: Option<u64>,
    /// `control.input_disable` (comment area closed or restricted).
    pub input_disabled: bool,
    /// `control.root_input_text` placeholder.
    pub input_hint: Option<String>,
}

/// One `reply/reply` page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SubReplyPage {
    pub root: Option<Comment>,
    pub replies: Vec<Comment>,
    /// `page.num` (1-based).
    pub page: u32,
    pub size: u32,
    /// `page.count`: total sub-replies of the root.
    pub count: u64,
}

/// Parses a `wbi/main` response (code must be 0).
pub fn parse_main_feed(_json: &Value) -> Result<CommentPage, String> {
    Err("wbi/main parser not implemented".into())
}

/// Parses a `reply/reply` response (code must be 0).
pub fn parse_sub_replies(_json: &Value) -> Result<SubReplyPage, String> {
    Err("reply/reply parser not implemented".into())
}

/// Parses a `reply/count` response (code must be 0).
pub fn parse_reply_count(_json: &Value) -> Result<u64, String> {
    Err("reply/count parser not implemented".into())
}
