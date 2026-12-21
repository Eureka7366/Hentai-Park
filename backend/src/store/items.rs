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
    pub landing_url: String,
    pub cover_url: String,
    pub cover_aspect: Option<f32>,
    pub duration_seconds: Option<i32>,
    pub page_count: Option<i32>,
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
    pub first_page_count: Option<i32>,
    #[sqlx(default)]
    #[serde(skip)]
    pub frame_blocked: bool,
    /// 这条作品在当前浏览器上靠浏览器自己拼清单来播（见 `crate::segments`）。
    #[sqlx(default)]
    #[serde(skip)]
    pub assembled: bool,
    pub source_key: String,
    pub source_item_id: String,
    pub media_kind: String,
    pub category: String,
    pub title: String,
    pub subtitle: String,
    pub landing_url: String,
    pub cover_url: String,
    pub cover_aspect: Option<f32>,
    pub duration_seconds: Option<i32>,
    pub page_count: Option<i32>,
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
    /// 封面小图的状态：空、`ready` 或 `failed`。
    pub thumb_state: String,
    pub thumb_bytes: i32,
    #[serde(with = "time::serde::rfc3339::option")]
    pub thumb_tried_at: Option<OffsetDateTime>,
    /// 封面识别的状态：空、`done` 或 `failed`。
    pub vision_state: String,
    #[serde(with = "time::serde::rfc3339::option")]
    pub vision_tried_at: Option<OffsetDateTime>,
    /// 封面识别给的标签。
    pub vision_tags: Vec<String>,
    /// 不展示的原因；空表示正常。
    pub flag: String,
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
    /// 这类浏览器能直接向源站取封面。
    pub cover_direct: bool,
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
                  tags, orientation, region, skin, facet_source, hot_rank, hot_seen_at, page_count, landing_url)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                     $13, $14, $15, $16,
                     case when $15 <> '' or $16 <> '' then 'rule' else '' end,
                     $17, case when $17::integer is null then null else now() end, $18, $19)
             on conflict (source_key, source_item_id) do update set
                 media_kind = excluded.media_kind,
                 category = excluded.category,
                 title = excluded.title,
                 subtitle = excluded.subtitle,
                 -- 封面换了，原来的小图就不算数了。
                 thumb_state = case when items.cover_url = excluded.cover_url
                                    then items.thumb_state else '' end,
                 thumb_bytes = case when items.cover_url = excluded.cover_url
                                    then items.thumb_bytes else 0 end,
                 cover_url = excluded.cover_url,
                 landing_url = coalesce(nullif(excluded.landing_url, ''), items.landing_url),
                 cover_aspect = excluded.cover_aspect,
                 duration_seconds = excluded.duration_seconds,
                 page_count = case when excluded.media_kind = 'comic'
                                   then coalesce(excluded.page_count, items.page_count) end,
                 first_page_count = case when excluded.media_kind = 'comic' then items.first_page_count end,
                 language = excluded.language,
                 source_tags = excluded.source_tags,
                 authors = excluded.authors,
                 -- 源站标签整体替换；封面识别给的标签接在后面留着。
                 tags = excluded.tags || array(
                     select tag from unnest(items.vision_tags) as tag
                     where tag <> all (excluded.tags)),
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
        .bind(item.page_count)
        .bind(&item.landing_url)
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

