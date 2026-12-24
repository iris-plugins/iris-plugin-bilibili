use crate::{danmaku::DanmakuItem, danmaku_settings};
use iris_plugin_sdk::api::v2::WireU64;
use iris_plugin_sdk::api::v2::enhance::{CueContent, CueLayout, TimedCue};
use iris_plugin_sdk::api::{Color, OverlayNode, TextAlign};

pub(crate) fn timed_cue(
    item: &DanmakuItem,
    duration_ms: u64,
    area: u8,
    opacity_pct: u8,
) -> TimedCue {
    let y = danmaku_settings::position_y(&item.id, area);
    let alpha = f32::from(opacity_pct.clamp(10, 100)) / 100.0;
    let color = Color::Hex(format!("#{:06X}", item.rgb));

    let (layout, content) = match &item.layout {
        CueLayout::Scroll => (
            CueLayout::Scroll,
            CueContent::Vector {
                nodes: vec![OverlayNode::Text {
                    x: 0.0,
                    y,
                    text: item.text.clone(),
                    size: f32::from(item.size),
                    color,
                    bg: None,
                    mono: false,
                    align: TextAlign::Left,
                    opacity: alpha,
                    bold: false,
                    border: None,
                    bg_radius: None,
                    padding: None,
                    max_width: None,
                }],
            },
        ),
        CueLayout::Top | CueLayout::Bottom | CueLayout::Positioned { .. } => (
            CueLayout::Positioned { x: 0.5, y },
            CueContent::Text {
                opacity: Some(alpha),
                bg: None,
                text: item.text.clone(),
                size: item.size,
                color,
                bold: false,
            },
        ),
    };

    TimedCue {
        id: item.id.clone(),
        start_ms: WireU64(item.start_ms),
        duration_ms: WireU64(duration_ms),
        layout,
        content,
    }
}
