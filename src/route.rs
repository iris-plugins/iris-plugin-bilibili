//! Lossless hierarchical `folder_id` codec (`<= 4096 B`) for multi-level directory
//! browsing, breadcrumb ancestry chains, `parent_id` resolution, and verbatim
//! `SourcePage.folder_id` echoing.

use crate::{
    auth::sanitize_text,
    wbi::{normalize_bvid, percent_decode_utf8},
};
use iris_plugin_sdk::api::v2::source::BreadcrumbItem;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// Maximum `folder_id` byte budget accepted by Iris (`iris-api` limit is 4096 B).
pub const MAX_FOLDER_ID_BYTES: usize = 4096;
/// Maximum breadcrumb trail depth accepted by Iris (`iris-api` limit is 16).
pub const MAX_BREADCRUMBS: usize = 16;
/// Compact per-hop breadcrumb label budget before percent-encoding so multi-hop routes stay small.
const MAX_STEP_LABEL_BYTES: usize = 72;
/// Maximum `SourceEntry.badge` byte length enforced by Iris (`<= 32` UTF-8 bytes).
pub const MAX_BADGE_BYTES: usize = 32;

/// Encodes all non-alphanumeric bytes except `-`, `_`, `.` (notably encoding `/`, `:`, `~`).
const ROUTE_LABEL_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');

/// Distinct browsable directory node types across UGC, Collections, Bangumi, Space, Favorites, and Cheese.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderNode {
    FavFolder {
        media_id: u64,
    },
    Watchlater,
    PgcSeason {
        season_id: u64,
    },
    PgcSection {
        season_id: u64,
        section_id: u64,
    },
    UgcPages {
        bvid: String,
    },
    UgcSeason {
        mid: u64,
        season_id: u64,
        bvid_hint: Option<String>,
    },
    UgcSeasonSection {
        mid: u64,
        season_id: u64,
        section_id: u64,
        bvid_hint: Option<String>,
    },
    Series {
        mid: u64,
        series_id: u64,
    },
    Space {
        mid: u64,
    },
    SpaceLists {
        mid: u64,
    },
    SpaceCheese {
        mid: u64,
    },
    CheesePaid,
    CheeseFav,
    CheeseCategory {
        classification_id: i64,
    },
    CheeseHot {
        category_id: i64,
    },
    CheeseSeason {
        season_id: u64,
    },
    CheeseSection {
        season_id: u64,
        section_id: u64,
    },
}

impl FolderNode {
    /// Human-readable fallback label when entered via a bare shorthand `folder_id`.
    pub fn default_label(&self) -> String {
        match self {
            Self::FavFolder { media_id } => format!("收藏夹 {media_id}"),
            Self::Watchlater => "稍后再看".into(),
            Self::PgcSeason { season_id } => format!("番剧 ss{season_id}"),
            Self::PgcSection { .. } => "花絮与特别篇".into(),
            Self::UgcPages { bvid } => format!("分P · {bvid}"),
            Self::UgcSeason { season_id, .. } => format!("合集 {season_id}"),
            Self::UgcSeasonSection { .. } => "合集章节".into(),
            Self::Series { series_id, .. } => format!("系列 {series_id}"),
            Self::Space { mid } => format!("UP主 {mid}"),
            Self::SpaceLists { .. } => "合集与系列".into(),
            Self::SpaceCheese { .. } => "TA的课堂".into(),
            Self::CheesePaid => "已购课程".into(),
            Self::CheeseFav => "收藏课程".into(),
            Self::CheeseCategory { .. } => "课堂分类".into(),
            Self::CheeseHot { .. } => "课堂热门榜".into(),
            Self::CheeseSeason { season_id } => format!("课程 ss{season_id}"),
            Self::CheeseSection { .. } => "课程章节".into(),
        }
    }

    /// Whether this directory node represents an ordered playable list (`playable_folder: true`).
    pub fn is_playable_folder(&self) -> bool {
        matches!(
            self,
            Self::FavFolder { .. }
                | Self::Watchlater
                | Self::PgcSeason { .. }
                | Self::PgcSection { .. }
                | Self::UgcPages { .. }
                | Self::UgcSeason { .. }
                | Self::UgcSeasonSection { .. }
                | Self::Series { .. }
                | Self::Space { .. }
                | Self::CheeseSeason { .. }
                | Self::CheeseSection { .. }
        )
    }

