//! 抓取：调用插件的列表方法，把作品的文字信息和封面地址记进目录。
//!
//! 抓取只读列表页。封面和正片的地址只记录，不下载。

use serde::Serialize;
use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::{
    content_policy::ContentPolicy,
    host::{HostError, SourceDescriptor},
    state::AppState,
    store::{
        self,
        items::{CrawlRecord, NewItem},
    },
    tags::{orientation, TagBook},
    urlpolicy::MediaUrlPolicy,
};

/// 第一期收进目录的作品类型。
const INDEXED_KINDS: [&str; 5] = ["video", "voice", "comic", "novel", "article"];
const MAX_PAGES: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum CrawlError {
    #[error("没有这个源")]
    UnknownSource,
    #[error("这个源不在收录范围内：{0}")]
    NotEligible(String),
    #[error("这个源没有可用的列表入口")]
    NoFeed,
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CrawlOutcome {
    /// 首选入口。
    pub feed: String,
    /// 实际读到内容的全部入口，按读的顺序。
    pub feeds: Vec<String>,
    /// 读取失败的次要入口。
    pub failed_feeds: Vec<String>,
    /// 首选入口读了几页。
    pub pages: u32,
    /// 这次从热门榜记下名次的条数。
    pub ranked: usize,
    /// 列表里读到的条数。
    pub seen: usize,
    /// 其中新入库的条数。
    pub added: usize,
    /// 被内容底线丢弃的条数。
    pub filtered: usize,
    /// 类型不收或字段不全而跳过的条数。
    pub skipped: usize,
}

/// 一条列表项的处理结果。只作返回值，立刻被拆开，不成批存放，所以不必装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Mapped {
    Keep(NewItem),
    /// 命中内容底线。
    Filtered,
    /// 类型不收、缺编号或缺标题。
    Skipped,
}

/// 一次抓取要读的一个列表入口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedPlan {
    pub feed: String,
    /// 这个入口是源站的热门榜：读到的顺序记为名次。
    pub hot: bool,
    pub pages: u32,
}

/// 一个源要读哪些入口：首选入口（与仓库一致）、热门榜、最新。同一个入口只读一次。
/// 热门榜只取前两页：推荐要的是榜首那些，不是整张榜。
pub fn plan(source: &SourceDescriptor, pages: u32) -> Vec<FeedPlan> {
    let pages = pages.clamp(1, MAX_PAGES);
    let hot = source.hot_feed();
    let mut plans: Vec<FeedPlan> = Vec::new();
    let candidates = [
        source.crawl_feed().map(|feed| (feed, pages)),
        hot.map(|feed| (feed, pages.min(2))),
        source.latest_feed().map(|feed| (feed, pages)),
    ];
    for (feed, pages) in candidates.into_iter().flatten() {
        if plans.iter().any(|plan| plan.feed == feed) {
            continue;
        }
        plans.push(FeedPlan {
            feed: feed.to_owned(),
            hot: hot == Some(feed),
            pages,
        });
    }
    plans
}

/// 抓取一个源：按 [`plan`] 逐个入口读前几页。首选入口失败算整次失败；
/// 其余入口失败只记录，不影响已经读到的内容。
pub async fn crawl_source(
    state: &AppState,
    key: &str,
    pages: u32,
) -> Result<CrawlOutcome, CrawlError> {
    let row = store::sources::get(&state.db, key)
        .await?
        .ok_or(CrawlError::UnknownSource)?;
    if !row.eligible() {
        return Err(CrawlError::NotEligible(if row.present {
            row.eligibility
        } else {
            "plugin_removed".to_owned()
        }));
    }
    let descriptor = state
        .host_call(|host| host.sources())
        .await?
        .into_iter()
        .find(|source| source.key == key)
        .ok_or(CrawlError::UnknownSource)?;
    let plans = plan(&descriptor, pages);
    let Some(primary) = plans.first() else {
        return Err(CrawlError::NoFeed);
    };
    let mut outcome = CrawlOutcome {
        feed: primary.feed.clone(),
        ..CrawlOutcome::default()
    };
    for (index, plan) in plans.iter().enumerate() {
        match crawl_feed(state, &descriptor, plan, &mut outcome).await {
            Ok(()) => outcome.feeds.push(plan.feed.clone()),
            Err(CrawlError::Host(error)) if index > 0 => {
                tracing::warn!(source = %key, feed = %plan.feed, %error, "一个次要入口抓取失败");
                outcome.failed_feeds.push(plan.feed.clone());
            }
            Err(error) => return Err(error),
        }
    }
    Ok(outcome)
}

