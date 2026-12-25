//! 简介 (intro) and 评论 (comments) domain for the plugin `SidebarPanel` content API
//! (plugin API `0.1.3`: `RichText` + one `Collection` + `TextArea`).
//!
//! Everything here is pure and host-free: URL/form builders, JSON parsers, widget and
//! collection-row builders, and write-result mapping. Event routing, `HttpFlow`
//! variants and the sidebar composition live in `lib.rs` / `flows` / `ui` (wiring).
//!
//! Host contract reminders (Iris v0.0.61, see the PR notes for file:line references):
//! - widget, row, data and draft keys must satisfy `is_valid_id` (1..=64 `[A-Za-z0-9._-]`,
//!   alphanumeric first/last, no `..`);
//! - a row may only contain Label/Stat/Progress/RichText/Button/Image(no action)/
//!   Badge(no action)/Divider and Card/Column/Row containers;
//! - ≤64 rows per batch, ≤512 widgets per batch, RichText ≤128 blocks / 512 spans /
//!   64 action spans / 32 images (8..=640 × 8..=480), http(s) URLs only;
//! - no `TextAction::Seek`: the plugin does not hold `control_playback`.

mod comments;
mod intro;
mod rows;
mod write;

pub use comments::{
    Comment, CommentPage, CommentPicture, SubReplyPage, parse_main_feed, parse_reply_count,
    parse_sub_replies,
};
pub use intro::{
    DescSegment, IntroImage, IntroPerson, VideoIntro, intro_from_cheese_season,
    intro_from_pgc_season, intro_text, intro_widget, parse_view_detail,
};
pub use rows::{
    RowKey, ThreadView, comment_message_text, comment_row, editor_widget, guest_hint_row,
    more_replies_row, sub_reply_row,
};
pub use write::{WriteOutcome, map_write_response, validate_comment_text, write_error_message};

/// Widget id of the 简介 `RichText` in the sidebar snapshot (and in the `intro` modal).
pub const INTRO_WIDGET_ID: &str = "intro";
/// Widget id of the single comment `Collection` in the sidebar snapshot.
pub const COMMENTS_WIDGET_ID: &str = "comments";
/// Widget id of the 发评 `TextArea` in the sidebar snapshot.
pub const EDITOR_WIDGET_ID: &str = "comment_editor";
/// Modal id of the `intro` command's `PluginModal`.
pub const INTRO_MODAL_ID: &str = "intro";
/// Host `TextArea.max_chars` for comments (Bilibili rejects overly long text with 12025).
pub const MAX_COMMENT_CHARS: u32 = 1000;
/// Sub-reply page size for `reply/reply`.
pub const SUB_REPLY_PAGE_SIZE: u32 = 10;

pub const REPLY_ADD_URL: &str = "https://api.bilibili.com/x/v2/reply/add";
pub const REPLY_ACTION_URL: &str = "https://api.bilibili.com/x/v2/reply/action";

/// Action ids. Row buttons and rich-text `TextAction::Plugin` spans arrive as
/// `HostEvent::ContentAction`; section buttons arrive as `HostEvent::Action`.
pub mod actions {
    /// Row button: toggle 👍 on the row's comment (`reply/action`).
    pub const LIKE: &str = "comment_like";
    /// Row button: target the editor at the row's comment.
    pub const REPLY: &str = "comment_reply";
    /// Row button: 展开 N 条回复 (loads `reply/reply` page 1 after the root row).
    pub const EXPAND: &str = "comment_expand";
    /// Row button: 收起 (removes the loaded sub-reply rows).
    pub const COLLAPSE: &str = "comment_collapse";
    /// "More replies" row button: load the next `reply/reply` page.
    pub const MORE: &str = "comment_more";
    /// Section button: switch to 热门.
    pub const SORT_HOT: &str = "comment_sort_hot";
    /// Section button: switch to 最新.
    pub const SORT_NEW: &str = "comment_sort_new";
    /// Section button: drop the reply target and return to a top-level comment.
    pub const CANCEL_REPLY: &str = "comment_cancel_reply";
    /// `TextArea.submit_action` of the comment editor.
    pub const SUBMIT: &str = "comment_submit";
}

