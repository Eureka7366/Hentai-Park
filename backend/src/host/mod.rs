//! 数据捕获沿用仓库的站点插件。这里是后台与插件运行时之间唯一的接口。
//!
//! 后台只通过它做四件事：列出插件、调用插件方法（取列表、详情、播放地址、小说正文）、
//! 读取一段播放清单文本、取一张封面图（只用来做封面小图）。
//! 接口里没有“取视频、音频”这一项。

pub mod catalog;
#[cfg(feature = "demo")]
pub mod fixture;

use std::time::Duration;

use serde_json::Value;
use url::Url;

use crate::model::{category_in_scope, EXCLUDED_CATEGORIES};

/// 调用插件失败。`code` 沿用插件协议的错误码（`NETWORK`、`NOT_FOUND`、`UNSUPPORTED` 等）。
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct HostError {
    pub code: String,
    pub message: String,
}

impl HostError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }
}

/// 一段文本响应。
#[derive(Clone, Debug)]
pub struct TextResponse {
    pub status: u16,
    pub content_type: String,
    pub text: String,
    /// 跟随跳转之后的最终地址。
    pub url: Url,
}

/// 一张图片的原始字节。
#[derive(Clone, Debug)]
pub struct ImageResponse {
    pub status: u16,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

pub trait SourceHost: Send + Sync + 'static {
    /// 当前插件包里的全部插件。
    fn sources(&self) -> Result<Vec<SourceDescriptor>, HostError>;

    /// 调用插件的一个方法，返回插件给出的值。会阻塞，应当放在阻塞线程里调用。
    fn invoke(
        &self,
        source: &str,
        method: &str,
        args: &[Value],
        timeout: Duration,
    ) -> Result<Value, HostError>;

