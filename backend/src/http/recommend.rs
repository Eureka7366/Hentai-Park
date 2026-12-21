//! 推荐、搜索和目录接口。
//!
//! 画像由浏览器带上来，后台不存：这几个接口都是无状态的计算，谁也认不出谁。

use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use axum::{extract::State, Json};
use http::HeaderMap;
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;

use super::{
    client_class,
    extract::{ApiJson, ApiQuery},
    public::tile,
    ApiError,
};
use crate::{
    model::{category_in_scope, ClientClass, Way, FIRST_BATCH_CATEGORIES},
    recommend::{self, Candidate, Profile},
    state::AppState,
    store::{
        self,
        items::{CandidateQuery, CandidateRow, SearchQuery},
    },
    tags,
};

const DEFAULT_PAGE: usize = 30;
const MAX_PAGE: usize = 60;
/// 一次请求最多带多少个“已经见过”的编号。
const MAX_SEEN: usize = 600;
/// 画像里权重最高的这么多个标签用来找贴近兴趣的候选。
const LIKED_TAGS: usize = 12;
const MAX_QUERY_CHARS: usize = 64;
const MAX_SEARCH_OFFSET: i64 = 600;
const MAX_EVENT_IDS: usize = 64;
const MAX_LOOKUP_IDS: usize = 200;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RecommendBody {
    client: Option<String>,
    /// `grid`（格子）或 `swipe`（沉浸：只要能直接播的视频）。
    mode: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
    /// 这次会话里已经展示过的作品。
    seen: Vec<i64>,
    /// 用户在设置里关掉的分类。
    exclude_categories: Vec<String>,
    /// 只要能在站内看的，不要“去源站看”。
    watchable: bool,
    profile: Profile,
    /// 固定随机数，只在测试和排查时用。
    seed: Option<u64>,
}

/// `POST /api/v1/recommend`：按画像排一屏。
pub async fn recommend(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<RecommendBody>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(body.client.as_deref(), &headers)?;
    let swipe = match body.mode.as_deref() {
        None | Some("grid") => false,
        Some("swipe") => true,
        Some(_) => return Err(ApiError::bad_request("mode 只能是 grid 或 swipe")),
    };
    let category = body.category.as_deref().filter(|text| !text.is_empty());
    if category.is_some_and(|category| {
        !category_in_scope(category) && !matches!(category, "video" | "comic" | "voice")
    }) {
        return Err(ApiError::bad_request("没有这个分类"));
    }
    if body.seen.len() > MAX_SEEN {
        return Err(ApiError::bad_request("seen 太长"));
    }
    let limit = body.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
    let mut profile = body.profile.sanitized();
    // 旧画像里同义词可能分开记录，先合并到同一个兴趣权重。
    for (term, weight) in std::mem::take(&mut profile.tags) {
        if term.trim().is_empty() || term.chars().count() > MAX_QUERY_CHARS || term.contains('\0') {
            continue;
        }
        let key = state.tags.canonical_query(&term).unwrap_or(term);
        *profile.tags.entry(key).or_default() += weight;
    }
    for weight in profile.tags.values_mut() {
        *weight = weight.clamp(-10.0, 10.0);
    }
    let kind = category.filter(|key| matches!(*key, "video" | "comic" | "voice" | "novel"));
    let category = category.filter(|_| kind.is_none());
    let categories: Vec<String> = match category {
        Some(category) => vec![category.to_owned()],
        None => FIRST_BATCH_CATEGORIES
            .iter()
            .filter(|category| !body.exclude_categories.iter().any(|off| off == *category))
            .map(|category| category.to_string())
            .collect(),
    };
    let mut rng = match body.seed {
        Some(seed) => StdRng::seed_from_u64(seed),
        None => StdRng::from_rng(&mut rand::rng()),
    };
    let liked_tags = profile.liked_tags(LIKED_TAGS);
    // 召回只用最喜欢的词；排序还要匹配负反馈。每个兴趣只计一次。
    let terms: Vec<_> = profile
        .tags
        .keys()
        .map(|tag| {
            let mut words = vec![tag.to_lowercase()];
            words.extend(state.tags.query_aliases(tag).map(str::to_owned));
            words.sort();
            words.dedup();
            (tag, words)
        })
        .collect();
    let title_patterns: Vec<_> = terms
        .iter()
        .filter(|(tag, _)| liked_tags.contains(tag))
        .flat_map(|(_, words)| words.iter())
        .map(|word| format!("%{}%", escape_like(word)))
        .collect();
    // 选定分类时候选都来自它，取多一些；否则每个分类各取一点。
    let per_category = if category.is_some() { limit * 3 } else { limit } as i64;
    let rows = store::items::candidates(
        &state.db,
        &CandidateQuery {
            client_class: class,
            categories: &categories,
            seen: &body.seen,
            liked_tags: &liked_tags,
            title_patterns: &title_patterns,
            watchable_only: body.watchable,
            swipe_only: swipe,
            kind,
            hot: (per_category / 2).max(8),
            random: per_category,
            tagged: (per_category / 2).max(8),
            shuffle_from: rng.random::<f32>(),
        },
    )
    .await?;
    let mut ids = HashSet::new();
    let rows: Vec<CandidateRow> = rows
        .into_iter()
        .filter(|row| ids.insert(row.item.id))
        .collect();
    let now = OffsetDateTime::now_utc();
    let candidates: Vec<Candidate> = rows
        .iter()
        .map(|row| {
            let mut entry = candidate(row, now);
            let title = row.item.title.to_lowercase();
            for &(tag, ref words) in &terms {
                if !entry.tags.contains(tag) && words.iter().any(|word| title.contains(word)) {
                    entry.tags.push(tag.clone());
                }
            }
            entry
        })
        .collect();
    let page = recommend::recommend(&profile, &candidates, limit, category.is_some(), &mut rng);
    let items: Vec<Value> = page
        .picks
        .iter()
        .map(|pick| {
            let row = &rows[pick.index];
            let way = Way::parse(&row.way).unwrap_or(Way::Hidden);
            let mut tile = tile(&state, &row.item, way, &row.confidence, row.cover_direct);
            tile["why"] = json!(pick.why);
            tile
        })
        .collect();
    Ok(Json(json!({
        "client": class,
        "items": items,
        "explain": page.explain,
    })))
}