    fn encode_key(&self) -> String {
        match self {
            Self::FavFolder { media_id } => format!("fv:{media_id}"),
            Self::Watchlater => "wl".into(),
            Self::PgcSeason { season_id } => format!("ps:{season_id}"),
            Self::PgcSection {
                season_id,
                section_id,
            } => format!("px:{season_id}:{section_id}"),
            Self::UgcPages { bvid } => format!("up:{bvid}"),
            Self::UgcSeason {
                mid,
                season_id,
                bvid_hint: Some(bv),
            } => format!("us:{mid}:{season_id}:{bv}"),
            Self::UgcSeason {
                mid,
                season_id,
                bvid_hint: None,
            } => format!("us:{mid}:{season_id}"),
            Self::UgcSeasonSection {
                mid,
                season_id,
                section_id,
                bvid_hint: Some(bv),
            } => format!("ux:{mid}:{season_id}:{section_id}:{bv}"),
            Self::UgcSeasonSection {
                mid,
                season_id,
                section_id,
                bvid_hint: None,
            } => format!("ux:{mid}:{season_id}:{section_id}"),
            Self::Series { mid, series_id } => format!("sr:{mid}:{series_id}"),
            Self::Space { mid } => format!("sp:{mid}"),
            Self::SpaceLists { mid } => format!("sl:{mid}"),
            Self::SpaceCheese { mid } => format!("sc:{mid}"),
            Self::CheesePaid => "cp".into(),
            Self::CheeseFav => "cf".into(),
            Self::CheeseCategory { classification_id } => format!("cc:{classification_id}"),
            Self::CheeseHot { category_id } => format!("ch:{category_id}"),
            Self::CheeseSeason { season_id } => format!("cs:{season_id}"),
            Self::CheeseSection {
                season_id,
                section_id,
            } => format!("cx:{season_id}:{section_id}"),
        }
    }

    fn decode_key(raw: &str) -> Option<Self> {
        let mut parts = raw.split(':');
        match parts.next()? {
            "fv" => {
                let media_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts
                    .next()
                    .is_none()
                    .then_some(Self::FavFolder { media_id })
            }
            "wl" => parts.next().is_none().then_some(Self::Watchlater),
            "ps" => {
                let season_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts
                    .next()
                    .is_none()
                    .then_some(Self::PgcSeason { season_id })
            }
            "px" => {
                let season_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                let section_id = parts.next()?.parse::<u64>().ok()?;
                parts.next().is_none().then_some(Self::PgcSection {
                    season_id,
                    section_id,
                })
            }
            "up" => {
                let bvid = normalize_bvid(parts.next()?)?;
                parts.next().is_none().then_some(Self::UgcPages { bvid })
            }
            "us" => {
                let mid = parts.next()?.parse::<u64>().ok()?;
                let season_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                let bvid_hint = match parts.next() {
                    Some(s) => Some(normalize_bvid(s)?),
                    None => None,
                };
                parts.next().is_none().then_some(Self::UgcSeason {
                    mid,
                    season_id,
                    bvid_hint,
                })
            }
            "ux" => {
                let mid = parts.next()?.parse::<u64>().ok()?;
                let season_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                let section_id = parts.next()?.parse::<u64>().ok()?;
                let bvid_hint = match parts.next() {
                    Some(s) => Some(normalize_bvid(s)?),
                    None => None,
                };
                parts.next().is_none().then_some(Self::UgcSeasonSection {
                    mid,
                    season_id,
                    section_id,
                    bvid_hint,
                })
            }
            "sr" => {
                let mid = parts.next()?.parse::<u64>().ok()?;
                let series_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts
                    .next()
                    .is_none()
                    .then_some(Self::Series { mid, series_id })
            }
            "sp" => {
                let mid = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts.next().is_none().then_some(Self::Space { mid })
            }
            "sl" => {
                let mid = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts.next().is_none().then_some(Self::SpaceLists { mid })
            }
            "sc" => {
                let mid = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts.next().is_none().then_some(Self::SpaceCheese { mid })
            }
            "cp" => parts.next().is_none().then_some(Self::CheesePaid),
            "cf" => parts.next().is_none().then_some(Self::CheeseFav),
            "cc" => {
                let classification_id = parts.next()?.parse::<i64>().ok()?;
                parts
                    .next()
                    .is_none()
                    .then_some(Self::CheeseCategory { classification_id })
            }
            "ch" => {
                let category_id = parts.next()?.parse::<i64>().ok()?;
                parts
                    .next()
                    .is_none()
                    .then_some(Self::CheeseHot { category_id })
            }
            "cs" => {
                let season_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                parts
                    .next()
                    .is_none()
                    .then_some(Self::CheeseSeason { season_id })
            }
            "cx" => {
                let season_id = parts.next()?.parse::<u64>().ok().filter(|&v| v > 0)?;
                let section_id = parts.next()?.parse::<u64>().ok()?;
                parts.next().is_none().then_some(Self::CheeseSection {
                    season_id,
                    section_id,
                })
            }
            _ => None,
        }
    }
}

