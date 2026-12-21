//! 硬性规则的测试：视频、音频和原图永不经过后台。
//!
//! 这份测试是规则的一部分。新增路由、放宽出口检查的白名单或上限，都必须先改这里，
//! 改动因此会出现在评审里。

mod common;

use std::{collections::BTreeSet, path::Path};

use axum::{
    body::Body,
    response::{IntoResponse, Response},
    routing::get,
};
use bytes::Bytes;
use common::{offline_state, send, ADMIN_TOKEN};
use futures_util::stream;
use http::{header, Method, StatusCode};
use park_backend::{
    egress::EgressClass,
    http::{build_router, build_router_with, route_table, Access, Route},
    web::WebApp,
};

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

/// 分片地址表的路径。路径里带“segment”的只允许这一条。
const SEGMENT_TABLE: &str = "/api/v1/items/{id}/segments";

/// 后台对外的全部路由。任何增删都要改这张表。
const ROUTES: &[(&str, &str, EgressClass, Access)] = &[
    // 前端页面和它的脚本、样式、图标：启动时读进内存的固定文件。
    ("GET", "/", EgressClass::Page, Access::Public),
    ("GET", "/assets/{file}", EgressClass::Asset, Access::Public),
    (
        "GET",
        "/manifest.webmanifest",
        EgressClass::Asset,
        Access::Public,
    ),
    ("GET", "/icon.svg", EgressClass::Asset, Access::Public),
    ("GET", "/healthz", EgressClass::Json, Access::Public),
    ("GET", "/readyz", EgressClass::Json, Access::Public),
    ("GET", "/api/v1/feed", EgressClass::Json, Access::Public),
    (
        "GET",
        "/api/v1/items/{id}",
        EgressClass::Json,
        Access::Public,
    ),
    (
        "GET",
        "/api/v1/items/{id}/open",
        EgressClass::Json,
        Access::Public,
    ),
    // 漫画的图片地址清单：只有地址，图片由浏览器直接向源站取。
    (
        "GET",
        "/api/v1/items/{id}/pages",
        EgressClass::Json,
        Access::Public,
    ),
    // 小说一章的正文：文字，后台取来存下再发。
    (
        "GET",
        "/api/v1/items/{id}/text",
        EgressClass::Json,
        Access::Public,
    ),
    // 分片地址表：给“只差播放清单”的源用。只有地址和时长，清单由浏览器自己拼，
    // 分片由浏览器直接向源站取；后台不发清单，也不读、不发任何一个分片。
    ("GET", SEGMENT_TABLE, EgressClass::Json, Access::Public),
    // 封面小图：后台重新压过的小 JPEG，整个后台只有这一条路由发图片。
    ("GET", "/thumb/{id}", EgressClass::Thumbnail, Access::Public),
    (
        "POST",
        "/api/v1/items/lookup",
        EgressClass::Json,
        Access::Public,
    ),
    (
        "POST",
        "/api/v1/recommend",
        EgressClass::Json,
        Access::Public,
    ),
    ("GET", "/api/v1/search", EgressClass::Json, Access::Public),
    ("GET", "/api/v1/catalog", EgressClass::Json, Access::Public),
    ("POST", "/api/v1/events", EgressClass::Json, Access::Public),
    (
        "GET",
        "/media/play/{id}",
        EgressClass::Redirect,
        Access::Public,
    ),
    (
        "POST",
        "/media/check/{id}",
        EgressClass::Json,
        Access::Public,
    ),
    ("GET", "/probe", EgressClass::Page, Access::Public),
    ("GET", "/probe/probe.js", EgressClass::Asset, Access::Public),
    (
        "GET",
        "/probe/probe.css",
        EgressClass::Asset,
        Access::Public,
    ),
    (
        "GET",
        "/probe/r/{run}/{sample}",
        EgressClass::Redirect,
        Access::ProbeToken,
    ),
    (
        "GET",
        "/api/v1/probe/runs/{id}",
        EgressClass::Json,
        Access::ProbeToken,
    ),
    (
        "POST",
        "/api/v1/probe/runs/{id}/results",
        EgressClass::Json,
        Access::ProbeToken,
    ),
    (
        "POST",
        "/api/v1/probe/runs/{id}/network",
        EgressClass::Json,
        Access::ProbeToken,
    ),
    ("GET", "/metrics", EgressClass::Text, Access::Admin),
    (
        "GET",
        "/api/v1/admin/egress",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "GET",
        "/api/v1/admin/summary",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "GET",
        "/api/v1/admin/sources",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "GET",
        "/api/v1/admin/sources/{key}",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "PATCH",
        "/api/v1/admin/sources/{key}",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "POST",
        "/api/v1/admin/sources/{key}/crawl",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "POST",
        "/api/v1/admin/sources/{key}/thumbnails",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "POST",
        "/api/v1/admin/sources/{key}/vision",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "POST",
        "/api/v1/admin/sources/{key}/probe-runs",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "POST",
        "/api/v1/admin/sources/{key}/status",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "GET",
        "/api/v1/admin/probe-runs/{id}",
        EgressClass::Json,
        Access::Admin,
    ),
    (
        "POST",
        "/api/v1/admin/probe-runs/{id}/evaluate",
        EgressClass::Json,
        Access::Admin,
    ),
];

