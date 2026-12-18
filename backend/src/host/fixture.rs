//! 固定数据的源：演示和测试用，不进入正式构建。
//!
//! 它按一份 JSON 夹具回答插件方法，不访问任何真实站点。读取播放清单和封面图时，
//! 先查夹具里的内容，其次只允许访问本机回环地址上的模拟源站。

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::Mutex,
    time::Duration,
};

use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use super::{HostError, ImageResponse, SourceDescriptor, SourceHost, TextResponse};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixtureSource {
    key: String,
    name: String,
    r#type: String,
    category: String,
    #[serde(default = "default_version")]
    version: String,
    #[serde(default)]
    feeds: Vec<String>,
    #[serde(default)]
    default_feed: String,
    #[serde(default)]
    account_required: bool,
    #[serde(default)]
    image_headers: Vec<String>,
    /// 取封面图时带的请求头（名字 → 值）。
    #[serde(default)]
    image_header_values: HashMap<String, String>,
    /// 列表第一页返回的作品。
    #[serde(default)]
    items: Vec<Value>,
    /// 某个列表入口单独返回的作品，以入口名为键；没有列出的入口返回 `items`。
    #[serde(default)]
    feed_items: Map<String, Value>,
    /// 以下各项都以作品编号为键。
    #[serde(default)]
    details: Map<String, Value>,
    #[serde(default)]
    videos: Map<String, Value>,
    #[serde(default)]
    chapters: Map<String, Value>,
    #[serde(default)]
    web_videos: Map<String, Value>,
    /// 小说正文，以“作品编号”或“作品编号:章节编号”为键。
    #[serde(default)]
    text_chapters: Map<String, Value>,
    /// 以“方法:作品编号”为键的错误，值为 `{code, message}`。
    #[serde(default)]
    errors: Map<String, Value>,
}

fn default_version() -> String {
    "0.0.1".to_owned()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixtureText {
    #[serde(default = "default_status")]
    status: u16,
    #[serde(default)]
    content_type: String,
    text: String,
}

/// 夹具里的一张图：`hex` 是文件内容的十六进制写法。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixtureImage {
    #[serde(default = "default_status")]
    status: u16,
    #[serde(default)]
    content_type: String,
    hex: String,
}

fn default_status() -> u16 {
    200
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureFile {
    sources: Vec<FixtureSource>,
    #[serde(default)]
    texts: HashMap<String, FixtureText>,
    /// 以图片地址为键。
    #[serde(default)]
    images: HashMap<String, FixtureImage>,
}

struct Entry {
    descriptor: SourceDescriptor,
    source: FixtureSource,
}

pub struct FixtureHost {
    entries: Mutex<Vec<Entry>>,
    texts: HashMap<String, FixtureText>,
    images: HashMap<String, FixtureImage>,
    calls: Mutex<HashMap<String, usize>>,
    delay: Mutex<Duration>,
}

impl FixtureHost {
    pub fn from_json(text: &str) -> Result<Self, HostError> {
        let file: FixtureFile = serde_json::from_str(text)
            .map_err(|error| HostError::new("CONFIG", format!("夹具格式不对：{error}")))?;
        let entries = file.sources.into_iter().map(entry).collect();
        Ok(Self {
            entries: Mutex::new(entries),
            texts: file.texts,
            images: file.images,
            calls: Mutex::default(),
            delay: Mutex::default(),
        })
    }

    pub fn from_value(value: Value) -> Result<Self, HostError> {
        Self::from_json(&value.to_string())
    }

    /// 某个方法被调用了多少次。
    pub fn calls(&self, method: &str) -> usize {
        self.calls
            .lock()
            .map(|calls| calls.get(method).copied().unwrap_or(0))
            .unwrap_or(0)
    }

    /// 让每次调用都先等一会儿，用来模拟慢的源站。
    pub fn set_delay(&self, delay: Duration) {
        if let Ok(mut current) = self.delay.lock() {
            *current = delay;
        }
    }

    /// 换掉一个作品的播放地址，模拟地址过期后重新解析得到新地址。
    pub fn set_videos(&self, source: &str, id: &str, lines: Value) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(entry) = entries.iter_mut().find(|entry| entry.source.key == source) {
                entry.source.videos.insert(id.to_owned(), lines);
            }
        }
    }

    /// 换掉列表第一页的内容。
    pub fn set_items(&self, source: &str, items: Vec<Value>) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(entry) = entries.iter_mut().find(|entry| entry.source.key == source) {
                entry.source.items = items;
            }
        }
    }

    /// 模拟插件更新：改版本号，内容摘要随之变化。
    pub fn set_version(&self, source: &str, version: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(position) = entries.iter().position(|entry| entry.source.key == source) {
                let mut changed = entries[position].source.clone();
                changed.version = version.to_owned();
                entries[position] = entry(changed);
            }
        }
    }
}