/// One hop in a [`FolderRoute`] ancestry chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderStep {
    pub node: FolderNode,
    pub label: String,
}

/// Hierarchical directory route supporting depth-1..=16 ancestry chains,
/// clickable breadcrumbs, `parent_id`, and strict verbatim `raw_folder_id` echoing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderRoute {
    raw_folder_id: String,
    steps: Vec<FolderStep>,
}

impl FolderRoute {
    /// Creates a depth-1 root folder route with a display label for breadcrumbs.
    pub fn root(node: FolderNode, label: impl AsRef<str>) -> Self {
        let clean_label = clean_step_label(label.as_ref(), &node);
        let steps = vec![FolderStep {
            node,
            label: clean_label,
        }];
        let raw_folder_id = encode_steps(&steps);
        Self {
            raw_folder_id,
            steps,
        }
    }

    /// Creates a depth-1 route using its compact shorthand `folder_id` (`fav:123`, `ss:456`, `ugc:BV...`, etc.)
    /// when no multi-hop custom label needs to be pre-baked into the root ID.
    pub fn shorthand(node: FolderNode) -> Self {
        let label = node.default_label();
        let raw_folder_id = match &node {
            FolderNode::FavFolder { media_id } => format!("fav:{media_id}"),
            FolderNode::Watchlater => "watchlater".into(),
            FolderNode::PgcSeason { season_id } => format!("ss:{season_id}"),
            FolderNode::PgcSection {
                season_id,
                section_id,
            } => format!("ss:{season_id}:sec:{section_id}"),
            FolderNode::UgcPages { bvid } => format!("ugc:{bvid}"),
            FolderNode::UgcSeason {
                mid,
                season_id,
                bvid_hint: Some(bv),
            } => format!("season:{mid}:{season_id}:{bv}"),
            FolderNode::UgcSeason {
                mid,
                season_id,
                bvid_hint: None,
            } => format!("season:{mid}:{season_id}"),
            FolderNode::UgcSeasonSection {
                mid,
                season_id,
                section_id,
                bvid_hint: Some(bv),
            } => format!("season:{mid}:{season_id}:sec:{section_id}:{bv}"),
            FolderNode::UgcSeasonSection {
                mid,
                season_id,
                section_id,
                bvid_hint: None,
            } => format!("season:{mid}:{season_id}:sec:{section_id}"),
            FolderNode::Series { mid, series_id } => format!("series:{mid}:{series_id}"),
            FolderNode::Space { mid } => format!("space:{mid}"),
            FolderNode::SpaceLists { mid } => format!("space:{mid}:lists"),
            FolderNode::SpaceCheese { mid } => format!("space:{mid}:cheese"),
            FolderNode::CheesePaid => "cheese:paid".into(),
            FolderNode::CheeseFav => "cheese:fav".into(),
            FolderNode::CheeseCategory { classification_id } => {
                format!("cheese:cat:{classification_id}")
            }
            FolderNode::CheeseHot { category_id } => format!("cheese:hot:{category_id}"),
            FolderNode::CheeseSeason { season_id } => format!("cheese:ss:{season_id}"),
            FolderNode::CheeseSection {
                season_id,
                section_id,
            } => format!("cheese:ss:{season_id}:sec:{section_id}"),
        };
        Self {
            raw_folder_id,
            steps: vec![FolderStep { node, label }],
        }
    }