fn concrete(path: &str) -> String {
    path.replace("{id}", "00000000-0000-4000-8000-000000000000")
        .replace("{run}", "00000000-0000-4000-8000-000000000000")
        .replace("{sample}", "1")
        .replace("{key}", "demo")
}

#[test]
fn route_inventory_is_exactly_what_was_reviewed() {
    let actual: Vec<(String, &str, EgressClass, Access)> = route_table()
        .iter()
        .map(|route| {
            (
                route.method.to_string(),
                route.path,
                route.class,
                route.access,
            )
        })
        .collect();
    let expected: Vec<(String, &str, EgressClass, Access)> = ROUTES
        .iter()
        .map(|(method, path, class, access)| ((*method).to_owned(), *path, *class, *access))
        .collect();
    assert_eq!(
        actual, expected,
        "路由变了：同时更新 tests/no_relay.rs 里的清单，并说明它发的是什么内容"
    );

    for (method, path, class, _) in ROUTES {
        // /media/ 下只有“跳转”和“上报”两种东西，没有任何一条路由会发媒体内容。
        if path.starts_with("/media/") || path.starts_with("/probe/r/") {
            assert!(
                matches!(class, EgressClass::Redirect | EgressClass::Json),
                "{method} {path}"
            );
        }
        // 后台发图片的路由只有封面小图这一条。
        assert_eq!(
            *class == EgressClass::Thumbnail,
            *path == "/thumb/{id}",
            "{method} {path}"
        );
        for word in [
            "proxy", "relay", "stream", "segment", "playlist", "m3u8", "download",
        ] {
            // 唯一的例外是分片地址表：它的名字如实说明它发的是什么，类别只能是接口数据。
            if *path == SEGMENT_TABLE && word == "segment" {
                assert_eq!(*class, EgressClass::Json);
                continue;
            }
            assert!(
                !path.contains(word),
                "{method} {path} 的路径里出现了 {word}"
            );
        }
    }
}

#[test]
fn egress_classes_cannot_carry_media() {
    for class in EgressClass::ALL {
        for content_type in class.content_types() {
            let media = content_type.starts_with("video/")
                || content_type.starts_with("audio/")
                || content_type.contains("mpegurl")
                || content_type.contains("dash")
                || content_type.contains("octet-stream")
                || content_type.starts_with("multipart/");
            assert!(!media, "{} 不该允许 {content_type}", class.name());
        }
    }
    // 上限写死：调大任何一个都要改这里。
    assert_eq!(EgressClass::Json.max_bytes(), MIB);
    assert_eq!(EgressClass::Page.max_bytes(), 256 * KIB);
    assert_eq!(EgressClass::Asset.max_bytes(), 2 * MIB);
    assert_eq!(EgressClass::Thumbnail.max_bytes(), 256 * KIB);
    assert_eq!(EgressClass::Text.max_bytes(), MIB);
    assert_eq!(EgressClass::Redirect.max_bytes(), 0);
    // 原图不走后台：图片类只有封面小图用的三种格式。
    assert_eq!(
        EgressClass::Thumbnail.content_types(),
        ["image/webp", "image/avif", "image/jpeg"]
    );
}

fn mp4(size: usize) -> Vec<u8> {
    let mut bytes = vec![0, 0, 0, 0x20];
    bytes.extend_from_slice(b"ftypisom\0\0\x02\0isomiso2avc1mp41");
    bytes.resize(size, 0xAB);
    bytes
}

