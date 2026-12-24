use crate::{
    danmaku::{DanmakuItem, SCROLL_MS},
    danmaku_settings,
};
use iris_plugin_sdk::api::v2::WireU64;
use iris_plugin_sdk::api::v2::enhance::{CueContent, CueLayout, OverlayWindow, TimedCue};
use iris_plugin_sdk::api::{Color, OverlayNode, TextAlign};

const PER_INTERVAL: usize = 64;
const NO_LANE: u8 = u8::MAX;
const MIN_VIEWPORT_WIDTH_PX: u64 = 640;
const ROW_GAP_PX: u64 = 24;

#[derive(Clone, Copy, Default)]
struct LaneState {
    fixed_until_ms: u64,
    scroll_until_ms: u64,
    last_scroll_start_ms: Option<u64>,
    last_scroll_width_px: u64,
}

#[derive(Clone)]
pub(crate) struct DanmakuSchedule {
    area_pct: u8,
    density_pct: u8,
    speed_pct: u8,
    lanes: Vec<u8>,
}

impl DanmakuSchedule {
    /// Assigns sampled cues to rows with estimated horizontal clearance.
    pub(crate) fn new(items: &[DanmakuItem], area_pct: u8, density_pct: u8, speed_pct: u8) -> Self {
        let mut schedule = Self {
            area_pct: danmaku_settings::normalize_area(area_pct),
            density_pct: danmaku_settings::normalize_density(density_pct),
            speed_pct: danmaku_settings::normalize_speed(speed_pct),
            lanes: vec![NO_LANE; items.len()],
        };
        let mut lanes = vec![LaneState::default(); danmaku_settings::lane_count(area_pct)];
        let mut group_start = 0;
        for group in items.chunk_by(|a, b| a.start_ms / SCROLL_MS == b.start_ms / SCROLL_MS) {
            schedule_group(
                group,
                group_start,
                &mut lanes,
                schedule.area_pct,
                schedule.density_pct,
                schedule.speed_pct,
                &mut schedule.lanes,
            );
            group_start += group.len();
        }
        schedule
    }

    /// Checks whether the cached lanes still match the current source and settings.
    pub(crate) fn matches(
        &self,
        items: &[DanmakuItem],
        area_pct: u8,
        density_pct: u8,
        speed_pct: u8,
    ) -> bool {
        self.lanes.len() == items.len()
            && self.area_pct == danmaku_settings::normalize_area(area_pct)
            && self.density_pct == danmaku_settings::normalize_density(density_pct)
            && self.speed_pct == danmaku_settings::normalize_speed(speed_pct)
    }
}

pub(crate) fn cues_for_window(
    items: &[DanmakuItem],
    window: &OverlayWindow,
    opacity_pct: u8,
    area_pct: u8,
    density_pct: u8,
    speed_pct: u8,
) -> Vec<TimedCue> {
    let schedule = DanmakuSchedule::new(items, area_pct, density_pct, speed_pct);
    cues_for_window_with_schedule(items, &schedule, window, opacity_pct)
}

pub(crate) fn cues_for_window_with_schedule(
    items: &[DanmakuItem],
    schedule: &DanmakuSchedule,
    window: &OverlayWindow,
    opacity_pct: u8,
) -> Vec<TimedCue> {
    let start_bound = window.start_ms.0;
    let end_bound = window.end_ms.0;
    if end_bound <= start_bound || schedule.lanes.len() != items.len() {
        return Vec::new();
    }

    let first = items.partition_point(|item| item.start_ms < start_bound);
    let last = items.partition_point(|item| item.start_ms < end_bound);
    let mut cues = Vec::with_capacity((last - first).min(128));
    for index in first..last {
        let lane = schedule.lanes[index];
        if lane == NO_LANE {
            continue;
        }
        let item = &items[index];
        let duration_ms =
            cue_duration_ms(item, schedule.speed_pct).min(end_bound.saturating_sub(item.start_ms));
        if duration_ms >= 500 {
            cues.push(timed_cue(
                item,
                duration_ms,
                danmaku_settings::lane_y(usize::from(lane), schedule.area_pct),
                opacity_pct,
            ));
        }
    }
    cues
}

