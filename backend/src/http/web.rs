//! 前端页面和它的脚本、样式。内容在启动时读进内存，这里只是把它们发出去。

use axum::{
    extract::State,
    response::{IntoResponse, Response},
};
use http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};

use super::{extract::ApiPath, ApiError};
use crate::{state::AppState, web::WebFile};

/// 首页。页面是固定的，不含任何用户数据。
pub async fn index(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let app = state.web().ok_or_else(ApiError::not_found)?;
    let sources = state.url_policy.csp_sources();
    // 图片、视频、音频和嵌入页都由浏览器直接向源站取，所以这几项放开到 https；
    // 脚本和样式只能来自我们自己。blob: 给 HLS 播放库用（它在浏览器里拼分片）。
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; \
         img-src 'self' {sources}; media-src 'self' blob: {sources}; frame-src {sources}; \
         connect-src 'self' {sources}; worker-src 'self' blob:; manifest-src 'self'; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    let mut response = serve(&app.index, &headers);
    let extra = [
        (header::CONTENT_SECURITY_POLICY, policy.as_str()),
        // 向源站取内容时不带来路：这也是直连检查时的条件。
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            HeaderName::from_static("permissions-policy"),
            "camera=(), microphone=(), geolocation=(), payment=()",
        ),
    ];
    for (name, value) in extra {
        if let Ok(value) = HeaderValue::from_str(value) {
            response.headers_mut().insert(name, value);
        }
    }
    Ok(response)
}

/// `GET /assets/{file}`：构建出来的脚本和样式，文件名里带内容摘要。
pub async fn asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(name): ApiPath<String>,
) -> Result<Response, ApiError> {
    let app = state.web().ok_or_else(ApiError::not_found)?;
    let file = app
        .get(&format!("assets/{name}"))
        .ok_or_else(ApiError::not_found)?;
    Ok(serve(file, &headers))
}

pub async fn manifest(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    root_file(&state, "manifest.webmanifest", &headers)
}

pub async fn icon(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    root_file(&state, "icon.svg", &headers)
}

fn root_file(state: &AppState, name: &str, headers: &HeaderMap) -> Result<Response, ApiError> {
    let app = state.web().ok_or_else(ApiError::not_found)?;
    Ok(serve(
        app.get(name).ok_or_else(ApiError::not_found)?,
        headers,
    ))
}

fn serve(file: &WebFile, request: &HeaderMap) -> Response {
    let cache = if file.immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let unchanged = request
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(',').any(|tag| tag.trim() == file.etag));
    let common = [
        (header::CACHE_CONTROL, cache.to_owned()),
        (header::ETAG, file.etag.clone()),
    ];
    if unchanged {
        return (StatusCode::NOT_MODIFIED, common).into_response();
    }
    (
        common,
        [
            (header::CONTENT_TYPE, file.content_type),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        file.body.clone(),
    )
        .into_response()
}
