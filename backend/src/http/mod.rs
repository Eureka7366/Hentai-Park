//! 接口层。所有路由登记在 [`route_table`] 里，每条都声明它发哪一类内容；
//! 整个应用最外层是出口检查。

pub mod admin;
pub mod extract;
pub mod media;
pub mod open;
pub mod probe;
pub mod public;
pub mod recommend;
pub mod web;

use std::{any::Any, time::Duration};

use axum::{
    extract::{DefaultBodyLimit, FromRequestParts},
    http::request::Parts,
    middleware,
    response::{IntoResponse, Response},
    routing::{get, patch, post, MethodRouter},
    Json, Router,
};
use http::{header, HeaderMap, Method, StatusCode};
use serde_json::json;
use tower_http::{catch_panic::CatchPanicLayer, timeout::TimeoutLayer};

use crate::{
    egress::{self, EgressClass},
    model::{ClientClass, Part, SourceStatus, Way},
    state::AppState,
    store::{self, items::ItemRow},
};

/// 请求正文的上限。后台不接收上传。
const MAX_REQUEST_BYTES: usize = 256 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

/// 谁可以调用一条路由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// 所有用户。
    Public,
    /// 持有某次检查口令的设备。
    ProbeToken,
    /// 持有管理口令的运营人员和工具。
    Admin,
}

/// 一条路由：方法、路径、它发出的内容类别、谁能调用。
pub struct Route {
    pub method: Method,
    pub path: &'static str,
    pub class: EgressClass,
    pub access: Access,
    handler: MethodRouter<AppState>,
}

impl Route {
    pub fn new(
        method: Method,
        path: &'static str,
        class: EgressClass,
        access: Access,
        handler: MethodRouter<AppState>,
    ) -> Self {
        Self {
            method,
            path,
            class,
            access,
            handler,
        }
    }
}

