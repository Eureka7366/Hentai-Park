//! 源与源能力表。

use serde::Serialize;
use serde_json::Value;
use sqlx::{types::Json, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    host::SourceDescriptor,
    model::{ClientClass, Confidence, Part, SourceStatus, Way},
};

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct SourceRow {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub category: String,
    pub version: String,
    pub script_sha256: String,
    pub present: bool,
    pub eligibility: String,
    pub status: String,
    pub status_reason: String,
    pub tested_sha256: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub admitted_at: Option<OffsetDateTime>,
    pub crawl_enabled: bool,
    pub embed_template: Option<String>,
    /// 嵌入页的沙箱档位：`strict` 或 `relaxed`。
    pub embed_mode: String,
    /// 是否让浏览器自己拼“只差播放清单”的源的清单。
    pub assemble_playlists: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl SourceRow {
    pub fn status(&self) -> SourceStatus {
        SourceStatus::parse(&self.status).unwrap_or(SourceStatus::Pending)
    }

    /// 能否参与抓取、探针和准入。
    pub fn eligible(&self) -> bool {
        self.present && self.eligibility == "ok"
    }

    /// 插件更新后还没有重新检查。
    pub fn retest_needed(&self) -> bool {
        self.tested_sha256
            .as_deref()
            .is_some_and(|tested| tested != self.script_sha256)
    }
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct CapabilityRow {
    pub source_key: String,
    pub part: String,
    pub client_class: String,
    pub way: String,
    pub confidence: String,
    pub playlist_only: bool,
    pub tested: i32,
    pub passed: i32,
    pub run_id: Option<Uuid>,
    #[serde(serialize_with = "super::inner")]
    pub evidence: Json<Value>,
    #[serde(with = "time::serde::rfc3339")]
    pub tested_at: OffsetDateTime,
}

/// 能力表里要写入的一行。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NewCapability {
    pub part: Part,
    pub client_class: ClientClass,
    pub way: Way,
    pub confidence: Confidence,
    pub playlist_only: bool,
    pub tested: i32,
    pub passed: i32,
    pub evidence: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    pub total: usize,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub missing: Vec<String>,
    pub suspended: Vec<String>,
}

/// 把插件包里的源同步进数据库。新源一律是 `pending`；已准入的源如果被移出插件包，
/// 或变得不在收录范围内，立即停用。
pub async fn sync(pool: &PgPool, sources: &[SourceDescriptor]) -> Result<SyncReport, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let existing: Vec<(String, String)> = sqlx::query_as("select key, script_sha256 from sources")
        .fetch_all(&mut *tx)
        .await?;
    let mut report = SyncReport {
        total: sources.len(),
        ..SyncReport::default()
    };
    for source in sources {
        match existing.iter().find(|(key, _)| key == &source.key) {
            None => report.added.push(source.key.clone()),
            Some((_, sha256)) if sha256 != &source.sha256 => {
                report.changed.push(source.key.clone())
            }
            Some(_) => {}
        }
        sqlx::query(
            "insert into sources (key, name, kind, category, version, script_sha256, eligibility, present)
             values ($1, $2, $3, $4, $5, $6, $7, true)
             on conflict (key) do update set
                 name = excluded.name,
                 kind = excluded.kind,
                 category = excluded.category,
                 version = excluded.version,
                 script_sha256 = excluded.script_sha256,
                 eligibility = excluded.eligibility,
                 present = true,
                 updated_at = case
                     when (sources.name, sources.kind, sources.category, sources.version,
                           sources.script_sha256, sources.eligibility, sources.present)
                          is distinct from
                          (excluded.name, excluded.kind, excluded.category, excluded.version,
                           excluded.script_sha256, excluded.eligibility, true)
                     then now() else sources.updated_at end",
        )
        .bind(&source.key)
        .bind(&source.name)
        .bind(&source.kind)
        .bind(&source.category)
        .bind(&source.version)
        .bind(&source.sha256)
        .bind(source.eligibility())
        .execute(&mut *tx)
        .await?;
    }
    let keys: Vec<&str> = sources.iter().map(|source| source.key.as_str()).collect();
    report.missing = sqlx::query_scalar(
        "update sources set present = false, updated_at = now()
         where present and key <> all($1) returning key",
    )
    .bind(&keys)
    .fetch_all(&mut *tx)
    .await?;
    report.suspended = sqlx::query_scalar(
        "update sources set
             status = 'suspended',
             status_reason = case when present then 'not_eligible:' || eligibility else 'plugin_removed' end,
             updated_at = now()
         where status = 'admitted' and (not present or eligibility <> 'ok')
         returning key",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    report.missing.sort();
    report.suspended.sort();
    Ok(report)
}

pub async fn list(pool: &PgPool) -> Result<Vec<SourceRow>, sqlx::Error> {
    sqlx::query_as("select * from sources order by category, key")
        .fetch_all(pool)
        .await
}

pub async fn get(pool: &PgPool, key: &str) -> Result<Option<SourceRow>, sqlx::Error> {
    sqlx::query_as("select * from sources where key = $1")
        .bind(key)
        .fetch_optional(pool)
        .await
}

/// 打开了定时抓取、且仍在收录范围内的源。
pub async fn crawl_targets(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "select key from sources
         where crawl_enabled and present and eligibility = 'ok' and status <> 'rejected'
         order by key",
    )
    .fetch_all(pool)
    .await
}