fn candidate(row: &CandidateRow, now: OffsetDateTime) -> Candidate {
    let days = |since: OffsetDateTime| ((now - since).as_seconds_f32() / 86_400.0).max(0.0);
    let item = &row.item;
    Candidate {
        id: item.id,
        category: item.category.clone(),
        kind: item.media_kind.clone(),
        source: item.source_key.clone(),
        tags: item.tags.clone(),
        region: item.region.clone(),
        skin: item.skin.clone(),
        orientation: item.orientation.clone(),
        hot_rank: item.hot_rank,
        hot_age_days: item.hot_seen_at.map(days).unwrap_or(0.0),
        opens: row.opens,
        likes: row.likes,
        age_days: days(item.first_seen_at),
    }
}

#[derive(Debug, Deserialize)]
pub struct SearchParams {
    q: Option<String>,
    client: Option<String>,
    category: Option<String>,
    offset: Option<i64>,
    limit: Option<i64>,
}

/// `GET /api/v1/search`：按标题和标签找。
pub async fn search(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiQuery(params): ApiQuery<SearchParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let text = params.q.as_deref().map(str::trim).unwrap_or_default();
    if text.is_empty() {
        return Err(ApiError::bad_request("缺少搜索词 q"));
    }
    if text.chars().count() > MAX_QUERY_CHARS {
        return Err(ApiError::bad_request("搜索词太长"));
    }
    let category = params.category.as_deref().filter(|text| !text.is_empty());
    if category.is_some_and(|category| {
        !category_in_scope(category) && !matches!(category, "video" | "comic" | "voice")
    }) {
        return Err(ApiError::bad_request("没有这个分类"));
    }
    let offset = params.offset.unwrap_or(0);
    if !(0..=MAX_SEARCH_OFFSET).contains(&offset) {
        return Err(ApiError::bad_request("offset 超出范围"));
    }
    let limit = params
        .limit
        .unwrap_or(DEFAULT_PAGE as i64)
        .clamp(1, MAX_PAGE as i64);
    // 搜的词也过一遍别名表：搜 big tits 和搜“巨乳”找到的是同一批。
    let mut wanted_tags = vec![tags::clean(text), text.to_owned()];
    wanted_tags.extend(state.tags.canonical_query(text));
    wanted_tags.dedup();
    let mut patterns = vec![format!("%{}%", escape_like(text))];
    patterns.extend(
        state
            .tags
            .query_aliases(text)
            .map(|alias| format!("%{}%", escape_like(alias))),
    );
    let rows = store::items::search(
        &state.db,
        &SearchQuery {
            client_class: class,
            patterns: &patterns,
            tags: &wanted_tags,
            category,
            offset,
            limit: limit + 1,
        },
    )
    .await?;
    let has_more = rows.len() as i64 > limit;
    let items: Vec<Value> = rows
        .iter()
        .take(limit as usize)
        .map(|row| {
            tile(
                &state,
                &row.item,
                Way::parse(&row.way).unwrap_or(Way::Hidden),
                &row.confidence,
                row.cover_direct,
            )
        })
        .collect();
    Ok(Json(json!({
        "client": class,
        "items": items,
        "next_offset": has_more.then_some(offset + limit),
    })))
}

/// LIKE 模式里的通配符按字面处理。
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct CatalogParams {
    client: Option<String>,
}

/// `GET /api/v1/catalog`：当前浏览器看得到内容的分类，和最常见的标签。
/// 结果在内存里放几分钟：它只随抓取和准入变化。
pub async fn catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiQuery(params): ApiQuery<CatalogParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let ttl = state.settings.catalog_ttl;
    let cached = state
        .catalog_cache
        .lock()
        .ok()
        .and_then(|cache| cache.get(class.as_str()).cloned())
        .filter(|(at, _)| at.elapsed() < ttl);
    if let Some((_, value)) = cached {
        return Ok(Json(value));
    }
    let value = build_catalog(&state, class).await?;
    if let Ok(mut cache) = state.catalog_cache.lock() {
        cache.insert(class.as_str(), (Instant::now(), value.clone()));
    }
    Ok(Json(value))
}

