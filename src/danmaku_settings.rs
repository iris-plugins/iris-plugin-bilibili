const AREA_OPTIONS: [u8; 4] = [25, 50, 75, 100];
const AREA_LABELS: [&str; 4] = ["1/4", "1/2", "3/4", "全屏"];
const MIN_DENSITY: u8 = 10;
const MAX_DENSITY: u8 = 100;
const MIN_SPEED: u8 = 50;
const MAX_SPEED: u8 = 150;
const MIN_ROW_SPACING: f32 = 0.065;
const VERTICAL_PADDING: f32 = 0.025;

pub(crate) fn normalize_area(area: u8) -> u8 {
    if AREA_OPTIONS.contains(&area) {
        area
    } else {
        AREA_OPTIONS[0]
    }
}

pub(crate) fn next_area(area: u8) -> u8 {
    let current = normalize_area(area);
    let index = AREA_OPTIONS
        .iter()
        .position(|candidate| *candidate == current)
        .unwrap_or(0);
    AREA_OPTIONS[(index + 1) % AREA_OPTIONS.len()]
}

pub(crate) fn area_short_label(area: u8) -> &'static str {
    let area = normalize_area(area);
    let index = AREA_OPTIONS
        .iter()
        .position(|candidate| *candidate == area)
        .unwrap_or(0);
    AREA_LABELS[index]
}

pub(crate) fn normalize_density(density: u8) -> u8 {
    density.clamp(MIN_DENSITY, MAX_DENSITY)
}

pub(crate) fn normalize_speed(speed: u8) -> u8 {
    speed.clamp(MIN_SPEED, MAX_SPEED)
}

pub(crate) fn scroll_duration_ms(duration_ms: u64, speed: u8) -> u64 {
    duration_ms
        .saturating_mul(100)
        .div_ceil(u64::from(normalize_speed(speed)))
}

pub(crate) fn sample_limit(candidate_count: usize, density: u8) -> usize {
    let density = usize::from(normalize_density(density));
    candidate_count
        .saturating_mul(density)
        .div_ceil(usize::from(MAX_DENSITY))
        .min(candidate_count)
}

#[cfg(test)]
pub(crate) fn position_y(id: &str, area: u8) -> f32 {
    lane_y(preferred_lane(id, area), area)
}

pub(crate) fn lane_count(area: u8) -> usize {
    let height = f32::from(normalize_area(area)) / 100.0;
    let usable_height = (height - VERTICAL_PADDING * 2.0).max(0.0);
    ((usable_height / MIN_ROW_SPACING).floor() as usize).max(1)
}

pub(crate) fn preferred_lane(id: &str, area: u8) -> usize {
    (stable_hash(id) % lane_count(area) as u64) as usize
}

pub(crate) fn lane_y(lane: usize, area: u8) -> f32 {
    let height = f32::from(normalize_area(area)) / 100.0;
    let usable_height = (height - VERTICAL_PADDING * 2.0).max(0.0);
    let row_count = lane_count(area);
    let row_height = usable_height / row_count as f32;
    let row = lane.min(row_count - 1) as f32;
    (VERTICAL_PADDING + (row + 0.5) * row_height).min((height - VERTICAL_PADDING).max(0.0))
}

fn stable_hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}
