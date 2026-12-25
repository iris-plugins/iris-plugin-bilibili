//! `reply/add` and `reply/action` result mapping to `HostCommand::ContentResult` outcomes.
//! Success shapes are unverified live (no SESSDATA during recon): parse defensively.

use super::{Comment, MAX_COMMENT_CHARS, clean_line, comments::parse_reply, json_u64};
use iris_plugin_sdk::{api::content::ContentOutcome, serde_json::Value};

const MAX_RESULT_MESSAGE_BYTES: usize = 512;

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
pub fn map_write_response(json: Option<&Value>, http_status: Option<u16>) -> WriteOutcome {
    let Some(json) = json else {
        let msg = match http_status {
            Some(status) => format!("网络或服务响应异常（HTTP {status}），请刷新确认结果"),
            None => "网络连接中断，请刷新确认是否已提交".to_owned(),
        };
        return WriteOutcome {
            outcome: ContentOutcome::Unknown,
            message: Some(clean_line(&msg, MAX_RESULT_MESSAGE_BYTES)),
            rpid: None,
        };
    };

    let Some(code) = json.get("code").and_then(Value::as_i64) else {
        return WriteOutcome {
            outcome: ContentOutcome::Unknown,
            message: Some("服务器返回了无法解析的响应，请刷新确认".to_owned()),
            rpid: None,
        };
    };

    if code == 0 {
        let rpid = [
            json.pointer("/data/rpid"),
            json.pointer("/data/rpid_str"),
            json.pointer("/data/reply/rpid"),
            json.pointer("/data/reply/rpid_str"),
        ]
        .into_iter()
        .map(json_u64)
        .find(|&id| id != 0);
        let message = json
            .pointer("/data/success_toast")
            .and_then(Value::as_str)
            .map(|s| clean_line(s, MAX_RESULT_MESSAGE_BYTES))
            .filter(|s| !s.is_empty());
        return WriteOutcome {
            outcome: ContentOutcome::Confirmed,
            message,
            rpid,
        };
    }

    let msg = if let Some(known) = write_error_message(code) {
        known.to_owned()
    } else {
        let api_msg = json
            .get("message")
            .and_then(Value::as_str)
            .map(|s| clean_line(s, 256))
            .filter(|s| !s.is_empty() && *s != code.to_string());
        match api_msg {
            Some(text) => clean_line(
                &format!("操作失败（{code}）：{text}"),
                MAX_RESULT_MESSAGE_BYTES,
            ),
            None => format!("操作失败（错误码 {code}）"),
        }
    };

    WriteOutcome {
        outcome: ContentOutcome::Rejected,
        message: Some(msg),
        rpid: None,
    }
}

/// Defensively extracts the newly created `Comment` from a `reply/add` success response
/// (`data.reply`), when present. Success shape is unverified live without `SESSDATA`.
pub fn parse_added_reply(json: &Value) -> Option<Comment> {
    if json.get("code").and_then(Value::as_i64) != Some(0) {
        return None;
    }
    json.pointer("/data/reply").and_then(parse_reply)
}

/// User-facing message for a known Bilibili write error code
/// (-101, -102, -111, -352, -400, -404, -412, -509, 12002, 12006, 12015, 12016, 12025, 12035, 12051, …).
pub fn write_error_message(code: i64) -> Option<&'static str> {
    match code {
        -101 => Some("请先登录哔哩哔哩账号"),
        -102 => Some("账号状态异常，无法发表评论"),
        -111 => Some("登录凭证校验失败，请重新登录"),
        -352 | -412 => Some("请求被风控拦截，请稍后再试"),
        -400 => Some("请求参数无效"),
        -404 => Some("目标内容不存在"),
        -509 => Some("操作过于频繁，请稍后再试"),
        12001 => Some("该评论区不可重复操作"),
        12002 => Some("评论区已关闭"),
        12003 => Some("该内容禁止回复"),
        12006 => Some("原评论不存在或已被删除"),
        12015 => Some("需要验证码验证，请在网页端完成"),
        12016 => Some("评论内容包含敏感词"),
        12022 => Some("评论已被删除"),
        12025 => Some("评论字数超过上限"),
        12035 => Some("无法评论：已被对方拉黑"),
        12045 => Some("关注 UP 主一段时间后才可评论"),
        12051 => Some("请勿重复发送相同评论"),
        12052 => Some("评论区当前受限"),
        65004 | 65006 => Some("已执行过相同操作"),
        _ => None,
    }
}

/// Trims and validates editor input before `reply/add` (non-empty, ≤ `MAX_COMMENT_CHARS`
/// chars, no disallowed control characters). Returns the text to send.
pub fn validate_comment_text(text: &str) -> Result<String, &'static str> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.chars().any(|c| {
        (c.is_control() && c != '\n' && c != '\t') || iris_plugin_sdk::api::is_bidi_control(c)
    }) {
        return Err("评论包含不支持的控制字符");
    }
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Err("评论内容不能为空");
    }
    if trimmed.chars().count() > MAX_COMMENT_CHARS as usize {
        return Err("评论字数超过上限（最多 1000 字）");
    }
    Ok(trimmed.to_owned())
}
