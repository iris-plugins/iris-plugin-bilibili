//! 简介 parsing (UGC `view/detail`, PGC `pgc/view/web/season`, Cheese
//! `pugv/view/web/season/v2`) and its `RichText` rendering.

use iris_plugin_sdk::{
    api::{Widget, content::TextContent},
    serde_json::Value,
};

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

/// Parses the `data` envelope of `view/detail` (code must be 0).
pub fn parse_view_detail(_json: &Value) -> Result<VideoIntro, String> {
    Err("view/detail parser not implemented".into())
}

/// Builds the intro from a `pgc/view/web/season` `result` envelope, focused on `ep_id`.
pub fn intro_from_pgc_season(_json: &Value, _ep_id: Option<u64>) -> Result<VideoIntro, String> {
    Err("pgc season intro not implemented".into())
}

/// Builds the intro from a `pugv/view/web/season/v2` `data` envelope, focused on `ep_id`.
pub fn intro_from_cheese_season(_json: &Value, _ep_id: Option<u64>) -> Result<VideoIntro, String> {
    Err("cheese season intro not implemented".into())
}

/// Structured text for the intro (`TextContent::Blocks`), within host RichText limits.
pub fn intro_text(_intro: &VideoIntro) -> TextContent {
    TextContent::plain("")
}

/// The 简介 `RichText` widget (`expandable` when `max_lines` is set).
pub fn intro_widget(id: &str, intro: &VideoIntro, max_lines: Option<u16>) -> Widget {
    Widget::RichText {
        id: id.to_owned(),
        content: intro_text(intro),
        max_lines,
        expandable: max_lines.is_some(),
    }
}
