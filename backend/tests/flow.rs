//! 从“新源默认不可见”到“准入后可以播放”的整套流程，连着真实的 PostgreSQL。
//!
//! 需要 `PARK_BACKEND_TEST_DATABASE_URL`；没有设置时这些测试跳过。

mod common;

use std::time::Duration;

use common::{failing_evidence, fixture, passing_evidence, TestApp, DESKTOP_UA, IPHONE_UA};
use http::{header, Method, StatusCode};
use park_backend::{jobs, state::Settings, store};
use serde_json::{json, Value};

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

async fn crawl(app: &TestApp, source: &str) -> Value {
    let reply = app
        .admin(
            Method::POST,
            &format!("/api/v1/admin/sources/{source}/crawl"),
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    reply.json()
}

/// 发起一次检查，返回（编号，口令，样本清单）。
async fn start_run(app: &TestApp, source: &str) -> (String, String, Vec<Value>) {
    let created = app
        .admin(
            Method::POST,
            &format!("/api/v1/admin/sources/{source}/probe-runs"),
            Some(json!({"items": 5, "note": "集成测试"})),
        )
        .await;
    assert_eq!(created.status, StatusCode::OK, "{:?}", created.json());
    let created = created.json();
    let run = created["id"].as_str().unwrap().to_owned();
    let token = created["token"].as_str().unwrap().to_owned();
    let listed = app
        .get(&format!("/api/v1/probe/runs/{run}?token={token}"))
        .await;
    assert_eq!(listed.status, StatusCode::OK);
    let samples = listed.json()["samples"].as_array().unwrap().clone();
    (run, token, samples)
}

async fn submit(
    app: &TestApp,
    run: &str,
    token: &str,
    client_class: &str,
    session: &str,
    results: Vec<Value>,
) -> Value {
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            Some(json!({"session": session, "client_class": client_class, "results": results})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    reply.json()
}

fn evidence_for(samples: &[Value], evidence: impl Fn(&Value) -> Value) -> Vec<Value> {
    samples
        .iter()
        .filter(|sample| sample["kind"] != "page")
        .map(|sample| json!({"sample_id": sample["id"], "evidence": evidence(sample)}))
        .collect()
}

async fn evaluate(app: &TestApp, run: &str) -> common::Reply {
    app.admin(
        Method::POST,
        &format!("/api/v1/admin/probe-runs/{run}/evaluate"),
        None,
    )
    .await
}

async fn set_status(app: &TestApp, source: &str, status: &str) -> common::Reply {
    app.admin(
        Method::POST,
        &format!("/api/v1/admin/sources/{source}/status"),
        Some(json!({"status": status, "reason": "集成测试"})),
    )
    .await
}

/// 这个源现在生效的能力表。
async fn stored_capabilities(app: &TestApp, source: &str) -> Value {
    app.admin(
        Method::GET,
        &format!("/api/v1/admin/sources/{source}"),
        None,
    )
    .await
    .json()["capabilities"]
        .clone()
}

fn capability<'a>(rows: &'a Value, part: &str, client_class: &str) -> &'a Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row["part"] == part && row["client_class"] == client_class)
        .unwrap_or_else(|| panic!("能力表里没有 {part}/{client_class}：{rows}"))
}

