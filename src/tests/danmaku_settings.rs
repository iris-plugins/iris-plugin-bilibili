use super::*;

#[test]
fn area_defaults_to_quarter_and_old_preferences_still_load() {
    assert_eq!(Preferences::default().danmaku_area, 25);
    assert_eq!(Preferences::default().danmaku_speed, 100);

    let old = serde_json::from_value::<Preferences>(json!({
        "danmaku_enabled": true,
        "danmaku_opacity": 80,
        "preferred_qn": 120,
        "preferred_codec": "hevc"
    }))
    .unwrap();

    assert_eq!(old.danmaku_area, 25);
    assert_eq!(old.danmaku_density, 100);
    assert_eq!(old.danmaku_speed, 100);
}

#[test]
fn area_and_speed_options_are_bounded_and_area_cycles() {
    use crate::danmaku_settings::{
        area_short_label, next_area, normalize_area, normalize_density, normalize_speed,
    };

    assert_eq!([25, 50, 75, 100].map(normalize_area), [25, 50, 75, 100]);
    assert_eq!(normalize_area(40), 25);
    assert_eq!([25, 50, 75, 100].map(next_area), [50, 75, 100, 25]);
    assert_eq!(next_area(40), 50);
    assert_eq!(
        [25, 50, 75, 100].map(area_short_label),
        ["1/4", "1/2", "3/4", "全屏"]
    );
    assert_eq!(normalize_density(0), 10);
    assert_eq!(normalize_density(45), 45);
    assert_eq!(normalize_density(120), 100);
    assert_eq!(normalize_speed(0), 50);
    assert_eq!(normalize_speed(40), 50);
    assert_eq!(normalize_speed(100), 100);
    assert_eq!(normalize_speed(160), 150);
}

#[test]
fn scroll_speed_scales_duration_inversely() {
    use crate::danmaku_settings::scroll_duration_ms;

    assert_eq!(scroll_duration_ms(8_000, 50), 16_000);
    assert_eq!(scroll_duration_ms(8_000, 100), 8_000);
    assert_eq!(scroll_duration_ms(8_000, 150), 5_334);
}

#[test]
fn density_scales_the_interval_sample_without_dropping_a_sparse_interval() {
    use crate::danmaku_settings::sample_limit;

    assert_eq!(sample_limit(64, 100), 64);
    assert_eq!(sample_limit(64, 50), 32);
    assert_eq!(sample_limit(64, 25), 16);
    assert_eq!(sample_limit(3, 10), 1);
    assert_eq!(sample_limit(0, 50), 0);
}