    /// Decodes either a multi-level `r1:...` route string or any depth-1 shorthand `folder_id`,
    /// preserving `raw` verbatim so `SourcePage.folder_id` echoes `SourceBrowse.folder_id` byte-for-byte.
    pub fn decode(raw: &str) -> Option<Self> {
        if raw.is_empty() || raw.len() > MAX_FOLDER_ID_BYTES {
            return None;
        }
        if let Some(body) = raw.strip_prefix("r1:") {
            let mut steps = Vec::new();
            for seg in body.split('/') {
                if seg.is_empty() || steps.len() >= MAX_BREADCRUMBS {
                    return None;
                }
                let (key_part, label_part) = match seg.split_once('~') {
                    Some((k, l)) => (k, Some(l)),
                    None => (seg, None),
                };
                let node = FolderNode::decode_key(key_part)?;
                let decoded_label = label_part
                    .and_then(percent_decode_utf8)
                    .map(|s| clean_step_label(&s, &node))
                    .unwrap_or_else(|| node.default_label());
                steps.push(FolderStep {
                    node,
                    label: decoded_label,
                });
            }
            if steps.is_empty() {
                return None;
            }
            return Some(Self {
                raw_folder_id: raw.to_owned(),
                steps,
            });
        }

        let node = decode_shorthand(raw)?;
        let label = node.default_label();
        Some(Self {
            raw_folder_id: raw.to_owned(),
            steps: vec![FolderStep { node, label }],
        })
    }

    /// Canonical encoded string (`<= 4096 B`) suitable for `SourceEntry.id` or `OpenSourceFolder.folder_id`.
    pub fn encode(&self) -> String {
        self.raw_folder_id.clone()
    }

    /// Exact raw `folder_id` string that opened this route.
    pub fn raw_folder_id(&self) -> &str {
        &self.raw_folder_id
    }

    /// Verbatim `Some(raw_folder_id)` to assign directly to `SourcePage.folder_id` (host fencing requirement).
    pub fn page_folder_id(&self) -> Option<String> {
        Some(self.raw_folder_id.clone())
    }

    /// `None` at depth-1 (so host `.. 返回上级` returns to root `None`) and `Some(parent_fid)` at depth-2+.
    pub fn parent_id(&self) -> Option<String> {
        if self.steps.len() <= 1 {
            None
        } else {
            Some(encode_steps(&self.steps[..self.steps.len() - 1]))
        }
    }

    /// Leaf folder node being browsed or resolved.
    pub fn leaf(&self) -> &FolderNode {
        self.steps
            .last()
            .expect("FolderRoute is non-empty")
            .node_ref()
    }

    /// All ancestry steps from depth-1 (`steps[0]`) to the current leaf (`steps[depth - 1]`).
    pub fn steps(&self) -> &[FolderStep] {
        &self.steps
    }

    /// Current directory nesting depth (`>= 1`, `<= 16`).
    pub fn depth(&self) -> usize {
        self.steps.len()
    }

    /// Returns a copy of this route with the current leaf's label updated (e.g. after fetching the
    /// upstream season/folder title), so child routes built from this page inherit the real title!
    pub fn with_leaf_label(&self, leaf_title: impl AsRef<str>) -> Self {
        let mut next = self.clone();
        if let Some(last) = next.steps.last_mut() {
            let cleaned = clean_step_label(leaf_title.as_ref(), &last.node);
            last.label = cleaned;
        }
        next
    }

    /// Appends a child `FolderNode` one level deeper (`depth + 1`), collapsing cycles if `node`
    /// already appears in ancestry and bounding depth (`<= 16`) and encoded size (`<= 4096 B`).
    pub fn child(&self, node: FolderNode, label: impl AsRef<str>) -> Self {
        let clean_label = clean_step_label(label.as_ref(), &node);
        let mut steps = self.steps.clone();
        if let Some(existing_idx) = steps.iter().position(|s| s.node == node) {
            steps.truncate(existing_idx);
        }
        steps.push(FolderStep {
            node,
            label: clean_label,
        });
        trim_steps_to_budget(&mut steps);
        let raw_folder_id = encode_steps(&steps);
        Self {
            raw_folder_id,
            steps,
        }
    }

    /// Replaces the current leaf node while preserving parent ancestry (e.g. switching between
    /// related Bangumi seasons `Season 1 -> Season 2` at the same hierarchy level).
    pub fn sibling(&self, node: FolderNode, label: impl AsRef<str>) -> Self {
        if self.steps.len() <= 1 {
            return Self::root(node, label);
        }
        let clean_label = clean_step_label(label.as_ref(), &node);
        let mut steps = self.steps[..self.steps.len() - 1].to_vec();
        if let Some(existing_idx) = steps.iter().position(|s| s.node == node) {
            steps.truncate(existing_idx);
        }
        steps.push(FolderStep {
            node,
            label: clean_label,
        });
        trim_steps_to_budget(&mut steps);
        let raw_folder_id = encode_steps(&steps);
        Self {
            raw_folder_id,
            steps,
        }
    }

