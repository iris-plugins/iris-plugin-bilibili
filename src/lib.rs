//! Bilibili (`community.bilibili`) Wasm sandbox plugin for Iris (Protocol 2 / ABI 2),
//! referencing `CKopoer/BiliSail`'s Web/WBI/Passport/PGC/PUGV/Live/Danmaku APIs.

mod account_lifecycle;
mod actions;
pub mod auth;
pub mod catalog;
pub mod cheese;
pub mod content;
pub mod danmaku;
mod danmaku_layout;
mod danmaku_settings;
mod enhance;
mod flows;
mod heat;
mod library;
pub mod playback;
pub mod qr;
pub mod route;
pub mod ui;
pub mod wbi;

use auth::{PendingQr, Preferences, StoredSession, WbiKeys};
use catalog::BrowseKind;
use danmaku::{DanmakuItem, SubtitleTrackMeta};
use iris_plugin_sdk::{
    api::{
        SourceErrorKind,
        v2::{
            ErrorCode, Generation, HostCommand, HostEvent, Id,
            enhance::OverlayWindow,
            source::{PlaylistEntry, SourcePage},
            task::{CredentialBucket, Task},
            task_result::StoreRead,
        },
    },
    client::{Host, completed},
    error_message,
    serde_json::{self, Value},
    source::source_error,
};
use playback::VideoMeta;
use route::{FolderNode, FolderRoute};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wbi::{BiliTarget, PlayHint};

const MAX_BVID_CID_CACHE: usize = 256;
const MAX_VIEW_CACHE: usize = 24;
const MAX_SEASON_CACHE: usize = 12;
const MAX_CHEESE_CACHE: usize = 12;
const PROGRESS_SAVE_STEP_SECS: f64 = 15.0;
const HEARTBEAT_STEP_SECS: u64 = 30;

pub(crate) struct PendingWbiBrowse {
    /// The host `SourceBrowse` request this browse answers.
    pub reply: Id,
    pub source_id: String,
    pub folder_id: Option<String>,
    pub cursor: Option<String>,
    pub query: Option<String>,
    pub filters: BTreeMap<String, String>,
    pub retried_wbi: bool,
    pub empty_hops: u8,
}

pub(crate) struct PendingWbiPlayurl {
    pub request_id: Id,
    pub requested_entry_id: String,
    pub meta: VideoMeta,
    pub variant: Option<String>,
}

