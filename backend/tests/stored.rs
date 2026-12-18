//! 后台自己存、自己发的两样东西：小说正文和封面小图。
//! 其余内容仍然只给地址；这里同时验证这两样的边界没有被放宽。

mod common;

use std::io::Cursor;

use common::{failing_evidence, passing_evidence, TestApp};
use http::{header, Method, StatusCode};
use image::{ImageFormat, Rgb, RgbImage};
use park_backend::{jobs, state::Settings, thumbs};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

async fn item_id(app: &TestApp, source: &str, id: &str) -> i64 {
    sqlx::query_scalar("select id from items where source_key = $1 and source_item_id = $2")
        .bind(source)
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap_or_else(|_| panic!("目录里没有 {source}/{id}"))
}

fn titles(feed: &Value) -> Vec<&str> {
    feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap())
        .collect()
}

async fn admin_ok(app: &TestApp, path: &str, body: Option<Value>) -> Value {
    let reply = app.admin(Method::POST, path, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}: {:?}", reply.json());
    reply.json()
}

/// 抓取、检查、准入。`evidence` 决定每个样本交回什么结果。
async fn admit(app: &TestApp, source: &str, class: &str, evidence: impl Fn(&Value) -> Value) {
    admin_ok(app, &format!("/api/v1/admin/sources/{source}/crawl"), None).await;
    let created = admin_ok(
        app,
        &format!("/api/v1/admin/sources/{source}/probe-runs"),
        Some(json!({"items": 5})),
    )
    .await;
    let (run, token) = (
        created["id"].as_str().unwrap(),
        created["token"].as_str().unwrap(),
    );
    let listed = app
        .get(&format!("/api/v1/probe/runs/{run}?token={token}"))
        .await
        .json();
    let results: Vec<Value> = listed["samples"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|sample| sample["kind"] != "page")
        .map(|sample| json!({"sample_id": sample["id"], "evidence": evidence(sample)}))
        .collect();
    if !results.is_empty() {
        let submitted = app
            .post(
                &format!("/api/v1/probe/runs/{run}/results?token={token}"),
                Some(json!({
                    "session": format!("device-{class}-1"),
                    "client_class": class,
                    "results": results,
                })),
            )
            .await;
        assert_eq!(submitted.status, StatusCode::OK, "{:?}", submitted.json());
    }
    admin_ok(
        app,
        &format!("/api/v1/admin/probe-runs/{run}/evaluate"),
        None,
    )
    .await;
    admin_ok(
        app,
        &format!("/api/v1/admin/sources/{source}/status"),
        Some(json!({"status": "admitted"})),
    )
    .await;
}

fn novels() -> Value {
    json!({
        "sources": [
            {
                "key": "demo-novel",
                "name": "演示书屋",
                "type": "novel",
                "category": "novel",
                "feeds": ["latest"],
                "items": [
                    {"id": "n1", "title": "演示长篇", "cover": "", "tags": ["演示"]},
                    {"id": "n2", "title": "演示短篇", "cover": "https://img.example.com/c/n2.jpg"},
                    {"id": "n3", "title": "不该显示的一篇", "cover": ""}
                ],
                "details": {
                    "n1": {"id": "n1", "title": "演示长篇", "url": "https://www.example.com/book/n1",
                           "description": "演示简介",
                           "chapters": [{"id": "c1", "title": "第一章"}, {"id": "c2", "title": "第二章"}]},
                    "n2": {"id": "n2", "title": "演示短篇", "url": "https://www.example.com/book/n2",
                           "singleChapterId": "_"}
                },
                "textChapters": {
                    "n1:c1": {"title": "第一章", "paragraphs": ["  第一段。", "", "第二段。\n第三段。"]},
                    "n1:c2": {"title": "第二章", "paragraphs": ["第二章的正文。"]},
                    "n2": {"title": "", "paragraphs": ["短篇只有一段。"]},
                    "n3": {"title": "演示", "paragraphs": ["这一段里有 偷拍 两个字。"]}
                }
            },
            {
                "key": "demo-plain-novel",
                "name": "演示纯文字书屋",
                "type": "novel",
                "category": "novel",
                "feeds": ["latest"],
                "items": [{"id": "p1", "title": "没有封面的一篇", "cover": ""}],
                "details": {"p1": {"id": "p1", "title": "没有封面的一篇", "url": "https://www.example.com/book/p1",
                                   "singleChapterId": "_"}},
                "textChapters": {"p1": {"title": "", "paragraphs": ["只有文字。"]}}
            },
            {
                "key": "demo-empty-novel",
                "name": "演示空书屋",
                "type": "novel",
                "category": "novel",
                "feeds": ["latest"],
                "items": [{"id": "x1", "title": "给不出正文的一篇", "cover": ""}],
                "textChapters": {"x1": {"title": "空", "paragraphs": []}}
            }
        ]
    })
}

