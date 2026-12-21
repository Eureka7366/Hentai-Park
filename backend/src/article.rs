//! 读取插件的结构化文章正文。只返回文字、图片地址和稳定的视频编号。
use std::collections::HashSet;

use serde_json::{json, Value};

use crate::{
    content_policy::ContentPolicy, open::OpenError, state::AppState, store::items::ItemRow,
    urlpolicy::MediaUrlPolicy,
};

const MAX_BLOCKS: usize = 200;
const MAX_BODY_BYTES: usize = 384 * 1024;

pub(crate) struct Article {
    pub title: String,
    pub page_url: Option<String>,
    pub blocks: Vec<Block>,
    pub truncated: bool,
}

pub(crate) enum Block {
    Text(String),
    Image(String),
    Video { id: String, preview: Option<String> },
}

pub(crate) fn parse(
    value: &Value,
    policy: &ContentPolicy,
    urls: &MediaUrlPolicy,
) -> Result<Article, OpenError> {
    let title = value["title"].as_str().unwrap_or_default();
    let raw = value["blocks"].as_array().ok_or(OpenError::NoText)?;
    let metadata = ["tags", "authors"].into_iter().flat_map(|key| {
        value[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    });
    let text = [title, value["description"].as_str().unwrap_or_default()]
        .into_iter()
        .chain(metadata)
        .chain(raw.iter().filter_map(|block| block["text"].as_str()));
    if policy.blocked_term(text).is_some() {
        return Err(OpenError::Blocked);
    }

    let url = |value: &Value| {
        value
            .as_str()
            .and_then(|url| urls.check(url))
            .map(String::from)
    };
    let mut blocks = Vec::new();
    let mut videos = HashSet::new();
    let mut truncated = raw.len() > MAX_BLOCKS;
    let mut bytes = 0;
    for raw in raw.iter().take(MAX_BLOCKS) {
        let block = match raw["type"].as_str() {
            Some("text") => raw["text"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(|text| Block::Text(text.to_owned())),
            Some("image") => url(&raw["url"]).map(Block::Image),
            Some("video") => raw["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 200 && !id.chars().any(char::is_control))
                .filter(|id| videos.insert(*id))
                .map(|id| Block::Video {
                    id: id.to_owned(),
                    preview: url(&raw["preview"]),
                }),
            _ => None,
        };
        let Some(block) = block else {
            continue;
        };
        bytes += match &block {
            Block::Text(text) => serde_json::to_string(text).map_or(MAX_BODY_BYTES, |s| s.len()),
            Block::Image(url) => url.len(),
            Block::Video { id, preview } => id.len() * 6 + preview.as_ref().map_or(0, String::len),
        };
        if bytes > MAX_BODY_BYTES {
            truncated = true;
            break;
        }
        blocks.push(block);
    }
    if blocks.is_empty() {
        return Err(OpenError::NoText);
    }
    Ok(Article {
        title: title.trim().chars().take(300).collect(),
        page_url: url(&value["url"]),
        blocks,
        truncated,
    })
}

pub(crate) async fn fetch(state: &AppState, item: &ItemRow) -> Result<Article, OpenError> {
    let timeout = state.settings.host_timeout;
    let (source, id) = (item.source_key.clone(), item.source_item_id.clone());
    let raw = state
        .host_call(move |host| host.invoke(&source, "detail", &[json!(id)], timeout))
        .await?;
    parse(&raw, &state.content_policy, &state.url_policy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_article_order_and_blocks_unsafe_content_before_truncating() {
        let policy = ContentPolicy::parse("blocked phrase");
        let urls = MediaUrlPolicy::strict();
        let mut raw = json!({
            "title": "Article",
            "blocks": [
                {"type":"text","text":"Intro"},
                {"type":"image","url":"https://img.example.com/first.jpg"},
                {"type":"image","url":"http://localhost/private.jpg"},
                {"type":"video","id":"clip-1"},
                {"type":"video","id":"clip-1"}
            ]
        });
        let article = parse(&raw, &policy, &urls).unwrap();
        assert!(matches!(
            article.blocks.as_slice(),
            [Block::Text(_), Block::Image(_), Block::Video { .. }]
        ));
        assert!(!article.truncated);

        let blocks = raw["blocks"].as_array_mut().unwrap();
        blocks.extend((0..MAX_BLOCKS).map(|_| json!({"type":"text","text":"More"})));
        blocks.push(json!({"type":"text","text":"blocked phrase"}));
        assert!(matches!(
            parse(&raw, &policy, &urls),
            Err(OpenError::Blocked)
        ));
    }
}