fn typed(content_type: &'static str, body: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

/// 故意违规的路由：假设将来有人写出了这样的代码，出口检查必须把它拦在最后一步。
fn canaries() -> Vec<(&'static str, &'static str, Route)> {
    fn canary(path: &'static str, class: EgressClass, respond: fn() -> Response) -> Route {
        Route::new(
            Method::GET,
            path,
            class,
            Access::Public,
            get(move || async move { respond() }),
        )
    }
    vec![
        (
            "/canary/video",
            "video",
            canary("/canary/video", EgressClass::Json, || {
                typed("video/mp4", mp4(64 * KIB))
            }),
        ),
        (
            "/canary/webm",
            "video",
            canary("/canary/webm", EgressClass::Asset, || {
                typed("video/webm", b"\x1A\x45\xDF\xA3".to_vec())
            }),
        ),
        (
            "/canary/ts",
            "video",
            canary("/canary/ts", EgressClass::Json, || {
                typed("video/mp2t", vec![0x47; 188 * 4])
            }),
        ),
        (
            "/canary/audio",
            "audio",
            canary("/canary/audio", EgressClass::Json, || {
                typed("audio/mpeg", b"ID3\x04\0\0\0\0\0\0".to_vec())
            }),
        ),
        (
            "/canary/playlist",
            "playlist",
            canary("/canary/playlist", EgressClass::Text, || {
                typed("application/vnd.apple.mpegurl", b"#EXTM3U\n".to_vec())
            }),
        ),
        (
            "/canary/dash",
            "playlist",
            canary("/canary/dash", EgressClass::Json, || {
                typed("application/dash+xml", b"<MPD></MPD>".to_vec())
            }),
        ),
        (
            "/canary/binary",
            "binary",
            canary("/canary/binary", EgressClass::Json, || {
                typed("application/octet-stream", vec![1; 4 * KIB])
            }),
        ),
        (
            "/canary/original-image",
            "content_type",
            canary("/canary/original-image", EgressClass::Json, || {
                typed("image/png", b"\x89PNG\r\n\x1a\n".to_vec())
            }),
        ),
        // 伪装：类型写成允许的，正文却是媒体。
        (
            "/canary/disguised-json",
            "media_signature",
            canary("/canary/disguised-json", EgressClass::Json, || {
                typed("application/json", mp4(64 * KIB))
            }),
        ),
        (
            "/canary/disguised-thumbnail",
            "media_signature",
            canary(
                "/canary/disguised-thumbnail",
                EgressClass::Thumbnail,
                || typed("image/jpeg", mp4(64 * KIB)),
            ),
        ),
        (
            "/canary/disguised-playlist",
            "media_signature",
            canary("/canary/disguised-playlist", EgressClass::Text, || {
                typed(
                    "text/plain; charset=utf-8",
                    b"#EXTM3U\n#EXTINF:4,\nhttps://cdn.example.com/seg0.ts\n".to_vec(),
                )
            }),
        ),
        (
            "/canary/disguised-segment",
            "media_signature",
            canary("/canary/disguised-segment", EgressClass::Json, || {
                typed("application/json", vec![0x47; 188 * 8])
            }),
        ),
        // 体积：声明长度超限、不声明长度一直发、把大文件切成“刚好不超限”也不行（见下一个测试）。
        (
            "/canary/huge",
            "declared_size",
            canary("/canary/huge", EgressClass::Json, || {
                typed("application/json", vec![b' '; MIB + 1])
            }),
        ),
        (
            "/canary/endless",
            "streamed_size",
            canary("/canary/endless", EgressClass::Json, || {
                let chunks = stream::repeat_with(|| {
                    Ok::<_, std::io::Error>(Bytes::from(vec![b' '; 64 * KIB]))
                });
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    Body::from_stream(chunks),
                )
                    .into_response()
            }),
        ),
        (
            "/canary/big-thumbnail",
            "declared_size",
            canary("/canary/big-thumbnail", EgressClass::Thumbnail, || {
                let mut jpeg = b"\xFF\xD8\xFF\xE0\0\x10JFIF".to_vec();
                jpeg.resize(256 * KIB + 1, 0);
                typed("image/jpeg", jpeg)
            }),
        ),
        // 分段、协议升级、带正文的跳转、没有类型的正文。
        (
            "/canary/range",
            "range",
            canary("/canary/range", EgressClass::Json, || {
                (
                    StatusCode::PARTIAL_CONTENT,
                    [
                        (header::CONTENT_TYPE, "application/json"),
                        (header::CONTENT_RANGE, "bytes 0-9/100"),
                    ],
                    vec![b' '; 10],
                )
                    .into_response()
            }),
        ),
        (
            "/canary/upgrade",
            "upgrade",
            canary("/canary/upgrade", EgressClass::Json, || {
                (
                    StatusCode::SWITCHING_PROTOCOLS,
                    [(header::UPGRADE, "websocket")],
                )
                    .into_response()
            }),
        ),
        (
            "/canary/redirect-with-body",
            "content_type",
            canary("/canary/redirect-with-body", EgressClass::Redirect, || {
                (
                    StatusCode::FOUND,
                    [
                        (header::LOCATION, "https://cdn.example.com/a.mp4"),
                        (header::CONTENT_TYPE, "text/html"),
                    ],
                    "<a href=\"https://cdn.example.com/a.mp4\">moved</a>",
                )
                    .into_response()
            }),
        ),
        (
            "/canary/untyped",
            "missing_content_type",
            canary("/canary/untyped", EgressClass::Json, || {
                Response::new(Body::from(vec![0u8; 512]))
            }),
        ),
    ]
}

