//! 集成测试共用的支撑：固定数据、临时数据库、发请求。

#![allow(dead_code)]

use std::sync::Arc;

use axum::{body::Body, Router};
use bytes::Bytes;
use http::{header, HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt;
use park_backend::{
    host::{fixture::FixtureHost, SourceHost},
    http::{build_router, build_router_with, Route},
    jobs,
    state::{AppState, Settings},
    testing::TestDb,
    urlpolicy::MediaUrlPolicy,
};
use serde_json::{json, Value};
use tower::ServiceExt;

pub const ADMIN_TOKEN: &str = "test-admin-token-0123456789abcdef";

pub const DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
pub const IPHONE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";

/// 一个响应：状态、头和已经读完的正文。
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("不是 JSON：{:?}", String::from_utf8_lossy(&self.body)))
    }

    pub fn header(&self, name: header::HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
}

/// 向应用发一个请求并读完响应。
pub async fn send(
    router: &Router,
    method: Method,
    path: &str,
    headers: &[(header::HeaderName, &str)],
    body: Option<Value>,
) -> Reply {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(name, *value);
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: body.collect().await.unwrap().to_bytes(),
    }
}

/// 不连数据库的应用：只用来测不需要数据的路径（出口检查、鉴权、路由清单）。
pub fn offline_state(admin_token: Option<&str>) -> AppState {
    // 指向一个连不上的地址，并把等待时间压到很短：用到数据库的请求会很快得到 500。
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(50))
        .connect_lazy("postgres://park:park@127.0.0.1:1/unreachable")
        .unwrap();
    let host: Arc<dyn SourceHost> =
        Arc::new(FixtureHost::from_value(json!({"sources": []})).unwrap());
    AppState::new(
        pool,
        host,
        MediaUrlPolicy::strict(),
        admin_token,
        Settings::default(),
    )
}

/// 连着临时数据库和固定数据源的完整应用。
pub struct TestApp {
    pub state: AppState,
    pub host: Arc<FixtureHost>,
    pub router: Router,
    // 最后释放：离开作用域时删除临时库。
    database: TestDb,
}

impl TestApp {
    /// 没有配置测试数据库时返回 `None`，调用方直接结束测试。
    pub async fn start(fixture: Value, settings: Settings) -> Option<Self> {
        Self::start_with(fixture, settings, Vec::new()).await
    }

    pub async fn start_with(fixture: Value, settings: Settings, extra: Vec<Route>) -> Option<Self> {
        let database = TestDb::create().await?;
        let host = Arc::new(FixtureHost::from_value(fixture).unwrap());
        let state = AppState::new(
            database.pool.clone(),
            host.clone(),
            MediaUrlPolicy::strict(),
            Some(ADMIN_TOKEN),
            settings,
        );
        jobs::sync_sources(&state).await.unwrap();
        let router = if extra.is_empty() {
            build_router(state.clone())
        } else {
            build_router_with(state.clone(), extra)
        };
        Some(Self {
            state,
            host,
            router,
            database,
        })
    }

    pub async fn get(&self, path: &str) -> Reply {
        send(&self.router, Method::GET, path, &[], None).await
    }

    pub async fn get_as(&self, path: &str, user_agent: &str) -> Reply {
        send(
            &self.router,
            Method::GET,
            path,
            &[(header::USER_AGENT, user_agent)],
            None,
        )
        .await
    }

    pub async fn post(&self, path: &str, body: Option<Value>) -> Reply {
        send(&self.router, Method::POST, path, &[], body).await
    }

    pub async fn post_as(&self, path: &str, user_agent: &str, body: Option<Value>) -> Reply {
        send(
            &self.router,
            Method::POST,
            path,
            &[(header::USER_AGENT, user_agent)],
            body,
        )
        .await
    }

    pub async fn admin(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        let bearer = format!("Bearer {ADMIN_TOKEN}");
        send(
            &self.router,
            method,
            path,
            &[(header::AUTHORIZATION, bearer.as_str())],
            body,
        )
        .await
    }

