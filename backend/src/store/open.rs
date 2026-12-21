//! 打开作品时用到的缓存：源站页面地址与分集目录、漫画一话的图片地址清单、小说一章的正文。
//! 都只有地址和文字，所有人共用。

use serde::{Deserialize, Serialize};
use sqlx::{types::Json, PgPool};
use time::OffsetDateTime;

/// 一集或一话。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct DetailRow {
    pub item_id: i64,
    pub page_url: String,
    pub chapters: Json<Vec<Chapter>>,
    pub description: String,
    pub resolved_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

pub async fn detail(pool: &PgPool, item_id: i64) -> Result<Option<DetailRow>, sqlx::Error> {
    sqlx::query_as("select * from item_details where item_id = $1 and expires_at > now()")
        .bind(item_id)
        .fetch_optional(pool)
        .await
}

pub async fn put_detail(
    pool: &PgPool,
    item_id: i64,
    page_url: &str,
    chapters: &[Chapter],
    description: &str,
    expires_at: OffsetDateTime,
) -> Result<DetailRow, sqlx::Error> {
    sqlx::query_as(
        "with remember as (update items set landing_url=$2 where id=$1 and $2<>'' and landing_url<>$2)
         insert into item_details (item_id, page_url, chapters, description, resolved_at, expires_at)
         values ($1, $2, $3, $4, now(), $5)
         on conflict (item_id) do update set
             page_url = excluded.page_url, chapters = excluded.chapters,
             description = excluded.description,
             resolved_at = excluded.resolved_at, expires_at = excluded.expires_at
         returning *",
    )
    .bind(item_id)
    .bind(page_url)
    .bind(Json(chapters))
    .bind(description)
    .bind(expires_at)
    .fetch_one(pool)
    .await
}

/// 漫画的一页：图片在源站的地址。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageImage {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PagesRow {
    pub item_id: i64,
    pub chapter: String,
    pub pages: Json<Vec<PageImage>>,
    pub resolved_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

/// 详情可能给出作品总数，首话清单只能补充首话张数。
pub async fn save_counts(
    pool: &PgPool,
    id: i64,
    total: Option<i32>,
    first: Option<i32>,
) -> Result<(), sqlx::Error> {
    if total.is_some() || first.is_some() {
        sqlx::query(
            "update items set page_count = coalesce($2, page_count),
                     first_page_count = coalesce($3, first_page_count)
                     where id = $1 and media_kind = 'comic'",
        )
        .bind(id)
        .bind(total)
        .bind(first)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn known_count(pool: &PgPool, id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar("select coalesce(page_count, first_page_count) from items where id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn pages(
    pool: &PgPool,
    item_id: i64,
    chapter: &str,
) -> Result<Option<PagesRow>, sqlx::Error> {
    sqlx::query_as(
        "select * from page_lists where item_id = $1 and chapter = $2 and expires_at > now()",
    )
    .bind(item_id)
    .bind(chapter)
    .fetch_optional(pool)
    .await
}

pub async fn put_pages(
    pool: &PgPool,
    item_id: i64,
    chapter: &str,
    pages: &[PageImage],
    expires_at: OffsetDateTime,
) -> Result<PagesRow, sqlx::Error> {
    sqlx::query_as(
        "insert into page_lists (item_id, chapter, pages, resolved_at, expires_at)
         values ($1, $2, $3, now(), $4)
         on conflict (item_id, chapter) do update set
             pages = excluded.pages, resolved_at = excluded.resolved_at,
             expires_at = excluded.expires_at
         returning *",
    )
    .bind(item_id)
    .bind(chapter)
    .bind(Json(pages))
    .bind(expires_at)
    .fetch_one(pool)
    .await
}

/// 清掉过期的缓存行。
pub async fn purge_expired(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let details = sqlx::query("delete from item_details where expires_at < now()")
        .execute(pool)
        .await?
        .rows_affected();
    let pages = sqlx::query("delete from page_lists where expires_at < now()")
        .execute(pool)
        .await?
        .rows_affected();
    let texts = sqlx::query("delete from text_chapters where expires_at < now()")
        .execute(pool)
        .await?
        .rows_affected();
    Ok(details + pages + texts)
}

/// 小说的一章。
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct TextRow {
    pub item_id: i64,
    pub chapter: String,
    pub title: String,
    pub paragraphs: Json<Vec<String>>,
    pub truncated: bool,
    pub fetched_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

pub async fn text(
    pool: &PgPool,
    item_id: i64,
    chapter: &str,
) -> Result<Option<TextRow>, sqlx::Error> {
    sqlx::query_as(
        "select * from text_chapters where item_id = $1 and chapter = $2 and expires_at > now()",
    )
    .bind(item_id)
    .bind(chapter)
    .fetch_optional(pool)
    .await
}

pub async fn put_text(
    pool: &PgPool,
    item_id: i64,
    chapter: &str,
    title: &str,
    paragraphs: &[String],
    truncated: bool,
    expires_at: OffsetDateTime,
) -> Result<TextRow, sqlx::Error> {
    sqlx::query_as(
        "insert into text_chapters (item_id, chapter, title, paragraphs, truncated, fetched_at, expires_at)
         values ($1, $2, $3, $4, $5, now(), $6)
         on conflict (item_id, chapter) do update set
             title = excluded.title, paragraphs = excluded.paragraphs,
             truncated = excluded.truncated,
             fetched_at = excluded.fetched_at, expires_at = excluded.expires_at
         returning *",
    )
    .bind(item_id)
    .bind(chapter)
    .bind(title)
    .bind(Json(paragraphs))
    .bind(truncated)
    .bind(expires_at)
    .fetch_one(pool)
    .await
}