#[tokio::test]
async fn violating_routes_are_stopped_at_the_exit() {
    let state = offline_state(None);
    let cases = canaries();
    let expected: Vec<(&str, &str)> = cases
        .iter()
        .map(|(path, reason, _)| (*path, *reason))
        .collect();
    let router = build_router_with(
        state.clone(),
        cases.into_iter().map(|(_, _, route)| route).collect(),
    );
    for (index, (path, reason)) in expected.iter().enumerate() {
        let reply = send(&router, Method::GET, path, &[], None).await;
        assert_eq!(
            reply.status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{path} 没有被拦下"
        );
        assert_eq!(reply.error_code(), "egress_blocked", "{path}");
        assert!(reply.body.len() < 200, "{path} 漏出了正文");
        assert_eq!(reply.header(header::CONTENT_TYPE), Some("application/json"));
        assert_eq!(reply.header(header::CONTENT_RANGE), None);
        assert_eq!(reply.header(header::UPGRADE), None);
        assert_eq!(
            reply.header(header::LOCATION),
            None,
            "{path} 漏出了跳转地址"
        );
        let snapshot = state.gate.snapshot();
        assert_eq!(snapshot.violations_total, index as u64 + 1, "{path}");
        let last = snapshot.recent_violations.last().unwrap();
        assert_eq!((last.path.as_str(), last.reason.name()), (*path, *reason));
    }
    // 拦下的响应只留下很小的错误正文；六个内容类别的字节数都还是零。
    let snapshot = state.gate.snapshot();
    for class in EgressClass::ALL {
        assert_eq!(snapshot.classes[class.name()].bytes, 0, "{}", class.name());
    }
    assert!(snapshot.bytes_total < 200 * expected.len() as u64);
    // 计数能在监控指标里看到。
    let text = state.gate.render_metrics();
    assert!(text.contains("park_backend_egress_violations_total{reason=\"media_signature\"} 4"));
    assert!(text.contains("park_backend_egress_violations_total{reason=\"video\"} 3"));
}

#[tokio::test]
async fn tunnel_methods_and_ranges_get_nothing() {
    let state = offline_state(Some(ADMIN_TOKEN));
    let router = build_router(state.clone());
    for method in [Method::CONNECT, Method::TRACE] {
        let reply = send(&router, method, "/media/play/1", &[], None).await;
        assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(reply.error_code(), "egress_blocked");
    }
    assert_eq!(state.gate.snapshot().violations["method"], 2);

    // 每一条路由：带上 Range 请求头也不会得到分段响应，响应都声明不支持分段。
    for (method, path, _, _) in ROUTES {
        let reply = send(
            &router,
            method.parse().unwrap(),
            &concrete(path),
            &[(header::RANGE, "bytes=0-1048575")],
            None,
        )
        .await;
        assert_ne!(reply.status, StatusCode::PARTIAL_CONTENT, "{method} {path}");
        assert_eq!(reply.header(header::CONTENT_RANGE), None, "{method} {path}");
        assert_eq!(
            reply.header(header::ACCEPT_RANGES),
            Some("none"),
            "{method} {path}"
        );
        assert_eq!(
            reply.header(header::REFERRER_POLICY),
            Some("no-referrer"),
            "{method} {path}"
        );
        assert_eq!(
            reply.header(header::X_CONTENT_TYPE_OPTIONS),
            Some("nosniff"),
            "{method} {path}"
        );
        assert!(reply.body.len() <= 2 * MIB, "{method} {path}");
    }
    // 上面这些请求里没有新的拦截：正常路由不会触发出口检查。
    assert_eq!(state.gate.snapshot().violations_total, 2);
}

