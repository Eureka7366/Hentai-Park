//! 出口检查：所有发给用户的响应都从这里出去。
//!
//! 硬性规则：视频、音频和原图永不经过后台。这里用五件事保证：
//!
//! 1. 每条路由声明自己发哪一类内容（[`EgressClass`]），响应的内容类型必须在这一类的白名单里。
//!    白名单里没有任何视频、音频、播放清单或二进制流的类型。
//! 2. 每一类有体积上限。响应先在内存里收齐再发：超出上限的响应一个字节也不会发出去。
//!    后台因此没有流式响应，这是有意的。
//! 3. 正文开头如果是媒体文件或播放清单的特征（MP4、WebM、TS、MP3、HLS 清单等），
//!    不管内容类型写的是什么，一律拦下。
//! 4. 不发分段内容（206 / `Content-Range`），不做协议升级（101），不接受 CONNECT / TRACE。
//! 5. 每次拦截都计数并记日志（`egress_violation`），监控按计数告警。
//!
//! 上限是代码里的常量，不提供配置项：放宽它们需要改代码并通过 `tests/no_relay.rs`。

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use axum::{
    body::Body,
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use serde::Serialize;
use time::OffsetDateTime;

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

/// 任何一类的错误响应（状态码 ≥ 400 的 JSON）的上限。
pub const ERROR_MAX_BYTES: usize = 16 * KIB;

/// 一条路由发出的内容属于哪一类。没有声明的路由按 [`EgressClass::Json`] 处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressClass {
    /// 接口数据。
    Json,
    /// 页面。
    Page,
    /// 页面用到的脚本和样式。
    Asset,
    /// 我们自己存的封面小图。
    Thumbnail,
    /// 纯文本：小说正文、监控指标。
    Text,
    /// 跳转：只有地址，没有正文。
    Redirect,
}

impl EgressClass {
    pub const ALL: [Self; 6] = [
        Self::Json,
        Self::Page,
        Self::Asset,
        Self::Thumbnail,
        Self::Text,
        Self::Redirect,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Page => "page",
            Self::Asset => "asset",
            Self::Thumbnail => "thumbnail",
            Self::Text => "text",
            Self::Redirect => "redirect",
        }
    }

    /// 这一类单个响应的体积上限（字节）。
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::Json => MIB,
            Self::Page => 256 * KIB,
            Self::Asset => 2 * MIB,
            Self::Thumbnail => 256 * KIB,
            Self::Text => MIB,
            Self::Redirect => 0,
        }
    }

    /// 这一类允许的内容类型（不含参数，小写）。
    pub const fn content_types(self) -> &'static [&'static str] {
        match self {
            Self::Json => &["application/json"],
            Self::Page => &["text/html"],
            Self::Asset => &[
                "text/css",
                "text/javascript",
                "application/javascript",
                "application/manifest+json",
                "image/svg+xml",
                "font/woff2",
            ],
            Self::Thumbnail => &["image/webp", "image/avif", "image/jpeg"],
            Self::Text => &["text/plain"],
            Self::Redirect => &[],
        }
    }

    fn allows(self, essence: &str) -> bool {
        self.content_types().contains(&essence)
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// 响应被拦下的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Violation {
    /// 内容类型是视频。
    Video,
    /// 内容类型是音频。
    Audio,
    /// 内容类型是播放清单（HLS / DASH）。
    Playlist,
    /// 内容类型是二进制流或分段上传。
    Binary,
    /// 内容类型不在这条路由所属类别的白名单里。
    ContentType,
    /// 有正文但没有内容类型。
    MissingContentType,
    /// 声明的长度超过上限。
    DeclaredSize,
    /// 实际正文超过上限。
    StreamedSize,
    /// 正文开头是媒体文件或播放清单的特征，内容类型却写成了别的。
    MediaSignature,
    /// 分段内容。
    Range,
    /// 协议升级。
    Upgrade,
    /// 不接受的请求方法。
    Method,
}

