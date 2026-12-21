//! 第二期的整条路：抓热门榜和标签 → 推荐 → 打开作品。
//!
//! 需要 PostgreSQL（`PARK_BACKEND_TEST_DATABASE_URL`）。

mod common;

use std::collections::HashSet;

use common::{TestApp, DESKTOP_UA, IPHONE_UA};
use http::StatusCode;
use park_backend::state::Settings;
use serde_json::{json, Value};

fn video(id: &str, title: &str, tags: &[&str]) -> Value {
    json!({
        "id": id, "title": title, "cover": format!("https://img.example.com/c/{id}.jpg"),
        "coverAspect": 1.78, "tags": tags,
    })
}

fn fixture() -> Value {
    let jav: Vec<Value> = (1..=8)
        .map(|n| {
            video(
                &format!("j{n}"),
                &format!("日本作品 {n}"),
                &["巨乳", "Creampie"],
            )
        })
        .collect();
    let tube: Vec<Value> = (1..=8)
        .map(|n| {
            video(
                &format!("t{n}"),
                &format!("Tube clip {n}"),
                if n % 2 == 0 {
                    &["Big Tits", "latina"]
                } else {
                    &["amateur", "ebony"]
                },
            )
        })
        .collect();
    let lines = |ids: &[&str]| -> Value {
        ids.iter()
            .map(|id| {
                (
                    id.to_string(),
                    json!([{"quality": 720, "url": format!("https://cdn.example.com/v/{id}.mp4")}]),
                )
            })
            .collect::<serde_json::Map<String, Value>>()
            .into()
    };
    json!({
        "sources": [
            {
                "key": "rec-jav", "name": "演示 JAV", "type": "video", "category": "jav",
                "feeds": ["latest", "hot"], "defaultFeed": "latest",
                "items": jav,
                "feedItems": {"hot": [
                    video("j3", "日本作品 3", &["巨乳"]),
                    video("j9", "只在榜上的作品", &["人妻"]),
                    video("j1", "日本作品 1", &["巨乳"]),
                ]},
                "details": {
                    "j1": {"id": "j1", "title": "日本作品 1", "url": "https://www.example.com/j/1",
                           "description": "一段简介",
                           "chapters": [{"id": "e1", "title": "上"}, {"id": "e2", "title": "下"}]}
                },
                "videos": lines(&["j1", "j2", "j3", "j4", "j5", "j6", "j7", "j8", "j9"]),
            },
            {
                "key": "rec-tube", "name": "演示视频站", "type": "video", "category": "adult",
                "feeds": ["popular"],
                "items": tube,
                "details": {"t1": {"id": "t1", "title": "Tube clip 1", "url": "https://tube.example.com/v/t1"}},
                "videos": lines(&["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"]),
                "webVideos": {"t2": {"url": "https://player.example.com/e/t2"}},
            },
            {
                "key": "rec-comic", "name": "演示漫画站", "type": "comic", "category": "doujin",
                "feeds": ["latest"],
                "items": [
                    {"id": "c1", "title": "演示本子一", "cover": "https://img.example.org/c/c1.jpg",
                     "coverAspect": 0.7, "tags": ["female:big breasts", "artist:someone", "language:chinese"]},
                    {"id": "c2", "title": "打乱过的本子", "pages": 47, "cover": "https://img.example.org/c/c2.jpg", "coverAspect": 0.7},
                ],
                "details": {
                    "c1": {"id": "c1", "title": "演示本子一", "url": "https://www.example.org/g/c1",
                           "chapters": [{"id": "ch1", "title": "第一话"}, {"id": "ch2", "title": "第二话"}]}
                },
                "chapters": {
                    "c1": {"pages": [
                        {"url": "https://img.example.org/p/c1-001.jpg", "width": 1200, "height": 1700},
                        {"url": "https://img.example.org/p/c1-002.jpg"},
                        {"url": "http://127.0.0.1/p/c1-003.jpg"},
                    ]},
                    "c2": {"pages": [{"url": "https://img.example.org/p/c2-001.jpg",
                                      "transform": {"type": "unscramble-strips", "segments": 10}}]},
                },
            },
            {
                "key": "rec-pending", "name": "没准入的站", "type": "video", "category": "anime",
                "feeds": ["latest"],
                "items": [video("p1", "不该出现", &[])],
                "videos": lines(&["p1"]),
            },
        ]
    })
}