#[test]
fn selected_area_keeps_scroll_and_fixed_cues_inside_its_vertical_band() {
    use crate::danmaku;
    use crate::danmaku_settings::position_y;
    use iris_plugin_sdk::api::v2::{WireU64, enhance::CueLayout};
    use iris_plugin_sdk::api::{OverlayNode, v2::enhance::CueContent};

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
        let OverlayNode::Text { y, opacity, .. } = &nodes[0] else {
            panic!("scrolling danmaku must expose a positioned text node");
        };
        assert!((0.0..=f32::from(area) / 100.0).contains(y));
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
fn density_reduces_cues_and_keeps_overlapping_windows_stable() {
    use crate::danmaku::{self, DanmakuItem};
    use iris_plugin_sdk::api::v2::{WireU64, enhance::CueLayout};

    let items: Vec<_> = (0..600)
        .map(|i| DanmakuItem {
            id: format!("dm.{i}"),
            start_ms: i * 250,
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
    let full = danmaku::cues_for_window_with_settings(&items, &window(0), 85, 25, 100, 100);
    let sparse = danmaku::cues_for_window_with_settings(&items, &window(0), 85, 25, 25, 100);
    let next = danmaku::cues_for_window_with_settings(&items, &window(8_000), 85, 25, 25, 100);

    assert!(sparse.len() < full.len());
    let overlap = |cues: &[iris_plugin_sdk::api::v2::enhance::TimedCue]| {
        cues.iter()
            .filter(|cue| (8_000..16_000).contains(&cue.start_ms.0))
            .map(|cue| cue.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(overlap(&sparse), overlap(&next));
}

#[test]
fn speed_changes_only_scroll_duration() {
    use crate::danmaku;
    use iris_plugin_sdk::api::v2::{WireU64, enhance::CueLayout};

    let items = danmaku::parse_danmaku_xml(
        r#"<i><d p="1,1,25,16777215,0,0,0,1">滚动</d><d p="2,5,25,16777215,0,0,0,2">固定</d></i>"#,
    );
    let window = OverlayWindow {
        revision: Id(1),
        start_ms: WireU64(0),
        end_ms: WireU64(60_000),
    };
    let slow = danmaku::cues_for_window_with_settings(&items, &window, 85, 25, 100, 50);
    let normal = danmaku::cues_for_window_with_settings(&items, &window, 85, 25, 100, 100);

    assert_eq!(slow[0].layout, CueLayout::Scroll);
    assert_eq!(slow[0].duration_ms.0, 16_000);
    assert_eq!(normal[0].duration_ms.0, 8_000);
    assert!(matches!(slow[1].layout, CueLayout::Positioned { .. }));
    assert_eq!(slow[1].duration_ms.0, 4_500);
}

#[test]
fn sidebar_exposes_every_area_choice_and_density_action() {
    let panel = crate::ui::build_sidebar(
        &StoredSession::default(),
        &Preferences::default(),
        &WindowState::default(),
    );
    let serialized = serde_json::to_string(&panel).unwrap();

    for value in ["25", "50", "75", "100"] {
        assert!(serialized.contains(&format!("\"value\":\"{value}\"")));
    }
    assert!(serialized.contains("set_danmaku_area"));
    assert!(serialized.contains("set_danmaku_density"));
    assert!(serialized.contains("set_danmaku_speed"));
}

#[test]
fn playback_status_exposes_current_area_and_cycle_action() {
    let prefs = Preferences::default();
    let state = WindowState {
        now_playing: Some(crate::library::NowPlaying {
            title: "测试视频".into(),
            ..Default::default()
        }),
        ..Default::default()
    };

    let serialized = serde_json::to_string(&crate::ui::build_statuses(&prefs, &state)).unwrap();

    assert!(serialized.contains("1/4"));
    assert!(serialized.contains("cycle_danmaku_area"));
}

#[test]
fn danmaku_settings_actions_update_persisted_preferences() {
    let mut plugin = BilibiliPlugin::default();
    let mut state = WindowState::default();
    let mut host = MockHost::default();

    plugin
        .handle_action(
            &mut state,
            "set_danmaku_area",
            Some("50".into()),
            &mut host,
            1,
        )
        .unwrap();
    plugin
        .handle_action(
            &mut state,
            "set_danmaku_density",
            Some("30".into()),
            &mut host,
            1,
        )
        .unwrap();
    plugin
        .handle_action(&mut state, "cycle_danmaku_area", None, &mut host, 1)
        .unwrap();
    plugin
        .handle_action(
            &mut state,
            "set_danmaku_speed",
            Some("60".into()),
            &mut host,
            1,
        )
        .unwrap();

    assert_eq!(plugin.prefs.danmaku_area, 75);
    assert_eq!(plugin.prefs.danmaku_density, 30);
    assert_eq!(plugin.prefs.danmaku_speed, 60);

    let persisted: Preferences = host
        .tasks
        .iter()
        .rev()
        .find_map(|(_, task)| match task {
            Task::StateWrite {
                key,
                value: Some(raw),
            } if key == "prefs" => serde_json::from_str(raw).ok(),
            _ => None,
        })
        .expect("danmaku settings are written to plugin state");
    assert_eq!(persisted.danmaku_area, 75);
    assert_eq!(persisted.danmaku_density, 30);
    assert_eq!(persisted.danmaku_speed, 60);
}
