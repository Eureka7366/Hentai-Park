//! 打开一条作品：源站页面地址、分集目录、嵌入页地址、漫画的图片地址清单、小说一章的正文。
//!
//! 这里经手的只有地址和文字。图片地址交给浏览器，由浏览器直接向源站取，这里不读任何一张图；
//! 小说正文是文字，由后台取来、存下、发给用户。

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
        open::{Chapter, DetailRow, PageImage, PagesRow, TextRow},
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
/// 音轨编号包含完整的作品路径和轨道后缀，非 ASCII 路径通常经过百分号编码。
pub const MAX_EPISODE_CHARS: usize = 768;
pub const MAX_PAGES: usize = 1000;
/// 一话里最多替多少页去问源站要地址（延迟解析的页）。再多就截断，对源站保持克制。
pub const MAX_TOKEN_PAGES: usize = 40;
const MAX_DESCRIPTION_CHARS: usize = 4000;
/// 小说正文变得慢，缓存三十天。
const TEXT_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
/// 一章正文最多留这么多字节，超出的截断。要比出口检查给 JSON 的 1 MiB 小得多。
pub const MAX_TEXT_BYTES: usize = 600 * 1024;
const MAX_PARAGRAPH_CHARS: usize = 20_000;
/// 没有分话的作品在插件接口里用的章节编号。
pub const SINGLE_CHAPTER: &str = "_";

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// 这个源的图片需要在应用里还原或逐页授权，浏览器直连看不了。
    #[error("这个源的图片不能由浏览器直接显示")]
    Unsupported,
    #[error("源站这次没有给出可以直连的图片地址")]
    NoPages,
    #[error("源站这次没有给出正文")]
    NoText,
    /// 正文里有不允许出现的内容。
    #[error("这一章不能显示")]
    Blocked,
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
            if item.media_kind == "comic" {
                let total = crate::crawl::page_count(&value["pages"]);
                let first = value["chapters"]
                    .as_array()
                    .and_then(|chapters| chapters.first())
                    .and_then(|chapter| crate::crawl::page_count(&chapter["count"]));
                store::open::save_counts(&state.db, item.id, total, first).await?;
            }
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
    let id_limit = if value["voiceRoot"].is_object() {
        MAX_EPISODE_CHARS
    } else {
        200
    };
    let mut chapters: Vec<Chapter> = value["chapters"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|chapter| {
            Some(Chapter {
                id: text(&chapter["id"]).filter(|id| id.chars().count() <= id_limit)?,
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
    if let Some(url) = template.and_then(|template| {
        probe::episode_embed_url(template, &item.source_item_id, episode, &state.url_policy)
    }) {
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

/// 格子只需张数。详情没有时取首话清单的原始长度，不逐页解析令牌。
pub async fn page_count(state: &AppState, item: &ItemRow) -> Result<i32, OpenError> {
    if let Some(n) = item.page_count.or(item.first_page_count) {
        return Ok(n);
    }
    let chapter = first_chapter(state, item).await?;
    state
        .open_flights
        .run((item.id, chapter.clone()), async {
            if let Some(n) = store::open::known_count(&state.db, item.id).await? {
                return Ok(n);
            }
            let timeout = state.settings.host_timeout;
            let (source, id) = (item.source_key.clone(), item.source_item_id.clone());
            let count = state
                .host_call(move |host| {
                    let value =
                        host.invoke(&source, "chapter", &[json!(id), json!(chapter)], timeout)?;
                    Ok(raw_count(&value))
                })
                .await?
                .ok_or(OpenError::NoPages)?;
            store::open::save_counts(&state.db, item.id, None, Some(count)).await?;
            Ok(count)
        })
        .await
}

fn raw_count(value: &Value) -> Option<i32> {
    i32::try_from(value["pages"].as_array()?.len())
        .ok()
        .filter(|n| *n > 0)
}

/// 取漫画一话的图片地址。`chapter` 为空表示第一话。
pub async fn pages(state: &AppState, item: &ItemRow, chapter: &str) -> Result<Pages, OpenError> {
    let default_chapter = chapter.is_empty();
    let chapter = if default_chapter {
        first_chapter(state, item).await?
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
            let (count, pages) = state
                .host_call(move |host| {
                    let can_resolve_image = host
                        .sources()?
                        .iter()
                        .any(|entry| entry.key == source && entry.can_resolve_image);
                    let value = host.invoke(&source, "chapter", &[json!(id), json!(wanted)], timeout)?;
                    Ok((raw_count(&value), parse_pages(&value, &policy, |index, token| {
                        if !can_resolve_image {
                            return None;
                        }
                        let request = json!({
                            "id": id, "chapterId": wanted, "index": index, "token": token, "retry": 0,
                        });
                        host.invoke(&source, "resolveImage", &[request], timeout).ok()
                    })))
                })
                .await?;
            if default_chapter {
                store::open::save_counts(&state.db, item.id, None, count).await?;
            }
            let pages = pages?;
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

/// 第一话（章）的编号在详情里；详情取不到时按单话作品处理。
async fn first_chapter(state: &AppState, item: &ItemRow) -> Result<String, OpenError> {
    match detail(state, item).await {
        Ok(row) => Ok(row
            .chapters
            .0
            .first()
            .map(|chapter| chapter.id.clone())
            .unwrap_or_else(|| SINGLE_CHAPTER.to_owned())),
        Err(OpenError::Database(error)) => Err(error.into()),
        Err(_) => Ok(SINGLE_CHAPTER.to_owned()),
    }
}

/// 取小说一章的正文。`chapter` 为空表示第一章。正文存下来，所有人共用。
pub async fn text(state: &AppState, item: &ItemRow, chapter: &str) -> Result<TextRow, OpenError> {
    let chapter = if chapter.is_empty() {
        first_chapter(state, item).await?
    } else {
        chapter.to_owned()
    };
    if let Some(row) = store::open::text(&state.db, item.id, &chapter).await? {
        return Ok(row);
    }
    state
        .open_flights
        .run((item.id, format!("\u{0}text\u{0}{chapter}")), async {
            if let Some(row) = store::open::text(&state.db, item.id, &chapter).await? {
                return Ok(row);
            }
            let parsed =
                fetch_text(state, &item.source_key, &item.source_item_id, &chapter).await?;
            if state
                .content_policy
                .blocked_term(
                    std::iter::once(parsed.title.as_str())
                        .chain(parsed.paragraphs.iter().map(String::as_str)),
                )
                .is_some()
            {
                return Err(OpenError::Blocked);
            }
            Ok(store::open::put_text(
                &state.db,
                item.id,
                &chapter,
                &parsed.title,
                &parsed.paragraphs,
                parsed.truncated,
                OffsetDateTime::now_utc() + TEXT_TTL,
            )
            .await?)
        })
        .await
}

/// 向插件要一章正文，不经过缓存。准入检查也用它确认这个源真的给得出正文。
pub async fn fetch_text(
    state: &AppState,
    source: &str,
    source_item_id: &str,
    chapter: &str,
) -> Result<ParsedText, OpenError> {
    let timeout = state.settings.host_timeout;
    let (source, id, wanted) = (
        source.to_owned(),
        source_item_id.to_owned(),
        chapter.to_owned(),
    );
    let value = state
        .host_call(move |host| {
            host.invoke(&source, "textChapter", &[json!(id), json!(wanted)], timeout)
        })
        .await?;
    let parsed = parse_text(&value);
    if parsed.paragraphs.is_empty() {
        return Err(OpenError::NoText);
    }
    Ok(parsed)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedText {
    pub title: String,
    pub paragraphs: Vec<String>,
    pub truncated: bool,
}

/// 把插件 `textChapter()` 的返回值变成一段一段的纯文字：去掉控制字符和空段，
/// 总量超过 [`MAX_TEXT_BYTES`] 就截断。
pub fn parse_text(value: &Value) -> ParsedText {
    let clean = |text: &str, max: usize| -> String {
        text.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .trim()
            .chars()
            .take(max)
            .collect()
    };
    let mut parsed = ParsedText {
        title: value["title"]
            .as_str()
            .map(|title| clean(title, 200))
            .unwrap_or_default(),
        ..ParsedText::default()
    };
    let mut bytes = 0;
    for paragraph in value["paragraphs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        // 插件偶尔把几段放在一个字符串里。
        .flat_map(|text| text.split(['\n', '\r']))
    {
        let paragraph = clean(paragraph, MAX_PARAGRAPH_CHARS);
        if paragraph.is_empty() {
            continue;
        }
        if bytes + paragraph.len() > MAX_TEXT_BYTES {
            parsed.truncated = true;
            break;
        }
        bytes += paragraph.len();
        parsed.paragraphs.push(paragraph);
    }
    parsed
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
    fn chapter_text_becomes_clean_paragraphs() {
        let parsed = parse_text(&json!({
            "title": "  第一章\u{0007} 开始 ",
            "paragraphs": ["  第一段。 ", "", "第二段\n第三段\r\n", 7, "   ", "<b>不解释标记</b>"]
        }));
        assert_eq!(parsed.title, "第一章  开始");
        assert_eq!(
            parsed.paragraphs,
            ["第一段。", "第二段", "第三段", "<b>不解释标记</b>"]
        );
        assert!(!parsed.truncated);
        assert_eq!(
            parse_text(&json!({"paragraphs": "不是数组"})),
            ParsedText::default()
        );
    }

    #[test]
    fn very_long_chapters_are_cut() {
        let long: Vec<String> = (0..400).map(|_| "字".repeat(1000)).collect();
        let parsed = parse_text(&json!({"title": "长", "paragraphs": long}));
        assert!(parsed.truncated);
        let bytes: usize = parsed.paragraphs.iter().map(String::len).sum();
        assert!(
            bytes <= MAX_TEXT_BYTES && bytes > MAX_TEXT_BYTES - 4000,
            "{bytes}"
        );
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