impl Violation {
    pub const ALL: [Self; 12] = [
        Self::Video,
        Self::Audio,
        Self::Playlist,
        Self::Binary,
        Self::ContentType,
        Self::MissingContentType,
        Self::DeclaredSize,
        Self::StreamedSize,
        Self::MediaSignature,
        Self::Range,
        Self::Upgrade,
        Self::Method,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Playlist => "playlist",
            Self::Binary => "binary",
            Self::ContentType => "content_type",
            Self::MissingContentType => "missing_content_type",
            Self::DeclaredSize => "declared_size",
            Self::StreamedSize => "streamed_size",
            Self::MediaSignature => "media_signature",
            Self::Range => "range",
            Self::Upgrade => "upgrade",
            Self::Method => "method",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }

    /// 内容类型不在白名单时，给出更具体的原因，便于告警一眼看出是不是媒体。
    fn for_content_type(essence: &str) -> Self {
        const PLAYLISTS: [&str; 5] = [
            "application/vnd.apple.mpegurl",
            "application/x-mpegurl",
            "audio/mpegurl",
            "audio/x-mpegurl",
            "application/dash+xml",
        ];
        if PLAYLISTS.contains(&essence) {
            Self::Playlist
        } else if essence.starts_with("video/") {
            Self::Video
        } else if essence.starts_with("audio/") {
            Self::Audio
        } else if essence == "application/octet-stream" || essence.starts_with("multipart/") {
            Self::Binary
        } else {
            Self::ContentType
        }
    }
}

/// 统计用的分桶：六个类别，加上错误响应和没有正文的响应。
const BUCKETS: usize = EgressClass::ALL.len() + 2;
const BUCKET_ERROR: usize = EgressClass::ALL.len();
const BUCKET_EMPTY: usize = EgressClass::ALL.len() + 1;
const RECENT_VIOLATIONS: usize = 32;

fn bucket_name(index: usize) -> &'static str {
    match index {
        BUCKET_ERROR => "error",
        BUCKET_EMPTY => "empty",
        other => EgressClass::ALL[other].name(),
    }
}

#[derive(Default)]
struct Bucket {
    responses: AtomicU64,
    bytes: AtomicU64,
}

/// 一次拦截的记录。只记路径，不记查询串（里面可能有口令）。
#[derive(Clone, Debug, Serialize)]
pub struct ViolationRecord {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub reason: Violation,
    pub method: String,
    pub path: String,
    pub class: EgressClass,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BucketSnapshot {
    pub responses: u64,
    pub bytes: u64,
}

/// 出口计数的快照，供监控、对账和测试使用。
#[derive(Clone, Debug, Serialize)]
pub struct EgressSnapshot {
    pub classes: BTreeMap<&'static str, BucketSnapshot>,
    pub bytes_total: u64,
    pub violations: BTreeMap<&'static str, u64>,
    pub violations_total: u64,
    pub recent_violations: Vec<ViolationRecord>,
}

/// 出口检查的状态。整个进程只有一个，所有响应共用。
#[derive(Default)]
pub struct EgressGate {
    buckets: [Bucket; BUCKETS],
    violations: [AtomicU64; Violation::ALL.len()],
    recent: Mutex<VecDeque<ViolationRecord>>,
}

impl EgressGate {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn snapshot(&self) -> EgressSnapshot {
        let mut classes = BTreeMap::new();
        let mut bytes_total = 0;
        for (index, bucket) in self.buckets.iter().enumerate() {
            let bytes = bucket.bytes.load(Ordering::Relaxed);
            bytes_total += bytes;
            classes.insert(
                bucket_name(index),
                BucketSnapshot {
                    responses: bucket.responses.load(Ordering::Relaxed),
                    bytes,
                },
            );
        }
        let mut violations = BTreeMap::new();
        let mut violations_total = 0;
        for reason in Violation::ALL {
            let count = self.violations[reason.index()].load(Ordering::Relaxed);
            violations_total += count;
            violations.insert(reason.name(), count);
        }
        let recent_violations = self
            .recent
            .lock()
            .map(|recent| recent.iter().cloned().collect())
            .unwrap_or_default();
        EgressSnapshot {
            classes,
            bytes_total,
            violations,
            violations_total,
            recent_violations,
        }
    }

