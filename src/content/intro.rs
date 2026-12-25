//! 简介 parsing (UGC `view/detail` or cached `view`, PGC `pgc/view/web/season`,
//! Cheese `pugv/view/web/season/v2`) and its host-safe `RichText` rendering.

use super::{
    api_ok, clean_line, clean_text, fit_image_box, image_url, json_u64,
    text::{
        InlineToken, TextDocBuilder, accent_style, bold_style, link_style, muted_style,
        tokenize_inline, tokens_to_spans,
    },
    valid_http_url,
};
use iris_plugin_sdk::{
    api::{
        Widget,
        content::{BlockKind, SpanStyle, TextAction, TextContent, TextSpan},
    },
    serde_json::Value,
};

const MAX_TAGS: usize = 24;
const MAX_INTRO_IMAGES: usize = 16;
const MAX_DESC_BYTES: usize = 4096;

/// A named person (UP主 / staff / Cheese teacher).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntroPerson {
    pub mid: u64,
    pub name: String,
    /// Role label, e.g. "UP主", "参演"; empty for the plain owner.
    pub role: String,
}

/// An intro image (Cheese `brief.img[]`), rendered as an `InlineImage` clamped to host limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntroImage {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// One `desc_v2` segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DescSegment {
    Text(String),
    /// `type=2` @mention (`biz_id` = mid). Rendered as accent text (no action).
    Mention {
        name: String,
        mid: u64,
    },
    /// A URL found in the description. Rendered as accent text or `TextAction::Link`.
    Link {
        text: String,
        url: String,
    },
}

/// Normalized 简介 of the playing UGC video / PGC episode / Cheese lesson.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoIntro {
    pub title: String,
    /// Secondary title (PGC long_title, Cheese subtitle).
    pub subtitle: Option<String>,
    pub owner: Option<IntroPerson>,
    pub staff: Vec<IntroPerson>,
    /// Display-ready `(label, value)` pairs, e.g. `("播放", "12.3万")`.
    pub stats: Vec<(String, String)>,
    /// Publish time (unix seconds) when known.
    pub pubdate: Option<i64>,
    pub tags: Vec<String>,
    pub desc: Vec<DescSegment>,
    /// Extra one-line notes: honors, `argue_info.argue_msg`, PGC rating/actors,
    /// Cheese release_info/faq/purchase notes.
    pub notes: Vec<String>,
    pub images: Vec<IntroImage>,
}

pub(super) fn format_count(n: u64) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿", n as f64 / 100_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