async fn start() -> Option<TestApp> {
    let settings = Settings {
        catalog_ttl: std::time::Duration::ZERO,
        ..Settings::default()
    };
    let app = TestApp::start(fixture(), settings).await?;
    for source in ["rec-jav", "rec-tube", "rec-comic"] {
        app.admit_with_passing_probe(source, "desktop").await;
    }
    // 没准入的源也抓一遍：目录里有它的作品，但谁也不该看到。
    let crawl = app
        .admin(
            http::Method::POST,
            "/api/v1/admin/sources/rec-pending/crawl",
            None,
        )
        .await;
    assert_eq!(crawl.status, StatusCode::OK);
    Some(app)
}

async fn recommend(app: &TestApp, body: Value) -> Value {
    let reply = app
        .post_as("/api/v1/recommend", DESKTOP_UA, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
    reply.json()
}

fn titles(page: &Value) -> Vec<&str> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap())
        .collect()
}

fn find<'a>(page: &'a Value, title: &str) -> &'a Value {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == title)
        .unwrap_or_else(|| panic!("没有找到 {title}：{:?}", titles(page)))
}

async fn id_of(app: &TestApp, source: &str, source_item_id: &str) -> i64 {
    sqlx::query_scalar("select id from items where source_key = $1 and source_item_id = $2")
        .bind(source)
        .bind(source_item_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn crawling_records_hot_ranks_unified_tags_and_facets() {
    let Some(app) = start().await else { return };
    let crawl = app
        .admin(
            http::Method::POST,
            "/api/v1/admin/sources/rec-jav/crawl",
            None,
        )
        .await
        .json();
    assert_eq!(crawl["feed"], "latest");
    assert_eq!(crawl["feeds"], json!(["latest", "hot"]));
    assert_eq!(crawl["ranked"], 3);

    type Row = (String, Option<i32>, Vec<String>, String, String, String);
    let rows: Vec<Row> = sqlx::query_as(
        "select source_item_id, hot_rank, tags, region, skin, orientation
         from items where source_key in ('rec-jav', 'rec-tube', 'rec-comic') order by source_key, source_item_id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    let row = |id: &str| rows.iter().find(|row| row.0 == id).unwrap();
    // 榜上的顺序就是名次；只在榜上出现的作品也进了目录；不在榜的没有名次。
    assert_eq!(row("j3").1, Some(1));
    assert_eq!(row("j9").1, Some(2));
    assert_eq!(row("j1").1, Some(3));
    assert_eq!(row("j2").1, None);
    // 这个站唯一的入口就是热门榜：全部有名次。
    assert_eq!(row("t1").1, Some(1));
    assert_eq!(row("t8").1, Some(8));
    // 各站不同的写法归成同一个标签；作者和语言不算内容标签。
    assert_eq!(row("j2").2, ["巨乳", "内射"]);
    assert_eq!(row("t2").2, ["巨乳", "latina"]);
    assert_eq!(row("c1").2, ["巨乳"]);
    // 地域和肤色按规则得出。
    assert_eq!((row("j2").3.as_str(), row("j2").4.as_str()), ("jp", ""));
    assert_eq!((row("t2").3.as_str(), row("t2").4.as_str()), ("latin", ""));
    assert_eq!((row("t1").3.as_str(), row("t1").4.as_str()), ("", "dark"));
    assert_eq!(
        (row("c1").3.as_str(), row("c1").5.as_str()),
        ("", "portrait")
    );
    assert_eq!(row("j2").5, "landscape");
}

#[tokio::test]
async fn new_visitors_get_hot_lists_from_every_category() {
    let Some(app) = start().await else { return };
    let page = recommend(&app, json!({"limit": 12, "seed": 7})).await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 12);
    assert_eq!(page["explain"]["maturity"], 0.0);
    assert!(page["explain"]["main"].is_null());
    // 八成左右是热门榜上的。
    assert!(
        page["explain"]["hot"].as_u64().unwrap() >= 9,
        "{:?}",
        page["explain"]
    );
    let hot: Vec<&Value> = items.iter().filter(|item| item["why"] == "hot").collect();
    assert!(hot.iter().all(|item| !item["hot_rank"].is_null()));
    // 有热门榜的两个分类都出现，榜首在里面。
    let categories: HashSet<&str> = hot
        .iter()
        .map(|item| item["category"].as_str().unwrap())
        .collect();
    assert_eq!(categories, HashSet::from(["jav", "adult"]));
    assert_eq!(find(&page, "日本作品 3")["hot_rank"], 1);
    assert_eq!(find(&page, "Tube clip 1")["hot_rank"], 1);
    // 没准入的源永远不出现。
    assert!(!titles(&page).contains(&"不该出现"));
    // 每一格都带着播放器需要的东西，但没有任何源站的媒体地址。
    let tile = find(&page, "日本作品 3");
    assert_eq!(tile["way"], "direct");
    assert_eq!(tile["tags"], json!(["巨乳"]));
    assert!(tile["play"]["url"]
        .as_str()
        .unwrap()
        .starts_with("/media/play/"));
    assert!(!page.to_string().contains("cdn.example.com"));
}

#[tokio::test]
async fn pages_do_not_repeat_what_was_already_shown() {
    let Some(app) = start().await else { return };
    let first = recommend(&app, json!({"limit": 8, "seed": 1})).await;
    let seen: Vec<i64> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect();
    let second = recommend(&app, json!({"limit": 8, "seed": 1, "seen": seen})).await;
    for item in second["items"].as_array().unwrap() {
        assert!(!seen.contains(&item["id"].as_i64().unwrap()));
    }
    // 目录一共 19 条可见作品：全看过以后就是空的，而不是重复。
    let all = recommend(&app, json!({"limit": 60, "seed": 1})).await;
    let everything: Vec<i64> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect();
    assert_eq!(everything.len(), 19);
    assert_eq!(everything.iter().collect::<HashSet<_>>().len(), 19);
    let empty = recommend(&app, json!({"limit": 8, "seen": everything})).await;
    assert_eq!(empty["items"], json!([]));
}

#[tokio::test]
async fn filters_follow_the_request() {
    let Some(app) = start().await else { return };
    // 选定分类：只有这个分类。
    let page = recommend(&app, json!({"limit": 20, "category": "doujin"})).await;
    assert_eq!(titles(&page).len(), 2);
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["category"] == "doujin"));
    // 沉浸模式：直接播放的视频和图集。
    let page = recommend(&app, json!({"limit": 60, "mode": "swipe"})).await;
    assert_eq!(titles(&page).len(), 19);
    let images = recommend(&app, json!({"mode":"swipe","category":"comic"})).await;
    assert_eq!(titles(&images).len(), 2);
    let page = recommend(&app, json!({"limit":60,"mode":"swipe","category":"video"})).await;
    assert_eq!(titles(&page).len(), 17);
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["kind"] == "video"));
    for kind in ["voice", "novel"] {
        let page = recommend(&app, json!({"mode": "swipe", "category": kind})).await;
        assert!(titles(&page).is_empty());
    }
    // 设置里关掉的分类不出现。
    let page = recommend(
        &app,
        json!({"limit": 60, "exclude_categories": ["jav", "doujin"]}),
    )
    .await;
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["category"] == "adult"));
    // 没测过的浏览器类别什么也看不到。
    let reply = app
        .post_as("/api/v1/recommend", IPHONE_UA, Some(json!({})))
        .await;
    assert_eq!(reply.json()["items"], json!([]));
    assert_eq!(reply.json()["client"], "ios");

    // “只要能在站内看的”：去源站看的不出现。
    sqlx::query("update source_capabilities set way = 'external' where source_key = 'rec-tube' and part = 'video'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let page = recommend(&app, json!({"limit": 60, "watchable": true})).await;
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["category"] != "adult"));
    let page = recommend(&app, json!({"limit": 60})).await;
    assert_eq!(find(&page, "Tube clip 1")["way"], "external");
    assert!(find(&page, "Tube clip 1")["play"].is_null());

    for (body, message) in [
        (json!({"mode": "relay"}), "mode"),
        (json!({"category": "live"}), "分类"),
        (json!({"seen": vec![1; 601]}), "seen"),
    ] {
        let reply = app.post("/api/v1/recommend", Some(body)).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(reply.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains(message));
    }
    let reply = app
        .post(
            "/api/v1/recommend",
            Some(json!({"profile": {"categories": 5}})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn title_only_aliases_reach_candidates_and_feedback_once() {
    use park_backend::{
        model::ClientClass,
        store::items::{candidates, CandidateQuery},
    };
    let Some(app) = start().await else { return };
    let id = id_of(&app, "rec-tube", "t1").await;
    let title = "演示 Cosplay / ROLEPLAY";
    sqlx::query("update items set title=$1, tags='{}', source_tags='[]' where id=$2")
        .bind(title)
        .bind(id)
        .execute(&app.state.db)
        .await
        .unwrap();
    // 关闭随机和热门候选，确保单靠标题也能入选。
    let rows = candidates(
        &app.state.db,
        &CandidateQuery {
            client_class: ClientClass::parse("desktop").unwrap(),
            categories: &["adult".into()],
            seen: &[],
            liked_tags: &["角色扮演".into()],
            title_patterns: &["%cosplay%".into()],
            watchable_only: false,
            swipe_only: true,
            kind: None,
            hot: 0,
            random: 0,
            tagged: 8,
            shuffle_from: 0.5,
        },
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].item.id, id);
    for mode in ["grid", "swipe"] {
        let page = recommend(
            &app,
            json!({"mode":mode,"limit":60,"profile":{"tags":{"角色扮演":-1.5}}}),
        )
        .await;
        let tile = find(&page, title);
        assert_eq!(tile["tags"], json!([]));
        assert_eq!(tile["title_tags"], json!(["角色扮演"]));
        let page = recommend(
            &app,
            json!({"mode":mode,"limit":60,"profile":{"tags":{"role play":-3.0}}}),
        )
        .await;
        assert!(!titles(&page).contains(&title));
    }
}

#[tokio::test]
async fn the_profile_steers_the_page() {
    let Some(app) = start().await else { return };
    // 老用户：爱看 adult，jav 一直不点，已经被边缘化。
    let profile = json!({
        "strength": "bold",
        "categories": {
            "adult": {"a": 30, "b": 3, "n": 60},
            "doujin": {"a": 4, "b": 4, "n": 30},
            "jav": {"a": 0, "b": 9, "n": 45},
        },
        "tags": {"人妻": 4.0},
    });
    let mut probes = Vec::new();
    for seed in 0..40 {
        let page = recommend(&app, json!({"limit": 10, "seed": seed, "profile": profile})).await;
        assert_eq!(page["explain"]["marginal"], json!(["jav"]));
        assert_eq!(page["explain"]["main"], "adult");
        let jav: Vec<&Value> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["category"] == "jav")
            .collect();
        assert!(jav.len() <= 1);
        for item in jav {
            assert_eq!(item["why"], "probe");
            probes.push(item["title"].as_str().unwrap().to_owned());
        }
    }
    // 偶尔试水，而且选的是贴近兴趣标签（人妻）的那条。
    assert!(
        (3..=20).contains(&probes.len()),
        "40 屏里试水 {} 次",
        probes.len()
    );
    assert!(
        probes.iter().all(|title| title == "只在榜上的作品"),
        "{probes:?}"
    );

    // 明确不想看的标签不出现。
    let page = recommend(
        &app,
        json!({"limit": 60, "profile": {"tags": {"巨乳": -5.0}}}),
    )
    .await;
    assert!(!titles(&page).is_empty());
    for item in page["items"].as_array().unwrap() {
        assert!(
            !item["tags"].as_array().unwrap().contains(&json!("巨乳")),
            "{item}"
        );
    }
}

