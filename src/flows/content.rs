//! Content panel wiring: per-window subject/intro/comment state, lazy intro fetches,
//! `CollectionRead` pagination + local diff replies, `ContentAction` writes + sub-replies,
//! and strict `ControlHttp` handle cleanup across media/context/account boundaries.

use crate::{
    BilibiliPlugin, HttpFlow, WindowState,
    auth::WbiKeys,
    cheese,
    content::{
        self, Comment, CommentKind, CommentPage, CommentSort, CommentSubject, IntroPerson,
        ReplyTarget, RowKey, SubReplyPage, ThreadView, VideoIntro, actions,
    },
    enhance::CidRecord,
    ui, wbi,
};
use iris_plugin_sdk::{
    api::{
        Widget,
        content::{
            COLLECTION_BATCH_ROWS, CollectionChange, CollectionRead, CollectionReason,
            CollectionRow, ContentAction, ContentOutcome, ContentTarget,
        },
        is_valid_id,
        v2::{ErrorCode, HostCommand, Id, LogLevel, WireU64},
    },
    client::Host,
    error_message,
    serde_json::Value,
    ui as sdk_ui,
};
use std::collections::{BTreeMap, BTreeSet};

/// Host validation caps a single `CollectionBatch` at 512 widgets across all rows.
const MAX_BATCH_WIDGETS: usize = 512;
/// Bound in-memory threads per window so endless scrolling stays bounded.
const MAX_CACHED_THREADS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IntroSource {
    pub bvid: String,
    pub aid: u64,
    pub ep_id: Option<u64>,
    pub season_id: Option<u64>,
    pub is_pgc: bool,
    pub is_cheese: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ThreadEntry {
    pub comment: Comment,
    pub revision: u64,
    pub expanded: bool,
    pub sub_replies: Vec<(Comment, u64)>,
    pub sub_page: u32,
    pub sub_total: u64,
    pub sub_has_more: bool,
    pub more_row_revision: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingWbiComment {
    pub request: CollectionRead,
    pub retried_wbi: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CommentModel {
    pub mount_id: Option<Id>,
    pub data_key: String,
    pub revision: WireU64,
    /// Last `(row.key, row.revision)` list emitted to the host for the active mount.
    pub emitted_keys: Vec<(String, WireU64)>,
    /// Monotonic revision per row key so re-emitted modified rows always strictly increase.
    pub row_revisions: BTreeMap<String, u64>,
    pub threads: Vec<ThreadEntry>,
    pub next_offset: Option<String>,
    pub is_end: bool,
    pub all_count: Option<u64>,
    pub input_disabled: bool,
    pub input_hint: Option<String>,
    pub show_guest_hint: bool,
    pub loaded: bool,
    /// True after a local mutation (expand/collapse/like/post) that emitted `CollectionChanged`.
    pub local_dirty: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SidebarPage {
    #[default]
    Comments,
    Intro,
    Settings,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WindowContentState {
    pub page: SidebarPage,
    pub subject: Option<CommentSubject>,
    pub intro_source: Option<IntroSource>,
    pub intro: Option<VideoIntro>,
    /// True once an authoritative intro (`view/detail` or full PGC/Cheese season) is loaded.
    pub intro_loaded: bool,
    pub intro_loading: bool,
    pub intro_error: Option<String>,
    pub intro_modal_open: bool,
    pub sort: CommentSort,
    pub comments: CommentModel,
    pub reply_target: Option<ReplyTarget>,
    pub pending_wbi_read: Option<PendingWbiComment>,
}

/// Calls `content::comment_data_key` and falls back to a host-valid id if the stub returns empty.
pub(crate) fn effective_data_key(subject: &CommentSubject, sort: CommentSort) -> String {
    let key = content::comment_data_key(subject, sort);
    if is_valid_id(&key) {
        key
    } else {
        format!(
            "c{}-{}-{}",
            subject.kind.type_code(),
            subject.oid,
            sort.mode()
        )
    }
}

/// Calls `content::draft_key` and falls back to a host-valid id if the stub returns empty.
pub(crate) fn effective_draft_key(state: &WindowState, subject: &CommentSubject) -> String {
    let ctx = state.generation.context.0;
    let media = state.generation.media.0;
    let key = content::draft_key(ctx, media, subject, state.content.reply_target.as_ref());
    if is_valid_id(&key) {
        key
    } else if let Some(target) = &state.content.reply_target {
        format!(
            "d{ctx}-{media}-{}-{}-{}-{}",
            subject.kind.type_code(),
            subject.oid,
            target.root,
            target.parent
        )
    } else {
        format!(
            "d{ctx}-{media}-{}-{}",
            subject.kind.type_code(),
            subject.oid
        )
    }
}

fn count_widgets(widgets: &[Widget]) -> usize {
    let mut total = 0;
    for w in widgets {
        total += 1;
        match w {
            Widget::Row { children, .. }
            | Widget::Column { children, .. }
            | Widget::Card { children, .. } => total += count_widgets(children),
            _ => {}
        }
    }
    total
}

fn compute_guest_hint(
    authenticated: bool,
    is_end: bool,
    thread_count: usize,
    all_count: Option<u64>,
) -> bool {
    is_end && (!authenticated || (thread_count <= 3 && all_count.is_some_and(|total| total > 3)))
}

fn sanitize_optional_msg(msg: Option<String>) -> Option<String> {
    msg.map(|m| ui::sanitize_single_line(&m, 512))
        .filter(|m| !m.is_empty())
}

impl CommentModel {
    pub(crate) fn reset_for_reload(&mut self) {
        self.mount_id = None;
        self.data_key.clear();
        self.revision = WireU64(0);
        self.emitted_keys.clear();
        self.row_revisions.clear();
        self.threads.clear();
        self.next_offset = None;
        self.is_end = false;
        self.all_count = None;
        self.input_disabled = false;
        self.input_hint = None;
        self.show_guest_hint = false;
        self.loaded = false;
        self.local_dirty = false;
    }

    pub(crate) fn next_revision_for_key(&mut self, key: &str) -> u64 {
        let rev = self.row_revisions.entry(key.to_owned()).or_insert(0);
        *rev = rev.saturating_add(1).max(1);
        *rev
    }

    fn bump_thread_revision(&mut self, thread_idx: usize) {
        let rpid = self.threads[thread_idx].comment.rpid;
        let key = RowKey::Comment { rpid }.encode();
        let next = if key.is_empty() {
            self.threads[thread_idx].revision.saturating_add(1).max(1)
        } else {
            self.next_revision_for_key(&key)
        };
        self.threads[thread_idx].revision = next;
    }

    fn bump_sub_revision(&mut self, thread_idx: usize, sub_idx: usize) {
        let root = self.threads[thread_idx].comment.rpid;
        let rpid = self.threads[thread_idx].sub_replies[sub_idx].0.rpid;
        let key = RowKey::SubReply { root, rpid }.encode();
        let next = if key.is_empty() {
            self.threads[thread_idx].sub_replies[sub_idx]
                .1
                .saturating_add(1)
                .max(1)
        } else {
            self.next_revision_for_key(&key)
        };
        self.threads[thread_idx].sub_replies[sub_idx].1 = next;
    }

    fn bump_more_row_revision(&mut self, thread_idx: usize) {
        let root = self.threads[thread_idx].comment.rpid;
        let next_page = self.threads[thread_idx].sub_page.saturating_add(1).max(1);
        let key = RowKey::MoreReplies { root, next_page }.encode();
        let next = if key.is_empty() {
            self.threads[thread_idx]
                .more_row_revision
                .saturating_add(1)
                .max(1)
        } else {
            self.next_revision_for_key(&key)
        };
        self.threads[thread_idx].more_row_revision = next;
    }

    pub(crate) fn bump_all_revisions(&mut self) {
        for i in 0..self.threads.len() {
            self.bump_thread_revision(i);
            for j in 0..self.threads[i].sub_replies.len() {
                self.bump_sub_revision(i, j);
            }
            if self.threads[i].sub_has_more {
                self.bump_more_row_revision(i);
            }
        }
    }

    /// Flattens the current threads (+ expanded sub-replies + more/guest rows) into `CollectionRow`s.
    pub(crate) fn flatten_rows(&self, can_write: bool) -> Vec<CollectionRow> {
        let mut rows = Vec::new();
        for thread in &self.threads {
            rows.push(content::comment_row(
                &thread.comment,
                thread.revision.max(1),
                ThreadView {
                    expanded: thread.expanded,
                    can_write,
                },
            ));
            if thread.expanded {
                let root = thread.comment.rpid;
                for (reply, rev) in &thread.sub_replies {
                    rows.push(content::sub_reply_row(
                        root,
                        reply,
                        (*rev).max(1),
                        can_write,
                    ));
                }
                if thread.sub_has_more {
                    let remaining = thread
                        .sub_total
                        .saturating_sub(thread.sub_replies.len() as u64);
                    let mut more = content::more_replies_row(
                        root,
                        thread.sub_page.saturating_add(1).max(1),
                        remaining,
                    );
                    more.revision = WireU64(thread.more_row_revision.max(1));
                    rows.push(more);
                }
            }
        }
        if self.show_guest_hint {
            rows.push(content::guest_hint_row());
        }
        rows
    }

    /// Fits a slice of rows within host batch caps (`COLLECTION_BATCH_ROWS` and 512 widgets).
    fn cap_batch_rows(rows: Vec<CollectionRow>) -> Vec<CollectionRow> {
        let mut out = Vec::with_capacity(rows.len().min(COLLECTION_BATCH_ROWS));
        let mut widgets = 0usize;
        for row in rows {
            if out.len() >= COLLECTION_BATCH_ROWS {
                break;
            }
            let w = count_widgets(&row.widgets);
            if widgets + w > MAX_BATCH_WIDGETS {
                break;
            }
            widgets += w;
            out.push(row);
        }
        out
    }

    /// Fits the trailing suffix of `rows` (preserving contiguity with the anchor after it)
    /// within host batch caps (`COLLECTION_BATCH_ROWS` and 512 widgets).
    fn cap_batch_rows_tail(rows: Vec<CollectionRow>) -> Vec<CollectionRow> {
        let mut chosen = Vec::with_capacity(rows.len().min(COLLECTION_BATCH_ROWS));
        let mut widgets = 0usize;
        for row in rows.into_iter().rev() {
            if chosen.len() >= COLLECTION_BATCH_ROWS {
                break;
            }
            let w = count_widgets(&row.widgets);
            if widgets + w > MAX_BATCH_WIDGETS {
                break;
            }
            widgets += w;
            chosen.push(row);
        }
        chosen.reverse();
        chosen
    }

    /// Applies page 1 (`Initial` / server `Refresh` / `Restore`) and returns the `CollectionBatch` command.
    pub(crate) fn apply_first_page(
        &mut self,
        request: &CollectionRead,
        page: CommentPage,
        authenticated: bool,
    ) -> HostCommand {
        let mut seen = BTreeSet::new();
        let mut threads = Vec::new();
        for mut c in page.pinned {
            c.pinned = true;
            if seen.insert(c.rpid) && threads.len() < MAX_CACHED_THREADS {
                let key = RowKey::Comment { rpid: c.rpid }.encode();
                let rev = if key.is_empty() {
                    1
                } else {
                    self.next_revision_for_key(&key)
                };
                let sub_total = c.reply_count;
                threads.push(ThreadEntry {
                    comment: c,
                    revision: rev,
                    expanded: false,
                    sub_replies: Vec::new(),
                    sub_page: 0,
                    sub_total,
                    sub_has_more: false,
                    more_row_revision: 1,
                });
            }
        }
        for c in page.comments {
            if seen.insert(c.rpid) && threads.len() < MAX_CACHED_THREADS {
                let key = RowKey::Comment { rpid: c.rpid }.encode();
                let rev = if key.is_empty() {
                    1
                } else {
                    self.next_revision_for_key(&key)
                };
                let sub_total = c.reply_count;
                threads.push(ThreadEntry {
                    comment: c,
                    revision: rev,
                    expanded: false,
                    sub_replies: Vec::new(),
                    sub_page: 0,
                    sub_total,
                    sub_has_more: false,
                    more_row_revision: 1,
                });
            }
        }
        self.threads = threads;
        self.next_offset = page.next_offset;
        self.is_end = page.is_end || self.next_offset.is_none();
        self.all_count = page.all_count;
        self.input_disabled = page.input_disabled;
        self.input_hint = page.input_hint;
        self.show_guest_hint = compute_guest_hint(
            authenticated,
            self.is_end,
            self.threads.len(),
            self.all_count,
        );
        self.loaded = true;
        self.local_dirty = false;
        self.mount_id = Some(request.mount_id);
        self.data_key = request.data_key.clone();

        let can_write = authenticated && !self.input_disabled;
        let all_rows = self.flatten_rows(can_write);
        let total = all_rows.len();
        let rows = Self::cap_batch_rows(all_rows);
        let after = rows.len() < total || !self.is_end;
        let emitted: Vec<(String, WireU64)> =
            rows.iter().map(|r| (r.key.clone(), r.revision)).collect();
        let changes = if rows.is_empty() && request.base_revision.0 == 0 {
            Vec::new()
        } else {
            vec![CollectionChange::Reset { rows }]
        };
        let reply = sdk_ui::collection_batch(request, changes, false, after);
        if let HostCommand::CollectionBatch { batch } = &reply {
            self.revision = batch.revision;
            self.emitted_keys = emitted;
        }
        reply
    }

    /// Appends an `After` page and returns the incremental `Insert` `CollectionBatch`.
    pub(crate) fn apply_after_page(
        &mut self,
        request: &CollectionRead,
        page: CommentPage,
        authenticated: bool,
    ) -> HostCommand {
        let mut seen: BTreeSet<u64> = self.threads.iter().map(|t| t.comment.rpid).collect();
        let mut added_rows = Vec::new();
        let can_write = authenticated && !self.input_disabled;
        for c in page.comments {
            if self.threads.len() >= MAX_CACHED_THREADS {
                break;
            }
            if seen.insert(c.rpid) {
                let key = RowKey::Comment { rpid: c.rpid }.encode();
                let rev = if key.is_empty() {
                    1
                } else {
                    self.next_revision_for_key(&key)
                };
                let sub_total = c.reply_count;
                let row = content::comment_row(
                    &c,
                    rev,
                    ThreadView {
                        expanded: false,
                        can_write,
                    },
                );
                self.threads.push(ThreadEntry {
                    comment: c,
                    revision: rev,
                    expanded: false,
                    sub_replies: Vec::new(),
                    sub_page: 0,
                    sub_total,
                    sub_has_more: false,
                    more_row_revision: 1,
                });
                added_rows.push(row);
            }
        }
        self.next_offset = page.next_offset;
        // Avoid an infinite edge stall in host collections if the page yielded zero new rows.
        self.is_end = page.is_end
            || self.next_offset.is_none()
            || added_rows.is_empty()
            || self.threads.len() >= MAX_CACHED_THREADS;
        if page.all_count.is_some() {
            self.all_count = page.all_count;
        }
        let prev_guest = self.show_guest_hint;
        self.show_guest_hint = compute_guest_hint(
            authenticated,
            self.is_end,
            self.threads.len(),
            self.all_count,
        );
        if self.show_guest_hint && !prev_guest {
            added_rows.push(content::guest_hint_row());
        }

        let rows = Self::cap_batch_rows(added_rows);
        let added_keys: Vec<(String, WireU64)> =
            rows.iter().map(|r| (r.key.clone(), r.revision)).collect();
        let changes = if rows.is_empty() {
            Vec::new()
        } else {
            vec![CollectionChange::Insert {
                after: request.anchor.clone(),
                rows,
            }]
        };
        // Echo `request.before` so host front-eviction state is preserved.
        let reply = sdk_ui::collection_batch(request, changes, request.before, !self.is_end);
        if let HostCommand::CollectionBatch { batch } = &reply {
            self.revision = batch.revision;
            self.emitted_keys.extend(added_keys);
        }
        reply
    }

    /// Serves `CollectionReason::Before` from the cached prefix of `flatten_rows` immediately
    /// preceding `request.anchor` (e.g. after a `Restore` sub-window or host front-eviction),
    /// falling back to an empty batch with `before = false` once at index 0 or unanchored.
    pub(crate) fn build_before_batch(
        &mut self,
        request: &CollectionRead,
        authenticated: bool,
    ) -> HostCommand {
        let can_write = authenticated && !self.input_disabled;
        let all_rows = self.flatten_rows(can_write);
        self.build_before_from_rows(all_rows, request)
    }

    pub(crate) fn build_before_from_rows(
        &mut self,
        all_rows: Vec<CollectionRow>,
        request: &CollectionRead,
    ) -> HostCommand {
        let anchor_key = request
            .anchor
            .as_deref()
            .or_else(|| self.emitted_keys.first().map(|(k, _)| k.as_str()));
        let anchor_idx = anchor_key
            .filter(|k| !k.is_empty())
            .and_then(|k| all_rows.iter().position(|r| r.key == k));
        let Some(idx) = anchor_idx.filter(|&i| i > 0) else {
            let reply = sdk_ui::collection_batch(request, Vec::new(), false, request.after);
            if let HostCommand::CollectionBatch { batch } = &reply {
                self.revision = batch.revision;
            }
            return reply;
        };
        const PAGE: usize = 24;
        let start_cand = idx.saturating_sub(PAGE);
        let slice = Self::cap_batch_rows_tail(all_rows[start_cand..idx].to_vec());
        let new_start = idx.saturating_sub(slice.len());
        let before = new_start > 0;
        let prepended: Vec<(String, WireU64)> =
            slice.iter().map(|r| (r.key.clone(), r.revision)).collect();
        let changes = if slice.is_empty() {
            Vec::new()
        } else {
            vec![CollectionChange::Insert {
                after: None,
                rows: slice,
            }]
        };
        let reply = sdk_ui::collection_batch(request, changes, before, request.after);
        if let HostCommand::CollectionBatch { batch } = &reply {
            self.revision = batch.revision;
            if !prepended.is_empty() {
                let existing: BTreeSet<String> =
                    self.emitted_keys.iter().map(|(k, _)| k.clone()).collect();
                let mut next = Vec::with_capacity(prepended.len() + self.emitted_keys.len());
                for item in prepended {
                    if !existing.contains(&item.0) {
                        next.push(item);
                    }
                }
                next.append(&mut self.emitted_keys);
                self.emitted_keys = next;
            }
        }
        reply
    }

    /// Serves `CollectionReason::After` from cached rows following `request.anchor` (e.g. after
    /// a `Restore` sub-window ended before `all_rows.len()`), returning `None` once the cached
    /// tail is exhausted so the caller fetches the next remote page.
    pub(crate) fn try_build_cached_after_batch(
        &mut self,
        request: &CollectionRead,
        authenticated: bool,
    ) -> Option<HostCommand> {
        let can_write = authenticated && !self.input_disabled;
        let all_rows = self.flatten_rows(can_write);
        self.try_build_cached_after_from_rows(all_rows, request)
    }

    pub(crate) fn try_build_cached_after_from_rows(
        &mut self,
        all_rows: Vec<CollectionRow>,
        request: &CollectionRead,
    ) -> Option<HostCommand> {
        let total = all_rows.len();
        let anchor_key = request
            .anchor
            .as_deref()
            .or_else(|| self.emitted_keys.last().map(|(k, _)| k.as_str()))
            .filter(|k| !k.is_empty())?;
        let idx = all_rows.iter().position(|r| r.key == anchor_key)?;
        if idx + 1 >= total {
            return None;
        }
        const PAGE: usize = 24;
        let end_cand = (idx + 1 + PAGE).min(total);
        let slice = Self::cap_batch_rows(all_rows[idx + 1..end_cand].to_vec());
        if slice.is_empty() {
            return None;
        }
        let new_end = idx + 1 + slice.len();
        let after = new_end < total || !self.is_end;
        let appended: Vec<(String, WireU64)> =
            slice.iter().map(|r| (r.key.clone(), r.revision)).collect();
        let reply = sdk_ui::collection_batch(
            request,
            vec![CollectionChange::Insert {
                after: request.anchor.clone(),
                rows: slice,
            }],
            request.before,
            after,
        );
        if let HostCommand::CollectionBatch { batch } = &reply {
            self.revision = batch.revision;
            let existing: BTreeSet<String> =
                self.emitted_keys.iter().map(|(k, _)| k.clone()).collect();
            for item in appended {
                if !existing.contains(&item.0) {
                    self.emitted_keys.push(item);
                }
            }
        }
        Some(reply)
    }

    /// Rebuilds a bounded window around `request.anchor` for `CollectionReason::Restore`.
    pub(crate) fn build_restore_batch(
        &mut self,
        request: &CollectionRead,
        authenticated: bool,
    ) -> HostCommand {
        let can_write = authenticated && !self.input_disabled;
        let all_rows = self.flatten_rows(can_write);
        let anchor = request.anchor.clone();
        self.build_restore_from_rows(all_rows, request, anchor.as_deref())
    }

    pub(crate) fn build_restore_from_rows(
        &mut self,
        all_rows: Vec<CollectionRow>,
        request: &CollectionRead,
        anchor: Option<&str>,
    ) -> HostCommand {
        let total = all_rows.len();
        let anchor_idx = anchor
            .filter(|k| !k.is_empty())
            .and_then(|k| all_rows.iter().position(|r| r.key == k))
            .unwrap_or(0);
        let page_cap = 32usize.min(COLLECTION_BATCH_ROWS);
        let start = anchor_idx.saturating_sub(page_cap / 2);
        let slice = Self::cap_batch_rows(all_rows.into_iter().skip(start).take(page_cap).collect());
        let end = start + slice.len();
        let emitted: Vec<(String, WireU64)> =
            slice.iter().map(|r| (r.key.clone(), r.revision)).collect();
        let before = start > 0;
        let after = end < total || !self.is_end;
        let changes = if slice.is_empty() && request.base_revision.0 == 0 {
            Vec::new()
        } else {
            vec![CollectionChange::Reset { rows: slice }]
        };
        let reply = sdk_ui::collection_batch(request, changes, before, after);
        if let HostCommand::CollectionBatch { batch } = &reply {
            self.revision = batch.revision;
            self.emitted_keys = emitted;
            self.local_dirty = false;
        }
        reply
    }

    /// Answers a local-mutation `CollectionReason::Refresh` with incremental `Remove`/`Insert`/`Replace`
    /// changes strictly scoped to the currently emitted sub-window `[win_start..win_end]`,
    /// preserving accurate `before`/`after` edges and an emitted anchor on overflow fallback.
    pub(crate) fn build_local_diff_batch(
        &mut self,
        request: &CollectionRead,
        authenticated: bool,
    ) -> HostCommand {
        let can_write = authenticated && !self.input_disabled;
        let all_rows = self.flatten_rows(can_write);
        self.build_local_diff_from_rows(all_rows, request)
    }

    pub(crate) fn build_local_diff_from_rows(
        &mut self,
        all_rows: Vec<CollectionRow>,
        request: &CollectionRead,
    ) -> HostCommand {
        let total = all_rows.len();
        let first_emitted = self
            .emitted_keys
            .iter()
            .filter(|(k, _)| !k.is_empty())
            .find_map(|(k, _)| all_rows.iter().position(|r| r.key == *k));
        let last_emitted = self
            .emitted_keys
            .iter()
            .rev()
            .filter(|(k, _)| !k.is_empty())
            .find_map(|(k, _)| all_rows.iter().position(|r| r.key == *k));

        let (win_start, win_end) = match (first_emitted, last_emitted) {
            (Some(first_idx), Some(last_idx)) => {
                let start = if !request.before { 0 } else { first_idx };
                // Include any newly expanded sub-replies / more-row belonging to the last emitted thread.
                let mut end = (last_idx + 1).min(total);
                while end < total
                    && matches!(
                        RowKey::parse(&all_rows[end].key),
                        Some(RowKey::SubReply { .. } | RowKey::MoreReplies { .. })
                    )
                {
                    end += 1;
                }
                if end + 1 == total
                    && matches!(RowKey::parse(&all_rows[end].key), Some(RowKey::GuestHint))
                {
                    end = total;
                }
                (start, end.max(start))
            }
            _ => (0, total),
        };

        let window_rows: Vec<CollectionRow> = all_rows[win_start..win_end].to_vec();
        let next_keys: Vec<(String, WireU64)> = window_rows
            .iter()
            .map(|r| (r.key.clone(), r.revision))
            .collect();

        let mut edits = Vec::new();
        let mut total_rows = 0usize;
        let mut total_widgets = 0usize;
        let mut overflow = false;

        for (old_key, _) in &self.emitted_keys {
            if next_keys.iter().all(|(k, _)| k != old_key) {
                edits.push(CollectionChange::Remove {
                    key: old_key.clone(),
                });
                if edits.len() > COLLECTION_BATCH_ROWS {
                    overflow = true;
                    break;
                }
            }
        }
        if !overflow {
            let mut pending_insert: Option<(Option<String>, Vec<CollectionRow>)> = None;
            let flush_insert = |pending: &mut Option<(Option<String>, Vec<CollectionRow>)>,
                                edits: &mut Vec<CollectionChange>| {
                if let Some((after, rows)) = pending.take() {
                    edits.push(CollectionChange::Insert { after, rows });
                }
            };
            for (index, row) in window_rows.into_iter().enumerate() {
                match self.emitted_keys.iter().find(|(k, _)| *k == row.key) {
                    None => {
                        let w = count_widgets(&row.widgets);
                        if total_rows + 1 > COLLECTION_BATCH_ROWS
                            || total_widgets + w > MAX_BATCH_WIDGETS
                        {
                            overflow = true;
                            break;
                        }
                        if let Some((_, batch_rows)) = &mut pending_insert {
                            batch_rows.push(row);
                        } else {
                            if edits.len() >= COLLECTION_BATCH_ROWS {
                                overflow = true;
                                break;
                            }
                            let after = index.checked_sub(1).map(|i| next_keys[i].0.clone());
                            pending_insert = Some((after, vec![row]));
                        }
                        total_rows += 1;
                        total_widgets += w;
                    }
                    Some((_, old_rev)) if *old_rev != row.revision => {
                        flush_insert(&mut pending_insert, &mut edits);
                        let w = count_widgets(&row.widgets);
                        if edits.len() >= COLLECTION_BATCH_ROWS
                            || total_rows + 1 > COLLECTION_BATCH_ROWS
                            || total_widgets + w > MAX_BATCH_WIDGETS
                        {
                            overflow = true;
                            break;
                        }
                        total_rows += 1;
                        total_widgets += w;
                        edits.push(CollectionChange::Replace { row });
                    }
                    _ => {
                        flush_insert(&mut pending_insert, &mut edits);
                    }
                }
            }
            flush_insert(&mut pending_insert, &mut edits);
        }

        if overflow {
            // Preserve the current reading position instead of snapping back to row 0.
            let preserved_anchor = request.anchor.clone().or_else(|| {
                let mid = self.emitted_keys.len() / 2;
                self.emitted_keys
                    .get(mid)
                    .or_else(|| self.emitted_keys.first())
                    .map(|(k, _)| k.clone())
            });
            return self.build_restore_from_rows(all_rows, request, preserved_anchor.as_deref());
        }

        let before = win_start > 0;
        let after = win_end < total || !self.is_end;
        let reply = sdk_ui::collection_batch(request, edits, before, after);
        if let HostCommand::CollectionBatch { batch } = &reply {
            self.revision = batch.revision;
            self.emitted_keys = next_keys;
            self.local_dirty = false;
        }
        reply
    }

    /// Merges a `reply/reply` sub-reply page into the matching root thread.
    pub(crate) fn apply_sub_page(&mut self, root: u64, page: SubReplyPage, req_page: u32) -> bool {
        let Some(thread_idx) = self.threads.iter().position(|t| t.comment.rpid == root) else {
            return false;
        };
        let prev_page = self.threads[thread_idx].sub_page;
        let mut seen: BTreeSet<u64> = self.threads[thread_idx]
            .sub_replies
            .iter()
            .map(|(r, _)| r.rpid)
            .collect();
        let mut added = 0usize;
        for reply in page.replies {
            if seen.insert(reply.rpid) {
                let key = RowKey::SubReply {
                    root,
                    rpid: reply.rpid,
                }
                .encode();
                let rev = if key.is_empty() {
                    1
                } else {
                    self.next_revision_for_key(&key)
                };
                self.threads[thread_idx].sub_replies.push((reply, rev));
                added += 1;
            }
        }
        let fetched_page = page.page.max(req_page);
        {
            let thread = &mut self.threads[thread_idx];
            thread.expanded = true;
            thread.sub_total = page
                .count
                .max(thread.comment.reply_count)
                .max(thread.sub_replies.len() as u64);
            if fetched_page > prev_page {
                thread.sub_page = fetched_page;
                thread.sub_has_more =
                    added > 0 && (thread.sub_replies.len() as u64) < thread.sub_total;
            } else {
                // Defensive against duplicate/stale page delivery: never wipe `sub_has_more`.
                thread.sub_has_more =
                    thread.sub_has_more && (thread.sub_replies.len() as u64) < thread.sub_total;
            }
        }
        self.bump_thread_revision(thread_idx);
        if self.threads[thread_idx].sub_has_more {
            self.bump_more_row_revision(thread_idx);
        }
        self.local_dirty = true;
        true
    }

    /// Collapses an expanded thread locally.
    pub(crate) fn collapse_thread(&mut self, root: u64) -> bool {
        let Some(thread_idx) = self.threads.iter().position(|t| t.comment.rpid == root) else {
            return false;
        };
        if !self.threads[thread_idx].expanded {
            return false;
        }
        self.threads[thread_idx].expanded = false;
        self.bump_thread_revision(thread_idx);
        self.local_dirty = true;
        true
    }

    /// Applies a confirmed like toggle to either a root thread or a sub-reply.
    pub(crate) fn apply_like_confirmed(&mut self, rpid: u64, like: bool) -> bool {
        for i in 0..self.threads.len() {
            if self.threads[i].comment.rpid == rpid {
                let c = &mut self.threads[i].comment;
                if c.liked != like {
                    c.liked = like;
                    c.like = if like {
                        c.like.saturating_add(1)
                    } else {
                        c.like.saturating_sub(1)
                    };
                }
                self.bump_thread_revision(i);
                self.local_dirty = true;
                return true;
            }
            for j in 0..self.threads[i].sub_replies.len() {
                if self.threads[i].sub_replies[j].0.rpid == rpid {
                    let c = &mut self.threads[i].sub_replies[j].0;
                    if c.liked != like {
                        c.liked = like;
                        c.like = if like {
                            c.like.saturating_add(1)
                        } else {
                            c.like.saturating_sub(1)
                        };
                    }
                    self.bump_sub_revision(i, j);
                    self.local_dirty = true;
                    return true;
                }
            }
        }
        false
    }

    /// Inserts a newly confirmed comment (top-level or sub-reply) into the local model.
    pub(crate) fn apply_add_confirmed(
        &mut self,
        rpid: u64,
        author: String,
        mid: u64,
        message: String,
        target: Option<&ReplyTarget>,
    ) -> bool {
        if rpid == 0 {
            return false;
        }
        let comment = Comment {
            rpid,
            root: target.map_or(0, |t| t.root),
            parent: target.map_or(0, |t| t.parent),
            mid,
            author: if author.is_empty() {
                "我".into()
            } else {
                author
            },
            level: 0,
            time_desc: "刚刚".into(),
            like: 0,
            liked: false,
            reply_count: 0,
            reply_entry_text: None,
            message,
            members: Vec::new(),
            pictures: Vec::new(),
            pinned: false,
            up_liked: false,
            up_replied: false,
        };
        if let Some(target) = target {
            let Some(thread_idx) = self
                .threads
                .iter()
                .position(|t| t.comment.rpid == target.root)
            else {
                return false;
            };
            if self.threads[thread_idx]
                .sub_replies
                .iter()
                .all(|(r, _)| r.rpid != rpid)
            {
                let key = RowKey::SubReply {
                    root: target.root,
                    rpid,
                }
                .encode();
                let rev = if key.is_empty() {
                    1
                } else {
                    self.next_revision_for_key(&key)
                };
                self.threads[thread_idx].sub_replies.push((comment, rev));
                let thread = &mut self.threads[thread_idx];
                thread.expanded = true;
                thread.comment.reply_count = thread.comment.reply_count.saturating_add(1);
                thread.sub_total = thread
                    .sub_total
                    .saturating_add(1)
                    .max(thread.sub_replies.len() as u64);
                thread.sub_has_more =
                    thread.sub_has_more || (thread.sub_replies.len() as u64) < thread.sub_total;
                let has_more = thread.sub_has_more;
                self.bump_thread_revision(thread_idx);
                if has_more {
                    self.bump_more_row_revision(thread_idx);
                }
            }
        } else if self.threads.iter().all(|t| t.comment.rpid != rpid) {
            let key = RowKey::Comment { rpid }.encode();
            let rev = if key.is_empty() {
                1
            } else {
                self.next_revision_for_key(&key)
            };
            let insert_at = self.threads.iter().take_while(|t| t.comment.pinned).count();
            self.threads.insert(
                insert_at,
                ThreadEntry {
                    comment,
                    revision: rev,
                    expanded: false,
                    sub_replies: Vec::new(),
                    sub_page: 0,
                    sub_total: 0,
                    sub_has_more: false,
                    more_row_revision: 1,
                },
            );
        }
        if let Some(count) = &mut self.all_count {
            *count = count.saturating_add(1);
        }
        self.local_dirty = true;
        true
    }
}

impl WindowState {
    fn drain_content_abort_commands(flow: &HttpFlow, reason: &str) -> Option<HostCommand> {
        match flow {
            HttpFlow::CommentMain { request, .. } => Some(HostCommand::CollectionError {
                mount_id: request.mount_id,
                request_id: request.request_id,
                retryable: true,
            }),
            HttpFlow::CommentSub { invocation_id, .. } => Some(HostCommand::ContentResult {
                invocation_id: *invocation_id,
                outcome: ContentOutcome::Rejected,
                message: Some(reason.to_owned()),
            }),
            HttpFlow::CommentAdd { invocation_id, .. }
            | HttpFlow::CommentLike { invocation_id, .. } => Some(HostCommand::ContentResult {
                invocation_id: *invocation_id,
                outcome: ContentOutcome::Unknown,
                message: Some(reason.to_owned()),
            }),
            _ => None,
        }
    }

    /// Cancels all in-flight content HTTP jobs (closing their handles via `job.cancel(host)`),
    /// resolves any aborted writes/reads cleanly, and resets `self.content` for media close/change.
    pub(crate) fn clear_content_state(&mut self, host: &mut impl Host) -> Vec<HostCommand> {
        let mut cmds = Vec::new();
        let ids: Vec<Id> = self
            .http_jobs
            .iter()
            .filter_map(|(op, job)| job.flow.is_content_flow().then_some(*op))
            .collect();
        for op in ids {
            if let Some(job) = self.http_jobs.remove(&op) {
                if let Some(cmd) =
                    Self::drain_content_abort_commands(&job.flow, "播放媒体已切换，请确认操作结果")
                {
                    cmds.push(cmd);
                }
                job.cancel(host);
            }
        }
        if let Some(pending) = self.content.pending_wbi_read.take() {
            cmds.push(HostCommand::CollectionError {
                mount_id: pending.request.mount_id,
                request_id: pending.request.request_id,
                retryable: true,
            });
        }
        self.content = WindowContentState::default();
        cmds
    }

    /// Called BEFORE `on_context_changed` drops `self.http_jobs` (host already revoked
    /// `context_cancel`, so we MUST NOT call `host.close`). Resolves aborted writes with `Unknown`.
    pub(crate) fn content_abort_on_context_change(
        &mut self,
        media_changed: bool,
    ) -> Vec<HostCommand> {
        let mut cmds = Vec::new();
        for job in self.http_jobs.values() {
            if let Some(cmd) =
                Self::drain_content_abort_commands(&job.flow, "窗口上下文已切换，请确认操作结果")
            {
                cmds.push(cmd);
            }
        }
        if let Some(pending) = self.content.pending_wbi_read.take() {
            cmds.push(HostCommand::CollectionError {
                mount_id: pending.request.mount_id,
                request_id: pending.request.request_id,
                retryable: true,
            });
        }
        if media_changed {
            self.content = WindowContentState::default();
        } else {
            self.content.intro_loading = false;
            self.content.comments.reset_for_reload();
        }
        cmds
    }

    /// Called BEFORE `clear_scoped(host)` on login/logout/account reset so in-flight writes
    /// receive `ContentResult(Unknown)` and in-flight comment reads close cleanly.
    /// Keeps `subject`/`intro` for the currently playing media and triggers a mount refresh.
    pub(crate) fn abort_content_jobs_for_account_change(
        &mut self,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        let mut cmds = Vec::new();
        let ids: Vec<Id> = self
            .http_jobs
            .iter()
            .filter_map(|(op, job)| job.flow.is_content_flow().then_some(*op))
            .collect();
        for op in ids {
            if let Some(job) = self.http_jobs.remove(&op) {
                if let Some(cmd) =
                    Self::drain_content_abort_commands(&job.flow, "账号状态已变更，请重试")
                {
                    cmds.push(cmd);
                }
                job.cancel(host);
            }
        }
        if let Some(pending) = self.content.pending_wbi_read.take() {
            cmds.push(HostCommand::CollectionError {
                mount_id: pending.request.mount_id,
                request_id: pending.request.request_id,
                retryable: true,
            });
        }
        self.content.intro_loading = false;
        self.content.reply_target = None;
        if let Some(mount_id) = self.content.comments.mount_id {
            // Bump revisions and clear `local_dirty` so the host `Refresh` re-fetches from server
            // with the new auth state and strictly newer row revisions.
            self.content.comments.bump_all_revisions();
            self.content.comments.local_dirty = false;
            cmds.push(HostCommand::CollectionChanged { mount_id });
        }
        cmds
    }

    /// Cancels in-flight comment read jobs (`CommentMain` / `CommentSub`) when the list unmounts.
    fn cancel_comment_read_jobs(&mut self, host: &mut impl Host, reason: &str) -> Vec<HostCommand> {
        let mut cmds = Vec::new();
        let ids: Vec<Id> = self
            .http_jobs
            .iter()
            .filter_map(|(op, job)| {
                matches!(
                    job.flow,
                    HttpFlow::CommentMain { .. } | HttpFlow::CommentSub { .. }
                )
                .then_some(*op)
            })
            .collect();
        for op in ids {
            if let Some(job) = self.http_jobs.remove(&op) {
                match &job.flow {
                    HttpFlow::CommentMain { request, .. } => {
                        cmds.push(HostCommand::CollectionError {
                            mount_id: request.mount_id,
                            request_id: request.request_id,
                            retryable: false,
                        });
                    }
                    HttpFlow::CommentSub { invocation_id, .. } => {
                        cmds.push(HostCommand::ContentResult {
                            invocation_id: *invocation_id,
                            outcome: ContentOutcome::Rejected,
                            message: Some(reason.to_owned()),
                        });
                    }
                    _ => {}
                }
                job.cancel(host);
            }
        }
        if let Some(pending) = self.content.pending_wbi_read.take() {
            cmds.push(HostCommand::CollectionError {
                mount_id: pending.request.mount_id,
                request_id: pending.request.request_id,
                retryable: false,
            });
        }
        cmds
    }

    fn cancel_comment_main_jobs(&mut self, host: &mut impl Host) {
        let ids: Vec<Id> = self
            .http_jobs
            .iter()
            .filter_map(|(op, job)| matches!(job.flow, HttpFlow::CommentMain { .. }).then_some(*op))
            .collect();
        for op in ids {
            if let Some(job) = self.http_jobs.remove(&op) {
                job.cancel(host);
            }
        }
    }
}

impl BilibiliPlugin {
    /// Extracts a PGC episode's `aid` from `season_cache` when `NowPlaying`/`CidRecord` omitted it.
    fn lookup_pgc_ep_aid(&self, ep_id: u64) -> Option<u64> {
        let json = self.lookup_season_by_ep(ep_id)?;
        let root = json.get("result").or_else(|| json.get("data"))?;
        let find_aid = |eps: &[Value]| -> Option<u64> {
            eps.iter().find_map(|e| {
                let id = e
                    .get("ep_id")
                    .or_else(|| e.get("id"))
                    .and_then(Value::as_u64)?;
                (id == ep_id)
                    .then(|| e.get("aid").and_then(Value::as_u64))
                    .flatten()
                    .filter(|&a| a > 0)
            })
        };
        if let Some(eps) = root.get("episodes").and_then(Value::as_array)
            && let Some(aid) = find_aid(eps)
        {
            return Some(aid);
        }
        root.get("section")
            .and_then(Value::as_array)
            .and_then(|secs| {
                secs.iter().find_map(|s| {
                    s.get("episodes")
                        .and_then(Value::as_array)
                        .and_then(|eps| find_aid(eps))
                })
            })
    }

    /// Derives `CommentSubject`, `IntroSource`, and synchronous cached `VideoIntro` on `MediaOpened`.
    /// Does NOT issue eager HTTP requests (avoiding wasted `ControlHttp` slots when the sidebar
    /// panel is closed); lazy `view/detail` or uncached season fetches run on `CollectionRead` or
    /// `Command("intro")`.
    pub(crate) fn init_content_on_media_opened(
        &self,
        state: &mut WindowState,
        uri: Option<&str>,
        cid_record: Option<&CidRecord>,
        resolved: Option<&(String, u64, u64)>,
        live: bool,
        snapshot_title: Option<&str>,
    ) {
        state.content = WindowContentState::default();
        if live {
            return;
        }
        let np = state.now_playing.as_ref().filter(|np| !np.is_live);
        let parsed_target = uri
            .and_then(wbi::parse_plugin_uri)
            .and_then(|(_, entry)| wbi::parse_target(&entry));

        let is_cheese = np.is_some_and(|n| n.is_cheese)
            || cid_record.is_some_and(|r| r.is_cheese)
            || matches!(
                parsed_target,
                Some(wbi::BiliTarget::CheeseEpisode(_) | wbi::BiliTarget::CheeseSeason(_))
            );
        let is_pgc = !is_cheese
            && (np.is_some_and(|n| n.is_pgc)
                || cid_record.is_some_and(|r| r.ep_id.is_some())
                || matches!(
                    parsed_target,
                    Some(wbi::BiliTarget::Episode(_) | wbi::BiliTarget::Season(_))
                ));

        let ep_id = np
            .and_then(|n| n.ep_id)
            .or_else(|| cid_record.and_then(|r| r.ep_id))
            .or(match parsed_target {
                Some(wbi::BiliTarget::Episode(e) | wbi::BiliTarget::CheeseEpisode(e)) => Some(e),
                _ => None,
            })
            .filter(|&e| e > 0);
        let season_id = np
            .and_then(|n| n.season_id)
            .or_else(|| cid_record.and_then(|r| r.season_id))
            .or(match parsed_target {
                Some(wbi::BiliTarget::Season(s) | wbi::BiliTarget::CheeseSeason(s)) => Some(s),
                _ => None,
            })
            .filter(|&s| s > 0);

        let bvid = cid_record
            .map(|r| r.bvid.clone())
            .filter(|b| !b.is_empty())
            .or_else(|| {
                resolved
                    .map(|(b, _, _)| b.clone())
                    .filter(|b| !b.is_empty())
            })
            .or_else(|| np.map(|n| n.key.clone()).filter(|k| wbi::valid_bvid_str(k)))
            .or_else(|| match &parsed_target {
                Some(wbi::BiliTarget::Bvid { bvid, .. }) => Some(bvid.clone()),
                _ => None,
            })
            .unwrap_or_default();

        let mut aid = np
            .map(|n| n.aid)
            .filter(|&a| a > 0)
            .or_else(|| cid_record.map(|r| r.aid).filter(|&a| a > 0))
            .or_else(|| resolved.map(|(_, a, _)| *a).filter(|&a| a > 0))
            .or(match parsed_target {
                Some(wbi::BiliTarget::Aid { aid, .. }) if aid > 0 => Some(aid),
                _ => None,
            })
            .unwrap_or(0);
        if aid == 0
            && is_pgc
            && let Some(ep) = ep_id
        {
            aid = self.lookup_pgc_ep_aid(ep).unwrap_or(0);
        }
        if aid == 0
            && !bvid.is_empty()
            && let Some(view) = self.lookup_view_json(&bvid)
        {
            aid = view
                .pointer("/data/aid")
                .or_else(|| view.pointer("/data/View/aid"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
        }

        let subject = if is_cheese {
            // Cheese comments MUST use type=33 and oid=ep_id (never aid).
            ep_id.map(CommentSubject::cheese_episode)
        } else if is_pgc {
            (aid > 0).then(|| CommentSubject::pgc_episode(aid))
        } else {
            (aid > 0).then(|| CommentSubject::ugc(aid))
        };

        if subject.is_none() && bvid.is_empty() && ep_id.is_none() && season_id.is_none() {
            return;
        }

        state.content.subject = subject;
        state.content.intro_source = Some(IntroSource {
            bvid: bvid.clone(),
            aid,
            ep_id,
            season_id,
            is_pgc,
            is_cheese,
        });

        // Synchronous intro hydration from existing caches (zero HTTP).
        if is_cheese {
            let cached = season_id
                .and_then(|s| self.lookup_cheese_by_season(s))
                .or_else(|| ep_id.and_then(|e| self.lookup_cheese_by_ep(e)));
            if let Some(json) = cached
                && let Ok(intro) = content::intro_from_cheese_season(&json, ep_id)
            {
                state.content.intro = Some(intro);
                state.content.intro_loaded = true;
            }
        } else if is_pgc {
            let cached = season_id
                .and_then(|s| self.lookup_season_by_id(s))
                .or_else(|| ep_id.and_then(|e| self.lookup_season_by_ep(e)));
            if let Some(json) = cached
                && let Ok(intro) = content::intro_from_pgc_season(&json, ep_id)
            {
                state.content.intro = Some(intro);
                state.content.intro_loaded = true;
            }
        } else if !bvid.is_empty()
            && let Some(view) = self.lookup_view_json(&bvid)
            && let Ok(intro) = content::parse_view_detail(&view)
        {
            // Hydrate immediately from `/x/web-interface/view`, but leave `intro_loaded = false`
            // so `view/detail` still enriches `Tags[]` / full detail lazily when viewed.
            state.content.intro = Some(intro);
        }

        // Lightweight title/owner fallback until authoritative intro arrives.
        if state.content.intro.is_none() {
            let title = np
                .map(|n| {
                    if n.series_title.is_empty() {
                        n.title.clone()
                    } else if n.title.is_empty() || n.title == n.series_title {
                        n.series_title.clone()
                    } else {
                        format!("{} · {}", n.series_title, n.title)
                    }
                })
                .filter(|t| !t.is_empty())
                .or_else(|| snapshot_title.map(str::to_owned).filter(|t| !t.is_empty()))
                .unwrap_or_default();
            if !title.is_empty() {
                let owner = np.filter(|n| !n.owner.is_empty()).map(|n| IntroPerson {
                    mid: n.up_mid.unwrap_or(0),
                    name: n.owner.clone(),
                    role: String::new(),
                });
                state.content.intro = Some(VideoIntro {
                    title,
                    owner,
                    ..Default::default()
                });
            }
        }
    }

    /// Starts a lazy intro HTTP fetch if the authoritative intro is not loaded or in flight.
    pub(crate) fn maybe_start_intro_fetch(
        &self,
        state: &mut WindowState,
        host: &mut impl Host,
    ) -> bool {
        if state.content.intro_loaded || state.content.intro_loading {
            return false;
        }
        let Some(src) = state.content.intro_source.clone() else {
            return false;
        };
        let (url, flow) = if src.is_cheese {
            let Some(url) = src
                .ep_id
                .map(cheese::cheese_season_v2_url_by_ep)
                .or_else(|| src.season_id.map(cheese::cheese_season_v2_url_by_season))
            else {
                return false;
            };
            (
                url,
                HttpFlow::IntroCheeseSeason {
                    subject: state.content.subject,
                    ep_id: src.ep_id,
                    season_id: src.season_id,
                },
            )
        } else if src.is_pgc {
            let Some(url) = src
                .ep_id
                .map(|ep| format!("https://api.bilibili.com/pgc/view/web/season?ep_id={ep}"))
                .or_else(|| {
                    src.season_id.map(|ss| {
                        format!("https://api.bilibili.com/pgc/view/web/season?season_id={ss}")
                    })
                })
            else {
                return false;
            };
            (
                url,
                HttpFlow::IntroPgcSeason {
                    subject: state.content.subject,
                    ep_id: src.ep_id,
                    season_id: src.season_id,
                },
            )
        } else {
            if src.bvid.is_empty() {
                return false;
            }
            (
                content::view_detail_url(&src.bvid),
                HttpFlow::IntroDetail {
                    subject: state.content.subject,
                    bvid: src.bvid,
                },
            )
        };
        if self
            .start_http(state, "GET", url, true, None, flow, host)
            .is_ok()
        {
            state.content.intro_loading = true;
            state.content.intro_error = None;
            true
        } else {
            false
        }
    }

    /// Handles `HostEvent::CollectionRead`.
    pub(crate) fn handle_collection_read(
        &mut self,
        state: &mut WindowState,
        request: CollectionRead,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let Some(subject) = state.content.subject else {
            return vec![HostCommand::CollectionError {
                mount_id: request.mount_id,
                request_id: request.request_id,
                retryable: false,
            }];
        };
        let expected_key = effective_data_key(&subject, state.content.sort);
        if state.content.page != SidebarPage::Comments
            || request.id != content::COMMENTS_WIDGET_ID
            || request.data_key != expected_key
        {
            return vec![HostCommand::CollectionError {
                mount_id: request.mount_id,
                request_id: request.request_id,
                retryable: false,
            }];
        }

        // `Before` serves cached rows preceding `request.anchor` (e.g. after `Restore` or eviction),
        // or returns an empty batch with `before = false` once at the start.
        if request.reason == CollectionReason::Before {
            return vec![
                state
                    .content
                    .comments
                    .build_before_batch(&request, self.session.is_authenticated()),
            ];
        }

        // Local-mutation Refresh: answer immediately with incremental Insert/Replace/Remove diff.
        if request.reason == CollectionReason::Refresh
            && state.content.comments.local_dirty
            && state.content.comments.loaded
            && state.content.comments.mount_id == Some(request.mount_id)
            && state.content.comments.revision == request.base_revision
        {
            let batch = state
                .content
                .comments
                .build_local_diff_batch(&request, self.session.is_authenticated());
            return vec![batch];
        }

        // Restore with cached threads: rebuild bounded window around `request.anchor` immediately.
        if request.reason == CollectionReason::Restore
            && state.content.comments.loaded
            && state.content.comments.mount_id == Some(request.mount_id)
            && !state.content.comments.threads.is_empty()
        {
            let batch = state
                .content
                .comments
                .build_restore_batch(&request, self.session.is_authenticated());
            return vec![batch];
        }

        // `After`: serve any cached suffix rows first (e.g. after a `Restore` sub-window);
        // otherwise confirm `after = false` when already at the end, or fetch the next page.
        if request.reason == CollectionReason::After {
            if let Some(batch) = state
                .content
                .comments
                .try_build_cached_after_batch(&request, self.session.is_authenticated())
            {
                return vec![batch];
            }
            if state.content.comments.is_end || state.content.comments.next_offset.is_none() {
                let reply = sdk_ui::collection_batch(&request, Vec::new(), request.before, false);
                if let HostCommand::CollectionBatch { batch } = &reply {
                    state.content.comments.revision = batch.revision;
                }
                return vec![reply];
            }
        }

        // The panel is visible (host only calls `CollectionRead` for visible native views):
        // start comment fetch first (priority over intro under backpressure), then lazy intro.
        let cmds = self.begin_comment_read(state, request, false, host, now_secs);
        self.maybe_start_intro_fetch(state, host);
        cmds
    }

    pub(crate) fn begin_comment_read(
        &mut self,
        state: &mut WindowState,
        request: CollectionRead,
        retried_wbi: bool,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let Some(subject) = state.content.subject else {
            return vec![HostCommand::CollectionError {
                mount_id: request.mount_id,
                request_id: request.request_id,
                retryable: false,
            }];
        };
        if now_secs == 0 {
            return vec![
                HostCommand::Log {
                    level: LogLevel::Error,
                    message:
                        "bilibili: system wall clock unavailable (now_ms == 0); refusing to WBI-sign comment request"
                            .into(),
                },
                HostCommand::CollectionError {
                    mount_id: request.mount_id,
                    request_id: request.request_id,
                    retryable: false,
                },
            ];
        }
        let Some(mixin) = self.wbi.mixin() else {
            if retried_wbi {
                return vec![HostCommand::CollectionError {
                    mount_id: request.mount_id,
                    request_id: request.request_id,
                    retryable: true,
                }];
            }
            if self.ensure_nav_in_flight(state, host).is_err() {
                return vec![HostCommand::CollectionError {
                    mount_id: request.mount_id,
                    request_id: request.request_id,
                    retryable: true,
                }];
            }
            let mut cmds = Vec::new();
            if let Some(prev) = state.content.pending_wbi_read.replace(PendingWbiComment {
                request,
                retried_wbi,
            }) {
                cmds.push(HostCommand::CollectionError {
                    mount_id: prev.request.mount_id,
                    request_id: prev.request.request_id,
                    retryable: true,
                });
            }
            return cmds;
        };

        let offset = if request.reason == CollectionReason::After {
            state.content.comments.next_offset.as_deref()
        } else {
            None
        };
        let params = content::main_feed_params(&subject, state.content.sort, offset);
        let signed = wbi::sign_wbi_query(&params, &mixin, now_secs);
        let url = content::main_feed_url(&signed);

        // One comment main-feed read in flight at a time.
        state.cancel_comment_main_jobs(host);
        let mut cmds = Vec::new();
        if let Some(prev) = state.content.pending_wbi_read.take() {
            cmds.push(HostCommand::CollectionError {
                mount_id: prev.request.mount_id,
                request_id: prev.request.request_id,
                retryable: false,
            });
        }
        let flow = HttpFlow::CommentMain {
            request: Box::new(request.clone()),
            subject,
            sort: state.content.sort,
            retried_wbi,
            used_mixin: Some(mixin),
            account_epoch: self.account_epoch,
        };
        if self
            .start_http(state, "GET", url, true, None, flow, host)
            .is_err()
        {
            cmds.push(HostCommand::CollectionError {
                mount_id: request.mount_id,
                request_id: request.request_id,
                retryable: true,
            });
        }
        cmds
    }

    /// Replays a WBI-queued `CollectionRead` once `HttpFlow::Nav` succeeds.
    pub(crate) fn replay_pending_wbi_comment(
        &mut self,
        state: &mut WindowState,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        let Some(pending) = state.content.pending_wbi_read.take() else {
            return Vec::new();
        };
        if self.wbi.mixin().is_some() {
            self.begin_comment_read(state, pending.request, pending.retried_wbi, host, now_secs)
        } else {
            vec![HostCommand::CollectionError {
                mount_id: pending.request.mount_id,
                request_id: pending.request.request_id,
                retryable: true,
            }]
        }
    }

    pub(crate) fn switch_sidebar_page(
        &self,
        state: &mut WindowState,
        page: SidebarPage,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if state.content.subject.is_none() || page == state.content.page {
            return Vec::new();
        }
        let mut cmds = Vec::new();
        if state.content.page == SidebarPage::Comments {
            // Returning creates a new host mount. Retire reads tied to the old one,
            // but keep the reply target, draft key, sort order and pending writes.
            cmds = state.cancel_comment_read_jobs(host, "已离开评论区");
            state.content.comments.reset_for_reload();
        }
        state.content.page = page;
        if page == SidebarPage::Intro {
            self.maybe_start_intro_fetch(state, host);
        }
        cmds.extend(self.sync_ui(state));
        cmds
    }

    /// Switches comment sort (`热门` / `最新`), resetting the comment model so the new `data_key`
    /// triggers a fresh host mount and `CollectionRead(Initial)`.
    pub(crate) fn handle_sort_switch(
        &self,
        state: &mut WindowState,
        sort: CommentSort,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if state.content.sort == sort {
            return Vec::new();
        }
        let mut cmds = state.cancel_comment_read_jobs(host, "评论排序已切换");
        state.content.sort = sort;
        state.content.comments.reset_for_reload();
        cmds.extend(self.sync_ui(state));
        cmds
    }

    /// Opens the full 简介 `PluginModal` (`Command { id: "intro" }`).
    pub(crate) fn handle_intro_command(
        &self,
        state: &mut WindowState,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        if state.content.subject.is_none()
            && state.content.intro_source.is_none()
            && state.content.intro.is_none()
            && state.now_playing.is_none()
        {
            return vec![ui::toast("当前未在播放哔哩哔哩视频")];
        }
        state.content.intro_modal_open = true;
        if !state.content.intro_loaded && !state.content.intro_loading {
            self.maybe_start_intro_fetch(state, host);
        }
        vec![HostCommand::OpenModal {
            modal: Box::new(ui::build_intro_modal(state)),
        }]
    }

    /// Handles `HostEvent::ContentAction` (row like/reply/expand/collapse/more + editor submit).
    /// Every invocation is guaranteed to receive a `HostCommand::ContentResult`.
    pub(crate) fn handle_content_action(
        &mut self,
        state: &mut WindowState,
        action: ContentAction,
        host: &mut impl Host,
    ) -> Vec<HostCommand> {
        let reject = |msg: &str| {
            vec![sdk_ui::content_result(
                &action,
                ContentOutcome::Rejected,
                Some(ui::sanitize_single_line(msg, 512)),
            )]
        };

        let Some(subject) = state.content.subject else {
            return reject("当前未在播放支持评论的哔哩哔哩视频");
        };

        match &action.target {
            ContentTarget::Row { mount_id, key, .. } => {
                if state.content.comments.mount_id != Some(*mount_id) {
                    return reject("评论列表已刷新，请重试");
                }
                let Some(row_key) = RowKey::parse(key) else {
                    return reject("评论条目已失效，请刷新后重试");
                };
                match (row_key, action.action_id.as_str()) {
                    (RowKey::Comment { rpid } | RowKey::SubReply { rpid, .. }, actions::LIKE) => {
                        if !self.session.is_authenticated() {
                            return reject("请先登录哔哩哔哩账号");
                        }
                        if self.session.bili_jct.is_empty() {
                            return reject("当前登录缺少 bili_jct (CSRF)，请扫码重新登录");
                        }
                        let Some(current_liked) =
                            state.content.comments.threads.iter().find_map(|t| {
                                if t.comment.rpid == rpid {
                                    Some(t.comment.liked)
                                } else {
                                    t.sub_replies
                                        .iter()
                                        .find_map(|(r, _)| (r.rpid == rpid).then_some(r.liked))
                                }
                            })
                        else {
                            return reject("未找到该评论，请刷新后重试");
                        };
                        let next_like = !current_liked;
                        let form = content::like_reply_form(
                            &subject,
                            rpid,
                            next_like,
                            &self.session.bili_jct,
                        );
                        let flow = HttpFlow::CommentLike {
                            invocation_id: action.invocation_id,
                            subject,
                            mount_id: *mount_id,
                            rpid,
                            like: next_like,
                            account_epoch: self.account_epoch,
                        };
                        match self.start_http_post(
                            state,
                            content::REPLY_ACTION_URL.into(),
                            &form,
                            flow,
                            host,
                        ) {
                            Ok(()) => Vec::new(),
                            Err(e) => {
                                reject(&format!("点赞请求暂时无法发送：{}", error_message(e)))
                            }
                        }
                    }
                    (RowKey::Comment { rpid }, actions::REPLY) => {
                        if !self.session.is_authenticated() {
                            return reject("请先登录哔哩哔哩账号");
                        }
                        let Some(author) = state
                            .content
                            .comments
                            .threads
                            .iter()
                            .find(|t| t.comment.rpid == rpid)
                            .map(|t| t.comment.author.clone())
                        else {
                            return reject("未找到该评论，请刷新后重试");
                        };
                        state.content.reply_target = Some(ReplyTarget {
                            root: rpid,
                            parent: rpid,
                            name: author,
                        });
                        let mut cmds = vec![sdk_ui::content_result(
                            &action,
                            ContentOutcome::Confirmed,
                            None,
                        )];
                        cmds.extend(self.sync_ui(state));
                        cmds
                    }
                    (RowKey::SubReply { root, rpid }, actions::REPLY) => {
                        if !self.session.is_authenticated() {
                            return reject("请先登录哔哩哔哩账号");
                        }
                        let Some(author) = state
                            .content
                            .comments
                            .threads
                            .iter()
                            .find(|t| t.comment.rpid == root)
                            .and_then(|t| {
                                t.sub_replies
                                    .iter()
                                    .find(|(r, _)| r.rpid == rpid)
                                    .map(|(r, _)| r.author.clone())
                            })
                        else {
                            return reject("未找到该回复，请刷新后重试");
                        };
                        state.content.reply_target = Some(ReplyTarget {
                            root,
                            parent: rpid,
                            name: author,
                        });
                        let mut cmds = vec![sdk_ui::content_result(
                            &action,
                            ContentOutcome::Confirmed,
                            None,
                        )];
                        cmds.extend(self.sync_ui(state));
                        cmds
                    }
                    (RowKey::Comment { rpid }, actions::EXPAND) => {
                        let Some(thread_idx) = state
                            .content
                            .comments
                            .threads
                            .iter()
                            .position(|t| t.comment.rpid == rpid)
                        else {
                            return reject("未找到该评论，请刷新后重试");
                        };
                        if state.content.comments.threads[thread_idx].expanded {
                            return vec![sdk_ui::content_result(
                                &action,
                                ContentOutcome::Confirmed,
                                None,
                            )];
                        }
                        // Re-expanding a previously fetched thread needs no network roundtrip.
                        if state.content.comments.threads[thread_idx].sub_page > 0 {
                            state.content.comments.threads[thread_idx].expanded = true;
                            state.content.comments.bump_thread_revision(thread_idx);
                            state.content.comments.local_dirty = true;
                            return vec![
                                sdk_ui::content_result(&action, ContentOutcome::Confirmed, None),
                                HostCommand::CollectionChanged {
                                    mount_id: *mount_id,
                                },
                            ];
                        }
                        if state.http_jobs.values().any(|j| {
                            matches!(
                                j.flow,
                                HttpFlow::CommentSub { root, page: 1, .. } if root == rpid
                            )
                        }) {
                            return reject("正在加载回复，请稍候");
                        }
                        let url = content::sub_replies_url(&subject, rpid, 1);
                        let flow = HttpFlow::CommentSub {
                            invocation_id: action.invocation_id,
                            subject,
                            mount_id: *mount_id,
                            root: rpid,
                            page: 1,
                        };
                        match self.start_http(state, "GET", url, true, None, flow, host) {
                            Ok(()) => Vec::new(),
                            Err(e) => reject(&format!("加载楼中楼失败：{}", error_message(e))),
                        }
                    }
                    (RowKey::Comment { rpid }, actions::COLLAPSE) => {
                        if state.content.comments.collapse_thread(rpid) {
                            vec![
                                sdk_ui::content_result(&action, ContentOutcome::Confirmed, None),
                                HostCommand::CollectionChanged {
                                    mount_id: *mount_id,
                                },
                            ]
                        } else {
                            vec![sdk_ui::content_result(
                                &action,
                                ContentOutcome::Confirmed,
                                None,
                            )]
                        }
                    }
                    (RowKey::MoreReplies { root, next_page }, actions::MORE) => {
                        if state.http_jobs.values().any(|j| {
                            matches!(
                                j.flow,
                                HttpFlow::CommentSub {
                                    root: r,
                                    page: p,
                                    ..
                                } if r == root && p == next_page
                            )
                        }) {
                            return reject("正在加载更多回复，请稍候");
                        }
                        let url = content::sub_replies_url(&subject, root, next_page);
                        let flow = HttpFlow::CommentSub {
                            invocation_id: action.invocation_id,
                            subject,
                            mount_id: *mount_id,
                            root,
                            page: next_page,
                        };
                        match self.start_http(state, "GET", url, true, None, flow, host) {
                            Ok(()) => Vec::new(),
                            Err(e) => reject(&format!("加载更多回复失败：{}", error_message(e))),
                        }
                    }
                    _ => reject("暂不支持该评论操作"),
                }
            }
            ContentTarget::Editor {
                id,
                draft_key,
                modal_id: None,
            } if id == content::EDITOR_WIDGET_ID && action.action_id == actions::SUBMIT => {
                if !self.session.is_authenticated() {
                    return reject("请先登录哔哩哔哩账号");
                }
                if self.session.bili_jct.is_empty() {
                    return reject("当前登录缺少 bili_jct (CSRF)，请扫码重新登录");
                }
                if state.content.comments.input_disabled {
                    return reject("当前评论区暂不可发表评论");
                }
                let expected_draft = effective_draft_key(state, &subject);
                if draft_key != &expected_draft {
                    return reject("回复目标或播放内容已变更，请重新提交");
                }
                let Some(input) = action.input.as_ref() else {
                    return reject("请输入评论内容");
                };
                if !input.attachments.is_empty() {
                    return reject("评论暂不支持附件上传");
                }
                let clean = match content::validate_comment_text(&input.text) {
                    Ok(text) => text,
                    Err(msg) => return reject(msg),
                };
                let target = state.content.reply_target.clone();
                let form = content::add_reply_form(
                    &subject,
                    &clean,
                    target.as_ref(),
                    &self.session.bili_jct,
                );
                let flow = HttpFlow::CommentAdd {
                    invocation_id: action.invocation_id,
                    subject,
                    mount_id: state.content.comments.mount_id,
                    target,
                    message: clean,
                    account_epoch: self.account_epoch,
                };
                match self.start_http_post(state, content::REPLY_ADD_URL.into(), &form, flow, host)
                {
                    Ok(()) => Vec::new(),
                    Err(e) => reject(&format!("发送评论失败：{}", error_message(e))),
                }
            }
            _ => reject("暂不支持该内容操作"),
        }
    }

    /// Completes any content/intro/comment JSON HTTP flow.
    pub(crate) fn finish_content_json_flow(
        &mut self,
        state: &mut WindowState,
        flow: HttpFlow,
        status: u16,
        json: &Value,
        host: &mut impl Host,
        now_secs: u64,
    ) -> Vec<HostCommand> {
        match flow {
            HttpFlow::IntroDetail { subject, bvid } => {
                let matches = state
                    .content
                    .intro_source
                    .as_ref()
                    .is_some_and(|s| s.bvid == bvid)
                    && state.content.subject == subject;
                if !matches {
                    return Vec::new();
                }
                state.content.intro_loading = false;
                // If `subject` wasn't known yet (e.g. URI had bvid only), extract `aid` from View.
                if state.content.subject.is_none()
                    && let Some(aid) = json
                        .pointer("/data/View/aid")
                        .or_else(|| json.pointer("/data/aid"))
                        .and_then(Value::as_u64)
                        .filter(|&a| a > 0)
                {
                    state.content.subject = Some(CommentSubject::ugc(aid));
                    if let Some(src) = &mut state.content.intro_source {
                        src.aid = aid;
                    }
                }
                match content::parse_view_detail(json) {
                    Ok(intro) => {
                        state.content.intro = Some(intro);
                        state.content.intro_loaded = true;
                        state.content.intro_error = None;
                    }
                    Err(err) => {
                        state.content.intro_error = Some(err);
                    }
                }
                let mut cmds = self.sync_ui(state);
                if state.content.intro_modal_open {
                    cmds.push(HostCommand::OpenModal {
                        modal: Box::new(ui::build_intro_modal(state)),
                    });
                }
                cmds
            }
            HttpFlow::IntroPgcSeason {
                subject,
                ep_id,
                season_id,
            } => {
                self.cache_season_json(json.clone());
                let matches =
                    state.content.subject == subject
                        && state.content.intro_source.as_ref().is_some_and(|s| {
                            s.is_pgc && s.ep_id == ep_id && s.season_id == season_id
                        });
                if !matches {
                    return Vec::new();
                }
                state.content.intro_loading = false;
                if state.content.subject.is_none()
                    && let Some(ep) = ep_id
                    && let Some(aid) = self.lookup_pgc_ep_aid(ep)
                {
                    state.content.subject = Some(CommentSubject::pgc_episode(aid));
                    if let Some(src) = &mut state.content.intro_source {
                        src.aid = aid;
                    }
                }
                match content::intro_from_pgc_season(json, ep_id) {
                    Ok(intro) => {
                        state.content.intro = Some(intro);
                        state.content.intro_loaded = true;
                        state.content.intro_error = None;
                    }
                    Err(err) => {
                        state.content.intro_error = Some(err);
                    }
                }
                let mut cmds = self.sync_ui(state);
                if state.content.intro_modal_open {
                    cmds.push(HostCommand::OpenModal {
                        modal: Box::new(ui::build_intro_modal(state)),
                    });
                }
                cmds
            }
            HttpFlow::IntroCheeseSeason {
                subject,
                ep_id,
                season_id,
            } => {
                self.cache_cheese_json(json.clone());
                let matches = state.content.subject == subject
                    && state.content.intro_source.as_ref().is_some_and(|s| {
                        s.is_cheese && s.ep_id == ep_id && s.season_id == season_id
                    });
                if !matches {
                    return Vec::new();
                }
                state.content.intro_loading = false;
                match content::intro_from_cheese_season(json, ep_id) {
                    Ok(intro) => {
                        state.content.intro = Some(intro);
                        state.content.intro_loaded = true;
                        state.content.intro_error = None;
                    }
                    Err(err) => {
                        state.content.intro_error = Some(err);
                    }
                }
                let mut cmds = self.sync_ui(state);
                if state.content.intro_modal_open {
                    cmds.push(HostCommand::OpenModal {
                        modal: Box::new(ui::build_intro_modal(state)),
                    });
                }
                cmds
            }
            HttpFlow::CommentMain {
                request,
                subject,
                sort,
                retried_wbi,
                used_mixin,
                account_epoch,
            } => {
                if state.content.subject != Some(subject)
                    || state.content.sort != sort
                    || account_epoch != self.account_epoch
                {
                    return vec![HostCommand::CollectionError {
                        mount_id: request.mount_id,
                        request_id: request.request_id,
                        retryable: true,
                    }];
                }
                // Retry once on WBI -403 by refreshing `/x/web-interface/nav`.
                if json.get("code").and_then(Value::as_i64) == Some(-403) && !retried_wbi {
                    let current_mixin = self.wbi.mixin();
                    if current_mixin.is_some() && current_mixin != used_mixin {
                        return self.begin_comment_read(state, *request, true, host, now_secs);
                    }
                    self.wbi = WbiKeys::default();
                    if self.ensure_nav_in_flight(state, host).is_err() {
                        return vec![HostCommand::CollectionError {
                            mount_id: request.mount_id,
                            request_id: request.request_id,
                            retryable: true,
                        }];
                    }
                    let mut cmds = Vec::new();
                    if let Some(prev) = state.content.pending_wbi_read.replace(PendingWbiComment {
                        request: *request,
                        retried_wbi: true,
                    }) {
                        cmds.push(HostCommand::CollectionError {
                            mount_id: prev.request.mount_id,
                            request_id: prev.request.request_id,
                            retryable: true,
                        });
                    }
                    return cmds;
                }

                let page = match content::parse_main_feed(json) {
                    Ok(page) => page,
                    Err(_) => {
                        return vec![HostCommand::CollectionError {
                            mount_id: request.mount_id,
                            request_id: request.request_id,
                            retryable: true,
                        }];
                    }
                };
                let prev_count = state.content.comments.all_count;
                let prev_disabled = state.content.comments.input_disabled;
                let auth = self.session.is_authenticated();
                let batch_cmd = if request.reason == CollectionReason::After {
                    state
                        .content
                        .comments
                        .apply_after_page(&request, page, auth)
                } else {
                    state
                        .content
                        .comments
                        .apply_first_page(&request, page, auth)
                };
                let mut cmds = vec![batch_cmd];
                if state.content.comments.all_count != prev_count
                    || state.content.comments.input_disabled != prev_disabled
                {
                    cmds.extend(self.sync_ui(state));
                }
                cmds
            }
            HttpFlow::CommentSub {
                invocation_id,
                subject,
                mount_id,
                root,
                page: req_page,
            } => {
                if state.content.subject != Some(subject)
                    || state.content.comments.mount_id != Some(mount_id)
                {
                    return vec![HostCommand::ContentResult {
                        invocation_id,
                        outcome: ContentOutcome::Rejected,
                        message: Some("评论列表已切换".into()),
                    }];
                }
                match content::parse_sub_replies(json) {
                    Ok(sub_page) => {
                        if state
                            .content
                            .comments
                            .apply_sub_page(root, sub_page, req_page)
                        {
                            vec![
                                HostCommand::ContentResult {
                                    invocation_id,
                                    outcome: ContentOutcome::Confirmed,
                                    message: None,
                                },
                                HostCommand::CollectionChanged { mount_id },
                            ]
                        } else {
                            vec![HostCommand::ContentResult {
                                invocation_id,
                                outcome: ContentOutcome::Rejected,
                                message: Some("未找到主评论，请刷新后重试".into()),
                            }]
                        }
                    }
                    Err(err) => vec![HostCommand::ContentResult {
                        invocation_id,
                        outcome: ContentOutcome::Rejected,
                        message: Some(ui::sanitize_single_line(&err, 512)),
                    }],
                }
            }
            HttpFlow::CommentLike {
                invocation_id,
                subject,
                mount_id,
                rpid,
                like,
                account_epoch,
            } => {
                let mapped = content::map_write_response(Some(json), Some(status));
                let mut cmds = vec![HostCommand::ContentResult {
                    invocation_id,
                    outcome: mapped.outcome,
                    message: sanitize_optional_msg(mapped.message),
                }];
                if mapped.outcome == ContentOutcome::Confirmed
                    && account_epoch == self.account_epoch
                    && state.content.subject == Some(subject)
                    && state.content.comments.mount_id == Some(mount_id)
                    && state.content.comments.apply_like_confirmed(rpid, like)
                {
                    cmds.push(HostCommand::CollectionChanged { mount_id });
                }
                cmds
            }
            HttpFlow::CommentAdd {
                invocation_id,
                subject,
                mount_id,
                target,
                message,
                account_epoch,
            } => {
                let mapped = content::map_write_response(Some(json), Some(status));
                let mut cmds = vec![HostCommand::ContentResult {
                    invocation_id,
                    outcome: mapped.outcome,
                    message: sanitize_optional_msg(mapped.message),
                }];
                if mapped.outcome == ContentOutcome::Confirmed
                    && account_epoch == self.account_epoch
                    && state.content.subject == Some(subject)
                {
                    let parsed_reply = content::parse_added_reply(json);
                    let rpid = mapped
                        .rpid
                        .or_else(|| parsed_reply.as_ref().map(|c| c.rpid));
                    let mid = parsed_reply
                        .as_ref()
                        .map(|c| c.mid)
                        .filter(|&m| m > 0)
                        .unwrap_or_else(|| self.session.dede_user_id.parse::<u64>().unwrap_or(0));
                    let author = parsed_reply
                        .as_ref()
                        .map(|c| c.author.clone())
                        .filter(|a| !a.is_empty())
                        .unwrap_or_else(|| self.session.uname.clone().unwrap_or_default());
                    let body_msg = parsed_reply
                        .map(|c| c.message)
                        .filter(|m| !m.is_empty())
                        .unwrap_or(message);
                    let inserted = rpid.is_some_and(|rpid| {
                        state.content.comments.apply_add_confirmed(
                            rpid,
                            author,
                            mid,
                            body_msg,
                            target.as_ref(),
                        )
                    });
                    if state.content.reply_target == target {
                        state.content.reply_target = None;
                    }
                    cmds.extend(self.sync_ui(state));
                    if let Some(active_mount) = state.content.comments.mount_id
                        && mount_id.is_none_or(|m| m == active_mount)
                    {
                        if !inserted {
                            // Server succeeded without returning `data.rpid`: ask host to reload.
                            state.content.comments.bump_all_revisions();
                            state.content.comments.local_dirty = false;
                        }
                        cmds.push(HostCommand::CollectionChanged {
                            mount_id: active_mount,
                        });
                    }
                }
                cmds
            }
            _ => Vec::new(),
        }
    }

    /// Handles transport / decode / HTTP errors on content flows.
    pub(crate) fn fail_content_http_flow(
        &self,
        state: &mut WindowState,
        flow: HttpFlow,
        code: ErrorCode,
        http_status: Option<u16>,
    ) -> Vec<HostCommand> {
        match flow {
            HttpFlow::IntroDetail { subject, bvid } => {
                if state.content.subject == subject
                    && state
                        .content
                        .intro_source
                        .as_ref()
                        .is_some_and(|s| s.bvid == bvid)
                {
                    state.content.intro_loading = false;
                    state.content.intro_error = Some(error_message(code).to_owned());
                    let mut cmds = self.sync_ui(state);
                    if state.content.intro_modal_open {
                        cmds.push(HostCommand::OpenModal {
                            modal: Box::new(ui::build_intro_modal(state)),
                        });
                    }
                    return cmds;
                }
                Vec::new()
            }
            HttpFlow::IntroPgcSeason {
                subject,
                ep_id,
                season_id,
            } => {
                if state.content.subject == subject
                    && state
                        .content
                        .intro_source
                        .as_ref()
                        .is_some_and(|s| s.is_pgc && s.ep_id == ep_id && s.season_id == season_id)
                {
                    state.content.intro_loading = false;
                    state.content.intro_error = Some(error_message(code).to_owned());
                    let mut cmds = self.sync_ui(state);
                    if state.content.intro_modal_open {
                        cmds.push(HostCommand::OpenModal {
                            modal: Box::new(ui::build_intro_modal(state)),
                        });
                    }
                    return cmds;
                }
                Vec::new()
            }
            HttpFlow::IntroCheeseSeason {
                subject,
                ep_id,
                season_id,
            } => {
                if state.content.subject == subject
                    && state.content.intro_source.as_ref().is_some_and(|s| {
                        s.is_cheese && s.ep_id == ep_id && s.season_id == season_id
                    })
                {
                    state.content.intro_loading = false;
                    state.content.intro_error = Some(error_message(code).to_owned());
                    let mut cmds = self.sync_ui(state);
                    if state.content.intro_modal_open {
                        cmds.push(HostCommand::OpenModal {
                            modal: Box::new(ui::build_intro_modal(state)),
                        });
                    }
                    return cmds;
                }
                Vec::new()
            }
            HttpFlow::CommentMain { request, .. } => vec![HostCommand::CollectionError {
                mount_id: request.mount_id,
                request_id: request.request_id,
                retryable: code != ErrorCode::Denied,
            }],
            HttpFlow::CommentSub { invocation_id, .. } => vec![HostCommand::ContentResult {
                invocation_id,
                outcome: ContentOutcome::Rejected,
                message: Some(format!("加载楼中楼失败：{}", error_message(code))),
            }],
            HttpFlow::CommentLike { invocation_id, .. }
            | HttpFlow::CommentAdd { invocation_id, .. } => {
                // Transport failure after the POST was sent: result is Unknown so the user can verify.
                let mapped = content::map_write_response(None, http_status);
                vec![HostCommand::ContentResult {
                    invocation_id,
                    outcome: mapped.outcome,
                    message: sanitize_optional_msg(mapped.message).or_else(|| {
                        Some(format!(
                            "网络异常，请刷新确认结果 ({})",
                            error_message(code)
                        ))
                    }),
                }]
            }
            _ => Vec::new(),
        }
    }
}

pub(crate) fn is_cheese_subject(flow: &HttpFlow) -> Option<Option<u64>> {
    match flow {
        HttpFlow::IntroCheeseSeason { ep_id, .. } => Some(*ep_id),
        HttpFlow::CommentMain { subject, .. } | HttpFlow::CommentSub { subject, .. }
            if subject.kind == CommentKind::Cheese =>
        {
            Some(Some(subject.oid))
        }
        _ => None,
    }
}