/// 后台的全部路由。新增接口必须登记在这里并声明内容类别。
pub fn route_table() -> Vec<Route> {
    use Access::{Admin, ProbeToken, Public};
    use EgressClass::{Asset, Json, Page, Redirect, Text, Thumbnail};
    let route = Route::new;
    vec![
        route(Method::GET, "/", Page, Public, get(web::index)),
        route(
            Method::GET,
            "/assets/{file}",
            Asset,
            Public,
            get(web::asset),
        ),
        route(
            Method::GET,
            "/manifest.webmanifest",
            Asset,
            Public,
            get(web::manifest),
        ),
        route(Method::GET, "/icon.svg", Asset, Public, get(web::icon)),
        route(Method::GET, "/healthz", Json, Public, get(public::healthz)),
        route(Method::GET, "/readyz", Json, Public, get(public::readyz)),
        route(Method::GET, "/api/v1/feed", Json, Public, get(public::feed)),
        route(
            Method::GET,
            "/api/v1/items/{id}",
            Json,
            Public,
            get(public::item),
        ),
        route(
            Method::GET,
            "/api/v1/items/{id}/open",
            Json,
            Public,
            get(open::open_item),
        ),
        route(
            Method::GET,
            "/api/v1/items/{id}/pages",
            Json,
            Public,
            get(open::pages),
        ),
        route(
            Method::GET,
            "/api/v1/items/{id}/text",
            Json,
            Public,
            get(open::text),
        ),
        route(
            Method::GET,
            "/api/v1/items/{id}/segments",
            Json,
            Public,
            get(open::segments),
        ),
        route(
            Method::GET,
            "/thumb/{id}",
            Thumbnail,
            Public,
            get(open::thumb),
        ),
        route(
            Method::POST,
            "/api/v1/items/lookup",
            Json,
            Public,
            post(recommend::lookup),
        ),
        route(
            Method::POST,
            "/api/v1/recommend",
            Json,
            Public,
            post(recommend::recommend),
        ),
        route(
            Method::GET,
            "/api/v1/search",
            Json,
            Public,
            get(recommend::search),
        ),
        route(
            Method::GET,
            "/api/v1/catalog",
            Json,
            Public,
            get(recommend::catalog),
        ),
        route(
            Method::POST,
            "/api/v1/events",
            Json,
            Public,
            post(recommend::events),
        ),
        route(
            Method::GET,
            "/media/play/{id}",
            Redirect,
            Public,
            get(media::play),
        ),
        route(
            Method::POST,
            "/media/check/{id}",
            Json,
            Public,
            post(media::check),
        ),
        route(Method::GET, "/probe", Page, Public, get(probe::page)),
        route(
            Method::GET,
            "/probe/probe.js",
            Asset,
            Public,
            get(probe::script),
        ),
        route(
            Method::GET,
            "/probe/probe.css",
            Asset,
            Public,
            get(probe::style),
        ),
        route(
            Method::GET,
            "/probe/r/{run}/{sample}",
            Redirect,
            ProbeToken,
            get(probe::entry),
        ),
        route(
            Method::GET,
            "/api/v1/probe/runs/{id}",
            Json,
            ProbeToken,
            get(probe::run),
        ),
        route(
            Method::POST,
            "/api/v1/probe/runs/{id}/results",
            Json,
            ProbeToken,
            post(probe::results),
        ),
        route(
            Method::POST,
            "/api/v1/probe/runs/{id}/network",
            Json,
            ProbeToken,
            post(probe::network),
        ),
        route(Method::GET, "/metrics", Text, Admin, get(admin::metrics)),
        route(
            Method::GET,
            "/api/v1/admin/egress",
            Json,
            Admin,
            get(admin::egress),
        ),
        route(
            Method::GET,
            "/api/v1/admin/summary",
            Json,
            Admin,
            get(admin::summary),
        ),
        route(
            Method::GET,
            "/api/v1/admin/sources",
            Json,
            Admin,
            get(admin::sources),
        ),
        route(
            Method::GET,
            "/api/v1/admin/sources/{key}",
            Json,
            Admin,
            get(admin::source),
        ),
        route(
            Method::PATCH,
            "/api/v1/admin/sources/{key}",
            Json,
            Admin,
            patch(admin::update_source),
        ),
        route(
            Method::POST,
            "/api/v1/admin/sources/{key}/crawl",
            Json,
            Admin,
            post(admin::crawl),
        ),
        route(
            Method::POST,
            "/api/v1/admin/sources/{key}/thumbnails",
            Json,
            Admin,
            post(admin::thumbnails),
        ),
        route(
            Method::POST,
            "/api/v1/admin/sources/{key}/vision",
            Json,
            Admin,
            post(admin::vision),
        ),
        route(
            Method::POST,
            "/api/v1/admin/sources/{key}/probe-runs",
            Json,
            Admin,
            post(admin::create_probe_run),
        ),
        route(
            Method::POST,
            "/api/v1/admin/sources/{key}/status",
            Json,
            Admin,
            post(admin::set_status),
        ),
        route(
            Method::GET,
            "/api/v1/admin/probe-runs/{id}",
            Json,
            Admin,
            get(admin::probe_run),
        ),
        route(
            Method::POST,
            "/api/v1/admin/probe-runs/{id}/evaluate",
            Json,
            Admin,
            post(admin::evaluate),
        ),
    ]
}

/// 组装应用。
pub fn build_router(state: AppState) -> Router {
    build_router_with(state, Vec::new())
}

/// 组装应用，并挂上额外的路由。额外路由只在测试里使用：
/// 用故意违规的路由验证出口检查对整个应用生效。
#[doc(hidden)]
pub fn build_router_with(state: AppState, extra: Vec<Route>) -> Router {
    let mut router = Router::new();
    for route in route_table().into_iter().chain(extra) {
        router = router.route(
            route.path,
            route
                .handler
                .layer(middleware::map_response(egress::tag(route.class))),
        );
    }
    router
        .fallback(not_found)
        .with_state(state.clone())
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::GATEWAY_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(CatchPanicLayer::custom(panic_response))
        .layer(middleware::from_fn_with_state(
            state.gate.clone(),
            egress::enforce,
        ))
}

async fn not_found() -> ApiError {
    ApiError::not_found()
}

fn panic_response(_: Box<dyn Any + Send + 'static>) -> Response {
    tracing::error!("处理请求时发生了未预期的错误（panic）");
    ApiError::internal().into_response()
}

/// 接口错误。正文统一是 `{"error": {"code", "message"}}`。
#[derive(Clone, Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "没有这个内容")
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", "需要管理口令")
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn upstream(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, code, message)
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "后台出错了，稍后再试",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({"error": {"code": self.code, "message": self.message}})),
        )
            .into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        tracing::error!(%error, "数据库操作失败");
        Self::internal()
    }
}

