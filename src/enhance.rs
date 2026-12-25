//! Media enhancement helpers: CID lookup (UGC, Bangumi, Collections, and B站课堂 Cheese),
//! danmaku windowing, WBI-signed `/x/player/wbi/v2` (`bvid` or `aid` + `cid`), and
//! sequential BCC -> WebVTT subtitle artifact staging.

use crate::{
    BilibiliPlugin, HttpFlow, PendingSubtitleArtifact, WindowState,
    danmaku::{self, SubtitleTrackMeta},
    playback::VideoMeta,
    wbi,
};
use iris_plugin_sdk::{
    api::v2::{
        HostCommand, Id, LogLevel,
        enhance::{EnhancementResource, SubtitleFormat},
        task::{ArtifactFormat, Task},
        task_result::{ArtifactResult, ArtifactWriterResult},
    },
    client::{Host, completed},
    serde_json::{self, Value},
};

use std::collections::VecDeque;

const MAX_CID_CACHE: usize = 256;

#[cfg(test)]
pub(crate) type CidInfo = (String, u64, u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CidRecord {
    pub bvid: String,
    pub aid: u64,
    pub cid: u64,
    pub ep_id: Option<u64>,
    pub season_id: Option<u64>,
    pub is_cheese: bool,
}

#[cfg(test)]
impl CidRecord {
    pub(crate) fn into_tuple(self) -> CidInfo {
        (self.bvid, self.aid, self.cid)
    }
}

#[derive(Default)]
pub(crate) struct CidCache {
    pub(crate) entries: VecDeque<(String, CidRecord)>,
}

impl CidCache {
    pub(crate) fn insert(&mut self, key: String, val: CidRecord) {
        if key.is_empty() {
            return;
        }
        self.entries.retain(|(k, _)| k != &key);
        while self.entries.len() >= MAX_CID_CACHE {
            self.entries.pop_front();
        }
        self.entries.push_back((key, val));
    }

    pub(crate) fn get(&self, key: &str) -> Option<&CidRecord> {
        self.entries
            .iter()
            .rev()
            .find_map(|(k, v)| (k == key).then_some(v))
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

impl BilibiliPlugin {
    pub(crate) fn lookup_playing_record(&self, uri: &str) -> Option<CidRecord> {
        if let Some((source_id, entry_id)) = wbi::parse_plugin_uri(uri) {
            let scoped = format!("{source_id}/{}", entry_id.trim_start_matches('/'));
            if let Some(found) = self.cid_lookup.get(&scoped) {
                return Some(found.clone());
            }
            if let Some(found) = self.cid_lookup.get(&entry_id) {
                return Some(found.clone());
            }
            if let Some(rest) = entry_id.strip_prefix("ugc:") {
                let (vid, cid_s) = rest.split_once(':')?;
                let cid = cid_s.parse::<u64>().ok()?;
                if let Some(aid_s) = vid.strip_prefix("av")
                    && let Ok(aid) = aid_s.parse::<u64>()
                {
                    return Some(CidRecord {
                        bvid: String::new(),
                        aid,
                        cid,
                        ep_id: None,
                        season_id: None,
                        is_cheese: false,
                    });
                }
                return Some(CidRecord {
                    bvid: vid.to_owned(),
                    aid: 0,
                    cid,
                    ep_id: None,
                    season_id: None,
                    is_cheese: false,
                });
            }
            if let Some(wbi::BiliTarget::CheeseEpisode(ep_id)) = wbi::parse_target(&entry_id)
                && let Some((aid, cid, season_id)) = self.lookup_cheese_ep_ids(ep_id)
            {
                return Some(CidRecord {
                    bvid: String::new(),
                    aid,
                    cid,
                    ep_id: Some(ep_id),
                    season_id,
                    is_cheese: true,
                });
            }
            return None;
        }
        self.cid_lookup.get(uri).cloned()
    }

    #[cfg(test)]
    pub(super) fn lookup_playing_cid(&self, uri: &str) -> Option<(String, u64, u64)> {
        self.lookup_playing_record(uri).map(CidRecord::into_tuple)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fetch_enhancements(
        &self,
        state: &mut WindowState,
        media: Id,
        bvid: &str,
        aid: u64,
        cid: u64,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let _ = self.start_http(
            state,
            "GET",
            format!("https://api.bilibili.com/x/v1/dm/list.so?oid={cid}"),
            true,
            None,
            HttpFlow::DanmakuXml { media, cid },
            host,
        );
        if bvid.is_empty() && aid == 0 {
            return Vec::new();
        }
        if self.wbi.mixin().is_none() {
            state.needs_wbi_player_v2 = true;
            let _ = self.ensure_nav_in_flight(state, host);
            return Vec::new();
        }
        state.needs_wbi_player_v2 = false;
        self.request_player_v2(state, media, bvid, aid, cid, false, host, now_secs)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn request_player_v2(
        &self,
        state: &mut WindowState,
        media: Id,
        bvid: &str,
        aid: u64,
        cid: u64,
        retried_wbi: bool,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        if bvid.is_empty() && aid == 0 {
            return Vec::new();
        }
        let mut params = vec![("cid", cid.to_string())];
        if !bvid.is_empty() {
            params.push(("bvid", bvid.to_owned()));
        } else if aid > 0 {
            params.push(("aid", aid.to_string()));
        }
        let used_mixin = self.wbi.mixin();
        let q = if let Some(mixin) = used_mixin.as_deref() {
            if now_secs == 0 {
                return vec![HostCommand::Log {
                    level: LogLevel::Warn,
                    message: "bilibili: system wall clock unavailable (now_ms == 0); skipping WBI-signed player/v2 request".into(),
                }];
            }
            wbi::sign_wbi_query(&params, mixin, now_secs)
        } else {
            wbi::unsigned_query(&params)
        };
        let _ = self.start_http(
            state,
            "GET",
            format!("https://api.bilibili.com/x/player/wbi/v2?{q}"),
            true,
            None,
            HttpFlow::PlayerV2 {
                media,
                cid,
                retried_wbi,
                used_mixin,
            },
            host,
        );
        Vec::new()
    }

    pub(super) fn push_danmaku_window(
        &self,
        state: &mut WindowState,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if !self.prefs.danmaku_enabled {
            return Vec::new();
        }
        let (Some(media), Some(win)) = (state.active_media, state.overlay_window.as_ref()) else {
            return Vec::new();
        };
        if state.danmaku.is_empty() {
            return Vec::new();
        }
        if state.danmaku_schedule.as_ref().is_none_or(|schedule| {
            !schedule.matches(
                &state.danmaku,
                self.prefs.danmaku_area,
                self.prefs.danmaku_density,
                self.prefs.danmaku_speed,
            )
        }) {
            state.danmaku_schedule = Some(crate::danmaku_layout::DanmakuSchedule::new(
                &state.danmaku,
                self.prefs.danmaku_area,
                self.prefs.danmaku_density,
                self.prefs.danmaku_speed,
            ));
        }
        let Some(schedule) = state.danmaku_schedule.as_ref() else {
            return Vec::new();
        };
        let cues = crate::danmaku_layout::cues_for_window_with_schedule(
            &state.danmaku,
            schedule,
            win,
            self.prefs.danmaku_opacity,
        );
        let Ok(bytes) = serde_json::to_vec(&cues) else {
            return Vec::new();
        };
        let Ok(blob) = host.blob(&bytes) else {
            return Vec::new();
        };
        vec![HostCommand::SetTimedOverlay {
            media,
            generation: state.overlay_gen,
            track: "danmaku".into(),
            window_revision: win.revision,
            cues: blob,
        }]
    }

    pub(super) fn handle_sub_artifact_completed(
        &self,
        state: &mut WindowState,
        mut sub_job: PendingSubtitleArtifact,
        result: Value,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if sub_job.writer.is_none() {
            let Ok(opened) = completed::<ArtifactWriterResult>(result) else {
                return Vec::new();
            };
            if state.active_media != Some(sub_job.media) {
                host.close(opened.artifact_writer);
                return Vec::new();
            }
            let Ok(blob) = host.blob(&sub_job.vtt_bytes) else {
                host.close(opened.artifact_writer);
                return Vec::new();
            };
            let write_res = host.submit(&Task::ArtifactWrite {
                handle: opened.artifact_writer,
                blob,
                finish: true,
            });
            host.close(blob);
            if let Ok(next_op) = write_res {
                sub_job.op = next_op;
                sub_job.writer = Some(opened.artifact_writer);
                state.sub_jobs.insert(next_op, sub_job);
            } else {
                host.close(opened.artifact_writer);
            }
            return Vec::new();
        }
        let Ok(done) = completed::<ArtifactResult>(result) else {
            return Vec::new();
        };
        if state.active_media == Some(sub_job.media) {
            return vec![HostCommand::AttachSubtitle {
                media: sub_job.media,
                generation: state.generation,
                id: sub_job.sub.id,
                label: format!("B站字幕 · {}", sub_job.sub.label),
                lang: Some(sub_job.sub.lang),
                format: SubtitleFormat::WebVtt,
                resource: EnhancementResource::Artifact {
                    handle: done.artifact,
                },
            }];
        }
        host.close(done.artifact);
        Vec::new()
    }

    pub(super) fn stage_subtitle_bcc(
        &self,
        state: &mut WindowState,
        media: Id,
        sub: SubtitleTrackMeta,
        body: &[u8],
        host: &mut impl Host,
    ) {
        if state.active_media != Some(media) {
            return;
        }
        if let Some(vtt) = danmaku::bcc_json_to_webvtt(body)
            && state.sub_jobs.len() < 4
            && let Ok(op) = host.submit(&Task::ArtifactBegin {
                format: ArtifactFormat::WebVtt,
            })
        {
            state.sub_jobs.insert(
                op,
                PendingSubtitleArtifact {
                    op,
                    writer: None,
                    media,
                    sub,
                    vtt_bytes: vtt.into_bytes(),
                },
            );
        }
        self.pump_next_subtitle(state, host);
    }

    pub(super) fn pump_next_subtitle(&self, state: &mut WindowState, host: &mut impl Host) {
        if state
            .http_jobs
            .values()
            .any(|j| matches!(j.flow, HttpFlow::SubtitleBcc { .. }))
        {
            return;
        }
        while !state.pending_subtitles.is_empty() {
            let (media, sub) = state.pending_subtitles.remove(0);
            if state.active_media != Some(media) {
                continue;
            }
            let url = sub.url.clone();
            if self
                .start_http(
                    state,
                    "GET",
                    url,
                    true,
                    None,
                    HttpFlow::SubtitleBcc { media, sub },
                    host,
                )
                .is_ok()
            {
                break;
            }
        }
    }

    pub(crate) fn remember_cid(
        &mut self,
        state: &mut WindowState,
        meta: &VideoMeta,
        requested_entry_id: &str,
    ) {
        let rec = CidRecord {
            bvid: meta.bvid.clone(),
            aid: meta.aid,
            cid: meta.cid,
            ep_id: meta.ep_id,
            season_id: meta.season_id,
            is_cheese: meta.is_cheese,
        };
        state.last_resolved_cid = Some((meta.bvid.clone(), meta.aid, meta.cid));
        state.stash_now_playing(crate::library::NowPlaying::from_meta(meta));
        let cheese_ep_key = if meta.is_cheese {
            meta.ep_id.map(|ep| format!("cheese:ep:{ep}"))
        } else {
            None
        };
        for key in [
            Some(meta.entry_id.as_str()),
            (!meta.bvid.is_empty()).then_some(meta.bvid.as_str()),
            cheese_ep_key.as_deref(),
            Some(requested_entry_id),
        ]
        .into_iter()
        .flatten()
        {
            if key.is_empty() {
                continue;
            }
            self.cid_lookup.insert(key.to_owned(), rec.clone());
            if !meta.source_id.is_empty() {
                let clean = key.trim_start_matches('/');
                self.cid_lookup
                    .insert(format!("{}/{clean}", meta.source_id), rec.clone());
            }
        }
    }
}
