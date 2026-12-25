//! `reply/add` and `reply/action` result mapping to `HostCommand::ContentResult` outcomes.
//! Success shapes are unverified live (no SESSDATA during recon): parse defensively.

use iris_plugin_sdk::{api::content::ContentOutcome, serde_json::Value};

/// Mapped outcome of a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteOutcome {
    pub outcome: ContentOutcome,
    /// Short single-line Chinese message (host limit 512 bytes).
    pub message: Option<String>,
    /// New rpid from `reply/add` (`data.rpid`) when present.
    pub rpid: Option<u64>,
}

/// Maps a finished write. `json = None` means a transport failure after the request
/// was sent (→ `Unknown`); `code 0` → `Confirmed`; known codes → `Rejected`.
pub fn map_write_response(_json: Option<&Value>, _http_status: Option<u16>) -> WriteOutcome {
    WriteOutcome {
        outcome: ContentOutcome::Unknown,
        message: None,
        rpid: None,
    }
}

/// User-facing message for a known Bilibili write error code
/// (-101, -102, -111, -400, -404, -509, 12002, 12006, 12015, 12016, 12025, 12035, 12051, …).
pub fn write_error_message(_code: i64) -> Option<&'static str> {
    None
}

/// Trims and validates editor input before `reply/add` (non-empty, ≤ `MAX_COMMENT_CHARS`
/// chars, no disallowed control characters). Returns the text to send.
pub fn validate_comment_text(_text: &str) -> Result<String, &'static str> {
    Err("comment validation not implemented")
}