/// 一条作品对某类浏览器可见的条件：源已准入，封面能直连，正片有看法。
/// 参数 `$1` 是浏览器类别。所有面向用户的列表都从这里取，保证口径一致。
/// 当前这类浏览器看得到的作品：源已准入，正片有看法，并且有封面可以显示——
/// 浏览器能直接向源站取，或者后台存了一份封面小图。小说可以没有封面（显示文字封面）；
/// 能直接播的视频也可以没有封面（浏览器自己向源站取开头几秒当封面，后台不碰视频）。
const VISIBLE: &str = "
         from items i
         join sources s
           on s.key = i.source_key
          and s.status = 'admitted' and s.present and s.eligibility = 'ok'
         join source_capabilities body
           on body.source_key = i.source_key
          and body.client_class = $1
          and body.part = case i.media_kind
                when 'video' then 'video' when 'voice' then 'audio' when 'comic' then 'image'
                when 'novel' then 'text' when 'article' then 'text' end
          and body.way <> 'hidden'
         left join recent_playback playback on playback.item_id = i.id and playback.client_class = $1
         left join source_capabilities cover
           on cover.source_key = i.source_key
          and cover.client_class = $1
          and cover.part = 'cover'
         where i.flag = ''
           and (i.media_kind in ('novel','article')
                or (i.media_kind in ('video','voice') and coalesce(playback.way, body.way) = 'direct')
                or (i.cover_url <> '' and (cover.way = 'direct' or i.thumb_state = 'ready')))";

/// 列表查询取的列：作品、正片的看法、封面能不能直连。
const ROW: &str =
    "i.*, coalesce(playback.way, body.way) as way,
     case when playback.way is null then body.confidence else 'reachable' end as confidence,
     coalesce(body.evidence->>'frame_blocked' = 'true' and body.way <> 'embed' and playback.way is null, false) as frame_blocked,
     coalesce(body.playlist_only and body.way = 'direct' and playback.way is null
              and i.media_kind in ('video','voice'), false) as assembled,
     (cover.way is not distinct from 'direct') as cover_direct";

/// 最新列表：按最近见到的时间倒序。只包含当前这类浏览器看得到的作品。
pub async fn feed(pool: &PgPool, query: &FeedQuery<'_>) -> Result<Vec<FeedRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "select {ROW} {VISIBLE}
           and ($2::text is null or i.category = $2)
           and (not $3 or coalesce(playback.way, body.way) in ('direct', 'embed'))
           and ($4::timestamptz is null or (i.last_seen_at, i.id) < ($4, $5))
         order by i.last_seen_at desc, i.id desc
         limit $6"
    ))
    .bind(query.client_class.as_str())
    .bind(query.category)
    .bind(query.watchable_only)
    .bind(query.cursor.map(|cursor| cursor.last_seen_at))
    .bind(query.cursor.map(|cursor| cursor.id).unwrap_or(0))
    .bind(query.limit)
    .fetch_all(pool)
    .await
}

/// 推荐的一条候选：作品、它在当前浏览器上的看法、站内的打开和喜欢次数。
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct CandidateRow {
    #[sqlx(flatten)]
    pub item: ItemRow,
    pub way: String,
    pub confidence: String,
    pub cover_direct: bool,
    pub opens: i64,
    pub likes: i64,
}

#[derive(Clone, Debug)]
pub struct CandidateQuery<'a> {
    pub client_class: ClientClass,
    /// 从哪些分类里取。
    pub categories: &'a [String],
    /// 这些作品用户已经见过，不再取。
    pub seen: &'a [i64],
    /// 用户喜欢的标签：每个分类里另取一批带这些标签的。
    pub liked_tags: &'a [String],
    /// 标题匹配的兴趣词及别名，已转义 LIKE 通配符。
    pub title_patterns: &'a [String],
    /// 只要能在站内看的（直接播或嵌入）。
    pub watchable_only: bool,
    /// 沉浸模式只展示能在站内直接播放或阅读的作品。
    pub swipe_only: bool,
    pub kind: Option<&'a str>,
    /// 每个分类各取多少：热门榜、随机、按标签。
    pub hot: i64,
    pub random: i64,
    pub tagged: i64,
    /// 随机样本从哪里开始取（0 到 1）。
    pub shuffle_from: f32,
}

