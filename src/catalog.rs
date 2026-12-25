//! BiliSail-aligned catalog endpoints & universal hierarchical `FolderRoute` directory planner:
//! Recommend (`top/feed/rcmd`), Popular & Ranking (`popular` / `precious` / `ranking/v2`),
//! WBI Search (`wbi/search/type` + `bili_user` + Cheese `seasonSeek`), Dynamic (`web-dynamic`),
//! Favorites (`x/v3/fav/folder/created` + subscribed `collected/list` + `toview/web` Watchlater),
//! UGC Seasons (`view` 3-level `ugc_season` + `seasons_archives_list`), UP Series (`series/archives` +
//! `medialist/resource/list`), UP Space (`medialist` + WBI `arc/search` + `seasons_series_list`),
//! Bangumi/PGC (`bangumi/follow/list`, `pgc/season/index/result`, `pgc/view/web/season` + `section[]`/`seasons[]`),
//! Bilibili Cheese (`pugv` home/categories/hot/paid/fav/space/season_v2), Cloud History, Live, and multi-P UGC.

mod cards;
pub mod collections;
mod paging;
mod parser;

pub use cards::{cover_resource, strip_em};
pub use collections::{fav_collected_url, parse_fav_collected_entries};
pub(crate) use paging::{PageCache, PageTarget};
pub use parser::{
    BrowseHints, CloudHistoryHint, extract_browse_hints, merge_favorites_root_page,
    parse_browse_response,
};