/// Formats unix seconds as `YYYY-MM-DD` in China Standard Time (UTC+8).
fn format_cst_date(ts: i64) -> Option<String> {
    if ts <= 0 {
        return None;
    }
    let secs = ts.checked_add(8 * 3600)?;
    let days = secs.div_euclid(86_400);
    // Howard Hinnant's civil_from_days algorithm (exact proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

fn push_stat(stats: &mut Vec<(String, String)>, obj: &Value, key: &str, label: &str) {
    if let Some(v) = obj.get(key)
        && (v.is_number() || v.is_string())
    {
        let n = json_u64(Some(v));
        stats.push((label.to_owned(), format_count(n)));
    }
}

fn push_desc_text(out: &mut Vec<DescSegment>, raw: &str, rich_links: Option<&Value>) {
    let cleaned = clean_text(raw, MAX_DESC_BYTES);
    if cleaned.is_empty() {
        return;
    }
    let rich_map = rich_links.and_then(Value::as_object);
    for tok in tokenize_inline(&cleaned, &[], false) {
        match tok {
            InlineToken::Url(u) => {
                let title = rich_map
                    .and_then(|m| m.get(u))
                    .and_then(|entry| entry.get("title"))
                    .and_then(Value::as_str)
                    .map(|t| clean_line(t, 128))
                    .filter(|t| !t.is_empty());
                out.push(DescSegment::Link {
                    text: title.unwrap_or_else(|| u.to_owned()),
                    url: u.to_owned(),
                });
            }
            InlineToken::Plain(s) | InlineToken::Mention(s) | InlineToken::Timestamp(s) => {
                if let Some(DescSegment::Text(prev)) = out.last_mut() {
                    prev.push_str(s);
                } else {
                    out.push(DescSegment::Text(s.to_owned()));
                }
            }
        }
    }
}

fn push_unique_tag(tags: &mut Vec<String>, raw: &str) {
    if tags.len() >= MAX_TAGS {
        return;
    }
    let name = clean_line(raw, 64);
    if !name.is_empty() && !tags.iter().any(|t| t == &name) {
        tags.push(name);
    }
}

fn strip_html_breaks(raw: &str) -> String {
    raw.replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace(['\u{00A0}', '\u{2006}'], " ")
}

/// Parses the `data` envelope of `view/detail` (code must be 0).
/// Also accepts a plain `/x/web-interface/view` envelope (where `View` fields sit
/// directly under `data`) so callers can populate intro synchronously from `view_cache`.
pub fn parse_view_detail(json: &Value) -> Result<VideoIntro, String> {
    api_ok(json)?;
    let data = json
        .get("data")
        .filter(|v| v.is_object())
        .ok_or("视频简介数据为空")?;
    let view = data.get("View").filter(|v| v.is_object()).unwrap_or(data);

    let title = clean_line(view.get("title").and_then(Value::as_str).unwrap_or(""), 256);

    let owner = view
        .get("owner")
        .filter(|o| o.is_object())
        .or_else(|| data.pointer("/Card/card").filter(|o| o.is_object()))
        .and_then(|o| {
            let name = clean_line(o.get("name").and_then(Value::as_str).unwrap_or(""), 128);
            if name.is_empty() {
                None
            } else {
                Some(IntroPerson {
                    mid: json_u64(o.get("mid")),
                    name,
                    role: String::new(),
                })
            }
        });

    let mut staff = Vec::new();
    if let Some(list) = view.get("staff").and_then(Value::as_array) {
        for member in list {
            let name = clean_line(
                member.get("name").and_then(Value::as_str).unwrap_or(""),
                128,
            );
            if name.is_empty() {
                continue;
            }
            let mid = json_u64(member.get("mid"));
            let role = clean_line(
                member.get("title").and_then(Value::as_str).unwrap_or(""),
                64,
            );
            if !staff
                .iter()
                .any(|p: &IntroPerson| (mid != 0 && p.mid == mid) || p.name == name)
            {
                staff.push(IntroPerson { mid, name, role });
            }
        }
    }

    let mut stats = Vec::new();
    if let Some(stat) = view.get("stat").filter(|s| s.is_object()) {
        push_stat(&mut stats, stat, "view", "播放");
        push_stat(&mut stats, stat, "danmaku", "弹幕");
        push_stat(&mut stats, stat, "like", "点赞");
        push_stat(&mut stats, stat, "coin", "投币");
        push_stat(&mut stats, stat, "favorite", "收藏");
        push_stat(&mut stats, stat, "share", "分享");
        push_stat(&mut stats, stat, "reply", "评论");
    }

    let pubdate = view
        .get("pubdate")
        .and_then(Value::as_i64)
        .filter(|&t| t > 0);

    let mut tags = Vec::new();
    if let Some(list) = data.get("Tags").and_then(Value::as_array) {
        for tag in list {
            if let Some(name) = tag.get("tag_name").and_then(Value::as_str) {
                push_unique_tag(&mut tags, name);
            }
        }
    }
    if tags.is_empty() {
        for key in ["tname_v2", "tname"] {
            if let Some(name) = view.get(key).and_then(Value::as_str) {
                push_unique_tag(&mut tags, name);
            }
        }
    }

    let mut desc = Vec::new();
    if let Some(list) = view
        .get("desc_v2")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        for seg in list {
            let raw = seg.get("raw_text").and_then(Value::as_str).unwrap_or("");
            let seg_type = seg.get("type").and_then(Value::as_i64).unwrap_or(1);
            if seg_type == 2 {
                let name = clean_line(raw, 128);
                if !name.is_empty() {
                    desc.push(DescSegment::Mention {
                        name,
                        mid: json_u64(seg.get("biz_id")),
                    });
                }
            } else {
                push_desc_text(&mut desc, raw, seg.get("rich_link"));
            }
        }
    }
    if desc.is_empty()
        && let Some(raw) = view.get("desc").and_then(Value::as_str)
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            push_desc_text(&mut desc, trimmed, None);
        }
    }

    let mut notes = Vec::new();
    if view.pointer("/rights/no_reprint").and_then(Value::as_i64) == Some(1) {
        notes.push("未经作者授权，禁止转载".to_owned());
    } else if view.get("copyright").and_then(Value::as_i64) == Some(2) {
        notes.push("转载视频".to_owned());
    }
    if let Some(honors) = view.pointer("/honor_reply/honor").and_then(Value::as_array) {
        for h in honors {
            let d = clean_line(h.get("desc").and_then(Value::as_str).unwrap_or(""), 128);
            if !d.is_empty() && !notes.contains(&d) {
                notes.push(d);
            }
        }
    }
    if let Some(msg) = view
        .pointer("/argue_info/argue_msg")
        .and_then(Value::as_str)
    {
        let cleaned = clean_line(msg, 256);
        if !cleaned.is_empty() {
            notes.push(cleaned);
        }
    }
    if let Some(dyn_text) = view.get("dynamic").and_then(Value::as_str) {
        let cleaned = clean_line(dyn_text, 256);
        let plain_desc = view
            .get("desc")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !cleaned.is_empty() && cleaned != plain_desc {
            notes.push(format!("动态：{cleaned}"));
        }
    }

    if title.is_empty() && owner.is_none() && desc.is_empty() {
        return Err("视频简介缺少有效内容".to_owned());
    }

    Ok(VideoIntro {
        title,
        subtitle: None,
        owner,
        staff,
        stats,
        pubdate,
        tags,
        desc,
        notes,
        images: Vec::new(),
    })
}

