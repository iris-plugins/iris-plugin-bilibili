//! Sidebar browse state (three pages: 「在看 / 发现 / 我的」 with tabs, filters and folder
//! drill-down) and the now-playing card state shown in the sidebar, dock and toolbar.
//!
//! Browsing reuses the catalog pipeline: requests go through [`BilibiliPlugin::begin_browse`]
//! with a [`BrowseReply::Library`] ticket, so WBI signing, account epochs and the Nav replay
//! stay in one place. A newer ticket silently retires older answers. Entry ids carry `:`
//! (`ugc:BV…`, `ss:…`, `fav:…`), which action ids may not, so poster actions address entries by
//! list generation and index instead.

use crate::{BilibiliPlugin, BrowseReply, WindowState, playback::VideoMeta, ui, wbi};
use iris_plugin_sdk::{
    api::{
        SidebarTab, SourceEntryKind,
        v2::{
            HostCommand,
            source::{PlaylistEntry, SourceEntry, SourceFilter, SourcePage},
        },
    },
    client::Host,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MODAL_LOGIN: &str = "bili.login";
pub(crate) const MODAL_SETTINGS: &str = "bili.settings";
/// Most posters kept per sidebar grid; "加载更多" stops offering more beyond this.
pub(crate) const MAX_SIDEBAR_ENTRIES: usize = 60;
/// Resolved-but-not-yet-opened media remembered per window.
const MAX_PENDING_NOW_PLAYING: usize = 4;

/// Top-level page inside the Bilibili sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SidebarPage {
    #[default]
    Watching,
    Discover,
    Mine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LibTab {
    #[default]
    Recommend,
    Popular,
    Dynamic,
    Bangumi,
    Live,
    Favorites,
    History,
    Search,
}

impl LibTab {
    pub(crate) const DISCOVER_TABS: [LibTab; 4] = [
        LibTab::Recommend,
        LibTab::Popular,
        LibTab::Bangumi,
        LibTab::Live,
    ];

    pub(crate) const ALL: [LibTab; 8] = [
        LibTab::Recommend,
        LibTab::Popular,
        LibTab::Dynamic,
        LibTab::Bangumi,
        LibTab::Live,
        LibTab::Favorites,
        LibTab::History,
        LibTab::Search,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Recommend => "recommend",
            Self::Popular => "popular",
            Self::Dynamic => "dynamic",
            Self::Bangumi => "bangumi",
            Self::Live => "live",
            Self::Favorites => "favorites",
            Self::History => "history",
            Self::Search => "search",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Recommend => "推荐",
            Self::Popular => "热门",
            Self::Dynamic => "动态",
            Self::Bangumi => "番剧",
            Self::Live => "直播",
            Self::Favorites => "收藏",
            Self::History => "云端历史",
            Self::Search => "搜索",
        }
    }

    /// The catalog source that serves this tab (search runs through the recommend source).
    pub(crate) fn source_id(self) -> &'static str {
        match self {
            Self::Search => "recommend",
            other => other.key(),
        }
    }

    pub(crate) fn requires_login(self) -> bool {
        matches!(self, Self::Dynamic | Self::Favorites | Self::History)
    }

    pub(crate) fn is_mine(self) -> bool {
        matches!(self, Self::Dynamic | Self::Favorites | Self::History)
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Crumb {
    pub id: String,
    pub title: String,
}

#[derive(Debug)]
pub(crate) struct LibraryView {
    pub page: SidebarPage,
    pub tab: LibTab,
    /// Last active tab under 「发现」 so switching back from 「我的」 restores it.
    pub discover_tab: LibTab,
    /// When `true`, 「我的」 shows local persisted watch history instead of a cloud feed.
    pub mine_local: bool,
    /// Filter selections for the current tab (and folder level).
    pub filters: BTreeMap<String, String>,
    /// Drill-down stack: seasons (`ss:`) and favorite folders (`fav:`).
    pub folders: Vec<Crumb>,
    pub query: String,
    pub entries: Vec<SourceEntry>,
    /// Cached recommend cards shown on the idle 「在看」 page even after visiting other tabs.
    pub home_preview: Vec<SourceEntry>,
    pub home_preview_gen: u64,
    pub page_filters: Vec<SourceFilter>,
    pub next_page: Option<String>,
    pub loading: bool,
    pub appending: bool,
    /// The current view has been answered at least once (or needs no request).
    pub loaded: bool,
    pub error: Option<String>,
    pub auth_hint: Option<String>,
    /// Bumped whenever `entries` is replaced; poster actions carry it.
    pub list_gen: u64,
    /// Bumped per request; only the latest answer is applied.
    pub ticket: u64,
}

impl Default for LibraryView {
    fn default() -> Self {
        Self {
            page: SidebarPage::Watching,
            tab: LibTab::Recommend,
            discover_tab: LibTab::Recommend,
            mine_local: true,
            filters: BTreeMap::new(),
            folders: Vec::new(),
            query: String::new(),
            entries: Vec::new(),
            home_preview: Vec::new(),
            home_preview_gen: 0,
            page_filters: Vec::new(),
            next_page: None,
            loading: false,
            appending: false,
            loaded: false,
            error: None,
            auth_hint: None,
            list_gen: 0,
            ticket: 0,
        }
    }
}

impl LibraryView {
    pub(crate) fn folder(&self) -> Option<&Crumb> {
        self.folders.last()
    }

    fn begin(&mut self, append: bool) -> u64 {
        self.ticket = self.ticket.wrapping_add(1);
        self.loading = true;
        self.appending = append;
        self.error = None;
        if !append {
            self.entries.clear();
            self.next_page = None;
            self.auth_hint = None;
            self.list_gen = self.list_gen.wrapping_add(1);
        }
        self.ticket
    }

    /// Applies the page if it answers the latest request; returns whether it did.
    pub(crate) fn receive(&mut self, ticket: u64, page: SourcePage) -> bool {
        if ticket != self.ticket || !self.loading {
            return false;
        }
        self.loading = false;
        self.loaded = true;
        self.error = None;
        self.auth_hint = (!page.authenticated)
            .then(|| page.auth_hint.clone())
            .flatten()
            .or_else(|| (!page.authenticated).then(|| "这个列表需要先登录哔哩哔哩".to_owned()));
        if !self.appending || !page.filters.is_empty() {
            self.page_filters = page.filters;
        }
        if !self.appending {
            self.entries.clear();
        }
        let mut seen: BTreeSet<String> = self.entries.iter().map(|e| e.id.clone()).collect();
        for entry in page.entries {
            if self.entries.len() >= MAX_SIDEBAR_ENTRIES {
                break;
            }
            if seen.insert(entry.id.clone()) {
                self.entries.push(entry);
            }
        }
        if self.tab == LibTab::Recommend && self.folders.is_empty() && !self.entries.is_empty() {
            self.home_preview = self.entries.iter().take(6).cloned().collect();
            self.home_preview_gen = self.home_preview_gen.wrapping_add(1);
        }
        self.next_page = page
            .next_page
            .filter(|_| self.entries.len() < MAX_SIDEBAR_ENTRIES);
        true
    }

    pub(crate) fn fail(&mut self, ticket: u64, message: String) -> bool {
        if ticket != self.ticket || !self.loading {
            return false;
        }
        self.loading = false;
        self.loaded = true;
        self.error = Some(message);
        true
    }

    /// Forgets everything account-scoped; the next open or refresh loads again.
    pub(crate) fn reset_for_account(&mut self) {
        self.ticket = self.ticket.wrapping_add(1);
        self.list_gen = self.list_gen.wrapping_add(1);
        self.folders.clear();
        self.filters.clear();
        self.entries.clear();
        self.home_preview.clear();
        self.page_filters.clear();
        self.next_page = None;
        self.loading = false;
        self.appending = false;
        self.loaded = false;
        self.error = None;
        self.auth_hint = None;
    }

    fn switch_to(&mut self, tab: LibTab) {
        self.tab = tab;
        if tab.is_mine() {
            self.mine_local = false;
        } else {
            self.discover_tab = tab;
        }
        self.folders.clear();
        self.filters.clear();
        self.page_filters.clear();
    }

    pub(crate) fn search_pending(&self) -> bool {
        self.tab == LibTab::Search && self.folders.is_empty() && self.query.trim().is_empty()
    }
}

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
    /// Distinguishes episode-list actions of one card from the next.
    pub serial: u64,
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
            serial: 0,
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
    pub(crate) fn stash_now_playing(&mut self, mut np: NowPlaying) {
        self.np_serial = self.np_serial.wrapping_add(1);
        np.serial = self.np_serial;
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
    /// Re-renders the sidebar (and dock/toolbar) in place.
    pub(crate) fn library_refresh(&self, state: &WindowState) -> Vec<HostCommand> {
        self.sync_ui(state)
    }

    /// Requests the current feed (or its next page) and refreshes the sidebar.
    pub(crate) fn library_load(
        &self,
        state: &mut WindowState,
        append: bool,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let lib = &mut state.library;
        let folder = lib.folder().map(|c| c.id.clone());
        if folder.is_none()
            && (lib.search_pending()
                || (lib.tab.requires_login() && !self.session.is_authenticated()))
        {
            lib.ticket = lib.ticket.wrapping_add(1);
            lib.loading = false;
            lib.loaded = true;
            lib.error = None;
            lib.entries.clear();
            lib.next_page = None;
            lib.list_gen = lib.list_gen.wrapping_add(1);
            return self.library_refresh(state);
        }
        if append && lib.next_page.is_none() {
            return Vec::new();
        }
        let cursor = if append { lib.next_page.clone() } else { None };
        let query = (lib.tab == LibTab::Search && folder.is_none())
            .then(|| lib.query.trim().to_owned())
            .filter(|q| !q.is_empty());
        let source_id = lib.tab.source_id().to_owned();
        let filters = lib.filters.clone();
        let ticket = lib.begin(append);
        let mut cmds = self.begin_browse(
            state,
            BrowseReply::Library(ticket),
            source_id,
            folder,
            cursor,
            query,
            filters,
            false,
            0,
            host,
            now_secs,
        );
        if state.library.loading && state.library.ticket == ticket {
            cmds.extend(self.library_refresh(state));
        }
        cmds
    }

    /// Switches sidebar to 「发现」 and ensures its active feed is loaded.
    pub(crate) fn open_discover(
        &self,
        state: &mut WindowState,
        focus: bool,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        state.library.page = SidebarPage::Discover;
        let need_switch = state.library.tab.is_mine();
        if need_switch {
            let target = state.library.discover_tab;
            state.library.switch_to(target);
        }
        let mut cmds = if need_switch || (!state.library.loaded && !state.library.loading) {
            self.library_load(state, false, host, now_secs)
        } else {
            self.library_refresh(state)
        };
        if focus {
            cmds.push(Self::focus_sidebar());
        }
        cmds
    }

    /// Loads the recommend feed into the sidebar when the sidebar opens idle for the first time.
    pub(crate) fn ensure_home_preview_loaded(
        &self,
        state: &mut WindowState,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        if state.library.loaded || state.library.loading || !state.library.home_preview.is_empty() {
            return Vec::new();
        }
        state.library.switch_to(LibTab::Recommend);
        self.library_load(state, false, host, now_secs)
    }

    pub(crate) fn library_search(
        &self,
        state: &mut WindowState,
        query: &str,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let query = ui::sanitize_single_line(query, 128);
        state.library.page = SidebarPage::Discover;
        if state.library.tab != LibTab::Search {
            state.library.switch_to(LibTab::Search);
        } else {
            state.library.folders.clear();
        }
        state.library.query = query;
        let mut cmds = self.library_load(state, false, host, now_secs);
        cmds.push(Self::focus_sidebar());
        cmds
    }

    /// Handles `library`, `page.*`, `mine.*`, `hist.*`, and `lib.*` actions.
    pub(crate) fn library_action(
        &mut self,
        state: &mut WindowState,
        id: &str,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Option<Vec<HostCommand>> {
        match id {
            "library" => return Some(self.open_discover(state, true, host, now_secs)),
            "page.watching" => {
                state.library.page = SidebarPage::Watching;
                let mut cmds = self.ensure_home_preview_loaded(state, host, now_secs);
                if cmds.is_empty() {
                    cmds = self.library_refresh(state);
                }
                return Some(cmds);
            }
            "page.discover" => return Some(self.open_discover(state, false, host, now_secs)),
            "page.mine" => {
                state.library.page = SidebarPage::Mine;
                if state.library.mine_local {
                    return Some(self.library_refresh(state));
                }
                if !state.library.tab.is_mine() {
                    state.library.switch_to(LibTab::Favorites);
                }
                return Some(self.library_load(state, false, host, now_secs));
            }
            "mine.local" => {
                state.library.page = SidebarPage::Mine;
                state.library.mine_local = true;
                state.library.folders.clear();
                return Some(self.library_refresh(state));
            }
            "hist.clear" => {
                self.prefs.history.clear();
                self.persist_prefs(host);
                let mut cmds = self.library_refresh(state);
                cmds.push(ui::toast("已清空本机观看记录"));
                return Some(cmds);
            }
            _ => {}
        }
        if let Some(idx_str) = id.strip_prefix("hist.open.") {
            let idx = idx_str.parse::<usize>().ok()?;
            let entry = self.prefs.history.get(idx)?.clone();
            state.library.page = SidebarPage::Watching;
            let mut cmds = vec![open_entry("history", &entry.entry_id, &entry.title)];
            cmds.extend(self.library_refresh(state));
            return Some(cmds);
        }
        if let Some(pair) = id.strip_prefix("home.open.") {
            let (generation, idx) = pair.split_once('.')?;
            if generation.parse::<u64>().ok()? != state.library.home_preview_gen {
                return Some(Vec::new());
            }
            let entry = state
                .library
                .home_preview
                .get(idx.parse::<usize>().ok()?)?
                .clone();
            return Some(self.library_open_entry(state, &entry, "recommend", host, now_secs));
        }
        let rest = id.strip_prefix("lib.")?;
        let cmds = if let Some(key) = rest.strip_prefix("tab.") {
            let tab = LibTab::from_key(key)?;
            state.library.page = if tab.is_mine() {
                SidebarPage::Mine
            } else {
                SidebarPage::Discover
            };
            state.library.switch_to(tab);
            self.library_load(state, false, host, now_secs)
        } else if let Some(pair) = rest.strip_prefix("f.") {
            let (fi, oi) = pair.split_once('.')?;
            let filter = state.library.page_filters.get(fi.parse::<usize>().ok()?)?;
            let option = filter.options.get(oi.parse::<usize>().ok()?)?;
            let (fid, value) = (filter.id.clone(), option.value.clone());
            state.library.filters.insert(fid, value);
            self.library_load(state, false, host, now_secs)
        } else if let Some(pair) = rest.strip_prefix("open.") {
            let (generation, idx) = pair.split_once('.')?;
            if generation.parse::<u64>().ok()? != state.library.list_gen {
                return Some(Vec::new());
            }
            let entry = state
                .library
                .entries
                .get(idx.parse::<usize>().ok()?)?
                .clone();
            let source_id = state.library.tab.source_id().to_owned();
            self.library_open_entry(state, &entry, &source_id, host, now_secs)
        } else {
            match rest {
                "back" => {
                    state.library.folders.pop();
                    state.library.filters.clear();
                    self.library_load(state, false, host, now_secs)
                }
                "more" => self.library_load(state, true, host, now_secs),
                "reload" => self.library_load(state, false, host, now_secs),
                "home.refresh" => {
                    state.library.switch_to(LibTab::Recommend);
                    self.library_load(state, false, host, now_secs)
                }
                "search.clear" => {
                    state.library.query.clear();
                    state.library.page = SidebarPage::Discover;
                    state.library.switch_to(LibTab::Recommend);
                    self.library_load(state, false, host, now_secs)
                }
                "playall" => {
                    let crumb = state.library.folder()?.clone();
                    let source_id = state.library.tab.source_id().to_owned();
                    state.library.page = SidebarPage::Watching;
                    let mut cmds = vec![open_entry(&source_id, &crumb.id, &crumb.title)];
                    cmds.extend(self.library_refresh(state));
                    cmds
                }
                _ => return None,
            }
        };
        Some(cmds)
    }

    fn library_open_entry(
        &self,
        state: &mut WindowState,
        entry: &SourceEntry,
        source_id: &str,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let drill = entry.kind == SourceEntryKind::Folder
            && (entry.id.starts_with("ss:") || entry.id.starts_with("fav:"));
        if drill {
            if state.library.folders.len() >= 4 {
                state.library.folders.remove(0);
            }
            state.library.folders.push(Crumb {
                id: entry.id.clone(),
                title: ui::sanitize_single_line(&entry.name, 120),
            });
            state.library.filters.clear();
            return self.library_load(state, false, host, now_secs);
        }
        // Videos, live rooms and multi-part videos (`ugc:BV…` starts at P1 with every part
        // in the playlist) play right away and switch the sidebar to 「在看」.
        state.library.page = SidebarPage::Watching;
        let mut cmds = vec![open_entry(source_id, &entry.id, &entry.name)];
        cmds.extend(self.library_refresh(state));
        cmds
    }

    /// The sidebar input: a recognizable BV / av / ep / ss / live / link plays directly,
    /// anything else searches right inside the sidebar's 「发现」 page.
    pub(crate) fn quick_open(
        &self,
        state: &mut WindowState,
        raw: &str,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let raw = raw.trim();
        if raw.is_empty() {
            return self.open_discover(state, true, host, now_secs);
        }
        if wbi::parse_target(raw).is_some() {
            state.library.page = SidebarPage::Watching;
            let mut cmds = vec![open_entry("recommend", raw, raw), ui::toast("正在解析…")];
            cmds.extend(self.library_refresh(state));
            return cmds;
        }
        self.library_search(state, raw, host, now_secs)
    }

    /// `prev_part`, `next_part` and `part.<serial>.<idx>` from the sidebar, dock and toolbar.
    pub(crate) fn part_action(&self, state: &WindowState, id: &str) -> Option<Vec<HostCommand>> {
        let np = state.now_playing.as_ref();
        let entry = match id {
            "prev_part" | "next_part" => {
                let Some(np) = np.filter(|np| !np.is_live) else {
                    return Some(vec![ui::toast("当前没有播放哔哩哔哩点播视频")]);
                };
                let delta = if id == "prev_part" { -1 } else { 1 };
                match np.neighbor(delta) {
                    Some(entry) => entry,
                    None => {
                        return Some(vec![ui::toast(if delta < 0 {
                            "已经是第一个了"
                        } else {
                            "已经是最后一个了"
                        })]);
                    }
                }
            }
            _ => {
                let (serial, idx) = id.strip_prefix("part.")?.split_once('.')?;
                let np = np?;
                if serial.parse::<u64>().ok()? != np.serial {
                    return Some(Vec::new());
                }
                if Some(idx.parse::<usize>().ok()?) == np.current {
                    return Some(Vec::new());
                }
                np.playlist.get(idx.parse::<usize>().ok()?)?
            }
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