/// 读一个入口的前几页并入库。首选入口的页数记进 `outcome.pages`。
async fn crawl_feed(
    state: &AppState,
    descriptor: &SourceDescriptor,
    plan: &FeedPlan,
    outcome: &mut CrawlOutcome,
) -> Result<(), CrawlError> {
    let key = descriptor.key.as_str();
    let feed = plan.feed.as_str();
    let primary = outcome.feed == plan.feed;
    let mut cursor: Option<String> = None;
    // 热门榜上的名次：按源站给的原始顺序数，被丢弃的条目也占名次。
    let mut rank: i32 = 0;
    for page in 1..=plan.pages {
        let started_at = OffsetDateTime::now_utc();
        let mut options = json!({"page": page, "options": {}});
        if let Some(cursor) = &cursor {
            options["cursor"] = json!(cursor);
        }
        let timeout = state.settings.host_timeout;
        let source_key = key.to_owned();
        let feed_key = feed.to_owned();
        let reply = state
            .host_call(move |host| {
                host.invoke(&source_key, "feed", &[json!(feed_key), options], timeout)
            })
            .await;
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                store::items::record_crawl(
                    &state.db,
                    &CrawlRecord {
                        source_key: key,
                        feed_key: feed,
                        page: page as i32,
                        ok: false,
                        seen: 0,
                        added: 0,
                        filtered: 0,
                        error_code: &error.code,
                        error_message: &truncate(&error.message, 500),
                        started_at,
                    },
                )
                .await?;
                return Err(error.into());
            }
        };

        let raw = list_items(&reply);
        let mut keep = Vec::new();
        let (mut filtered, mut skipped) = (0, 0);
        for value in &raw {
            rank += 1;
            match map_item(
                descriptor,
                value,
                &state.url_policy,
                &state.content_policy,
                &state.tags,
            ) {
                Mapped::Keep(mut item) => {
                    item.hot_rank = plan.hot.then_some(rank);
                    keep.push(item);
                }
                Mapped::Filtered => filtered += 1,
                Mapped::Skipped => skipped += 1,
            }
        }
        let (_, added) = store::items::upsert(&state.db, key, &keep).await?;
        store::items::record_crawl(
            &state.db,
            &CrawlRecord {
                source_key: key,
                feed_key: feed,
                page: page as i32,
                ok: true,
                seen: raw.len() as i32,
                added: added as i32,
                filtered: filtered as i32,
                error_code: "",
                error_message: "",
                started_at,
            },
        )
        .await?;
        if primary {
            outcome.pages = page;
        }
        if plan.hot {
            outcome.ranked += keep.len();
        }
        outcome.seen += raw.len();
        outcome.added += added;
        outcome.filtered += filtered;
        outcome.skipped += skipped;

        cursor = reply["cursor"].as_str().map(str::to_owned);
        if raw.is_empty() || reply["hasNext"] != true {
            break;
        }
    }
    Ok(())
}