#[tokio::test]
async fn malformed_requests_get_json_errors_not_violations() {
    let state = offline_state(Some(ADMIN_TOKEN));
    let router = build_router(state.clone());
    let bearer = format!("Bearer {ADMIN_TOKEN}");
    let admin = [(header::AUTHORIZATION, bearer.as_str())];

    // 方法、路径、请求头、正文、应得的状态码。
    type Case<'a> = (
        Method,
        &'a str,
        &'a [(header::HeaderName, &'a str)],
        Option<&'a str>,
        StatusCode,
    );
    let cases: Vec<Case<'_>> = vec![
        (
            Method::GET,
            "/no/such/path",
            &[],
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "/media/play/not-a-number",
            &[],
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "/api/v1/items/99999999999999999999",
            &[],
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "/api/v1/feed?limit=abc",
            &[],
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            Method::GET,
            "/api/v1/feed?client=fridge",
            &[],
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            Method::GET,
            "/api/v1/probe/runs/not-a-uuid?token=x",
            &[],
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::DELETE,
            "/api/v1/feed",
            &[],
            None,
            StatusCode::METHOD_NOT_ALLOWED,
        ),
        (
            Method::POST,
            "/api/v1/admin/sources/demo/status",
            &admin,
            Some("{not json"),
            StatusCode::BAD_REQUEST,
        ),
        (
            Method::POST,
            "/api/v1/admin/sources/demo/status",
            &admin,
            Some("{\"status\": 5}"),
            StatusCode::BAD_REQUEST,
        ),
        (
            Method::PATCH,
            "/api/v1/admin/sources/demo",
            &admin,
            Some("{\"unknown_field\": true}"),
            StatusCode::BAD_REQUEST,
        ),
    ];
    for (method, path, headers, body, status) in cases {
        let mut request = http::Request::builder().method(method.clone()).uri(path);
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        let request = request
            .body(
                body.map(|body| Body::from(body.to_owned()))
                    .unwrap_or_else(Body::empty),
            )
            .unwrap();
        let response = tower::ServiceExt::oneshot(router.clone(), request)
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{method} {path}");
        if status != StatusCode::METHOD_NOT_ALLOWED {
            assert_eq!(
                response.headers().get(header::CONTENT_TYPE).unwrap(),
                "application/json",
                "{method} {path}"
            );
        }
    }
    // 正文超过请求上限：拒收。
    let oversized = send(
        &router,
        Method::POST,
        "/api/v1/admin/sources/demo/status",
        &admin,
        Some(serde_json::json!({"status": "pending", "reason": "x".repeat(300 * KIB)})),
    )
    .await;
    assert_eq!(oversized.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(state.gate.snapshot().violations_total, 0);
}