/// 管理接口的门：请求头里要带 `Authorization: Bearer <管理口令>`。
/// 没有配置管理口令时，这些接口表现为不存在。
pub struct Admin;

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        if !state.admin_enabled() {
            return Err(ApiError::not_found());
        }
        let presented = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default();
        if state.admin_token_matches(presented) {
            Ok(Self)
        } else {
            Err(ApiError::unauthorized())
        }
    }
}

/// 请求来自哪类浏览器：前端用 `client` 参数明确告知，否则按 User-Agent 推断。
pub fn client_class(explicit: Option<&str>, headers: &HeaderMap) -> Result<ClientClass, ApiError> {
    match explicit {
        Some(text) => ClientClass::parse(text)
            .ok_or_else(|| ApiError::bad_request("client 只能是 ios、android 或 desktop")),
        None => Ok(ClientClass::from_user_agent(user_agent(headers))),
    }
}

pub fn user_agent(headers: &HeaderMap) -> &str {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// 一个对当前这类浏览器可见的作品。
pub struct Visible {
    pub item: ItemRow,
    /// 正片的看法，不会是 `hidden`。
    pub way: Way,
    pub confidence: String,
    /// 这类浏览器能直接向源站取封面。
    pub cover_direct: bool,
    pub embed_template: Option<String>,
    /// 嵌入页的沙箱档位：`strict` 或 `relaxed`。
    pub embed_mode: String,
    pub verified_embed: Option<String>,
}

/// 取一个对当前浏览器可见的作品：源已准入、正片有看法，并且有封面可以显示
/// （浏览器能直连，或者后台存了小图；小说可以没有封面）。规则与列表查询一致。
/// 其余情况一律当作不存在，不区分原因。
pub async fn visible_item(
    state: &AppState,
    id: i64,
    class: ClientClass,
) -> Result<Visible, ApiError> {
    let mut item = store::items::get(&state.db, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let source = store::sources::get(&state.db, &item.source_key)
        .await?
        .filter(|source| source.status() == SourceStatus::Admitted && source.eligible())
        .ok_or_else(ApiError::not_found)?;
    let part = Part::for_media_kind(&item.media_kind).ok_or_else(ApiError::not_found)?;
    let capabilities = store::sources::capabilities(&state.db, &item.source_key).await?;
    let find = |part: Part| {
        capabilities
            .iter()
            .find(|row| row.part == part.as_str() && row.client_class == class.as_str())
    };
    let cover_direct = find(Part::Cover).is_some_and(|row| row.way == Way::Direct.as_str());
    let body = find(part)
        .and_then(|row| Some((Way::parse(&row.way)?, row.confidence.clone())))
        .filter(|(way, _)| *way != Way::Hidden);
    if !item.flag.is_empty() {
        return Err(ApiError::not_found());
    }
    let playback: Option<(String, Option<String>)> =
        if matches!(item.media_kind.as_str(), "video" | "voice") && body.is_some() {
            sqlx::query_as(
                "select way,embed_url from recent_playback where item_id=$1 and client_class=$2",
            )
            .bind(id)
            .bind(class.as_str())
            .fetch_optional(&state.db)
            .await?
        } else {
            None
        };
    let body = body.map(|(way, confidence)| {
        (
            playback
                .as_ref()
                .and_then(|p| Way::parse(&p.0))
                .unwrap_or(way),
            if playback.is_some() {
                "reachable".to_owned()
            } else {
                confidence
            },
        )
    });
    item.assembled = playback.is_none()
        && matches!(item.media_kind.as_str(), "video" | "voice")
        && find(part).is_some_and(|row| row.way == "direct" && row.playlist_only);
    item.frame_blocked = playback.is_none()
        && find(part)
            .is_some_and(|row| row.way != "embed" && row.evidence.0["frame_blocked"] == true);
    let has_cover = matches!(item.media_kind.as_str(), "novel" | "article")
        || (!item.cover_url.is_empty() && (cover_direct || item.thumb_state == "ready"));
    match body {
        // 能直接播的视频可以没有封面：浏览器自己取开头几秒当封面。
        Some((way, confidence))
            if has_cover
                || (matches!(item.media_kind.as_str(), "video" | "voice")
                    && way == Way::Direct) =>
        {
            Ok(Visible {
                item,
                way,
                confidence,
                cover_direct,
                embed_template: source.embed_template,
                embed_mode: source.embed_mode,
                verified_embed: playback
                    .and_then(|p| p.1)
                    .and_then(|url| state.url_policy.check(&url))
                    .map(String::from),
            })
        }
        _ => Err(ApiError::not_found()),
    }
}
