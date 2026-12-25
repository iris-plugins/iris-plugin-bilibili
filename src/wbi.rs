//! Bilibili WBI parameter signing (RFC 1321 MD5 + 64-byte mixin table),
//! `buvid3` device token formatting, and unified URL / shorthand / `FolderRoute`
//! target parsing across UGC, Multi-P, Bangumi, Cheese (PUGV), Collections,
//! UP Series, Medialists, Favorites, Watchlater, UP Space, and Live.

use crate::route::{FolderNode, FolderRoute};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

const MIXIN_KEY_ENC_TAB: [usize; 64] = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19, 29,
    28, 14, 39, 12, 38, 41, 13, 37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4, 22, 25,
    54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
];

/// RFC 3986 unreserved characters (`A-Z a-z 0-9 - _ . ~`), uppercase hex escapes.
const WBI_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Optional episode / part selection hints attached to list, medialist, watchlater, or collection URLs
/// (`?bvid=BV...&oid=12345&p=2`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayHint {
    pub bvid: Option<String>,
    pub oid: Option<u64>,
    pub page: Option<usize>,
}

impl PlayHint {
    pub fn is_empty(&self) -> bool {
        self.bvid.is_none() && self.oid.is_none() && self.page.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BiliTarget {
    Bvid {
        bvid: String,
        cid: Option<u64>,
        page: usize,
    },
    Aid {
        aid: u64,
        cid: Option<u64>,
        page: usize,
    },
    UgcPart {
        bvid: String,
        cid: u64,
    },
    Episode(u64),
    Season(u64),
    CheeseSeason(u64),
    CheeseEpisode(u64),
    UgcSeason {
        mid: u64,
        season_id: u64,
        bvid_hint: Option<String>,
        section_id: Option<u64>,
    },
    Series {
        mid: u64,
        series_id: u64,
    },
    FavFolder {
        media_id: u64,
    },
    Watchlater,
    Space {
        mid: u64,
    },
    LiveRoom(u64),
    ShortUrl(String),
}

pub fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *word = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

pub fn extract_wbi_stem(url_str: &str) -> Option<String> {
    let name = url_str.rsplit('/').next()?.split('?').next()?;
    let (stem, _) = name.split_once('.').unwrap_or((name, ""));
    (!stem.is_empty() && stem.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| stem.to_owned())
}

pub fn mixin_key(img_key: &str, sub_key: &str) -> Option<String> {
    let combined = format!("{img_key}{sub_key}");
    let bytes = combined.as_bytes();
    if bytes.len() < 64 {
        return None;
    }
    let mut out = String::with_capacity(32);
    for &idx in &MIXIN_KEY_ENC_TAB[..32] {
        out.push(*bytes.get(idx)? as char);
    }
    Some(out)
}

pub fn encode_query_component(raw: &str) -> String {
    utf8_percent_encode(raw, WBI_ENCODE_SET).to_string()
}

pub fn percent_decode_utf8(raw: &str) -> Option<String> {
    percent_decode_str(raw)
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

/// Parses `iris-plugin://community.bilibili/<source>/<entry>` (or `plugin://`),
/// UTF-8 percent-decoding `<source>` and `<entry>` to match `MediaUri::Plugin`.
pub fn parse_plugin_uri(uri: &str) -> Option<(String, String)> {
    let rest =
        strip_prefix_ci(uri, "iris-plugin://").or_else(|| strip_prefix_ci(uri, "plugin://"))?;
    let mut parts = rest.splitn(3, '/');
    let plugin_id = percent_decode_utf8(parts.next()?)?;
    if plugin_id != "community.bilibili" {
        return None;
    }
    let source_id = percent_decode_utf8(parts.next()?)?;
    let entry_id = percent_decode_utf8(parts.next()?)?;
    if source_id.is_empty() || entry_id.is_empty() {
        return None;
    }
    Some((source_id, entry_id))
}

/// Parses `iris-plugin://community.bilibili/<source>/<entry>` directly into `(source_id, BiliTarget, PlayHint)`.
pub fn parse_plugin_target(uri: &str) -> Option<(String, BiliTarget, PlayHint)> {
    let (source_id, entry_id) = parse_plugin_uri(uri)?;
    let (target, hint) = parse_target_with_hint(&entry_id)?;
    Some((source_id, target, hint))
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

pub fn sign_wbi_query(params: &[(&str, String)], mixin: &str, wts_secs: u64) -> String {
    let mut sorted: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| {
            let cleaned: String = v
                .chars()
                .filter(|c| !matches!(c, '!' | '\'' | '(' | ')' | '*'))
                .collect();
            ((*k).to_owned(), cleaned)
        })
        .collect();
    sorted.push(("wts".into(), wts_secs.to_string()));
    sorted.sort_by(|a, b| a.0.cmp(&b.0));

    let query = sorted
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                encode_query_component(k),
                encode_query_component(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let w_rid = md5_hex(format!("{query}{mixin}").as_bytes());
    format!("{query}&w_rid={w_rid}")
}

pub fn unsigned_query(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                encode_query_component(k),
                encode_query_component(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

pub fn generate_buvid3(entropy: &[u8; 16], suffix_ms: u64) -> String {
    let hex: Vec<String> = entropy.iter().map(|b| format!("{b:02X}")).collect();
    format!(
        "{}{}{}{}-{}{}-{}{}-{}{}-{}{}{}{}{}{:05}infoc",
        hex[0],
        hex[1],
        hex[2],
        hex[3],
        hex[4],
        hex[5],
        hex[6],
        hex[7],
        hex[8],
        hex[9],
        hex[10],
        hex[11],
        hex[12],
        hex[13],
        hex[14],
        suffix_ms % 100_000
    )
}

pub fn canonical_target_url(raw: &str) -> Option<String> {
    match parse_target(raw)? {
        BiliTarget::Bvid { bvid, page, .. } if page > 1 => {
            Some(format!("https://www.bilibili.com/video/{bvid}?p={page}"))
        }
        BiliTarget::Bvid { bvid, .. } | BiliTarget::UgcPart { bvid, .. } => {
            Some(format!("https://www.bilibili.com/video/{bvid}"))
        }
        BiliTarget::Aid { aid, page, .. } if page > 1 => {
            Some(format!("https://www.bilibili.com/video/av{aid}?p={page}"))
        }
        BiliTarget::Aid { aid, .. } => Some(format!("https://www.bilibili.com/video/av{aid}")),
        BiliTarget::Episode(ep) => Some(format!("https://www.bilibili.com/bangumi/play/ep{ep}")),
        BiliTarget::Season(ss) => Some(format!("https://www.bilibili.com/bangumi/play/ss{ss}")),
        BiliTarget::CheeseEpisode(ep) => {
            Some(format!("https://www.bilibili.com/cheese/play/ep{ep}"))
        }
        BiliTarget::CheeseSeason(ss) => {
            Some(format!("https://www.bilibili.com/cheese/play/ss{ss}"))
        }
        BiliTarget::UgcSeason {
            mid,
            season_id,
            bvid_hint,
            ..
        } => {
            if mid > 0 {
                Some(format!(
                    "https://space.bilibili.com/{mid}/lists/{season_id}?type=season"
                ))
            } else if let Some(bv) = bvid_hint {
                Some(format!("https://www.bilibili.com/video/{bv}"))
            } else {
                Some(format!(
                    "https://www.bilibili.com/medialist/play/ml{season_id}"
                ))
            }
        }
        BiliTarget::Series { mid, series_id } => Some(format!(
            "https://space.bilibili.com/{mid}/lists/{series_id}?type=series"
        )),
        BiliTarget::FavFolder { media_id } => {
            Some(format!("https://www.bilibili.com/list/ml{media_id}"))
        }
        BiliTarget::Watchlater => Some("https://www.bilibili.com/list/watchlater".into()),
        BiliTarget::Space { mid } => Some(format!("https://space.bilibili.com/{mid}")),
        BiliTarget::LiveRoom(room) => Some(format!("https://live.bilibili.com/{room}")),
        BiliTarget::ShortUrl(short) => Some(short),
    }
}

pub fn parse_target(raw: &str) -> Option<BiliTarget> {
    parse_target_with_hint(raw).map(|(target, _)| target)
}

pub fn parse_target_with_hint(raw: &str) -> Option<(BiliTarget, PlayHint)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 0. Unwrap `iris-plugin://community.bilibili/<source>/<entry>` URIs directly.
    if let Some((_, entry_id)) = parse_plugin_uri(trimmed) {
        return parse_target_with_hint(&entry_id);
    }

    // 1. Hierarchical `r1:...` FolderRoute strings (e.g. `playable_folder` inline Play button at depth 2+).
    if trimmed.starts_with("r1:")
        && let Some(route) = FolderRoute::decode(trimmed)
    {
        return folder_node_to_target(route.leaf()).map(|t| (t, PlayHint::default()));
    }

    // 2. Cheese / PUGV shorthands MUST precede generic `ss` / `ep` matching!
    if let Some(rest) =
        strip_prefix_ci(trimmed, "cheese:").or_else(|| strip_prefix_ci(trimmed, "pugv:"))
    {
        if let Some(ep) = strip_prefix_ci(rest, "ep:")
            .or_else(|| strip_prefix_ci(rest, "ep"))
            .and_then(parse_positive_u64)
        {
            return Some((BiliTarget::CheeseEpisode(ep), PlayHint::default()));
        }
        if let Some(ss) = strip_prefix_ci(rest, "ss:")
            .and_then(|s| s.split(":sec:").next())
            .or_else(|| strip_prefix_ci(rest, "ss"))
            .and_then(parse_positive_u64)
        {
            return Some((BiliTarget::CheeseSeason(ss), PlayHint::default()));
        }
    }

    // 3. `ugc:<BV|av>[:<cid>]` multi-part shorthands.
    if let Some(rest) = strip_prefix_ci(trimmed, "ugc:") {
        let mut parts = rest.split(':');
        let id = parts.next()?;
        let cid_part = parts.next();
        if parts.next().is_some() {
            return None;
        }
        if let Some(bvid) = normalize_bvid(id) {
            if let Some(cid_str) = cid_part {
                let cid = parse_positive_u64(cid_str)?;
                return Some((BiliTarget::UgcPart { bvid, cid }, PlayHint::default()));
            }
            return Some((
                BiliTarget::Bvid {
                    bvid,
                    cid: None,
                    page: 1,
                },
                PlayHint::default(),
            ));
        }
        if let Some(aid) = strip_prefix_ci(id, "av").and_then(parse_positive_u64) {
            let cid = match cid_part {
                Some(c) => Some(parse_positive_u64(c)?),
                None => None,
            };
            return Some((BiliTarget::Aid { aid, cid, page: 1 }, PlayHint::default()));
        }
        return None;
    }

    // 4. Watchlater, Favorites/Medialist, UGC Season, UP Series, and UP Space shorthands
    // (including depth-1 FolderRoute shorthands).
    if trimmed.eq_ignore_ascii_case("watchlater")
        || trimmed.eq_ignore_ascii_case("toview")
        || trimmed == "稍后再看"
    {
        return Some((BiliTarget::Watchlater, PlayHint::default()));
    }
    if let Some(media_id) = strip_prefix_ci(trimmed, "fav:")
        .or_else(|| strip_prefix_ci(trimmed, "ml:"))
        .or_else(|| strip_prefix_ci(trimmed, "ml"))
        .and_then(parse_positive_u64)
    {
        return Some((BiliTarget::FavFolder { media_id }, PlayHint::default()));
    }
    if (trimmed.starts_with("season:")
        || trimmed.starts_with("ugc_season:")
        || trimmed.starts_with("series:")
        || trimmed.starts_with("space:")
        || trimmed.starts_with("uid:")
        || trimmed.starts_with("mid:")
        || trimmed.starts_with("up:"))
        && let Some(route) = FolderRoute::decode(trimmed)
        && let Some(target) = folder_node_to_target(route.leaf())
    {
        return Some((target, PlayHint::default()));
    }

    // 5. Bangumi PGC `ep` / `ss` shorthands (including `ss:<id>:sec:<id>`).
    if let Some(ep) = strip_prefix_ci(trimmed, "ep:")
        .or_else(|| strip_prefix_ci(trimmed, "ep"))
        .and_then(parse_positive_u64)
    {
        return Some((BiliTarget::Episode(ep), PlayHint::default()));
    }
    if let Some(ss) = strip_prefix_ci(trimmed, "ss:")
        .and_then(|s| s.split(":sec:").next())
        .or_else(|| strip_prefix_ci(trimmed, "ss"))
        .and_then(parse_positive_u64)
    {
        return Some((BiliTarget::Season(ss), PlayHint::default()));
    }

    // 6. Live room shorthands.
    if let Some(room) = strip_prefix_ci(trimmed, "live:")
        .or_else(|| strip_prefix_ci(trimmed, "room:"))
        .and_then(parse_positive_u64)
    {
        return Some((BiliTarget::LiveRoom(room), PlayHint::default()));
    }

    // 7. Bare `BV1...` or `av...` (with optional `?p=<page>` query suffix).
    let (id_head, query_tail) = match trimmed.split_once('?') {
        Some((h, q)) => (h.trim_end_matches('/'), Some(q)),
        None => (trimmed.trim_end_matches('/'), None),
    };
    let inline_page = query_tail
        .and_then(extract_page_from_raw_query)
        .unwrap_or(1);
    if let Some(bvid) = normalize_bvid(id_head) {
        return Some((
            BiliTarget::Bvid {
                bvid,
                cid: None,
                page: inline_page,
            },
            PlayHint::default(),
        ));
    }
    if let Some(aid) = strip_prefix_ci(id_head, "av").and_then(parse_positive_u64) {
        return Some((
            BiliTarget::Aid {
                aid,
                cid: None,
                page: inline_page,
            },
            PlayHint::default(),
        ));
    }

    // 8. Full HTTP(S) or `bilibili://` URLs.
    if let Ok(url) = Url::parse(trimmed) {
        return parse_bilibili_url_with_hint(&url);
    }
    None
}

pub fn parse_bilibili_url(url: &Url) -> Option<BiliTarget> {
    parse_bilibili_url_with_hint(url).map(|(target, _)| target)
}

pub fn parse_bilibili_url_with_hint(url: &Url) -> Option<(BiliTarget, PlayHint)> {
    // Support internal `bilibili://video/<aid_or_bvid>` deep links returned in collected favorites payloads.
    if url.scheme() == "bilibili" {
        if url.host_str() == Some("video")
            && let Some(seg) = url
                .path_segments()
                .and_then(|mut s| s.find(|p| !p.is_empty()))
        {
            if let Some(bvid) = normalize_bvid(seg) {
                return Some((
                    BiliTarget::Bvid {
                        bvid,
                        cid: None,
                        page: 1,
                    },
                    PlayHint::default(),
                ));
            }
            if let Some(aid) = seg
                .strip_prefix("av")
                .or(Some(seg))
                .and_then(parse_positive_u64)
            {
                return Some((
                    BiliTarget::Aid {
                        aid,
                        cid: None,
                        page: 1,
                    },
                    PlayHint::default(),
                ));
            }
        }
        return None;
    }

    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host == "b23.tv" || host.ends_with(".b23.tv") {
        let seg = url.path_segments()?.find(|s| !s.is_empty())?;
        if let Some(direct) = parse_target_with_hint(seg) {
            return Some(direct);
        }
        return Some((BiliTarget::ShortUrl(url.to_string()), PlayHint::default()));
    }
    if host == "live.bilibili.com" {
        let room = url
            .path_segments()?
            .filter(|s| !s.is_empty())
            .find_map(parse_positive_u64)?;
        return Some((BiliTarget::LiveRoom(room), PlayHint::default()));
    }

    let hint = extract_play_hint(url);
    let page = hint.page.unwrap_or(1);

    // `space.bilibili.com/<mid>(/lists/<id>|/channel/collectiondetail|/channel/seriesdetail|/favlist)?`
    if host == "space.bilibili.com" {
        let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
        let mid = segs.first().copied().and_then(parse_positive_u64)?;
        match segs.get(1).copied() {
            Some("lists") => {
                if let Some(list_id) = segs.get(2).copied().and_then(parse_positive_u64) {
                    let list_type = query_param(url, "type").unwrap_or_default();
                    if list_type.eq_ignore_ascii_case("series") {
                        return Some((
                            BiliTarget::Series {
                                mid,
                                series_id: list_id,
                            },
                            hint,
                        ));
                    }
                    return Some((
                        BiliTarget::UgcSeason {
                            mid,
                            season_id: list_id,
                            bvid_hint: hint.bvid.clone(),
                            section_id: None,
                        },
                        hint,
                    ));
                }
                return Some((BiliTarget::Space { mid }, hint));
            }
            Some("channel") => match segs.get(2).copied() {
                Some("collectiondetail") => {
                    let season_id = query_param(url, "sid").and_then(|s| parse_positive_u64(&s))?;
                    return Some((
                        BiliTarget::UgcSeason {
                            mid,
                            season_id,
                            bvid_hint: hint.bvid.clone(),
                            section_id: None,
                        },
                        hint,
                    ));
                }
                Some("seriesdetail") => {
                    let series_id = query_param(url, "sid").and_then(|s| parse_positive_u64(&s))?;
                    return Some((BiliTarget::Series { mid, series_id }, hint));
                }
                _ => return Some((BiliTarget::Space { mid }, hint)),
            },
            Some("favlist") => {
                if let Some(fid) = query_param(url, "fid").and_then(|s| parse_positive_u64(&s)) {
                    let ftype = query_param(url, "ftype").unwrap_or_default();
                    let ctype = query_param(url, "ctype").unwrap_or_default();
                    if ftype.eq_ignore_ascii_case("collect") && ctype == "21" {
                        return Some((
                            BiliTarget::UgcSeason {
                                mid: 0,
                                season_id: fid,
                                bvid_hint: hint.bvid.clone(),
                                section_id: None,
                            },
                            hint,
                        ));
                    }
                    return Some((BiliTarget::FavFolder { media_id: fid }, hint));
                }
                return Some((BiliTarget::Space { mid }, hint));
            }
            _ => return Some((BiliTarget::Space { mid }, hint)),
        }
    }

    if host != "bilibili.com" && !host.ends_with(".bilibili.com") {
        return None;
    }

    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();

    // 1. `/cheese/...` MUST take priority over generic Bangumi `ep*` / `ss*` segment matching!
    if segs
        .first()
        .is_some_and(|s| s.eq_ignore_ascii_case("cheese"))
    {
        for seg in &segs[1..] {
            if let Some(ep) = strip_prefix_ci(seg, "ep").and_then(parse_positive_u64) {
                return Some((BiliTarget::CheeseEpisode(ep), hint));
            }
            if let Some(ss) = strip_prefix_ci(seg, "ss").and_then(parse_positive_u64) {
                return Some((BiliTarget::CheeseSeason(ss), hint));
            }
        }
        if let Some(ep) = query_param(url, "ep_id").and_then(|s| parse_positive_u64(&s)) {
            return Some((BiliTarget::CheeseEpisode(ep), hint));
        }
        if let Some(ss) = query_param(url, "season_id")
            .or_else(|| query_param(url, "cs_id"))
            .and_then(|s| parse_positive_u64(&s))
        {
            return Some((BiliTarget::CheeseSeason(ss), hint));
        }
        return None;
    }

    // 2. `/list/...` and `/medialist/...` (`ml*`, `watchlater`, `<mid>?sid=...`, `business=space_collection|space_series|space`).
    if segs
        .first()
        .is_some_and(|s| s.eq_ignore_ascii_case("list") || s.eq_ignore_ascii_case("medialist"))
    {
        let target_seg = if segs
            .first()
            .is_some_and(|s| s.eq_ignore_ascii_case("medialist"))
            && segs
                .get(1)
                .is_some_and(|s| s.eq_ignore_ascii_case("play") || s.eq_ignore_ascii_case("detail"))
        {
            segs.get(2).copied()
        } else {
            segs.get(1).copied()
        };
        if let Some(seg) = target_seg {
            if seg.eq_ignore_ascii_case("watchlater") {
                return Some((BiliTarget::Watchlater, hint));
            }
            if let Some(media_id) = strip_prefix_ci(seg, "ml").and_then(parse_positive_u64) {
                return Some((BiliTarget::FavFolder { media_id }, hint));
            }
            if let Some(mid) = parse_positive_u64(seg) {
                let business = query_param(url, "business").unwrap_or_default();
                let list_type = query_param(url, "type").unwrap_or_default();
                let biz_id = query_param(url, "business_id")
                    .or_else(|| query_param(url, "sid"))
                    .and_then(|s| parse_positive_u64(&s));
                if (business.eq_ignore_ascii_case("space_collection")
                    || list_type.eq_ignore_ascii_case("season"))
                    && let Some(season_id) = biz_id
                {
                    return Some((
                        BiliTarget::UgcSeason {
                            mid,
                            season_id,
                            bvid_hint: hint.bvid.clone(),
                            section_id: None,
                        },
                        hint,
                    ));
                }
                if (business.eq_ignore_ascii_case("space_series")
                    || list_type.eq_ignore_ascii_case("series"))
                    && let Some(series_id) = biz_id
                {
                    return Some((BiliTarget::Series { mid, series_id }, hint));
                }
                if business.is_empty()
                    && let Some(series_id) = biz_id
                {
                    return Some((BiliTarget::Series { mid, series_id }, hint));
                }
                return Some((BiliTarget::Space { mid }, hint));
            }
        }
    }

    // 3. `m.bilibili.com/space/<mid>` mobile UP space URLs.
    if segs
        .first()
        .is_some_and(|s| s.eq_ignore_ascii_case("space"))
        && let Some(mid) = segs.get(1).copied().and_then(parse_positive_u64)
    {
        return Some((BiliTarget::Space { mid }, hint));
    }

    // 4. Standard `/video/...` and `/bangumi/play/...` path segment scan.
    for seg in &segs {
        if let Some(bvid) = normalize_bvid(seg) {
            return Some((
                BiliTarget::Bvid {
                    bvid,
                    cid: None,
                    page,
                },
                hint,
            ));
        }
        if let Some(aid) = strip_prefix_ci(seg, "av").and_then(parse_positive_u64) {
            return Some((
                BiliTarget::Aid {
                    aid,
                    cid: None,
                    page,
                },
                hint,
            ));
        }
        if let Some(ep) = strip_prefix_ci(seg, "ep").and_then(parse_positive_u64) {
            return Some((BiliTarget::Episode(ep), hint));
        }
        if let Some(ss) = strip_prefix_ci(seg, "ss").and_then(parse_positive_u64) {
            return Some((BiliTarget::Season(ss), hint));
        }
    }

    if let Some(bvid) = hint.bvid.clone() {
        return Some((
            BiliTarget::Bvid {
                bvid,
                cid: None,
                page,
            },
            hint,
        ));
    }
    if let Some(aid) = query_param(url, "aid").and_then(|s| parse_positive_u64(&s)) {
        return Some((
            BiliTarget::Aid {
                aid,
                cid: None,
                page,
            },
            hint,
        ));
    }
    None
}

fn folder_node_to_target(node: &FolderNode) -> Option<BiliTarget> {
    match node {
        FolderNode::FavFolder { media_id } => Some(BiliTarget::FavFolder {
            media_id: *media_id,
        }),
        FolderNode::Watchlater => Some(BiliTarget::Watchlater),
        FolderNode::PgcSeason { season_id } | FolderNode::PgcSection { season_id, .. } => {
            Some(BiliTarget::Season(*season_id))
        }
        FolderNode::UgcPages { bvid } => Some(BiliTarget::Bvid {
            bvid: bvid.clone(),
            cid: None,
            page: 1,
        }),
        FolderNode::UgcSeason {
            mid,
            season_id,
            bvid_hint,
        } => Some(BiliTarget::UgcSeason {
            mid: *mid,
            season_id: *season_id,
            bvid_hint: bvid_hint.clone(),
            section_id: None,
        }),
        FolderNode::UgcSeasonSection {
            mid,
            season_id,
            section_id,
            bvid_hint,
        } => Some(BiliTarget::UgcSeason {
            mid: *mid,
            season_id: *season_id,
            bvid_hint: bvid_hint.clone(),
            section_id: Some(*section_id),
        }),
        FolderNode::Series { mid, series_id } => Some(BiliTarget::Series {
            mid: *mid,
            series_id: *series_id,
        }),
        FolderNode::Space { mid }
        | FolderNode::SpaceLists { mid }
        | FolderNode::SpaceCheese { mid } => Some(BiliTarget::Space { mid: *mid }),
        FolderNode::CheeseSeason { season_id } | FolderNode::CheeseSection { season_id, .. } => {
            Some(BiliTarget::CheeseSeason(*season_id))
        }
        FolderNode::CheesePaid
        | FolderNode::CheeseFav
        | FolderNode::CheeseCategory { .. }
        | FolderNode::CheeseHot { .. } => None,
    }
}

fn extract_play_hint(url: &Url) -> PlayHint {
    let mut hint = PlayHint::default();
    for (k, v) in url.query_pairs() {
        if k == "bvid" && hint.bvid.is_none() {
            hint.bvid = normalize_bvid(&v);
        } else if k == "oid" && hint.oid.is_none() {
            hint.oid = parse_positive_u64(&v);
        } else if k == "p" && hint.page.is_none() {
            hint.page = v.parse::<usize>().ok().filter(|&p| p >= 1);
        }
    }
    hint
}

fn query_param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.into_owned())
        .filter(|s| !s.is_empty())
}

fn extract_page_from_raw_query(query: &str) -> Option<usize> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "p"
            && let Ok(p) = v.parse::<usize>()
            && p >= 1
        {
            return Some(p);
        }
    }
    None
}

fn parse_positive_u64(raw: &str) -> Option<u64> {
    raw.parse::<u64>().ok().filter(|&v| v > 0)
}

pub fn valid_bvid_str(s: &str) -> bool {
    (s.starts_with("BV1") || s.starts_with("bv1"))
        && s.len() == 12
        && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn normalize_bvid(s: &str) -> Option<String> {
    if !valid_bvid_str(s) {
        return None;
    }
    if let Some(rest) = s.strip_prefix("bv") {
        Some(format!("BV{rest}"))
    } else {
        Some(s.to_owned())
    }
}
