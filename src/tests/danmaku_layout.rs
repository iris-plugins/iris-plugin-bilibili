use super::*;
use crate::danmaku::{self, DanmakuItem};
use iris_plugin_sdk::api::v2::{WireU64, enhance::CueLayout};
use iris_plugin_sdk::api::{OverlayNode, v2::enhance::CueContent};

fn cue_y(cue: &iris_plugin_sdk::api::v2::enhance::TimedCue) -> f32 {
    match &cue.layout {
        CueLayout::Positioned { y, .. } => *y,
        CueLayout::Scroll => {
            let CueContent::Vector { nodes } = &cue.content else {
                panic!("scrolling danmaku must expose a positioned text node");
            };
            let OverlayNode::Text { y, .. } = &nodes[0] else {
                panic!("scrolling danmaku must use a text node");
            };
            *y
        }
        _ => panic!("unsupported danmaku layout"),
    }
}

#[test]
fn selected_area_keeps_scroll_and_fixed_cues_inside_its_vertical_band() {
    use crate::danmaku_settings::position_y;

    let items = danmaku::parse_danmaku_xml(
        r#"<i><d p="1,1,25,16777215,0,0,0,1">滚动</d><d p="2,5,25,16777215,0,0,0,2">顶部</d><d p="3,4,25,16777215,0,0,0,3">底部</d></i>"#,
    );
    let window = OverlayWindow {
        revision: Id(1),
        start_ms: WireU64(0),
        end_ms: WireU64(10_000),
    };

    for area in [25, 50, 75, 100] {
        for id in ["dm.1", "dm.2", "dm.3", "dm.4"] {
            let y = position_y(id, area);
            assert!((0.0..=f32::from(area) / 100.0).contains(&y));
        }

        let cues = danmaku::cues_for_window_with_settings(&items, &window, 60, area, 100, 100);
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].layout, CueLayout::Scroll);
        let CueContent::Vector { nodes } = &cues[0].content else {
            panic!("scrolling danmaku must keep the host scroll layout");
        };
        let OverlayNode::Text { opacity, .. } = &nodes[0] else {
            panic!("scrolling danmaku must expose a positioned text node");
        };
        assert!((0.0..=f32::from(area) / 100.0).contains(&cue_y(&cues[0])));
        assert_eq!(*opacity, 0.6);

        for cue in cues.iter().skip(1) {
            let CueLayout::Positioned { y, .. } = &cue.layout else {
                panic!("fixed danmaku must use its selected vertical position");
            };
            assert!((0.0..=f32::from(area) / 100.0).contains(y));
        }
    }
    assert_ne!(position_y("dm.1", 25), position_y("dm.1", 50));
}

#[test]
fn overlapping_cues_use_separate_rows_and_skip_only_when_all_rows_are_busy() {
    let mut items: Vec<_> = (0..64)
        .map(|index| {
            let layout = match index {
                0 | 1 => CueLayout::Scroll,
                2 => CueLayout::Top,
                _ => CueLayout::Bottom,
            };
            DanmakuItem {
                id: format!("dm.{index}"),
                start_ms: 1_000,
                duration_ms: if matches!(layout, CueLayout::Scroll) {
                    8_000
                } else {
                    4_500
                },
                layout,
                size: 25,
                rgb: 0xFFFFFF,
                text: format!("弹幕 {index}"),
            }
        })
        .collect();
    items.extend((64..67).map(|index| DanmakuItem {
        id: format!("dm.{index}"),
        start_ms: 10_000,
        duration_ms: 8_000,
        layout: CueLayout::Scroll,
        size: 25,
        rgb: 0xFFFFFF,
        text: format!("弹幕 {index}"),
    }));
    let window = OverlayWindow {
        revision: Id(1),
        start_ms: WireU64(0),
        end_ms: WireU64(20_000),
    };

    let cues = danmaku::cues_for_window_with_settings(&items, &window, 85, 25, 30, 100);

    assert_eq!(cues.len(), 4);
    assert!(cues.iter().any(|cue| cue.start_ms.0 == 10_000));
    let first_rows: Vec<_> = cues
        .iter()
        .filter(|cue| cue.start_ms.0 == 1_000)
        .map(cue_y)
        .collect();
    assert_eq!(first_rows.len(), 3);
    for (index, first) in cues.iter().enumerate() {
        for second in cues.iter().skip(index + 1) {
            let first_end = first.start_ms.0.saturating_add(first.duration_ms.0);
            let second_end = second.start_ms.0.saturating_add(second.duration_ms.0);
            let same_row = (cue_y(first) - cue_y(second)).abs() < f32::EPSILON;
            assert!(!same_row || first_end <= second.start_ms.0 || second_end <= first.start_ms.0);
        }
    }
}

