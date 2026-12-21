//! 管理接口：同步插件、抓取、发起检查、看结论、准入和停用。全部需要管理口令。

use std::collections::BTreeMap;

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Json,
};
use http::header;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    extract::{ApiJson, ApiPath},
    Admin, ApiError,
};
use crate::{
    crawl::{self, CrawlError},
    model::{ClientClass, Part, SourceStatus, Way},
    probe,
    state::AppState,
    store::{
        self,
        sources::{CapabilityRow, SourceRow},
    },
    thumbs::{self, ThumbError},
    vision::{self, VisionError},
};

/// 管理接口里一次手动抓取最多翻几页，保证在请求时限内结束。
const MAX_MANUAL_PAGES: u32 = 3;
const MAX_MANUAL_THUMBS: usize = 500;
const MAX_MANUAL_VISION: usize = 200;

impl From<CrawlError> for ApiError {
    fn from(error: CrawlError) -> Self {
        let message = error.to_string();
        match error {
            CrawlError::UnknownSource => Self::not_found(),
            CrawlError::NotEligible(_) => Self::conflict("not_eligible", message),
            CrawlError::NoFeed => Self::conflict("no_feed", message),
            CrawlError::Host(error) => {
                Self::upstream("upstream_failed", format!("调用插件失败（{}）", error.code))
            }
            CrawlError::Database(error) => error.into(),
        }
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|error| {
        tracing::error!(%error, "管理接口的数据没能写成 JSON");
        ApiError::internal()
    })
}

/// 监控指标（Prometheus 文本格式）。
pub async fn metrics(_: Admin, State(state): State<AppState>) -> Response {
    let mut text = state.gate.render_metrics();
    text.push_str("# HELP park_backend_build_info 后台的版本\n");
    text.push_str("# TYPE park_backend_build_info gauge\n");
    text.push_str(concat!(
        "park_backend_build_info{version=\"",
        env!("CARGO_PKG_VERSION"),
        "\"} 1\n"
    ));
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        text,
    )
        .into_response()
}

/// 出口计数：每类内容发了多少，拦下了多少。用来和服务器的网卡流量对账。
pub async fn egress(_: Admin, State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(to_json(&state.gate.snapshot())?))
}

fn compact(row: &CapabilityRow) -> Value {
    json!({
        "part": row.part,
        "client_class": row.client_class,
        "way": row.way,
        "confidence": row.confidence,
        "playlist_only": row.playlist_only,
        "tested": row.tested,
        "passed": row.passed,
    })
}

fn source_json(row: &SourceRow) -> Result<Value, ApiError> {
    let mut value = to_json(row)?;
    value["eligible"] = json!(row.eligible());
    value["retest_needed"] = json!(row.retest_needed());
    Ok(value)
}

/// 全部源：准入状态、能力表、目录里的作品数、最近一次抓取。
pub async fn sources(_: Admin, State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let rows = store::sources::list(&state.db).await?;
    let capabilities = store::sources::all_capabilities(&state.db).await?;
    let counts: BTreeMap<String, i64> = store::items::counts_by_source(&state.db)
        .await?
        .into_iter()
        .collect();
    let crawls = store::items::latest_crawls(&state.db).await?;
    let mut list = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut value = source_json(row)?;
        value["items"] = json!(counts.get(&row.key).copied().unwrap_or(0));
        value["capabilities"] = capabilities
            .iter()
            .filter(|capability| capability.source_key == row.key)
            .map(compact)
            .collect();
        value["last_crawl"] = match crawls.iter().find(|crawl| crawl.source_key == row.key) {
            Some(crawl) => to_json(crawl)?,
            None => Value::Null,
        };
        list.push(value);
    }
    Ok(Json(json!({"sources": list})))
}

/// 一个源的全部情况，含能力表的依据和最近的播放计数。
pub async fn source(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let row = store::sources::get(&state.db, &key)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let mut value = source_json(&row)?;
    value["items"] = json!(store::items::count_for_source(&state.db, &key).await?);
    value["capabilities"] = to_json(&store::sources::capabilities(&state.db, &key).await?)?;
    value["last_crawl"] = match store::items::latest_crawls(&state.db)
        .await?
        .into_iter()
        .find(|crawl| crawl.source_key == key)
    {
        Some(crawl) => to_json(&crawl)?,
        None => Value::Null,
    };
    value["last_probe_run"] = match store::probe::latest_run(&state.db, &key).await? {
        Some(run) => to_json(&run)?,
        None => Value::Null,
    };
    let stats: Vec<_> = store::play::recent_stats(&state.db, 7)
        .await?
        .into_iter()
        .filter(|stat| stat.source_key == key)
        .collect();
    value["play_stats_7d"] = to_json(&stats)?;
    Ok(Json(value))
}