fn find_pgc_episode(root: &Value, ep_id: u64) -> Option<&Value> {
    let matches =
        |ep: &&Value| json_u64(ep.get("id")) == ep_id || json_u64(ep.get("ep_id")) == ep_id;
    if let Some(found) = root
        .get("episodes")
        .and_then(Value::as_array)
        .and_then(|eps| eps.iter().find(matches))
    {
        return Some(found);
    }
    root.get("section")
        .and_then(Value::as_array)
        .and_then(|secs| {
            secs.iter().find_map(|sec| {
                sec.get("episodes")
                    .and_then(Value::as_array)
                    .and_then(|eps| eps.iter().find(matches))
            })
        })
}

/// Builds the intro from a `pgc/view/web/season` `result` envelope, focused on `ep_id`.
pub fn intro_from_pgc_season(json: &Value, ep_id: Option<u64>) -> Result<VideoIntro, String> {
    api_ok(json)?;
    let root = json
        .get("result")
        .or_else(|| json.get("data"))
        .filter(|v| v.is_object())
        .ok_or("番剧简介数据为空")?;

    let title = clean_line(
        root.get("season_title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| root.get("title").and_then(Value::as_str))
            .unwrap_or(""),
        256,
    );
    if title.is_empty() {
        return Err("番剧简介缺少标题".to_owned());
    }

    let focused = ep_id
        .filter(|&id| id > 0)
        .and_then(|id| find_pgc_episode(root, id));
    let subtitle = focused
        .and_then(|ep| {
            let show = clean_line(
                ep.get("show_title").and_then(Value::as_str).unwrap_or(""),
                160,
            );
            if !show.is_empty() {
                return Some(show);
            }
            let long = clean_line(
                ep.get("long_title").and_then(Value::as_str).unwrap_or(""),
                160,
            );
            let short = clean_line(ep.get("title").and_then(Value::as_str).unwrap_or(""), 64);
            match (short.is_empty(), long.is_empty()) {
                (false, false) => Some(format!("{short} · {long}")),
                (true, false) => Some(long),
                (false, true) => Some(short),
                (true, true) => None,
            }
        })
        .or_else(|| {
            let desc = clean_line(
                root.pointer("/new_ep/desc")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                128,
            );
            (!desc.is_empty()).then_some(desc)
        });

    let owner = root.get("up_info").filter(|o| o.is_object()).and_then(|o| {
        let name = clean_line(o.get("uname").and_then(Value::as_str).unwrap_or(""), 128);
        (!name.is_empty()).then(|| IntroPerson {
            mid: json_u64(o.get("mid")),
            name,
            role: String::new(),
        })
    });

    let mut stats = Vec::new();
    if let Some(stat) = root.get("stat").filter(|s| s.is_object()) {
        push_stat(&mut stats, stat, "views", "播放");
        push_stat(&mut stats, stat, "favorites", "追番");
        push_stat(&mut stats, stat, "danmakus", "弹幕");
        push_stat(&mut stats, stat, "likes", "点赞");
        push_stat(&mut stats, stat, "coins", "投币");
        push_stat(&mut stats, stat, "reply", "评论");
    }

    let pubdate = focused
        .and_then(|ep| ep.get("pub_time").and_then(Value::as_i64))
        .filter(|&t| t > 0);

    let mut tags = Vec::new();
    if let Some(styles) = root.get("styles").and_then(Value::as_array) {
        for style in styles {
            if let Some(s) = style.as_str() {
                push_unique_tag(&mut tags, s);
            }
        }
    }

    let mut desc = Vec::new();
    if let Some(eval) = root.get("evaluate").and_then(Value::as_str) {
        let trimmed = eval.trim();
        if !trimmed.is_empty() {
            push_desc_text(&mut desc, trimmed, None);
        }
    }

    let mut notes = Vec::new();
    if let Some(score) = root
        .pointer("/rating/score")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
    {
        let count = json_u64(root.pointer("/rating/count"));
        if count > 0 {
            notes.push(format!("评分 {score:.1}（{}人评）", format_count(count)));
        } else {
            notes.push(format!("评分 {score:.1}"));
        }
    }
    let pub_show = clean_line(
        root.pointer("/publish/pub_time_show")
            .and_then(Value::as_str)
            .unwrap_or(""),
        64,
    );
    let ep_status = clean_line(
        root.pointer("/new_ep/desc")
            .and_then(Value::as_str)
            .unwrap_or(""),
        64,
    );
    let is_finish = root.pointer("/publish/is_finish").and_then(Value::as_i64) == Some(1);
    let finish_text = if !ep_status.is_empty() {
        ep_status
    } else if is_finish {
        "已完结".to_owned()
    } else {
        String::new()
    };
    match (pub_show.is_empty(), finish_text.is_empty()) {
        (false, false) => notes.push(format!("{pub_show} · {finish_text}")),
        (false, true) => notes.push(pub_show),
        (true, false) => notes.push(finish_text),
        (true, true) => {}
    }

    // PGC `actors` and `staff` are newline-separated strings in live API responses.
    for (field, label) in [("actors", "声优"), ("staff", "制作")] {
        if let Some(raw) = root.get(field).and_then(Value::as_str) {
            let joined: Vec<String> = raw
                .lines()
                .map(|l| clean_line(l, 128))
                .filter(|l| !l.is_empty())
                .collect();
            if !joined.is_empty() {
                let text = clean_line(&joined.join(" / "), 512);
                notes.push(format!("{label}：{text}"));
            }
        }
    }

    Ok(VideoIntro {
        title,
        subtitle,
        owner,
        staff: Vec::new(),
        stats,
        pubdate,
        tags,
        desc,
        notes,
        images: Vec::new(),
    })
}

fn find_cheese_episode(data: &Value, ep_id: u64) -> Option<&Value> {
    let matches = |ep: &&Value| json_u64(ep.get("id")) == ep_id;
    if let Some(secs) = data.get("sections").and_then(Value::as_array) {
        for sec in secs {
            if let Some(found) = sec
                .get("episodes")
                .and_then(Value::as_array)
                .and_then(|eps| eps.iter().find(matches))
            {
                return Some(found);
            }
        }
    }
    data.get("episodes")
        .and_then(Value::as_array)
        .and_then(|eps| eps.iter().find(matches))
}

/// Builds the intro from a `pugv/view/web/season/v2` `data` envelope, focused on `ep_id`.
pub fn intro_from_cheese_season(json: &Value, ep_id: Option<u64>) -> Result<VideoIntro, String> {
    api_ok(json)?;
    let data = json
        .get("data")
        .or_else(|| json.get("result"))
        .filter(|v| v.is_object())
        .ok_or("课程简介数据为空")?;

    let title = clean_line(data.get("title").and_then(Value::as_str).unwrap_or(""), 256);
    if title.is_empty() {
        return Err("课程简介缺少标题".to_owned());
    }

    let focused = ep_id
        .filter(|&id| id > 0)
        .and_then(|id| find_cheese_episode(data, id));

    let raw_sub = clean_line(
        data.get("subtitle").and_then(Value::as_str).unwrap_or(""),
        256,
    );
    let ep_title = focused
        .and_then(|ep| ep.get("title").and_then(Value::as_str))
        .map(|s| clean_line(s, 200))
        .filter(|s| !s.is_empty());
    let subtitle = if !raw_sub.is_empty() {
        Some(raw_sub)
    } else {
        ep_title.clone()
    };

    let owner = data.get("up_info").filter(|o| o.is_object()).and_then(|o| {
        let name = clean_line(o.get("uname").and_then(Value::as_str).unwrap_or(""), 128);
        (!name.is_empty()).then(|| IntroPerson {
            mid: json_u64(o.get("mid")),
            name,
            role: "讲师".to_owned(),
        })
    });

    let mut staff = Vec::new();
    if let Some(coops) = data.get("cooperators").and_then(Value::as_array) {
        for c in coops {
            let mid = json_u64(c.get("mid"));
            let name = clean_line(
                c.get("nick_name").and_then(Value::as_str).unwrap_or(""),
                128,
            );
            if name.is_empty() || owner.as_ref().is_some_and(|o| o.mid != 0 && o.mid == mid) {
                continue;
            }
            let role = clean_line(c.get("role").and_then(Value::as_str).unwrap_or(""), 64);
            if !staff.iter().any(|p: &IntroPerson| p.name == name) {
                staff.push(IntroPerson { mid, name, role });
            }
        }
    }

    let mut stats = Vec::new();
    if let Some(stat) = data.get("stat").filter(|s| s.is_object()) {
        let play_desc = clean_line(
            stat.get("play_desc").and_then(Value::as_str).unwrap_or(""),
            64,
        );
        if !play_desc.is_empty() {
            let val = play_desc.trim_end_matches("播放").trim();
            stats.push((
                "播放".to_owned(),
                if val.is_empty() {
                    play_desc
                } else {
                    val.to_owned()
                },
            ));
        } else {
            push_stat(&mut stats, stat, "play", "播放");
        }
        push_stat(&mut stats, stat, "fav", "收藏");
        push_stat(&mut stats, stat, "share", "分享");
    }
    let follower = json_u64(data.pointer("/up_info/follower"));
    if follower > 0 {
        stats.push(("讲师粉丝".to_owned(), format_count(follower)));
    }

    let pubdate = focused
        .and_then(|ep| ep.get("release_date").and_then(Value::as_i64))
        .filter(|&t| t > 0);

    let mut tags = Vec::new();
    if let Some(rank) = data
        .pointer("/season_hot_rank/hot_rank_message")
        .and_then(Value::as_str)
    {
        push_unique_tag(&mut tags, rank);
    }
    if let Some(points) = data.get("sell_points").and_then(Value::as_array) {
        for pt in points {
            if let Some(t) = pt.get("tag_title").and_then(Value::as_str) {
                push_unique_tag(&mut tags, t);
            }
        }
    }

    let mut desc_parts = Vec::new();
    if let Some(brief) = data.pointer("/up_info/brief").and_then(Value::as_str) {
        let b = clean_text(brief.trim(), 512);
        if !b.is_empty() {
            desc_parts.push(format!("讲师简介：{b}"));
        }
    }
    if let Some(brief_text) = data.pointer("/brief/content").and_then(Value::as_str) {
        let b = clean_text(brief_text.trim(), 1024);
        if !b.is_empty() {
            desc_parts.push(b);
        }
    }
    if let Some(points) = data.get("sell_points").and_then(Value::as_array) {
        for pt in points {
            let t = clean_line(
                pt.get("tag_title").and_then(Value::as_str).unwrap_or(""),
                64,
            );
            let d = clean_line(
                pt.get("tag_detail").and_then(Value::as_str).unwrap_or(""),
                256,
            );
            if !t.is_empty() && !d.is_empty() {
                desc_parts.push(format!("· {t}：{d}"));
            }
        }
    }
    if let Some(cc) = data.get("course_content").and_then(Value::as_str) {
        let c = clean_line(cc, 256);
        if !c.is_empty() {
            desc_parts.push(c);
        }
    }
    let mut desc = Vec::new();
    if !desc_parts.is_empty() {
        push_desc_text(&mut desc, &desc_parts.join("\n"), None);
    }

    let mut notes = Vec::new();
    if let Some(ep_t) = ep_title
        && subtitle.as_deref() != Some(ep_t.as_str())
    {
        notes.push(format!("当前课时：{ep_t}"));
    }
    let rel = clean_line(
        data.get("release_info")
            .and_then(Value::as_str)
            .unwrap_or(""),
        128,
    );
    let expiry = clean_line(
        data.get("expiry_info_content")
            .and_then(Value::as_str)
            .unwrap_or(""),
        64,
    );
    match (rel.is_empty(), expiry.is_empty()) {
        (false, false) => notes.push(format!("{rel} · {expiry}")),
        (false, true) => notes.push(rel),
        (true, false) => notes.push(expiry),
        (true, true) => {}
    }
    if let Some(pay) = data
        .pointer("/payment/discount_desc")
        .or_else(|| data.pointer("/payment/pay_shade"))
        .and_then(Value::as_str)
    {
        let p = clean_line(&strip_html_breaks(pay), 128);
        if !p.is_empty() {
            notes.push(p);
        }
    }
    if let Some(purchase) = data
        .pointer("/purchase_note/content")
        .and_then(Value::as_str)
    {
        let p = clean_line(&strip_html_breaks(purchase), 512);
        if !p.is_empty() {
            notes.push(format!("购买须知：{p}"));
        }
    }
    if let Some(faq) = data.pointer("/faq/content").and_then(Value::as_str) {
        let f = clean_text(strip_html_breaks(faq).trim(), 768);
        if !f.is_empty() {
            notes.push(format!("常见问题：\n{f}"));
        }
    } else if let Some(items) = data.pointer("/faq1/items").and_then(Value::as_array) {
        let lines: Vec<String> = items
            .iter()
            .filter_map(|item| {
                let q = clean_line(
                    item.get("question").and_then(Value::as_str).unwrap_or(""),
                    128,
                );
                let a = clean_line(
                    item.get("answer").and_then(Value::as_str).unwrap_or(""),
                    256,
                );
                (!q.is_empty() && !a.is_empty()).then(|| format!("Q：{q} A：{a}"))
            })
            .take(4)
            .collect();
        if !lines.is_empty() {
            notes.push(format!("常见问题：\n{}", lines.join("\n")));
        }
    }

    let mut images = Vec::new();
    if let Some(imgs) = data.pointer("/brief/img").and_then(Value::as_array) {
        for item in imgs.iter().take(MAX_INTRO_IMAGES) {
            let Some(url) = item.get("url").and_then(Value::as_str).and_then(image_url) else {
                continue;
            };
            let ar = item
                .get("aspect_ratio")
                .and_then(Value::as_f64)
                .filter(|r| r.is_finite() && *r > 0.05 && *r < 20.0)
                .unwrap_or(1.5);
            let (w, h) = fit_image_box(320.0, 320.0 / ar, 320, 480);
            images.push(IntroImage {
                url,
                width: u32::from(w),
                height: u32::from(h),
            });
        }
    }

    Ok(VideoIntro {
        title,
        subtitle,
        owner,
        staff,
        stats,
        pubdate,
        tags,
        desc,
        notes,
        images,
    })
}

/// Structured text for the intro (`TextContent::Blocks`), strictly within host RichText limits.
pub fn intro_text(intro: &VideoIntro) -> TextContent {
    let mut doc = TextDocBuilder::new();

    if !intro.title.is_empty() {
        doc.push_heading(2, &intro.title);
    }
    if let Some(sub) = intro.subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
        doc.push_paragraph_text(sub, muted_style());
    }

    // Author / staff + publish date line.
    let mut meta_spans = Vec::new();
    let mut people: Vec<&IntroPerson> = Vec::new();
    if let Some(owner) = &intro.owner {
        let in_staff = intro
            .staff
            .iter()
            .any(|p| (owner.mid != 0 && p.mid == owner.mid) || p.name == owner.name);
        if !in_staff {
            people.push(owner);
        }
    }
    people.extend(intro.staff.iter());
    for (idx, person) in people.iter().enumerate() {
        if idx > 0 {
            meta_spans.push(TextSpan {
                text: " · ".to_owned(),
                style: muted_style(),
                ..Default::default()
            });
        }
        let prefix = if person.role.is_empty() {
            if idx == 0 && intro.staff.is_empty() {
                "UP：".to_owned()
            } else {
                String::new()
            }
        } else {
            format!("{} ", person.role)
        };
        if !prefix.is_empty() {
            meta_spans.push(TextSpan {
                text: prefix,
                style: muted_style(),
                ..Default::default()
            });
        }
        meta_spans.push(TextSpan {
            text: person.name.clone(),
            style: bold_style(),
            ..Default::default()
        });
    }
    if let Some(date) = intro.pubdate.and_then(format_cst_date) {
        if !meta_spans.is_empty() {
            meta_spans.push(TextSpan {
                text: " · ".to_owned(),
                style: muted_style(),
                ..Default::default()
            });
        }
        meta_spans.push(TextSpan {
            text: format!("发布于 {date}"),
            style: muted_style(),
            ..Default::default()
        });
    }
    if !meta_spans.is_empty() {
        doc.push_block(BlockKind::Paragraph, meta_spans);
    }

    // Stats line.
    if !intro.stats.is_empty() {
        let mut spans = Vec::new();
        for (idx, (label, value)) in intro.stats.iter().enumerate() {
            if idx > 0 {
                spans.push(TextSpan {
                    text: " · ".to_owned(),
                    style: muted_style(),
                    ..Default::default()
                });
            }
            spans.push(TextSpan {
                text: format!("{label} "),
                style: muted_style(),
                ..Default::default()
            });
            spans.push(TextSpan {
                text: value.clone(),
                style: bold_style(),
                ..Default::default()
            });
        }
        doc.push_block(BlockKind::Paragraph, spans);
    }

    // Tags line.
    if !intro.tags.is_empty() {
        let mut spans = Vec::new();
        for (idx, tag) in intro.tags.iter().enumerate() {
            if idx > 0 {
                spans.push(TextSpan::new("  "));
            }
            spans.push(TextSpan {
                text: format!("#{tag}"),
                style: accent_style(),
                ..Default::default()
            });
        }
        doc.push_block(BlockKind::Paragraph, spans);
    }

    // Description (`desc_v2` mentions as accent spans, URLs as Link actions, timestamps as plain accent).
    if !intro.desc.is_empty() {
        let mut spans = Vec::new();
        for seg in &intro.desc {
            match seg {
                DescSegment::Text(t) => {
                    let tokens = tokenize_inline(t, &[], false);
                    spans.extend(tokens_to_spans(tokens, true));
                }
                DescSegment::Mention { name, .. } => {
                    let clean_name = name.trim_start_matches('@');
                    if !clean_name.is_empty() {
                        spans.push(TextSpan {
                            text: format!("@{clean_name}"),
                            style: accent_style(),
                            ..Default::default()
                        });
                    }
                }
                DescSegment::Link { text, url } => {
                    let display = if text.trim().is_empty() { url } else { text };
                    if valid_http_url(url) {
                        spans.push(TextSpan {
                            text: display.to_owned(),
                            style: link_style(),
                            image: None,
                            action: Some(TextAction::Link { url: url.clone() }),
                        });
                    } else {
                        spans.push(TextSpan {
                            text: display.to_owned(),
                            style: accent_style(),
                            ..Default::default()
                        });
                    }
                }
            }
        }
        doc.push_block(BlockKind::Paragraph, spans);
    }

    // Notes (honors, argue_msg, PGC rating/actors/staff, Cheese release_info/purchase/faq).
    for note in &intro.notes {
        if !note.trim().is_empty() {
            doc.push_block(
                BlockKind::Quote,
                vec![TextSpan {
                    text: note.clone(),
                    style: muted_style(),
                    ..Default::default()
                }],
            );
        }
    }

    // Brief images (Cheese `brief.img[]`).
    for (idx, img) in intro.images.iter().enumerate() {
        doc.push_image(
            &img.url,
            &format!("课程简介图 {}", idx + 1),
            f64::from(img.width),
            f64::from(img.height),
            320,
            480,
        );
    }

    if doc.is_empty() {
        doc.push_paragraph_text(
            "暂无简介",
            SpanStyle {
                muted: true,
                ..Default::default()
            },
        );
    }
    doc.build()
}

/// The 简介 `RichText` widget (`expandable` when `max_lines` is set).
/// `max_lines` is clamped to the host `1..=512` range so callers cannot trip validation.
pub fn intro_widget(id: &str, intro: &VideoIntro, max_lines: Option<u16>) -> Widget {
    let clamped = max_lines.map(|n| n.clamp(1, 512));
    Widget::RichText {
        id: id.to_owned(),
        content: intro_text(intro),
        max_lines: clamped,
        expandable: clamped.is_some(),
    }
}