fn schedule_group(
    group: &[DanmakuItem],
    group_start: usize,
    lane_states: &mut [LaneState],
    area_pct: u8,
    density_pct: u8,
    speed_pct: u8,
    lanes: &mut [u8],
) {
    let base_count = group.len().min(PER_INTERVAL);
    let count = danmaku_settings::sample_limit(base_count, density_pct);
    for index in 0..count {
        let item = &group[index * group.len() / count];
        let duration_ms = cue_duration_ms(item, speed_pct);
        let Some(lane) = reserve_lane(item, duration_ms, lane_states, area_pct) else {
            continue;
        };
        lanes[group_start + index * group.len() / count] = lane as u8;
    }
}

fn cue_duration_ms(item: &DanmakuItem, speed_pct: u8) -> u64 {
    if matches!(&item.layout, CueLayout::Scroll) {
        danmaku_settings::scroll_duration_ms(item.duration_ms, speed_pct)
    } else {
        item.duration_ms
    }
}

fn reserve_lane(
    item: &DanmakuItem,
    duration_ms: u64,
    lanes: &mut [LaneState],
    area_pct: u8,
) -> Option<usize> {
    let preferred = danmaku_settings::preferred_lane(&item.id, area_pct);
    let is_scroll = matches!(&item.layout, CueLayout::Scroll);
    let width_px = estimated_text_width_px(item);
    for offset in 0..lanes.len() {
        let lane = (preferred + offset) % lanes.len();
        let state = &mut lanes[lane];
        let available = if is_scroll {
            state.fixed_until_ms <= item.start_ms
                && state.last_scroll_start_ms.is_none_or(|previous_start| {
                    let previous_width_px = state.last_scroll_width_px;
                    item.start_ms.saturating_sub(previous_start)
                        >= scroll_clearance_ms(previous_width_px, width_px, duration_ms)
                })
        } else {
            state.fixed_until_ms <= item.start_ms && state.scroll_until_ms <= item.start_ms
        };
        if available {
            if is_scroll {
                state.last_scroll_start_ms = Some(item.start_ms);
                state.last_scroll_width_px = width_px;
                state.scroll_until_ms = item.start_ms.saturating_add(duration_ms);
            } else {
                state.fixed_until_ms = item.start_ms.saturating_add(duration_ms);
            }
            return Some(lane);
        }
    }
    None
}

fn estimated_text_width_px(item: &DanmakuItem) -> u64 {
    let width_em_hundredths: u64 = item
        .text
        .chars()
        .map(|character| {
            if character.is_ascii_whitespace() {
                35
            } else if character.is_ascii() {
                60
            } else {
                100
            }
        })
        .sum();
    width_em_hundredths
        .saturating_mul(u64::from(item.size))
        .div_ceil(100)
}

fn scroll_clearance_ms(previous_width_px: u64, next_width_px: u64, duration_ms: u64) -> u64 {
    let distance_px = previous_width_px
        .max(next_width_px)
        .saturating_add(ROW_GAP_PX);
    u64::try_from(
        u128::from(distance_px)
            .saturating_mul(u128::from(duration_ms))
            .div_ceil(u128::from(MIN_VIEWPORT_WIDTH_PX * 2)),
    )
    .unwrap_or(u64::MAX)
}

#[cfg(test)]
pub(crate) fn scroll_row_clearance_ms_for_text(
    previous: &DanmakuItem,
    next: &DanmakuItem,
    duration_ms: u64,
) -> u64 {
    scroll_clearance_ms(
        estimated_text_width_px(previous),
        estimated_text_width_px(next),
        duration_ms,
    )
}

pub(crate) fn timed_cue(item: &DanmakuItem, duration_ms: u64, y: f32, opacity_pct: u8) -> TimedCue {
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
