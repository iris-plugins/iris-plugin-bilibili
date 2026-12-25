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
mod text;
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
pub use write::{
    WriteOutcome, map_write_response, parse_added_reply, validate_comment_text, write_error_message,
};

use crate::wbi::{encode_query_component, md5_hex, unsigned_query};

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
/// Upper bound of widgets (containers included) in any row built by this module.
/// The host allows 512 widgets per batch, so a batch of ≤40 rows always fits.
pub const ROW_WIDGET_BUDGET: usize = 12;

const API: &str = "https://api.bilibili.com";
/// `web_location` the Bilibili web player sends with `wbi/main`.
const MAIN_WEB_LOCATION: &str = "1315875";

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
    pub const COMMENTS: &str = "sidebar_comments";
    pub const INTRO: &str = "sidebar_intro";
    pub const SETTINGS: &str = "sidebar_settings";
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

/// `Collection.data_key` for a subject + sort (a valid host id), e.g. `c1-80433022-hot`.
pub fn comment_data_key(subject: &CommentSubject, sort: CommentSort) -> String {
    let sort = match sort {
        CommentSort::Hot => "hot",
        CommentSort::Latest => "new",
    };
    format!("c{}-{}-{sort}", subject.kind.type_code(), subject.oid)
}

/// `TextArea.draft_key`, scoped to the window context, media and reply target
/// (a valid host id). A new target yields a fresh draft.
///
/// The raw tuple can exceed the 64-byte id limit, so it is hashed: `d` + 32 hex digits.
pub fn draft_key(
    context: u64,
    media: u64,
    subject: &CommentSubject,
    target: Option<&ReplyTarget>,
) -> String {
    let (root, parent) = target.map_or((0, 0), |t| (t.root, t.parent));
    let raw = format!(
        "{context}:{media}:{}:{}:{root}:{parent}",
        subject.kind.type_code(),
        subject.oid
    );
    format!("d{}", md5_hex(raw.as_bytes()))
}

/// `GET /x/web-interface/view/detail?bvid=` (no WBI, no cookie needed).
pub fn view_detail_url(bvid: &str) -> String {
    format!(
        "{API}/x/web-interface/view/detail?bvid={}",
        encode_query_component(bvid)
    )
}

/// Unsigned `wbi/main` parameters; sign with `wbi::sign_wbi_query` and pass the
/// result to [`main_feed_url`]. `offset` is `cursor.pagination_reply.next_offset`.
pub fn main_feed_params(
    subject: &CommentSubject,
    sort: CommentSort,
    offset: Option<&str>,
) -> Vec<(&'static str, String)> {
    // Compact JSON (`{"offset":"..."}`), exactly what the web client sends.
    let pagination = serde_json::json!({ "offset": offset.unwrap_or_default() }).to_string();
    vec![
        ("oid", subject.oid.to_string()),
        ("type", subject.kind.type_code().to_string()),
        ("mode", sort.mode().to_string()),
        ("pagination_str", pagination),
        ("plat", "1".into()),
        ("web_location", MAIN_WEB_LOCATION.into()),
    ]
}

/// `GET /x/v2/reply/wbi/main?{signed_query}`.
pub fn main_feed_url(signed_query: &str) -> String {
    format!("{API}/x/v2/reply/wbi/main?{signed_query}")
}

/// `GET /x/v2/reply/reply?oid&type&root&ps&pn` (unsigned).
pub fn sub_replies_url(subject: &CommentSubject, root: u64, page: u32) -> String {
    let query = unsigned_query(&[
        ("oid", subject.oid.to_string()),
        ("type", subject.kind.type_code().to_string()),
        ("root", root.to_string()),
        ("ps", SUB_REPLY_PAGE_SIZE.to_string()),
        ("pn", page.max(1).to_string()),
    ]);
    format!("{API}/x/v2/reply/reply?{query}")
}

/// `GET /x/v2/reply/count?oid&type`.
pub fn reply_count_url(subject: &CommentSubject) -> String {
    format!(
        "{API}/x/v2/reply/count?oid={}&type={}",
        subject.oid,
        subject.kind.type_code()
    )
}

/// URL-encoded form body for `POST` [`REPLY_ADD_URL`].
/// Top-level comments omit `root`/`parent`; replies carry both.
pub fn add_reply_form(
    subject: &CommentSubject,
    message: &str,
    target: Option<&ReplyTarget>,
    csrf: &str,
) -> String {
    let mut params = vec![
        ("oid", subject.oid.to_string()),
        ("type", subject.kind.type_code().to_string()),
    ];
    if let Some(t) = target.filter(|t| t.root != 0) {
        let parent = if t.parent == 0 { t.root } else { t.parent };
        params.push(("root", t.root.to_string()));
        params.push(("parent", parent.to_string()));
    }
    params.push(("message", message.to_owned()));
    params.push(("plat", "1".into()));
    params.push(("csrf", csrf.to_owned()));
    unsigned_query(&params)
}

