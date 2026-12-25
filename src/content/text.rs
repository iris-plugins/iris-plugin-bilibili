//! Host-safe structured `TextContent` builder and inline text tokenizers
//! (URLs, `@mentions`, timestamps — strictly accent-only, never `TextAction::Seek`).

use super::{clean_line, clean_text, fit_image_box, valid_http_url};
use iris_plugin_sdk::api::content::{
    BlockKind, InlineImage, SpanStyle, TextAction, TextBlock, TextContent, TextSpan,
};

const MAX_BLOCKS: usize = 120;
const MAX_SPANS: usize = 480;
const MAX_BYTES: usize = 14 * 1024;
const MAX_LINES: usize = 900;
const MAX_ACTIONS: usize = 60;
const MAX_IMAGES: usize = 24;
const MAX_ALT_BYTES: usize = 256;

/// Accent style (never combined with `muted`, which the host rejects).
pub(super) fn accent_style() -> SpanStyle {
    SpanStyle {
        accent: true,
        ..Default::default()
    }
}

pub(super) fn bold_style() -> SpanStyle {
    SpanStyle {
        bold: true,
        ..Default::default()
    }
}

pub(super) fn muted_style() -> SpanStyle {
    SpanStyle {
        muted: true,
        ..Default::default()
    }
}

pub(super) fn link_style() -> SpanStyle {
    SpanStyle {
        accent: true,
        underline: true,
        ..Default::default()
    }
}

/// Incrementally builds a `TextContent::Blocks` while strictly enforcing every host
/// validation invariant (blocks, spans, expanded bytes, lines, actions, images, URLs).
#[derive(Default)]
pub(super) struct TextDocBuilder {
    blocks: Vec<TextBlock>,
    spans: usize,
    bytes: usize,
    lines: usize,
    actions: usize,
    images: usize,
}

impl TextDocBuilder {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub(super) fn push_block(&mut self, kind: BlockKind, raw_spans: Vec<TextSpan>) -> bool {
        if matches!(kind, BlockKind::Image) || self.blocks.len() >= MAX_BLOCKS {
            return false;
        }
        let mut accepted = Vec::with_capacity(raw_spans.len());
        let mut extra_lines = 1usize; // host counts 1 line per block + embedded '\n'
        for mut span in raw_spans {
            if self.spans + accepted.len() >= MAX_SPANS {
                break;
            }
            if span.image.is_some() {
                continue;
            }
            if span.style.accent && span.style.muted {
                span.style.muted = false;
            }
            // Strip any Seek action defensively (plugin has no `control_playback`).
            if matches!(span.action, Some(TextAction::Seek { .. })) {
                span.action = None;
            }
            let remaining = MAX_BYTES.saturating_sub(self.bytes);
            if remaining == 0 {
                break;
            }
            span.text = clean_text(&span.text, remaining);
            if span.text.is_empty() {
                continue;
            }
            // Validate action or degrade to plain accented span.
            let mut action_bytes = 0usize;
            if let Some(action) = &span.action {
                let valid = !span.text.trim().is_empty()
                    && self.actions < MAX_ACTIONS
                    && match action {
                        TextAction::Link { url } => valid_http_url(url),
                        TextAction::Plugin { action_id } => {
                            iris_plugin_sdk::api::is_valid_id(action_id)
                        }
                        TextAction::Seek { .. } => false,
                    };
                if valid {
                    action_bytes = match action {
                        TextAction::Link { url } => url.len(),
                        TextAction::Plugin { action_id } => action_id.len(),
                        TextAction::Seek { .. } => 0,
                    };
                } else {
                    span.action = None;
                }
            }
            let span_bytes = span.text.len() + action_bytes;
            if self.bytes + span_bytes > MAX_BYTES {
                if span.action.is_some() && self.bytes + span.text.len() <= MAX_BYTES {
                    span.action = None;
                    action_bytes = 0;
                } else {
                    break;
                }
            }
            let newlines = span.text.matches('\n').count();
            if self.lines + extra_lines + newlines > MAX_LINES {
                break;
            }
            extra_lines += newlines;
            self.bytes += span.text.len() + action_bytes;
            if span.action.is_some() {
                self.actions += 1;
            }
            accepted.push(span);
        }
        if accepted.is_empty() || self.lines + extra_lines > MAX_LINES {
            return false;
        }
        self.spans += accepted.len();
        self.lines += extra_lines;
        self.blocks.push(TextBlock {
            kind,
            spans: accepted,
        });
        true
    }