/// Tracks a concurrent `view` + `playurl` resolve pair started when `cid` is known upfront.
pub(crate) struct ParallelResolve {
    pub requested_entry_id: String,
    pub prefetched_cid: u64,
    pub variant: Option<String>,
    pub meta: Option<VideoMeta>,
    pub play_json: Option<Value>,
    pub play_in_flight: bool,
    pub play_needs_wbi_retry: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum CollectionDirTemplate {
    Series { mid: u64, series_id: u64 },
    Fixed(String),
}

impl CollectionDirTemplate {
    pub(crate) fn resolve(&self, discovered_mid: Option<u64>) -> String {
        match self {
            Self::Series { mid, series_id } => {
                let effective_mid = if *mid > 0 {
                    *mid
                } else {
                    discovered_mid.unwrap_or(0)
                };
                format!("series:{effective_mid}:{series_id}")
            }
            Self::Fixed(fid) => fid.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum InspectDirectoryKind {
    Ugc,
    PgcEp,
    CheeseEp,
}

pub(crate) enum HttpFlow {
    Nav {
        account_epoch: u64,
        open_modal: bool,
    },
    QrGenerate {
        open_modal: bool,
    },
    QrPoll {
        account_epoch: u64,
        open_modal: bool,
        manual: bool,
    },
    Browse {
        account_epoch: u64,
        reply: Id,
        source_id: String,
        kind: BrowseKind,
        retried_wbi: bool,
        used_mixin: Option<String>,
        query: Option<String>,
        folder_id: Option<String>,
        cursor: Option<String>,
        filters: BTreeMap<String, String>,
        empty_hops: u8,
    },
    BrowseFavCollected {
        account_epoch: u64,
        reply: Id,
        source_id: String,
        retried_wbi: bool,
        query: Option<String>,
        folder_id: Option<String>,
        cursor: Option<String>,
        filters: BTreeMap<String, String>,
        empty_hops: u8,
        requires_auth: bool,
        base_page: Box<SourcePage>,
    },
    ShortRedirect {
        request_id: Id,
        source_id: String,
        variant: Option<String>,
    },
    ResolveView {
        request_id: Id,
        source_id: String,
        requested_entry_id: String,
        cid: Option<u64>,
        page: usize,
        target_section: Option<u64>,
        hint: PlayHint,
        prefer_season_start: bool,
        playlist_override: Option<Vec<PlaylistEntry>>,
        directory_override: Option<String>,
        variant: Option<String>,
    },
    ResolveSeason {
        request_id: Id,
        source_id: String,
        requested_entry_id: String,
        target_ep: Option<u64>,
        target_section: Option<u64>,
        variant: Option<String>,
    },
    ResolveCheeseSeason {
        request_id: Id,
        source_id: String,
        requested_entry_id: String,
        season_id: Option<u64>,
        target_ep: Option<u64>,
        target_section: Option<u64>,
        variant: Option<String>,
    },
    ResolveCheesePlay {
        request_id: Id,
        requested_entry_id: String,
        ep_id: u64,
        meta: Box<VideoMeta>,
        variant: Option<String>,
    },
    ResolveSeasonArchives {
        request_id: Id,
        source_id: String,
        requested_entry_id: String,
        target_section: Option<u64>,
        hint: PlayHint,
        variant: Option<String>,
    },
    ResolveCollectionList {
        request_id: Id,
        source_id: String,
        requested_entry_id: String,
        directory_template: CollectionDirTemplate,
        hint: PlayHint,
        variant: Option<String>,
    },
    InspectDirectory {
        source_id: String,
        parent_folder_id: Option<String>,
        kind: InspectDirectoryKind,
    },
    ResolveVodPlay {
        request_id: Id,
        requested_entry_id: String,
        meta: Box<VideoMeta>,
        variant: Option<String>,
        retried_wbi: bool,
        used_mixin: Option<String>,
    },
    ResolveParallelPlay {
        request_id: Id,
        cid: u64,
        used_mixin: Option<String>,
    },
    ResolveLivePlay {
        request_id: Id,
        room_id: u64,
        source_id: String,
        variant: Option<String>,
    },
    Heartbeat,
    HighEnergy {
        media: Id,
        cid: u64,
    },
    DanmakuXml {
        media: Id,
        cid: u64,
    },
    PlayerV2 {
        media: Id,
        cid: u64,
        retried_wbi: bool,
        used_mixin: Option<String>,
    },
    SubtitleBcc {
        media: Id,
        sub: SubtitleTrackMeta,
    },
    IntroDetail {
        subject: Option<content::CommentSubject>,
        bvid: String,
    },
    IntroPgcSeason {
        subject: Option<content::CommentSubject>,
        ep_id: Option<u64>,
        season_id: Option<u64>,
    },
    IntroCheeseSeason {
        subject: Option<content::CommentSubject>,
        ep_id: Option<u64>,
        season_id: Option<u64>,
    },
    CommentMain {
        request: Box<iris_plugin_sdk::api::content::CollectionRead>,
        subject: content::CommentSubject,
        sort: content::CommentSort,
        retried_wbi: bool,
        used_mixin: Option<String>,
        account_epoch: u64,
    },
    CommentSub {
        invocation_id: Id,
        subject: content::CommentSubject,
        mount_id: Id,
        root: u64,
        page: u32,
    },
    CommentLike {
        invocation_id: Id,
        subject: content::CommentSubject,
        mount_id: Id,
        rpid: u64,
        like: bool,
        account_epoch: u64,
    },
    CommentAdd {
        invocation_id: Id,
        subject: content::CommentSubject,
        mount_id: Option<Id>,
        target: Option<content::ReplyTarget>,
        message: String,
        account_epoch: u64,
    },
}

impl HttpFlow {
    pub(crate) const fn is_content_flow(&self) -> bool {
        matches!(
            self,
            Self::IntroDetail { .. }
                | Self::IntroPgcSeason { .. }
                | Self::IntroCheeseSeason { .. }
                | Self::CommentMain { .. }
                | Self::CommentSub { .. }
                | Self::CommentLike { .. }
                | Self::CommentAdd { .. }
        )
    }

    pub(crate) const fn is_media_enhancement(&self) -> bool {
        matches!(
            self,
            Self::HighEnergy { .. }
                | Self::DanmakuXml { .. }
                | Self::PlayerV2 { .. }
                | Self::SubtitleBcc { .. }
        ) || self.is_content_flow()
    }
}

pub(crate) struct ActiveHttp {
    pub op: Id,
    pub stream: Option<Id>,
    pub status: u16,
    pub final_url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub request_id: Option<Id>,
    pub flow: HttpFlow,
}

impl ActiveHttp {
    pub(crate) fn cancel(mut self, host: &mut impl Host) {
        host.close(self.op);
        if let Some(s) = self.stream.take() {
            host.close(s);
        }
    }
}

pub(crate) struct PendingSubtitleArtifact {
    pub op: Id,
    pub writer: Option<Id>,
    pub media: Id,
    pub sub: SubtitleTrackMeta,
    pub vtt_bytes: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct WindowState {
    pub generation: Generation,
    pub account_reset: bool,
    pub qr: Option<PendingQr>,
    pub http_jobs: BTreeMap<Id, ActiveHttp>,
    pub sub_jobs: BTreeMap<Id, PendingSubtitleArtifact>,
    pub pending_subtitles: Vec<(Id, SubtitleTrackMeta)>,
    pub browse_seen: BTreeMap<String, BTreeSet<String>>,
    pub browse_cursors: BTreeMap<String, BTreeSet<String>>,
    pub browse_page: Option<catalog::PageCache>,
    pub pending_wbi_browse: Vec<PendingWbiBrowse>,
    pub pending_wbi_playurl: Vec<PendingWbiPlayurl>,
    pub parallel_resolves: BTreeMap<Id, ParallelResolve>,
    pub secret_write_op: Option<(Id, u64, StoredSession, bool)>,
    pub logout_secret_op: Option<(Id, u64)>,
    pub background_secret_ops: BTreeSet<Id>,
    pub background_secret_epoch: Option<u64>,
    pub interrupted_secret: Option<account_lifecycle::InterruptedSecret>,
    pub active_media: Option<Id>,
    pub overlay_gen: Generation,
    pub overlay_window: Option<OverlayWindow>,
    pub active_cid: Option<u64>,
    pub active_bvid: String,
    pub active_aid: u64,
    pub last_resolved_cid: Option<(String, u64, u64)>,
    pub needs_wbi_player_v2: bool,
    pub timeline: heat::Timeline,
    pub danmaku: Vec<DanmakuItem>,
    pub danmaku_schedule: Option<danmaku_layout::DanmakuSchedule>,
    pub now_playing: Option<library::NowPlaying>,
    pub resolved_np: Vec<library::NowPlaying>,
    pub settings_open: bool,
    pub content: flows::WindowContentState,
}

#[derive(Default)]
pub struct BilibiliPlugin {
    pub(crate) account_epoch: u64,
    pub(crate) session: StoredSession,
    pub(crate) prefs: Preferences,
    pub(crate) wbi: WbiKeys,
    pub(crate) cid_lookup: enhance::CidCache,
    /// `(bvid, cid)` harvested from browse feeds so playback can start `playurl` in parallel with `view`.
    pub(crate) bvid_cid_cache: VecDeque<(String, u64)>,
    /// Cached `/x/web-interface/view` JSON keyed by `bvid` for instant part/variant switches.
    pub(crate) view_cache: VecDeque<(String, Value)>,
    /// Cached `/pgc/view/web/season` JSON keyed by `season_id` (plus episode lookup) for instant episode switches.
    pub(crate) season_cache: VecDeque<(u64, Value)>,
    /// Cached `/pugv/view/web/season/v2` JSON keyed by `season_id` for instant B站课堂 lesson/variant switches.
    pub(crate) cheese_cache: VecDeque<(u64, Value)>,
    /// Cloud watch progress from `/x/web-interface/history/cursor` (`key -> (cid, pos, dur, view_at)`).
    pub(crate) cloud_progress: BTreeMap<String, (u64, u64, u64, u64)>,
    synced_sources_auth: Option<bool>,
    pub(crate) init_secret_op: Option<Id>,
    init_prefs_op: Option<Id>,
    pub(crate) windows: BTreeMap<Id, WindowState>,
}

impl BilibiliPlugin {
    pub fn event(
        &mut self,
        event: HostEvent<Value>,
        host: &mut impl Host,
        now_ms: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let now_secs = now_ms / 1000;
        match event {
            HostEvent::Init { .. } => {
                self.ensure_buvid3(host, now_ms);
                self.init_secret_op = host
                    .submit(&Task::SecretRead {
                        bucket: CredentialBucket::Plugin,
                        key: "bili.session".into(),
                    })
                    .ok();
                self.init_prefs_op = host
                    .submit(&Task::StateRead {
                        key: "prefs".into(),
                    })
                    .ok();
                Ok(Vec::new())
            }
            HostEvent::Completed {
                operation_id,
                result,
                ..
            } => {
                if self.init_secret_op == Some(operation_id) {
                    self.init_secret_op = None;
                    if let Ok(read) = completed::<StoreRead>(result)
                        && let Some(raw) = read.store_value
                        && let Ok(mut saved) = serde_json::from_str::<StoredSession>(&raw)
                    {
                        if saved.buvid3.is_empty() {
                            saved.buvid3 = self.session.buvid3.clone();
                        }
                        self.session = saved;
                    }
                    return Ok(self.maybe_sync_sources().into_iter().collect());
                } else if self.init_prefs_op == Some(operation_id) {
                    self.init_prefs_op = None;
                    if let Ok(read) = completed::<StoreRead>(result)
                        && let Some(raw) = read.store_value
                        && let Ok(saved) = serde_json::from_str::<Preferences>(&raw)
                    {
                        self.prefs = saved;
                    }
                    return Ok(Vec::new());
                }
                flows::reap_orphan_completion_handles(&result, host);
                Ok(Vec::new())
            }
            HostEvent::Window {
                window,
                generation,
                body,
            } => {
                if self.windows.len() >= 4 && !self.windows.contains_key(&window) {
                    return Err(ErrorCode::QuotaExceeded);
                }
                let mut state = self.windows.remove(&window).unwrap_or_default();
                let mut interrupted_browses = Vec::new();
                let mut lifecycle_cmds = Vec::new();
                if state.generation != generation {
                    let context_changed = state.generation.context != generation.context;
                    let media_changed = state.generation.media != generation.media;
                    let seek_changed = state.generation.seek != generation.seek;
                    if context_changed {
                        // Resolve any in-flight content writes with `Unknown` before
                        // `on_context_changed` drops the host-revoked `http_jobs`.
                        lifecycle_cmds.extend(state.content_abort_on_context_change(media_changed));
                        // Host revoked both `scope.context_cancel` (`Http*`, `Secret*`, `State*`)
                        // and `scope.cancel` (`Artifact*`); drop stale tracking without `host.close`.
                        interrupted_browses =
                            state.on_context_changed(!state.account_reset, self.account_epoch);
                        if media_changed {
                            state.active_cid = None;
                            state.timeline = Default::default();
                            state.danmaku.clear();
                            state.danmaku_schedule = None;
                            state.overlay_window = None;
                        }
                    } else if media_changed {
                        // Cancel old-media content HTTP jobs and resolve any aborted writes first,
                        // then release enhancement HTTP jobs and drop host-revoked `sub_jobs`.
                        lifecycle_cmds.extend(state.clear_content_state(host));
                        state.on_media_changed_in_context(host);
                    } else if seek_changed {
                        // Current-media `Http*` jobs (including danmaku/subtitle downloads) and
                        // `Secret*` survive `seek` advances; re-stage host-revoked `Artifact*` `sub_jobs`.
                        state.on_seek_changed_in_media(host);
                    }
                    state.generation = generation;
                }
                if state.account_reset {
                    lifecycle_cmds.extend(state.abort_content_jobs_for_account_change(host));
                }
                let mut commands = lifecycle_cmds;
                commands.extend(self.flush_account_reset(&mut state, Some(&body), host));
                let cancelled_request = match &*body {
                    HostEvent::RequestCancelled { request_id } => Some(*request_id),
                    _ => None,
                };
                for browse in interrupted_browses {
                    if cancelled_request.is_some() && Some(browse.reply) == cancelled_request {
                        continue;
                    }
                    commands.extend(self.begin_browse(
                        &mut state,
                        browse.reply,
                        browse.source_id,
                        browse.folder_id,
                        browse.cursor,
                        browse.query,
                        browse.filters,
                        browse.retried_wbi,
                        browse.empty_hops,
                        host,
                        now_secs,
                    ));
                }
                commands.extend(self.handle_window(window, &mut state, *body, host, now_secs)?);
                self.resume_interrupted_secret(&mut state, host);
                self.windows.insert(window, state);
                Ok(commands)
            }
            HostEvent::WindowClosed { window } => {
                self.windows.remove(&window);
                Ok(Vec::new())
            }
            HostEvent::Shutdown => {
                *self = Self::default();
                Ok(Vec::new())
            }
            _ => Ok(Vec::new()),
        }
    }

    fn ensure_buvid3(&mut self, host: &mut impl Host, now_ms: u64) {
        if !self.session.buvid3.is_empty() {
            return;
        }
        let mut entropy = [0x42u8; 16];
        let _ = host.random(&mut entropy);
        self.session.buvid3 = wbi::generate_buvid3(&entropy, now_ms);
    }

    pub(crate) fn clear_resolve_caches(&mut self) {
        self.view_cache.clear();
        self.season_cache.clear();
        self.cheese_cache.clear();
        self.cloud_progress.clear();
    }

    pub(crate) fn resume_position_for(&self, key: &str, cid: u64) -> Option<f64> {
        let local = self
            .prefs
            .history
            .iter()
            .find(|h| h.key == key && (cid == 0 || h.cid == 0 || h.cid == cid));
        let cloud = self
            .cloud_progress
            .get(key)
            .filter(|(c, ..)| cid == 0 || *c == 0 || *c == cid);
        let (pos, dur) = match (local, cloud) {
            (Some(l), Some((_, cpos, cdur, cview))) => {
                if *cview > l.updated_at_secs {
                    (*cpos, *cdur)
                } else {
                    (l.position_secs, l.duration_secs)
                }
            }
            (Some(l), None) => (l.position_secs, l.duration_secs),
            (None, Some((_, cpos, cdur, _))) => (*cpos, *cdur),
            (None, None) => return None,
        };
        if pos < auth::RESUME_MIN_SECS {
            return None;
        }
        if dur > auth::RESUME_END_MARGIN_SECS && pos + auth::RESUME_END_MARGIN_SECS >= dur {
            return None;
        }
        Some(pos as f64)
    }

    pub(crate) fn cache_bvid_cid(&mut self, bvid: &str, cid: u64) {
        if bvid.is_empty() || cid == 0 {
            return;
        }
        self.bvid_cid_cache.retain(|(k, _)| k != bvid);
        while self.bvid_cid_cache.len() >= MAX_BVID_CID_CACHE {
            self.bvid_cid_cache.pop_front();
        }
        self.bvid_cid_cache.push_back((bvid.to_owned(), cid));
    }

    pub(crate) fn harvest_ugc_season_cids(&mut self, view_json: &Value) {
        let Some(sections) = view_json
            .pointer("/data/ugc_season/sections")
            .and_then(Value::as_array)
        else {
            return;
        };
        for sec in sections {
            let Some(eps) = sec.get("episodes").and_then(Value::as_array) else {
                continue;
            };
            for ep in eps {
                let Some(bvid) = ep.get("bvid").and_then(Value::as_str) else {
                    continue;
                };
                if let Some(cid) = ep
                    .get("cid")
                    .or_else(|| ep.pointer("/page/cid"))
                    .and_then(Value::as_u64)
                    .filter(|&c| c > 0)
                {
                    self.cache_bvid_cid(bvid, cid);
                }
            }
        }
    }

    pub(crate) fn lookup_bvid_cid(&self, bvid: &str) -> Option<u64> {
        self.bvid_cid_cache
            .iter()
            .rev()
            .find_map(|(k, cid)| (k == bvid).then_some(*cid))
    }

    pub(crate) fn cache_view_json(&mut self, bvid: &str, json: Value) {
        if bvid.is_empty() {
            return;
        }
        self.harvest_ugc_season_cids(&json);
        self.view_cache.retain(|(k, _)| k != bvid);
        while self.view_cache.len() >= MAX_VIEW_CACHE {
            self.view_cache.pop_front();
        }
        self.view_cache.push_back((bvid.to_owned(), json));
    }

    pub(crate) fn lookup_view_json(&self, bvid: &str) -> Option<Value> {
        self.view_cache
            .iter()
            .rev()
            .find_map(|(k, v)| (k == bvid).then(|| v.clone()))
    }

    pub(crate) fn cache_season_json(&mut self, json: Value) {
        let season_id = json
            .pointer("/result/season_id")
            .or_else(|| json.pointer("/data/season_id"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if season_id == 0 {
            return;
        }
        self.season_cache.retain(|(id, _)| *id != season_id);
        while self.season_cache.len() >= MAX_SEASON_CACHE {
            self.season_cache.pop_front();
        }
        self.season_cache.push_back((season_id, json));
    }

    pub(crate) fn lookup_season_by_id(&self, season_id: u64) -> Option<Value> {
        self.season_cache
            .iter()
            .rev()
            .find_map(|(id, v)| (*id == season_id).then(|| v.clone()))
    }

    pub(crate) fn lookup_season_by_ep(&self, ep_id: u64) -> Option<Value> {
        let matches_ep = |e: &Value| {
            e.get("ep_id")
                .or_else(|| e.get("id"))
                .and_then(Value::as_u64)
                == Some(ep_id)
        };
        self.season_cache.iter().rev().find_map(|(_, v)| {
            let root = v.get("result").or_else(|| v.get("data"))?;
            let in_main = root
                .get("episodes")
                .and_then(Value::as_array)
                .is_some_and(|eps| eps.iter().any(matches_ep));
            let in_section = !in_main
                && root
                    .get("section")
                    .and_then(Value::as_array)
                    .is_some_and(|secs| {
                        secs.iter().any(|s| {
                            s.get("episodes")
                                .and_then(Value::as_array)
                                .is_some_and(|eps| eps.iter().any(matches_ep))
                        })
                    });
            (in_main || in_section).then(|| v.clone())
        })
    }

    pub(crate) fn cache_cheese_json(&mut self, json: Value) {
        let season_id = json
            .pointer("/data/season_id")
            .or_else(|| json.pointer("/result/season_id"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if season_id == 0 {
            return;
        }
        self.cheese_cache.retain(|(id, _)| *id != season_id);
        while self.cheese_cache.len() >= MAX_CHEESE_CACHE {
            self.cheese_cache.pop_front();
        }
        self.cheese_cache.push_back((season_id, json));
    }

    pub(crate) fn lookup_cheese_by_season(&self, season_id: u64) -> Option<Value> {
        self.cheese_cache
            .iter()
            .rev()
            .find_map(|(id, v)| (*id == season_id).then(|| v.clone()))
    }

    pub(crate) fn lookup_cheese_by_ep(&self, ep_id: u64) -> Option<Value> {
        let matches_ep = |e: &Value| {
            e.get("id")
                .or_else(|| e.get("ep_id"))
                .and_then(Value::as_u64)
                == Some(ep_id)
        };
        self.cheese_cache.iter().rev().find_map(|(_, v)| {
            let data = v.get("data").or_else(|| v.get("result"))?;
            let in_sections = data
                .get("sections")
                .and_then(Value::as_array)
                .is_some_and(|secs| {
                    secs.iter().any(|s| {
                        s.get("episodes")
                            .and_then(Value::as_array)
                            .is_some_and(|eps| eps.iter().any(matches_ep))
                    })
                });
            let in_flat = !in_sections
                && data
                    .get("episodes")
                    .and_then(Value::as_array)
                    .is_some_and(|eps| eps.iter().any(matches_ep));
            (in_sections || in_flat).then(|| v.clone())
        })
    }

    pub(crate) fn lookup_cheese_ep_ids(&self, ep_id: u64) -> Option<(u64, u64, Option<u64>)> {
        let json = self.lookup_cheese_by_ep(ep_id)?;
        let data = json.get("data").or_else(|| json.get("result"))?;
        let season_id = data
            .get("season_id")
            .and_then(Value::as_u64)
            .filter(|&s| s > 0);
        let extract = |e: &Value| -> Option<(u64, u64, Option<u64>)> {
            let id = e
                .get("id")
                .or_else(|| e.get("ep_id"))
                .and_then(Value::as_u64)?;
            if id != ep_id {
                return None;
            }
            let aid = e.get("aid").and_then(Value::as_u64).unwrap_or(0);
            let cid = e.get("cid").and_then(Value::as_u64).filter(|&c| c > 0)?;
            Some((aid, cid, season_id))
        };
        if let Some(secs) = data.get("sections").and_then(Value::as_array) {
            for sec in secs {
                if let Some(eps) = sec.get("episodes").and_then(Value::as_array)
                    && let Some(found) = eps.iter().find_map(extract)
                {
                    return Some(found);
                }
            }
        }
        data.get("episodes")
            .and_then(Value::as_array)
            .and_then(|eps| eps.iter().find_map(extract))
    }

    pub(crate) fn start_http_post(
        &self,
        state: &mut WindowState,
        url: String,
        form_body: &str,
        flow: HttpFlow,
        host: &mut impl Host,
    ) -> Result<(), ErrorCode> {
        if state.http_jobs.len() >= 5 {
            return Err(ErrorCode::Backpressure);
        }
        let mut headers = self.session.api_headers();
        headers.push((
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ));
        let blob = host.blob(form_body.as_bytes())?;
        let submit = host.submit(&Task::HttpStart {
            method: "POST".into(),
            url: url.clone(),
            headers,
            body_handle: Some(blob),
            stream_body: false,
            follow_redirects: true,
            timeout_ms: Some(15_000),
            origin_grant: None,
        });
        host.close(blob);
        let op = submit?;
        state.http_jobs.insert(
            op,
            ActiveHttp {
                op,
                stream: None,
                status: 0,
                final_url: url,
                headers: Vec::new(),
                body: Vec::new(),
                request_id: None,
                flow,
            },
        );
        Ok(())
    }

    pub(crate) fn save_watch_progress(
        &mut self,
        state: &mut WindowState,
        host: &mut impl Host,
        now_secs: u64,
        force_heartbeat: bool,
    ) {
        let Some(np) = state
            .now_playing
            .as_mut()
            .filter(|np| !np.is_live && np.opened && !np.key.is_empty())
        else {
            return;
        };
        let pos_secs = np.position_secs.max(0.0).round() as u64;
        let dur_secs = np.duration_secs.max(0.0).round() as u64;
        let changed = np.saved_position_secs != Some(pos_secs);
        if changed {
            np.saved_position_secs = Some(pos_secs);
            let entry = auth::WatchHistoryEntry {
                entry_id: if np.entry_id.is_empty() {
                    np.key.clone()
                } else {
                    np.entry_id.clone()
                },
                key: np.key.clone(),
                cid: np.cid.unwrap_or(0),
                title: if np.series_title.is_empty() {
                    np.title.clone()
                } else {
                    np.series_title.clone()
                },
                owner: np.owner.clone(),
                cover: np.cover.clone(),
                position_secs: pos_secs,
                duration_secs: dur_secs,
                part_index: np.part_index,
                part_count: np.part_count,
                updated_at_secs: now_secs,
            };
            self.prefs.record_watch(entry);
            self.persist_prefs(host);
        }
        // Mirror progress back to Bilibili cloud history when logged in with CSRF token.
        let Some(np) = state
            .now_playing
            .as_mut()
            .filter(|np| !np.is_live && np.opened && np.aid > 0)
        else {
            return;
        };
        let cid = np.cid.unwrap_or(0);
        if cid == 0 || !self.session.is_authenticated() || self.session.bili_jct.is_empty() {
            return;
        }
        let should_hb = force_heartbeat
            || np
                .last_heartbeat_secs
                .is_none_or(|prev| pos_secs.abs_diff(prev) >= HEARTBEAT_STEP_SECS);
        if !should_hb || np.last_heartbeat_secs == Some(pos_secs) {
            return;
        }
        let aid = np.aid;
        let is_cheese = np.is_cheese;
        let cheese_sid = np.season_id;
        let cheese_epid = np.ep_id;
        np.last_heartbeat_secs = Some(pos_secs);
        let csrf = wbi::encode_query_component(&self.session.bili_jct);
        let body = if is_cheese {
            let mut form = format!(
                "aid={aid}&cid={cid}&type=10&sub_type=0&played_time={pos_secs}&csrf={csrf}"
            );
            if let Some(sid) = cheese_sid.filter(|&s| s > 0) {
                form.push_str(&format!("&sid={sid}"));
            }
            if let Some(epid) = cheese_epid.filter(|&e| e > 0) {
                form.push_str(&format!("&epid={epid}"));
            }
            form
        } else {
            format!("aid={aid}&cid={cid}&played_time={pos_secs}&csrf={csrf}")
        };
        let _ = self.start_http_post(
            state,
            "https://api.bilibili.com/x/click-interface/web/heartbeat".into(),
            &body,
            HttpFlow::Heartbeat,
            host,
        );
    }

    pub(crate) fn maybe_sync_sources(&mut self) -> Option<HostCommand> {
        let auth = self.session.is_authenticated();
        if self.synced_sources_auth == Some(auth) {
            return None;
        }
        self.synced_sources_auth = Some(auth);
        Some(ui::sync_sources(auth))
    }

    pub(crate) fn sync_ui(&self, state: &WindowState) -> Vec<HostCommand> {
        ui::window_commands(&self.session, &self.prefs, state)
    }

    fn headers_for_http(&self, url: &str, flow: &HttpFlow) -> Vec<(String, String)> {
        if matches!(
            flow,
            HttpFlow::SubtitleBcc { .. } | HttpFlow::HighEnergy { .. }
        ) {
            return self.session.media_headers(false);
        }
        let referer = match flow {
            HttpFlow::ResolveCheeseSeason {
                season_id,
                target_ep,
                ..
            } => {
                if let Some(ep) = target_ep {
                    cheese::cheese_referer_ep(*ep)
                } else if let Some(ss) = season_id {
                    cheese::cheese_referer_season(*ss)
                } else {
                    "https://www.bilibili.com/cheese/".into()
                }
            }
            HttpFlow::ResolveCheesePlay { ep_id, .. } => cheese::cheese_referer_ep(*ep_id),
            _ if let Some(ep) = flows::is_cheese_subject(flow) => {
                if let Some(ep) = ep {
                    cheese::cheese_referer_ep(ep)
                } else {
                    "https://www.bilibili.com/cheese/".into()
                }
            }
            _ if url.contains("/pugv/") => "https://www.bilibili.com/cheese/".into(),
            _ if url.contains("/web-space/") || url.contains("/x/space/") => {
                "https://space.bilibili.com/".into()
            }
            _ if url.contains("/wbi/search/") => "https://search.bilibili.com/".into(),
            _ => auth::REFERER.into(),
        };
        let is_comment_read = matches!(
            flow,
            HttpFlow::CommentMain { .. } | HttpFlow::CommentSub { .. }
        ) || url.contains("/x/v2/reply/count");
        let mut headers = if is_comment_read {
            self.session.comment_read_headers()
        } else {
            self.session.api_headers()
        };
        for (k, v) in &mut headers {
            if k.eq_ignore_ascii_case("referer") {
                *v = referer;
                break;
            }
        }
        headers
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_http(
        &self,
        state: &mut WindowState,
        method: &str,
        url: String,
        follow_redirects: bool,
        request_id: Option<Id>,
        flow: HttpFlow,
        host: &mut impl Host,
    ) -> Result<(), ErrorCode> {
        if state.http_jobs.len() >= 6 {
            return Err(ErrorCode::Backpressure);
        }
        let headers = self.headers_for_http(&url, &flow);
        let op = host.submit(&Task::HttpStart {
            method: method.into(),
            url: url.clone(),
            headers,
            body_handle: None,
            stream_body: false,
            follow_redirects,
            timeout_ms: Some(if matches!(flow, HttpFlow::HighEnergy { .. }) {
                4000
            } else {
                25_000
            }),
            origin_grant: None,
        })?;
        state.http_jobs.insert(
            op,
            ActiveHttp {
                op,
                stream: None,
                status: 0,
                final_url: url,
                headers: Vec::new(),
                body: Vec::new(),
                request_id,
                flow,
            },
        );
        Ok(())
    }

    pub(crate) fn ensure_nav_in_flight(
        &self,
        state: &mut WindowState,
        host: &mut impl Host,
    ) -> Result<(), ErrorCode> {
        if state
            .http_jobs
            .values()
            .any(|j| matches!(j.flow, HttpFlow::Nav { .. }))
        {
            return Ok(());
        }
        self.start_http(
            state,
            "GET",
            "https://api.bilibili.com/x/web-interface/nav".into(),
            true,
            None,
            HttpFlow::Nav {
                account_epoch: self.account_epoch,
                open_modal: false,
            },
            host,
        )
    }

    fn handle_window(
        &mut self,
        _window: Id,
        state: &mut WindowState,
        event: HostEvent<Value>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        match event {
            HostEvent::WindowOpened { .. } => {
                if !self.wbi.is_fresh(now_secs)
                    || (self.session.is_authenticated() && self.session.dede_user_id.is_empty())
                {
                    let _ = self.ensure_nav_in_flight(state, host);
                }
                let mut cmds = self.sync_ui(state);
                cmds.extend(self.maybe_sync_sources());
                Ok(cmds)
            }
            HostEvent::RequestCancelled { request_id } => {
                state.pending_wbi_browse.retain(|p| p.reply != request_id);
                state
                    .pending_wbi_playurl
                    .retain(|p| p.request_id != request_id);
                state.parallel_resolves.remove(&request_id);
                state.cancel_request_http_jobs(request_id, host);
                Ok(Vec::new())
            }
            HostEvent::Completed {
                operation_id,
                result,
                ..
            } => self.handle_completed(state, operation_id, result, host, now_secs),
            HostEvent::SourceBrowse {
                request_id,
                source_id,
                folder_id,
                page,
                query,
                filters,
            } => Ok(self.begin_browse(
                state, request_id, source_id, folder_id, page, query, filters, false, 0, host,
                now_secs,
            )),
            HostEvent::SourceResolve {
                request_id,
                source_id,
                entry_id,
                variant,
                ..
            } => Ok(self.begin_resolve_target(
                state, request_id, &source_id, &entry_id, variant, host, now_secs,
            )),
            HostEvent::ResolveUrl { request_id, url } => {
                let default_source = match wbi::parse_target(&url) {
                    Some(BiliTarget::CheeseSeason(_) | BiliTarget::CheeseEpisode(_)) => "cheese",
                    Some(BiliTarget::Season(_) | BiliTarget::Episode(_)) => "bangumi",
                    Some(BiliTarget::LiveRoom(_)) => "live",
                    Some(BiliTarget::FavFolder { .. } | BiliTarget::Watchlater) => "favorites",
                    _ => "recommend",
                };
                Ok(self.begin_resolve_target(
                    state,
                    request_id,
                    default_source,
                    &url,
                    None,
                    host,
                    now_secs,
                ))
            }
            HostEvent::SourceEntryAction {
                source_id,
                folder_id,
                entry_id,
                action_id,
            } => Ok(self.handle_source_entry_action(
                state,
                &source_id,
                folder_id.as_deref(),
                &entry_id,
                &action_id,
                host,
            )),
            HostEvent::MediaOpened { snapshot, .. } => {
                self.save_watch_progress(state, host, now_secs, true);
                let mut cmds = state.clear_content_state(host);
                state.cancel_media_enhancements_same_gen(host);
                state.active_media = snapshot.media;
                state.overlay_gen = state.generation;
                let cid_record = snapshot
                    .uri
                    .as_deref()
                    .and_then(|uri| self.lookup_playing_record(uri));
                let resolved = cid_record
                    .as_ref()
                    .map(|r| (r.bvid.clone(), r.aid, r.cid))
                    .or_else(|| {
                        snapshot
                            .uri
                            .is_none()
                            .then(|| state.last_resolved_cid.take())
                            .flatten()
                    });
                state.last_resolved_cid = None;
                let live = snapshot.is_live
                    || snapshot
                        .uri
                        .as_deref()
                        .and_then(wbi::parse_plugin_uri)
                        .is_some_and(|(_, entry)| {
                            matches!(wbi::parse_target(&entry), Some(BiliTarget::LiveRoom(_)))
                        });
                state.adopt_now_playing(
                    resolved.as_ref().map(|(_, _, cid)| *cid),
                    live,
                    snapshot.title.as_deref(),
                );
                self.init_content_on_media_opened(
                    state,
                    snapshot.uri.as_deref(),
                    cid_record.as_ref(),
                    resolved.as_ref(),
                    live,
                    snapshot.title.as_deref(),
                );
                if let Some(np) = state.now_playing.as_mut() {
                    np.opened = true;
                    if snapshot.position.is_finite() && snapshot.position >= 0.0 {
                        np.position_secs = snapshot.position;
                    }
                    if snapshot.duration.is_finite() && snapshot.duration > 0.0 {
                        np.duration_secs = snapshot.duration;
                    }
                    np.paused = snapshot.paused;
                    if !np.is_live && !np.key.is_empty() {
                        let cid = np.cid.unwrap_or(0);
                        let raw_pos = np.position_secs.max(0.0).round() as u64;
                        let prior_pos = self
                            .prefs
                            .history
                            .iter()
                            .find(|h| h.key == np.key && (cid == 0 || h.cid == 0 || h.cid == cid))
                            .map(|h| h.position_secs)
                            .unwrap_or(0);
                        let pos_secs = if raw_pos == 0 { prior_pos } else { raw_pos };
                        let dur_secs = np.duration_secs.max(0.0).round() as u64;
                        np.saved_position_secs = Some(pos_secs);
                        self.prefs.record_watch(auth::WatchHistoryEntry {
                            entry_id: if np.entry_id.is_empty() {
                                np.key.clone()
                            } else {
                                np.entry_id.clone()
                            },
                            key: np.key.clone(),
                            cid,
                            title: if np.series_title.is_empty() {
                                np.title.clone()
                            } else {
                                np.series_title.clone()
                            },
                            owner: np.owner.clone(),
                            cover: np.cover.clone(),
                            position_secs: pos_secs,
                            duration_secs: dur_secs,
                            part_index: np.part_index,
                            part_count: np.part_count,
                            updated_at_secs: now_secs,
                        });
                    }
                }
                if let Some((bvid, aid, cid)) = resolved {
                    state.active_cid = Some(cid);
                    state.active_bvid = bvid.clone();
                    state.active_aid = aid;
                    if let Some(media) = state.active_media {
                        cmds.extend(
                            self.fetch_enhancements(state, media, &bvid, aid, cid, host, now_secs),
                        );
                        if !live && cid != 0 {
                            state.timeline.set_duration(snapshot.duration);
                            let _ = self.start_http(
                                state,
                                "GET",
                                heat::url(aid, cid, &bvid),
                                false,
                                None,
                                HttpFlow::HighEnergy { media, cid },
                                host,
                            );
                        }
                    }
                }
                cmds.extend(self.sync_ui(state));
                Ok(cmds)
            }
            HostEvent::Tick {
                position,
                duration,
                paused,
                ..
            } => {
                let mut should_save = false;
                let mut paused_now = false;
                if let Some(np) = state
                    .now_playing
                    .as_mut()
                    .filter(|np| !np.is_live && np.opened)
                {
                    if position.is_finite() && position >= 0.0 {
                        np.position_secs = position;
                    }
                    if duration.is_finite() && duration > 0.0 {
                        np.duration_secs = duration;
                    }
                    paused_now = paused && !np.paused;
                    np.paused = paused;
                    let saved = np.saved_position_secs.unwrap_or(0) as f64;
                    let moved = (np.position_secs - saved).abs() >= PROGRESS_SAVE_STEP_SECS;
                    should_save = paused_now || (!paused && moved);
                }
                if should_save {
                    self.save_watch_progress(state, host, now_secs, paused_now);
                }
                if state.active_cid.is_some() && state.timeline.set_duration(duration) {
                    return Ok(state.update_activity());
                }
                Ok(Vec::new())
            }
            HostEvent::MediaEnded { .. } => {
                if let Some(np) = state
                    .now_playing
                    .as_mut()
                    .filter(|np| !np.is_live && np.opened)
                    && np.duration_secs > 0.0
                {
                    np.position_secs = np.duration_secs;
                }
                self.save_watch_progress(state, host, now_secs, true);
                Ok(Vec::new())
            }
            HostEvent::MediaClosed { .. } => {
                self.save_watch_progress(state, host, now_secs, true);
                let had_content = state.content.subject.is_some()
                    || state.content.intro_source.is_some()
                    || state.content.intro.is_some();
                let mut cmds = state.clear_content_state(host);
                state.cancel_media_enhancements_same_gen(host);
                if state.now_playing.take().is_some() || had_content {
                    cmds.extend(self.sync_ui(state));
                }
                Ok(cmds)
            }
            HostEvent::CollectionRead { request } => {
                Ok(self.handle_collection_read(state, request, host, now_secs))
            }
            HostEvent::ContentAction { action } => {
                Ok(self.handle_content_action(state, action, host))
            }
            HostEvent::OverlayWindowChanged {
                media,
                generation,
                window,
            } => {
                state.active_media = Some(media);
                state.overlay_gen = generation;
                state.overlay_window = Some(window);
                Ok(self.push_danmaku_window(state, host))
            }
            HostEvent::Command { id, .. } => self.handle_action(state, &id, None, host, now_secs),
            HostEvent::Action { id, value, .. } => {
                self.handle_action(state, &id, value, host, now_secs)
            }
            HostEvent::ModalSubmit { id, values, .. } => {
                self.handle_modal_submit(state, &id, &values, host, now_secs)
            }
            HostEvent::ModalCancel { id } => {
                match id.as_str() {
                    library::MODAL_LOGIN => state.qr = None,
                    library::MODAL_SETTINGS => state.settings_open = false,
                    content::INTRO_MODAL_ID => state.content.intro_modal_open = false,
                    _ => {}
                }
                Ok(Vec::new())
            }
            _ => Ok(Vec::new()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_resolve_target(
        &self,
        state: &mut WindowState,
        request_id: Id,
        source_id: &str,
        raw_target: &str,
        variant: Option<String>,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let requested_entry_id = raw_target.to_owned();

        // Check section-scoped `FolderRoute` targets first so `section_id` is preserved losslessly
        // when clicking the inline `Play` button on a `playable_folder` subsection row!
        let unwrapped_raw = wbi::parse_plugin_uri(raw_target)
            .map(|(_, entry)| entry)
            .unwrap_or_else(|| raw_target.trim().to_owned());
        if let Some(route) = FolderRoute::decode(&unwrapped_raw) {
            match route.leaf() {
                FolderNode::PgcSection {
                    season_id,
                    section_id,
                } => {
                    return self.begin_resolve_pgc_season(
                        state,
                        request_id,
                        source_id,
                        requested_entry_id,
                        Some(*season_id),
                        None,
                        Some(*section_id),
                        variant,
                        host,
                        now_secs,
                    );
                }
                FolderNode::CheeseSection {
                    season_id,
                    section_id,
                } => {
                    return self.begin_resolve_cheese(
                        state,
                        request_id,
                        source_id,
                        requested_entry_id,
                        Some(*season_id),
                        None,
                        Some(*section_id),
                        variant,
                        host,
                    );
                }
                FolderNode::UgcSeasonSection {
                    mid,
                    season_id,
                    section_id,
                    bvid_hint,
                } => {
                    return self.begin_resolve_ugc_season(
                        state,
                        request_id,
                        source_id,
                        requested_entry_id,
                        *mid,
                        *season_id,
                        bvid_hint.clone(),
                        Some(*section_id),
                        PlayHint::default(),
                        variant,
                        host,
                        now_secs,
                    );
                }
                _ => {}
            }
        }

        let Some((target, hint)) = wbi::parse_target_with_hint(raw_target) else {
            return vec![source_error(
                request_id,
                "无法识别该哔哩哔哩视频/番剧/课堂/合集/直播地址",
                SourceErrorKind::NotFound,
                None,
            )];
        };
        let target = match target {
            BiliTarget::UgcPart { bvid, cid } => BiliTarget::Bvid {
                bvid,
                cid: Some(cid),
                page: 1,
            },
            other => other,
        };

        match target {
            BiliTarget::UgcPart { .. } => unreachable!(),
            BiliTarget::Bvid { bvid, cid, page } => {
                if let Some(cached) = self.lookup_view_json(&bvid)
                    && let Ok(meta) = playback::parse_ugc_view(&cached, cid, page, source_id)
                {
                    return self.request_vod_playurl(
                        state,
                        request_id,
                        requested_entry_id,
                        meta,
                        variant,
                        false,
                        host,
                        now_secs,
                    );
                }
                let prefetched_cid =
                    cid.or_else(|| (page <= 1).then(|| self.lookup_bvid_cid(&bvid)).flatten());
                let res = self.start_http(
                    state,
                    "GET",
                    format!(
                        "https://api.bilibili.com/x/web-interface/view?bvid={}",
                        wbi::encode_query_component(&bvid)
                    ),
                    true,
                    Some(request_id),
                    HttpFlow::ResolveView {
                        request_id,
                        source_id: source_id.into(),
                        requested_entry_id: requested_entry_id.clone(),
                        cid,
                        page,
                        target_section: None,
                        hint: PlayHint::default(),
                        prefer_season_start: false,
                        playlist_override: None,
                        directory_override: None,
                        variant: variant.clone(),
                    },
                    host,
                );
                if let Err(e) = res {
                    return vec![source_error(
                        request_id,
                        format!("无法提交解析任务：{}", error_message(e)),
                        SourceErrorKind::Network,
                        None,
                    )];
                }
                if let (Some(kcid), Some(mixin)) = (prefetched_cid, self.wbi.mixin())
                    && now_secs > 0
                    && state.http_jobs.len() < 5
                {
                    let params = vec![
                        ("cid", kcid.to_string()),
                        ("qn", self.prefs.preferred_qn.to_string()),
                        ("fnval", "4048".into()),
                        ("fnver", "0".into()),
                        ("fourk", "1".into()),
                        ("bvid", bvid.clone()),
                    ];
                    let query = wbi::sign_wbi_query(&params, &mixin, now_secs);
                    let url = format!("https://api.bilibili.com/x/player/wbi/playurl?{query}");
                    if self
                        .start_http(
                            state,
                            "GET",
                            url,
                            true,
                            Some(request_id),
                            HttpFlow::ResolveParallelPlay {
                                request_id,
                                cid: kcid,
                                used_mixin: Some(mixin),
                            },
                            host,
                        )
                        .is_ok()
                    {
                        state.parallel_resolves.insert(
                            request_id,
                            ParallelResolve {
                                requested_entry_id,
                                prefetched_cid: kcid,
                                variant,
                                meta: None,
                                play_json: None,
                                play_in_flight: true,
                                play_needs_wbi_retry: false,
                            },
                        );
                    }
                }
                Vec::new()
            }
            BiliTarget::Aid { aid, cid, page } => {
                let res = self.start_http(
                    state,
                    "GET",
                    format!("https://api.bilibili.com/x/web-interface/view?aid={aid}"),
                    true,
                    Some(request_id),
                    HttpFlow::ResolveView {
                        request_id,
                        source_id: source_id.into(),
                        requested_entry_id,
                        cid,
                        page,
                        target_section: None,
                        hint: PlayHint::default(),
                        prefer_season_start: false,
                        playlist_override: None,
                        directory_override: None,
                        variant,
                    },
                    host,
                );
                if let Err(e) = res {
                    vec![source_error(
                        request_id,
                        format!("无法提交解析任务：{}", error_message(e)),
                        SourceErrorKind::Network,
                        None,
                    )]
                } else {
                    Vec::new()
                }
            }
            BiliTarget::Episode(ep_id) => self.begin_resolve_pgc_season(
                state,
                request_id,
                source_id,
                requested_entry_id,
                None,
                Some(ep_id),
                None,
                variant,
                host,
                now_secs,
            ),
            BiliTarget::Season(season_id) => self.begin_resolve_pgc_season(
                state,
                request_id,
                source_id,
                requested_entry_id,
                Some(season_id),
                None,
                None,
                variant,
                host,
                now_secs,
            ),
            BiliTarget::CheeseSeason(season_id) => self.begin_resolve_cheese(
                state,
                request_id,
                source_id,
                requested_entry_id,
                Some(season_id),
                None,
                None,
                variant,
                host,
            ),
            BiliTarget::CheeseEpisode(ep_id) => self.begin_resolve_cheese(
                state,
                request_id,
                source_id,
                requested_entry_id,
                None,
                Some(ep_id),
                None,
                variant,
                host,
            ),
            BiliTarget::UgcSeason {
                mid,
                season_id,
                bvid_hint,
                section_id,
            } => self.begin_resolve_ugc_season(
                state,
                request_id,
                source_id,
                requested_entry_id,
                mid,
                season_id,
                bvid_hint,
                section_id,
                hint,
                variant,
                host,
                now_secs,
            ),
            BiliTarget::Series { mid, series_id } => self.begin_resolve_collection_list(
                state,
                request_id,
                source_id,
                requested_entry_id,
                format!(
                    "https://api.bilibili.com/x/v2/medialist/resource/list?type=5&biz_id={series_id}&otype=2&ps=50&direction=false&desc=true&sort_field=1&tid=0&with_current=false"
                ),
                CollectionDirTemplate::Series { mid, series_id },
                hint,
                variant,
                host,
            ),
            BiliTarget::FavFolder { media_id } => self.begin_resolve_collection_list(
                state,
                request_id,
                source_id,
                requested_entry_id,
                format!(
                    "https://api.bilibili.com/x/v3/fav/resource/list?media_id={media_id}&pn=1&ps=20&platform=web"
                ),
                CollectionDirTemplate::Fixed(format!("fav:{media_id}")),
                hint,
                variant,
                host,
            ),
            BiliTarget::Watchlater => {
                if !self.session.is_authenticated() {
                    return vec![source_error(
                        request_id,
                        "请先登录哔哩哔哩账号以播放稍后再看列表",
                        SourceErrorKind::Auth,
                        None,
                    )];
                }
                self.begin_resolve_collection_list(
                    state,
                    request_id,
                    source_id,
                    requested_entry_id,
                    "https://api.bilibili.com/x/v2/history/toview/web".into(),
                    CollectionDirTemplate::Fixed("watchlater".into()),
                    hint,
                    variant,
                    host,
                )
            }
            BiliTarget::Space { mid } => self.begin_resolve_collection_list(
                state,
                request_id,
                source_id,
                requested_entry_id,
                format!(
                    "https://api.bilibili.com/x/v2/medialist/resource/list?type=1&biz_id={mid}&otype=2&ps=30&direction=false&desc=true&sort_field=1&tid=0&with_current=false"
                ),
                CollectionDirTemplate::Fixed(format!("space:{mid}")),
                hint,
                variant,
                host,
            ),
            BiliTarget::LiveRoom(room_id) => {
                let res = self.start_http(
                    state,
                    "GET",
                    format!(
                        "https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo?room_id={room_id}&protocol=0,1&format=0,1,2&codec=0,1&qn=10000&platform=web"
                    ),
                    true,
                    Some(request_id),
                    HttpFlow::ResolveLivePlay {
                        request_id,
                        room_id,
                        source_id: source_id.into(),
                        variant,
                    },
                    host,
                );
                if let Err(e) = res {
                    vec![source_error(
                        request_id,
                        format!("无法提交解析任务：{}", error_message(e)),
                        SourceErrorKind::Network,
                        None,
                    )]
                } else {
                    Vec::new()
                }
            }
            BiliTarget::ShortUrl(short) => {
                let res = self.start_http(
                    state,
                    "GET",
                    short,
                    false,
                    Some(request_id),
                    HttpFlow::ShortRedirect {
                        request_id,
                        source_id: source_id.into(),
                        variant,
                    },
                    host,
                );
                if let Err(e) = res {
                    vec![source_error(
                        request_id,
                        format!("无法提交解析任务：{}", error_message(e)),
                        SourceErrorKind::Network,
                        None,
                    )]
                } else {
                    Vec::new()
                }
            }
        }
    }
}

iris_plugin_sdk::export_typed_plugin!(BilibiliPlugin, |plugin, event| {
    let now_ms = iris_plugin_sdk::guest::clock(false).map_or(0, |id| id.0);
    plugin.event(event, &mut iris_plugin_sdk::client::WasmHost, now_ms)
});

#[cfg(test)]
mod tests;
