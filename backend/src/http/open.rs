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
    article::{self, Block},
    model::Way,
    open::{self, OpenError},
    play::{self, PlayError},
    segments::{self, SegmentsError},
    state::AppState,
    store::play::{bump, Counter},
    thumbs,
};

use crate::open::MAX_EPISODE_CHARS;
const MAX_READING_CHAPTER_CHARS: usize = 200;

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

    if item.media_kind == "article" {
        let article = article::fetch(&state, item).await.map_err(article_error)?;
        let blocks: Vec<Value> = article
            .blocks
            .into_iter()
            .map(|block| match block {
                Block::Text(text) => json!({"type":"text","text":text}),
                Block::Image(url) => json!({"type":"image","url":url}),
                Block::Video {
                    id: episode,
                    preview,
                } => json!({
                    "type":"video",
                    "play_url":format!("/media/play/{id}?episode={}", percent_encode(&episode)),
                    "report_url":format!("/media/check/{id}?episode={}", percent_encode(&episode)),
                    "preview":preview,
                }),
            })
            .collect();
        if !article.title.is_empty() {
            body["title"] = json!(article.title);
        }
        body["description"] = json!("");
        body["episodes"] = json!([]);
        body["source_url"] = json!(article.page_url);
        body["watch"] = json!({"way":"direct","blocks":blocks,"truncated":article.truncated});
        return Ok(Json(body));
    }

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
        .filter(|url| !url.is_empty())
        .or(Some(item.landing_url.as_str()))
        .and_then(|url| state.url_policy.check(url))
        .map(String::from);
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
    // 只有用户选择播放器时才载入第三方页面。未通过验证的作品页仅作手动备选。
    let mut primary_frame = None;
    let mut frames = Vec::new();
    if !item.frame_blocked && matches!(item.media_kind.as_str(), "video" | "voice") {
        if episode.is_empty() {
            frames.extend(visible.verified_embed.clone());
        }
        // 只用实际目录里的分集生成播放器地址，不能把请求参数当成 URL。
        let frame_episode = detail
            .as_ref()
            .and_then(|d| {
                d.chapters
                    .0
                    .iter()
                    .find(|c| episode.is_empty() || episode == c.id)
            })
            .map(|c| c.id.as_str())
            .unwrap_or_default();
        if visible.embed_template.as_deref() == Some("{page}") {
            if frames.is_empty() {
                frames.extend(source_url.clone());
            }
            // 源站整页已有自己的目录，站内选集不会改变该页面。
            if visible.way == Way::Embed {
                body["episodes"] = json!([]);
            }
        } else if visible.way != Way::Direct || visible.embed_template.is_some() {
            if let Some(url) = open::embed_url(
                &state,
                item,
                visible.embed_template.as_deref(),
                frame_episode,
            )
            .await
            {
                if !frames.contains(&url) {
                    frames.push(url);
                }
            }
        }
        primary_frame = frames.first().cloned();
        if let Some(url) = &source_url {
            if !frames.contains(url) {
                frames.push(url.clone());
            }
        }
        body["frames"] = json!(frames);
        // 嵌入页用哪一档沙箱：和检查时用的是同一档。
        body["frame_mode"] = json!(visible.embed_mode);
    }
    body["watch"] = match (visible.way, item.media_kind.as_str()) {
        // 靠浏览器拼清单的作品：给地址表的入口。地址表在播放时才取，这里不碰源站。
        (Way::Direct, "video" | "voice") if item.assembled => json!({
            "way": "direct",
            "play_url": format!("/api/v1/items/{}/segments{episode_query}", item.id),
            "report_url": format!("/media/check/{}{episode_query}", item.id),
            "format": "hls",
            "qualities": [],
        }),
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
                    let sep = if episode_query.is_empty() { '?' } else { '&' };
                    body["alternatives"] =
                        json!(resolved.lines.iter().enumerate()
                        .filter(|(_, other)| line.is_none_or(|primary| primary.url != other.url))
                        .take(8).map(|(index, other)| json!({
                            "url":format!("/media/play/{}{episode_query}{sep}line={index}",item.id),
                            "format":other.format, "quality":other.quality
                        })).collect::<Vec<_>>());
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
            match primary_frame {
                Some(url) => json!({"way": "embed", "url": url}),
                // 这次拿不到嵌入页，就退到去源站看。
                None => json!({"way": "external", "url": source_url}),
            }
        }
        _ => json!({"way": "external", "url": source_url}),
    };
    Ok(Json(body))
}

pub(super) fn article_error(error: OpenError) -> ApiError {
    match error {
        OpenError::Blocked => ApiError::not_found(),
        OpenError::Database(error) => error.into(),
        _ => ApiError::upstream("article_unavailable", "暂时无法读取源站文章"),
    }
}

#[derive(Debug, Deserialize)]
pub struct PagesParams {
    #[serde(default)]
    count_only: bool,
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
    if chapter.chars().count() > MAX_READING_CHAPTER_CHARS {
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
    if params.count_only && !chapter.is_empty() {
        return Err(ApiError::bad_request("查作品张数时不能指定章节"));
    }
    let result = if params.count_only {
        open::page_count(&state, &visible.item)
            .await
            .map(|count| json!({"page_count": count}))
    } else {
        open::pages(&state, &visible.item, chapter)
            .await
            .map(|pages| {
                json!({
                    "chapter": pages.chapter,
                    "pages": pages.pages,
                })
            })
    };
    match result {
        Ok(data) => Ok(Json(data)),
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
    if chapter.chars().count() > MAX_READING_CHAPTER_CHARS {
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

#[derive(Debug, Deserialize)]
pub struct SegmentsParams {
    client: Option<String>,
    /// 分集编号，不带就是第一集。
    episode: Option<String>,
}

/// `GET /api/v1/items/{id}/segments`：一集的分片地址表。
/// 只有地址和时长：浏览器自己拼出清单，分片由它直接向源站取。
/// 只对运营方打开了拼装、并且探针测出分片能直连的源开放。
pub async fn segments(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<SegmentsParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let episode = params.episode.as_deref().unwrap_or(play::DEFAULT_EPISODE);
    if episode.chars().count() > MAX_EPISODE_CHARS {
        return Err(ApiError::bad_request("episode 太长"));
    }
    let visible = visible_item(&state, id, class).await?;
    if !visible.item.assembled || visible.way != Way::Direct {
        return Err(ApiError::not_found());
    }
    let source = visible.item.source_key.as_str();
    match segments::resolve(&state, &visible.item, episode).await {
        Ok(body) => {
            if let Err(error) = bump(&state.db, source, class, Counter::Redirects).await {
                tracing::warn!(%error, "播放计数没有记上");
            }
            Ok(Json(body))
        }
        Err(SegmentsError::Database(error)) => Err(error.into()),
        Err(error) => {
            if let Err(error) = bump(&state.db, source, class, Counter::ResolveErrors).await {
                tracing::warn!(%error, "播放计数没有记上");
            }
            Err(match error {
                SegmentsError::NoLines => {
                    ApiError::upstream("no_direct_line", "源站这次没有给出可以拼装的播放清单")
                }
                SegmentsError::Rejected(code) => {
                    tracing::info!(source, code, "播放清单拼不出来");
                    ApiError::upstream("not_assemblable", "这条内容的播放清单拼不出来")
                }
                SegmentsError::Host(error) => {
                    tracing::info!(code = %error.code, "向源站读播放清单失败");
                    ApiError::upstream("upstream_failed", "向源站读播放清单失败")
                }
                SegmentsError::Database(_) => ApiError::internal(),
            })
        }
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