    /// Builds `SourcePage.breadcrumbs` starting at depth-1 (do NOT prepend plugin/tab name per host contract).
    pub fn breadcrumbs(&self) -> Vec<BreadcrumbItem> {
        self.breadcrumbs_with_title(None)
    }

    /// Builds `SourcePage.breadcrumbs`, overriding the final (current) crumb label with `leaf_title`
    /// when a fresher title was resolved from the upstream payload.
    pub fn breadcrumbs_with_title(&self, leaf_title: Option<&str>) -> Vec<BreadcrumbItem> {
        let len = self.steps.len();
        self.steps
            .iter()
            .enumerate()
            .map(|(idx, step)| {
                let is_last = idx + 1 == len;
                let folder_id = if is_last {
                    Some(self.raw_folder_id.clone())
                } else {
                    Some(encode_steps(&self.steps[..=idx]))
                };
                let raw_label = if is_last {
                    leaf_title
                        .map(|s| sanitize_text(s, 240))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| step.label.clone())
                } else {
                    step.label.clone()
                };
                BreadcrumbItem {
                    folder_id,
                    label: if raw_label.is_empty() {
                        step.node.default_label()
                    } else {
                        raw_label
                    },
                }
            })
            .collect()
    }
}

impl FolderStep {
    fn node_ref(&self) -> &FolderNode {
        &self.node
    }
}

fn clean_step_label(raw: &str, fallback_node: &FolderNode) -> String {
    let cleaned = sanitize_text(raw, MAX_STEP_LABEL_BYTES);
    if cleaned.is_empty() {
        sanitize_text(&fallback_node.default_label(), MAX_STEP_LABEL_BYTES)
    } else {
        cleaned
    }
}

fn encode_steps(steps: &[FolderStep]) -> String {
    let mut out = String::from("r1:");
    for (idx, step) in steps.iter().enumerate() {
        if idx > 0 {
            out.push('/');
        }
        out.push_str(&step.node.encode_key());
        out.push('~');
        let enc_label = utf8_percent_encode(&step.label, ROUTE_LABEL_ENCODE_SET).to_string();
        out.push_str(&enc_label);
    }
    out
}

fn trim_steps_to_budget(steps: &mut Vec<FolderStep>) {
    while steps.len() > MAX_BREADCRUMBS {
        // Drop oldest intermediate hop (keep depth-1 root or shift window cleanly).
        steps.remove(0);
    }
    while steps.len() > 1 && encode_steps(steps).len() > MAX_FOLDER_ID_BYTES {
        steps.remove(0);
    }
    if encode_steps(steps).len() > MAX_FOLDER_ID_BYTES
        && let Some(only) = steps.first_mut()
    {
        only.label = sanitize_text(&only.label, 24);
    }
}