/// 列表方法返回 `{items}` 或 `{sections: [{items}]}`，这里摊平成一个序列。
fn list_items(reply: &Value) -> Vec<Value> {
    if let Some(items) = reply["items"].as_array() {
        return items.clone();
    }
    reply["sections"]
        .as_array()
        .map(|sections| {
            sections
                .iter()
                .filter_map(|section| section["items"].as_array())
                .flatten()
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// 只接受明确的正整数；插件常用 0 表示未知。
pub fn page_count(value: &Value) -> Option<i32> {
    value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| *n > 0)
}

/// 把插件给的一条 WorkItem 变成目录里的一行。
pub fn map_item(
    source: &SourceDescriptor,
    value: &Value,
    url_policy: &MediaUrlPolicy,
    content_policy: &ContentPolicy,
    tag_book: &TagBook,
) -> Mapped {
    let text = |name: &str| value[name].as_str().map(str::trim).unwrap_or_default();
    let id = match &value["id"] {
        Value::String(id) => id.trim().to_owned(),
        Value::Number(id) => id.to_string(),
        _ => String::new(),
    };
    let title = text("title");
    // 帖子类结果（presentation）不是独立作品，不进目录。
    if id.is_empty() || id.len() > 512 || title.is_empty() || !value["presentation"].is_null() {
        return Mapped::Skipped;
    }
    let media_kind = Some(text("mediaKind"))
        .filter(|kind| !kind.is_empty())
        .unwrap_or(&source.kind);
    if !INDEXED_KINDS.contains(&media_kind)
        || (media_kind == "article") != (source.category == "feed")
    {
        return Mapped::Skipped;
    }
    let source_tags = strings(&value["tags"], 64, 64);
    let authors = strings(&value["authors"], 16, 100);
    let subtitle = text("subtitle");
    let checked = [
        title,
        subtitle,
        text("category"),
        text("badge"),
        text("uploader"),
    ]
    .into_iter()
    .chain(source_tags.iter().map(String::as_str))
    .chain(authors.iter().map(String::as_str));
    if content_policy.blocked_term(checked).is_some() {
        return Mapped::Filtered;
    }
    let cover_aspect = value["coverAspect"]
        .as_f64()
        .filter(|aspect| (0.2..=5.0).contains(aspect))
        .map(|aspect| aspect as f32);
    let tags = tag_book.normalize_all(&source.key, media_kind, &source_tags);
    let facets = tag_book.facets(&source.category, title, &source_tags, &tags);
    Mapped::Keep(NewItem {
        source_item_id: id,
        media_kind: media_kind.to_owned(),
        category: source.category.clone(),
        title: truncate(title, 500),
        subtitle: truncate(subtitle, 1000),
        landing_url: url_policy
            .check(text("url"))
            .map(String::from)
            .unwrap_or_default(),
        cover_url: url_policy
            .check(text("cover"))
            .map(String::from)
            .unwrap_or_default(),
        cover_aspect,
        orientation: orientation(cover_aspect).to_owned(),
        region: facets.region.to_owned(),
        skin: facets.skin.to_owned(),
        hot_rank: None,
        tags,
        page_count: if media_kind == "comic" {
            page_count(&value["pages"])
        } else {
            None
        },
        duration_seconds: duration_seconds(&value["duration"]),
        language: truncate(text("language"), 16),
        source_tags,
        authors,
    })
}

/// 字符串数组；元素也可以是带 `name` 或 `label` 的对象。去重、去空、限长、限数量。
fn strings(value: &Value, max_items: usize, max_chars: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let text = entry
            .as_str()
            .or_else(|| entry["name"].as_str())
            .or_else(|| entry["label"].as_str())
            .map(str::trim)
            .unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        let text = truncate(text, max_chars);
        if !out.contains(&text) {
            out.push(text);
        }
        if out.len() == max_items {
            break;
        }
    }
    out
}

/// 时长可能是秒数，也可能是 `1:02:03` 或 `12:34` 这样的文字。
fn duration_seconds(value: &Value) -> Option<i32> {
    const MAX: i64 = 48 * 3600;
    let seconds = match value {
        Value::Number(number) => number.as_f64()?.round() as i64,
        Value::String(text) => {
            let mut total: i64 = 0;
            let mut parts = 0;
            for part in text.trim().split(':') {
                let number: i64 = part
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n| (0..100_000).contains(n))?;
                total = total * 60 + number;
                parts += 1;
            }
            if !(1..=3).contains(&parts) {
                return None;
            }
            total
        }
        _ => return None,
    };
    (1..=MAX).contains(&seconds).then_some(seconds as i32)
}

