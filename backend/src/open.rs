//! 打开一条作品：源站页面地址、分集目录、嵌入页地址、漫画的图片地址清单。
//!
//! 这里经手的仍然只有地址和文字。图片地址交给浏览器，由浏览器直接向源站取；
//! 后台不读任何一张图。

use std::time::Duration;

use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::{
    host::HostError,
    play::signed_expiry,
    probe,
    state::AppState,
    store::{
        self,
        items::ItemRow,
        open::{Chapter, DetailRow, PageImage, PagesRow},
    },
    urlpolicy::MediaUrlPolicy,
};

/// 源站页面地址和分集目录变得慢，缓存一天。
const DETAIL_TTL: Duration = Duration::from_secs(24 * 3600);
/// 图片地址常带时效，默认只缓存一小时；地址自带更早的过期时间时以它为准。
const PAGES_TTL: Duration = Duration::from_secs(3600);
const MIN_PAGES_TTL: Duration = Duration::from_secs(60);
const SIGNED_URL_MARGIN: Duration = Duration::from_secs(120);
pub const MAX_CHAPTERS: usize = 2000;
pub const MAX_PAGES: usize = 1000;
/// 一话里最多替多少页去问源站要地址（延迟解析的页）。再多就截断，对源站保持克制。
pub const MAX_TOKEN_PAGES: usize = 40;
const MAX_DESCRIPTION_CHARS: usize = 4000;
/// 没有分话的作品在插件接口里用的章节编号。
pub const SINGLE_CHAPTER: &str = "_";

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// 这个源的图片需要在应用里还原或逐页授权，浏览器直连看不了。
    #[error("这个源的图片不能由浏览器直接显示")]
    Unsupported,
    #[error("源站这次没有给出可以直连的图片地址")]
    NoPages,
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// 作品在源站的页面地址、简介和分集目录。缓存有效就用缓存。
pub async fn detail(state: &AppState, item: &ItemRow) -> Result<DetailRow, OpenError> {
    if let Some(row) = store::open::detail(&state.db, item.id).await? {
        return Ok(row);
    }
    state
        .open_flights
        .run((item.id, "\u{0}detail".to_owned()), async {
            if let Some(row) = store::open::detail(&state.db, item.id).await? {
                return Ok(row);
            }
            let timeout = state.settings.host_timeout;
            let (source, id) = (item.source_key.clone(), item.source_item_id.clone());
            let value = state
                .host_call(move |host| host.invoke(&source, "detail", &[json!(id)], timeout))
                .await?;
            let parsed = parse_detail(&value, &state.url_policy);
            Ok(store::open::put_detail(
                &state.db,
                item.id,
                &parsed.page_url,
                &parsed.chapters,
                &parsed.description,
                OffsetDateTime::now_utc() + DETAIL_TTL,
            )
            .await?)
        })
        .await
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedDetail {
    pub page_url: String,
    pub chapters: Vec<Chapter>,
    pub description: String,
}

/// 从插件 `detail()` 的返回值里取出需要的三样。页面地址要过地址规则。
pub fn parse_detail(value: &Value, policy: &MediaUrlPolicy) -> ParsedDetail {
    let text = |value: &Value| match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    let mut chapters: Vec<Chapter> = value["chapters"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|chapter| {
            Some(Chapter {
                id: text(&chapter["id"]).filter(|id| id.chars().count() <= 200)?,
                title: text(&chapter["title"])
                    .map(|title| title.chars().take(200).collect())
                    .unwrap_or_default(),
            })
        })
        .take(MAX_CHAPTERS)
        .collect();
    if chapters.is_empty() {
        if let Some(id) = text(&value["singleChapterId"]) {
            chapters.push(Chapter {
                id,
                title: String::new(),
            });
        }
    }
    ParsedDetail {
        page_url: value["url"]
            .as_str()
            .and_then(|url| policy.check(url))
            .map(String::from)
            .unwrap_or_default(),
        chapters,
        description: value["description"]
            .as_str()
            .map(|text| text.trim().chars().take(MAX_DESCRIPTION_CHARS).collect())
            .unwrap_or_default(),
    }
}

/// 嵌入页的地址：有地址模板的源直接填编号，否则向插件要它的网页播放器地址。
pub async fn embed_url(
    state: &AppState,
    item: &ItemRow,
    template: Option<&str>,
    episode: &str,
) -> Option<String> {
    if let Some(url) = template
        .and_then(|template| probe::embed_url(template, &item.source_item_id, &state.url_policy))
    {
        return Some(url.into());
    }
    let timeout = state.settings.host_timeout;
    let (source, id) = (item.source_key.clone(), item.source_item_id.clone());
    let episode = if episode.is_empty() {
        SINGLE_CHAPTER.to_owned()
    } else {
        episode.to_owned()
    };
    let page = state
        .host_call(move |host| {
            host.invoke(&source, "webVideo", &[json!(id), json!(episode)], timeout)
        })
        .await
        .ok()?;
    page["url"]
        .as_str()
        .and_then(|url| state.url_policy.check(url))
        .map(String::from)
}

/// 一话的图片地址清单，以及有没有因为页数太多而截断。
#[derive(Clone, Debug, PartialEq)]
pub struct Pages {
    pub chapter: String,
    pub pages: Vec<PageImage>,
}

impl From<PagesRow> for Pages {
    fn from(row: PagesRow) -> Self {
        Self {
            chapter: row.chapter,
            pages: row.pages.0,
        }
    }
}

/// 取漫画一话的图片地址。`chapter` 为空表示第一话。
pub async fn pages(state: &AppState, item: &ItemRow, chapter: &str) -> Result<Pages, OpenError> {
    let chapter = if chapter.is_empty() {
        // 第一话的编号在详情里；详情取不到时按单话作品处理。
        match detail(state, item).await {
            Ok(row) => row
                .chapters
                .0
                .first()
                .map(|chapter| chapter.id.clone())
                .unwrap_or_else(|| SINGLE_CHAPTER.to_owned()),
            Err(OpenError::Database(error)) => return Err(error.into()),
            Err(_) => SINGLE_CHAPTER.to_owned(),
        }
    } else {
        chapter.to_owned()
    };
    if let Some(row) = store::open::pages(&state.db, item.id, &chapter).await? {
        return Ok(row.into());
    }
    state
        .open_flights
        .run((item.id, chapter.clone()), async {
            if let Some(row) = store::open::pages(&state.db, item.id, &chapter).await? {
                return Ok(row.into());
            }
            let policy = state.url_policy;
            let timeout = state.settings.host_timeout;
            let (source, id, wanted) = (
                item.source_key.clone(),
                item.source_item_id.clone(),
                chapter.clone(),
            );
            let pages = state
                .host_call(move |host| {
                    let can_resolve_image = host
                        .sources()?
                        .iter()
                        .any(|entry| entry.key == source && entry.can_resolve_image);
                    let value = host.invoke(&source, "chapter", &[json!(id), json!(wanted)], timeout)?;
                    Ok(parse_pages(&value, &policy, |index, token| {
                        if !can_resolve_image {
                            return None;
                        }
                        let request = json!({
                            "id": id, "chapterId": wanted, "index": index, "token": token, "retry": 0,
                        });
                        host.invoke(&source, "resolveImage", &[request], timeout).ok()
                    }))
                })
                .await??;
            if pages.is_empty() {
                return Err(OpenError::NoPages);
            }
            let now = OffsetDateTime::now_utc();
            let row =
                store::open::put_pages(&state.db, item.id, &chapter, &pages, now + pages_ttl(&pages, now))
                    .await?;
            Ok(row.into())
        })
        .await
}

fn pages_ttl(pages: &[PageImage], now: OffsetDateTime) -> Duration {
    // 只看前几页：同一话的地址用的是同一种签名。
    match pages
        .iter()
        .take(3)
        .filter_map(|page| signed_expiry(&page.url, now))
        .min()
    {
        Some(expiry) => (expiry - now)
            .unsigned_abs()
            .saturating_sub(SIGNED_URL_MARGIN)
            .clamp(MIN_PAGES_TTL, PAGES_TTL),
        None => PAGES_TTL,
    }
}

/// 把插件 `chapter()` 的返回值变成图片地址清单。
///
/// * 需要在应用里还原（`transform`）的图片浏览器显示不了：整话判为不支持。
/// * 只给了令牌的页通过 `resolve` 向插件要地址，最多要 [`MAX_TOKEN_PAGES`] 页，之后的截断。
/// * 过不了地址规则的页丢弃。
pub fn parse_pages(
    value: &Value,
    policy: &MediaUrlPolicy,
    mut resolve: impl FnMut(usize, &Value) -> Option<Value>,
) -> Result<Vec<PageImage>, OpenError> {
    let size = |value: &Value| {
        value
            .as_u64()
            .filter(|size| (1..=100_000).contains(size))
            .map(|size| size as u32)
    };
    let mut pages = Vec::new();
    let mut resolved = 0;
    for (index, page) in value["pages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(MAX_PAGES)
        .enumerate()
    {
        if !page["transform"].is_null() {
            return Err(OpenError::Unsupported);
        }
        let image = match page["url"].as_str() {
            Some(_) => page.clone(),
            None if !page["token"].is_null() => {
                if resolved == MAX_TOKEN_PAGES {
                    break;
                }
                resolved += 1;
                match resolve(index, &page["token"]) {
                    Some(image) if image["transform"].is_null() => image,
                    Some(_) => return Err(OpenError::Unsupported),
                    None => continue,
                }
            }
            None => continue,
        };
        let Some(url) = image["url"].as_str().and_then(|url| policy.check(url)) else {
            continue;
        };
        pages.push(PageImage {
            url: url.into(),
            width: size(&image["width"]).or_else(|| size(&page["width"])),
            height: size(&image["height"]).or_else(|| size(&page["height"])),
        });
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> MediaUrlPolicy {
        MediaUrlPolicy::strict()
    }

    #[test]
    fn reads_page_address_chapters_and_description() {
        let parsed = parse_detail(
            &json!({
                "url": "https://www.example.com/w/1#top",
                "description": "  简介  ",
                "chapters": [{"id": "c1", "title": "第一话"}, {"id": 2}, {"title": "没有编号"}],
                "singleChapterId": "ignored"
            }),
            &policy(),
        );
        assert_eq!(parsed.page_url, "https://www.example.com/w/1");
        assert_eq!(parsed.description, "简介");
        assert_eq!(
            parsed.chapters,
            [
                Chapter {
                    id: "c1".into(),
                    title: "第一话".into()
                },
                Chapter {
                    id: "2".into(),
                    title: String::new()
                },
            ]
        );
    }

    #[test]
    fn single_chapter_works_and_unsafe_addresses_are_dropped() {
        let parsed = parse_detail(
            &json!({"url": "http://192.168.0.2/w/1", "chapters": null, "singleChapterId": 77}),
            &policy(),
        );
        assert_eq!(parsed.page_url, "");
        assert_eq!(
            parsed.chapters,
            [Chapter {
                id: "77".into(),
                title: String::new()
            }]
        );
        assert_eq!(parse_detail(&json!({}), &policy()), ParsedDetail::default());
    }

    #[test]
    fn page_lists_keep_only_addresses_a_browser_can_fetch() {
        let value = json!({"pages": [
            {"url": "https://img.example.org/1.jpg", "width": 800, "height": 1200},
            {"url": "http://10.0.0.9/2.jpg"},
            {"token": "t3"},
            {"token": "t4"},
            {"nothing": true}
        ]});
        let mut asked = Vec::new();
        let pages = parse_pages(&value, &policy(), |index, token| {
            asked.push((index, token.clone()));
            (token == "t3").then(|| json!({"url": "https://img.example.org/3.jpg", "width": 640}))
        })
        .unwrap();
        assert_eq!(asked, [(2, json!("t3")), (3, json!("t4"))]);
        assert_eq!(
            pages,
            [
                PageImage {
                    url: "https://img.example.org/1.jpg".into(),
                    width: Some(800),
                    height: Some(1200)
                },
                PageImage {
                    url: "https://img.example.org/3.jpg".into(),
                    width: Some(640),
                    height: None
                },
            ]
        );
    }

    #[test]
    fn scrambled_images_are_refused_and_token_lookups_are_capped() {
        let scrambled = json!({"pages": [{"url": "https://img.example.org/1.jpg",
            "transform": {"type": "unscramble-strips", "segments": 10}}]});
        assert!(matches!(
            parse_pages(&scrambled, &policy(), |_, _| None),
            Err(OpenError::Unsupported)
        ));
        let tokens: Vec<Value> = (0..100).map(|n| json!({"token": n})).collect();
        let mut calls = 0;
        let pages = parse_pages(&json!({"pages": tokens}), &policy(), |index, _| {
            calls += 1;
            Some(json!({"url": format!("https://img.example.org/{index}.jpg")}))
        })
        .unwrap();
        assert_eq!((calls, pages.len()), (MAX_TOKEN_PAGES, MAX_TOKEN_PAGES));
    }

    #[test]
    fn signed_page_addresses_shorten_the_cache() {
        let now = OffsetDateTime::now_utc();
        let plain = [PageImage {
            url: "https://img.example.org/1.jpg".into(),
            width: None,
            height: None,
        }];
        assert_eq!(pages_ttl(&plain, now), PAGES_TTL);
        let soon = now.unix_timestamp() + 600;
        let signed = [PageImage {
            url: format!("https://img.example.org/1.jpg?expires={soon}"),
            width: None,
            height: None,
        }];
        let ttl = pages_ttl(&signed, now);
        assert!(
            ttl <= Duration::from_secs(480) && ttl >= Duration::from_secs(470),
            "{ttl:?}"
        );
    }
}
