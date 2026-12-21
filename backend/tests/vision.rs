//! 封面识别：模型的结论怎么写进目录、怎么影响展示，以及成本上限。
//! 这里的模型是假的：按收到的图片尺寸给出事先定好的回答。

mod common;

use std::{
    io::Cursor,
    sync::{Arc, Mutex},
};

use base64::Engine;
use common::{passing_evidence, TestApp};
use http::{Method, StatusCode};
use image::{ImageFormat, Rgb, RgbImage};
use park_backend::{
    jobs,
    state::Settings,
    vision::{self, ModelError, Vision, VisionModel},
};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeModel {
    /// 每次请求里图片的（宽，高，字节数）。
    seen: Mutex<Vec<(u32, u32, usize)>>,
    down: Mutex<bool>,
}

impl VisionModel for FakeModel {
    fn reply(&self, body: Vec<u8>) -> Result<String, ModelError> {
        if *self.down.lock().unwrap() {
            return Err(ModelError("模拟断线".into()));
        }
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["model"], "demo-vision");
        // 请求里除了固定的提问和一张图，什么都没有。
        let text = body.to_string();
        for private in ["演示", "demo-real", "example.com", "/c/"] {
            assert!(!text.contains(private), "请求里不该出现 {private}");
        }
        let url = body["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(url.strip_prefix("data:image/jpeg;base64,").unwrap())
            .unwrap();
        let picture = image::load_from_memory(&jpeg).unwrap();
        self.seen
            .lock()
            .unwrap()
            .push((picture.width(), picture.height(), jpeg.len()));
        Ok(match picture.height() {
            200 => r#"{"subject":"real","minor":false,"region":"kr","skin":"fair","tags":["眼镜","泳装","编的"]}"#,
            210 => r#"{"subject":"real","minor":true,"region":"jp","skin":"fair","tags":["眼镜"]}"#,
            220 => "抱歉，我不能描述这张图片。",
            230 => r#"{"subject":"drawn","minor":false,"region":"jp","skin":"tan","tags":["长发"]}"#,
            _ => r#"{"subject":"none","minor":false,"region":"","skin":"","tags":[]}"#,
        }
        .to_owned())
    }
}

fn hex_png(width: u32, height: u32) -> String {
    let image = RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    });
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    hex::encode(out.into_inner())
}

fn fixture() -> Value {
    let cover = |name: &str| format!("https://img.example.com/c/{name}.png");
    let video =
        |id: &str| json!([{"quality": 720, "url": format!("https://cdn.example.com/v/{id}.mp4")}]);
    let picture = |height: u32| json!({"status": 200, "contentType": "image/png", "hex": hex_png(300, height)});
    json!({
        "sources": [
            {
                "key": "demo-real", "name": "演示真人站", "type": "video", "category": "adult",
                "feeds": ["latest"],
                "items": [
                    {"id": "r1", "title": "演示一", "cover": cover("r1"), "tags": ["Japanese", "glasses"]},
                    {"id": "r2", "title": "演示二", "cover": cover("r2")},
                    {"id": "r3", "title": "演示三", "cover": cover("r3")},
                    {"id": "r4", "title": "演示四", "cover": cover("r4")}
                ],
                "videos": {"r1": video("r1"), "r2": video("r2"), "r3": video("r3"), "r4": video("r4")}
            },
            {
                "key": "demo-drawn", "name": "演示动画站", "type": "video", "category": "anime",
                "feeds": ["latest"],
                "items": [{"id": "d1", "title": "演示动画", "cover": cover("d1")}],
                "videos": {"d1": video("d1")}
            }
        ],
        "images": {
            cover("r1"): picture(200), cover("r2"): picture(210), cover("r3"): picture(220),
            cover("r4"): {"status": 404, "contentType": "text/html", "hex": ""},
            cover("d1"): picture(230)
        }
    })
}

async fn start(settings: Settings) -> Option<(TestApp, Arc<FakeModel>)> {
    let app = TestApp::start(fixture(), settings).await?;
    let model = Arc::new(FakeModel::default());
    app.state
        .set_vision(Vision::new(model.clone(), "demo-vision"));
    app.admit_with_passing_probe("demo-real", "desktop").await;
    app.admit_with_passing_probe("demo-drawn", "desktop").await;
    let _ = passing_evidence;
    Some((app, model))
}

async fn row(
    app: &TestApp,
    id: &str,
) -> (
    String,
    String,
    String,
    Vec<String>,
    Vec<String>,
    String,
    String,
) {
    sqlx::query_as(
        "select region, skin, facet_source, tags, vision_tags, vision_state, flag
         from items where source_item_id = $1",
    )
    .bind(id)
    .fetch_one(&app.state.db)
    .await
    .unwrap()
}

fn titles(feed: &Value) -> Vec<String> {
    let mut titles: Vec<String> = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap().to_owned())
        .collect();
    titles.sort();
    titles
}