/// 取推荐的候选。每个分类取三批：热门榜靠前的、一段随机样本、带用户喜欢标签的。
/// 三批可能重叠，调用方按编号去重。
pub async fn candidates(
    pool: &PgPool,
    query: &CandidateQuery<'_>,
) -> Result<Vec<CandidateRow>, sqlx::Error> {
    // 每一批都在可见范围内各自限量：先限量再过滤的话，名额会被看不到的作品占掉。
    let filters = "
           and i.category = c.category
           and i.id <> all($3)
           and (not $4 or coalesce(playback.way, body.way) in ('direct', 'embed'))
           and ($11::text is null or i.media_kind = $11)
           and (not $5 or (i.media_kind in ('video','comic','voice','novel','article') and coalesce(playback.way, body.way) in ('direct','embed')))";
    sqlx::query_as(&format!(
        "select {ROW},
                coalesce(st.opens, 0) as opens, coalesce(st.likes, 0) as likes
         from unnest($2::text[]) as c (category)
         cross join lateral (
             (select i.id {VISIBLE} {filters} and i.hot_rank is not null
               order by i.hot_rank, i.hot_seen_at desc limit $6)
             union
             (select i.id {VISIBLE} {filters} and i.shuffle >= $9
               order by i.shuffle limit $7)
             union
             (select i.id {VISIBLE} {filters} and i.shuffle < $9
               order by i.shuffle limit $7)
             union
             (select i.id {VISIBLE} {filters} and cardinality($10::text[]) > 0
               and (i.tags && $10 or i.title ilike any($12::text[]))
               order by i.shuffle limit $8)
         ) pick
         join items i on i.id = pick.id
         join source_capabilities body
           on body.source_key = i.source_key
          and body.client_class = $1
          and body.part = case i.media_kind
                when 'video' then 'video' when 'voice' then 'audio' when 'comic' then 'image'
                when 'novel' then 'text' when 'article' then 'text' end
         left join recent_playback playback on playback.item_id = i.id and playback.client_class = $1
         left join source_capabilities cover
           on cover.source_key = i.source_key
          and cover.client_class = $1
          and cover.part = 'cover'
         left join item_stats st on st.item_id = i.id"
    ))
    .bind(query.client_class.as_str())
    .bind(query.categories)
    .bind(query.seen)
    .bind(query.watchable_only)
    .bind(query.swipe_only)
    .bind(query.hot)
    .bind(query.random)
    .bind(query.tagged)
    .bind(query.shuffle_from)
    .bind(query.liked_tags)
    .bind(query.kind)
    .bind(query.title_patterns)
    .fetch_all(pool)
    .await
}

/// 当前这类浏览器看得到内容的分类，以及各有多少条。
pub async fn category_counts(
    pool: &PgPool,
    client_class: ClientClass,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(&format!(
        "select i.category, count(*) {VISIBLE} group by i.category order by i.category"
    ))
    .bind(client_class.as_str())
    .fetch_all(pool)
    .await
}

#[derive(sqlx::FromRow)]
pub struct SuggestionRow {
    pub category: String,
    pub media_kind: String,
    pub title: String,
    pub tags: Vec<String>,
}

/// 每类只取最近一批可见作品，用来生成搜索提示，不修改作品或推荐画像。
pub async fn suggestion_rows(
    pool: &PgPool,
    class: ClientClass,
) -> Result<Vec<SuggestionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "select category, media_kind, title, tags from (
           select i.category, i.media_kind, i.title, i.tags,
                  row_number() over (partition by i.category order by i.last_seen_at desc, i.id desc) as n
           {VISIBLE}
         ) recent where n <= 500"
    ))
    .bind(class.as_str())
    .fetch_all(pool)
    .await
}

/// 看得到的作品里最常见的标签。
pub async fn top_tags(
    pool: &PgPool,
    client_class: ClientClass,
    limit: i64,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(&format!(
        "select t.tag, count(*) as uses
         from (select i.tags {VISIBLE}) visible
         cross join lateral unnest(visible.tags) as t (tag)
         group by t.tag order by uses desc, t.tag limit $2"
    ))
    .bind(client_class.as_str())
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug)]
pub struct SearchQuery<'a> {
    pub client_class: ClientClass,
    /// 标题里要包含的文字（已转义 LIKE 通配符）。
    pub patterns: &'a [String],
    /// 可以命中的标签：原词清理后的写法，以及别名表里的统一写法。
    pub tags: &'a [String],
    pub category: Option<&'a str>,
    pub offset: i64,
    pub limit: i64,
}