async fn build_catalog(state: &AppState, class: ClientClass) -> Result<Value, ApiError> {
    let counts = store::items::category_counts(&state.db, class).await?;
    // 按仓库大分类的固定顺序给，前端不用自己排。
    let categories: Vec<Value> = FIRST_BATCH_CATEGORIES
        .iter()
        .filter_map(|category| {
            counts
                .iter()
                .find(|(key, _)| key == category)
                .map(|(key, count)| json!({"key": key, "count": count}))
        })
        .collect();
    let tags: Vec<Value> = store::items::top_tags(&state.db, class, 60)
        .await?
        .into_iter()
        .map(|(tag, count)| json!({"tag": tag, "count": count}))
        .collect();
    let recent = store::items::suggestion_rows(&state.db, class).await?;
    let suggestions = search_suggestions(&state.tags, &recent);
    Ok(json!({"client": class, "categories": categories, "tags": tags, "suggestions": suggestions}))
}

/// 各分类独立统计。综合页优先展示在多种形态下都能搜到的词。
fn search_suggestions(
    book: &tags::TagBook,
    rows: &[store::items::SuggestionRow],
) -> HashMap<String, Vec<String>> {
    let mut counts: HashMap<&str, HashMap<String, usize>> = HashMap::new();
    let mut kinds: HashMap<String, HashSet<&str>> = HashMap::new();
    for row in rows {
        let title = row.title.to_lowercase();
        let terms: HashSet<_> = row
            .tags
            .iter()
            .map(String::as_str)
            .chain(book.title_suggestions(&title))
            .collect();
        for term in terms {
            kinds
                .entry(term.to_owned())
                .or_default()
                .insert(&row.media_kind);
            for key in ["all", row.category.as_str()].into_iter().chain(
                Some(row.media_kind.as_str())
                    .filter(|kind| matches!(*kind, "video" | "comic" | "voice")),
            ) {
                *counts
                    .entry(key)
                    .or_default()
                    .entry(term.to_owned())
                    .or_default() += 1;
            }
        }
    }
    let mut result = HashMap::new();
    for (key, entries) in counts {
        let mut ranked: Vec<_> = entries.into_iter().collect();
        ranked.sort_by_key(|(term, count)| {
            (
                std::cmp::Reverse(if key == "all" { kinds[term].len() } else { 0 }),
                std::cmp::Reverse(*count),
                term.clone(),
            )
        });
        result.insert(
            key.to_owned(),
            ranked.into_iter().take(40).map(|(term, _)| term).collect(),
        );
    }
    result
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct EventsBody {
    opens: Vec<i64>,
    likes: Vec<i64>,
    unlikes: Vec<i64>,
}

/// `POST /api/v1/events`：匿名地记一批打开和喜欢，只用来算站内热度。
/// 不带任何用户标识；浏览器开了无痕浏览时不会调用。
pub async fn events(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<EventsBody>,
) -> Result<Json<Value>, ApiError> {
    if [&body.opens, &body.likes, &body.unlikes]
        .iter()
        .any(|ids| ids.len() > MAX_EVENT_IDS)
    {
        return Err(ApiError::bad_request("一次最多报 64 条"));
    }
    if body.opens.is_empty() && body.likes.is_empty() && body.unlikes.is_empty() {
        return Ok(Json(json!({"status": "ok"})));
    }
    // 同一批里同一条只算一次。
    let unique = |ids: &[i64]| {
        let mut ids: Vec<i64> = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    store::items::bump_stats(
        &state.db,
        &unique(&body.opens),
        &unique(&body.likes),
        &unique(&body.unlikes),
    )
    .await?;
    Ok(Json(json!({"status": "ok"})))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LookupBody {
    client: Option<String>,
    ids: Vec<i64>,
}

/// `POST /api/v1/items/lookup`：按编号取一批卡片，给收藏和历史用。
/// 已经看不到的作品（源被停用、下架）不在结果里。
pub async fn lookup(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<LookupBody>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(body.client.as_deref(), &headers)?;
    if body.ids.len() > MAX_LOOKUP_IDS {
        return Err(ApiError::bad_request("一次最多取 200 条"));
    }
    let rows = store::items::visible_by_ids(&state.db, class, &body.ids).await?;
    // 按请求里的顺序给。
    let items: Vec<Value> = body
        .ids
        .iter()
        .filter_map(|id| {
            let row = rows.iter().find(|row| row.item.id == *id)?;
            Some(tile(
                &state,
                &row.item,
                Way::parse(&row.way).unwrap_or(Way::Hidden),
                &row.confidence,
                row.cover_direct,
            ))
        })
        .collect();
    Ok(Json(json!({"client": class, "items": items})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_wildcards_are_taken_literally() {
        assert_eq!(escape_like("100%_a\\b"), "100\\%\\_a\\\\b");
        assert_eq!(escape_like("普通"), "普通");
    }
}