    /// Prometheus 文本格式的计数。
    pub fn render_metrics(&self) -> String {
        use std::fmt::Write as _;
        let snapshot = self.snapshot();
        let mut out = String::new();
        out.push_str("# HELP park_backend_egress_responses_total 按内容类别统计的响应数\n");
        out.push_str("# TYPE park_backend_egress_responses_total counter\n");
        for (class, bucket) in &snapshot.classes {
            let _ = writeln!(
                out,
                "park_backend_egress_responses_total{{class=\"{class}\"}} {}",
                bucket.responses
            );
        }
        out.push_str("# HELP park_backend_egress_bytes_total 按内容类别统计的正文字节数\n");
        out.push_str("# TYPE park_backend_egress_bytes_total counter\n");
        for (class, bucket) in &snapshot.classes {
            let _ = writeln!(
                out,
                "park_backend_egress_bytes_total{{class=\"{class}\"}} {}",
                bucket.bytes
            );
        }
        out.push_str("# HELP park_backend_egress_violations_total 被出口检查拦下的响应数，任何非零值都应告警\n");
        out.push_str("# TYPE park_backend_egress_violations_total counter\n");
        for (reason, count) in &snapshot.violations {
            let _ = writeln!(
                out,
                "park_backend_egress_violations_total{{reason=\"{reason}\"}} {count}"
            );
        }
        out
    }

    fn count(&self, bucket: usize, bytes: usize) {
        self.buckets[bucket]
            .responses
            .fetch_add(1, Ordering::Relaxed);
        self.buckets[bucket]
            .bytes
            .fetch_add(bytes as u64, Ordering::Relaxed);
    }

    fn block(
        &self,
        reason: Violation,
        method: &Method,
        path: &str,
        class: EgressClass,
        detail: String,
    ) -> Response {
        self.violations[reason.index()].fetch_add(1, Ordering::Relaxed);
        tracing::error!(
            target: "park_backend::egress",
            reason = reason.name(),
            %method,
            path,
            class = class.name(),
            detail = %detail,
            "egress_violation: 响应被出口检查拦下"
        );
        if let Ok(mut recent) = self.recent.lock() {
            if recent.len() == RECENT_VIOLATIONS {
                recent.pop_front();
            }
            recent.push_back(ViolationRecord {
                at: OffsetDateTime::now_utc(),
                reason,
                method: method.to_string(),
                path: path.to_owned(),
                class,
                detail,
            });
        }
        let body =
            br#"{"error":{"code":"egress_blocked","message":"response blocked by egress gate"}}"#;
        self.count(BUCKET_ERROR, body.len());
        let mut response = Response::new(Body::from(&body[..]));
        *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
        standard_headers(headers);
        response
    }

