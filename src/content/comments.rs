//! Comment feed parsing: `x/v2/reply/wbi/main`, `x/v2/reply/reply`, `x/v2/reply/count`.
//!
//! Live contract (2026-12, see `target/bilibili-work/comments-recon.md`):
//! - ids (`rpid`, `oid`, `mid`) may exceed 2^53 and `member.mid` /
//!   `content.members[].mid` are decimal strings, so every id goes through `json_u64`;
//! - `top_replies[]` carries the pinned comment (`reply_control.is_up_top`), also mirrored
//!   in `top.upper`; it is not repeated in `replies[]`;
//! - `cursor.pagination_reply.next_offset` is an opaque string, absent at the end;
//! - `cursor.all_count` is absent on an empty section.

use super::{api_ok, clean_line, clean_text, json_u64};
use serde_json::Value;

/// Upper bound of a stored comment message (Bilibili caps comments far below this).
const MESSAGE_BYTES: usize = 8 * 1024;
/// Bilibili allows at most 9 pictures per comment.
const MAX_PICTURES: usize = 9;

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

impl SubReplyPage {
    /// Sub-replies not yet covered by pages `1..=page` (0 when the thread is exhausted).
    pub fn remaining(&self) -> u64 {
        let size = if self.size == 0 {
            u64::from(super::SUB_REPLY_PAGE_SIZE)
        } else {
            u64::from(self.size)
        };
        if self.replies.is_empty() {
            return 0;
        }
        self.count.saturating_sub(u64::from(self.page) * size)
    }
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter()
        .try_fold(v, |cur, key| cur.get(key))
        .and_then(Value::as_str)
}

fn bool_at(v: &Value, path: &[&str]) -> bool {
    path.iter()
        .try_fold(v, |cur, key| cur.get(key))
        .is_some_and(|b| b.as_bool().unwrap_or_else(|| b.as_i64() == Some(1)))
}

/// Parses one reply object (`replies[]`, `top_replies[]`, `root`, `data.reply`).
/// Returns `None` for placeholder objects without an `rpid`.
pub(super) fn parse_reply(v: &Value) -> Option<Comment> {
    let rpid = match json_u64(v.get("rpid")) {
        0 => json_u64(v.get("rpid_str")),
        id => id,
    };
    if rpid == 0 {
        return None;
    }
    let member = v.get("member").unwrap_or(&Value::Null);
    let content = v.get("content").unwrap_or(&Value::Null);
    let control = v.get("reply_control").unwrap_or(&Value::Null);
    let mut members = Vec::new();
    if let Some(list) = content.get("members").and_then(Value::as_array) {
        for m in list {
            let name = clean_line(m.get("uname").and_then(Value::as_str).unwrap_or(""), 128);
            if !name.is_empty() && !members.iter().any(|(n, _)| *n == name) {
                members.push((name, json_u64(m.get("mid"))));
            }
        }
    }
    let pictures = content
        .get("pictures")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    let url = super::image_url(p.get("img_src").and_then(Value::as_str)?)?;
                    let dim = |k: &str| p.get(k).and_then(Value::as_f64).unwrap_or(0.0);
                    Some(CommentPicture {
                        url,
                        width: dim("img_width").clamp(0.0, 100_000.0) as u32,
                        height: dim("img_height").clamp(0.0, 100_000.0) as u32,
                    })
                })
                .take(MAX_PICTURES)
                .collect()
        })
        .unwrap_or_default();
    let reply_entry_text = control
        .get("sub_reply_entry_text")
        .and_then(Value::as_str)
        .map(|s| clean_line(s, 128))
        .filter(|s| !s.is_empty());
    let mid = match json_u64(v.get("mid")) {
        0 => json_u64(member.get("mid")),
        id => id,
    };
    Some(Comment {
        rpid,
        root: json_u64(v.get("root")),
        parent: json_u64(v.get("parent")),
        mid,
        author: clean_line(
            member.get("uname").and_then(Value::as_str).unwrap_or(""),
            128,
        ),
        level: json_u64(member.pointer("/level_info/current_level")).min(9) as u8,
        time_desc: clean_line(
            control
                .get("time_desc")
                .and_then(Value::as_str)
                .unwrap_or(""),
            64,
        ),
        like: json_u64(v.get("like")),
        liked: v.get("action").and_then(Value::as_i64) == Some(1),
        reply_count: json_u64(v.get("rcount")),
        reply_entry_text,
        message: clean_text(
            str_at(content, &["message"]).unwrap_or("").trim(),
            MESSAGE_BYTES,
        ),
        members,
        pictures,
        pinned: bool_at(control, &["is_up_top"]),
        up_liked: bool_at(v, &["up_action", "like"]),
        up_replied: bool_at(v, &["up_action", "reply"]),
    })
}

fn parse_list(v: Option<&Value>) -> Vec<Comment> {
    let Some(list) = v.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    list.iter()
        .filter_map(parse_reply)
        .filter(|c| seen.insert(c.rpid))
        .collect()
}

/// Parses a `wbi/main` response (code must be 0).
pub fn parse_main_feed(json: &Value) -> Result<CommentPage, String> {
    api_ok(json)?;
    let data = json
        .get("data")
        .filter(|d| d.is_object())
        .ok_or("评论数据为空")?;
    let cursor = data.get("cursor").unwrap_or(&Value::Null);
    let mut pinned = parse_list(data.get("top_replies"));
    if pinned.is_empty()
        && let Some(upper) = data.pointer("/top/upper").and_then(parse_reply)
    {
        pinned.push(upper);
    }
    for p in &mut pinned {
        p.pinned = true;
    }
    let mut comments = parse_list(data.get("replies"));
    comments.retain(|c| !pinned.iter().any(|p| p.rpid == c.rpid));
    let is_end = cursor
        .get("is_end")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let next_offset = cursor
        .pointer("/pagination_reply/next_offset")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_end && s.len() <= 1024)
        .map(str::to_owned);
    let control = data.get("control").unwrap_or(&Value::Null);
    let input_hint = control
        .get("root_input_text")
        .and_then(Value::as_str)
        .map(|s| clean_line(s, 256))
        .filter(|s| !s.is_empty());
    Ok(CommentPage {
        pinned,
        comments,
        // A page without a cursor cannot continue, whatever `is_end` claims.
        is_end: is_end || next_offset.is_none(),
        next_offset,
        all_count: cursor.get("all_count").map(|v| json_u64(Some(v))),
        input_disabled: control
            .get("input_disable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        input_hint,
    })
}

/// Parses a `reply/reply` response (code must be 0).
pub fn parse_sub_replies(json: &Value) -> Result<SubReplyPage, String> {
    api_ok(json)?;
    let data = json
        .get("data")
        .filter(|d| d.is_object())
        .ok_or("回复数据为空")?;
    let page = data.get("page").unwrap_or(&Value::Null);
    Ok(SubReplyPage {
        root: data.get("root").and_then(parse_reply),
        replies: parse_list(data.get("replies")),
        page: json_u64(page.get("num")).min(u64::from(u32::MAX)) as u32,
        size: json_u64(page.get("size")).min(u64::from(u32::MAX)) as u32,
        count: json_u64(page.get("count")),
    })
}

/// Parses a `reply/count` response (code must be 0).
pub fn parse_reply_count(json: &Value) -> Result<u64, String> {
    api_ok(json)?;
    json.pointer("/data/count")
        .map(|v| json_u64(Some(v)))
        .ok_or_else(|| "评论数缺失".to_owned())
}