use crate::{
    auth::{StoredSession, WbiKeys},
    cheese,
    route::{FolderNode, FolderRoute},
    wbi,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct BrowsePlan {
    pub url: String,
    pub needs_wbi: bool,
    pub needs_mid: bool,
    pub kind: BrowseKind,
}

#[derive(Clone)]
pub struct SearchSpec {
    pub search_type: String,
    pub explicit_search_type: Option<String>,
    pub order: String,
    pub explicit_order: Option<String>,
    pub page_num: u32,
    pub keyword: String,
}

#[derive(Clone)]
pub enum BrowseKind {
    Recommend {
        page_num: u32,
    },
    Search(Box<SearchSpec>),
    Popular {
        tab: String,
        page_num: u32,
    },
    Dynamic {
        page_num: u32,
        prev_offset: Option<String>,
        query: Option<String>,
    },
    FavFolders {
        tab: Option<String>,
        query: Option<String>,
    },
    FavCollectedRoot {
        page_num: u32,
        query: Option<String>,
    },
    WatchlaterRoot {
        query: Option<String>,
    },
    FavItems {
        route: Box<FolderRoute>,
        page_num: u32,
    },
    Watchlater {
        route: Box<FolderRoute>,
        query: Option<String>,
    },
    BangumiFollow {
        follow_type: String,
        page_num: u32,
    },
    BangumiIndex {
        season_type: String,
        page_num: u32,
    },
    PgcDirectory {
        route: Box<FolderRoute>,
        season_id: u64,
        section_id: Option<u64>,
        query: Option<String>,
    },
    UgcPages {
        route: Option<Box<FolderRoute>>,
        raw_folder_id: String,
        bvid: String,
        query: Option<String>,
    },
    UgcSeasonView {
        route: Box<FolderRoute>,
        mid: u64,
        season_id: u64,
        section_id: Option<u64>,
        query: Option<String>,
    },
    UgcSeasonArchives {
        route: Box<FolderRoute>,
        mid: u64,
        page_num: u32,
        query: Option<String>,
    },
    SeriesArchives {
        route: Box<FolderRoute>,
        mid: u64,
        page_num: u32,
        query: Option<String>,
    },
    Medialist {
        route: Box<FolderRoute>,
        space_mid: Option<u64>,
        is_first_page: bool,
        query: Option<String>,
    },
    SpaceWbiSearch {
        route: Box<FolderRoute>,
        mid: u64,
        page_num: u32,
        keyword: String,
    },
    SpaceLists {
        route: Box<FolderRoute>,
        mid: u64,
        page_num: u32,
        query: Option<String>,
    },
    CheeseRoot {
        tab: Option<String>,
        page_num: u32,
    },
    CheeseSearch {
        keyword: String,
        page_num: u32,
    },
    CheeseFolder {
        route: Box<FolderRoute>,
        page_num: u32,
        query: Option<String>,
    },
    History {
        is_first_page: bool,
        query: Option<String>,
    },
    Live {
        tab: String,
        page_num: u32,
    },
}

impl BrowseKind {
    pub fn requires_auth(&self) -> bool {
        match self {
            Self::Dynamic { .. }
            | Self::FavFolders { .. }
            | Self::FavCollectedRoot { .. }
            | Self::WatchlaterRoot { .. }
            | Self::Watchlater { .. }
            | Self::BangumiFollow { .. }
            | Self::History { .. } => true,
            Self::CheeseRoot { tab, .. } => matches!(tab.as_deref(), Some("paid" | "fav")),
            Self::CheeseFolder { route, .. } => {
                matches!(route.leaf(), FolderNode::CheesePaid | FolderNode::CheeseFav)
            }
            Self::Live { tab, .. } => tab == "following",
            Self::Recommend { .. }
            | Self::Search { .. }
            | Self::Popular { .. }
            | Self::FavItems { .. }
            | Self::BangumiIndex { .. }
            | Self::PgcDirectory { .. }
            | Self::UgcPages { .. }
            | Self::UgcSeasonView { .. }
            | Self::UgcSeasonArchives { .. }
            | Self::SeriesArchives { .. }
            | Self::Medialist { .. }
            | Self::SpaceWbiSearch { .. }
            | Self::SpaceLists { .. }
            | Self::CheeseSearch { .. } => false,
        }
    }

    pub(crate) fn folder_route(&self) -> Option<&FolderRoute> {
        match self {
            Self::FavItems { route, .. }
            | Self::Watchlater { route, .. }
            | Self::PgcDirectory { route, .. }
            | Self::UgcSeasonView { route, .. }
            | Self::UgcSeasonArchives { route, .. }
            | Self::SeriesArchives { route, .. }
            | Self::Medialist { route, .. }
            | Self::SpaceWbiSearch { route, .. }
            | Self::SpaceLists { route, .. }
            | Self::CheeseFolder { route, .. } => Some(route.as_ref()),
            Self::UgcPages { route, .. } => route.as_deref(),
            _ => None,
        }
    }
}

fn sign_or_unsigned_wbi(
    params: &[(&str, String)],
    wbi: &WbiKeys,
    now_secs: u64,
) -> Result<(String, bool), String> {
    if let Some(mixin) = wbi.mixin() {
        if now_secs == 0 {
            return Err("系统时钟不可用，无法生成 B站 WBI 签名".into());
        }
        Ok((wbi::sign_wbi_query(params, &mixin, now_secs), false))
    } else {
        Ok((wbi::unsigned_query(params), true))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn plan_browse(
    source_id: &str,
    folder_id: Option<&str>,
    cursor: Option<&str>,
    query: Option<&str>,
    filters: &BTreeMap<String, String>,
    session: &StoredSession,
    wbi: &WbiKeys,
    now_secs: u64,
) -> Result<BrowsePlan, String> {
    let clean_query = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let page_num = cursor
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);

    // 1. Universal hierarchical `FolderRoute` dispatch (echoes verbatim `folder_id`).
    if let Some(raw_folder) = folder_id {
        if let Some(route) = FolderRoute::decode(raw_folder) {
            return plan_folder_route(route, cursor, page_num, clean_query, session, wbi, now_secs);
        }
        if let Some(bvid) = raw_folder
            .strip_prefix("ugc:")
            .filter(|s| !s.is_empty() && !s.contains(':'))
        {
            return Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/web-interface/view?bvid={}",
                    wbi::encode_query_component(bvid)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::UgcPages {
                    route: None,
                    raw_folder_id: raw_folder.to_owned(),
                    bvid: bvid.to_owned(),
                    query: clean_query,
                },
            });
        }
        return Err(format!("无法识别的哔哩哔哩目录：{raw_folder}"));
    }

    // 2. Dedicated `cheese` (`哔哩哔哩 · 课堂`) root search & filter tabs.
    if source_id == "cheese" {
        if let Some(keyword) = clean_query {
            return Ok(BrowsePlan {
                url: cheese::cheese_search_url(&keyword, page_num, 20),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::CheeseSearch { keyword, page_num },
            });
        }
        let tab = filters
            .get("tab")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        return match tab {
            None => Ok(BrowsePlan {
                url: cheese::cheese_home_url(),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::CheeseRoot {
                    tab: None,
                    page_num,
                },
            }),
            Some("hot") => Ok(BrowsePlan {
                url: cheese::cheese_hot_url(0, page_num, 20),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::CheeseRoot {
                    tab: Some("hot".into()),
                    page_num,
                },
            }),
            Some("paid") => {
                if !session.is_authenticated() {
                    return Err("请先登录哔哩哔哩账号以查看已购课堂课程".into());
                }
                Ok(BrowsePlan {
                    url: cheese::cheese_paid_url(page_num, 20),
                    needs_wbi: false,
                    needs_mid: false,
                    kind: BrowseKind::CheeseRoot {
                        tab: Some("paid".into()),
                        page_num,
                    },
                })
            }
            Some("fav") => {
                if !session.is_authenticated() {
                    return Err("请先登录哔哩哔哩账号以查看收藏的课堂课程".into());
                }
                Ok(BrowsePlan {
                    url: cheese::cheese_fav_url(&session.dede_user_id, page_num, 20),
                    needs_wbi: false,
                    needs_mid: session.dede_user_id.is_empty(),
                    kind: BrowseKind::CheeseRoot {
                        tab: Some("fav".into()),
                        page_num,
                    },
                })
            }
            Some(cat_tab) => {
                let classification_id = cards::parse_cheese_cat_tab(cat_tab).unwrap_or(-1);
                Ok(BrowsePlan {
                    url: cheese::cheese_category_url(classification_id, page_num, 20),
                    needs_wbi: false,
                    needs_mid: false,
                    kind: BrowseKind::CheeseRoot {
                        tab: Some(cat_tab.to_owned()),
                        page_num,
                    },
                })
            }
        };
    }

    // 3. Global WBI search (+ Cheese `seasonSeek` & `bili_user` UP主 search) on searchable tabs.
    if let Some(keyword) = clean_query.as_deref()
        && matches!(source_id, "recommend" | "popular" | "bangumi" | "live")
    {
        let default_type = match source_id {
            "bangumi" => "media_bangumi",
            "live" => "live_room",
            _ => "video",
        };
        let explicit_search_type = filters
            .get("search_type")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let search_type = explicit_search_type
            .clone()
            .unwrap_or_else(|| default_type.to_owned());
        let explicit_order = filters
            .get("order")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let order = explicit_order
            .clone()
            .unwrap_or_else(|| "totalrank".to_owned());

        if search_type == "cheese" {
            return Ok(BrowsePlan {
                url: cheese::cheese_search_url(keyword, page_num, 20),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::Search(Box::new(SearchSpec {
                    search_type,
                    explicit_search_type,
                    order,
                    explicit_order,
                    page_num,
                    keyword: keyword.to_owned(),
                })),
            });
        }

        let params = vec![
            ("search_type", search_type.clone()),
            ("keyword", keyword.to_owned()),
            ("order", order.clone()),
            ("page", page_num.to_string()),
            ("page_size", "20".into()),
        ];
        let (query_str, needs_wbi) = sign_or_unsigned_wbi(&params, wbi, now_secs)?;
        return Ok(BrowsePlan {
            url: format!("https://api.bilibili.com/x/web-interface/wbi/search/type?{query_str}"),
            needs_wbi,
            needs_mid: false,
            kind: BrowseKind::Search(Box::new(SearchSpec {
                search_type,
                explicit_search_type,
                order,
                explicit_order,
                page_num,
                keyword: keyword.to_owned(),
            })),
        });
    }

    // 4. Root source listings.
    match source_id {
        "recommend" => {
            let params = vec![
                ("ps", "20".into()),
                ("fresh_idx", page_num.to_string()),
                ("fresh_idx_1h", page_num.to_string()),
                ("fresh_type", "4".into()),
                ("feed_version", "V8".into()),
                ("y_num", "5".into()),
                ("web_location", "1430650".into()),
            ];
            let (query_str, needs_wbi) = sign_or_unsigned_wbi(&params, wbi, now_secs)?;
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/web-interface/wbi/index/top/feed/rcmd?{query_str}"
                ),
                needs_wbi,
                needs_mid: false,
                kind: BrowseKind::Recommend { page_num },
            })
        }
        "popular" => {
            let tab = filters
                .get("tab")
                .map(String::as_str)
                .unwrap_or("popular")
                .to_owned();
            let url = match tab.as_str() {
                "precious" => {
                    "https://api.bilibili.com/x/web-interface/popular/precious?page_size=50&page=1"
                        .into()
                }
                t if t.starts_with("rank_") => {
                    let rid = t.strip_prefix("rank_").unwrap_or("0");
                    format!(
                        "https://api.bilibili.com/x/web-interface/ranking/v2?rid={rid}&type=all"
                    )
                }
                _ => {
                    format!("https://api.bilibili.com/x/web-interface/popular?ps=20&pn={page_num}")
                }
            };
            Ok(BrowsePlan {
                url,
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::Popular { tab, page_num },
            })
        }
        "dynamic" => {
            if !session.is_authenticated() {
                return Err("请先扫码或使用 Cookie 登录哔哩哔哩账号".into());
            }
            let (dyn_page, prev_offset) = parse_dynamic_cursor(cursor);
            let mut params = vec![
                ("timezone_offset", "-480".into()),
                ("type", "video".into()),
                ("platform", "web".into()),
                ("page", dyn_page.to_string()),
                ("features", "itemOpusStyle".into()),
            ];
            if let Some(off) = prev_offset.as_deref().filter(|s| !s.is_empty()) {
                params.push(("offset", off.to_owned()));
            }
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/polymer/web-dynamic/v1/feed/all?{}",
                    wbi::unsigned_query(&params)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::Dynamic {
                    page_num: dyn_page,
                    prev_offset,
                    query: clean_query,
                },
            })
        }
        "favorites" => {
            if !session.is_authenticated() {
                return Err("请先登录哔哩哔哩账号以读取云端收藏夹与订阅合集".into());
            }
            let tab = filters
                .get("tab")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            match tab {
                Some("collected") => Ok(BrowsePlan {
                    url: fav_collected_url(&session.dede_user_id, page_num),
                    needs_wbi: false,
                    needs_mid: session.dede_user_id.is_empty(),
                    kind: BrowseKind::FavCollectedRoot {
                        page_num,
                        query: clean_query,
                    },
                }),
                Some("watchlater") => Ok(BrowsePlan {
                    url: "https://api.bilibili.com/x/v2/history/toview/web".into(),
                    needs_wbi: false,
                    needs_mid: false,
                    kind: BrowseKind::WatchlaterRoot { query: clean_query },
                }),
                other => Ok(BrowsePlan {
                    url: format!(
                        "https://api.bilibili.com/x/v3/fav/folder/created/list-all?up_mid={}",
                        wbi::encode_query_component(&session.dede_user_id)
                    ),
                    needs_wbi: false,
                    needs_mid: session.dede_user_id.is_empty(),
                    kind: BrowseKind::FavFolders {
                        tab: other.map(str::to_owned),
                        query: clean_query,
                    },
                }),
            }
        }
        "bangumi" => {
            let explicit_tab = filters.get("tab").map(String::as_str);
            let needs_mid = session.is_authenticated()
                && session.dede_user_id.is_empty()
                && explicit_tab.is_none_or(|t| t.starts_with("follow_"));
            let default_tab = if session.is_authenticated() && !session.dede_user_id.is_empty() {
                "follow_1"
            } else {
                "index_1"
            };
            let tab = explicit_tab.unwrap_or(default_tab);
            if let Some(ft) = tab.strip_prefix("follow_")
                && session.is_authenticated()
                && !session.dede_user_id.is_empty()
            {
                Ok(BrowsePlan {
                    url: format!(
                        "https://api.bilibili.com/x/space/bangumi/follow/list?type={ft}&follow_status=0&pn={page_num}&ps=20&vmid={}",
                        wbi::encode_query_component(&session.dede_user_id)
                    ),
                    needs_wbi: false,
                    needs_mid: false,
                    kind: BrowseKind::BangumiFollow {
                        follow_type: ft.to_owned(),
                        page_num,
                    },
                })
            } else {
                let st = tab.strip_prefix("index_").unwrap_or("1");
                Ok(BrowsePlan {
                    url: format!(
                        "https://api.bilibili.com/pgc/season/index/result?season_type={st}&type=1&order=2&page={page_num}&pagesize=20"
                    ),
                    needs_wbi: false,
                    needs_mid,
                    kind: BrowseKind::BangumiIndex {
                        season_type: st.to_owned(),
                        page_num,
                    },
                })
            }
        }
        "history" => {
            if !session.is_authenticated() {
                return Err("请先登录哔哩哔哩账号以读取观看历史".into());
            }
            let raw_cur = cursor.map(str::trim).unwrap_or("");
            let is_first_page = raw_cur.is_empty();
            let mut parts = raw_cur.splitn(3, ':');
            let max = parts.next().filter(|s| !s.is_empty()).unwrap_or("0");
            let view_at = parts.next().filter(|s| !s.is_empty()).unwrap_or("0");
            let business = parts.next().filter(|s| !s.is_empty());
            let mut params = vec![
                ("ps", "20".into()),
                ("max", max.to_owned()),
                ("view_at", view_at.to_owned()),
                ("type", "all".into()),
            ];
            if let Some(biz) = business {
                params.push(("business", biz.to_owned()));
            }
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/web-interface/history/cursor?{}",
                    wbi::unsigned_query(&params)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::History {
                    is_first_page,
                    query: clean_query,
                },
            })
        }
        "live" => {
            let tab = filters
                .get("tab")
                .map(String::as_str)
                .unwrap_or("hot")
                .to_owned();
            if tab == "following" && session.is_authenticated() {
                Ok(BrowsePlan {
                    url: format!(
                        "https://api.live.bilibili.com/xlive/web-ucenter/user/following?page={page_num}&page_size=20&ignoreRecord=1&hit_ab=true"
                    ),
                    needs_wbi: false,
                    needs_mid: false,
                    kind: BrowseKind::Live { tab, page_num },
                })
            } else {
                Ok(BrowsePlan {
                    url: format!(
                        "https://api.live.bilibili.com/room/v3/Area/getRoomList?platform=web&parent_area_id=0&area_id=0&sort_type=online&page={page_num}&page_size=20"
                    ),
                    needs_wbi: false,
                    needs_mid: false,
                    kind: BrowseKind::Live {
                        tab: "hot".into(),
                        page_num,
                    },
                })
            }
        }
        _ => Err("未知的哔哩哔哩数据源".into()),
    }
}