    /// 检查一个即将发出的响应。通过则原样返回（正文已收齐），否则换成错误响应。
    pub async fn inspect(&self, method: &Method, path: &str, response: Response) -> Response {
        let class = response
            .extensions()
            .get::<EgressClass>()
            .copied()
            .unwrap_or(EgressClass::Json);
        let (mut parts, body) = response.into_parts();

        if parts.status == StatusCode::SWITCHING_PROTOCOLS
            || parts.headers.contains_key(header::UPGRADE)
        {
            return self.block(Violation::Upgrade, method, path, class, String::new());
        }
        if parts.status == StatusCode::PARTIAL_CONTENT
            || parts.headers.contains_key(header::CONTENT_RANGE)
        {
            return self.block(Violation::Range, method, path, class, String::new());
        }

        let essence = content_type_essence(&parts.headers);
        let is_error = parts.status.is_client_error() || parts.status.is_server_error();
        // 没有内容类型的响应不允许有正文。跳转路由发出的记在“跳转”名下，其余记作空响应。
        let untyped = essence.is_none();
        let (bucket, cap) = match essence.as_deref() {
            None if class == EgressClass::Redirect => (class.index(), 0),
            None => (BUCKET_EMPTY, 0),
            Some("application/json") if is_error => (BUCKET_ERROR, ERROR_MAX_BYTES),
            Some(essence) if class.allows(essence) => (class.index(), class.max_bytes()),
            Some(essence) => {
                return self.block(
                    Violation::for_content_type(essence),
                    method,
                    path,
                    class,
                    essence.to_owned(),
                );
            }
        };

        // 已知长度的正文（头里声明的，或正文自己报告的）先比一次，超限的不必读取。
        let declared = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
            .max(http_body::Body::size_hint(&body).lower());
        if declared > cap as u64 {
            let reason = if untyped {
                Violation::MissingContentType
            } else {
                Violation::DeclaredSize
            };
            return self.block(
                reason,
                method,
                path,
                class,
                format!("length {declared} > {cap}"),
            );
        }

        let bytes = match Limited::new(body, cap).collect().await {
            Ok(collected) => collected.to_bytes(),
            Err(error) if error.downcast_ref::<LengthLimitError>().is_some() => {
                let reason = if untyped {
                    Violation::MissingContentType
                } else {
                    Violation::StreamedSize
                };
                return self.block(reason, method, path, class, format!("body > {cap}"));
            }
            Err(error) => {
                tracing::warn!(target: "park_backend::egress", %method, path, %error, "响应正文读取失败");
                let body = br#"{"error":{"code":"internal","message":"response body failed"}}"#;
                self.count(BUCKET_ERROR, body.len());
                let mut response = Response::new(Body::from(&body[..]));
                *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                let headers = response.headers_mut();
                headers.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                headers.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
                standard_headers(headers);
                return response;
            }
        };

        if let Some(signature) = media_signature(class, &bytes) {
            return self.block(
                Violation::MediaSignature,
                method,
                path,
                class,
                signature.to_owned(),
            );
        }

        self.count(bucket, bytes.len());
        parts.headers.remove(header::TRANSFER_ENCODING);
        // 1xx、204、304 不允许带 Content-Length。
        if parts.status.is_informational()
            || parts.status == StatusCode::NO_CONTENT
            || parts.status == StatusCode::NOT_MODIFIED
        {
            parts.headers.remove(header::CONTENT_LENGTH);
        } else {
            parts
                .headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
        }
        standard_headers(&mut parts.headers);
        Response::from_parts(parts, Body::from(bytes))
    }
}

/// 正文开头是不是媒体文件或播放清单的特征。返回特征的名字。
///
/// 这一道不依赖内容类型：把视频写成 `application/json` 或把清单写成 `text/plain` 也过不去。
fn media_signature(class: EgressClass, body: &[u8]) -> Option<&'static str> {
    let at = |offset: usize, magic: &[u8]| body.get(offset..offset + magic.len()) == Some(magic);
    // 文本类的特征允许前面有 BOM 和空白。
    let text = {
        let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
        let start = body
            .iter()
            .position(|byte| !byte.is_ascii_whitespace())
            .unwrap_or(body.len());
        &body[start..]
    };
    if text.starts_with(b"#EXTM3U") {
        return Some("hls_playlist");
    }
    if text.starts_with(b"<") {
        let head = &text[..text.len().min(1024)];
        if head.windows(4).any(|window| window == b"<MPD") {
            return Some("dash_manifest");
        }
    }
    if at(4, b"ftyp") {
        // AVIF 小图也是这种容器，只在封面小图这一类里放行。
        let avif = [&b"avif"[..], b"avis", b"mif1"]
            .iter()
            .any(|brand| at(8, brand));
        if !(class == EgressClass::Thumbnail && avif) {
            return Some("iso_bmff");
        }
    }
    if [&b"moof"[..], b"moov", b"styp", b"sidx", b"mdat"]
        .iter()
        .any(|kind| at(4, kind))
    {
        return Some("iso_bmff_segment");
    }
    if at(0, b"\x1A\x45\xDF\xA3") {
        return Some("matroska");
    }
    if body.len() > 188 && body[0] == 0x47 && body[188] == 0x47 {
        return Some("mpeg_ts");
    }
    if at(0, b"ID3") || matches!(body, [0xFF, 0xFB | 0xFA | 0xF3 | 0xF2 | 0xF1 | 0xF9, ..]) {
        return Some("mpeg_audio");
    }
    if at(0, b"OggS") {
        return Some("ogg");
    }
    if at(0, b"fLaC") {
        return Some("flac");
    }
    if at(0, b"FLV\x01") {
        return Some("flv");
    }
    if at(0, b"RIFF") && (at(8, b"WAVE") || at(8, b"AVI ")) {
        return Some("riff_media");
    }
    None
}

