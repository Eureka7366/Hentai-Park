//! 面向用户的接口：健康检查、推荐列表、单个作品。

use axum::{extract::State, Json};
use http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;

use super::{
    client_class,
    extract::{ApiPath, ApiQuery},
    visible_item, ApiError,
};
use crate::{
    model::{category_in_scope, Way},
    probe,
    state::AppState,
    store::{
        self,
        items::{FeedCursor, FeedQuery, ItemRow},
    },
};

const DEFAULT_PAGE: i64 = 30;
const MAX_PAGE: i64 = 60;

pub async fn healthz() -> Json<Value> {
    Json(json!({"status": "ok", "version": env!("CARGO_PKG_VERSION")}))
}

/// 能否接待请求：数据库连得上才算。
pub async fn readyz(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    sqlx::query_scalar::<_, i32>("select 1")
        .fetch_one(&state.db)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "就绪检查：数据库不可用");
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "not_ready",
                "数据库暂时不可用",
            )
        })?;
    Ok(Json(json!({"status": "ready"})))
}

#[derive(Debug, Deserialize)]
pub struct FeedParams {
    client: Option<String>,
    category: Option<String>,
    /// `1` 表示只要能在站内看的内容，不要“去源站看”。
    watchable: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

/// 推荐列表。第一期按最近抓到的时间倒序；只包含已准入的源里、当前这类浏览器看得到的作品。
pub async fn feed(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiQuery(params): ApiQuery<FeedParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let category = params
        .category
        .as_deref()
        .filter(|category| !category.is_empty());
    if let Some(category) = category {
        if !category_in_scope(category) {
            return Err(ApiError::bad_request("没有这个分类"));
        }
    }
    let cursor = match params.cursor.as_deref().filter(|cursor| !cursor.is_empty()) {
        Some(text) => Some(parse_cursor(text).ok_or_else(|| ApiError::bad_request("cursor 不对"))?),
        None => None,
    };
    let limit = params.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
    let rows = store::items::feed(
        &state.db,
        &FeedQuery {
            client_class: class,
            category,
            watchable_only: matches!(params.watchable.as_deref(), Some("1" | "true")),
            cursor,
            // 多取一条，用来判断还有没有下一页。
            limit: limit + 1,
        },
    )
    .await?;
    let has_more = rows.len() as i64 > limit;
    let page = &rows[..rows.len().min(limit as usize)];
    let next_cursor = page
        .last()
        .filter(|_| has_more)
        .map(|row| format_cursor(&row.item));
    let items: Vec<Value> = page
        .iter()
        .map(|row| {
            let way = Way::parse(&row.way).unwrap_or(Way::Hidden);
            tile(&state, &row.item, way, &row.confidence, row.cover_direct)
        })
        .collect();
    Ok(Json(json!({
        "client": class,
        "items": items,
        "next_cursor": next_cursor,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ItemParams {
    client: Option<String>,
}

/// 单个作品，以及它在当前这类浏览器上怎么看。
pub async fn item(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<ItemParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let visible = visible_item(&state, id, class).await?;
    let mut body = tile(
        &state,
        &visible.item,
        visible.way,
        &visible.confidence,
        visible.cover_direct,
    );
    if visible.way == Way::Embed {
        // 有地址模板的源可以直接给出嵌入页；靠插件现取的嵌入页在打开作品的流程里处理（第二期）。
        let url = visible.embed_template.as_deref().and_then(|template| {
            if template == "{page}" {
                return state.url_policy.check(&visible.item.landing_url);
            }
            probe::embed_url(template, &visible.item.source_item_id, &state.url_policy)
        });
        body["embed"] = json!({
            "url": visible.verified_embed.or_else(|| url.map(String::from)),
            "mode": visible.embed_mode,
        });
    }
    Ok(Json(body))
}

/// 封面地址：浏览器能直接向源站取的给源站地址；取不到、而后台存了小图的给小图地址；
/// 都没有就是空（小说会显示文字封面）。设置成“全部存小图”时，有小图就用小图。
pub(super) fn cover_url(state: &AppState, item: &ItemRow, cover_direct: bool) -> String {
    let stored = item.thumb_state == "ready";
    if stored && (state.settings.thumbs_all || !cover_direct) {
        // 带上生成时间：封面换了地址跟着变，所以小图可以让浏览器长期缓存。
        let version = item
            .thumb_tried_at
            .map(|at| at.unix_timestamp())
            .unwrap_or_default();
        format!("/thumb/{}?v={version}", item.id)
    } else if cover_direct {
        item.cover_url.clone()
    } else {
        String::new()
    }
}

/// 列表里的一格。封面见 [`cover_url`]；能直接播的给出跳转入口。
pub(super) fn tile(
    state: &AppState,
    item: &ItemRow,
    way: Way,
    confidence: &str,
    cover_direct: bool,
) -> Value {
    // 标题推断只用于本机兴趣学习，不替换作品自身的标签。
    let title = item.title.to_lowercase();
    let mut inferred: Vec<_> = state
        .tags
        .title_suggestions(&title)
        .filter(|term| !item.tags.iter().any(|tag| tag == term))
        .collect();
    inferred.sort_unstable();
    inferred.dedup();
    let mut tile = json!({
        "id": item.id,
        "kind": item.media_kind,
        "category": item.category,
        "source": item.source_key,
        "source_url": state.url_policy.check(&item.landing_url).map(String::from),
        "title": item.title,
        "subtitle": item.subtitle,
        "cover": {"url": cover_url(state, item, cover_direct), "aspect": item.cover_aspect},
        "duration_seconds": item.duration_seconds,
        "page_count": item.page_count.or(item.first_page_count),
        "language": item.language,
        "tags": item.tags,
        "title_tags": inferred,
        "source_tags": item.source_tags.0,
        "authors": item.authors.0,
        "orientation": item.orientation,
        "region": item.region,
        "skin": item.skin,
        "hot_rank": item.hot_rank,
        "way": way,
        "confidence": confidence,
    });
    if way == Way::External && matches!(item.media_kind.as_str(), "video" | "voice") {
        tile["can_try"] = json!(!item.frame_blocked);
    }
    if way == Way::Direct && matches!(item.media_kind.as_str(), "video" | "voice") {
        tile["play"] = json!({
            // 靠浏览器拼清单的作品给地址表的入口，其余给跳转入口。
            "url": if item.assembled {
                format!("/api/v1/items/{}/segments", item.id)
            } else {
                format!("/media/play/{}", item.id)
            },
            "report_url": format!("/media/check/{}", item.id),
        });
    }
    tile
}

fn format_cursor(item: &ItemRow) -> String {
    format!("{}.{}", item.last_seen_at.unix_timestamp_nanos(), item.id)
}

fn parse_cursor(text: &str) -> Option<FeedCursor> {
    let (nanos, id) = text.split_once('.')?;
    Some(FeedCursor {
        last_seen_at: OffsetDateTime::from_unix_timestamp_nanos(nanos.parse().ok()?).ok()?,
        id: id.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip() {
        let at = OffsetDateTime::from_unix_timestamp_nanos(1_800_000_000_123_456_000).unwrap();
        let cursor = parse_cursor(&format!("{}.{}", at.unix_timestamp_nanos(), 42)).unwrap();
        assert_eq!(
            cursor,
            FeedCursor {
                last_seen_at: at,
                id: 42
            }
        );
        for bad in [
            "",
            "1",
            "a.b",
            "1.",
            ".2",
            "99999999999999999999999999999999999999999.1",
        ] {
            assert!(parse_cursor(bad).is_none(), "不该接受 {bad:?}");
        }
    }
}
