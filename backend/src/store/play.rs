//! 播放地址缓存与播放计数。这里只有地址和数字。

use serde::{Deserialize, Serialize};
use sqlx::{types::Json, PgPool};
use time::OffsetDateTime;

use crate::model::{ClientClass, Format};

/// 插件给出的一条播放线路。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayLine {
    pub quality: i32,
    pub label: String,
    pub url: String,
    pub format: Format,
    pub preferred: bool,
    /// 插件声明的请求头的名字。非空说明源站可能要求来路，直连是否可行以探针结果为准。
    pub declared_headers: Vec<String>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PlayRow {
    pub item_id: i64,
    pub episode: String,
    pub lines: Json<Vec<PlayLine>>,
    pub resolved_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

pub async fn get(
    pool: &PgPool,
    item_id: i64,
    episode: &str,
) -> Result<Option<PlayRow>, sqlx::Error> {
    sqlx::query_as("select * from play_urls where item_id = $1 and episode = $2")
        .bind(item_id)
        .bind(episode)
        .fetch_optional(pool)
        .await
}

pub async fn put(
    pool: &PgPool,
    item_id: i64,
    episode: &str,
    lines: &[PlayLine],
    expires_at: OffsetDateTime,
) -> Result<PlayRow, sqlx::Error> {
    sqlx::query_as(
        "insert into play_urls (item_id, episode, lines, resolved_at, expires_at)
         values ($1, $2, $3, now(), $4)
         on conflict (item_id, episode) do update set
             lines = excluded.lines, resolved_at = excluded.resolved_at, expires_at = excluded.expires_at
         returning *",
    )
    .bind(item_id)
    .bind(episode)
    .bind(Json(lines))
    .bind(expires_at)
    .fetch_one(pool)
    .await
}

pub async fn delete(pool: &PgPool, item_id: i64, episode: &str) -> Result<(), sqlx::Error> {
    sqlx::query("delete from play_urls where item_id = $1 and episode = $2")
        .bind(item_id)
        .bind(episode)
        .execute(pool)
        .await?;
    Ok(())
}

/// 清掉过期的缓存行。
pub async fn purge_expired(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let urls = sqlx::query("delete from play_urls where expires_at < now()")
        .execute(pool)
        .await?
        .rows_affected();
    let segments = sqlx::query("delete from play_segments where expires_at < now()")
        .execute(pool)
        .await?
        .rows_affected();
    Ok(urls + segments)
}

/// 还没过期的分片地址表。
pub async fn get_segments(
    pool: &PgPool,
    item_id: i64,
    episode: &str,
) -> Result<Option<serde_json::Value>, sqlx::Error> {
    let row: Option<(Json<serde_json::Value>,)> = sqlx::query_as(
        "select body from play_segments
         where item_id = $1 and episode = $2 and expires_at > now() + interval '5 seconds'",
    )
    .bind(item_id)
    .bind(episode)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(body,)| body.0))
}

pub async fn put_segments(
    pool: &PgPool,
    item_id: i64,
    episode: &str,
    body: &serde_json::Value,
    expires_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into play_segments (item_id, episode, body, resolved_at, expires_at)
         values ($1, $2, $3, now(), $4)
         on conflict (item_id, episode) do update set
             body = excluded.body, resolved_at = excluded.resolved_at, expires_at = excluded.expires_at",
    )
    .bind(item_id)
    .bind(episode)
    .bind(Json(body))
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// 作废一条分片地址表。刚取的（不到 `cooldown_secs` 秒）不动，避免重复打扰源站。
pub async fn delete_segments(
    pool: &PgPool,
    item_id: i64,
    episode: &str,
    cooldown_secs: f64,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "delete from play_segments
         where item_id = $1 and episode = $2
           and resolved_at < now() - make_interval(secs => $3)",
    )
    .bind(item_id)
    .bind(episode)
    .bind(cooldown_secs)
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// 发出了一次跳转。
    Redirects,
    /// 用户的播放器上报了一次播放失败。
    Failures,
    /// 向源站取播放地址失败。
    ResolveErrors,
}

pub async fn bump(
    pool: &PgPool,
    source_key: &str,
    client_class: ClientClass,
    counter: Counter,
) -> Result<(), sqlx::Error> {
    let column = match counter {
        Counter::Redirects => "redirects",
        Counter::Failures => "failures",
        Counter::ResolveErrors => "resolve_errors",
    };
    sqlx::query(&format!(
        "insert into play_stats (source_key, client_class, day, {column})
         values ($1, $2, current_date, 1)
         on conflict (source_key, client_class, day) do update set {column} = play_stats.{column} + 1"
    ))
    .bind(source_key)
    .bind(client_class.as_str())
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct StatRow {
    pub source_key: String,
    pub client_class: String,
    pub redirects: i64,
    pub failures: i64,
    pub resolve_errors: i64,
}

/// 最近若干天每个源、每类浏览器的播放计数合计。
pub async fn recent_stats(pool: &PgPool, days: i32) -> Result<Vec<StatRow>, sqlx::Error> {
    sqlx::query_as(
        "select source_key, client_class,
                sum(redirects)::bigint as redirects,
                sum(failures)::bigint as failures,
                sum(resolve_errors)::bigint as resolve_errors
         from play_stats where day > current_date - $1
         group by source_key, client_class order by source_key, client_class",
    )
    .bind(days)
    .fetch_all(pool)
    .await
}
