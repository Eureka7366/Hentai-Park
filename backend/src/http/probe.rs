//! 直连检查页和它用到的接口。
//!
//! 检查页在真实设备（或自动化浏览器）里打开，逐个去试样本地址能不能直连，再把看到的交回来。
//! 后台在这里只发页面、样本的地址和一条跳转，从不去取样本的内容。

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Json,
};
use http::{header, HeaderMap, HeaderValue, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{
    extract::{ApiJson, ApiPath, ApiQuery},
    media::redirect,
    user_agent, ApiError,
};
use crate::{
    model::{ClientClass, SampleKind},
    probe::{self, ProbeError, Submission, RUN_LIFETIME},
    state::AppState,
    store,
};

const PAGE: &str = include_str!("../../assets/probe/index.html");
const SCRIPT: &str = include_str!("../../assets/probe/probe.js");
const STYLE: &str = include_str!("../../assets/probe/probe.css");
/// 一次提交里最多带多少条结果。
const MAX_BATCH: usize = 64;

impl From<ProbeError> for ApiError {
    fn from(error: ProbeError) -> Self {
        let message = error.to_string();
        match error {
            ProbeError::UnknownSource | ProbeError::UnknownRun | ProbeError::UnknownSample => {
                Self::new(StatusCode::NOT_FOUND, "not_found", message)
            }
            ProbeError::Expired => Self::new(StatusCode::GONE, "expired", message),
            ProbeError::Invalid(_) => Self::bad_request(message),
            ProbeError::NotEligible(_) => Self::conflict("not_eligible", message),
            ProbeError::NoItems => Self::conflict("no_items", message),
            ProbeError::Stale => Self::conflict("stale", message),
            ProbeError::NoResults => Self::conflict("no_results", message),
            ProbeError::NotEvaluated => Self::conflict("not_evaluated", message),
            ProbeError::NothingWatchable => Self::conflict("nothing_watchable", message),
            ProbeError::NoSamples(notes) => {
                let notes: Vec<_> = notes.into_iter().take(8).collect();
                Self::upstream("no_samples", format!("{message}：{}", notes.join("；")))
            }
            ProbeError::Host(error) => {
                Self::upstream("upstream_failed", format!("调用插件失败（{}）", error.code))
            }
            ProbeError::Database(error) => error.into(),
        }
    }
}

/// 检查页。页面是固定的，不含任何检查数据；数据由页面凭链接里的口令去取。
pub async fn page(State(state): State<AppState>) -> Response {
    let sources = state.url_policy.csp_sources();
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; \
         img-src 'self' {sources}; media-src 'self' {sources}; frame-src {sources}; \
         connect-src 'self' {sources}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    let mut response = asset("text/html; charset=utf-8", PAGE);
    if let Ok(value) = HeaderValue::from_str(&policy) {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, value);
    }
    response
}

pub async fn script() -> Response {
    asset("text/javascript; charset=utf-8", SCRIPT)
}

