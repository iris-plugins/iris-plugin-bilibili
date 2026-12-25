//! Unit tests for multi-section/multi-P collection playback, playable folders, Cheese playback
//! flows, and directory actions, owned by `wt-playback`.

use super::*;

#[test]
fn ugc_part_target_resolves_through_view_pipeline() {
    assert_eq!(
        wbi::parse_target("ugc:BV1uv411q7Mv:556"),
        Some(wbi::BiliTarget::UgcPart {
            bvid: "BV1uv411q7Mv".into(),
            cid: 556,
        })
    );
}