#[tokio::test]
async fn new_sources_are_closed_by_default() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    let listed = app
        .admin(Method::GET, "/api/v1/admin/sources", None)
        .await
        .json();
    let sources = listed["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 5);
    let by_key = |key: &str| sources.iter().find(|source| source["key"] == key).unwrap();
    for source in sources {
        assert_eq!(source["status"], "pending", "{}", source["key"]);
        assert_eq!(source["crawl_enabled"], false);
        assert_eq!(source["capabilities"], json!([]));
    }
    assert_eq!(by_key("demo-video")["eligibility"], "ok");
    assert_eq!(by_key("demo-members")["eligibility"], "account_required");
    assert_eq!(by_key("demo-gossip")["eligibility"], "article_required");

    // 抓取只收文字和封面地址；命中内容底线的条目不入库。
    let outcome = crawl(&app, "demo-video").await;
    assert_eq!(outcome["seen"], 6);
    assert_eq!(outcome["added"], 5);
    assert_eq!(outcome["filtered"], 1);
    let filtered: i64 = sqlx::query_scalar("select count(*) from items where title like '%换脸%'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(filtered, 0);
    // 过不了地址规则的封面不记录。
    let cover: String =
        sqlx::query_scalar("select cover_url from items where source_item_id = 'v5'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(cover, "");

    // 不在收录范围内的源不能抓取、不能检查、不能打开定时抓取。
    for source in ["demo-gossip", "demo-members"] {
        let path = format!("/api/v1/admin/sources/{source}");
        let reply = app
            .admin(Method::POST, &format!("{path}/crawl"), None)
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (StatusCode::CONFLICT, "not_eligible")
        );
        let reply = app
            .admin(Method::POST, &format!("{path}/probe-runs"), None)
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (StatusCode::CONFLICT, "not_eligible")
        );
        let reply = app
            .admin(Method::PATCH, &path, Some(json!({"crawl_enabled": true})))
            .await;
        assert_eq!(reply.status, StatusCode::CONFLICT);
    }
    let reply = app
        .admin(
            Method::POST,
            "/api/v1/admin/sources/no-such-source/crawl",
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);

    // 没过检查的源：列表里没有，作品打不开，播放入口不给地址，也不会去问源站。
    for client in ["desktop", "android", "ios"] {
        let feed = app.get(&format!("/api/v1/feed?client={client}")).await;
        assert_eq!(feed.status, StatusCode::OK);
        assert_eq!(feed.json()["items"], json!([]));
    }
    let id = item_id(&app, "demo-video", "v1").await;
    assert_eq!(
        app.get(&format!("/api/v1/items/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get(&format!("/media/play/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post(&format!("/media/check/{id}"), None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(app.host.calls("videos"), 0);

    // 没有检查结论就不能准入。
    let reply = set_status(&app, "demo-video", "admitted").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (StatusCode::CONFLICT, "not_evaluated")
    );
    // 没抓到作品就不能发起检查。
    let reply = app
        .admin(
            Method::POST,
            "/api/v1/admin/sources/demo-comic/probe-runs",
            None,
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (StatusCode::CONFLICT, "no_items")
    );
}

#[tokio::test]
async fn admission_opens_exactly_what_was_verified() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    crawl(&app, "demo-video").await;
    let (run, token, samples) = start_run(&app, "demo-video").await;
    let videos_calls_after_sampling = app.host.calls("videos");

    // 样本：有封面的作品各一张封面；每个作品的正片地址；有作品页的记下作品页。
    let count = |kind: &str| {
        samples
            .iter()
            .filter(|sample| sample["kind"] == kind)
            .count()
    };
    assert_eq!(count("cover"), 3, "{samples:?}");
    assert_eq!(count("page"), 2);
    assert_eq!(count("video"), 4);
    assert_eq!(count("embed"), 0);
    let hls = samples
        .iter()
        .find(|sample| sample["format"] == "hls")
        .unwrap();
    assert_eq!(hls["url"], "https://hls.example.com/v2/master.m3u8");
    // 后台读了一次播放清单（只读清单文本），记下第一个分片和密钥的地址，供设备去试能否直连。
    let peeked = &hls["detail"]["hls"];
    assert_eq!(
        peeked["variant_url"],
        "https://hls.example.com/v2/720/index.m3u8"
    );
    assert_eq!(
        peeked["segment_url"],
        "https://hls.example.com/v2/720/seg-000.ts"
    );
    assert_eq!(peeked["key_url"], "https://keys.example.com/v2/key.bin");
    assert_eq!(peeked["init_url"], Value::Null);
    assert_eq!(hls["detail"]["declared_headers"], json!(["Referer"]));
    let file = samples
        .iter()
        .find(|sample| sample["url"] == "https://cdn.example.com/v/v1-720.mp4")
        .expect("首选线路应当成为样本");
    assert!(file["entry_path"]
        .as_str()
        .unwrap()
        .starts_with("/probe/r/"));
    // 指向内网的线路不会成为样本。
    assert!(!samples
        .iter()
        .any(|sample| sample["url"].as_str().unwrap().contains("192.168")));
    let cover = samples
        .iter()
        .find(|sample| sample["kind"] == "cover")
        .unwrap();
    assert_eq!(cover["entry_path"], Value::Null);

    // 口令不对或没带口令：这次检查等于不存在。
    for path in [
        format!("/api/v1/probe/runs/{run}"),
        format!("/api/v1/probe/runs/{run}?token=wrong"),
        format!("/probe/r/{run}/{}", file["id"]),
        format!("/probe/r/{run}/{}?token=wrong", file["id"]),
    ] {
        assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token=wrong"),
            Some(json!({"session": "device-desktop-1", "client_class": "desktop", "results": []})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);

    // 检查用的跳转入口：只回一条跳转，没有正文。封面样本不走这里。
    let entry = app
        .get(&format!("/probe/r/{run}/{}?token={token}", file["id"]))
        .await;
    assert_eq!(entry.status, StatusCode::FOUND);
    assert_eq!(
        entry.header(header::LOCATION),
        Some("https://cdn.example.com/v/v1-720.mp4")
    );
    assert!(entry.body.is_empty());
    let entry = app
        .get(&format!("/probe/r/{run}/{}?token={token}", cover["id"]))
        .await;
    assert_eq!(entry.status, StatusCode::NOT_FOUND);

    // 桌面浏览器真机交回结果：全部实际播放成功。
    let outcomes = submit(
        &app,
        &run,
        &token,
        "desktop",
        "device-desktop-1",
        evidence_for(&samples, passing_evidence),
    )
    .await;
    assert!(outcomes["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|outcome| outcome["outcome"] == "played"));
    // 不属于这次检查的样本、格式不对的设备编号都不收。
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            Some(
                json!({"session": "device-desktop-1", "client_class": "desktop",
                        "results": [{"sample_id": 999_999, "evidence": {}}]}),
            ),
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            Some(json!({"session": "x", "client_class": "desktop",
                        "results": [{"sample_id": file["id"], "evidence": {}}]})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            Some(json!({"session": "device-desktop-1", "client_class": "smart-tv", "results": []})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);

    // 写能力表之前，管理端可以先看会得出什么结论。
    let preview = app
        .admin(
            Method::GET,
            &format!("/api/v1/admin/probe-runs/{run}"),
            None,
        )
        .await
        .json();
    assert_eq!(
        capability(&preview["preview"], "video", "desktop")["way"],
        "direct"
    );
    assert_eq!(
        preview["run"]["token_sha256"],
        Value::Null,
        "口令的摘要不外传"
    );

    let evaluated = evaluate(&app, &run).await;
    assert_eq!(evaluated.status, StatusCode::OK, "{:?}", evaluated.json());
    let rows = &evaluated.json()["capabilities"];
    assert_eq!(
        rows.as_array().unwrap().len(),
        2,
        "只为交回过结果的浏览器类别生成记录"
    );
    assert_eq!(capability(rows, "cover", "desktop")["way"], "direct");
    assert_eq!(
        capability(rows, "video", "desktop")["confidence"],
        "verified"
    );

    // 写了能力表不等于准入：列表仍然是空的。
    assert_eq!(
        app.get("/api/v1/feed?client=desktop").await.json()["items"],
        json!([])
    );
    let admitted = set_status(&app, "demo-video", "admitted").await;
    assert_eq!(admitted.status, StatusCode::OK, "{:?}", admitted.json());
    assert_eq!(admitted.json()["status"], "admitted");

    // 桌面浏览器：看得到能直接播的作品，带跳转入口。没有封面的两条也在（封面由浏览器取开头几秒）。
    let feed = app.get("/api/v1/feed?client=desktop").await.json();
    let mut seen = titles(&feed);
    seen.sort_unstable();
    assert_eq!(
        seen,
        [
            "内网封面的演示",
            "没有封面的演示",
            "演示视频一",
            "演示视频二",
            "演示视频六"
        ]
    );
    let v1 = item_id(&app, "demo-video", "v1").await;
    let tile = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == v1)
        .unwrap();
    assert_eq!(tile["way"], "direct");
    assert_eq!(tile["kind"], "video");
    assert_eq!(tile["category"], "adult");
    assert_eq!(tile["cover"]["url"], "https://img.example.com/c/v1.jpg");
    assert_eq!(tile["duration_seconds"], 754);
    assert_eq!(tile["tags"], json!(["演示", "高清"]));
    assert_eq!(tile["play"]["url"], format!("/media/play/{v1}"));
    assert_eq!(feed["client"], "desktop");
    // 没带 client 参数时按 User-Agent 判断。
    let by_agent = app.get_as("/api/v1/feed", DESKTOP_UA).await.json();
    assert_eq!(by_agent["items"].as_array().unwrap().len(), 5);

    // 没测过的浏览器类别：一律看不到，也播不了。
    assert_eq!(
        app.get("/api/v1/feed?client=android").await.json()["items"],
        json!([])
    );
    assert_eq!(
        app.get_as("/api/v1/feed", IPHONE_UA).await.json()["items"],
        json!([])
    );
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=ios"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get_as(&format!("/media/play/{v1}"), IPHONE_UA)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get(&format!("/api/v1/items/{v1}?client=android"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get("/api/v1/feed?client=smart-tv").await.status,
        StatusCode::BAD_REQUEST
    );

    // 播放入口：一条跳转，正文是空的，地址是插件给的首选线路。
    let play = app.get(&format!("/media/play/{v1}?client=desktop")).await;
    assert_eq!(play.status, StatusCode::FOUND);
    assert_eq!(
        play.header(header::LOCATION),
        Some("https://cdn.example.com/v/v1-720.mp4")
    );
    assert!(play.body.is_empty());
    assert_eq!(play.header(header::CONTENT_TYPE), None);
    assert_eq!(play.header(header::CONTENT_LENGTH), Some("0"));
    assert_eq!(play.header(header::REFERRER_POLICY), Some("no-referrer"));
    assert_eq!(play.header(header::CACHE_CONTROL), Some("no-store"));
    assert_eq!(play.header(header::ACCEPT_RANGES), Some("none"));
    let high = app
        .get(&format!("/media/play/{v1}?client=desktop&q=1080"))
        .await;
    assert_eq!(
        high.header(header::LOCATION),
        Some("https://cdn.example.com/v/v1-1080.mp4")
    );
    let low = app
        .get(&format!("/media/play/{v1}?client=desktop&q=100"))
        .await;
    assert_eq!(
        low.header(header::LOCATION),
        Some("https://cdn.example.com/v/v1-720.mp4")
    );
    // 带 Range 的请求也只得到同样的跳转，不会有分段响应。
    let ranged = common::send(
        &app.router,
        Method::GET,
        &format!("/media/play/{v1}?client=desktop"),
        &[(header::RANGE, "bytes=0-1048575")],
        None,
    )
    .await;
    assert_eq!(ranged.status, StatusCode::FOUND);
    assert!(ranged.body.is_empty());
    assert_eq!(ranged.header(header::CONTENT_RANGE), None);
    // 四次播放只问了源站一次：地址存在所有人共用的缓存里。
    assert_eq!(app.host.calls("videos"), videos_calls_after_sampling + 1);

    // HLS：跳转到源站的清单地址，清单和分片都由浏览器自己取。
    let v2 = item_id(&app, "demo-video", "v2").await;
    let play = app.get(&format!("/media/play/{v2}?client=desktop")).await;
    assert_eq!(play.status, StatusCode::FOUND);
    assert_eq!(
        play.header(header::LOCATION),
        Some("https://hls.example.com/v2/master.m3u8")
    );
    assert!(play.body.is_empty());

    // 单个作品。
    let item = app
        .get(&format!("/api/v1/items/{v1}?client=desktop"))
        .await
        .json();
    assert_eq!(item["title"], "演示视频一");
    assert_eq!(item["play"]["report_url"], format!("/media/check/{v1}"));
    // 没有封面、但能直接播的视频照样展示：封面地址是空的，由浏览器自己取开头几秒当封面。
    let v4 = item_id(&app, "demo-video", "v4").await;
    let bare = app
        .get(&format!("/api/v1/items/{v4}?client=desktop"))
        .await
        .json();
    assert_eq!(bare["cover"]["url"], "");
    assert_eq!(bare["play"]["url"], format!("/media/play/{v4}"));
    assert_eq!(
        app.get(&format!("/media/play/{v4}?client=desktop"))
            .await
            .status,
        StatusCode::FOUND
    );
    // 源站取地址失败：如实报错，不重试轰炸，记一次取地址失败。
    let v6 = item_id(&app, "demo-video", "v6").await;
    let failed = app.get(&format!("/media/play/{v6}?client=desktop")).await;
    assert_eq!(
        (failed.status, failed.error_code().as_str()),
        (StatusCode::BAD_GATEWAY, "upstream_failed")
    );

    // 分类筛选。
    let adult = app
        .get("/api/v1/feed?client=desktop&category=adult")
        .await
        .json();
    assert_eq!(adult["items"].as_array().unwrap().len(), 5);
    let jav = app
        .get("/api/v1/feed?client=desktop&category=jav")
        .await
        .json();
    assert_eq!(jav["items"], json!([]));
    assert_eq!(
        app.get("/api/v1/feed?client=desktop&category=feed")
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        app.get("/api/v1/feed?client=desktop&category=live")
            .await
            .status,
        StatusCode::BAD_REQUEST,
        "不收录的分类不能查询"
    );

    // 出口计数：整套流程没有任何拦截，跳转没有发出过一个字节的正文。
    let egress = app
        .admin(Method::GET, "/api/v1/admin/egress", None)
        .await
        .json();
    assert_eq!(egress["violations_total"], 0);
    assert_eq!(egress["classes"]["redirect"]["bytes"], 0);
    assert_eq!(egress["classes"]["thumbnail"]["responses"], 0);
    // 发出的跳转都记在“跳转”名下；除此之外没有别的无正文响应。
    assert!(egress["classes"]["redirect"]["responses"].as_u64().unwrap() >= 6);
    assert_eq!(egress["classes"]["empty"]["responses"], 0);
    let stats = app
        .admin(Method::GET, "/api/v1/admin/sources/demo-video", None)
        .await
        .json();
    assert_eq!(stats["play_stats_7d"][0]["redirects"], 6);
    assert_eq!(stats["play_stats_7d"][0]["resolve_errors"], 1);
    assert_eq!(stats["items"], 5);

    // 停用：立刻从列表消失，播放入口不再给地址。恢复准入后回来。
    assert_eq!(
        set_status(&app, "demo-video", "suspended").await.status,
        StatusCode::OK
    );
    assert_eq!(
        app.get("/api/v1/feed?client=desktop").await.json()["items"],
        json!([])
    );
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=desktop"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        set_status(&app, "demo-video", "admitted").await.status,
        StatusCode::OK
    );
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=desktop"))
            .await
            .status,
        StatusCode::FOUND
    );
}

#[tokio::test]
async fn sources_that_refuse_direct_access_are_embedded_linked_or_hidden() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    // 嵌入页模板要是 https 地址并含有 {id}。
    for bad in [
        "https://player.example.net/embed/",
        "http://player.example.net/embed/{id}",
    ] {
        let reply = app
            .admin(
                Method::PATCH,
                "/api/v1/admin/sources/demo-embed",
                Some(json!({"embed_template": bad})),
            )
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let reply = app
        .admin(
            Method::PATCH,
            "/api/v1/admin/sources/demo-embed",
            Some(json!({"embed_template": "https://player.example.net/embed/{id}", "crawl_enabled": true})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    assert_eq!(reply.json()["crawl_enabled"], true);

    crawl(&app, "demo-embed").await;
    let (run, token, samples) = start_run(&app, "demo-embed").await;
    let embed = samples
        .iter()
        .find(|sample| sample["kind"] == "embed")
        .unwrap();
    assert_eq!(embed["url"], "https://player.example.net/embed/e1");
    let direct = samples
        .iter()
        .find(|sample| sample["kind"] == "video")
        .unwrap();
    assert_eq!(direct["detail"]["declared_headers"], json!(["Referer"]));

    // 桌面：封面能直连；正片地址要来路，直连被拒；嵌入页能放。
    // 安卓：封面能直连；正片和嵌入页都不行，只剩“去源站看”。
    // iOS：封面也取不到。
    let mixed = |embed_works: bool, cover_works: bool| {
        samples
            .iter()
            .filter(|sample| sample["kind"] != "page")
            .map(|sample| {
                let evidence = match sample["kind"].as_str().unwrap() {
                    "cover" if cover_works => passing_evidence(sample),
                    "embed" if embed_works => passing_evidence(sample),
                    _ => failing_evidence(sample),
                };
                json!({"sample_id": sample["id"], "evidence": evidence})
            })
            .collect::<Vec<_>>()
    };
    submit(
        &app,
        &run,
        &token,
        "desktop",
        "device-desktop-1",
        mixed(true, true),
    )
    .await;
    submit(
        &app,
        &run,
        &token,
        "android",
        "device-android-1",
        mixed(false, true),
    )
    .await;
    submit(
        &app,
        &run,
        &token,
        "ios",
        "device-iphone-01",
        mixed(false, false),
    )
    .await;

    let evaluated = evaluate(&app, &run).await;
    assert_eq!(evaluated.status, StatusCode::OK, "{:?}", evaluated.json());
    let rows = &evaluated.json()["capabilities"];
    assert_eq!(capability(rows, "video", "desktop")["way"], "embed");
    assert_eq!(capability(rows, "video", "android")["way"], "external");
    assert_eq!(capability(rows, "video", "ios")["way"], "hidden");
    assert_eq!(capability(rows, "cover", "ios")["way"], "hidden");
    assert_eq!(
        set_status(&app, "demo-embed", "admitted").await.status,
        StatusCode::OK
    );

    let e1 = item_id(&app, "demo-embed", "e1").await;
    // 桌面：嵌入源站播放器。后台不给直连地址，更不会代取。
    let desktop = app.get("/api/v1/feed?client=desktop").await.json();
    assert_eq!(desktop["items"][0]["way"], "embed");
    assert_eq!(desktop["items"][0]["play"], Value::Null);
    let item = app
        .get(&format!("/api/v1/items/{e1}?client=desktop"))
        .await
        .json();
    assert_eq!(item["embed"]["url"], "https://player.example.net/embed/e1");
    let play = app.get(&format!("/media/play/{e1}?client=desktop")).await;
    assert_eq!(
        (play.status, play.error_code().as_str()),
        (StatusCode::CONFLICT, "not_direct")
    );
    let check = app
        .post(&format!("/media/check/{e1}?client=desktop"), None)
        .await;
    assert_eq!(check.status, StatusCode::CONFLICT);

    // 安卓：只展示封面，去源站看；只要站内能看的内容时不出现。
    let android = app.get("/api/v1/feed?client=android").await.json();
    assert_eq!(android["items"][0]["way"], "external");
    let watchable = app
        .get("/api/v1/feed?client=android&watchable=1")
        .await
        .json();
    assert_eq!(watchable["items"], json!([]));
    assert_eq!(
        app.get("/api/v1/feed?client=desktop&watchable=1")
            .await
            .json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // iOS：封面都取不到，不展示。
    assert_eq!(
        app.get("/api/v1/feed?client=ios").await.json()["items"],
        json!([])
    );
    assert_eq!(
        app.get(&format!("/api/v1/items/{e1}?client=ios"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // 这个源从头到尾没有被要过播放地址之外的东西：正片地址只在取样时问过。
    let summary = app
        .admin(Method::GET, "/api/v1/admin/summary", None)
        .await
        .json();
    assert_eq!(summary["ways"]["desktop"]["body"]["embed"], 1);
    assert_eq!(summary["ways"]["android"]["body"]["external"], 1);
    assert_eq!(summary["ways"]["ios"]["body"]["hidden"], 1);
    assert_eq!(summary["ways"]["ios"]["cover_blocked"], 1);
    assert_eq!(summary["sources"]["by_status"]["admitted"], 1);
    assert_eq!(summary["egress"]["violations_total"], 0);
}

#[tokio::test]
async fn a_source_nobody_can_watch_cannot_be_admitted() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    crawl(&app, "demo-embed").await;
    let (run, token, samples) = start_run(&app, "demo-embed").await;
    // 没有嵌入页模板；封面和正片在所有交回结果的设备上都失败。
    submit(
        &app,
        &run,
        &token,
        "desktop",
        "device-desktop-1",
        evidence_for(&samples, failing_evidence),
    )
    .await;
    assert_eq!(evaluate(&app, &run).await.status, StatusCode::OK);
    let reply = set_status(&app, "demo-embed", "admitted").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (StatusCode::CONFLICT, "nothing_watchable")
    );
    assert_eq!(
        app.get("/api/v1/feed?client=desktop").await.json()["items"],
        json!([])
    );
    // 可以明确拒绝，留下理由。
    let rejected = set_status(&app, "demo-embed", "rejected").await.json();
    assert_eq!(rejected["status"], "rejected");
    assert_eq!(rejected["status_reason"], "集成测试");
}

#[tokio::test]
async fn images_are_probed_and_listed_but_never_served() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    crawl(&app, "demo-comic").await;
    let (_, _, samples) = start_run(&app, "demo-comic").await;
    let image = samples
        .iter()
        .find(|sample| sample["kind"] == "image")
        .unwrap();
    assert_eq!(image["url"], "https://img.example.org/p/c1-001.jpg");
    assert_eq!(image["entry_path"], Value::Null);
    app.admit_with_passing_probe("demo-comic", "android").await;
    let feed = app
        .get("/api/v1/feed?client=android&category=doujin")
        .await
        .json();
    assert_eq!(titles(&feed), ["演示画册"]);
    assert_eq!(feed["items"][0]["kind"], "comic");
    assert_eq!(feed["items"][0]["way"], "direct");
    // 图片没有播放入口：浏览器直接按地址取图。
    assert_eq!(feed["items"][0]["play"], Value::Null);
    let c1 = item_id(&app, "demo-comic", "c1").await;
    assert_eq!(
        app.get(&format!("/media/play/{c1}?client=android"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn play_addresses_are_resolved_once_and_refreshed_on_report() {
    let settings = Settings {
        recheck_cooldown: Duration::ZERO,
        ..Settings::default()
    };
    let Some(app) = TestApp::start(fixture(), settings).await else {
        return;
    };
    app.admit_with_passing_probe("demo-video", "desktop").await;
    let v1 = item_id(&app, "demo-video", "v1").await;
    let path = format!("/media/play/{v1}?client=desktop");
    let before = app.host.calls("videos");

    // 十二个人同时点开同一条冷门内容，源站又慢：只向源站问一次。
    app.host.set_delay(Duration::from_millis(150));
    let replies = futures_util::future::join_all((0..12).map(|_| app.get(&path))).await;
    app.host.set_delay(Duration::ZERO);
    for reply in &replies {
        assert_eq!(reply.status, StatusCode::FOUND);
        assert_eq!(
            reply.header(header::LOCATION),
            Some("https://cdn.example.com/v/v1-720.mp4")
        );
    }
    assert_eq!(app.host.calls("videos"), before + 1);

    // 播放器上报地址失效：作废缓存，重新取到新地址。
    app.host.set_videos(
        "demo-video",
        "v1",
        json!([{"quality": 720, "url": "https://cdn2.example.com/v/v1-720.mp4"}]),
    );
    assert_eq!(
        app.get(&path).await.header(header::LOCATION),
        Some("https://cdn.example.com/v/v1-720.mp4"),
        "没有上报之前继续用缓存"
    );
    let report = app
        .post(&format!("/media/check/{v1}?client=desktop"), None)
        .await;
    assert_eq!(report.status, StatusCode::OK);
    assert_eq!(report.json(), json!({"status": "refreshed", "lines": 1}));
    assert_eq!(
        app.get(&path).await.header(header::LOCATION),
        Some("https://cdn2.example.com/v/v1-720.mp4")
    );
    assert_eq!(app.host.calls("videos"), before + 2);

    // 源站不再给出可直连的地址：如实告诉播放器，入口报错，不会改走别的路。
    app.host.set_videos(
        "demo-video",
        "v1",
        json!([{"quality": 720, "url": "http://insecure.example.com/v/v1.mp4"}]),
    );
    let report = app
        .post(&format!("/media/check/{v1}?client=desktop"), None)
        .await;
    assert_eq!(report.json(), json!({"status": "unavailable"}));
    let play = app.get(&path).await;
    assert_eq!(
        (play.status, play.error_code().as_str()),
        (StatusCode::BAD_GATEWAY, "no_direct_line")
    );
    assert!(play.header(header::LOCATION).is_none());

    let stats = app
        .admin(Method::GET, "/api/v1/admin/sources/demo-video", None)
        .await
        .json();
    assert_eq!(stats["play_stats_7d"][0]["failures"], 2);
}

#[tokio::test]
async fn repeated_failure_reports_do_not_hammer_the_origin() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    app.admit_with_passing_probe("demo-video", "desktop").await;
    let v1 = item_id(&app, "demo-video", "v1").await;
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=desktop"))
            .await
            .status,
        StatusCode::FOUND
    );
    let before = app.host.calls("videos");
    for _ in 0..5 {
        let report = app
            .post(&format!("/media/check/{v1}?client=desktop"), None)
            .await;
        assert_eq!(report.json(), json!({"status": "too_soon"}));
    }
    assert_eq!(
        app.host.calls("videos"),
        before,
        "冷却时间内不重复向源站取地址"
    );
}

#[tokio::test]
async fn plugin_updates_need_a_retest_and_removed_plugins_are_suspended() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    let (old_run, _) = app.admit_with_passing_probe("demo-video", "desktop").await;
    let v1 = item_id(&app, "demo-video", "v1").await;

    // 插件更新：标记为需要重测；旧的检查结论不能再用来写能力表或重新准入。
    app.host.set_version("demo-video", "0.0.2");
    let report = jobs::sync_sources(&app.state).await.unwrap();
    assert_eq!(report.changed, ["demo-video"]);
    let source = app
        .admin(Method::GET, "/api/v1/admin/sources/demo-video", None)
        .await
        .json();
    assert_eq!(source["retest_needed"], true);
    assert_eq!(source["version"], "0.0.2");
    let stale = evaluate(&app, &old_run).await;
    assert_eq!(
        (stale.status, stale.error_code().as_str()),
        (StatusCode::CONFLICT, "stale")
    );
    assert_eq!(
        set_status(&app, "demo-video", "pending").await.status,
        StatusCode::OK
    );
    let reply = set_status(&app, "demo-video", "admitted").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (StatusCode::CONFLICT, "not_evaluated")
    );
    // 重新检查之后才能再准入。
    app.admit_with_passing_probe("demo-video", "desktop").await;
    let source = app
        .admin(Method::GET, "/api/v1/admin/sources/demo-video", None)
        .await
        .json();
    assert_eq!(source["retest_needed"], false);
    assert_eq!(source["status"], "admitted");

    // 插件被移出插件包：立即停用，列表和播放入口同时关闭。
    let remaining: Vec<_> = app
        .state
        .host
        .sources()
        .unwrap()
        .into_iter()
        .filter(|source| source.key != "demo-video")
        .collect();
    let report = store::sources::sync(&app.state.db, &remaining)
        .await
        .unwrap();
    assert_eq!(report.missing, ["demo-video"]);
    assert_eq!(report.suspended, ["demo-video"]);
    assert_eq!(
        app.get("/api/v1/feed?client=desktop").await.json()["items"],
        json!([])
    );
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=desktop"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let reply = set_status(&app, "demo-video", "admitted").await;
    assert_eq!(reply.status, StatusCode::CONFLICT);

    // 源被划出收录范围（例如改成了不收录的分类）：同样立即停用。
    app.admit_with_passing_probe("demo-comic", "desktop").await;
    let mut moved = app.state.host.sources().unwrap();
    for source in &mut moved {
        if source.key == "demo-comic" {
            source.category = "live".to_owned();
        }
    }
    let report = store::sources::sync(&app.state.db, &moved).await.unwrap();
    assert_eq!(report.suspended, ["demo-comic"]);
    let source = app
        .admin(Method::GET, "/api/v1/admin/sources/demo-comic", None)
        .await
        .json();
    assert_eq!(source["status"], "suspended");
    assert_eq!(source["status_reason"], "not_eligible:category_excluded");
}

#[tokio::test]
async fn feed_pages_do_not_repeat_or_skip() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    app.admit_with_passing_probe("demo-video", "desktop").await;
    let many: Vec<Value> = (0..70)
        .map(|index| {
            json!({
                "id": format!("bulk-{index:03}"),
                "title": format!("批量演示 {index:03}"),
                "cover": format!("https://img.example.com/c/bulk-{index:03}.jpg"),
            })
        })
        .collect();
    app.host.set_items("demo-video", many);
    assert_eq!(crawl(&app, "demo-video").await["added"], 70);

    let mut seen = std::collections::BTreeSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let path = match &cursor {
            Some(cursor) => format!("/api/v1/feed?client=desktop&limit=30&cursor={cursor}"),
            None => "/api/v1/feed?client=desktop&limit=30".to_owned(),
        };
        let feed = app.get(&path).await.json();
        let items = feed["items"].as_array().unwrap();
        assert!(items.len() <= 30);
        for item in items {
            assert!(
                seen.insert(item["id"].as_i64().unwrap()),
                "翻页时出现了重复的作品"
            );
        }
        pages += 1;
        match feed["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
        assert!(pages < 10);
    }
    // 70 条新作品，加上之前的 5 条。
    assert_eq!(seen.len(), 75);
    assert_eq!(pages, 3);
    assert_eq!(
        app.get("/api/v1/feed?client=desktop&cursor=nonsense")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    // 单页条数有上限。
    let capped = app
        .get("/api/v1/feed?client=desktop&limit=5000")
        .await
        .json();
    assert_eq!(capped["items"].as_array().unwrap().len(), 60);
}

#[tokio::test]
async fn old_records_are_pruned_but_the_latest_always_stays() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    let db = &app.state.db;
    // demo-video：一条很旧的、一条刚过期的、一条新的。demo-comic：只有一条很旧的。
    for (source, days) in [
        ("demo-video", 400),
        ("demo-video", 31),
        ("demo-video", 0),
        ("demo-comic", 400),
    ] {
        sqlx::query(
            "insert into crawl_runs (source_key, feed_key, page, status, started_at, finished_at)
             values ($1, 'latest', 1, 'ok',
                     now() - make_interval(days => $2), now() - make_interval(days => $2))",
        )
        .bind(source)
        .bind(days)
        .execute(db)
        .await
        .unwrap();
    }
    let v1 = {
        crawl(&app, "demo-video").await;
        item_id(&app, "demo-video", "v1").await
    };
    for (episode, offset) in [("expired", "-1 minute"), ("fresh", "10 minutes")] {
        sqlx::query(
            "insert into play_urls (item_id, episode, lines, expires_at)
             values ($1, $2, '[]', now() + $3::interval)",
        )
        .bind(v1)
        .bind(episode)
        .bind(offset)
        .execute(db)
        .await
        .unwrap();
    }

    jobs::purge_round(&app.state).await;

    let ages = |source: &'static str| async move {
        sqlx::query_scalar::<_, i32>(
            "select extract(day from now() - finished_at)::int from crawl_runs
             where source_key = $1 order by finished_at",
        )
        .bind(source)
        .fetch_all(db)
        .await
        .unwrap()
    };
    // 保留期（30 天）之外的记录清掉；手动抓取刚记下的那条和当天那条都在。
    assert_eq!(ages("demo-video").await, [0, 0]);
    // 这个源唯一的一条再旧也留着：管理接口靠它显示上次抓取。
    assert_eq!(ages("demo-comic").await, [400]);
    let sources = app
        .admin(Method::GET, "/api/v1/admin/sources", None)
        .await
        .json();
    let comic = sources["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["key"] == "demo-comic")
        .unwrap();
    assert_eq!(comic["last_crawl"]["status"], "ok");
    let episodes: Vec<String> =
        sqlx::query_scalar("select episode from play_urls where item_id = $1 order by episode")
            .bind(v1)
            .fetch_all(db)
            .await
            .unwrap();
    assert_eq!(episodes, ["fresh"]);
    // 再跑一轮没有东西可清。
    jobs::purge_round(&app.state).await;
    assert_eq!(ages("demo-video").await, [0, 0]);
    assert_eq!(ages("demo-comic").await, [400]);
}

#[tokio::test]
async fn retesting_one_browser_class_keeps_the_others() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    let (first_run, _) = app.admit_with_passing_probe("demo-video", "desktop").await;
    let v1 = item_id(&app, "demo-video", "v1").await;

    // 一次还没有任何设备交回结果的检查不能写入：否则一次误操作就清空了能力表。
    let (empty_run, _, _) = start_run(&app, "demo-video").await;
    let refused = evaluate(&app, &empty_run).await;
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (StatusCode::CONFLICT, "no_results")
    );
    assert_eq!(
        capability(
            &stored_capabilities(&app, "demo-video").await,
            "video",
            "desktop"
        )["way"],
        "direct"
    );

    // 后来只在 iPhone 上补测：电脑上的结论原样保留。
    let (ios_run, token, samples) = start_run(&app, "demo-video").await;
    submit(
        &app,
        &ios_run,
        &token,
        "ios",
        "device-iphone-01",
        evidence_for(&samples, passing_evidence),
    )
    .await;
    let evaluated = evaluate(&app, &ios_run).await;
    assert_eq!(evaluated.status, StatusCode::OK, "{:?}", evaluated.json());
    assert_eq!(evaluated.json()["kept_classes"], json!(["desktop"]));
    let rows = stored_capabilities(&app, "demo-video").await;
    assert_eq!(capability(&rows, "video", "ios")["way"], "direct");
    assert_eq!(capability(&rows, "video", "ios")["run_id"], ios_run);
    assert_eq!(capability(&rows, "video", "desktop")["way"], "direct");
    assert_eq!(capability(&rows, "video", "desktop")["run_id"], first_run);
    for client in ["desktop", "ios"] {
        assert_eq!(
            app.get(&format!("/media/play/{v1}?client={client}"))
                .await
                .status,
            StatusCode::FOUND
        );
    }

    // 同一类浏览器重测：这一类换成新结论，别的类别不动。
    let (failing_run, token, samples) = start_run(&app, "demo-video").await;
    submit(
        &app,
        &failing_run,
        &token,
        "ios",
        "device-iphone-02",
        evidence_for(&samples, failing_evidence),
    )
    .await;
    let evaluated = evaluate(&app, &failing_run).await;
    assert_eq!(evaluated.json()["kept_classes"], json!(["desktop"]));
    let rows = stored_capabilities(&app, "demo-video").await;
    assert_eq!(capability(&rows, "video", "ios")["way"], "hidden");
    assert_eq!(capability(&rows, "video", "desktop")["way"], "direct");
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=ios"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=desktop"))
            .await
            .status,
        StatusCode::FOUND
    );

    // 插件更新之后，旧版本测出的结论全部作废：只在安卓上重测，就只有安卓能看。
    app.host.set_version("demo-video", "0.0.2");
    jobs::sync_sources(&app.state).await.unwrap();
    let (android_run, token, samples) = start_run(&app, "demo-video").await;
    submit(
        &app,
        &android_run,
        &token,
        "android",
        "device-android-1",
        evidence_for(&samples, passing_evidence),
    )
    .await;
    let evaluated = evaluate(&app, &android_run).await;
    assert_eq!(evaluated.status, StatusCode::OK, "{:?}", evaluated.json());
    assert_eq!(evaluated.json()["kept_classes"], json!([]));
    let rows = stored_capabilities(&app, "demo-video").await;
    assert!(rows
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["client_class"] == "android" && row["run_id"] == android_run));
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=android"))
            .await
            .status,
        StatusCode::FOUND
    );
    assert_eq!(
        app.get(&format!("/media/play/{v1}?client=desktop"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn emulated_iphone_results_are_refused() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    crawl(&app, "demo-video").await;
    let (run, token, samples) = start_run(&app, "demo-video").await;
    let cover = samples
        .iter()
        .find(|sample| sample["kind"] == "cover")
        .unwrap();
    let played = json!({"element": {"event": "loaded", "width": 320}});
    // 自动化浏览器自称 iPhone：不收，也不留下任何记录。
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            Some(json!({
                "session": "runner-ios-1", "client_class": "ios", "emulated": true,
                "results": [{"sample_id": cover["id"], "evidence": played}],
            })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.json()["error"]["code"], "bad_request");
    // 网络层的补交只来自自动运行器，同样不收。
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/network?token={token}"),
            Some(json!({
                "session": "runner-ios-1", "client_class": "ios",
                "observations": [{"sample_id": cover["id"], "network": {"status": 200}}],
            })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    let detail = app
        .admin(
            Method::GET,
            &format!("/api/v1/admin/probe-runs/{run}"),
            None,
        )
        .await
        .json();
    assert_eq!(detail["results"].as_array().unwrap().len(), 0);
    assert_eq!(detail["preview"].as_array().unwrap().len(), 0);
    // 真机交来的照常收下。
    let reply = app
        .post(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            Some(json!({
                "session": "iphone-real-1", "client_class": "ios",
                "results": [{"sample_id": cover["id"], "evidence": played}],
            })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    assert_eq!(reply.json()["outcomes"][0]["outcome"], "played");
}

#[tokio::test]
async fn runner_network_observations_refine_the_verdict() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    crawl(&app, "demo-video").await;
    let (run, token, samples) = start_run(&app, "demo-video").await;
    let file = samples
        .iter()
        .find(|sample| sample["url"] == "https://cdn.example.com/v/v1-720.mp4")
        .unwrap();
    // 自动化浏览器不带 H.264 解码器：元素报错，但这不说明地址不通。
    let reply = app
        .post_as(
            &format!("/api/v1/probe/runs/{run}/results?token={token}"),
            DESKTOP_UA,
            Some(json!({
                "session": "runner-desktop-1", "client_class": "desktop", "emulated": true,
                "results": [{"sample_id": file["id"], "evidence": {
                    "element": {"event": "error", "error_code": 4},
                    "codec": {"supported": false},
                }}],
            })),
        )
        .await;
    assert_eq!(reply.json()["outcomes"][0]["outcome"], "unsupported");
    // 运行器补交网络层看到的情况：地址直接取到了（200），于是算“可达”。
    let reply = app
        .post_as(
            &format!("/api/v1/probe/runs/{run}/network?token={token}"),
            "node",
            Some(json!({
                "session": "runner-desktop-1", "client_class": "desktop",
                "observations": [{"sample_id": file["id"], "network": {"status": 200, "referer_sent": false}}],
            })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    assert_eq!(reply.json()["outcomes"][0]["outcome"], "reachable");
    let detail = app
        .admin(
            Method::GET,
            &format!("/api/v1/admin/probe-runs/{run}"),
            None,
        )
        .await
        .json();
    let stored = &detail["results"][0];
    assert_eq!(stored["emulated"], true);
    // 记录里留的是那个浏览器的标识，不是补交请求的。
    assert_eq!(stored["user_agent"], DESKTOP_UA);
    assert_eq!(stored["evidence"]["network"]["status"], 200);
    assert_eq!(stored["evidence"]["codec"]["supported"], false);
    // 只有模拟环境的结果时，把握程度是“可达”，不是“已验证”。
    assert_eq!(
        capability(&detail["preview"], "video", "desktop")["confidence"],
        "reachable"
    );
}

/// 清单要来路、分片开放的一个源：两条点播，各有一份主清单和一份分段清单。
fn gated_fixture() -> Value {
    let media = |id: &str| {
        json!({
            "contentType": "application/vnd.apple.mpegurl",
            "text": format!(
                "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://keys.example.com/{id}/key.bin\",IV=0x01\n#EXTINF:4.0,\nseg-000.ts?sign=abc\n#EXTINF:3.5,\nseg-001.ts?sign=abc\n#EXT-X-ENDLIST\n"
            ),
        })
    };
    let master = json!({
        "contentType": "application/vnd.apple.mpegurl",
        "text": "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1400000,RESOLUTION=1280x720\n720/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=9000000,RESOLUTION=3840x2160\n2160/index.m3u8\n",
    });
    let line = |id: &str| {
        json!([{
            "quality": 720, "format": "hls",
            "url": format!("https://gate.example.com/{id}/master.m3u8"),
            "headers": {"Referer": "https://www.example.com/"},
        }])
    };
    json!({
        "sources": [{
            "key": "demo-gated",
            "name": "演示清单站",
            "type": "video",
            "category": "adult",
            "feeds": ["latest"],
            "defaultFeed": "latest",
            "items": [
                {"id": "g1", "title": "清单演示一", "cover": "https://img.example.com/c/g1.jpg"},
                {"id": "g2", "title": "清单演示二", "cover": "https://img.example.com/c/g2.jpg"}
            ],
            "details": {
                "g1": {"id": "g1", "title": "清单演示一", "url": "https://www.example.com/watch/g1"},
                "g2": {"id": "g2", "title": "清单演示二", "url": "https://www.example.com/watch/g2"}
            },
            "videos": {"g1": line("g1"), "g2": line("g2")}
        }],
        "texts": {
            "https://gate.example.com/g1/master.m3u8": master,
            "https://gate.example.com/g2/master.m3u8": master,
            "https://gate.example.com/g1/720/index.m3u8": media("g1"),
            "https://gate.example.com/g2/720/index.m3u8": media("g2"),
        }
    })
}

/// 设备上清单取不到，但后台读到的清单里的分片和密钥，脚本不带来路也能取到。
fn gated_evidence(sample: &Value) -> Value {
    match sample["kind"].as_str().unwrap() {
        "cover" => json!({"element": {"event": "loaded"}}),
        _ => json!({"hls": {
            "native": {"event": "error"}, "mse": true,
            "playlist": {"ok": false, "status": 403},
            "peek_segment": {"ok": true, "status": 206},
            "peek_key": {"ok": true, "status": 200},
        }}),
    }
}

#[tokio::test]
async fn gated_playlists_are_assembled_by_the_browser_only_when_switched_on() {
    let Some(app) = TestApp::start(gated_fixture(), Settings::default()).await else {
        return;
    };
    let source = "/api/v1/admin/sources/demo-gated";
    crawl(&app, "demo-gated").await;
    let (run, token, samples) = start_run(&app, "demo-gated").await;
    assert!(samples.iter().any(|sample| sample["format"] == "hls"));
    submit(
        &app,
        &run,
        &token,
        "desktop",
        "device-desktop-1",
        evidence_for(&samples, gated_evidence),
    )
    .await;

    // 开关关着：和以前一样，归到去源站看，只打上“只差播放清单”的标记。
    assert_eq!(evaluate(&app, &run).await.status, StatusCode::OK);
    let rows = stored_capabilities(&app, "demo-gated").await;
    let video = capability(&rows, "video", "desktop");
    assert_eq!(video["way"], "external");
    assert_eq!(video["playlist_only"], true);
    assert_eq!(
        set_status(&app, "demo-gated", "admitted").await.status,
        StatusCode::OK
    );
    let g1 = item_id(&app, "demo-gated", "g1").await;
    let table = format!("/api/v1/items/{g1}/segments?client=desktop");
    assert_eq!(app.get(&table).await.status, StatusCode::NOT_FOUND);

    // 打开开关，重新写入能力表：电脑上算直接播，可信度只到“可达”。
    let patched = app
        .admin(
            Method::PATCH,
            source,
            Some(json!({"assemble_playlists": true})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.json());
    assert_eq!(patched.json()["assemble_playlists"], true);
    assert_eq!(evaluate(&app, &run).await.status, StatusCode::OK);
    let rows = stored_capabilities(&app, "demo-gated").await;
    let video = capability(&rows, "video", "desktop");
    assert_eq!(video["way"], "direct");
    assert_eq!(video["confidence"], "reachable");
    assert_eq!(video["playlist_only"], true);

    // 列表和打开作品给的都是地址表的入口，不是跳转入口。
    let feed = app.get("/api/v1/feed?client=desktop").await.json();
    let tile = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == g1)
        .expect("推荐流里应当有这条作品");
    assert_eq!(tile["way"], "direct");
    assert_eq!(tile["play"]["url"], format!("/api/v1/items/{g1}/segments"));
    let before = (app.host.calls("videos"), app.host.calls("fetch_text"));
    let opened = app
        .get(&format!("/api/v1/items/{g1}/open?client=desktop"))
        .await
        .json();
    assert_eq!(opened["watch"]["way"], "direct");
    assert_eq!(opened["watch"]["format"], "hls");
    assert_eq!(
        opened["watch"]["play_url"],
        format!("/api/v1/items/{g1}/segments")
    );
    // 打开作品不读清单；播放时才读。
    assert_eq!(app.host.calls("fetch_text"), before.1);

    // 地址表：选了不高于 1080 的那一档，只有地址和时长；共同的开头和结尾只写一次。
    let reply = app.get(&table).await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    assert_eq!(reply.header(header::CONTENT_TYPE), Some("application/json"));
    let body = reply.json();
    assert_eq!(body["prefix"], "https://gate.example.com/g1/720/");
    assert_eq!(body["suffix"], "?sign=abc");
    assert_eq!(body["target"], 4);
    assert_eq!(
        body["segments"],
        json!([{"u": "seg-000.ts", "d": "4.0", "k": 0}, {"u": "seg-001.ts", "d": "3.5", "k": 0}])
    );
    assert_eq!(
        body["keys"],
        json!([{"url": "https://keys.example.com/g1/key.bin", "iv": "0x01"}])
    );
    assert!(
        !String::from_utf8_lossy(&reply.body).contains("EXTM3U"),
        "后台不发清单本身"
    );
    // 读了主清单和选中的那一档，各一次；再来一次用的是缓存。
    assert_eq!(app.host.calls("fetch_text"), before.1 + 2);
    assert_eq!(app.get(&table).await.status, StatusCode::OK);
    assert_eq!(app.host.calls("fetch_text"), before.1 + 2);
    assert_eq!(app.host.calls("videos"), before.0 + 1);

    // 没测过的浏览器类别看不到，也拿不到地址表。
    let ios = format!("/api/v1/items/{g1}/segments?client=ios");
    assert_eq!(app.get(&ios).await.status, StatusCode::NOT_FOUND);

    // 播放器上报失败：刚取的不动，不重复打扰源站。
    let report = app
        .post(&format!("/media/check/{g1}?client=desktop"), None)
        .await;
    assert_eq!(report.status, StatusCode::OK, "{:?}", report.json());
    assert_eq!(report.json()["status"], "too_soon");

    // 关掉开关再写入：回到去源站看，地址表的入口随之关闭。
    let patched = app
        .admin(
            Method::PATCH,
            source,
            Some(json!({"assemble_playlists": false})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK);
    assert_eq!(evaluate(&app, &run).await.status, StatusCode::OK);
    let rows = stored_capabilities(&app, "demo-gated").await;
    assert_eq!(capability(&rows, "video", "desktop")["way"], "external");
    assert_eq!(app.get(&table).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn embed_mode_is_set_per_source_and_reaches_the_probe_and_the_player() {
    let Some(app) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    let source = "/api/v1/admin/sources/demo-embed";
    let shown = app.admin(Method::GET, source, None).await.json();
    assert_eq!(shown["embed_mode"], "strict");
    let rejected = app
        .admin(Method::PATCH, source, Some(json!({"embed_mode": "open"})))
        .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    let patched = app
        .admin(
            Method::PATCH,
            source,
            Some(json!({
                "embed_mode": "relaxed",
                "embed_template": "https://player.example.net/embed/{id}",
            })),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.json());
    assert_eq!(patched.json()["embed_mode"], "relaxed");

    // 检查页拿到的是同一档，嵌入页按正式播放时的样子来测。
    crawl(&app, "demo-embed").await;
    let (run, token, samples) = start_run(&app, "demo-embed").await;
    let listed = app
        .get(&format!("/api/v1/probe/runs/{run}?token={token}"))
        .await
        .json();
    assert_eq!(listed["source"]["embed_mode"], "relaxed");
    submit(
        &app,
        &run,
        &token,
        "desktop",
        "device-desktop-1",
        evidence_for(&samples, |sample| match sample["kind"].as_str().unwrap() {
            "cover" => json!({"element": {"event": "loaded"}}),
            "embed" => json!({"manual": "yes"}),
            _ => failing_evidence(sample),
        }),
    )
    .await;
    assert_eq!(evaluate(&app, &run).await.status, StatusCode::OK);
    assert_eq!(
        set_status(&app, "demo-embed", "admitted").await.status,
        StatusCode::OK
    );
    let e1 = item_id(&app, "demo-embed", "e1").await;
    let opened = app
        .get(&format!("/api/v1/items/{e1}/open?client=desktop"))
        .await
        .json();
    assert_eq!(opened["watch"]["way"], "embed");
    assert_eq!(opened["frame_mode"], "relaxed");
    let item = app
        .get(&format!("/api/v1/items/{e1}?client=desktop"))
        .await
        .json();
    assert_eq!(item["embed"]["mode"], "relaxed");
}