/// 区分“没带这个字段”和“带了 null”。
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePatch {
    crawl_enabled: Option<bool>,
    /// 源站官方嵌入播放页的地址模板；`null` 表示清除。
    #[serde(default, deserialize_with = "present")]
    embed_template: Option<Option<String>>,
    /// 嵌入页的沙箱档位：`strict` 或 `relaxed`。改了之后要重新检查。
    embed_mode: Option<String>,
    /// 让浏览器自己拼“只差播放清单”的源的清单。改了之后要重新写入能力表。
    assemble_playlists: Option<bool>,
}

/// 修改一个源的设置：是否定时抓取、嵌入页的地址模板。
pub async fn update_source(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(patch): ApiJson<SourcePatch>,
) -> Result<Json<Value>, ApiError> {
    let row = store::sources::get(&state.db, &key)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if let Some(enabled) = patch.crawl_enabled {
        if enabled && !row.eligible() {
            return Err(ApiError::conflict(
                "not_eligible",
                "这个源不在收录范围内，不能打开定时抓取",
            ));
        }
        store::sources::set_crawl_enabled(&state.db, &key, enabled).await?;
    }
    if let Some(template) = patch.embed_template {
        let template = template
            .map(|template| template.trim().to_owned())
            .filter(|template| !template.is_empty());
        if let Some(template) = &template {
            if !probe::valid_embed_template(template, &state.url_policy) {
                return Err(ApiError::bad_request(
                    "填写含 {id} 或 {episode} 的 HTTPS 模板，或用 {page} 检查作品页",
                ));
            }
        }
        store::sources::set_embed_template(&state.db, &key, template.as_deref()).await?;
    }
    if let Some(mode) = patch.embed_mode.as_deref() {
        if !matches!(mode, "strict" | "relaxed") {
            return Err(ApiError::bad_request("embed_mode 只能是 strict 或 relaxed"));
        }
        store::sources::set_embed_mode(&state.db, &key, mode).await?;
    }
    if let Some(enabled) = patch.assemble_playlists {
        store::sources::set_assemble_playlists(&state.db, &key, enabled).await?;
    }
    let row = store::sources::get(&state.db, &key)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(source_json(&row)?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrawlBody {
    pages: Option<u32>,
}

/// 立即抓取一个源的前几页。只读列表里的文字和封面地址。
pub async fn crawl(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(body): ApiJson<CrawlBody>,
) -> Result<Json<Value>, ApiError> {
    let pages = body.pages.unwrap_or(1).clamp(1, MAX_MANUAL_PAGES);
    // 放进独立任务：请求中途断开时，已经开始的这次抓取仍然完整记账。
    let task = tokio::spawn(async move { crawl::crawl_source(&state, &key, pages).await });
    let outcome = task.await.map_err(|_| ApiError::internal())??;
    Ok(Json(to_json(&outcome)?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThumbnailsBody {
    /// 这次最多做几张（1–500）。
    limit: Option<usize>,
}

/// 立即给一个源做一批封面小图。一张一张地取，做完才返回。
pub async fn thumbnails(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(body): ApiJson<ThumbnailsBody>,
) -> Result<Json<Value>, ApiError> {
    let limit = body.limit.unwrap_or(50).clamp(1, MAX_MANUAL_THUMBS);
    let task = tokio::spawn(async move {
        thumbs::round(&state, Some(&key), limit, &CancellationToken::new()).await
    });
    match task.await.map_err(|_| ApiError::internal())? {
        Ok(round) => Ok(Json(to_json(&round)?)),
        Err(ThumbError::Disabled) => Err(ApiError::conflict(
            "thumbnails_disabled",
            "这台后台没有打开封面小图",
        )),
        Err(ThumbError::Database(error)) => Err(error.into()),
        Err(error) => {
            tracing::warn!(%error, "做封面小图失败");
            Err(ApiError::internal())
        }
    }
}

/// 立即让模型看这个源的一批封面。一张一张地看，看完才返回。
pub async fn vision(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(body): ApiJson<ThumbnailsBody>,
) -> Result<Json<Value>, ApiError> {
    let limit = body.limit.unwrap_or(20).clamp(1, MAX_MANUAL_VISION);
    let task = tokio::spawn(async move {
        vision::round(&state, Some(&key), limit, &CancellationToken::new()).await
    });
    match task.await.map_err(|_| ApiError::internal())? {
        Ok(round) => Ok(Json(to_json(&round)?)),
        Err(VisionError::Disabled) => Err(ApiError::conflict(
            "vision_disabled",
            "这台后台没有配置封面识别用的模型",
        )),
        Err(VisionError::Database(error)) => Err(error.into()),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeRunBody {
    /// 取几个作品作样本（1–5）。
    items: Option<usize>,
    note: Option<String>,
}

/// 发起一次直连检查：取样本，返回检查页的链接。口令只在这里给出一次。
pub async fn create_probe_run(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(body): ApiJson<ProbeRunBody>,
) -> Result<Json<Value>, ApiError> {
    let created = probe::create_run(
        &state,
        &key,
        body.items,
        body.note.as_deref().unwrap_or_default(),
    )
    .await?;
    Ok(Json(json!({
        "id": created.id,
        "token": created.token,
        "samples": created.samples,
        "notes": created.notes,
        "page_path": format!("/probe?run={}&token={}", created.id, created.token),
    })))
}

/// 一次检查的样本、各设备交回的结果，以及按目前结果会得出的能力表。
pub async fn probe_run(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let run = store::probe::run(&state.db, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let samples = store::probe::samples(&state.db, id).await?;
    let results = store::probe::results(&state.db, id).await?;
    let preview = probe::preview(&state, &run).await?;
    Ok(Json(json!({
        "run": to_json(&run)?,
        "samples": to_json(&samples)?,
        "results": to_json(&results)?,
        "preview": to_json(&preview)?,
    })))
}

/// 把一次检查的结论写成这个源的能力表。不改变准入状态。
/// 只替换这次检查测过的浏览器类别；`kept_classes` 是沿用旧结论的类别。
pub async fn evaluate(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let evaluated = probe::evaluate(&state, id).await?;
    Ok(Json(json!({
        "capabilities": to_json(&evaluated.rows)?,
        "kept_classes": evaluated.kept_classes,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusBody {
    status: String,
    reason: Option<String>,
}

/// 准入、停用、拒绝或退回待定。准入要求有按当前插件版本测出的能力表。
pub async fn set_status(
    _: Admin,
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiJson(body): ApiJson<StatusBody>,
) -> Result<Json<Value>, ApiError> {
    let status = SourceStatus::parse(&body.status).ok_or_else(|| {
        ApiError::bad_request("status 只能是 pending、admitted、suspended 或 rejected")
    })?;
    if status == SourceStatus::Admitted {
        probe::admit(&state, &key).await?;
    } else {
        let reason: String = body
            .reason
            .as_deref()
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect();
        if !store::sources::set_status(&state.db, &key, status, &reason).await? {
            return Err(ApiError::not_found());
        }
    }
    let row = store::sources::get(&state.db, &key)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tracing::info!(source = %key, status = %status, "源的准入状态已修改");
    Ok(Json(source_json(&row)?))
}

/// 总览：多少源落在哪种看法上，多少源“只差播放清单”。
pub async fn summary(_: Admin, State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let rows = store::sources::list(&state.db).await?;
    let capabilities = store::sources::all_capabilities(&state.db).await?;
    let counts = store::items::counts_by_source(&state.db).await?;

    let mut by_status: BTreeMap<&str, u32> = BTreeMap::new();
    let mut by_eligibility: BTreeMap<&str, u32> = BTreeMap::new();
    let (mut present, mut tested, mut retest_needed) = (0, 0, 0);
    for row in &rows {
        if !row.present {
            continue;
        }
        present += 1;
        *by_status.entry(row.status.as_str()).or_default() += 1;
        *by_eligibility.entry(row.eligibility.as_str()).or_default() += 1;
        if row.retest_needed() {
            retest_needed += 1;
        } else if row.tested_sha256.is_some() {
            tested += 1;
        }
    }

    // 每类浏览器：按正片的看法数源；封面单独数。
    let mut ways = serde_json::Map::new();
    for class in ClientClass::ALL {
        let mut body: BTreeMap<&str, u32> = Way::ALL.iter().map(|way| (way.as_str(), 0)).collect();
        let (mut playlist_only, mut cover_direct, mut cover_blocked) = (0, 0, 0);
        for capability in capabilities
            .iter()
            .filter(|capability| capability.client_class == class.as_str())
        {
            if capability.part == Part::Cover.as_str() {
                if capability.way == Way::Direct.as_str() {
                    cover_direct += 1;
                } else {
                    cover_blocked += 1;
                }
                continue;
            }
            if let Some(count) = body.get_mut(capability.way.as_str()) {
                *count += 1;
            }
            playlist_only += u32::from(capability.playlist_only);
        }
        ways.insert(
            class.as_str().to_owned(),
            json!({
                "body": body,
                // 清单过不去、但分片能直连的源：恢复“清单代答”能救回来的数量。
                "playlist_only": playlist_only,
                "cover_direct": cover_direct,
                "cover_blocked": cover_blocked,
            }),
        );
    }

    let egress = state.gate.snapshot();
    Ok(Json(json!({
        "sources": {
            "present": present,
            "removed": rows.len() - present,
            "by_status": by_status,
            "by_eligibility": by_eligibility,
            "tested": tested,
            "retest_needed": retest_needed,
        },
        "ways": ways,
        "items": {
            "total": counts.iter().map(|(_, count)| count).sum::<i64>(),
            "sources_with_items": counts.len(),
        },
        "egress": {
            "bytes_total": egress.bytes_total,
            "violations_total": egress.violations_total,
        },
    })))
}
