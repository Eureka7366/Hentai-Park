//! 播放跳转入口。
//!
//! 播放器的地址永远指向这里，这里只回一条跳转：正文是空的，之后的每一个字节
//! 都由用户的浏览器直接向源站取。这个文件里没有任何读取媒体内容的代码。

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Json,
};
use http::{header, HeaderMap, HeaderValue, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    client_class,
    extract::{ApiPath, ApiQuery},
    visible_item, ApiError, Visible,
};
use crate::{
    model::{ClientClass, Way},
    play::{self, PlayError, Recheck},
    state::AppState,
    store::play::{bump, Counter},
};

use crate::open::MAX_EPISODE_CHARS;

#[derive(Debug, Deserialize)]
pub struct PlayParams {
    client: Option<String>,
    /// 分集编号，不带就是第一集。
    episode: Option<String>,
    /// 清晰度上限，例如 720。
    q: Option<i32>,
    line: Option<usize>,
}

/// 只有“已准入的源 + 这类浏览器测过可以直连”的视频和音频能走到这里。
async fn playable(
    state: &AppState,
    id: i64,
    class: ClientClass,
    episode: &str,
) -> Result<Visible, ApiError> {
    let visible = visible_item(state, id, class).await?;
    if !matches!(
        visible.item.media_kind.as_str(),
        "video" | "voice" | "article"
    ) {
        return Err(ApiError::not_found());
    }
    if visible.way != Way::Direct {
        return Err(ApiError::conflict(
            "not_direct",
            "这类浏览器上不能直接播放这个源的内容",
        ));
    }
    if visible.item.media_kind == "article" {
        let article = crate::article::fetch(state, &visible.item)
            .await
            .map_err(super::open::article_error)?;
        if !article.blocks.iter().any(|block| {
            matches!(block,
                crate::article::Block::Video { id, .. } if id == episode
            )
        }) {
            return Err(ApiError::not_found());
        }
    }
    Ok(visible)
}

fn episode(params: &PlayParams) -> Result<&str, ApiError> {
    let episode = params.episode.as_deref().unwrap_or(play::DEFAULT_EPISODE);
    if episode.chars().count() > MAX_EPISODE_CHARS {
        return Err(ApiError::bad_request("episode 太长"));
    }
    Ok(episode)
}

async fn count(state: &AppState, source: &str, class: ClientClass, counter: Counter) {
    if let Err(error) = bump(&state.db, source, class, counter).await {
        tracing::warn!(%error, source, "播放计数没有记上");
    }
}

fn play_error(error: PlayError) -> ApiError {
    match error {
        PlayError::NoLines => {
            ApiError::upstream("no_direct_line", "源站这次没有给出可以直连的播放地址")
        }
        PlayError::Host(error) => {
            tracing::info!(code = %error.code, "向源站取播放地址失败");
            ApiError::upstream("upstream_failed", "向源站取播放地址失败")
        }
        PlayError::Database(error) => error.into(),
    }
}

/// `GET /media/play/{id}`：回一条指向源站地址的跳转。
pub async fn play(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<PlayParams>,
) -> Result<Response, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let episode = episode(&params)?;
    let visible = playable(&state, id, class, episode).await?;
    let source = visible.item.source_key.as_str();
    let resolved = match play::resolve(&state, &visible.item, episode).await {
        Ok(resolved) => resolved,
        Err(error) => {
            if !matches!(error, PlayError::Database(_)) {
                count(&state, source, class, Counter::ResolveErrors).await;
            }
            return Err(play_error(error));
        }
    };
    // 缓存里的地址在交出去之前再过一遍地址规则。
    let target = match params.line {
        Some(index) => resolved.lines.get(index),
        None => play::pick_line(&resolved.lines, params.q),
    }
    .and_then(|line| state.url_policy.check(&line.url))
    .and_then(|url| HeaderValue::from_str(url.as_str()).ok())
    .ok_or_else(|| play_error(PlayError::NoLines))?;
    count(&state, source, class, Counter::Redirects).await;
    Ok(redirect(target))
}

/// 一条没有正文的跳转。
pub(super) fn redirect(target: HeaderValue) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, target)]).into_response()
}

/// `POST /media/check/{id}`：播放器上报“这条地址播不了”。作废缓存，向源站重新取一次；
/// 短时间内的重复上报不会重复打扰源站。
pub async fn check(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiQuery(params): ApiQuery<PlayParams>,
) -> Result<Json<Value>, ApiError> {
    let class = client_class(params.client.as_deref(), &headers)?;
    let episode = episode(&params)?;
    let visible = playable(&state, id, class, episode).await?;
    let source = visible.item.source_key.as_str();
    count(&state, source, class, Counter::Failures).await;
    if visible.item.assembled {
        // 靠浏览器拼清单的作品：作废地址表，下一次播放时重新读清单。刚取的不动。
        let cooldown = state.settings.recheck_cooldown.as_secs_f64();
        let dropped = crate::store::play::delete_segments(&state.db, id, episode, cooldown).await?;
        return Ok(Json(json!({
            "status": if dropped { "refreshed" } else { "too_soon" },
        })));
    }
    match play::recheck(&state, &visible.item, episode).await {
        Ok(Recheck::TooSoon) => Ok(Json(json!({"status": "too_soon"}))),
        Ok(Recheck::Refreshed(resolved)) => Ok(Json(json!({
            "status": "refreshed",
            "lines": resolved.lines.len(),
        }))),
        Err(PlayError::NoLines) => {
            count(&state, source, class, Counter::ResolveErrors).await;
            Ok(Json(json!({"status": "unavailable"})))
        }
        Err(error @ PlayError::Host(_)) => {
            count(&state, source, class, Counter::ResolveErrors).await;
            Err(play_error(error))
        }
        Err(error) => Err(play_error(error)),
    }
}