fn entry(source: FixtureSource) -> Entry {
    let digest = hex::encode(Sha256::digest(
        json!({
            "key": source.key, "version": source.version, "type": source.r#type,
            "category": source.category, "feeds": source.feeds,
        })
        .to_string(),
    ));
    let descriptor = SourceDescriptor {
        key: source.key.clone(),
        name: source.name.clone(),
        kind: source.r#type.clone(),
        category: source.category.clone(),
        version: source.version.clone(),
        sha256: digest,
        feeds: source.feeds.clone(),
        default_feed: source.default_feed.clone(),
        anonymous_default_feed: String::new(),
        account_required: source.account_required,
        metadata_only: false,
        can_detail: true,
        can_videos: !source.videos.is_empty(),
        can_web_video: !source.web_videos.is_empty(),
        can_chapter: !source.chapters.is_empty(),
        can_resolve_image: false,
        can_text_chapter: !source.text_chapters.is_empty(),
        image_header_names: source
            .image_headers
            .iter()
            .chain(source.image_header_values.keys())
            .cloned()
            .collect(),
        image_headers: source
            .image_header_values
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect(),
    };
    Entry { descriptor, source }
}

fn id_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

impl SourceHost for FixtureHost {
    fn sources(&self) -> Result<Vec<SourceDescriptor>, HostError> {
        Ok(self
            .entries
            .lock()
            .map_err(|_| HostError::new("STORAGE", "夹具不可用"))?
            .iter()
            .map(|entry| entry.descriptor.clone())
            .collect())
    }

    fn invoke(
        &self,
        source: &str,
        method: &str,
        args: &[Value],
        _timeout: Duration,
    ) -> Result<Value, HostError> {
        if let Ok(mut calls) = self.calls.lock() {
            *calls.entry(method.to_owned()).or_default() += 1;
        }
        let delay = self.delay.lock().map(|delay| *delay).unwrap_or_default();
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let entries = self
            .entries
            .lock()
            .map_err(|_| HostError::new("STORAGE", "夹具不可用"))?;
        let source = &entries
            .iter()
            .find(|entry| entry.source.key == source)
            .ok_or_else(|| HostError::new("CONFIG", "没有这个源"))?
            .source;
        let id = args.first().map(id_of).unwrap_or_default();
        if let Some(error) = source.errors.get(&format!("{method}:{id}")) {
            return Err(HostError::new(
                error["code"].as_str().unwrap_or("HTTP"),
                error["message"].as_str().unwrap_or_default(),
            ));
        }
        let unsupported = || HostError::new("UNSUPPORTED", "夹具里没有这项数据");
        match method {
            "feed" => {
                let page = args
                    .get(1)
                    .and_then(|options| options["page"].as_u64())
                    .unwrap_or(1);
                let items = if page > 1 {
                    Vec::new()
                } else {
                    match source.feed_items.get(&id).and_then(Value::as_array) {
                        Some(items) => items.clone(),
                        None => source.items.clone(),
                    }
                };
                Ok(json!({"items": items, "hasNext": false}))
            }
            "detail" => source
                .details
                .get(&id)
                .cloned()
                .or_else(|| {
                    source
                        .items
                        .iter()
                        .find(|item| id_of(&item["id"]) == id)
                        .cloned()
                })
                .ok_or_else(|| HostError::new("NOT_FOUND", "没有这个作品")),
            "videos" => source.videos.get(&id).cloned().ok_or_else(unsupported),
            "chapter" => source.chapters.get(&id).cloned().ok_or_else(unsupported),
            "webVideo" => source.web_videos.get(&id).cloned().ok_or_else(unsupported),
            "textChapter" => {
                let chapter = args.get(1).map(id_of).unwrap_or_default();
                source
                    .text_chapters
                    .get(&format!("{id}:{chapter}"))
                    .or_else(|| source.text_chapters.get(&id))
                    .cloned()
                    .ok_or_else(unsupported)
            }
            _ => Err(unsupported()),
        }
    }