    /// 读取一小段文本（播放清单）。超过 `max_bytes` 时失败，不会把内容读完。
    fn fetch_text(
        &self,
        source: &str,
        url: &Url,
        headers: &[(String, String)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<TextResponse, HostError>;

    /// 取一张封面图。带上插件声明的图片请求头；超过 `max_bytes` 时失败，不会把内容读完。
    /// 只有做封面小图的地方调用它。
    fn fetch_image(
        &self,
        source: &str,
        url: &Url,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<ImageResponse, HostError>;
}

/// 插件清单里后台用得到的部分。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceDescriptor {
    pub key: String,
    pub name: String,
    /// 插件的 `type`：comic、video、voice、novel 等。
    pub kind: String,
    /// 仓库的大分类。
    pub category: String,
    pub version: String,
    pub sha256: String,
    pub feeds: Vec<String>,
    pub default_feed: String,
    pub anonymous_default_feed: String,
    pub account_required: bool,
    pub metadata_only: bool,
    pub can_detail: bool,
    pub can_videos: bool,
    pub can_web_video: bool,
    pub can_chapter: bool,
    pub can_resolve_image: bool,
    pub can_text_chapter: bool,
    /// 插件声明的图片请求头的名字。只记名字：它说明封面和图片可能需要来路。
    pub image_header_names: Vec<String>,
    /// 这些请求头的值。只留在内存里，取封面图时带上；不进数据库，也不给浏览器。
    pub image_headers: Vec<(String, String)>,
}

impl SourceDescriptor {
    /// 从运行时导出的清单里取出需要的字段。
    pub fn from_manifest(manifest: &Value, sha256: &str) -> Option<Self> {
        let text = |name: &str| manifest[name].as_str().unwrap_or_default().to_owned();
        let can = |name: &str| manifest["capabilities"][name] == true;
        let key = text("key");
        if key.is_empty() {
            return None;
        }
        Some(Self {
            name: Some(text("name"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| key.clone()),
            key,
            kind: text("type"),
            category: text("category"),
            version: text("version"),
            sha256: sha256.to_ascii_lowercase(),
            feeds: manifest["feeds"]
                .as_array()
                .map(|feeds| {
                    feeds
                        .iter()
                        .filter_map(|feed| feed["key"].as_str())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            default_feed: text("defaultFeed"),
            anonymous_default_feed: text("anonymousDefaultFeed"),
            account_required: manifest["account"]["required"] == true,
            metadata_only: manifest["metadataOnly"] == true
                || manifest["reverseSearchOnly"] == true
                || manifest["rankingOnly"] == true,
            can_detail: can("detail"),
            can_videos: can("videos"),
            can_web_video: can("webVideo"),
            can_chapter: can("chapter"),
            can_resolve_image: can("resolveImage"),
            can_text_chapter: can("textChapter"),
            image_header_names: manifest["imageHeaders"]
                .as_object()
                .map(|headers| headers.keys().cloned().collect())
                .unwrap_or_default(),
            image_headers: manifest["imageHeaders"]
                .as_object()
                .map(|headers| {
                    headers
                        .iter()
                        .filter_map(|(name, value)| {
                            Some((name.clone(), value.as_str()?.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// 是否在收录范围内：`ok`，或不收录的原因。
    pub fn eligibility(&self) -> &'static str {
        if EXCLUDED_CATEGORIES.contains(&self.category.as_str()) {
            "category_excluded"
        } else if !category_in_scope(&self.category) {
            "category_later"
        } else if self.category == "feed" && (self.kind != "article" || !self.can_detail) {
            "article_required"
        } else if self.metadata_only {
            "metadata_only"
        } else if self.account_required {
            "account_required"
        } else if self.feeds.is_empty() {
            "no_feed"
        } else {
            "ok"
        }
    }

    /// 抓取用哪个列表入口。规则与仓库一致：匿名入口优先，其次默认入口，
    /// 再按推荐、排行、热门的顺序找，都没有就用第一个。
    pub fn crawl_feed(&self) -> Option<&str> {
        let known = |wanted: &str| {
            self.feeds
                .iter()
                .find(|feed| feed.eq_ignore_ascii_case(wanted))
                .map(String::as_str)
        };
        [&self.anonymous_default_feed, &self.default_feed]
            .into_iter()
            .filter(|feed| !feed.is_empty())
            .find_map(|feed| known(feed))
            .or_else(|| {
                [
                    "promote",
                    "recommend",
                    "featured",
                    "rank",
                    "toplist",
                    "popular",
                    "hot",
                    "trending",
                ]
                .into_iter()
                .find_map(known)
            })
            .or_else(|| self.feeds.first().map(String::as_str))
    }

    /// 源站的热门榜入口：排行、热门、趋势，其次是编辑推荐。没有就返回 `None`。
    pub fn hot_feed(&self) -> Option<&str> {
        HOT_FEEDS.into_iter().find_map(|wanted| {
            self.feeds
                .iter()
                .find(|feed| feed.eq_ignore_ascii_case(wanted))
                .map(String::as_str)
        })
    }

    /// 源站的最新入口，用来持续补充目录。没有就返回 `None`。
    pub fn latest_feed(&self) -> Option<&str> {
        LATEST_FEEDS.into_iter().find_map(|wanted| {
            self.feeds
                .iter()
                .find(|feed| feed.eq_ignore_ascii_case(wanted))
                .map(String::as_str)
        })
    }
}

/// 算作热门榜的入口名，按优先顺序。
const HOT_FEEDS: [&str; 16] = [
    "rank",
    "ranking",
    "toplist",
    "top",
    "popular",
    "hot",
    "trending",
    "weekly",
    "week",
    "monthly",
    "month",
    "mostviewed",
    "best",
    "promote",
    "recommend",
    "featured",
];
const LATEST_FEEDS: [&str; 6] = ["latest", "new", "newest", "recent", "update", "updates"];

/// 一个入口名是不是热门榜。
pub fn is_hot_feed(feed: &str) -> bool {
    HOT_FEEDS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(feed))
        || feed.eq_ignore_ascii_case("recommended")
}

/// 把运行时返回的 `{ok, value}` / `{ok, error}` 拆开。
pub fn unwrap_reply(mut reply: Value) -> Result<Value, HostError> {
    if reply["ok"] == true {
        return Ok(reply["value"].take());
    }
    let error = &reply["error"];
    Err(HostError::new(
        error["code"].as_str().unwrap_or("PARSE"),
        error["message"].as_str().unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> Value {
        json!({
            "key": "demo", "name": "演示站", "version": "0.0.3", "type": "video", "category": "adult",
            "feeds": [{"key": "latest", "label": "最新"}, {"key": "Hot", "label": "热门"}],
            "defaultFeed": "", "anonymousDefaultFeed": "",
            "imageHeaders": {"Referer": "https://example.com/"},
            "account": null, "metadataOnly": false,
            "capabilities": {"detail": true, "videos": true, "webVideo": false, "chapter": false, "resolveImage": false}
        })
    }

    #[test]
    fn reads_manifest_fields() {
        let source = SourceDescriptor::from_manifest(&manifest(), "ABCD").unwrap();
        assert_eq!(source.key, "demo");
        assert_eq!(source.sha256, "abcd");
        assert_eq!(source.feeds, ["latest", "Hot"]);
        assert!(source.can_videos && source.can_detail && !source.can_chapter);
        assert_eq!(source.image_header_names, ["Referer"]);
        assert_eq!(
            source.image_headers,
            [("Referer".to_owned(), "https://example.com/".to_owned())]
        );
        assert_eq!(source.eligibility(), "ok");
        assert_eq!(SourceDescriptor::from_manifest(&json!({}), ""), None);
    }

    #[test]
    fn picks_crawl_feed_like_the_app_does() {
        let mut source = SourceDescriptor::from_manifest(&manifest(), "").unwrap();
        assert_eq!(source.crawl_feed(), Some("Hot"));
        source.default_feed = "latest".into();
        assert_eq!(source.crawl_feed(), Some("latest"));
        source.anonymous_default_feed = "hot".into();
        assert_eq!(source.crawl_feed(), Some("Hot"));
        source.anonymous_default_feed = "missing".into();
        assert_eq!(source.crawl_feed(), Some("latest"));
        source.default_feed.clear();
        source.feeds = vec!["new".into(), "all".into()];
        assert_eq!(source.crawl_feed(), Some("new"));
        source.feeds.clear();
        assert_eq!(source.crawl_feed(), None);
    }

    #[test]
    fn finds_hot_and_latest_feeds() {
        let mut source = SourceDescriptor::from_manifest(&manifest(), "").unwrap();
        assert_eq!(source.hot_feed(), Some("Hot"));
        assert_eq!(source.latest_feed(), Some("latest"));
        source.feeds = vec!["recommend".into(), "Ranking".into(), "new".into()];
        // 真正的榜单排在编辑推荐前面。
        assert_eq!(source.hot_feed(), Some("Ranking"));
        assert_eq!(source.latest_feed(), Some("new"));
        source.feeds = vec!["category".into()];
        assert_eq!(source.hot_feed(), None);
        assert_eq!(source.latest_feed(), None);
        assert!(is_hot_feed("POPULAR") && is_hot_feed("recommended") && !is_hot_feed("latest"));
    }

    #[test]
    fn eligibility_follows_scope_rules() {
        let mut source = SourceDescriptor::from_manifest(&manifest(), "").unwrap();
        source.category = "feed".into();
        assert_eq!(source.eligibility(), "article_required");
        source.kind = "article".into();
        source.can_detail = true;
        assert_eq!(source.eligibility(), "ok");
        source.category = "live".into();
        assert_eq!(source.eligibility(), "category_excluded");
        source.category = "tavern".into();
        assert_eq!(source.eligibility(), "category_later");
        source.category = "jav".into();
        source.account_required = true;
        assert_eq!(source.eligibility(), "account_required");
        source.account_required = false;
        source.metadata_only = true;
        assert_eq!(source.eligibility(), "metadata_only");
        source.metadata_only = false;
        source.feeds.clear();
        assert_eq!(source.eligibility(), "no_feed");
    }

    #[test]
    fn unwraps_runtime_replies() {
        assert_eq!(
            unwrap_reply(json!({"ok": true, "value": {"items": []}})).unwrap(),
            json!({"items": []})
        );
        let error =
            unwrap_reply(json!({"ok": false, "error": {"code": "NOT_FOUND", "message": "没有"}}))
                .unwrap_err();
        assert!(error.is("NOT_FOUND"));
        assert_eq!(error.message, "没有");
        assert!(unwrap_reply(json!(null)).unwrap_err().is("PARSE"));
    }
}