pub async fn style() -> Response {
    asset("text/css; charset=utf-8", STYLE)
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct TokenParams {
    token: Option<String>,
}

async fn open(
    state: &AppState,
    id: Uuid,
    params: &TokenParams,
) -> Result<store::probe::RunRow, ApiError> {
    let token = params.token.as_deref().unwrap_or_default();
    Ok(probe::open_run(state, id, token).await?)
}

/// 一次检查的样本清单。
pub async fn run(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(params): ApiQuery<TokenParams>,
) -> Result<Json<Value>, ApiError> {
    let run = open(&state, id, &params).await?;
    let source = store::sources::get(&state.db, &run.source_key)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let samples: Vec<Value> = store::probe::samples(&state.db, run.id)
        .await?
        .into_iter()
        .map(|sample| {
            let through_entry =
                matches!(sample.kind(), Some(SampleKind::Video | SampleKind::Audio));
            json!({
                "id": sample.id,
                "item_id": sample.item_id,
                "kind": sample.kind,
                "format": sample.format,
                "url": sample.url,
                // 正式播放时地址是经跳转入口交给播放器的，检查时也照样走一遍。
                "entry_path": through_entry
                    .then(|| format!("/probe/r/{}/{}", run.id, sample.id)),
                "detail": sample.detail.0,
            })
        })
        .collect();
    Ok(Json(json!({
        "id": run.id,
        "source": {
            "key": source.key,
            "name": source.name,
            "kind": source.kind,
            "category": source.category,
            // 嵌入页按正式播放时的沙箱档位来检查。
            "embed_mode": source.embed_mode,
        },
        "note": run.note,
        "created_at": rfc3339(run.created_at),
        "expires_at": rfc3339(run.created_at + RUN_LIFETIME),
        "samples": samples,
    })))
}

fn rfc3339(at: time::OffsetDateTime) -> Option<String> {
    at.format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// 检查用的跳转入口：和正式的 `/media/play` 一样，只回一条指向样本地址的跳转。
pub async fn entry(
    State(state): State<AppState>,
    ApiPath((run_id, sample_id)): ApiPath<(Uuid, i64)>,
    ApiQuery(params): ApiQuery<TokenParams>,
) -> Result<Response, ApiError> {
    let run = open(&state, run_id, &params).await?;
    let sample = store::probe::sample(&state.db, run.id, sample_id)
        .await?
        .filter(|sample| matches!(sample.kind(), Some(SampleKind::Video | SampleKind::Audio)))
        .ok_or_else(ApiError::not_found)?;
    let target = state
        .url_policy
        .check(&sample.url)
        .and_then(|url| HeaderValue::from_str(url.as_str()).ok())
        .ok_or_else(ApiError::not_found)?;
    Ok(redirect(target))
}

fn parse_class(text: &str) -> Result<ClientClass, ApiError> {
    ClientClass::parse(text)
        .ok_or_else(|| ApiError::bad_request("client_class 只能是 ios、android 或 desktop"))
}

#[derive(Debug, Deserialize)]
pub struct ResultsBody {
    session: String,
    client_class: String,
    /// 是否来自自动化浏览器。真机不带这个字段。
    #[serde(default)]
    emulated: bool,
    results: Vec<ResultEntry>,
}

#[derive(Debug, Deserialize)]
pub struct ResultEntry {
    sample_id: i64,
    evidence: Value,
}

/// 一台设备交回它看到的结果。结论由后台按证据判定。
pub async fn results(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(params): ApiQuery<TokenParams>,
    ApiJson(body): ApiJson<ResultsBody>,
) -> Result<Json<Value>, ApiError> {
    let run = open(&state, id, &params).await?;
    let client_class = parse_class(&body.client_class)?;
    if body.results.is_empty() || body.results.len() > MAX_BATCH {
        return Err(ApiError::bad_request("results 的条数不对"));
    }
    let mut outcomes = Vec::with_capacity(body.results.len());
    for entry in body.results {
        let outcome = probe::submit(
            &state,
            &run,
            Submission {
                sample_id: entry.sample_id,
                client_class,
                session: &body.session,
                emulated: body.emulated,
                evidence: entry.evidence,
                user_agent: user_agent(&headers),
            },
        )
        .await?;
        outcomes.push(json!({"sample_id": entry.sample_id, "outcome": outcome}));
    }
    Ok(Json(json!({"outcomes": outcomes})))
}

#[derive(Debug, Deserialize)]
pub struct NetworkBody {
    session: String,
    client_class: String,
    observations: Vec<NetworkEntry>,
}

#[derive(Debug, Deserialize)]
pub struct NetworkEntry {
    sample_id: i64,
    network: Value,
}

/// 自动运行器补交它在网络层看到的情况。
pub async fn network(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(params): ApiQuery<TokenParams>,
    ApiJson(body): ApiJson<NetworkBody>,
) -> Result<Json<Value>, ApiError> {
    let run = open(&state, id, &params).await?;
    let client_class = parse_class(&body.client_class)?;
    if body.observations.is_empty() || body.observations.len() > MAX_BATCH {
        return Err(ApiError::bad_request("observations 的条数不对"));
    }
    let mut outcomes = Vec::with_capacity(body.observations.len());
    for entry in body.observations {
        let outcome = probe::submit_network(
            &state,
            &run,
            entry.sample_id,
            client_class,
            &body.session,
            entry.network,
            user_agent(&headers),
        )
        .await?;
        outcomes.push(json!({"sample_id": entry.sample_id, "outcome": outcome}));
    }
    Ok(Json(json!({"outcomes": outcomes})))
}