    pub(super) fn push_paragraph_text(&mut self, text: &str, style: SpanStyle) -> bool {
        self.push_block(
            BlockKind::Paragraph,
            vec![TextSpan {
                text: text.to_owned(),
                style,
                ..Default::default()
            }],
        )
    }

    pub(super) fn push_heading(&mut self, level: u8, text: &str) -> bool {
        self.push_block(
            BlockKind::Heading {
                level: level.clamp(1, 6),
            },
            vec![TextSpan {
                text: text.to_owned(),
                style: bold_style(),
                ..Default::default()
            }],
        )
    }

    /// Pushes a host-valid `BlockKind::Image` (single span, clamped 8..=640 × 8..=480,
    /// non-empty single-line alt text, http/https URL).
    pub(super) fn push_image(
        &mut self,
        url: &str,
        alt: &str,
        width: f64,
        height: f64,
        max_w: u16,
        max_h: u16,
    ) -> bool {
        if self.blocks.len() >= MAX_BLOCKS
            || self.spans >= MAX_SPANS
            || self.images >= MAX_IMAGES
            || self.lines + 1 > MAX_LINES
            || !valid_http_url(url)
        {
            return false;
        }
        let mut alt_clean = clean_line(alt, MAX_ALT_BYTES);
        if alt_clean.is_empty() {
            alt_clean = "图片".to_owned();
        }
        let cost = alt_clean.len() + url.len();
        if self.bytes + cost > MAX_BYTES {
            return false;
        }
        let (w, h) = fit_image_box(width, height, max_w, max_h);
        self.bytes += cost;
        self.spans += 1;
        self.lines += 1;
        self.images += 1;
        self.blocks.push(TextBlock {
            kind: BlockKind::Image,
            spans: vec![TextSpan {
                text: alt_clean,
                style: SpanStyle::default(),
                image: Some(InlineImage {
                    url: url.to_owned(),
                    width: w,
                    height: h,
                }),
                action: None,
            }],
        });
        true
    }

    pub(super) fn build(self) -> TextContent {
        TextContent::Blocks {
            blocks: self.blocks,
        }
    }
}

/// One token produced by scanning free text for URLs, `@mentions`, and timestamps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InlineToken<'a> {
    Plain(&'a str),
    Url(&'a str),
    Mention(&'a str),
    Timestamp(&'a str),
}

/// Splits `text` into plain text, URLs, `@mentions`, and `MM:SS`/`HH:MM:SS` timestamps.
/// Every byte of `text` is preserved in order across the returned tokens.
pub(super) fn tokenize_inline<'a>(
    text: &'a str,
    known_members: &[String],
    detect_mentions: bool,
) -> Vec<InlineToken<'a>> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut plain_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let rest = &text[i..];
        // 1. http:// or https:// URL
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = scan_url_end(rest);
            let candidate = &rest[..end];
            if valid_http_url(candidate) {
                if i > plain_start {
                    out.push(InlineToken::Plain(&text[plain_start..i]));
                }
                out.push(InlineToken::Url(candidate));
                i += end;
                plain_start = i;
                continue;
            }
        }
        // 2. @mention (known member names first, then generic @handle / "回复 @xxx :")
        if detect_mentions
            && bytes[i] == b'@'
            && is_mention_boundary(text, i)
            && let Some(len) = match_mention(rest, known_members)
        {
            if i > plain_start {
                out.push(InlineToken::Plain(&text[plain_start..i]));
            }
            out.push(InlineToken::Mention(&rest[..len]));
            i += len;
            plain_start = i;
            continue;
        }
        // 3. Standalone MM:SS or HH:MM:SS timestamp (plain accent only, never Seek)
        if bytes[i].is_ascii_digit()
            && is_timestamp_boundary_before(text, i)
            && let Some(len) = match_timestamp(rest)
        {
            if i > plain_start {
                out.push(InlineToken::Plain(&text[plain_start..i]));
            }
            out.push(InlineToken::Timestamp(&rest[..len]));
            i += len;
            plain_start = i;
            continue;
        }
        let step = rest.chars().next().map_or(1, char::len_utf8);
        i += step;
    }
    if plain_start < bytes.len() {
        out.push(InlineToken::Plain(&text[plain_start..]));
    }
    out
}