#[tokio::test]
async fn admin_routes_need_the_token() {
    let admin_routes: Vec<_> = ROUTES
        .iter()
        .filter(|(_, _, _, access)| *access == Access::Admin)
        .collect();
    assert!(admin_routes.len() >= 10);

    let router = build_router(offline_state(Some(ADMIN_TOKEN)));
    for (method, path, _, _) in &admin_routes {
        let method: Method = method.parse().unwrap();
        let path = concrete(path);
        let anonymous = send(&router, method.clone(), &path, &[], None).await;
        assert_eq!(
            anonymous.status,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        for wrong in [
            "Bearer wrong-token",
            "Bearer ",
            "Basic dGVzdDp0ZXN0",
            ADMIN_TOKEN,
        ] {
            let reply = send(
                &router,
                method.clone(),
                &path,
                &[(header::AUTHORIZATION, wrong)],
                None,
            )
            .await;
            assert_eq!(
                reply.status,
                StatusCode::UNAUTHORIZED,
                "{method} {path} {wrong}"
            );
        }
    }

    // 没有配置管理口令：管理接口表现为不存在，带什么口令都一样。
    let router = build_router(offline_state(None));
    let bearer = format!("Bearer {ADMIN_TOKEN}");
    for (method, path, _, _) in &admin_routes {
        let reply = send(
            &router,
            method.parse().unwrap(),
            &concrete(path),
            &[(header::AUTHORIZATION, bearer.as_str())],
            None,
        )
        .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {path}");
    }
}

#[tokio::test]
async fn probe_page_is_static_and_locked_down() {
    let router = build_router(offline_state(None));
    let page = send(&router, Method::GET, "/probe?run=x&token=y", &[], None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.header(header::CONTENT_TYPE),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        page.header(header::REFERRER_POLICY),
        Some("no-referrer"),
        "检查页不能把来路带给源站"
    );
    let policy = page.header(header::CONTENT_SECURITY_POLICY).unwrap();
    for directive in [
        "default-src 'none'",
        "script-src 'self'",
        "media-src 'self' https:",
        "img-src 'self' https:",
        "frame-src https:",
        "frame-ancestors 'none'",
    ] {
        assert!(
            policy.contains(directive),
            "页面安全策略缺少 {directive}：{policy}"
        );
    }
    let html = String::from_utf8(page.body.to_vec()).unwrap();
    // 页面是固定的：查询串里的东西不会被写进页面。
    assert!(!html.contains("token=y"));
    assert!(html.contains("/probe/probe.js"));
    assert!(html.contains("name=\"referrer\" content=\"no-referrer\""));
    for (path, content_type) in [
        ("/probe/probe.js", "text/javascript; charset=utf-8"),
        ("/probe/probe.css", "text/css; charset=utf-8"),
    ] {
        let asset = send(&router, Method::GET, path, &[], None).await;
        assert_eq!(asset.status, StatusCode::OK, "{path}");
        assert_eq!(asset.header(header::CONTENT_TYPE), Some(content_type));
        assert!(!asset.body.is_empty());
    }
}

/// 读出 `src/` 下全部源码。
/// 前端页面：只发启动时读进内存的页面、脚本和样式；放在页面目录里的图片、视频一概不发。
#[tokio::test]
async fn web_app_serves_only_page_script_and_style() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    std::fs::write(
        dir.path().join("index.html"),
        "<!doctype html><title>Park</title><script type=\"module\" src=\"/assets/app-1a2b.js\"></script>",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("icon.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("manifest.webmanifest"),
        "{\"name\":\"Park\"}",
    )
    .unwrap();
    std::fs::write(assets.join("app-1a2b.js"), "console.log(1)").unwrap();
    std::fs::write(assets.join("app-1a2b.css"), "body{margin:0}").unwrap();
    // 混进页面目录的媒体文件：不装载，也就发不出去。
    std::fs::write(assets.join("clip.mp4"), mp4(4096)).unwrap();
    std::fs::write(assets.join("cover.png"), b"\x89PNG\r\n\x1a\n0000").unwrap();

    let state = offline_state(None);
    // 没有配置页面目录时，这几条路径都是 404。
    let bare = build_router(state.clone());
    assert_eq!(
        send(&bare, Method::GET, "/", &[], None).await.status,
        StatusCode::NOT_FOUND
    );

    let state = offline_state(None);
    state.set_web(WebApp::load(dir.path()).unwrap());
    let router = build_router(state);

    let page = send(&router, Method::GET, "/", &[], None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.header(header::CONTENT_TYPE),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(page.header(header::REFERRER_POLICY), Some("no-referrer"));
    assert_eq!(page.header(header::X_CONTENT_TYPE_OPTIONS), Some("nosniff"));
    let policy = page.header(header::CONTENT_SECURITY_POLICY).unwrap();
    for part in [
        "default-src 'none'",
        "script-src 'self';",
        "style-src 'self';",
        "frame-ancestors 'none'",
    ] {
        assert!(policy.contains(part), "{policy}");
    }
    assert!(
        !policy.contains("unsafe-inline") && !policy.contains("unsafe-eval"),
        "{policy}"
    );
    // 页面内容没变时只回 304。
    let etag = page.header(header::ETAG).unwrap().to_owned();
    let again = send(
        &router,
        Method::GET,
        "/",
        &[(header::IF_NONE_MATCH, &etag)],
        None,
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());

    let script = send(&router, Method::GET, "/assets/app-1a2b.js", &[], None).await;
    assert_eq!(script.status, StatusCode::OK);
    assert_eq!(
        script.header(header::CONTENT_TYPE),
        Some("text/javascript; charset=utf-8")
    );
    assert!(script
        .header(header::CACHE_CONTROL)
        .unwrap()
        .contains("immutable"));
    let style = send(&router, Method::GET, "/assets/app-1a2b.css", &[], None).await;
    assert_eq!(
        style.header(header::CONTENT_TYPE),
        Some("text/css; charset=utf-8")
    );
    assert_eq!(
        send(&router, Method::GET, "/icon.svg", &[], None)
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        send(&router, Method::GET, "/manifest.webmanifest", &[], None)
            .await
            .status,
        StatusCode::OK
    );

    for path in [
        "/assets/clip.mp4",
        "/assets/cover.png",
        "/assets/..%2Findex.html",
        "/assets/missing.js",
    ] {
        let reply = send(&router, Method::GET, path, &[], None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    // 分段请求不被理会：整份返回，不回 206。
    let ranged = send(
        &router,
        Method::GET,
        "/assets/app-1a2b.js",
        &[(header::RANGE, "bytes=0-3")],
        None,
    )
    .await;
    assert_ne!(ranged.status, StatusCode::PARTIAL_CONTENT);
}

fn sources() -> Vec<(String, String)> {
    fn walk(directory: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let name = path
                    .strip_prefix(env!("CARGO_MANIFEST_DIR"))
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
    out.sort();
    out
}

/// 只看正式代码：去掉文件末尾的单元测试模块。
fn production(text: &str) -> &str {
    text.split("\n#[cfg(test)]\nmod tests")
        .next()
        .unwrap_or(text)
}

#[test]
fn source_code_has_no_way_to_forward_content() {
    let files = sources();
    assert!(files.len() > 20);

    // 一、整个后台没有流式响应、长连接推送和对外的 HTTP 客户端。
    let forbidden = [
        "from_stream",
        "StreamBody",
        "BodyStream",
        "bytes_stream",
        "into_data_stream",
        "WebSocket",
        "Sse<",
        "reqwest",
        "hyper_util::client",
        "UdpSocket",
        "UnixStream",
        "copy_bidirectional",
        "tokio::io::copy",
        "ReaderStream",
    ];
    for (name, text) in &files {
        let text = production(text);
        for word in forbidden {
            assert!(
                !text.contains(word),
                "{name} 里出现了 {word}：后台不允许转发内容"
            );
        }
    }

    // 二、仓库的网络层（park_net）只在两个文件里用到：装载插件的那一个，和封面识别的模型客户端。
    //     后者只调用网络层的模型接口（model_reply）：把一张封面小图和固定的提问发给配置好的
    //     那一个地址，读回一小段文字。它碰不到会话、Cookie 和源站，接口层也不调用它。
    let users: BTreeSet<&str> = files
        .iter()
        .filter(|(_, text)| production(text).contains("park_net"))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        users,
        BTreeSet::from(["src/host/catalog.rs", "src/vision/client.rs"])
    );
    let client = &files
        .iter()
        .find(|(name, _)| name == "src/vision/client.rs")
        .unwrap()
        .1;
    for word in ["Sessions", "Request", ".execute", "Purpose", "open_media"] {
        assert!(!client.contains(word), "模型客户端里出现了 {word}");
    }
    assert_eq!(client.matches(".model_reply(").count(), 1);
    assert_eq!(park_backend::vision::MAX_REPLY_BYTES, 4096);

    // 三、后台唯一能“读一段源站内容”的口子是 fetch_text（读播放清单文本，上限 2 MiB），
    //     调用它的只有两处：探针取样，和给“只差播放清单”的源整理分片地址表。
    //     后者只把清单里的地址和时长整理成接口数据，不发清单本身；接口层一次也不调用。
    let callers: BTreeSet<&str> = files
        .iter()
        .filter(|(name, _)| !name.starts_with("src/host/"))
        .filter(|(_, text)| production(text).contains(".fetch_text("))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        callers,
        BTreeSet::from(["src/probe/mod.rs", "src/segments.rs"])
    );
    assert_eq!(park_backend::hls::MAX_PLAYLIST_BYTES, 2 * MIB);
    const { assert!(park_backend::segments::MAX_TABLE_BYTES < EgressClass::Json.max_bytes()) };
    // 地址表的模块里没有任何能把清单原文或分片交出去的东西。
    let table = production(
        &files
            .iter()
            .find(|(name, _)| name == "src/segments.rs")
            .unwrap()
            .1,
    );
    for word in [".fetch_image(", "EXTM3U", "Body::", "Bytes"] {
        assert!(!table.contains(word), "src/segments.rs 里出现了 {word}");
    }

    //     另一个口子是 fetch_image（取封面原图，上限 5 MiB），调用它的只有做封面小图这一处。
    //     取回来的东西必须解码成静态图片、重新压成小 JPEG 才会落盘；发出去的每张不超过 120 KiB。
    //     用到图片解码库的也只有这一个文件。
    let callers = |needle: &str| -> BTreeSet<&str> {
        files
            .iter()
            .filter(|(name, _)| !name.starts_with("src/host/"))
            .filter(|(_, text)| production(text).contains(needle))
            .map(|(name, _)| name.as_str())
            .collect()
    };
    assert_eq!(callers(".fetch_image("), BTreeSet::from(["src/thumbs.rs"]));
    assert_eq!(callers("image::"), BTreeSet::from(["src/thumbs.rs"]));
    assert_eq!(park_backend::thumbs::MAX_SOURCE_BYTES, 5 * MIB);
    assert_eq!(park_backend::thumbs::MAX_THUMB_BYTES, 120 * KIB);
    const { assert!(park_backend::thumbs::MAX_THUMB_BYTES < EgressClass::Thumbnail.max_bytes()) };
    const { assert!(park_backend::open::MAX_TEXT_BYTES < EgressClass::Json.max_bytes()) };

    // 四、接口层不直接碰插件运行时：它拿到的只有数据库里的地址和文字。
    for (name, text) in &files {
        if name.starts_with("src/http/") {
            let text = production(text);
            for word in [
                "host_call",
                ".invoke(",
                "SourceHost",
                "CatalogHost",
                "VisionModel",
                ".reply(",
            ] {
                assert!(!text.contains(word), "{name} 里出现了 {word}");
            }
        }
    }

    // 五、正式构建只用严格的地址规则；宽松规则和固定数据源只存在于 demo 特性里。
    let main = &files
        .iter()
        .find(|(name, _)| name == "src/main.rs")
        .unwrap()
        .1;
    assert!(main.contains("MediaUrlPolicy::strict()"));
    assert!(!main.contains("demo") && !main.contains("fixture"));

    // 六、正式构建里，后台自己发起连接的地方只有一处：健康检查子命令。它只在 main.rs 里，
    //     向本机发一条固定的 /readyz 请求，读回 12 个字节的状态行。
    //     另一处在演示用的固定数据源里：只在 demo 特性下编译，只连本机的模拟源站。
    let find = |wanted: &str| {
        &files
            .iter()
            .find(|(name, _)| name == wanted)
            .unwrap_or_else(|| panic!("找不到 {wanted}"))
            .1
    };
    let dialers: BTreeSet<&str> = files
        .iter()
        .filter(|(_, text)| production(text).contains("TcpStream"))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        dialers,
        BTreeSet::from(["src/host/fixture.rs", "src/main.rs"])
    );
    assert_eq!(main.matches("TcpStream::").count(), 1);
    assert!(main.contains("GET /readyz HTTP/1.1"));
    assert!(main.contains("let mut status_line = [0u8; 12];"));
    assert!(find("src/host/mod.rs").contains("#[cfg(feature = \"demo\")]\npub mod fixture;"));
    let fixture = find("src/host/fixture.rs");
    assert_eq!(fixture.matches("TcpStream::").count(), 1);
    assert!(fixture.contains("夹具只访问本机的模拟源站"));
}

#[test]
fn database_has_no_place_to_keep_media() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut checked = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        // 去掉注释再查：表结构里不能有二进制列和大对象。
        let schema: String = text
            .lines()
            .map(|line| line.split("--").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n")
            .to_ascii_lowercase();
        for word in ["bytea", "lo_import", "lo_create", "oid", "blob"] {
            let found = schema
                .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
                .any(|token| token == word);
            assert!(
                !found,
                "迁移脚本里出现了 {word}：数据库只存文字、地址和计数"
            );
        }
        checked += 1;
    }
    assert!(checked >= 1);
}
