//! 探针的检查记录：一次检查（run）、它的样本、各设备交回的结果。

use serde::Serialize;
use serde_json::Value;
use sqlx::{types::Json, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::model::{ClientClass, Format, Outcome, SampleKind};

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct RunRow {
    pub id: Uuid,
    pub source_key: String,
    pub script_sha256: String,
    #[serde(skip)]
    pub token_sha256: String,
    pub note: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct SampleRow {
    pub id: i64,
    pub run_id: Uuid,
    pub item_id: Option<i64>,
    pub kind: String,
    pub format: String,
    pub url: String,
    #[serde(serialize_with = "super::inner")]
    pub detail: Json<Value>,
    #[serde(with = "time::serde::rfc3339")]
    pub resolved_at: OffsetDateTime,
}

impl SampleRow {
    pub fn kind(&self) -> Option<SampleKind> {
        SampleKind::parse(&self.kind)
    }

    pub fn format(&self) -> Option<Format> {
        Format::parse(&self.format)
    }
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct ResultRow {
    pub id: i64,
    pub run_id: Uuid,
    pub sample_id: i64,
    pub client_class: String,
    pub session: String,
    pub emulated: bool,
    pub outcome: String,
    #[serde(serialize_with = "super::inner")]
    pub evidence: Json<Value>,
    pub user_agent: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl ResultRow {
    pub fn outcome(&self) -> Outcome {
        Outcome::parse(&self.outcome).unwrap_or(Outcome::Skipped)
    }

    pub fn client_class(&self) -> Option<ClientClass> {
        ClientClass::parse(&self.client_class)
    }
}

/// 准备写入的一个样本。
#[derive(Clone, Debug, PartialEq)]
pub struct NewSample {
    pub item_id: Option<i64>,
    pub kind: SampleKind,
    pub format: Option<Format>,
    pub url: String,
    pub detail: Value,
}

pub async fn create_run(
    pool: &PgPool,
    id: Uuid,
    source_key: &str,
    script_sha256: &str,
    token_sha256: &str,
    note: &str,
    samples: &[NewSample],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into probe_runs (id, source_key, script_sha256, token_sha256, note)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(source_key)
    .bind(script_sha256)
    .bind(token_sha256)
    .bind(note)
    .execute(&mut *tx)
    .await?;
    for sample in samples {
        sqlx::query(
            "insert into probe_samples (run_id, item_id, kind, format, url, detail)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(sample.item_id)
        .bind(sample.kind.as_str())
        .bind(sample.format.map(Format::as_str).unwrap_or(""))
        .bind(&sample.url)
        .bind(Json(&sample.detail))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub async fn run(pool: &PgPool, id: Uuid) -> Result<Option<RunRow>, sqlx::Error> {
    sqlx::query_as("select * from probe_runs where id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn latest_run(pool: &PgPool, source_key: &str) -> Result<Option<RunRow>, sqlx::Error> {
    sqlx::query_as(
        "select * from probe_runs where source_key = $1 order by created_at desc, id desc limit 1",
    )
    .bind(source_key)
    .fetch_optional(pool)
    .await
}

pub async fn samples(pool: &PgPool, run_id: Uuid) -> Result<Vec<SampleRow>, sqlx::Error> {
    sqlx::query_as("select * from probe_samples where run_id = $1 order by id")
        .bind(run_id)
        .fetch_all(pool)
        .await
}

pub async fn sample(
    pool: &PgPool,
    run_id: Uuid,
    sample_id: i64,
) -> Result<Option<SampleRow>, sqlx::Error> {
    sqlx::query_as("select * from probe_samples where run_id = $1 and id = $2")
        .bind(run_id)
        .bind(sample_id)
        .fetch_optional(pool)
        .await
}

pub async fn results(pool: &PgPool, run_id: Uuid) -> Result<Vec<ResultRow>, sqlx::Error> {
    sqlx::query_as("select * from probe_results where run_id = $1 order by sample_id, id")
        .bind(run_id)
        .fetch_all(pool)
        .await
}

pub async fn result(
    pool: &PgPool,
    sample_id: i64,
    session: &str,
) -> Result<Option<ResultRow>, sqlx::Error> {
    sqlx::query_as("select * from probe_results where sample_id = $1 and session = $2")
        .bind(sample_id)
        .bind(session)
        .fetch_optional(pool)
        .await
}

/// 一台设备对一个样本的结果。同一台设备重交会覆盖旧的。
#[derive(Clone, Debug)]
pub struct NewResult<'a> {
    pub run_id: Uuid,
    pub sample_id: i64,
    pub client_class: ClientClass,
    pub session: &'a str,
    pub emulated: bool,
    pub outcome: Outcome,
    pub evidence: &'a Value,
    pub user_agent: &'a str,
}

pub async fn upsert_result(pool: &PgPool, result: &NewResult<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into probe_results
             (run_id, sample_id, client_class, session, emulated, outcome, evidence, user_agent)
         values ($1, $2, $3, $4, $5, $6, $7, $8)
         on conflict (sample_id, session) do update set
             client_class = excluded.client_class,
             emulated = excluded.emulated,
             outcome = excluded.outcome,
             evidence = excluded.evidence,
             user_agent = excluded.user_agent,
             updated_at = now()",
    )
    .bind(result.run_id)
    .bind(result.sample_id)
    .bind(result.client_class.as_str())
    .bind(result.session)
    .bind(result.emulated)
    .bind(result.outcome.as_str())
    .bind(Json(result.evidence))
    .bind(result.user_agent)
    .execute(pool)
    .await?;
    Ok(())
}