/// Converts inline tokens into styled `TextSpan`s.
pub(super) fn tokens_to_spans(
    tokens: Vec<InlineToken<'_>>,
    clickable_links: bool,
) -> Vec<TextSpan> {
    tokens
        .into_iter()
        .filter(|t| !matches!(t, InlineToken::Plain("")))
        .map(|tok| match tok {
            InlineToken::Plain(s) => TextSpan::new(s),
            InlineToken::Mention(s) | InlineToken::Timestamp(s) => TextSpan {
                text: s.to_owned(),
                style: accent_style(),
                ..Default::default()
            },
            InlineToken::Url(u) => TextSpan {
                text: u.to_owned(),
                style: if clickable_links {
                    link_style()
                } else {
                    accent_style()
                },
                image: None,
                action: clickable_links.then(|| TextAction::Link { url: u.to_owned() }),
            },
        })
        .collect()
}

fn scan_url_end(rest: &str) -> usize {
    let mut end = 0usize;
    for (idx, ch) in rest.char_indices() {
        if !ch.is_ascii()
            || ch.is_ascii_whitespace()
            || ch.is_ascii_control()
            || matches!(ch, '<' | '>' | '"' | '\'' | '\\' | '`' | '[' | ']')
        {
            break;
        }
        end = idx + ch.len_utf8();
    }
    // Trim trailing sentence punctuation unless parentheses balance inside the URL.
    let bytes = rest.as_bytes();
    while end > 0 {
        let last = bytes[end - 1];
        if matches!(last, b'.' | b',' | b';' | b':' | b'!' | b'?' | b'}') {
            end -= 1;
        } else if last == b')' {
            let open = bytes[..end].iter().filter(|&&b| b == b'(').count();
            let close = bytes[..end].iter().filter(|&&b| b == b')').count();
            if close > open {
                end -= 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    end
}

fn is_mention_boundary(text: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    match text[..idx].chars().next_back() {
        None => true,
        // Avoid highlighting email addresses like `foo@bar.com`.
        Some(c) => !c.is_ascii_alphanumeric() && c != '.' && c != '_' && c != '-',
    }
}

fn match_mention(rest: &str, known_members: &[String]) -> Option<usize> {
    let after_at = rest.strip_prefix('@')?;
    // Prefer exact known member names (sorted longest-first by caller).
    for name in known_members {
        if !name.is_empty() && after_at.starts_with(name.as_str()) {
            return Some(1 + name.len());
        }
    }
    // Generic `@handle` (covers renamed users in `回复 @oldname :text`).
    let mut len = 0usize;
    for (idx, ch) in after_at.char_indices() {
        if ch.is_whitespace()
            || ch.is_control()
            || matches!(
                ch,
                ':' | '：'
                    | ','
                    | '，'
                    | '。'
                    | '!'
                    | '！'
                    | '?'
                    | '？'
                    | ';'
                    | '；'
                    | '('
                    | ')'
                    | '（'
                    | '）'
                    | '['
                    | ']'
                    | '【'
                    | '】'
                    | '/'
                    | '@'
            )
        {
            break;
        }
        len = idx + ch.len_utf8();
        if len >= 64 {
            break;
        }
    }
    (len > 0).then_some(1 + len)
}

fn is_timestamp_boundary_before(text: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    match text[..idx].chars().next_back() {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric() && c != ':' && c != '.',
    }
}

fn match_timestamp(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let d1_end = bytes
        .iter()
        .take(3)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if !(1..=2).contains(&d1_end) || bytes.get(d1_end) != Some(&b':') {
        return None;
    }
    let b2 = d1_end + 1;
    if bytes.len() < b2 + 2 || !bytes[b2].is_ascii_digit() || !bytes[b2 + 1].is_ascii_digit() {
        return None;
    }
    let mut end = b2 + 2;
    let first: u32 = rest[..d1_end].parse().ok()?;
    let second: u32 = rest[b2..b2 + 2].parse().ok()?;
    let valid = if bytes.get(end) == Some(&b':') {
        let b3 = end + 1;
        if bytes.len() < b3 + 2 || !bytes[b3].is_ascii_digit() || !bytes[b3 + 1].is_ascii_digit() {
            return None;
        }
        let third: u32 = rest[b3..b3 + 2].parse().ok()?;
        end = b3 + 2;
        first <= 99 && second < 60 && third < 60
    } else {
        first <= 99 && second < 60
    };
    if !valid {
        return None;
    }
    // Must end on a boundary (not `01:234` or `01:23.5` or `01:23x`).
    if let Some(next) = rest[end..].chars().next()
        && (next.is_ascii_alphanumeric() || next == ':' || next == '.')
    {
        return None;
    }
    Some(end)
}