/// Comment-area kind: Bilibili's `type` query parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommentKind {
    /// `type=1`: UGC videos (`oid=aid`) and PGC episodes (`oid=episodes[].aid`).
    Video,
    /// `type=33`: Cheese (课堂) lessons (`oid=episodes[].id`, the ep_id, never the aid).
    Cheese,
}

impl CommentKind {
    pub fn type_code(self) -> u32 {
        match self {
            Self::Video => 1,
            Self::Cheese => 33,
        }
    }
}

/// The comment area (`type`, `oid`) of the media currently playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommentSubject {
    pub kind: CommentKind,
    pub oid: u64,
}

impl CommentSubject {
    pub fn ugc(aid: u64) -> Self {
        Self {
            kind: CommentKind::Video,
            oid: aid,
        }
    }

    pub fn pgc_episode(aid: u64) -> Self {
        Self {
            kind: CommentKind::Video,
            oid: aid,
        }
    }

    pub fn cheese_episode(ep_id: u64) -> Self {
        Self {
            kind: CommentKind::Cheese,
            oid: ep_id,
        }
    }
}

/// Main-feed ordering. A different sort is a different `data_key` (and host mount).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CommentSort {
    #[default]
    Hot,
    Latest,
}

impl CommentSort {
    /// `wbi/main` `mode`: 3 = hot, 2 = latest.
    pub fn mode(self) -> u32 {
        match self {
            Self::Hot => 3,
            Self::Latest => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hot => "热门",
            Self::Latest => "最新",
        }
    }
}

/// Editor reply target (`root`/`parent` of `reply/add`) and its display name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTarget {
    /// Thread root rpid.
    pub root: u64,
    /// Direct parent rpid (equals `root` when replying to the root comment).
    pub parent: u64,
    pub name: String,
}

/// `Collection.data_key` for a subject + sort (a valid host id).
pub fn comment_data_key(_subject: &CommentSubject, _sort: CommentSort) -> String {
    String::new()
}

/// `TextArea.draft_key`, scoped to the window context, media and reply target
/// (a valid host id). A new target yields a fresh draft.
pub fn draft_key(
    _context: u64,
    _media: u64,
    _subject: &CommentSubject,
    _target: Option<&ReplyTarget>,
) -> String {
    String::new()
}

/// `GET /x/web-interface/view/detail?bvid=` (no WBI, no cookie needed).
pub fn view_detail_url(_bvid: &str) -> String {
    String::new()
}

/// Unsigned `wbi/main` parameters; sign with `wbi::sign_wbi_query` and pass the
/// result to [`main_feed_url`]. `offset` is `cursor.pagination_reply.next_offset`.
pub fn main_feed_params(
    _subject: &CommentSubject,
    _sort: CommentSort,
    _offset: Option<&str>,
) -> Vec<(&'static str, String)> {
    Vec::new()
}

/// `GET /x/v2/reply/wbi/main?{signed_query}`.
pub fn main_feed_url(_signed_query: &str) -> String {
    String::new()
}

/// `GET /x/v2/reply/reply?oid&type&root&ps&pn` (unsigned).
pub fn sub_replies_url(_subject: &CommentSubject, _root: u64, _page: u32) -> String {
    String::new()
}

/// `GET /x/v2/reply/count?oid&type`.
pub fn reply_count_url(_subject: &CommentSubject) -> String {
    String::new()
}

/// URL-encoded form body for `POST` [`REPLY_ADD_URL`].
pub fn add_reply_form(
    _subject: &CommentSubject,
    _message: &str,
    _target: Option<&ReplyTarget>,
    _csrf: &str,
) -> String {
    String::new()
}

/// URL-encoded form body for `POST` [`REPLY_ACTION_URL`] (`action=1` like, `0` unlike).
pub fn like_reply_form(_subject: &CommentSubject, _rpid: u64, _like: bool, _csrf: &str) -> String {
    String::new()
}