/// URL-encoded form body for `POST` [`REPLY_ACTION_URL`] (`action=1` like, `0` unlike).
pub fn like_reply_form(subject: &CommentSubject, rpid: u64, like: bool, csrf: &str) -> String {
    unsigned_query(&[
        ("oid", subject.oid.to_string()),
        ("type", subject.kind.type_code().to_string()),
        ("rpid", rpid.to_string()),
        ("action", if like { "1" } else { "0" }.to_owned()),
        ("csrf", csrf.to_owned()),
    ])
}

/// Multi-line display text accepted by the host text validator: drops control
/// characters except `\n`/`\t` (`\r\n` becomes `\n`) and Unicode bidi controls, and
/// truncates to `max_bytes` on a char boundary.
fn clean_text(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let c = if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            '\n'
        } else {
            c
        };
        if (c.is_control() && c != '\n' && c != '\t') || iris_plugin_sdk::api::is_bidi_control(c) {
            continue;
        }
        if c == '\n' && out.ends_with("\n\n\n") {
            continue;
        }
        if out.len() + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
    }
    out
}

/// Single-line variant of [`clean_text`]: line breaks and tabs become spaces, trimmed.
fn clean_line(raw: &str, max_bytes: usize) -> String {
    let joined: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect();
    clean_text(&joined, max_bytes).trim().to_owned()
}

/// Fits `(width, height)` into `max_w × max_h` keeping the aspect ratio, then into the
/// host `InlineImage` bounds (8..=640 × 8..=480). Unknown sizes get a square box.
fn fit_image_box(width: f64, height: f64, max_w: u16, max_h: u16) -> (u16, u16) {
    let max_w = f64::from(max_w.clamp(8, 640));
    let max_h = f64::from(max_h.clamp(8, 480));
    let (w, h) = if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
        (width, height)
    } else {
        (1.0, 1.0)
    };
    let scale = (max_w / w).min(max_h / h);
    let fit = |v: f64, max: f64| (v * scale).round().clamp(8.0, max) as u16;
    (fit(w, max_w), fit(h, max_h))
}

/// Mirrors Iris v0.0.61 `url_resolver::policy::normalize_host` so no URL emitted into
/// `TextAction::Link` or `InlineImage.url` can be rejected by host validation.
fn valid_host(raw: &str) -> bool {
    let raw = raw.trim_end_matches('.');
    if raw.is_empty() || raw.len() > 253 {
        return false;
    }
    if raw.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    match url::Host::parse(raw) {
        Ok(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => true,
        Ok(url::Host::Domain(host)) => !host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        }),
        Err(_) => false,
    }
}

/// Strict `http://` / `https://` URL check matching the Iris host `validation/text.rs`
/// and `url_resolver::normalize_url` contract (≤4096 bytes, single-line, no controls/bidi,
/// valid host per `normalize_host`, no userinfo, non-zero port).
pub(super) fn valid_http_url(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.trim() != raw
        || raw.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
        || raw
            .chars()
            .any(|c| c.is_control() || iris_plugin_sdk::api::is_bidi_control(c))
    {
        return false;
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") || rest.starts_with(['/', '?', '#']) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.host_str().is_some_and(valid_host)
        && parsed.port_or_known_default().is_some_and(|p| p != 0)
}

/// Normalizes a Bilibili image URL to an absolute `https` URL, or `None` when unusable.
fn image_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let url = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = raw.strip_prefix("http://") {
        format!("https://{rest}")
    } else if raw.starts_with("https://") {
        raw.to_owned()
    } else {
        return None;
    };
    (url.len() <= 2048 && valid_http_url(&url)).then_some(url)
}

/// Reads an id that Bilibili encodes as a JSON number or a decimal string.
fn json_u64(v: Option<&serde_json::Value>) -> u64 {
    match v {
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
            .unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// Envelope check shared by all parsers: `code == 0`, else a short Chinese error.
fn api_ok(json: &serde_json::Value) -> Result<(), String> {
    let code = json.get("code").and_then(serde_json::Value::as_i64);
    match code {
        Some(0) => Ok(()),
        Some(code) => {
            let msg = json
                .get("message")
                .and_then(serde_json::Value::as_str)
                .map(|m| clean_line(m, 200))
                .unwrap_or_default();
            Err(match code {
                -352 | -412 => format!("请求被哔哩哔哩风控拦截（{code}），请稍后再试"),
                -404 | 12002 => "评论区不存在或已关闭".to_owned(),
                _ if msg.is_empty() || msg == code.to_string() => {
                    format!("哔哩哔哩接口错误（{code}）")
                }
                _ => format!("哔哩哔哩接口错误（{code}）：{msg}"),
            })
        }
        None => Err("哔哩哔哩接口返回了无法识别的数据".to_owned()),
    }
}