/// 搜索：每种形态内按标签、热度排序，再交错分页。
pub async fn search(pool: &PgPool, query: &SearchQuery<'_>) -> Result<Vec<FeedRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "select {ROW} {VISIBLE}
           and (i.tags && $3 or i.title ilike any($2::text[]) or i.subtitle ilike any($2)
                or exists (select 1 from jsonb_array_elements_text(i.source_tags || i.authors) t(tag)
                           where t.tag ilike any($2)))
           and ($4::text is null or i.category = $4 or i.media_kind = $4)
         order by row_number() over (partition by i.media_kind
                  order by (i.tags && $3) desc, i.hot_rank nulls last,
                  (select st.opens from item_stats st where st.item_id = i.id) desc nulls last,
                  i.last_seen_at desc, i.id desc), (i.tags && $3) desc, i.id desc
         offset $5 limit $6"
    ))
    .bind(query.client_class.as_str())
    .bind(query.patterns)
    .bind(query.tags)
    .bind(query.category)
    .bind(query.offset)
    .bind(query.limit)
    .fetch_all(pool)
    .await
}

/// 一批作品里对当前浏览器可见的那些，顺序不保证。收藏和历史用它刷新卡片。
pub async fn visible_by_ids(
    pool: &PgPool,
    client_class: ClientClass,
    ids: &[i64],
) -> Result<Vec<FeedRow>, sqlx::Error> {
    sqlx::query_as(&format!("select {ROW} {VISIBLE} and i.id = any($2)"))
        .bind(client_class.as_str())
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// 记一批打开和喜欢。只给目录里有的作品记，编号不存在的悄悄略过。
pub async fn bump_stats(
    pool: &PgPool,
    opens: &[i64],
    likes: &[i64],
    unlikes: &[i64],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into item_stats (item_id, opens, likes)
         select i.id,
                (select count(*) from unnest($1::bigint[]) as o (id) where o.id = i.id),
                greatest(
                    (select count(*) from unnest($2::bigint[]) as l (id) where l.id = i.id)
                      - (select count(*) from unnest($3::bigint[]) as u (id) where u.id = i.id),
                    0)
         from items i
         where i.id = any($1) or i.id = any($2) or i.id = any($3)
         on conflict (item_id) do update set
             opens = item_stats.opens + excluded.opens,
             likes = greatest(
                 item_stats.likes
                   + (select count(*) from unnest($2::bigint[]) as l (id) where l.id = item_stats.item_id)
                   - (select count(*) from unnest($3::bigint[]) as u (id) where u.id = item_stats.item_id),
                 0),
             updated_at = now()",
    )
    .bind(opens)
    .bind(likes)
    .bind(unlikes)
    .execute(pool)
    .await?;
    Ok(())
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

/// 还没有封面小图、又需要一张的作品：源已准入，而且至少有一类浏览器取不到它的封面
/// （`all` 为真时不看这一条，所有作品都要）。
/// 热门榜上的和最近见到的优先。取过但失败的，过了 `retry_days` 天再试。
pub async fn thumb_targets(
    pool: &PgPool,
    source_key: Option<&str>,
    all: bool,
    retry_days: i32,
    limit: i64,
) -> Result<Vec<ItemRow>, sqlx::Error> {
    sqlx::query_as(
        "select i.* from items i
         join sources s
           on s.key = i.source_key
          and s.status = 'admitted' and s.present and s.eligibility = 'ok'
         where i.cover_url <> ''
           and ($1::text is null or i.source_key = $1)
           and (i.thumb_state = ''
                or (i.thumb_state = 'failed'
                    and i.thumb_tried_at < now() - make_interval(days => $2)))
           and ($4 or exists (select 1 from source_capabilities c
                       where c.source_key = i.source_key and c.part = 'cover' and c.way = 'hidden'))
         order by i.hot_rank nulls last, i.last_seen_at desc, i.id desc
         limit $3",
    )
    .bind(source_key)
    .bind(retry_days)
    .bind(limit)
    .bind(all)
    .fetch_all(pool)
    .await
}

/// 记下一张封面小图的结果。`bytes` 为 `None` 表示没做成。
pub async fn set_thumb(pool: &PgPool, id: i64, bytes: Option<usize>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "update items set thumb_state = $2, thumb_bytes = $3, thumb_tried_at = now() where id = $1",
    )
    .bind(id)
    .bind(if bytes.is_some() { "ready" } else { "failed" })
    .bind(bytes.unwrap_or(0).min(i32::MAX as usize) as i32)
    .execute(pool)
    .await
    .map(|_| ())
}

