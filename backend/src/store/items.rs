//! 作品目录与抓取记录。

use serde::Serialize;
use sqlx::{types::Json, PgPool};
use time::OffsetDateTime;

use crate::model::ClientClass;

/// 抓取得到、准备入库的一条作品。
#[derive(Clone, Debug, PartialEq)]
pub struct NewItem {
    pub source_item_id: String,
    pub media_kind: String,
    pub category: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: String,
    pub cover_aspect: Option<f32>,
    pub duration_seconds: Option<i32>,
    pub language: String,
    pub source_tags: Vec<String>,
    pub authors: Vec<String>,
    /// 归一后的标签。
    pub tags: Vec<String>,
    pub orientation: String,
    pub region: String,
    pub skin: String,
    /// 这次是从热门榜读到的话，它在榜上的名次（1 起）。
    pub hot_rank: Option<i32>,
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct ItemRow {
    pub id: i64,
    pub source_key: String,
    pub source_item_id: String,
    pub media_kind: String,
    pub category: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: String,
    pub cover_aspect: Option<f32>,
    pub duration_seconds: Option<i32>,
    pub language: String,
    #[serde(serialize_with = "super::inner")]
    pub source_tags: Json<Vec<String>>,
    #[serde(serialize_with = "super::inner")]
    pub authors: Json<Vec<String>>,
    pub tags: Vec<String>,
    pub orientation: String,
    pub region: String,
    pub skin: String,
    pub facet_source: String,
    pub hot_rank: Option<i32>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub hot_seen_at: Option<OffsetDateTime>,
    #[serde(skip)]
    pub shuffle: f32,
    #[serde(with = "time::serde::rfc3339")]
    pub first_seen_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen_at: OffsetDateTime,
}

/// 推荐列表里的一条：作品加上它在当前浏览器上的看法。
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct FeedRow {
    #[sqlx(flatten)]
    pub item: ItemRow,
    pub way: String,
    pub confidence: String,
}

/// 写入一页作品，返回（本页条数，其中新增的条数）。
pub async fn upsert(
    pool: &PgPool,
    source_key: &str,
    items: &[NewItem],
) -> Result<(usize, usize), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut added = 0;
    for item in items {
        let inserted: bool = sqlx::query_scalar(
            "insert into items
                 (source_key, source_item_id, media_kind, category, title, subtitle, cover_url,
                  cover_aspect, duration_seconds, language, source_tags, authors,
                  tags, orientation, region, skin, facet_source, hot_rank, hot_seen_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                     $13, $14, $15, $16,
                     case when $15 <> '' or $16 <> '' then 'rule' else '' end,
                     $17, case when $17::integer is null then null else now() end)
             on conflict (source_key, source_item_id) do update set
                 media_kind = excluded.media_kind,
                 category = excluded.category,
                 title = excluded.title,
                 subtitle = excluded.subtitle,
                 cover_url = excluded.cover_url,
                 cover_aspect = excluded.cover_aspect,
                 duration_seconds = excluded.duration_seconds,
                 language = excluded.language,
                 source_tags = excluded.source_tags,
                 authors = excluded.authors,
                 tags = excluded.tags,
                 orientation = excluded.orientation,
                 -- 封面模型给过的结论不让规则盖掉。
                 region = case when items.facet_source = 'model' then items.region
                               else excluded.region end,
                 skin = case when items.facet_source = 'model' then items.skin
                             else excluded.skin end,
                 facet_source = case when items.facet_source = 'model' then 'model'
                                     else excluded.facet_source end,
                 -- 不是从热门榜读到的，就保留原来的名次。
                 hot_rank = coalesce(excluded.hot_rank, items.hot_rank),
                 hot_seen_at = coalesce(excluded.hot_seen_at, items.hot_seen_at),
                 last_seen_at = now()
             returning (xmax = 0)",
        )
        .bind(source_key)
        .bind(&item.source_item_id)
        .bind(&item.media_kind)
        .bind(&item.category)
        .bind(&item.title)
        .bind(&item.subtitle)
        .bind(&item.cover_url)
        .bind(item.cover_aspect)
        .bind(item.duration_seconds)
        .bind(&item.language)
        .bind(Json(&item.source_tags))
        .bind(Json(&item.authors))
        .bind(&item.tags)
        .bind(&item.orientation)
        .bind(&item.region)
        .bind(&item.skin)
        .bind(item.hot_rank)
        .fetch_one(&mut *tx)
        .await?;
        added += usize::from(inserted);
    }
    tx.commit().await?;
    Ok((items.len(), added))
}