fn plan_folder_route(
    route: FolderRoute,
    cursor: Option<&str>,
    page_num: u32,
    query: Option<String>,
    session: &StoredSession,
    wbi: &WbiKeys,
    now_secs: u64,
) -> Result<BrowsePlan, String> {
    let leaf = route.leaf().clone();
    let route = Box::new(route);
    match leaf {
        FolderNode::FavFolder { media_id } => {
            let mut params = vec![
                ("media_id", media_id.to_string()),
                ("pn", page_num.to_string()),
                ("ps", "20".into()),
                ("platform", "web".into()),
            ];
            if let Some(q) = query.as_deref() {
                params.push(("keyword", q.to_owned()));
            }
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/v3/fav/resource/list?{}",
                    wbi::unsigned_query(&params)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::FavItems { route, page_num },
            })
        }
        FolderNode::Watchlater => {
            if !session.is_authenticated() {
                return Err("请先登录哔哩哔哩账号以读取稍后再看".into());
            }
            Ok(BrowsePlan {
                url: "https://api.bilibili.com/x/v2/history/toview/web".into(),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::Watchlater { route, query },
            })
        }
        FolderNode::PgcSeason { season_id } => Ok(BrowsePlan {
            url: format!("https://api.bilibili.com/pgc/view/web/season?season_id={season_id}"),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::PgcDirectory {
                route,
                season_id,
                section_id: None,
                query,
            },
        }),
        FolderNode::PgcSection {
            season_id,
            section_id,
        } => Ok(BrowsePlan {
            url: format!("https://api.bilibili.com/pgc/view/web/season?season_id={season_id}"),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::PgcDirectory {
                route,
                season_id,
                section_id: Some(section_id),
                query,
            },
        }),
        FolderNode::UgcPages { bvid } => {
            let raw_folder_id = route.raw_folder_id().to_owned();
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/web-interface/view?bvid={}",
                    wbi::encode_query_component(&bvid)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::UgcPages {
                    route: Some(route),
                    raw_folder_id,
                    bvid,
                    query,
                },
            })
        }
        FolderNode::UgcSeason {
            mid,
            season_id,
            bvid_hint: Some(bvid),
        } => Ok(BrowsePlan {
            url: format!(
                "https://api.bilibili.com/x/web-interface/view?bvid={}",
                wbi::encode_query_component(&bvid)
            ),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::UgcSeasonView {
                route,
                mid,
                season_id,
                section_id: None,
                query,
            },
        }),
        FolderNode::UgcSeason {
            mid,
            season_id,
            bvid_hint: None,
        } => Ok(BrowsePlan {
            url: format!(
                "https://api.bilibili.com/x/polymer/web-space/seasons_archives_list?mid={mid}&season_id={season_id}&sort_reverse=false&page_num={page_num}&page_size=30"
            ),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::UgcSeasonArchives {
                route,
                mid,
                page_num,
                query,
            },
        }),
        FolderNode::UgcSeasonSection {
            mid,
            season_id,
            section_id,
            bvid_hint: Some(bvid),
        } => Ok(BrowsePlan {
            url: format!(
                "https://api.bilibili.com/x/web-interface/view?bvid={}",
                wbi::encode_query_component(&bvid)
            ),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::UgcSeasonView {
                route,
                mid,
                season_id,
                section_id: Some(section_id),
                query,
            },
        }),
        FolderNode::UgcSeasonSection {
            mid,
            season_id,
            section_id: _,
            bvid_hint: None,
        } => Ok(BrowsePlan {
            url: format!(
                "https://api.bilibili.com/x/polymer/web-space/seasons_archives_list?mid={mid}&season_id={season_id}&sort_reverse=false&page_num={page_num}&page_size=30"
            ),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::UgcSeasonArchives {
                route,
                mid,
                page_num,
                query,
            },
        }),
        FolderNode::Series { mid, series_id } if mid > 0 => Ok(BrowsePlan {
            url: format!(
                "https://api.bilibili.com/x/series/archives?mid={mid}&series_id={series_id}&only_normal=true&sort=desc&pn={page_num}&ps=30"
            ),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::SeriesArchives {
                route,
                mid,
                page_num,
                query,
            },
        }),
        FolderNode::Series { mid: _, series_id } => {
            let is_first_page = cursor.map(str::trim).is_none_or(str::is_empty);
            Ok(BrowsePlan {
                url: collections::medialist_resource_url(5, series_id, cursor),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::Medialist {
                    route,
                    space_mid: None,
                    is_first_page,
                    query,
                },
            })
        }
        FolderNode::Space { mid } => {
            if let Some(keyword) = query {
                let params = collections::space_wbi_search_params(mid, &keyword, page_num);
                let (query_str, needs_wbi) = sign_or_unsigned_wbi(&params, wbi, now_secs)?;
                return Ok(BrowsePlan {
                    url: format!("https://api.bilibili.com/x/space/wbi/arc/search?{query_str}"),
                    needs_wbi,
                    needs_mid: false,
                    kind: BrowseKind::SpaceWbiSearch {
                        route,
                        mid,
                        page_num,
                        keyword,
                    },
                });
            }
            let is_first_page = cursor.map(str::trim).is_none_or(str::is_empty);
            Ok(BrowsePlan {
                url: collections::medialist_resource_url(1, mid, cursor),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::Medialist {
                    route,
                    space_mid: Some(mid),
                    is_first_page,
                    query: None,
                },
            })
        }
        FolderNode::SpaceLists { mid } => Ok(BrowsePlan {
            url: format!(
                "https://api.bilibili.com/x/polymer/web-space/seasons_series_list?mid={mid}&page_num={page_num}&page_size=20"
            ),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::SpaceLists {
                route,
                mid,
                page_num,
                query,
            },
        }),
        FolderNode::SpaceCheese { mid } => Ok(BrowsePlan {
            url: cheese::cheese_space_url(mid, page_num, 20),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::CheeseFolder {
                route,
                page_num,
                query,
            },
        }),
        FolderNode::CheesePaid => {
            if !session.is_authenticated() {
                return Err("请先登录哔哩哔哩账号以查看已购课堂课程".into());
            }
            Ok(BrowsePlan {
                url: cheese::cheese_paid_url(page_num, 20),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::CheeseFolder {
                    route,
                    page_num,
                    query,
                },
            })
        }
        FolderNode::CheeseFav => {
            if !session.is_authenticated() {
                return Err("请先登录哔哩哔哩账号以查看收藏的课堂课程".into());
            }
            Ok(BrowsePlan {
                url: cheese::cheese_fav_url(&session.dede_user_id, page_num, 20),
                needs_wbi: false,
                needs_mid: session.dede_user_id.is_empty(),
                kind: BrowseKind::CheeseFolder {
                    route,
                    page_num,
                    query,
                },
            })
        }
        FolderNode::CheeseCategory { classification_id } => Ok(BrowsePlan {
            url: cheese::cheese_category_url(classification_id, page_num, 20),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::CheeseFolder {
                route,
                page_num,
                query,
            },
        }),
        FolderNode::CheeseHot { category_id } => Ok(BrowsePlan {
            url: cheese::cheese_hot_url(category_id, page_num, 20),
            needs_wbi: false,
            needs_mid: false,
            kind: BrowseKind::CheeseFolder {
                route,
                page_num,
                query,
            },
        }),
        FolderNode::CheeseSeason { season_id } | FolderNode::CheeseSection { season_id, .. } => {
            Ok(BrowsePlan {
                url: cheese::cheese_season_v2_url_by_season(season_id),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::CheeseFolder {
                    route,
                    page_num,
                    query,
                },
            })
        }
    }
}