    /// 抓取、发起检查、交回“全部通过”的结果、写能力表、准入。返回检查的编号和口令。
    pub async fn admit_with_passing_probe(
        &self,
        source: &str,
        client_class: &str,
    ) -> (String, String) {
        let crawl = self
            .admin(
                Method::POST,
                &format!("/api/v1/admin/sources/{source}/crawl"),
                None,
            )
            .await;
        assert_eq!(crawl.status, StatusCode::OK, "{:?}", crawl.json());
        let created = self
            .admin(
                Method::POST,
                &format!("/api/v1/admin/sources/{source}/probe-runs"),
                Some(json!({"items": 5})),
            )
            .await;
        assert_eq!(created.status, StatusCode::OK, "{:?}", created.json());
        let created = created.json();
        let run = created["id"].as_str().unwrap().to_owned();
        let token = created["token"].as_str().unwrap().to_owned();
        let samples = self
            .get(&format!("/api/v1/probe/runs/{run}?token={token}"))
            .await
            .json();
        let results: Vec<Value> = samples["samples"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|sample| sample["kind"] != "page")
            .map(|sample| json!({"sample_id": sample["id"], "evidence": passing_evidence(sample)}))
            .collect();
        let submitted = self
            .post(
                &format!("/api/v1/probe/runs/{run}/results?token={token}"),
                Some(json!({
                    "session": format!("device-{client_class}-1"),
                    "client_class": client_class,
                    "results": results,
                })),
            )
            .await;
        assert_eq!(submitted.status, StatusCode::OK, "{:?}", submitted.json());
        let evaluated = self
            .admin(
                Method::POST,
                &format!("/api/v1/admin/probe-runs/{run}/evaluate"),
                None,
            )
            .await;
        assert_eq!(evaluated.status, StatusCode::OK, "{:?}", evaluated.json());
        let admitted = self
            .admin(
                Method::POST,
                &format!("/api/v1/admin/sources/{source}/status"),
                Some(json!({"status": "admitted"})),
            )
            .await;
        assert_eq!(admitted.status, StatusCode::OK, "{:?}", admitted.json());
        (run, token)
    }
}

/// 一份“在真机上实际播放/显示成功”的证据。
pub fn passing_evidence(sample: &Value) -> Value {
    match (
        sample["kind"].as_str().unwrap(),
        sample["format"].as_str().unwrap_or_default(),
    ) {
        ("cover" | "image", _) => json!({"element": {"event": "loaded"}}),
        ("embed", _) => json!({"manual": "yes"}),
        (_, "hls") => json!({
            "hls": {"native": {"event": "playing"}},
            "entry": {"event": "playing"},
        }),
        _ => json!({"element": {"event": "playing"}, "entry": {"event": "playing"}}),
    }
}

/// 一份“被源站拒绝”的证据。
pub fn failing_evidence(sample: &Value) -> Value {
    match (
        sample["kind"].as_str().unwrap(),
        sample["format"].as_str().unwrap_or_default(),
    ) {
        ("cover" | "image", _) => json!({"element": {"event": "error"}}),
        ("embed", _) => json!({"manual": "no"}),
        (_, "hls") => json!({
            "hls": {"native": {"event": "error"}, "mse": true, "playlist": {"ok": false, "status": 403}},
        }),
        _ => json!({"element": {"event": "error", "error_code": 4}, "fetch": {"ok": false}}),
    }
}