pub async fn get(pool: &PgPool, id: i64) -> Result<Option<ItemRow>, sqlx::Error> {
    sqlx::query_as("select * from items where id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// 一个源最近见到的作品，探针从这里取样本。
pub async fn recent_for_source(
    pool: &PgPool,
    source_key: &str,
    limit: i64,
) -> Result<Vec<ItemRow>, sqlx::Error> {
    sqlx::query_as(
        "select * from items where source_key = $1
         order by last_seen_at desc, id desc limit $2",
    )
    .bind(source_key)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn count_for_source(pool: &PgPool, source_key: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("select count(*) from items where source_key = $1")
        .bind(source_key)
        .fetch_one(pool)
        .await
}

/// 每个源在目录里的作品数。
pub async fn counts_by_source(pool: &PgPool) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as("select source_key, count(*) from items group by source_key order by source_key")
        .fetch_all(pool)
        .await
}

/// 推荐列表的翻页位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeedCursor {
    pub last_seen_at: OffsetDateTime,
    pub id: i64,
}

#[derive(Clone, Debug)]
pub struct FeedQuery<'a> {
    pub client_class: ClientClass,
    pub category: Option<&'a str>,
    /// 只要能在站内看的（直接播或嵌入），不要“去源站看”。
    pub watchable_only: bool,
    pub cursor: Option<FeedCursor>,
    pub limit: i64,
}

/// 第一期的列表：按最近见到的时间倒序。只包含已准入的源，并且这类浏览器上
/// 封面能直连、正片有看法的作品。推荐排序在第二期替换这里的 `order by`。
pub async fn feed(pool: &PgPool, query: &FeedQuery<'_>) -> Result<Vec<FeedRow>, sqlx::Error> {
    sqlx::query_as(
        "select i.*, body.way, body.confidence
         from items i
         join sources s
           on s.key = i.source_key
          and s.status = 'admitted' and s.present and s.eligibility = 'ok'
         join source_capabilities body
           on body.source_key = i.source_key
          and body.client_class = $1
          and body.part = case i.media_kind
                when 'video' then 'video' when 'voice' then 'audio' when 'comic' then 'image' end
          and body.way <> 'hidden'
         join source_capabilities cover
           on cover.source_key = i.source_key
          and cover.client_class = $1
          and cover.part = 'cover'
          and cover.way = 'direct'
         where i.cover_url <> ''
           and ($2::text is null or i.category = $2)
           and (not $3 or body.way in ('direct', 'embed'))
           and ($4::timestamptz is null or (i.last_seen_at, i.id) < ($4, $5))
         order by i.last_seen_at desc, i.id desc
         limit $6",
    )
    .bind(query.client_class.as_str())
    .bind(query.category)
    .bind(query.watchable_only)
    .bind(query.cursor.map(|cursor| cursor.last_seen_at))
    .bind(query.cursor.map(|cursor| cursor.id).unwrap_or(0))
    .bind(query.limit)
    .fetch_all(pool)
    .await
}

/// 一次抓取的记录。
#[derive(Clone, Debug)]
pub struct CrawlRecord<'a> {
    pub source_key: &'a str,
    pub feed_key: &'a str,
    pub page: i32,
    pub ok: bool,
    pub seen: i32,
    pub added: i32,
    pub filtered: i32,
    pub error_code: &'a str,
    pub error_message: &'a str,
    pub started_at: OffsetDateTime,
}

pub async fn record_crawl(pool: &PgPool, record: &CrawlRecord<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into crawl_runs
             (source_key, feed_key, page, status, seen, added, filtered, error_code, error_message, started_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(record.source_key)
    .bind(record.feed_key)
    .bind(record.page)
    .bind(if record.ok { "ok" } else { "failed" })
    .bind(record.seen)
    .bind(record.added)
    .bind(record.filtered)
    .bind(record.error_code)
    .bind(record.error_message)
    .bind(record.started_at)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct CrawlRow {
    pub source_key: String,
    pub feed_key: String,
    pub page: i32,
    pub status: String,
    pub seen: i32,
    pub added: i32,
    pub filtered: i32,
    pub error_code: String,
    pub error_message: String,
    #[serde(with = "time::serde::rfc3339")]
    pub finished_at: OffsetDateTime,
}

/// 抓取记录保留的天数。更早的记录里，每个源只留最近的一条。
pub const CRAWL_LOG_DAYS: i32 = 30;

/// 清掉过期的抓取记录。每个源最近的一条不论多旧都留着，管理接口要用它显示“上次抓取”。
pub async fn purge_crawl_log(pool: &PgPool, days: i32) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(
        "delete from crawl_runs old
         where old.finished_at < now() - make_interval(days => $1)
           and exists (
               select 1 from crawl_runs newer
               where newer.source_key = old.source_key
                 and (newer.finished_at, newer.id) > (old.finished_at, old.id))",
    )
    .bind(days)
    .execute(pool)
    .await?
    .rows_affected())
}

/// 热门榜名次的有效期：这么久没再上榜，名次作废。
pub const HOT_RANK_DAYS: i32 = 7;

/// 清掉过期的热门榜名次。
pub async fn expire_hot_ranks(pool: &PgPool, days: i32) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(
        "update items set hot_rank = null, hot_seen_at = null
         where hot_rank is not null and hot_seen_at < now() - make_interval(days => $1)",
    )
    .bind(days)
    .execute(pool)
    .await?
    .rows_affected())
}

/// 每个源最近一次抓取的记录。
pub async fn latest_crawls(pool: &PgPool) -> Result<Vec<CrawlRow>, sqlx::Error> {
    sqlx::query_as(
        "select distinct on (source_key)
             source_key, feed_key, page, status, seen, added, filtered, error_code, error_message, finished_at
         from crawl_runs order by source_key, finished_at desc, id desc",
    )
    .fetch_all(pool)
    .await
}
