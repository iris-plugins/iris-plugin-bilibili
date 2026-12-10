//! Now-playing state shown in the dock and toolbar, plus the part / episode actions.
//!
//! Browsing lives in the host: every catalog source is a tab under the plugin in Iris's browse
//! page, and parts / episodes come back in the resolved playlist so the host lists them. The
//! plugin's sidebar panel only carries account and settings (see [`crate::ui::build_sidebar`]).

use crate::{BilibiliPlugin, WindowState, playback::VideoMeta, ui};
use iris_plugin_sdk::api::{
    SidebarTab,
    v2::{HostCommand, source::PlaylistEntry},
};

pub(crate) const MODAL_LOGIN: &str = "bili.login";
pub(crate) const MODAL_SETTINGS: &str = "bili.settings";
/// Resolved-but-not-yet-opened media remembered per window.
const MAX_PENDING_NOW_PLAYING: usize = 4;

/// What the sidebar card, dock badges and toolbar know about the media playing in this window.
#[derive(Clone, Debug, Default)]
pub(crate) struct NowPlaying {
    /// The part / episode title, or the live room title.
    pub title: String,
    pub series_title: String,
    pub owner: String,
    pub cover: String,
    /// 1-based position among all parts / episodes, and their total.
    pub part_index: usize,
    pub part_count: usize,
    pub playlist: Vec<PlaylistEntry>,
    /// Index of the playing entry in `playlist`.
    pub current: Option<usize>,
    pub cid: Option<u64>,
    pub aid: u64,
    /// Stable deduplication key (`BV…`, `ep:…`, or `av…`).
    pub key: String,
    /// Playable entry ID (`ugc:BV…:cid`, `BV…`, `ep:…`).
    pub entry_id: String,
    pub is_live: bool,
    pub is_pgc: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub paused: bool,
    pub opened: bool,
    pub saved_position_secs: Option<u64>,
    pub last_heartbeat_secs: Option<u64>,
}

impl NowPlaying {
    pub(crate) fn from_meta(meta: &VideoMeta) -> Self {
        let ugc_key = format!("ugc:{}:{}", meta.bvid, meta.cid);
        let ep_key = meta.ep_id.map(|ep| format!("ep:{ep}"));
        let current = meta.playlist.iter().position(|p| {
            p.entry_id == ugc_key
                || (!meta.bvid.is_empty() && p.entry_id == meta.bvid)
                || ep_key.as_deref() == Some(p.entry_id.as_str())
        });
        let key = if let Some(ep) = meta.ep_id {
            format!("ep:{ep}")
        } else if !meta.bvid.is_empty() {
            meta.bvid.clone()
        } else if meta.aid > 0 {
            format!("av{}", meta.aid)
        } else {
            meta.entry_id.clone()
        };
        Self {
            title: meta.title.clone(),
            series_title: meta.series_title.clone(),
            owner: meta.owner.clone(),
            cover: meta.cover.clone(),
            part_index: meta.part_index.max(1),
            part_count: meta.part_count.max(1),
            playlist: meta.playlist.clone(),
            current,
            cid: Some(meta.cid),
            aid: meta.aid,
            key,
            entry_id: meta.entry_id.clone(),
            is_live: false,
            is_pgc: meta.ep_id.is_some(),
            position_secs: 0.0,
            duration_secs: 0.0,
            paused: false,
            opened: false,
            saved_position_secs: None,
            last_heartbeat_secs: None,
        }
    }

    pub(crate) fn live(room_id: u64) -> Self {
        Self {
            title: format!("直播间 {room_id}"),
            part_index: 1,
            part_count: 1,
            is_live: true,
            ..Self::default()
        }
    }

    /// The playlist entry `delta` steps away from the playing one.
    pub(crate) fn neighbor(&self, delta: isize) -> Option<&PlaylistEntry> {
        let current = self.current?;
        let target = current.checked_add_signed(delta)?;
        self.playlist.get(target)
    }
}

impl WindowState {
    pub(crate) fn stash_now_playing(&mut self, np: NowPlaying) {
        if let Some(cid) = np.cid {
            self.resolved_np.retain(|p| p.cid != Some(cid));
        }
        self.resolved_np.push(np);
        if self.resolved_np.len() > MAX_PENDING_NOW_PLAYING {
            self.resolved_np.remove(0);
        }
    }

    /// Picks the stashed card for media that just opened (`cid` for VOD, `live` for rooms).
    pub(crate) fn adopt_now_playing(&mut self, cid: Option<u64>, live: bool, title: Option<&str>) {
        let pos = match cid {
            Some(cid) => self.resolved_np.iter().rposition(|p| p.cid == Some(cid)),
            None if live => self.resolved_np.iter().rposition(|p| p.is_live),
            None => None,
        };
        self.now_playing = pos.map(|i| self.resolved_np.remove(i));
        if let (Some(np), Some(title)) = (self.now_playing.as_mut(), title)
            && np.is_live
            && !title.trim().is_empty()
        {
            np.title = title.trim().to_owned();
        }
    }
}

fn open_entry(source_id: &str, entry_id: &str, title: &str) -> HostCommand {
    HostCommand::OpenSourceEntry {
        source_id: source_id.to_owned(),
        entry_id: entry_id.to_owned(),
        variant: None,
        title: Some(ui::sanitize_single_line(title, 256)).filter(|t| !t.is_empty()),
    }
}

impl BilibiliPlugin {
    /// `library`: opens the browse page on the recommend source. Focus comes first so older
    /// hosts, which map `Plugins` to the plugin panel, still end on the source listing.
    pub(crate) fn open_library() -> Vec<HostCommand> {
        vec![
            Self::focus_sidebar(),
            HostCommand::OpenSourceFolder {
                source_id: "recommend".into(),
                folder_id: None,
            },
        ]
    }

    /// `hist.clear` from the settings panel: forgets local watch progress.
    pub(crate) fn clear_local_history(
        &mut self,
        state: &WindowState,
        host: &mut impl iris_plugin_sdk::client::Host,
    ) -> Vec<HostCommand> {
        self.prefs.history.clear();
        self.persist_prefs(host);
        let mut cmds = self.sync_ui(state);
        cmds.push(ui::toast("已清空本机观看记录"));
        cmds
    }

    /// `prev_part` / `next_part` from the command palette, shortcuts and the toolbar.
    pub(crate) fn part_action(&self, state: &WindowState, id: &str) -> Option<Vec<HostCommand>> {
        let delta = match id {
            "prev_part" => -1,
            "next_part" => 1,
            _ => return None,
        };
        let Some(np) = state.now_playing.as_ref().filter(|np| !np.is_live) else {
            return Some(vec![ui::toast("当前没有播放哔哩哔哩点播视频")]);
        };
        let Some(entry) = np.neighbor(delta) else {
            return Some(vec![ui::toast(if delta < 0 {
                "已经是第一个了"
            } else {
                "已经是最后一个了"
            })]);
        };
        Some(vec![open_entry(
            &entry.source_id,
            &entry.entry_id,
            &entry.title,
        )])
    }

    pub(crate) fn focus_sidebar() -> HostCommand {
        HostCommand::FocusSidebar {
            open: Some(true),
            mode: Some(SidebarTab::Plugins),
        }
    }
}

impl WindowState {
    /// A QR code request is in flight.
    pub(crate) fn qr_loading(&self) -> bool {
        self.http_jobs
            .values()
            .any(|j| matches!(j.flow, crate::HttpFlow::QrGenerate { .. }))
    }
}