fn truncate(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => text[..end].to_owned(),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> SourceDescriptor {
        SourceDescriptor {
            key: "demo".into(),
            kind: "video".into(),
            category: "adult".into(),
            ..SourceDescriptor::default()
        }
    }

    fn map(value: Value) -> Mapped {
        map_item(
            &source(),
            &value,
            &MediaUrlPolicy::strict(),
            &ContentPolicy::builtin(),
            &TagBook::builtin(),
        )
    }

    #[test]
    fn maps_work_items() {
        let Mapped::Keep(item) = map(json!({
            "id": 42, "title": "  示例标题  ", "subtitle": "简介",
            "cover": "https://img.example.com/42.jpg#x", "coverAspect": 1.78, "duration": "1:02:03",
            "language": "ja", "tags": ["黑丝", {"name": "Cosplay"}, "黑丝", ""],
            "authors": ["作者甲"], "views": 100
        })) else {
            panic!("应当保留");
        };
        assert_eq!(item.source_item_id, "42");
        assert_eq!(item.title, "示例标题");
        assert_eq!(item.media_kind, "video");
        assert_eq!(item.category, "adult");
        assert_eq!(item.cover_url, "https://img.example.com/42.jpg");
        assert_eq!(item.cover_aspect, Some(1.78));
        assert_eq!(item.duration_seconds, Some(3723));
        assert_eq!(item.source_tags, ["黑丝", "Cosplay"]);
        assert_eq!(item.authors, ["作者甲"]);
        assert_eq!(item.tags, ["丝袜", "角色扮演"]);
        assert_eq!(item.orientation, "landscape");
        assert_eq!(item.hot_rank, None);
    }

    #[test]
    fn plans_the_primary_hot_and_latest_feeds_once_each() {
        let mut source = source();
        source.feeds = vec!["latest".into(), "hot".into(), "category".into()];
        source.default_feed = "latest".into();
        let feeds = |source: &SourceDescriptor, pages| {
            plan(source, pages)
                .into_iter()
                .map(|plan| (plan.feed, plan.hot, plan.pages))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            feeds(&source, 5),
            [("latest".to_owned(), false, 5), ("hot".to_owned(), true, 2)]
        );
        // 首选入口本身就是热门榜时只读一次，并记名次。
        source.default_feed.clear();
        assert_eq!(
            feeds(&source, 1),
            [("hot".to_owned(), true, 1), ("latest".to_owned(), false, 1)]
        );
        source.feeds = vec!["category".into()];
        assert_eq!(feeds(&source, 9), [("category".to_owned(), false, 5)]);
        source.feeds.clear();
        assert!(plan(&source, 1).is_empty());
    }

    #[test]
    fn drops_unsafe_covers_and_odd_values() {
        let Mapped::Keep(item) = map(json!({
            "id": "a", "title": "t", "cover": "http://10.0.0.1/a.jpg",
            "coverAspect": 99, "duration": "abc", "mediaKind": "comic"
        })) else {
            panic!("应当保留");
        };
        assert_eq!(item.cover_url, "");
        assert_eq!(item.cover_aspect, None);
        assert_eq!(item.duration_seconds, None);
        assert_eq!(item.media_kind, "comic");
    }

    #[test]
    fn skips_incomplete_or_unindexed_items() {
        assert_eq!(map(json!({"title": "没有编号"})), Mapped::Skipped);
        assert_eq!(map(json!({"id": "a", "title": "  "})), Mapped::Skipped);
        assert_eq!(
            map(json!({"id": "a", "title": "t", "mediaKind": "tavern"})),
            Mapped::Skipped
        );
        assert_eq!(
            map(json!({"id": "a", "title": "t", "presentation": "post"})),
            Mapped::Skipped
        );
    }

    #[test]
    fn filters_items_that_hit_the_content_policy() {
        assert_eq!(
            map(json!({"id": "a", "title": "普通标题", "tags": ["loli"]})),
            Mapped::Filtered
        );
        assert_eq!(
            map(json!({"id": "a", "title": "酒店换脸"})),
            Mapped::Filtered
        );
        assert_eq!(
            map(json!({"id": "a", "title": "普通标题", "authors": ["shota"]})),
            Mapped::Filtered
        );
    }

    #[test]
    fn parses_durations() {
        assert_eq!(duration_seconds(&json!(95)), Some(95));
        assert_eq!(duration_seconds(&json!(95.4)), Some(95));
        assert_eq!(duration_seconds(&json!("12:34")), Some(754));
        assert_eq!(duration_seconds(&json!("45")), Some(45));
        assert_eq!(duration_seconds(&json!("1:00:00")), Some(3600));
        assert_eq!(duration_seconds(&json!("1:2:3:4")), None);
        assert_eq!(duration_seconds(&json!(0)), None);
        assert_eq!(duration_seconds(&json!(-5)), None);
        assert_eq!(duration_seconds(&json!("999999:00:00")), None);
        assert_eq!(duration_seconds(&json!(null)), None);
    }

    #[test]
    fn flattens_sections() {
        let reply = json!({"sections": [{"title": "甲", "items": [{"id": 1}]}, {"items": [{"id": 2}, {"id": 3}]}]});
        assert_eq!(list_items(&reply).len(), 3);
        assert_eq!(list_items(&json!({"items": [{"id": 1}]})).len(), 1);
        assert!(list_items(&json!({})).is_empty());
    }

    #[test]
    fn truncates_on_character_boundaries() {
        assert_eq!(truncate("黑丝白丝", 2), "黑丝");
        assert_eq!(truncate("ab", 5), "ab");
    }
}