#[tokio::test]
async fn novels_are_admitted_read_and_cached_through_the_backend() {
    let Some(app) = TestApp::start(novels(), Settings::default()).await else {
        return;
    };
    // 准入前什么都看不到。
    admin_ok(&app, "/api/v1/admin/sources/demo-novel/crawl", None).await;
    let n1 = item_id(&app, "demo-novel", "n1").await;
    assert_eq!(
        app.get(&format!("/api/v1/items/{n1}/text?client=ios"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // 只在安卓上测了封面；正文由后台发，三类浏览器都能看。
    admit(&app, "demo-novel", "android", passing_evidence).await;
    let capabilities = app
        .admin(Method::GET, "/api/v1/admin/sources/demo-novel", None)
        .await
        .json()["capabilities"]
        .clone();
    let rows = capabilities.as_array().unwrap();
    for class in ["ios", "android", "desktop"] {
        let text = rows
            .iter()
            .find(|row| row["part"] == "text" && row["client_class"] == class)
            .unwrap_or_else(|| panic!("没有 text/{class}：{capabilities}"));
        assert_eq!(
            (&text["way"], &text["confidence"]),
            (&json!("direct"), &json!("verified"))
        );
        assert_eq!(text["evidence"]["served_by"], "backend");
    }

    for class in ["ios", "android", "desktop"] {
        let feed = app
            .get(&format!("/api/v1/feed?client={class}&category=novel"))
            .await
            .json();
        let mut seen = titles(&feed);
        seen.sort_unstable();
        assert_eq!(seen, ["不该显示的一篇", "演示短篇", "演示长篇"], "{class}");
        for item in feed["items"].as_array().unwrap() {
            assert_eq!(
                (&item["kind"], &item["way"]),
                (&json!("novel"), &json!("direct"))
            );
            assert_eq!(item["play"], Value::Null);
            // 封面只有测过能直连的那一类浏览器拿得到地址；其余显示文字封面。
            let direct = class == "android" && item["title"] == "演示短篇";
            assert_eq!(
                item["cover"]["url"],
                if direct {
                    "https://img.example.com/c/n2.jpg"
                } else {
                    ""
                },
                "{class} {}",
                item["title"]
            );
        }
    }

    let opened = app
        .get(&format!("/api/v1/items/{n1}/open?client=ios"))
        .await
        .json();
    assert_eq!(
        opened["watch"],
        json!({"way": "direct", "text_url": format!("/api/v1/items/{n1}/text")})
    );
    assert_eq!(opened["episodes"].as_array().unwrap().len(), 2);
    assert_eq!(opened["source_url"], "https://www.example.com/book/n1");

    let before = app.host.calls("textChapter");
    let first = app
        .get(&format!("/api/v1/items/{n1}/text?client=ios"))
        .await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(first.header(header::CONTENT_TYPE), Some("application/json"));
    assert_eq!(
        first.json(),
        json!({"chapter": "c1", "title": "第一章", "truncated": false,
               "paragraphs": ["第一段。", "第二段。", "第三段。"]})
    );
    let second = app
        .get(&format!(
            "/api/v1/items/{n1}/text?client=desktop&chapter=c2"
        ))
        .await
        .json();
    assert_eq!(second["paragraphs"], json!(["第二章的正文。"]));
    // 再读一遍不再问源站：正文存下来大家共用。
    for _ in 0..3 {
        app.get(&format!("/api/v1/items/{n1}/text?client=android"))
            .await;
        app.get(&format!("/api/v1/items/{n1}/text?client=ios&chapter=c2"))
            .await;
    }
    assert_eq!(app.host.calls("textChapter") - before, 2);

    let n2 = item_id(&app, "demo-novel", "n2").await;
    let single = app
        .get(&format!("/api/v1/items/{n2}/text?client=ios"))
        .await
        .json();
    assert_eq!(
        (&single["chapter"], &single["paragraphs"]),
        (&json!("_"), &json!(["短篇只有一段。"]))
    );

    // 正文里有不允许的内容：不显示，也不存。
    let n3 = item_id(&app, "demo-novel", "n3").await;
    assert_eq!(
        app.get(&format!("/api/v1/items/{n3}/text?client=ios"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let stored: i64 = sqlx::query_scalar("select count(*) from text_chapters where item_id = $1")
        .bind(n3)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(stored, 0);

    // 没有的章节、太长的章节号。
    assert_eq!(
        app.get(&format!("/api/v1/items/{n1}/text?client=ios&chapter=nope"))
            .await
            .status,
        StatusCode::BAD_GATEWAY
    );
    let long = "c".repeat(300);
    assert_eq!(
        app.get(&format!(
            "/api/v1/items/{n1}/text?client=ios&chapter={long}"
        ))
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // 小说没有播放入口，也没有图片清单。
    for path in [
        format!("/media/play/{n1}?client=ios"),
        format!("/api/v1/items/{n1}/pages?client=ios"),
    ] {
        assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND, "{path}");
    }

    // 过期的正文会被清掉。
    sqlx::query("update text_chapters set expires_at = now() - interval '1 minute'")
        .execute(&app.state.db)
        .await
        .unwrap();
    jobs::purge_round(&app.state).await;
    let left: i64 = sqlx::query_scalar("select count(*) from text_chapters")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// 一个封面都没有的小说源：没有要浏览器测的东西，后台确认取得到正文就能准入。
#[tokio::test]
async fn a_novel_source_without_covers_needs_no_browser() {
    let Some(app) = TestApp::start(novels(), Settings::default()).await else {
        return;
    };
    let work = async {
        admit(&app, "demo-plain-novel", "desktop", passing_evidence).await;
        let feed = app
            .get("/api/v1/feed?client=ios&category=novel")
            .await
            .json();
        assert_eq!(titles(&feed), ["没有封面的一篇"]);
        let p1 = item_id(&app, "demo-plain-novel", "p1").await;
        let text = app
            .get(&format!("/api/v1/items/{p1}/text?client=ios"))
            .await
            .json();
        assert_eq!(text["paragraphs"], json!(["只有文字。"]));
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), work)
        .await
        .expect("不该卡住");
}

#[tokio::test]
async fn a_novel_source_that_gives_no_text_cannot_start_a_check() {
    let Some(app) = TestApp::start(novels(), Settings::default()).await else {
        return;
    };
    admin_ok(&app, "/api/v1/admin/sources/demo-empty-novel/crawl", None).await;
    let created = app
        .admin(
            Method::POST,
            "/api/v1/admin/sources/demo-empty-novel/probe-runs",
            Some(json!({"items": 3})),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::BAD_GATEWAY,
        "{:?}",
        created.json()
    );
    assert_eq!(created.error_code(), "no_samples");
    let admitted = app
        .admin(
            Method::POST,
            "/api/v1/admin/sources/demo-empty-novel/status",
            Some(json!({"status": "admitted"})),
        )
        .await;
    assert_ne!(admitted.status, StatusCode::OK);
}

fn hex_png(width: u32, height: u32) -> String {
    let image = RgbImage::from_fn(width, height, |x, y| {
        Rgb([
            (x * 3 % 256) as u8,
            (y * 5 % 256) as u8,
            ((x ^ y) % 256) as u8,
        ])
    });
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    hex::encode(out.into_inner())
}

fn covers() -> Value {
    let mut mp4 = vec![0u8, 0, 0, 0x20];
    mp4.extend_from_slice(b"ftypisom\0\0\x02\0isomiso2avc1mp41");
    mp4.resize(2048, 0);
    let video =
        |id: &str| json!([{"quality": 720, "url": format!("https://cdn.example.com/v/{id}.mp4")}]);
    json!({
        "sources": [
            {
                "key": "demo-guarded",
                "name": "演示防盗链站",
                "type": "video",
                "category": "adult",
                "feeds": ["latest"],
                "imageHeaderValues": {"Referer": "https://www.example.com/"},
                "items": [
                    {"id": "g1", "title": "封面要来路的演示", "cover": "https://img.example.com/c/g1.png"},
                    {"id": "g2", "title": "封面其实是视频", "cover": "https://img.example.com/c/g2.png"},
                    {"id": "g3", "title": "封面已经没了", "cover": "https://img.example.com/c/g3.png"},
                    {"id": "g4", "title": "封面在内网", "cover": "http://10.0.0.5/c/g4.png"}
                ],
                "videos": {"g1": video("g1"), "g2": video("g2"), "g3": video("g3"), "g4": video("g4")}
            },
            {
                "key": "demo-open",
                "name": "演示开放站",
                "type": "video",
                "category": "adult",
                "feeds": ["latest"],
                "items": [
                    {"id": "o1", "title": "封面能直连的演示", "cover": "https://img.example.net/c/o1.png"}
                ],
                "videos": {"o1": [{"quality": 720, "url": "https://cdn.example.net/v/o1.mp4"}]}
            }
        ],
        "images": {
            "https://img.example.com/c/g1.png": {"status": 200, "contentType": "image/png", "hex": hex_png(1200, 1800)},
            "https://img.example.com/c/g2.png": {"status": 200, "contentType": "image/png", "hex": hex::encode(mp4)},
            "https://img.example.com/c/g3.png": {"status": 404, "contentType": "text/html", "hex": hex::encode("<html>没有</html>")},
            "https://img.example.net/c/o1.png": {"status": 200, "contentType": "image/png", "hex": hex_png(640, 360)}
        }
    })
}

/// 封面被源站拒绝、正片能直连。
fn cover_refused(sample: &Value) -> Value {
    if sample["kind"] == "cover" {
        failing_evidence(sample)
    } else {
        passing_evidence(sample)
    }
}

#[tokio::test]
async fn covers_a_browser_cannot_fetch_are_served_as_small_thumbnails() {
    let directory = tempfile::tempdir().unwrap();
    let settings = Settings {
        thumbs_dir: Some(directory.path().to_owned()),
        ..Settings::default()
    };
    let Some(app) = TestApp::start(covers(), settings).await else {
        return;
    };
    admit(&app, "demo-guarded", "desktop", cover_refused).await;
    admit(&app, "demo-open", "desktop", passing_evidence).await;

    // 没有小图之前，封面取不到的作品不给封面地址（正片能直接播，所以仍然展示，
    // 由浏览器自己取开头几秒当封面）。
    let feed = app.get("/api/v1/feed?client=desktop").await.json();
    assert_eq!(feed["items"].as_array().unwrap().len(), 5);
    let g1 = item_id(&app, "demo-guarded", "g1").await;
    assert_eq!(
        app.get(&format!("/thumb/{g1}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get(&format!("/api/v1/items/{g1}?client=desktop"))
            .await
            .json()["cover"]["url"],
        ""
    );

    let round = admin_ok(
        &app,
        "/api/v1/admin/sources/demo-guarded/thumbnails",
        Some(json!({"limit": 10})),
    )
    .await;
    // g1 做成；g2 是视频、g3 是 404，都不成；g4 的内网地址在抓取时就被丢掉了，根本不会去取。
    assert_eq!(round, json!({"made": 1, "failed": 2, "disk_full": false}));
    assert_eq!(app.host.calls("fetch_image"), 3);

    let feed = app.get("/api/v1/feed?client=desktop").await.json();
    assert_eq!(feed["items"].as_array().unwrap().len(), 5);
    let cover_of = |title: &str| {
        feed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["title"] == title)
            .unwrap()["cover"]["url"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // 能直连的封面仍然给源站地址，不经过后台。
    assert_eq!(
        cover_of("封面能直连的演示"),
        "https://img.example.net/c/o1.png"
    );
    // 小图没做成的，封面地址还是空的。
    for title in ["封面在内网", "封面已经没了", "封面其实是视频"] {
        assert_eq!(cover_of(title), "", "{title}");
    }
    let thumb_url = cover_of("封面要来路的演示");
    assert!(
        thumb_url.starts_with(&format!("/thumb/{g1}?v=")),
        "{thumb_url}"
    );

    let thumb = app.get(&thumb_url).await;
    assert_eq!(thumb.status, StatusCode::OK);
    assert_eq!(thumb.header(header::CONTENT_TYPE), Some("image/jpeg"));
    assert!(thumb
        .header(header::CACHE_CONTROL)
        .unwrap()
        .contains("immutable"));
    assert!(
        thumb.body.len() <= thumbs::MAX_THUMB_BYTES,
        "{} 字节",
        thumb.body.len()
    );
    let picture = image::load_from_memory(&thumb.body).unwrap();
    assert_eq!((picture.width(), picture.height()), (360, 540));
    // 不支持分段请求，也没有别的作品的图。
    let ranged = common::send(
        &app.router,
        Method::GET,
        &thumb_url,
        &[(header::RANGE, "bytes=0-99")],
        None,
    )
    .await;
    assert_ne!(ranged.status, StatusCode::PARTIAL_CONTENT);
    for id in ["g2", "g3", "g4"] {
        let id = item_id(&app, "demo-guarded", id).await;
        assert_eq!(
            app.get(&format!("/thumb/{id}")).await.status,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(app.get("/thumb/abc").await.status, StatusCode::NOT_FOUND);

    // 数据库里只有状态和大小；失败的七天内不重试，能直连的源不做小图。
    let again = thumbs::round(&app.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((again.made, again.failed), (0, 0));
    let states: Vec<(String, String, i32)> = sqlx::query_as(
        "select source_item_id, thumb_state, thumb_bytes from items order by source_item_id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    let states: Vec<(&str, &str, bool)> = states
        .iter()
        .map(|(id, state, bytes)| (id.as_str(), state.as_str(), *bytes > 0))
        .collect();
    assert_eq!(
        states,
        [
            ("g1", "ready", true),
            ("g2", "failed", false),
            ("g3", "failed", false),
            ("g4", "", false),
            ("o1", "", false),
        ]
    );

    // 封面换了地址，旧小图作废，封面地址先空着，等新的做好。
    sqlx::query(
        "update items set cover_url = 'https://img.example.com/c/g1-old.png' where id = $1",
    )
    .bind(g1)
    .execute(&app.state.db)
    .await
    .unwrap();
    admin_ok(&app, "/api/v1/admin/sources/demo-guarded/crawl", None).await;
    let cover_now = || async {
        app.get(&format!("/api/v1/items/{g1}?client=desktop"))
            .await
            .json()["cover"]["url"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(cover_now().await, "");
    admin_ok(&app, "/api/v1/admin/sources/demo-guarded/thumbnails", None).await;
    assert!(cover_now().await.starts_with(&format!("/thumb/{g1}?v=")));

    // 源被停用后，小图文件跟着清掉。
    admin_ok(
        &app,
        "/api/v1/admin/sources/demo-guarded/status",
        Some(json!({"status": "suspended", "reason": "集成测试"})),
    )
    .await;
    jobs::purge_round(&app.state).await;
    assert_eq!(app.get(&thumb_url).await.status, StatusCode::NOT_FOUND);
    assert!(!thumbs::path(directory.path(), g1).exists());
}

#[tokio::test]
async fn thumbnails_can_cover_everything_and_respect_the_disk_limit() {
    let directory = tempfile::tempdir().unwrap();
    let settings = Settings {
        thumbs_dir: Some(directory.path().to_owned()),
        thumbs_all: true,
        ..Settings::default()
    };
    let Some(app) = TestApp::start(covers(), settings).await else {
        return;
    };
    admit(&app, "demo-open", "desktop", passing_evidence).await;
    let o1 = item_id(&app, "demo-open", "o1").await;
    // 还没做小图时照常给源站地址。
    let before = app.get("/api/v1/feed?client=desktop").await.json();
    assert_eq!(
        before["items"][0]["cover"]["url"],
        "https://img.example.net/c/o1.png"
    );
    jobs::thumb_round(&app.state, 50, &CancellationToken::new()).await;
    let after = app.get("/api/v1/feed?client=desktop").await.json();
    let url = after["items"][0]["cover"]["url"].as_str().unwrap();
    assert!(url.starts_with(&format!("/thumb/{o1}?v=")), "{url}");
    let picture = image::load_from_memory(&app.get(url).await.body).unwrap();
    assert_eq!((picture.width(), picture.height()), (360, 203));

    // 没有配置目录：不做，也不报错；管理接口明确说没打开。
    let Some(off) = TestApp::start(covers(), Settings::default()).await else {
        return;
    };
    admit(&off, "demo-guarded", "desktop", cover_refused).await;
    jobs::thumb_round(&off.state, 50, &CancellationToken::new()).await;
    assert_eq!(off.host.calls("fetch_image"), 0);
    let refused = off
        .admin(
            Method::POST,
            "/api/v1/admin/sources/demo-guarded/thumbnails",
            None,
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (StatusCode::CONFLICT, "thumbnails_disabled")
    );

    // 磁盘用量到了上限就停。
    let full_dir = tempfile::tempdir().unwrap();
    let Some(full) = TestApp::start(
        covers(),
        Settings {
            thumbs_dir: Some(full_dir.path().to_owned()),
            thumbs_all: true,
            thumbs_max_bytes: 1,
            ..Settings::default()
        },
    )
    .await
    else {
        return;
    };
    admit(&full, "demo-open", "desktop", passing_evidence).await;
    admit(&full, "demo-guarded", "desktop", cover_refused).await;
    let round = thumbs::round(&full.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((round.made, round.disk_full), (1, true));
}