pub async fn set_crawl_enabled(
    pool: &PgPool,
    key: &str,
    enabled: bool,
) -> Result<bool, sqlx::Error> {
    let result =
        sqlx::query("update sources set crawl_enabled = $2, updated_at = now() where key = $1")
            .bind(key)
            .bind(enabled)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_embed_mode(pool: &PgPool, key: &str, mode: &str) -> Result<bool, sqlx::Error> {
    let result =
        sqlx::query("update sources set embed_mode = $2, updated_at = now() where key = $1")
            .bind(key)
            .bind(mode)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_assemble_playlists(
    pool: &PgPool,
    key: &str,
    enabled: bool,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "update sources set assemble_playlists = $2, updated_at = now() where key = $1",
    )
    .bind(key)
    .bind(enabled)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_embed_template(
    pool: &PgPool,
    key: &str,
    template: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let result =
        sqlx::query("update sources set embed_template = $2, updated_at = now() where key = $1")
            .bind(key)
            .bind(template)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_status(
    pool: &PgPool,
    key: &str,
    status: SourceStatus,
    reason: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "update sources set
             status = $2,
             status_reason = $3,
             admitted_at = case when $2 = 'admitted' then now() else admitted_at end,
             updated_at = now()
         where key = $1",
    )
    .bind(key)
    .bind(status.as_str())
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// 写入一次检查得出的能力表。`digest` 必须是这个源当前的插件摘要，否则不写并返回 `None`
/// （插件在检查期间更新了）。
///
/// 按浏览器类别替换：这次检查得出了结论的类别，旧记录全部换成新的；这次没有测的类别，
/// 只有当旧记录也是按当前这个插件版本测出来的才保留，否则一并清掉——旧版本插件的结论
/// 不能算数。返回沿用了旧记录的浏览器类别。
pub async fn replace_capabilities(
    pool: &PgPool,
    key: &str,
    digest: &str,
    run_id: Uuid,
    rows: &[NewCapability],
) -> Result<Option<Vec<String>>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // 锁住这个源：同时写入的两次检查要排队，各自看到对方写完的结果。
    let previous: Option<(Option<String>,)> = sqlx::query_as(
        "select tested_sha256 from sources where key = $1 and script_sha256 = $2 for update",
    )
    .bind(key)
    .bind(digest)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((previous,)) = previous else {
        return Ok(None);
    };
    let same_version = previous.as_deref() == Some(digest);
    let mut classes: Vec<&str> = rows.iter().map(|row| row.client_class.as_str()).collect();
    classes.sort_unstable();
    classes.dedup();
    sqlx::query(
        "delete from source_capabilities
         where source_key = $1 and (not $2 or client_class = any($3))",
    )
    .bind(key)
    .bind(same_version)
    .bind(&classes)
    .execute(&mut *tx)
    .await?;
    sqlx::query("update sources set tested_sha256 = $2, updated_at = now() where key = $1")
        .bind(key)
        .bind(digest)
        .execute(&mut *tx)
        .await?;
    for row in rows {
        sqlx::query(
            "insert into source_capabilities
                 (source_key, part, client_class, way, confidence, playlist_only, tested, passed, run_id, evidence)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(key)
        .bind(row.part.as_str())
        .bind(row.client_class.as_str())
        .bind(row.way.as_str())
        .bind(row.confidence.as_str())
        .bind(row.playlist_only)
        .bind(row.tested)
        .bind(row.passed)
        .bind(run_id)
        .bind(Json(&row.evidence))
        .execute(&mut *tx)
        .await?;
    }
    // 站点覆盖不足时仍保留单条已起播的作品。只采信本轮管理员确认的检查，
    // 同一作品同时支持两种方式时优先直连。
    sqlx::query(
        "delete from item_playback p using probe_samples s, probe_results r
         where s.run_id=$1 and s.id=r.sample_id and p.item_id=s.item_id
           and p.client_class=r.client_class and r.client_class=any($2)
           and s.kind in ('video','audio','embed') and r.outcome in ('played','failed')",
    )
    .bind(run_id)
    .bind(&classes)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "insert into item_playback (item_id,client_class,script_sha256,way,embed_url)
         select distinct on (s.item_id,r.client_class) s.item_id,r.client_class,$2,
                case when s.kind='embed' then 'embed' else 'direct' end,
                case when s.kind='embed' then s.url end
         from probe_samples s join probe_results r on r.sample_id=s.id
         join items i on i.id=s.item_id
         join source_capabilities c on c.source_key=i.source_key and c.client_class=r.client_class
           and c.part=case when i.media_kind='video' then 'video' else 'audio' end
         where s.run_id=$1 and r.client_class=any($3) and i.source_key=$4
           and c.way in ('external','embed')
           and s.kind in ('video','audio','embed') and r.outcome='played'
           and not (r.client_class='ios' and r.emulated)
         order by s.item_id,r.client_class,(s.kind='embed'),s.id
         on conflict (item_id,client_class) do update set
           script_sha256=excluded.script_sha256, way=excluded.way,
           embed_url=excluded.embed_url, tested_at=now()",
    )
    .bind(run_id)
    .bind(digest)
    .bind(&classes)
    .bind(key)
    .execute(&mut *tx)
    .await?;
    let kept = sqlx::query_scalar(
        "select distinct client_class from source_capabilities
         where source_key = $1 and client_class <> all($2)
         order by client_class",
    )
    .bind(key)
    .bind(&classes)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(kept))
}

pub async fn capabilities(pool: &PgPool, key: &str) -> Result<Vec<CapabilityRow>, sqlx::Error> {
    sqlx::query_as(
        "select * from source_capabilities where source_key = $1 order by part, client_class",
    )
    .bind(key)
    .fetch_all(pool)
    .await
}

pub async fn all_capabilities(pool: &PgPool) -> Result<Vec<CapabilityRow>, sqlx::Error> {
    sqlx::query_as("select * from source_capabilities order by source_key, part, client_class")
        .fetch_all(pool)
        .await
}

/// 这个源的这部分内容在这类浏览器上的看法。没有记录就是不展示。
pub async fn way(
    pool: &PgPool,
    key: &str,
    part: Part,
    client_class: ClientClass,
) -> Result<Way, sqlx::Error> {
    let way: Option<String> = sqlx::query_scalar(
        "select way from source_capabilities
         where source_key = $1 and part = $2 and client_class = $3",
    )
    .bind(key)
    .bind(part.as_str())
    .bind(client_class.as_str())
    .fetch_optional(pool)
    .await?;
    Ok(way.as_deref().and_then(Way::parse).unwrap_or(Way::Hidden))
}
