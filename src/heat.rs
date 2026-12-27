//! Bilibili's PBP data and per-CID danmaku density share one timeline with chapters.
use crate::{HttpFlow, WindowState, wbi};
use iris_plugin_sdk::api::v2::{
    HostCommand, Id, WireU64,
    enhance::{Chapter, HeatRange},
};
use serde_json::Value;

const MAX_MS: u64 = 7 * 24 * 3600 * 1000;
const MAX_BINS: usize = 256;

#[derive(Default)]
pub(crate) struct Timeline {
    pub chapters: Vec<Chapter>,
    duration_ms: u64,
    native: bool,
    heat: Vec<HeatRange>,
}

impl Timeline {
    pub fn set_duration(&mut self, seconds: f64) -> bool {
        let ms = (seconds * 1000.).round() as u64;
        if self.duration_ms != 0 || !(1..=MAX_MS).contains(&ms) {
            return false;
        }
        self.duration_ms = ms;
        true
    }
}

pub fn url(aid: u64, cid: u64, bvid: &str) -> String {
    let mut params = Vec::new();
    if aid != 0 {
        params.push(("aid", aid.to_string()));
    }
    params.push(("cid", cid.to_string()));
    if !bvid.is_empty() {
        params.push(("bvid", bvid.to_owned()));
    }
    params.push(("r", "loader".into()));
    format!(
        "https://bvc.bilivideo.com/pbp/data?{}",
        wbi::unsigned_query(&params)
    )
}

fn ranges(levels: &[f64], duration: u64) -> Option<Vec<HeatRange>> {
    let peak = levels.iter().copied().fold(0., f64::max);
    if peak <= 0. {
        return None;
    }
    let n = levels.len() as u64;
    Some(
        levels
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > 0.)
            .map(|(i, v)| HeatRange {
                start_ms: WireU64(i as u64 * duration / n),
                end_ms: WireU64((i as u64 + 1) * duration / n),
                intensity: (v / peak * 100.).round().max(1.) as u8,
            })
            .collect(),
    )
}

pub fn native(body: &[u8]) -> Option<Vec<HeatRange>> {
    if body.len() > 512 * 1024 {
        return None;
    }
    let json: Value = serde_json::from_slice(body).ok()?;
    let data = json["modules"]
        .as_array()?
        .iter()
        .find(|m| m["load_mode"] == "pbp")?
        .pointer("/params/data")?;
    let step = data["step_sec"].as_f64()? * 1000.;
    let points = data["events"]["default"].as_array()?;
    if step < 1. || points.len() < 2 {
        return None;
    }
    // Map PBP timestamps to intervals; reduce long series by peak, not average.
    let last = points.len() - 1;
    let duration = (step * last as f64).round() as u64;
    if duration > MAX_MS {
        return None;
    }
    let n = last.min(MAX_BINS);
    let mut levels = vec![0_f64; n];
    for (i, point) in points.iter().enumerate() {
        let value = point.as_f64().filter(|v| *v >= 0.)?;
        let bin = (i * n / last).min(n - 1);
        levels[bin] = levels[bin].max(value);
    }
    ranges(&levels, duration)
}

impl WindowState {
    // SetTimelineMeta replaces both fields, even if the requests finish out of order.
    pub fn timeline_commands(&self) -> Vec<HostCommand> {
        let Some(media) = self.active_media else {
            return Vec::new();
        };
        vec![HostCommand::SetTimelineMeta {
            media,
            generation: self.generation,
            chapters: self.timeline.chapters.clone(),
            heat: self.timeline.heat.clone(),
            skip: Vec::new(),
        }]
    }

    pub fn finish_heat(
        &mut self,
        media: Id,
        cid: u64,
        heat: Option<Vec<HeatRange>>,
    ) -> Vec<HostCommand> {
        if self.active_media != Some(media) || self.active_cid != Some(cid) {
            return Vec::new();
        }
        let Some(heat) = heat else {
            return self.update_density();
        };
        self.timeline.native = true;
        self.timeline.heat = heat;
        self.timeline_commands()
    }

    pub fn update_density(&mut self) -> Vec<HostCommand> {
        let duration = self.timeline.duration_ms;
        if self.timeline.native
            || duration == 0
            || self.danmaku.is_empty()
            || self
                .http_jobs
                .values()
                .any(|job| matches!(job.flow, HttpFlow::HighEnergy { .. }))
        {
            return Vec::new();
        }
        let n = duration.div_ceil(1000).min(MAX_BINS as u64);
        let mut counts = vec![0.; n as usize];
        for item in &self.danmaku {
            if item.start_ms < duration {
                counts[(item.start_ms * n / duration) as usize] += 1.;
            }
        }
        let Some(heat) = ranges(&counts, duration) else {
            return Vec::new();
        };
        self.timeline.heat = heat;
        self.timeline_commands()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn payload(points: Value) -> Vec<u8> {
        json!({"modules":[{"load_mode":"other"},{"load_mode":"pbp","params":{"data":{"step_sec":3,"events":{"default":points}}}}]}).to_string().into_bytes()
    }

    #[test]
    fn invalid_native_data_allows_fallback_and_long_curves_keep_peaks() {
        assert!(native(b"<!DOCTYPE html>").is_none());
        for invalid in [json!([]), json!([0, 0]), json!([0, -1]), json!([1, null])] {
            assert!(native(&payload(invalid)).is_none());
        }
        let mut points = vec![1.; 1025];
        points[513] = 1000.;
        let heat = native(&payload(json!(points))).unwrap();
        assert_eq!(heat.len(), MAX_BINS);
        assert_eq!(heat[128].intensity, 100);
        assert_eq!(heat.last().unwrap().end_ms.0, 3072000);
        assert!(
            heat.windows(2)
                .all(|pair| pair[0].end_ms == pair[1].start_ms)
        );
    }

    #[test]
    fn delayed_duration_density_native_priority_and_stale_part() {
        let mut state = WindowState {
            active_media: Some(Id(1)),
            active_cid: Some(42),
            danmaku: crate::danmaku::parse_danmaku_xml(
                r#"<i><d p="1">a</d><d p="1.2">b</d><d p="3">c</d><d p="9">outside</d></i>"#,
            ),
            ..Default::default()
        };
        assert!(state.update_density().is_empty());
        assert!(state.timeline.set_duration(5.));
        assert!(!state.update_density().is_empty());
        assert_eq!(
            state
                .timeline
                .heat
                .iter()
                .map(|r| r.intensity)
                .collect::<Vec<_>>(),
            [100, 50]
        );
        let data = native(&payload(json!([0, 17044, 12558, 5411.5])));
        assert!(state.finish_heat(Id(1), 41, data.clone()).is_empty());
        assert!(!state.finish_heat(Id(1), 42, data).is_empty());
        assert!(state.update_density().is_empty());
        assert_eq!(state.timeline.heat[0].start_ms.0, 3000);
    }
}
