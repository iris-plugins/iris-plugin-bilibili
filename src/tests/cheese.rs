//! Unit tests for B站课堂 (`src/cheese.rs`), owned by `wt-cheese`.
//! Note: use `crate::cheese::*` (as `super::cheese` refers to this test submodule `tests::cheese`).

#[test]
fn cheese_url_builders_match_pugv_endpoints() {
    assert_eq!(
        crate::cheese::cheese_home_url(),
        "https://api.bilibili.com/pugv/app/web/v2/zone"
    );
    assert_eq!(
        crate::cheese::cheese_season_v2_url_by_season(367705865),
        "https://api.bilibili.com/pugv/view/web/season/v2?season_id=367705865"
    );
    assert_eq!(
        crate::cheese::cheese_season_v2_url_by_ep(2831410),
        "https://api.bilibili.com/pugv/view/web/season/v2?ep_id=2831410"
    );
    assert_eq!(
        crate::cheese::cheese_playurl_url(117126845171772, 41092647856, 2831410, 120),
        "https://api.bilibili.com/pugv/player/web/playurl?avid=117126845171772&cid=41092647856&ep_id=2831410&qn=120&fnval=4048&fnver=0&fourk=1"
    );
}