#[tokio::test]
async fn verdicts_fill_facets_add_tags_and_hide_flagged_items() {
    let Some((app, model)) = start(Settings::default()).await else {
        return;
    };
    // 规则先从源站标签里认出了日本和眼镜。
    let before = row(&app, "r1").await;
    assert_eq!((before.0.as_str(), before.2.as_str()), ("jp", "rule"));
    assert_eq!(before.3, ["japanese", "眼镜"]);
    assert_eq!(
        titles(&app.get("/api/v1/feed?client=desktop").await.json()),
        ["演示一", "演示三", "演示二", "演示动画", "演示四"]
    );

    let round = app
        .admin(
            Method::POST,
            "/api/v1/admin/sources/demo-real/vision",
            Some(json!({"limit": 50})),
        )
        .await;
    assert_eq!(round.status, StatusCode::OK, "{:?}", round.json());
    // r1 正常，r2 被标记，r3 的回答用不了，r4 的封面取不到。
    assert_eq!(
        round.json(),
        json!({"done": 2, "flagged": 1, "failed": 2, "daily_limit": false, "outage": false})
    );
    // 发给模型的是缩小后的 JPEG，不是原图。
    let seen = model.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter()
            .all(|(width, _, bytes)| *width == 300 && *bytes < 120 * 1024),
        "{seen:?}"
    );

    // 模型的结论盖过规则；模型给的标签接在源站标签后面，表外的不收，已有的不重复。
    let r1 = row(&app, "r1").await;
    assert_eq!(
        (r1.0.as_str(), r1.1.as_str(), r1.2.as_str()),
        ("kr", "fair", "model")
    );
    assert_eq!(r1.3, ["japanese", "眼镜", "泳装"]);
    assert_eq!(r1.4, ["眼镜", "泳装"]);
    assert_eq!((r1.5.as_str(), r1.6.as_str()), ("done", ""));

    // 像未成年人的：不打标签，哪里都不再出现。
    let r2 = row(&app, "r2").await;
    assert_eq!((r2.5.as_str(), r2.6.as_str()), ("done", "minor"));
    assert!(r2.3.is_empty() && r2.4.is_empty());
    let r2_id: i64 = sqlx::query_scalar("select id from items where source_item_id = 'r2'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(
        titles(&app.get("/api/v1/feed?client=desktop").await.json()),
        ["演示一", "演示三", "演示动画", "演示四"]
    );
    for path in [
        format!("/api/v1/items/{r2_id}?client=desktop"),
        format!("/api/v1/items/{r2_id}/open?client=desktop"),
        format!("/media/play/{r2_id}?client=desktop"),
        format!("/thumb/{r2_id}"),
    ] {
        assert_eq!(app.get(&path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    let found = app
        .get("/api/v1/search?client=desktop&q=%E6%BC%94%E7%A4%BA%E4%BA%8C")
        .await
        .json();
    assert_eq!(found["items"], json!([]));
    let recommended = app
        .post(
            "/api/v1/recommend",
            Some(json!({"client": "desktop", "limit": 30})),
        )
        .await
        .json();
    assert!(!titles(&recommended).contains(&"演示二".to_owned()));

    // 回答用不了和封面取不到的，记为失败，一个月内不再花钱看。
    assert_eq!(row(&app, "r3").await.5, "failed");
    assert_eq!(row(&app, "r4").await.5, "failed");
    let again = vision::round(&app.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    // 只剩动画站那一条：画的内容不记地域，肤色和标签照记。
    assert_eq!((again.done, again.failed), (1, 0));
    let d1 = row(&app, "d1").await;
    assert_eq!(
        (d1.0.as_str(), d1.1.as_str(), d1.2.as_str()),
        ("", "tan", "model")
    );
    assert_eq!(d1.3, ["长发"]);
    assert_eq!(model.seen.lock().unwrap().len(), 4);

    // 重新抓取：源站标签整体替换，模型给的还在，结论不被规则盖回去，也不会重看。
    app.admin(Method::POST, "/api/v1/admin/sources/demo-real/crawl", None)
        .await;
    let r1 = row(&app, "r1").await;
    assert_eq!((r1.0.as_str(), r1.2.as_str()), ("kr", "model"));
    assert_eq!(r1.3, ["japanese", "眼镜", "泳装"]);
    assert_eq!(row(&app, "r2").await.6, "minor");
    jobs::vision_round(&app.state, 50, &CancellationToken::new()).await;
    assert_eq!(model.seen.lock().unwrap().len(), 4);

    // 推荐接口能按模型补出的地域和标签来挑。
    let tile = app.get("/api/v1/feed?client=desktop").await.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == "演示一")
        .unwrap()
        .clone();
    assert_eq!(
        (&tile["region"], &tile["skin"]),
        (&json!("kr"), &json!("fair"))
    );
    assert_eq!(tile["tags"], json!(["japanese", "眼镜", "泳装"]));
}

#[tokio::test]
async fn spending_is_capped_and_outages_stop_the_round() {
    let Some((app, model)) = start(Settings::default()).await else {
        return;
    };
    // 模型服务不通：连着三条没问通就停，作品不记失败，之后还能再看。
    *model.down.lock().unwrap() = true;
    let round = vision::round(&app.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((round.done, round.outage), (0, true));
    assert!(model.seen.lock().unwrap().is_empty());
    // 除了封面本来就取不到的那一条，其余都还是“没看过”。
    let untouched: i64 = sqlx::query_scalar("select count(*) from items where vision_state = ''")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(untouched >= 4, "{untouched}");
    *model.down.lock().unwrap() = false;
    let round = vision::round(&app.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    assert!(round.done >= 3 && !round.outage, "{round:?}");

    // 一天只看两张。
    let Some((app, _model)) = start(Settings {
        vision_daily_max: 2,
        ..Settings::default()
    })
    .await
    else {
        return;
    };
    let round = vision::round(&app.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(round.done + round.failed, 2);
    assert!(round.daily_limit);
    let more = vision::round(&app.state, None, 50, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((more.done, more.failed, more.daily_limit), (0, 0, true));

    // 没有配置模型的后台：定时任务什么都不做，管理接口明确说没打开。
    let Some(off) = TestApp::start(fixture(), Settings::default()).await else {
        return;
    };
    off.admit_with_passing_probe("demo-real", "desktop").await;
    jobs::vision_round(&off.state, 50, &CancellationToken::new()).await;
    assert_eq!(off.host.calls("fetch_image"), 0);
    let refused = off
        .admin(Method::POST, "/api/v1/admin/sources/demo-real/vision", None)
        .await;
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (StatusCode::CONFLICT, "vision_disabled")
    );
}