#[test]
fn dense_scrolling_cues_reuse_rows_after_estimated_text_clearance() {
    let items: Vec<_> = (0..64)
        .map(|index| DanmakuItem {
            id: format!("dm.{index}"),
            start_ms: 1_000 + index * 100,
            duration_ms: 8_000,
            layout: CueLayout::Scroll,
            size: 25,
            rgb: 0xFFFFFF,
            text: format!("弹幕 {index}"),
        })
        .collect();
    let window = OverlayWindow {
        revision: Id(1),
        start_ms: WireU64(0),
        end_ms: WireU64(20_000),
    };

    let cues = danmaku::cues_for_window_with_settings(&items, &window, 85, 25, 100, 100);

    assert!(cues.len() > 3);
    for (index, first) in cues.iter().enumerate() {
        for second in cues.iter().skip(index + 1) {
            if (cue_y(first) - cue_y(second)).abs() >= f32::EPSILON {
                continue;
            }
            let first_item = items.iter().find(|item| item.id == first.id).unwrap();
            let second_item = items.iter().find(|item| item.id == second.id).unwrap();
            let clearance = crate::danmaku_layout::scroll_row_clearance_ms_for_text(
                first_item,
                second_item,
                first.duration_ms.0,
            );
            assert!(second.start_ms.0 - first.start_ms.0 >= clearance);
        }
    }
}

#[test]
fn quarter_area_at_thirty_percent_keeps_short_comments_readable() {
    let items: Vec<_> = (0..240)
        .map(|index| DanmakuItem {
            id: format!("dm.{index}"),
            start_ms: index * 250,
            duration_ms: 8_000,
            layout: CueLayout::Scroll,
            size: 25,
            rgb: 0xFFFFFF,
            text: "看得清的弹幕".into(),
        })
        .collect();
    let window = OverlayWindow {
        revision: Id(1),
        start_ms: WireU64(0),
        end_ms: WireU64(60_000),
    };

    let cues = danmaku::cues_for_window_with_settings(&items, &window, 85, 25, 30, 100);

    assert!(cues.len() >= 60);
    for (index, first) in cues.iter().enumerate() {
        for second in cues.iter().skip(index + 1) {
            if (cue_y(first) - cue_y(second)).abs() >= f32::EPSILON {
                continue;
            }
            let first_item = items.iter().find(|item| item.id == first.id).unwrap();
            let second_item = items.iter().find(|item| item.id == second.id).unwrap();
            let clearance = crate::danmaku_layout::scroll_row_clearance_ms_for_text(
                first_item,
                second_item,
                first.duration_ms.0,
            );
            assert!(second.start_ms.0 - first.start_ms.0 >= clearance);
        }
    }
}

#[test]
fn density_reduces_cues_and_keeps_overlapping_windows_stable() {
    let items: Vec<_> = (0..600)
        .map(|i| DanmakuItem {
            id: format!("dm.{i}"),
            start_ms: i * 2_500,
            duration_ms: 8_000,
            layout: CueLayout::Scroll,
            size: 25,
            rgb: 0xFFFFFF,
            text: format!("弹幕 {i}"),
        })
        .collect();
    let window = |start| OverlayWindow {
        revision: Id(1),
        start_ms: WireU64(start),
        end_ms: WireU64(start + 150_000),
    };
    let full_schedule = crate::danmaku_layout::DanmakuSchedule::new(&items, 25, 100, 100);
    let sparse_schedule = crate::danmaku_layout::DanmakuSchedule::new(&items, 25, 25, 100);
    let full = crate::danmaku_layout::cues_for_window_with_schedule(
        &items,
        &full_schedule,
        &window(0),
        85,
    );
    let sparse = crate::danmaku_layout::cues_for_window_with_schedule(
        &items,
        &sparse_schedule,
        &window(0),
        85,
    );
    let next = crate::danmaku_layout::cues_for_window_with_schedule(
        &items,
        &sparse_schedule,
        &window(8_000),
        85,
    );

    assert!(sparse.len() < full.len());
    assert!(sparse_schedule.matches(&items, 25, 25, 100));
    assert!(!sparse_schedule.matches(&items, 25, 25, 50));
    let overlap = |cues: &[iris_plugin_sdk::api::v2::enhance::TimedCue]| {
        cues.iter()
            .filter(|cue| (8_000..16_000).contains(&cue.start_ms.0))
            .map(|cue| (cue.id.clone(), cue_y(cue)))
            .collect::<Vec<_>>()
    };
    assert_eq!(overlap(&sparse), overlap(&next));
}
