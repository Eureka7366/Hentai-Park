//! 用仓库里真实的插件包验证运行时的接入：装载全部插件、读出清单。不访问网络。
//!
//! 需要 `PARK_BACKEND_TEST_POLYFILLS` 指向运行时垫片文件（由
//! `clients/web/scripts/build-polyfills.mjs` 生成）。没有设置时跳过；
//! 设置了 `PARK_BACKEND_REQUIRE_RUNTIME=1`（持续集成里设置）则直接失败。

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use park_backend::{
    host::{
        catalog::{api_version, CatalogHost, CatalogOptions, APP_VERSION},
        SourceHost,
    },
    model::EXCLUDED_CATEGORIES,
};
use serde_json::Value;

fn polyfills() -> Option<PathBuf> {
    match std::env::var("PARK_BACKEND_TEST_POLYFILLS") {
        Ok(path) if !path.is_empty() => Some(PathBuf::from(path)),
        _ => {
            if std::env::var("PARK_BACKEND_REQUIRE_RUNTIME").is_ok_and(|value| value == "1") {
                panic!("PARK_BACKEND_REQUIRE_RUNTIME=1，但没有设置 PARK_BACKEND_TEST_POLYFILLS");
            }
            eprintln!("跳过：没有设置 PARK_BACKEND_TEST_POLYFILLS，真实插件的装载测试不运行");
            None
        }
    }
}

#[test]
fn bundled_plugins_load_and_describe_themselves() {
    let Some(polyfills) = polyfills() else {
        return;
    };
    let sources_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/sources");
    let index: Value =
        serde_json::from_slice(&std::fs::read(sources_dir.join("index.json")).unwrap()).unwrap();
    let bundled = index["sources"].as_array().unwrap();
    assert_eq!(index["apiVersion"].as_u64(), Some(api_version()));
    assert!(!APP_VERSION.is_empty());

    let data = tempfile::tempdir().unwrap();
    let options = CatalogOptions {
        data_dir: data.path().to_owned(),
        sources_dir,
        polyfills,
        proxy: None,
        adult_confirmed: true,
    };
    let (host, report) = CatalogHost::open(&options).unwrap();
    assert_eq!(report.total, bundled.len());
    assert_eq!(report.failed, []);
    assert_eq!(
        report.added.len(),
        bundled.len(),
        "第一次装载应当登记全部插件"
    );

    let sources = host.sources().unwrap();
    assert_eq!(sources.len(), bundled.len(), "每个插件都应当读得出清单");
    let mut eligibility: BTreeMap<&str, usize> = BTreeMap::new();
    for source in &sources {
        assert!(!source.kind.is_empty(), "{} 缺少类型", source.key);
        assert!(!source.category.is_empty(), "{} 缺少分类", source.key);
        assert_eq!(source.sha256.len(), 64, "{} 的摘要不对", source.key);
        let entry = bundled
            .iter()
            .find(|entry| entry["key"] == source.key.as_str())
            .unwrap_or_else(|| panic!("{} 不在 index.json 里", source.key));
        assert_eq!(entry["version"], source.version.as_str(), "{}", source.key);
        assert_eq!(
            entry["category"],
            source.category.as_str(),
            "{}",
            source.key
        );
        if EXCLUDED_CATEGORIES.contains(&source.category.as_str()) {
            assert_eq!(source.eligibility(), "category_excluded", "{}", source.key);
        }
        if source.eligibility() == "ok" {
            assert!(
                source.crawl_feed().is_some(),
                "{} 没有可抓取的列表",
                source.key
            );
        }
        *eligibility.entry(source.eligibility()).or_default() += 1;
    }
    eprintln!("收录范围：{eligibility:?}");
    assert!(eligibility.get("ok").copied().unwrap_or(0) > 0);
    assert!(eligibility.get("category_excluded").copied().unwrap_or(0) > 0);

    // 不认识的源一律拒绝，不会去碰运行时。
    let error = host
        .invoke(
            "no-such-source",
            "feed",
            &[],
            std::time::Duration::from_secs(1),
        )
        .unwrap_err();
    assert_eq!(error.code, "CONFIG");
    drop(host);

    // 再打开一次：什么都不该变。
    let (host, again) = CatalogHost::open(&options).unwrap();
    assert_eq!(again.added, Vec::<String>::new());
    assert_eq!(again.updated, Vec::<String>::new());
    assert_eq!(again.failed, []);
    assert_eq!(host.sources().unwrap().len(), bundled.len());
}

/// 停机时，最后一个引用是在异步上下文里释放的。那里不能有“等线程收尾”的析构，否则进程会以 panic 结束。
/// 这条不需要真实的插件包。
#[test]
fn host_can_be_dropped_inside_an_async_context() {
    let data = tempfile::tempdir().unwrap();
    let bundle = tempfile::tempdir().unwrap();
    std::fs::write(
        bundle.path().join("index.json"),
        serde_json::to_vec(&serde_json::json!({"apiVersion": api_version(), "sources": []}))
            .unwrap(),
    )
    .unwrap();
    let polyfills = bundle.path().join("park_polyfills.js");
    std::fs::write(&polyfills, "").unwrap();
    let (host, report) = CatalogHost::open(&CatalogOptions {
        data_dir: data.path().to_owned(),
        sources_dir: bundle.path().to_owned(),
        polyfills,
        proxy: None,
        adult_confirmed: false,
    })
    .unwrap();
    assert_eq!(report.total, 0);
    assert_eq!(host.sources().unwrap().len(), 0);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async move { drop(host) });
}
