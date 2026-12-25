//! Unit tests for hierarchical directories, collections, series, watchlater, and UP spaces
//! (`src/catalog/**`), owned by `wt-catalog`.

use super::*;

#[test]
fn directory_route_shorthand_roundtrips() {
    let route = route::FolderRoute::shorthand(route::FolderNode::Watchlater);
    assert_eq!(route.raw_folder_id(), "watchlater");
    assert!(route.leaf().is_playable_folder());
}
