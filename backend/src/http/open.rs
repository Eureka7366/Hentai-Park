//! 打开一条作品：它在当前浏览器上怎么看，以及看的时候需要的地址。
//!
//! 三种看法：能直接播（或直接显示）的用我们自己的播放器和阅读器，浏览器直连源站
//! （小说正文和封面小图例外：它们是文字和很小的图片，由后台发）；
//! 不能的嵌入源站的播放页；再不行只给源站的页面地址，去源站看。哪一种由能力表决定，
//! 这里不做任何“试试中转”的回退。

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Json,
};
use http::{header, HeaderMap};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    client_class,
    extract::{ApiPath, ApiQuery},
    public::tile,
    visible_item, ApiError,
};
use crate::{
    model::Way,
    open::{self, OpenError},
    play::{self, PlayError},
    state::AppState,
    store::play::{bump, Counter},
    thumbs,
};

const MAX_EPISODE_CHARS: usize = 200;

#[derive(Debug, Deserialize)]
pub struct OpenParams {
    client: Option<String>,
    /// 分集编号，不带就是第一集。
    episode: Option<String>,
}

/// `GET /api/v1/items/{id}/open`
pub async fn open_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<OpenParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let episode = params.episode.as_deref().unwrap_or_default();
    if episode.chars().count() > MAX_EPISODE_CHARS {
        return Err(ApiError::bad_request("episode 太长"));
    }
    let visible = visible_item(&state, id, class).await?;
    let item = &visible.item;
    let mut body = tile(
        &state,
        item,
        visible.way,
        &visible.confidence,
        visible.cover_direct,
    );

    // 详情取不到不挡路：照样能播，只是没有简介、选集和源站链接。
    let detail = match open::detail(&state, item).await {
        Ok(detail) => Some(detail),
        Err(OpenError::Database(error)) => return Err(error.into()),
        Err(error) => {
            tracing::info!(source = %item.source_key, %error, "向源站取作品详情失败");
            None
        }
    };
    let source_url = detail
        .as_ref()
        .map(|detail| detail.page_url.as_str())
        .filter(|url| !url.is_empty());
    body["description"] = json!(detail
        .as_ref()
        .map(|detail| detail.description.as_str())
        .unwrap_or_default());
    body["episodes"] = json!(detail
        .as_ref()
        .map(|detail| detail.chapters.0.as_slice())
        .unwrap_or_default());
    body["source_url"] = json!(source_url);

    let episode_query = if episode.is_empty() {
        String::new()
    } else {
        format!("?episode={}", percent_encode(episode))
    };
    body["watch"] = match (visible.way, item.media_kind.as_str()) {
        (Way::Direct, "video" | "voice") => {
            match play::resolve(&state, item, episode).await {
                Ok(resolved) => {
                    let line = play::pick_line(&resolved.lines, None);
                    let mut qualities: Vec<i32> = resolved
                        .lines
                        .iter()
                        .map(|line| line.quality)
                        .filter(|quality| *quality > 0)
                        .collect();
                    qualities.sort_unstable_by(|a, b| b.cmp(a));
                    qualities.dedup();
                    json!({
                        "way": "direct",
                        "play_url": format!("/media/play/{}{episode_query}", item.id),
                        "report_url": format!("/media/check/{}{episode_query}", item.id),
                        // 播放器据此决定用不用 HLS 库；地址本身只通过跳转入口给。
                        "format": line.map(|line| line.format),
                        "qualities": qualities,
                    })
                }
                Err(PlayError::Database(error)) => return Err(error.into()),
                Err(error) => {
                    if let Err(error) =
                        bump(&state.db, &item.source_key, class, Counter::ResolveErrors).await
                    {
                        tracing::warn!(%error, "播放计数没有记上");
                    }
                    json!({
                        "way": "direct",
                        "error": match error {
                            PlayError::NoLines => "no_direct_line",
                            _ => "upstream_failed",
                        },
                    })
                }
            }
        }
        (Way::Direct, "novel") => json!({
            "way": "direct",
            "text_url": format!("/api/v1/items/{}/text", item.id),
        }),
        (Way::Direct, _) => json!({
            "way": "direct",
            "pages_url": format!("/api/v1/items/{}/pages", item.id),
        }),
        (Way::Embed, _) => {
            match open::embed_url(&state, item, visible.embed_template.as_deref(), episode).await {
                Some(url) => json!({"way": "embed", "url": url}),
                // 这次拿不到嵌入页，就退到去源站看。
                None => json!({"way": "external", "url": source_url}),
            }
        }
        _ => json!({"way": "external", "url": source_url}),
    };
    Ok(Json(body))
}