#[tokio::test]
async fn events_feed_popularity_and_lookup_returns_cards() {
    let Some(app) = start().await else { return };
    let (j2, j5) = (
        id_of(&app, "rec-jav", "j2").await,
        id_of(&app, "rec-jav", "j5").await,
    );
    let hidden = id_of(&app, "rec-pending", "p1").await;
    for _ in 0..3 {
        let reply = app
            .post(
                "/api/v1/events",
                Some(json!({"opens": [j2, j2, 999_999], "likes": [j2]})),
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK);
    }
    app.post("/api/v1/events", Some(json!({"unlikes": [j2, j5]})))
        .await;
    let stats: Vec<(i64, i64, i64)> =
        sqlx::query_as("select item_id, opens, likes from item_stats order by item_id")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    // 同一批里重复的编号只算一次；不存在的编号略过；喜欢数不会减成负数。
    assert_eq!(stats, [(j2, 3, 2), (j5, 0, 0)]);
    assert_eq!(
        app.post("/api/v1/events", None).await.status,
        StatusCode::OK
    );
    let too_many = app
        .post("/api/v1/events", Some(json!({"opens": vec![1; 65]})))
        .await;
    assert_eq!(too_many.status, StatusCode::BAD_REQUEST);

    let reply = app
        .post_as(
            "/api/v1/items/lookup",
            DESKTOP_UA,
            Some(json!({"ids": [j5, hidden, 424_242, j2]})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    // 按请求的顺序给；看不到的和不存在的不在结果里。
    assert_eq!(titles(&reply.json()), ["日本作品 5", "日本作品 2"]);
}

#[tokio::test]
async fn search_matches_titles_and_tags_across_spellings() {
    let Some(app) = start().await else { return };
    let search = |q: &'static str| {
        let app = &app;
        async move {
            let reply = app
                .get_as(&format!("/api/v1/search?q={q}&limit=60"), DESKTOP_UA)
                .await;
            assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.json());
            reply.json()
        }
    };
    // 搜英文写法，找到所有归一成“巨乳”的作品：三个站都有。
    let page = search("big%20tits").await;
    let sources: HashSet<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["source"].as_str().unwrap())
        .collect();
    assert_eq!(sources, HashSet::from(["rec-jav", "rec-tube", "rec-comic"]));
    assert_eq!(page["items"].as_array().unwrap().len(), 8 + 4 + 1);
    // 标题里的字。
    assert_eq!(titles(&search("%E6%9C%AC%E5%AD%90").await).len(), 2);
    // 通配符按字面处理。
    assert_eq!(titles(&search("%25").await).len(), 0);
    assert_eq!(titles(&search("clip%205").await), ["Tube clip 5"]);
    // 没准入的源搜不到。
    assert_eq!(titles(&search("%E4%B8%8D%E8%AF%A5").await).len(), 0);
    // 翻页。
    let reply = app
        .get_as("/api/v1/search?q=tube&limit=5", DESKTOP_UA)
        .await
        .json();
    assert_eq!(reply["next_offset"], 5);
    let rest = app
        .get_as("/api/v1/search?q=tube&limit=5&offset=5", DESKTOP_UA)
        .await
        .json();
    assert_eq!(titles(&rest).len(), 3);
    assert!(rest["next_offset"].is_null());
    assert_eq!(
        app.get("/api/v1/search").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get("/api/v1/search?q=x&offset=9999").await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn catalog_lists_what_this_browser_can_see() {
    let Some(app) = start().await else { return };
    let catalog = app.get_as("/api/v1/catalog", DESKTOP_UA).await.json();
    assert_eq!(
        catalog["categories"],
        json!([
            {"key": "doujin", "count": 2},
            {"key": "jav", "count": 9},
            {"key": "adult", "count": 8},
        ])
    );
    assert_eq!(catalog["tags"][0], json!({"tag": "巨乳", "count": 13}));
    for key in ["all", "video", "comic", "doujin"] {
        assert!(catalog["suggestions"][key]
            .as_array()
            .unwrap()
            .contains(&json!("巨乳")));
    }
    let phone = app.get_as("/api/v1/catalog", IPHONE_UA).await.json();
    assert_eq!(phone["categories"], json!([]));
    assert_eq!(phone["tags"], json!([]));
}

#[tokio::test]
async fn opening_a_work_tells_the_player_how_to_show_it() {
    let Some(app) = start().await else { return };
    let j1 = id_of(&app, "rec-jav", "j1").await;
    let opened = app
        .get_as(&format!("/api/v1/items/{j1}/open"), DESKTOP_UA)
        .await;
    assert_eq!(opened.status, StatusCode::OK, "{:?}", opened.json());
    let opened = opened.json();
    assert_eq!(opened["description"], "一段简介");
    assert_eq!(opened["source_url"], "https://www.example.com/j/1");
    assert_eq!(
        opened["episodes"],
        json!([{"id": "e1", "title": "上"}, {"id": "e2", "title": "下"}])
    );
    assert_eq!(
        opened["watch"],
        json!({
            "way": "direct",
            "play_url": format!("/media/play/{j1}"),
            "report_url": format!("/media/check/{j1}"),
            "format": "file",
            "qualities": [720],
        })
    );
    // 源站的媒体地址不出现在接口里：播放器只拿到跳转入口。
    assert!(!opened.to_string().contains("cdn.example.com"));
    // 详情只向源站要一次，后面的人用缓存。
    let before = app.host.calls("detail");
    let again = app
        .get_as(&format!("/api/v1/items/{j1}/open?episode=e2"), DESKTOP_UA)
        .await
        .json();
    assert_eq!(app.host.calls("detail"), before);
    assert_eq!(
        again["watch"]["play_url"],
        format!("/media/play/{j1}?episode=e2")
    );

    // 嵌入：有地址模板用模板，没有就向插件要网页播放器的地址；都没有就去源站看。
    sqlx::query("update source_capabilities set way = 'embed' where source_key = 'rec-tube' and part = 'video'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let (t1, t2) = (
        id_of(&app, "rec-tube", "t1").await,
        id_of(&app, "rec-tube", "t2").await,
    );
    let embedded = app
        .get_as(&format!("/api/v1/items/{t2}/open"), DESKTOP_UA)
        .await
        .json();
    assert_eq!(
        embedded["watch"],
        json!({"way": "embed", "url": "https://player.example.com/e/t2"})
    );
    let fallback = app
        .get_as(&format!("/api/v1/items/{t1}/open"), DESKTOP_UA)
        .await
        .json();
    assert_eq!(
        fallback["watch"],
        json!({"way": "external", "url": "https://tube.example.com/v/t1"})
    );
    sqlx::query("update sources set embed_template = 'https://tube.example.com/embed/{id}' where key = 'rec-tube'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let templated = app
        .get_as(&format!("/api/v1/items/{t1}/open"), DESKTOP_UA)
        .await
        .json();
    assert_eq!(
        templated["watch"],
        json!({"way": "embed", "url": "https://tube.example.com/embed/t1"})
    );
    // 嵌入和去源站看的内容没有播放入口。
    let refused = app.get_as(&format!("/media/play/{t1}"), DESKTOP_UA).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);

    // 看不到的作品打不开。
    let hidden = id_of(&app, "rec-pending", "p1").await;
    for path in [
        format!("/api/v1/items/{hidden}/open"),
        format!("/api/v1/items/{hidden}/pages"),
    ] {
        assert_eq!(
            app.get_as(&path, DESKTOP_UA).await.status,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        app.get_as(&format!("/api/v1/items/{j1}/open"), IPHONE_UA)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn counts_survive_address_expiry_and_skip_page_resolution() {
    let Some(app) = start().await else { return };
    let id = id_of(&app, "rec-comic", "c1").await;
    let feed = recommend(&app, json!({"category":"comic"})).await;
    assert_eq!(find(&feed, "打乱过的本子")["page_count"], 47);
    assert!(find(&feed, "演示本子一")["page_count"].is_null());
    let before = app.host.calls("chapter");
    let url = format!("/api/v1/items/{id}/pages?count_only=true");
    for _ in 0..2 {
        assert_eq!(
            app.get_as(&url, DESKTOP_UA).await.json(),
            json!({"page_count":3})
        );
    }
    assert_eq!(app.host.calls("chapter"), before + 1);
    sqlx::query("delete from item_details where item_id = $1")
        .bind(id)
        .execute(&app.state.db)
        .await
        .unwrap();
    let next = recommend(&app, json!({"category":"comic"})).await;
    assert_eq!(find(&next, "演示本子一")["page_count"], 3);
    assert_eq!(app.host.calls("chapter"), before + 1);
}

#[tokio::test]
async fn comic_pages_are_addresses_only_and_shared() {
    let Some(app) = start().await else { return };
    let (c1, c2) = (
        id_of(&app, "rec-comic", "c1").await,
        id_of(&app, "rec-comic", "c2").await,
    );
    let opened = app
        .get_as(&format!("/api/v1/items/{c1}/open"), DESKTOP_UA)
        .await
        .json();
    assert_eq!(
        opened["watch"],
        json!({"way": "direct", "pages_url": format!("/api/v1/items/{c1}/pages")})
    );
    let before = app.host.calls("chapter");
    let pages = app
        .get_as(&format!("/api/v1/items/{c1}/pages"), DESKTOP_UA)
        .await;
    assert_eq!(pages.status, StatusCode::OK, "{:?}", pages.json());
    assert_eq!(
        pages.header(http::header::CONTENT_TYPE),
        Some("application/json")
    );
    // 第一话的编号来自详情；内网地址的那一页被丢掉。
    assert_eq!(
        pages.json(),
        json!({
            "chapter": "ch1",
            "pages": [
                {"url": "https://img.example.org/p/c1-001.jpg", "width": 1200, "height": 1700},
                {"url": "https://img.example.org/p/c1-002.jpg"},
            ],
        })
    );
    // 第二个人来看，不再打扰源站。
    for _ in 0..3 {
        app.get_as(&format!("/api/v1/items/{c1}/pages?chapter=ch1"), DESKTOP_UA)
            .await;
    }
    assert_eq!(app.host.calls("chapter"), before + 1);

    // 需要还原处理的图片浏览器看不了：明确拒绝，不给半成品。
    let scrambled = app
        .get_as(&format!("/api/v1/items/{c2}/pages"), DESKTOP_UA)
        .await;
    assert_eq!(scrambled.status, StatusCode::CONFLICT);
    assert_eq!(scrambled.error_code(), "not_displayable");
    // 视频没有图片清单。
    let j1 = id_of(&app, "rec-jav", "j1").await;
    assert_eq!(
        app.get_as(&format!("/api/v1/items/{j1}/pages"), DESKTOP_UA)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn hot_ranks_expire_when_a_work_leaves_the_chart() {
    let Some(app) = start().await else { return };
    sqlx::query(
        "update items set hot_seen_at = now() - interval '8 days' where source_item_id = 'j9'",
    )
    .execute(&app.state.db)
    .await
    .unwrap();
    park_backend::jobs::purge_round(&app.state).await;
    let ranks: Vec<(String, Option<i32>)> = sqlx::query_as(
        "select source_item_id, hot_rank from items where source_key = 'rec-jav' and source_item_id in ('j3', 'j9') order by 1",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(ranks, [("j3".to_owned(), Some(1)), ("j9".to_owned(), None)]);
}