/// 每个响应都带的头：不带来路、不猜类型、不接受分段请求；没有声明缓存规则的一律不缓存。
fn standard_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}

fn content_type_essence(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    let essence = value.split(';').next()?.trim();
    (!essence.is_empty()).then(|| essence.to_ascii_lowercase())
}

/// 套在整个应用最外层的中间件。
pub async fn enforce(
    State(gate): State<Arc<EgressGate>>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    if method == Method::CONNECT || method == Method::TRACE {
        return gate.block(
            Violation::Method,
            &method,
            &path,
            EgressClass::Json,
            String::new(),
        );
    }
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let response = gate.inspect(&method, &path, response).await;
    // 访问日志只记路径，不记查询串（里面可能有口令）。
    tracing::debug!(
        target: "park_backend::access",
        %method,
        path,
        status = response.status().as_u16(),
        bytes = response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("0"),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "response"
    );
    response
}

/// 给一条路由的响应标上类别。
pub fn tag(class: EgressClass) -> impl Fn(Response) -> std::future::Ready<Response> + Clone {
    move |mut response: Response| {
        response.extensions_mut().insert(class);
        std::future::ready(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{middleware, response::IntoResponse, routing::get, Router};
    use tower::ServiceExt;

    fn app(gate: Arc<EgressGate>, routes: Router) -> Router {
        routes.layer(middleware::from_fn_with_state(gate, enforce))
    }

    fn classed(class: EgressClass, content_type: &'static str, size: usize) -> Router {
        Router::new().route(
            "/x",
            get(move || async move {
                ([(header::CONTENT_TYPE, content_type)], vec![b'a'; size]).into_response()
            })
            .layer(middleware::map_response(tag(class))),
        )
    }

    async fn call(app: Router, method: Method) -> Response {
        app.oneshot(
            http::Request::builder()
                .method(method)
                .uri("/x?token=secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
    }

    async fn body_len(response: Response) -> usize {
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .len()
    }

    #[test]
    fn no_class_allows_media_types() {
        for class in EgressClass::ALL {
            for essence in class.content_types() {
                assert!(
                    !essence.starts_with("video/")
                        && !essence.starts_with("audio/")
                        && !essence.contains("mpegurl")
                        && !essence.contains("dash")
                        && *essence != "application/octet-stream"
                        && *essence != "image/gif"
                        && *essence != "image/png",
                    "{} 不该允许 {essence}",
                    class.name()
                );
            }
            // 上限写死在这里：调大任何一类都必须同时改这条断言，并说明理由。
            assert!(class.max_bytes() <= 2 * MIB, "{} 的上限过大", class.name());
        }
        assert_eq!(EgressClass::Thumbnail.max_bytes(), 256 * KIB);
        assert_eq!(EgressClass::Redirect.max_bytes(), 0);
    }

    #[tokio::test]
    async fn passes_declared_class_within_limit() {
        let gate = EgressGate::new();
        let response = call(
            app(
                gate.clone(),
                classed(EgressClass::Json, "application/json; charset=utf-8", 300),
            ),
            Method::GET,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(response.headers()[header::ACCEPT_RANGES], "none");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "300");
        assert_eq!(body_len(response).await, 300);
        let snapshot = gate.snapshot();
        assert_eq!(snapshot.violations_total, 0);
        assert_eq!(
            snapshot.classes["json"],
            BucketSnapshot {
                responses: 1,
                bytes: 300
            }
        );
        assert_eq!(snapshot.bytes_total, 300);
    }

    #[tokio::test]
    async fn blocks_media_content_types_whatever_the_class() {
        let cases = [
            ("video/mp4", Violation::Video),
            ("video/webm", Violation::Video),
            ("video/mp2t", Violation::Video),
            ("audio/mpeg", Violation::Audio),
            ("audio/mp4", Violation::Audio),
            ("application/vnd.apple.mpegurl", Violation::Playlist),
            ("application/x-mpegURL", Violation::Playlist),
            ("application/dash+xml", Violation::Playlist),
            ("application/octet-stream", Violation::Binary),
            ("multipart/byteranges; boundary=x", Violation::Binary),
            ("image/gif", Violation::ContentType),
            ("image/png", Violation::ContentType),
        ];
        for class in EgressClass::ALL {
            for (content_type, reason) in cases {
                let gate = EgressGate::new();
                let response = call(
                    app(gate.clone(), classed(class, content_type, 64)),
                    Method::GET,
                )
                .await;
                assert_eq!(
                    response.status(),
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "{} 放行了 {content_type}",
                    class.name()
                );
                let body = response.into_body().collect().await.unwrap().to_bytes();
                assert!(body.starts_with(b"{\"error\""));
                assert!(!body.windows(8).any(|window| window == b"aaaaaaaa"));
                let snapshot = gate.snapshot();
                assert_eq!(snapshot.violations[reason.name()], 1, "{content_type}");
                assert_eq!(snapshot.recent_violations[0].path, "/x");
                assert_eq!(snapshot.classes[class.name()].bytes, 0);
            }
        }
    }

    #[tokio::test]
    async fn blocks_content_type_of_another_class() {
        let gate = EgressGate::new();
        let response = call(
            app(gate.clone(), classed(EgressClass::Json, "image/webp", 64)),
            Method::GET,
        )
        .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(gate.snapshot().violations["content_type"], 1);
    }

    #[tokio::test]
    async fn blocks_oversized_bodies_before_sending_anything() {
        for class in EgressClass::ALL {
            let Some(content_type) = class.content_types().first().copied() else {
                continue;
            };
            let gate = EgressGate::new();
            let response = call(
                app(
                    gate.clone(),
                    classed(class, content_type, class.max_bytes() + 1),
                ),
                Method::GET,
            )
            .await;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert!(body_len(response).await < 200);
            let snapshot = gate.snapshot();
            assert_eq!(snapshot.violations_total, 1, "{}", class.name());
            assert_eq!(snapshot.classes[class.name()].bytes, 0);

            let gate = EgressGate::new();
            let response = call(
                app(
                    gate.clone(),
                    classed(class, content_type, class.max_bytes()),
                ),
                Method::GET,
            )
            .await;
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "{} 上限内应放行",
                class.name()
            );
            assert_eq!(gate.snapshot().violations_total, 0);
        }
    }

    #[tokio::test]
    async fn blocks_streamed_body_without_length() {
        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async {
                let chunks =
                    futures_util::stream::iter((0..40).map(|_| {
                        Ok::<_, std::io::Error>(bytes::Bytes::from(vec![b'a'; 64 * KIB]))
                    }));
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    Body::from_stream(chunks),
                )
                    .into_response()
            }),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(body_len(response).await < 200);
        assert_eq!(gate.snapshot().violations["streamed_size"], 1);
    }

    #[tokio::test]
    async fn blocks_body_without_content_type() {
        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async { Response::new(Body::from(vec![0u8; 10])) }),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(gate.snapshot().violations["missing_content_type"], 1);
    }

    #[tokio::test]
    async fn blocks_ranges_upgrades_and_tunnel_methods() {
        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async {
                (
                    StatusCode::PARTIAL_CONTENT,
                    [
                        (header::CONTENT_TYPE, "application/json"),
                        (header::CONTENT_RANGE, "bytes 0-1/2"),
                    ],
                    "{}",
                )
                    .into_response()
            }),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(gate.snapshot().violations["range"], 1);

        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async {
                (
                    StatusCode::SWITCHING_PROTOCOLS,
                    [(header::UPGRADE, "websocket")],
                )
                    .into_response()
            }),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(gate.snapshot().violations["upgrade"], 1);

        for method in [Method::CONNECT, Method::TRACE] {
            let gate = EgressGate::new();
            let response = call(
                app(
                    gate.clone(),
                    classed(EgressClass::Json, "application/json", 2),
                ),
                method,
            )
            .await;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(gate.snapshot().violations["method"], 1);
        }
    }

    #[tokio::test]
    async fn redirect_class_carries_no_body() {
        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, "https://media.example.com/a.mp4")],
                )
                    .into_response()
            })
            .layer(middleware::map_response(tag(EgressClass::Redirect))),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "0");
        assert_eq!(body_len(response).await, 0);
        let snapshot = gate.snapshot();
        assert_eq!(snapshot.violations_total, 0);
        // 发出的跳转记在“跳转”名下：次数看得见，字节数永远是 0。
        assert_eq!(snapshot.classes["redirect"].responses, 1);
        assert_eq!(snapshot.classes["redirect"].bytes, 0);
        assert_eq!(snapshot.classes["empty"].responses, 0);
        assert_eq!(snapshot.bytes_total, 0);

        // 跳转路由不能改口发正文。
        let gate = EgressGate::new();
        let response = call(
            app(
                gate.clone(),
                classed(EgressClass::Redirect, "application/json", 8),
            ),
            Method::GET,
        )
        .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(gate.snapshot().violations["content_type"], 1);

        // 不写内容类型、直接带正文也不行；被拦下的不算一次跳转。
        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async {
                let mut response = Response::new(Body::from(vec![0u8; 10]));
                *response.status_mut() = StatusCode::FOUND;
                response
            })
            .layer(middleware::map_response(tag(EgressClass::Redirect))),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let snapshot = gate.snapshot();
        assert_eq!(snapshot.violations["missing_content_type"], 1);
        assert_eq!(snapshot.classes["redirect"].responses, 0);
    }

    #[tokio::test]
    async fn error_bodies_are_small_json_for_every_class() {
        for class in EgressClass::ALL {
            let gate = EgressGate::new();
            let routes = Router::new().route(
                "/x",
                get(|| async {
                    (
                        StatusCode::NOT_FOUND,
                        [(header::CONTENT_TYPE, "application/json")],
                        r#"{"error":{"code":"not_found"}}"#,
                    )
                        .into_response()
                })
                .layer(middleware::map_response(tag(class))),
            );
            let response = call(app(gate.clone(), routes), Method::GET).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            let snapshot = gate.snapshot();
            assert_eq!(snapshot.violations_total, 0);
            assert_eq!(snapshot.classes["error"].responses, 1);
        }
        let gate = EgressGate::new();
        let routes = Router::new().route(
            "/x",
            get(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    [(header::CONTENT_TYPE, "application/json")],
                    vec![b' '; ERROR_MAX_BYTES + 1],
                )
                    .into_response()
            })
            .layer(middleware::map_response(tag(EgressClass::Redirect))),
        );
        let response = call(app(gate.clone(), routes), Method::GET).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(gate.snapshot().violations["declared_size"], 1);
    }

    #[tokio::test]
    async fn metrics_text_lists_every_counter() {
        let gate = EgressGate::new();
        let _ = call(
            app(gate.clone(), classed(EgressClass::Json, "video/mp4", 2)),
            Method::GET,
        )
        .await;
        let text = gate.render_metrics();
        assert!(text.contains("park_backend_egress_violations_total{reason=\"video\"} 1"));
        assert!(text.contains("park_backend_egress_bytes_total{class=\"thumbnail\"} 0"));
        for reason in Violation::ALL {
            assert!(text.contains(&format!("reason=\"{}\"", reason.name())));
        }
    }

    #[test]
    fn recognises_media_signatures() {
        let mut ts = vec![0u8; 400];
        ts[0] = 0x47;
        ts[188] = 0x47;
        let mut mp4 = vec![0, 0, 0, 0x20];
        mp4.extend_from_slice(b"ftypisom\0\0\x02\0isomiso2avc1mp41");
        let mut avif = vec![0, 0, 0, 0x1C];
        avif.extend_from_slice(b"ftypavif\0\0\0\0avifmif1miaf");
        let mut segment = vec![0, 0, 0, 0x18];
        segment.extend_from_slice(b"styp");
        let cases: [(&[u8], Option<&str>); 22] = [
            (b"#EXTM3U\n#EXT-X-VERSION:3\n", Some("hls_playlist")),
            (b"\xEF\xBB\xBF\n  #EXTM3U\n", Some("hls_playlist")),
            (
                b"<?xml version=\"1.0\"?>\n<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\">",
                Some("dash_manifest"),
            ),
            (&mp4, Some("iso_bmff")),
            (&avif, Some("iso_bmff")),
            (&segment, Some("iso_bmff_segment")),
            (b"\x1A\x45\xDF\xA3\x01\0\0\0", Some("matroska")),
            (&ts, Some("mpeg_ts")),
            (b"ID3\x04\0\0\0\0\0\0", Some("mpeg_audio")),
            (b"\xFF\xFB\x90\x64", Some("mpeg_audio")),
            (b"\xFF\xF1\x50\x80", Some("mpeg_audio")),
            (b"OggS\0\x02", Some("ogg")),
            (b"fLaC\0\0\0\x22", Some("flac")),
            (b"FLV\x01\x05", Some("flv")),
            (b"RIFF\x24\0\0\0WAVEfmt ", Some("riff_media")),
            (b"RIFF\x24\0\0\0AVI LIST", Some("riff_media")),
            // 下面这些是后台正常会发的内容。
            (b"{\"items\":[]}", None),
            (b"<!doctype html><html lang=\"zh-CN\">", None),
            (b"# HELP park_backend_egress_responses_total\n", None),
            (b"\xFF\xD8\xFF\xE0\0\x10JFIF", None),
            (b"RIFF\x24\0\0\0WEBPVP8 ", None),
            (b"", None),
        ];
        for (body, expected) in cases {
            assert_eq!(
                media_signature(EgressClass::Json, body),
                expected,
                "{body:?}"
            );
        }
        // AVIF 只在封面小图这一类里放行；真正的视频容器在哪一类都不行。
        assert_eq!(media_signature(EgressClass::Thumbnail, &avif), None);
        assert_eq!(
            media_signature(EgressClass::Thumbnail, &mp4),
            Some("iso_bmff")
        );
    }

    #[tokio::test]
    async fn blocks_media_disguised_as_an_allowed_type() {
        let mut mp4 = vec![0, 0, 0, 0x20];
        mp4.extend_from_slice(b"ftypisom\0\0\x02\0isomiso2avc1mp41");
        mp4.resize(4096, 0xAB);
        let disguises: [(EgressClass, &'static str, Vec<u8>); 4] = [
            (EgressClass::Json, "application/json", mp4.clone()),
            (EgressClass::Thumbnail, "image/jpeg", mp4),
            (
                EgressClass::Text,
                "text/plain; charset=utf-8",
                b"#EXTM3U\n#EXTINF:4,\nseg0.ts\n".to_vec(),
            ),
            (
                EgressClass::Asset,
                "text/javascript",
                b"\x1A\x45\xDF\xA3webm".to_vec(),
            ),
        ];
        for (class, content_type, body) in disguises {
            let gate = EgressGate::new();
            let routes = Router::new().route(
                "/x",
                get(move || {
                    let body = body.clone();
                    async move { ([(header::CONTENT_TYPE, content_type)], body).into_response() }
                })
                .layer(middleware::map_response(tag(class))),
            );
            let response = call(app(gate.clone(), routes), Method::GET).await;
            assert_eq!(
                response.status(),
                StatusCode::INTERNAL_SERVER_ERROR,
                "{content_type}"
            );
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert!(body.starts_with(b"{\"error\""));
            let snapshot = gate.snapshot();
            assert_eq!(snapshot.violations["media_signature"], 1);
            assert_eq!(snapshot.classes[class.name()].bytes, 0);
        }
    }
}