fn parse_dynamic_cursor(cursor: Option<&str>) -> (u32, Option<String>) {
    let Some(raw) = cursor.map(str::trim).filter(|s| !s.is_empty()) else {
        return (1, None);
    };
    if let Some((page_str, offset)) = raw.split_once(':')
        && let Ok(page) = page_str.parse::<u32>()
        && !offset.is_empty()
    {
        return (page.max(1), Some(offset.to_owned()));
    }
    (2, Some(raw.to_owned()))
}

fn cursor_dedup_key<'a>(source_id: &str, cursor: &'a str) -> &'a str {
    if source_id == "dynamic"
        && let Some((page_str, offset)) = cursor.split_once(':')
        && page_str.parse::<u32>().is_ok()
        && !offset.is_empty()
    {
        return offset;
    }
    cursor
}

#[allow(clippy::too_many_arguments)]
pub fn dedup_browse_page(
    browse_seen: &mut BTreeMap<String, BTreeSet<String>>,
    browse_cursors: &mut BTreeMap<String, BTreeSet<String>>,
    source_id: &str,
    folder_id: Option<&str>,
    query: Option<&str>,
    filters: &BTreeMap<String, String>,
    cursor: Option<&str>,
    page: &mut iris_plugin_sdk::api::v2::source::SourcePage,
) {
    let key = format!(
        "{source_id}|{}|{}|{filters:?}",
        folder_id.unwrap_or(""),
        query.unwrap_or("")
    );
    if cursor.is_none() {
        if browse_seen.len() >= 4 && !browse_seen.contains_key(&key) {
            browse_seen.clear();
            browse_cursors.clear();
        }
        browse_seen.insert(key.clone(), BTreeSet::new());
        browse_cursors.insert(key.clone(), BTreeSet::new());
    }
    let seen = browse_seen.entry(key.clone()).or_default();
    let cursors = browse_cursors.entry(key).or_default();
    let current_cursor_key = cursor.map(|c| cursor_dedup_key(source_id, c));
    if let Some(c) = current_cursor_key {
        cursors.insert(c.to_owned());
    }
    page.entries.retain(|entry| {
        if seen.contains(&entry.id) {
            false
        } else {
            if seen.len() < 10_000 {
                seen.insert(entry.id.clone());
            }
            true
        }
    });
    if page.next_page.as_deref().is_some_and(|next| {
        let next_key = cursor_dedup_key(source_id, next);
        cursors.contains(next_key) || current_cursor_key == Some(next_key)
    }) {
        page.next_page = None;
    }
}
