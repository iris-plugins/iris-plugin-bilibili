//! BiliSail-aligned catalog endpoints:
//! Recommend (`top/feed/rcmd`), Popular & Ranking (`popular` / `precious` / `ranking/v2`),
//! WBI Search (`wbi/search/type`), Dynamic (`web-dynamic`), Favorites (`x/v3/fav`),
//! Bangumi/PGC (`bangumi/follow/list`, `pgc/season/index/result`, `pgc/view/web/season`),
//! Cloud History (`history/cursor`), Live (`xlive`), and multi-P UGC folders.

mod cards;
pub mod collections;
mod paging;
mod parser;

pub use cards::{cover_resource, strip_em};
pub(crate) use paging::{PageCache, PageTarget};
pub use parser::{BrowseHints, CloudHistoryHint, extract_browse_hints, parse_browse_response};

use crate::{
    auth::{StoredSession, WbiKeys},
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
pub enum BrowseKind {
    Recommend {
        page_num: u32,
    },
    Search {
        search_type: String,
        order: String,
        page_num: u32,
        keyword: String,
    },
    Popular {
        tab: String,
        page_num: u32,
    },
    Dynamic {
        page_num: u32,
        prev_offset: Option<String>,
    },
    FavFolders {
        query: Option<String>,
    },
    FavItems {
        folder_id: String,
        media_id: String,
        page_num: u32,
    },
    BangumiFollow {
        follow_type: String,
        page_num: u32,
    },
    BangumiIndex {
        season_type: String,
        page_num: u32,
    },
    SeasonEpisodes {
        folder_id: String,
    },
    UgcPages {
        folder_id: String,
        bvid: String,
    },
    History,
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
            | Self::FavItems { .. }
            | Self::BangumiFollow { .. }
            | Self::History => true,
            Self::Live { tab, .. } => tab == "following",
            Self::Recommend { .. }
            | Self::Search { .. }
            | Self::Popular { .. }
            | Self::BangumiIndex { .. }
            | Self::SeasonEpisodes { .. }
            | Self::UgcPages { .. } => false,
        }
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
    if let Some(folder) = folder_id {
        if let Some(media_id) = folder.strip_prefix("fav:") {
            let page_num = cursor
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1)
                .max(1);
            let mut params = vec![
                ("media_id", media_id.to_owned()),
                ("pn", page_num.to_string()),
                ("ps", "20".into()),
                ("platform", "web".into()),
            ];
            if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
                params.push(("keyword", q.to_owned()));
            }
            return Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/v3/fav/resource/list?{}",
                    wbi::unsigned_query(&params)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::FavItems {
                    folder_id: folder.to_owned(),
                    media_id: media_id.to_owned(),
                    page_num,
                },
            });
        }
        if let Some(season_id) = folder.strip_prefix("ss:") {
            return Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/pgc/view/web/season?season_id={}",
                    wbi::encode_query_component(season_id)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::SeasonEpisodes {
                    folder_id: folder.to_owned(),
                },
            });
        }
        if let Some(bvid) = folder.strip_prefix("ugc:") {
            return Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/web-interface/view?bvid={}",
                    wbi::encode_query_component(bvid)
                ),
                needs_wbi: false,
                needs_mid: false,
                kind: BrowseKind::UgcPages {
                    folder_id: folder.to_owned(),
                    bvid: bvid.to_owned(),
                },
            });
        }
    }

    if let Some(keyword) = query.map(str::trim).filter(|s| !s.is_empty())
        && matches!(source_id, "recommend" | "popular" | "bangumi" | "live")
    {
        let default_type = match source_id {
            "bangumi" => "media_bangumi",
            "live" => "live_room",
            _ => "video",
        };
        let search_type = filters
            .get("search_type")
            .map(String::as_str)
            .unwrap_or(default_type)
            .to_owned();
        let order = filters
            .get("order")
            .map(String::as_str)
            .unwrap_or("totalrank")
            .to_owned();
        let page_num = cursor
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        let params = vec![
            ("search_type", search_type.clone()),
            ("keyword", keyword.to_owned()),
            ("order", order.clone()),
            ("page", page_num.to_string()),
            ("page_size", "20".into()),
        ];
        let query_str = if let Some(mixin) = wbi.mixin() {
            if now_secs == 0 {
                return Err("系统时钟不可用，无法生成 B站 WBI 签名".into());
            }
            wbi::sign_wbi_query(&params, &mixin, now_secs)
        } else {
            wbi::unsigned_query(&params)
        };
        return Ok(BrowsePlan {
            url: format!("https://api.bilibili.com/x/web-interface/wbi/search/type?{query_str}"),
            needs_wbi: wbi.mixin().is_none(),
            needs_mid: false,
            kind: BrowseKind::Search {
                search_type,
                order,
                page_num,
                keyword: keyword.to_owned(),
            },
        });
    }

    let page_num = cursor
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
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
            let query_str = if let Some(mixin) = wbi.mixin() {
                if now_secs == 0 {
                    return Err("系统时钟不可用，无法生成 B站 WBI 签名".into());
                }
                wbi::sign_wbi_query(&params, &mixin, now_secs)
            } else {
                wbi::unsigned_query(&params)
            };
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/web-interface/wbi/index/top/feed/rcmd?{query_str}"
                ),
                needs_wbi: wbi.mixin().is_none(),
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
            let (page_num, prev_offset) = parse_dynamic_cursor(cursor);
            let mut params = vec![
                ("timezone_offset", "-480".into()),
                ("type", "video".into()),
                ("platform", "web".into()),
                ("page", page_num.to_string()),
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
                    page_num,
                    prev_offset,
                },
            })
        }
        "favorites" => {
            if !session.is_authenticated() {
                return Err("请先登录哔哩哔哩账号以读取云端收藏夹".into());
            }
            let folder_query = query
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            Ok(BrowsePlan {
                url: format!(
                    "https://api.bilibili.com/x/v3/fav/folder/created/list-all?up_mid={}",
                    wbi::encode_query_component(&session.dede_user_id)
                ),
                needs_wbi: false,
                needs_mid: session.dede_user_id.is_empty(),
                kind: BrowseKind::FavFolders {
                    query: folder_query,
                },
            })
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
            let mut parts = cursor.unwrap_or("").splitn(3, ':');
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
                kind: BrowseKind::History,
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
