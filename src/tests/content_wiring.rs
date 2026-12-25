//! Content wiring tests (sidebar composition, `CollectionRead` / `ContentAction` routing,
//! comment HTTP flows and cookies). Owned by the `wt-wiring` worktree.

use crate::auth::StoredSession;

#[test]
fn comment_cookie_header_is_never_empty() {
    // Non-empty keeps the host cookie jar from attaching stale cookies.
    assert!(!StoredSession::default().comment_cookie_header().is_empty());
}