/// 磁盘上所有封面小图加起来的字节数。
pub async fn thumb_total_bytes(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "select coalesce(sum(thumb_bytes), 0)::bigint from items where thumb_state = 'ready'",
    )
    .fetch_one(pool)
    .await
}

/// 不再需要小图的作品：源不是准入状态了，或者封面地址换了之后被清空。
/// 把它们的状态清掉并返回编号，调用方据此删文件。
pub async fn release_stale_thumbs(pool: &PgPool, limit: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "update items set thumb_state = '', thumb_bytes = 0
         where id in (
             select i.id from items i join sources s on s.key = i.source_key
             where i.thumb_state = 'ready'
               and (s.status <> 'admitted' or not s.present or s.eligibility <> 'ok'
                    or i.cover_url = '')
             limit $1)
         returning id",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// 还没让模型看过封面的作品：源已准入、有封面、没被标记。热门榜上的和最近见到的优先。
/// 回答用不了的，过了 `retry_days` 天再看一次。
pub async fn vision_targets(
    pool: &PgPool,
    source_key: Option<&str>,
    retry_days: i32,
    limit: i64,
) -> Result<Vec<ItemRow>, sqlx::Error> {
    sqlx::query_as(
        "select i.* from items i
         join sources s
           on s.key = i.source_key
          and s.status = 'admitted' and s.present and s.eligibility = 'ok'
         where i.cover_url <> '' and i.flag = ''
           and ($1::text is null or i.source_key = $1)
           and (i.vision_state = ''
                or (i.vision_state = 'failed'
                    and i.vision_tried_at < now() - make_interval(days => $2)))
         order by i.hot_rank nulls last, i.last_seen_at desc, i.id desc
         limit $3",
    )
    .bind(source_key)
    .bind(retry_days)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// 最近二十四小时让模型看过多少张。每天的额度按它算。
pub async fn vision_used_today(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "select count(*) from items where vision_tried_at > now() - interval '24 hours'",
    )
    .fetch_one(pool)
    .await
}

/// 写入模型的结论。地域和肤色只在模型给出了取值时覆盖原来的；标签接在已有标签后面。
pub async fn set_vision(
    pool: &PgPool,
    id: i64,
    region: &str,
    skin: &str,
    tags: &[String],
    flag: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "update items set
             vision_state = 'done', vision_tried_at = now(), vision_tags = $4, flag = $5,
             region = case when $2 <> '' then $2 else region end,
             skin = case when $3 <> '' then $3 else skin end,
             facet_source = case when $2 <> '' or $3 <> '' then 'model' else facet_source end,
             tags = array(select tag from unnest(tags) as tag where tag <> all (vision_tags))
                    || array(select tag from unnest($4::text[]) as tag
                             where tag <> all (array(select t from unnest(tags) as t
                                                     where t <> all (vision_tags))))
         where id = $1",
    )
    .bind(id)
    .bind(region)
    .bind(skin)
    .bind(tags)
    .bind(flag)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn set_vision_failed(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("update items set vision_state = 'failed', vision_tried_at = now() where id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}