#[derive(Debug, Deserialize)]
pub struct PagesParams {
    client: Option<String>,
    /// 第几话的编号，不带就是第一话。
    chapter: Option<String>,
}

/// `GET /api/v1/items/{id}/pages`：漫画一话的图片地址清单。
/// 只有地址：图片由浏览器直接向源站取。
pub async fn pages(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<PagesParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let chapter = params.chapter.as_deref().unwrap_or_default();
    if chapter.chars().count() > MAX_EPISODE_CHARS {
        return Err(ApiError::bad_request("chapter 太长"));
    }
    let visible = visible_item(&state, id, class).await?;
    if visible.item.media_kind != "comic" {
        return Err(ApiError::not_found());
    }
    if visible.way != Way::Direct {
        return Err(ApiError::conflict(
            "not_direct",
            "这类浏览器上不能直接显示这个源的图片",
        ));
    }
    match open::pages(&state, &visible.item, chapter).await {
        Ok(pages) => Ok(Json(json!({
            "chapter": pages.chapter,
            "pages": pages.pages,
        }))),
        Err(OpenError::Database(error)) => Err(error.into()),
        Err(OpenError::Unsupported) => Err(ApiError::conflict(
            "not_displayable",
            "这个源的图片需要还原处理，浏览器里直接看不了",
        )),
        Err(OpenError::NoText | OpenError::Blocked) => Err(ApiError::not_found()),
        Err(OpenError::NoPages) => Err(ApiError::upstream(
            "no_direct_page",
            "源站这次没有给出可以直连的图片地址",
        )),
        Err(OpenError::Host(error)) => {
            tracing::info!(code = %error.code, "向源站取图片地址失败");
            Err(ApiError::upstream(
                "upstream_failed",
                "向源站取图片地址失败",
            ))
        }
    }
}

/// `GET /api/v1/items/{id}/text`：小说一章的正文，一段一段的纯文字。
/// 正文由后台向源站取来并存下，所有人共用。
pub async fn text(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<PagesParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let chapter = params.chapter.as_deref().unwrap_or_default();
    if chapter.chars().count() > MAX_EPISODE_CHARS {
        return Err(ApiError::bad_request("chapter 太长"));
    }
    let visible = visible_item(&state, id, class).await?;
    if visible.item.media_kind != "novel" || visible.way != Way::Direct {
        return Err(ApiError::not_found());
    }
    match open::text(&state, &visible.item, chapter).await {
        Ok(row) => Ok(Json(json!({
            "chapter": row.chapter,
            "title": row.title,
            "paragraphs": row.paragraphs.0,
            "truncated": row.truncated,
        }))),
        Err(OpenError::Database(error)) => Err(error.into()),
        Err(OpenError::Blocked) => Err(ApiError::not_found()),
        Err(OpenError::Host(error)) => {
            tracing::info!(code = %error.code, "向源站取正文失败");
            Err(ApiError::upstream("upstream_failed", "向源站取正文失败"))
        }
        Err(_) => Err(ApiError::upstream("no_text", "源站这次没有给出正文")),
    }
}

/// `GET /thumb/{id}`：后台存的封面小图。只有重新压过的小 JPEG，见 [`crate::thumbs`]。
pub async fn thumb(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> Result<Response, ApiError> {
    let bytes = thumbs::read(&state, id)
        .await
        .ok_or_else(ApiError::not_found)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            // 地址里带着版本号，封面换了地址就变，所以可以放心长期缓存，少发一次是一次。
            (header::CACHE_CONTROL, "public, max-age=2592000, immutable"),
        ],
        bytes,
    )
        .into_response())
}

/// 查询串里的值：除字母、数字和 `-._~` 外一律写成 %XX。
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_ids_are_safe_in_a_query_string() {
        assert_eq!(percent_encode("ep-1_a.b~c"), "ep-1_a.b~c");
        assert_eq!(percent_encode("第 1&2"), "%E7%AC%AC%201%262");
    }
}
