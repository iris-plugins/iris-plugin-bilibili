//! Content-domain tests (简介 / 评论 parsers, rows, write mapping).
//! Owned by the `wt-content` worktree; fixtures live under `target/bilibili-work/fixtures/`.

use crate::content::{
    CommentKind, CommentSort, CommentSubject, INTRO_WIDGET_ID, VideoIntro, actions, intro_widget,
};
use iris_plugin_sdk::api::Widget;

#[test]
fn comment_subject_maps_bilibili_type_codes() {
    assert_eq!(CommentSubject::ugc(1).kind.type_code(), 1);
    assert_eq!(CommentSubject::pgc_episode(2).kind.type_code(), 1);
    assert_eq!(CommentSubject::cheese_episode(3).kind, CommentKind::Cheese);
    assert_eq!(CommentSubject::cheese_episode(3).kind.type_code(), 33);
    assert_eq!(CommentSort::Hot.mode(), 3);
    assert_eq!(CommentSort::Latest.mode(), 2);
}

#[test]
fn content_action_ids_are_valid_host_ids() {
    for id in [
        actions::LIKE,
        actions::REPLY,
        actions::EXPAND,
        actions::COLLAPSE,
        actions::MORE,
        actions::SORT_HOT,
        actions::SORT_NEW,
        actions::CANCEL_REPLY,
        actions::SUBMIT,
    ] {
        assert!(iris_plugin_sdk::api::is_valid_id(id), "{id}");
    }
}

#[test]
fn intro_widget_is_expandable_only_with_max_lines() {
    let Widget::RichText { id, expandable, .. } =
        intro_widget(INTRO_WIDGET_ID, &VideoIntro::default(), Some(8))
    else {
        panic!("intro must be a RichText");
    };
    assert_eq!(id, INTRO_WIDGET_ID);
    assert!(expandable);
}