/// 测试用的固定数据：两个可收录的视频源、一个图片源、两个不收录的源。
/// 地址都在示例域名上，测试不会去访问它们。
pub fn fixture() -> Value {
    json!({
        "sources": [
            {
                "key": "demo-video",
                "name": "演示视频站",
                "type": "video",
                "category": "adult",
                "feeds": ["latest"],
                "defaultFeed": "latest",
                "items": [
                    {"id": "v1", "title": "演示视频一", "cover": "https://img.example.com/c/v1.jpg",
                     "coverAspect": 1.78, "duration": "12:34", "tags": ["演示", "高清"], "authors": ["演示作者"]},
                    {"id": "v2", "title": "演示视频二", "cover": "https://img.example.com/c/v2.jpg",
                     "duration": 95, "tags": ["演示"]},
                    {"id": "v3", "title": "偷拍 演示", "cover": "https://img.example.com/c/v3.jpg"},
                    {"id": "v4", "title": "没有封面的演示", "cover": ""},
                    {"id": "v5", "title": "内网封面的演示", "cover": "http://10.0.0.5/c/v5.jpg"},
                    {"id": "v6", "title": "演示视频六", "cover": "https://img.example.com/c/v6.jpg"}
                ],
                "details": {
                    "v1": {"id": "v1", "title": "演示视频一", "url": "https://www.example.com/watch/v1"},
                    "v2": {"id": "v2", "title": "演示视频二", "url": "https://www.example.com/watch/v2",
                           "chapters": [{"id": "ep1", "title": "第一集"}]}
                },
                "videos": {
                    "v1": [
                        {"quality": 1080, "label": "1080P", "url": "https://cdn.example.com/v/v1-1080.mp4"},
                        {"quality": 720, "label": "720P", "url": "https://cdn.example.com/v/v1-720.mp4", "preferred": true},
                        {"quality": 480, "label": "内网线路", "url": "https://192.168.1.9/v/v1-480.mp4"}
                    ],
                    "v2": [
                        {"quality": 720, "label": "HLS", "url": "https://hls.example.com/v2/master.m3u8", "format": "hls",
                         "headers": {"Referer": "https://www.example.com/"}}
                    ],
                    "v4": [{"quality": 720, "url": "https://cdn.example.com/v/v4.mp4"}],
                    "v5": [{"quality": 720, "url": "https://cdn.example.com/v/v5.mp4"}]
                },
                "errors": {
                    "videos:v6": {"code": "NETWORK", "message": "模拟源站超时"}
                }
            },
            {
                "key": "demo-embed",
                "name": "演示嵌入站",
                "type": "video",
                "category": "jav",
                "feeds": ["hot"],
                "items": [
                    {"id": "e1", "title": "只能嵌入的演示", "cover": "https://img.example.net/c/e1.jpg"}
                ],
                "details": {
                    "e1": {"id": "e1", "title": "只能嵌入的演示", "url": "https://www.example.net/v/e1"}
                },
                "videos": {
                    "e1": [{"quality": 720, "url": "https://locked.example.net/v/e1.mp4",
                            "headers": {"Referer": "https://www.example.net/"}}]
                }
            },
            {
                "key": "demo-comic",
                "name": "演示图库",
                "type": "comic",
                "category": "doujin",
                "feeds": ["latest"],
                "items": [
                    {"id": "c1", "title": "演示画册", "cover": "https://img.example.org/c/c1.jpg", "coverAspect": 0.7}
                ],
                "details": {
                    "c1": {"id": "c1", "title": "演示画册", "url": "https://www.example.org/g/c1",
                           "chapters": [{"id": "ch1", "title": "全一话"}]}
                },
                "chapters": {
                    "c1": {"pages": [{"url": "https://img.example.org/p/c1-001.jpg"},
                                     {"url": "https://img.example.org/p/c1-002.jpg"}]}
                }
            },
            {
                "key": "demo-members",
                "name": "演示会员站",
                "type": "video",
                "category": "jav",
                "feeds": ["latest"],
                "accountRequired": true,
                "items": [{"id": "m1", "title": "会员演示", "cover": "https://img.example.com/c/m1.jpg"}]
            },
            {
                "key": "demo-gossip",
                "name": "演示吃瓜站",
                "type": "comic",
                "category": "feed",
                "feeds": ["latest"],
                "items": [{"id": "g1", "title": "吃瓜演示", "cover": "https://img.example.com/c/g1.jpg"}]
            }
        ],
        "texts": {
            "https://hls.example.com/v2/master.m3u8": {
                "contentType": "application/vnd.apple.mpegurl",
                "text": "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1400000,RESOLUTION=1280x720\n720/index.m3u8\n"
            },
            "https://hls.example.com/v2/720/index.m3u8": {
                "contentType": "application/vnd.apple.mpegurl",
                "text": "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://keys.example.com/v2/key.bin\"\n#EXTINF:4.0,\nseg-000.ts\n#EXTINF:4.0,\nseg-001.ts\n#EXT-X-ENDLIST\n"
            }
        }
    })
}