    fn fetch_text(
        &self,
        _source: &str,
        url: &Url,
        headers: &[(String, String)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<TextResponse, HostError> {
        if let Ok(mut calls) = self.calls.lock() {
            *calls.entry("fetch_text".to_owned()).or_default() += 1;
        }
        if let Some(text) = self.texts.get(url.as_str()) {
            if text.text.len() > max_bytes {
                return Err(HostError::new("LIMIT", "文本超过上限"));
            }
            return Ok(TextResponse {
                status: text.status,
                content_type: text.content_type.clone(),
                text: text.text.clone(),
                url: url.clone(),
            });
        }
        let (status, content_type, body) = loopback_get(url, headers, max_bytes, timeout)?;
        Ok(TextResponse {
            status,
            content_type,
            text: String::from_utf8(body).map_err(|_| HostError::new("PARSE", "响应不是文本"))?,
            url: url.clone(),
        })
    }

    fn fetch_image(
        &self,
        source: &str,
        url: &Url,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<ImageResponse, HostError> {
        if let Ok(mut calls) = self.calls.lock() {
            *calls.entry("fetch_image".to_owned()).or_default() += 1;
        }
        if let Some(image) = self.images.get(url.as_str()) {
            let bytes = hex::decode(&image.hex)
                .map_err(|_| HostError::new("CONFIG", "夹具里的图片不是十六进制"))?;
            if bytes.len() > max_bytes {
                return Err(HostError::new("LIMIT", "图片超过上限"));
            }
            return Ok(ImageResponse {
                status: image.status,
                content_type: image.content_type.clone(),
                bytes,
            });
        }
        let headers = self
            .entries
            .lock()
            .map_err(|_| HostError::new("STORAGE", "夹具不可用"))?
            .iter()
            .find(|entry| entry.source.key == source)
            .map(|entry| entry.descriptor.image_headers.clone())
            .ok_or_else(|| HostError::new("CONFIG", "没有这个源"))?;
        let (status, content_type, bytes) = loopback_get(url, &headers, max_bytes, timeout)?;
        Ok(ImageResponse {
            status,
            content_type,
            bytes,
        })
    }
}

/// 向本机回环地址上的模拟源站发一个最简单的 GET。其它地址一律拒绝。
fn loopback_get(
    url: &Url,
    headers: &[(String, String)],
    max_bytes: usize,
    timeout: Duration,
) -> Result<(u16, String, Vec<u8>), HostError> {
    let network = |what: &str| HostError::new("NETWORK", what.to_owned());
    let loopback = url.scheme() == "http"
        && match url.host() {
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Domain(domain)) => domain == "localhost",
            _ => false,
        };
    if !loopback {
        return Err(HostError::new("BLOCKED", "夹具只访问本机的模拟源站"));
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        TcpStream::connect_timeout(&address, timeout).map_err(|_| network("连接模拟源站失败"))?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|_| network("设置超时失败"))?;
    let mut request = format!(
        "GET {}{} HTTP/1.0\r\nHost: {}:{port}\r\nConnection: close\r\n",
        url.path(),
        url.query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default(),
        url.host_str().unwrap_or("127.0.0.1"),
    );
    for (name, value) in headers {
        if name.contains(['\r', '\n', ':']) || value.contains(['\r', '\n']) {
            return Err(HostError::new("CONFIG", "请求头不合法"));
        }
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|_| network("发送请求失败"))?;
    const HEADER_ROOM: usize = 16 * 1024;
    let mut raw = Vec::new();
    stream
        .take((max_bytes + HEADER_ROOM + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| network("读取响应失败"))?;
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| network("响应格式不对"))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let body = &raw[split + 4..];
    if body.len() > max_bytes {
        return Err(HostError::new("LIMIT", "响应超过上限"));
    }
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| network("响应状态行不对"))?;
    let content_type = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.trim().to_owned())
        .unwrap_or_default();
    Ok((status, content_type, body.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> FixtureHost {
        FixtureHost::from_value(json!({
            "sources": [{
                "key": "demo_video", "name": "演示视频站", "type": "video", "category": "adult",
                "feeds": ["hot"], "defaultFeed": "hot",
                "items": [{"id": "a1", "title": "演示一", "cover": "https://img.example.com/a1.jpg"}],
                "details": {"a1": {"id": "a1", "title": "演示一", "url": "https://www.example.com/v/a1"}},
                "videos": {"a1": [{"quality": 720, "label": "720P", "url": "https://cdn.example.com/a1.mp4"}]},
                "errors": {"videos:gone": {"code": "NOT_FOUND", "message": "已下架"}}
            }],
            "texts": {"https://cdn.example.com/a.m3u8": {"contentType": "application/vnd.apple.mpegurl", "text": "#EXTM3U\n"}}
        }))
        .unwrap()
    }

    #[test]
    fn answers_plugin_methods_from_fixtures() {
        let host = host();
        let sources = host.sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert!(sources[0].can_videos && !sources[0].can_chapter);
        assert_eq!(sources[0].sha256.len(), 64);
        let timeout = Duration::from_secs(1);
        let feed = host
            .invoke(
                "demo_video",
                "feed",
                &[json!("hot"), json!({"page": 1})],
                timeout,
            )
            .unwrap();
        assert_eq!(feed["items"][0]["id"], "a1");
        let second = host
            .invoke(
                "demo_video",
                "feed",
                &[json!("hot"), json!({"page": 2})],
                timeout,
            )
            .unwrap();
        assert_eq!(second["items"], json!([]));
        let lines = host
            .invoke("demo_video", "videos", &[json!("a1"), json!("_")], timeout)
            .unwrap();
        assert_eq!(lines[0]["quality"], 720);
        assert!(host
            .invoke("demo_video", "videos", &[json!("gone")], timeout)
            .unwrap_err()
            .is("NOT_FOUND"));
        assert!(host
            .invoke("demo_video", "chapter", &[json!("a1")], timeout)
            .unwrap_err()
            .is("UNSUPPORTED"));
        assert!(host
            .invoke("nope", "feed", &[], timeout)
            .unwrap_err()
            .is("CONFIG"));
        assert_eq!(host.calls("videos"), 2);
        assert_eq!(host.calls("feed"), 3);
    }

    #[test]
    fn version_change_changes_digest() {
        let host = host();
        let before = host.sources().unwrap()[0].sha256.clone();
        host.set_version("demo_video", "0.0.2");
        let after = host.sources().unwrap()[0].clone();
        assert_ne!(before, after.sha256);
        assert_eq!(after.version, "0.0.2");
    }

    #[test]
    fn reads_fixture_texts_and_refuses_remote_hosts() {
        let host = host();
        let url = Url::parse("https://cdn.example.com/a.m3u8").unwrap();
        let text = host
            .fetch_text("demo_video", &url, &[], 1024, Duration::from_secs(1))
            .unwrap();
        assert_eq!(text.status, 200);
        assert!(text.text.starts_with("#EXTM3U"));
        assert!(host
            .fetch_text("demo_video", &url, &[], 2, Duration::from_secs(1))
            .unwrap_err()
            .is("LIMIT"));
        let other = Url::parse("https://cdn.example.com/b.m3u8").unwrap();
        assert!(host
            .fetch_text("demo_video", &other, &[], 1024, Duration::from_secs(1))
            .unwrap_err()
            .is("BLOCKED"));
    }
}