fn decode_shorthand(raw: &str) -> Option<FolderNode> {
    let trimmed = raw.trim();
    if matches!(trimmed, "watchlater" | "toview") {
        return Some(FolderNode::Watchlater);
    }
    if trimmed == "cheese:paid" {
        return Some(FolderNode::CheesePaid);
    }
    if trimmed == "cheese:fav" {
        return Some(FolderNode::CheeseFav);
    }
    if let Some(cat) = trimmed.strip_prefix("cheese:cat:") {
        let classification_id = cat.parse::<i64>().ok()?;
        return Some(FolderNode::CheeseCategory { classification_id });
    }
    if let Some(hot) = trimmed.strip_prefix("cheese:hot:") {
        let category_id = hot.parse::<i64>().ok()?;
        return Some(FolderNode::CheeseHot { category_id });
    }
    if let Some(rest) = trimmed.strip_prefix("cheese:ss:") {
        if let Some((ss_s, sec_s)) = rest.split_once(":sec:") {
            let season_id = ss_s.parse::<u64>().ok().filter(|&v| v > 0)?;
            let section_id = sec_s.parse::<u64>().ok()?;
            return Some(FolderNode::CheeseSection {
                season_id,
                section_id,
            });
        }
        let season_id = rest.parse::<u64>().ok().filter(|&v| v > 0)?;
        return Some(FolderNode::CheeseSeason { season_id });
    }
    if let Some(media_id) = trimmed
        .strip_prefix("fav:")
        .or_else(|| trimmed.strip_prefix("ml:"))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&v| v > 0)
    {
        return Some(FolderNode::FavFolder { media_id });
    }
    if let Some(rest) = trimmed.strip_prefix("ss:") {
        if let Some((ss_s, sec_s)) = rest.split_once(":sec:") {
            let season_id = ss_s.parse::<u64>().ok().filter(|&v| v > 0)?;
            let section_id = sec_s.parse::<u64>().ok()?;
            return Some(FolderNode::PgcSection {
                season_id,
                section_id,
            });
        }
        let season_id = rest.parse::<u64>().ok().filter(|&v| v > 0)?;
        return Some(FolderNode::PgcSeason { season_id });
    }
    if let Some(bvid_raw) = trimmed.strip_prefix("ugc:")
        && !bvid_raw.contains(':')
        && let Some(bvid) = normalize_bvid(bvid_raw)
    {
        return Some(FolderNode::UgcPages { bvid });
    }
    if let Some(rest) = trimmed
        .strip_prefix("season:")
        .or_else(|| trimmed.strip_prefix("ugc_season:"))
    {
        let parts: Vec<&str> = rest.split(':').collect();
        return match parts.as_slice() {
            [sid_s] => {
                let season_id = sid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
                Some(FolderNode::UgcSeason {
                    mid: 0,
                    season_id,
                    bvid_hint: None,
                })
            }
            [mid_s, sid_s] => {
                let mid = mid_s.parse::<u64>().ok()?;
                let season_id = sid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
                Some(FolderNode::UgcSeason {
                    mid,
                    season_id,
                    bvid_hint: None,
                })
            }
            [mid_s, sid_s, bv_s] => {
                let mid = mid_s.parse::<u64>().ok()?;
                let season_id = sid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
                let bvid_hint = Some(normalize_bvid(bv_s)?);
                Some(FolderNode::UgcSeason {
                    mid,
                    season_id,
                    bvid_hint,
                })
            }
            [mid_s, sid_s, "sec", sec_s] => {
                let mid = mid_s.parse::<u64>().ok()?;
                let season_id = sid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
                let section_id = sec_s.parse::<u64>().ok()?;
                Some(FolderNode::UgcSeasonSection {
                    mid,
                    season_id,
                    section_id,
                    bvid_hint: None,
                })
            }
            [mid_s, sid_s, "sec", sec_s, bv_s] => {
                let mid = mid_s.parse::<u64>().ok()?;
                let season_id = sid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
                let section_id = sec_s.parse::<u64>().ok()?;
                let bvid_hint = Some(normalize_bvid(bv_s)?);
                Some(FolderNode::UgcSeasonSection {
                    mid,
                    season_id,
                    section_id,
                    bvid_hint,
                })
            }
            _ => None,
        };
    }
    if let Some(rest) = trimmed.strip_prefix("series:") {
        return match rest.split_once(':') {
            Some((mid_s, srid_s)) => {
                let mid = mid_s.parse::<u64>().ok()?;
                let series_id = srid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
                Some(FolderNode::Series { mid, series_id })
            }
            None => {
                let series_id = rest.parse::<u64>().ok().filter(|&v| v > 0)?;
                Some(FolderNode::Series { mid: 0, series_id })
            }
        };
    }
    if let Some(rest) = trimmed
        .strip_prefix("space:")
        .or_else(|| trimmed.strip_prefix("uid:"))
        .or_else(|| trimmed.strip_prefix("mid:"))
        .or_else(|| trimmed.strip_prefix("up:"))
    {
        if let Some(mid_s) = rest.strip_suffix(":lists") {
            let mid = mid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
            return Some(FolderNode::SpaceLists { mid });
        }
        if let Some(mid_s) = rest.strip_suffix(":cheese") {
            let mid = mid_s.parse::<u64>().ok().filter(|&v| v > 0)?;
            return Some(FolderNode::SpaceCheese { mid });
        }
        let mid = rest.parse::<u64>().ok().filter(|&v| v > 0)?;
        return Some(FolderNode::Space { mid });
    }
    None
}

/// Sanitizes and strictly bounds a `SourceEntry.badge` string to `<= 32` UTF-8 bytes
/// (roughly 10 CJK characters) on a char boundary so Iris never rejects a page.
pub fn sanitize_badge(raw: &str) -> Option<String> {
    let clean = sanitize_text(raw, MAX_BADGE_BYTES);
    (!clean.is_empty()).then_some(clean)
}
