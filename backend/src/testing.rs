//! 测试支撑：每个测试一个临时数据库。不进入正式构建。

use sqlx::{Connection, PgConnection, PgPool};

/// 一个临时数据库，离开作用域时删除。
pub struct TestDb {
    pub pool: PgPool,
    name: String,
    admin_url: String,
    url: String,
}

impl TestDb {
    /// 用 `PARK_BACKEND_TEST_DATABASE_URL` 指向的数据库服务建一个临时库并完成迁移。
    /// 没有设置这个变量时返回 `None`，测试应当跳过；设置了 `PARK_BACKEND_REQUIRE_DB=1`
    /// （持续集成里设置）则直接失败，避免测试被悄悄跳过。
    pub async fn create() -> Option<Self> {
        let Some(admin_url) = std::env::var("PARK_BACKEND_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.is_empty())
        else {
            if std::env::var("PARK_BACKEND_REQUIRE_DB").is_ok_and(|value| value == "1") {
                panic!("PARK_BACKEND_REQUIRE_DB=1，但没有设置 PARK_BACKEND_TEST_DATABASE_URL");
            }
            eprintln!("跳过：没有设置 PARK_BACKEND_TEST_DATABASE_URL，需要数据库的测试不运行");
            return None;
        };
        let name = format!(
            "park_backend_test_{}_{:016x}",
            std::process::id(),
            rand::random::<u64>()
        );
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("连接测试数据库服务");
        sqlx::query(&format!("create database \"{name}\""))
            .execute(&mut admin)
            .await
            .expect("创建临时数据库");
        admin.close().await.ok();
        let mut url = url::Url::parse(&admin_url).expect("测试数据库地址");
        url.set_path(&name);
        let url = url.to_string();
        let pool = crate::db::connect(&url, 8).await.expect("连接临时数据库");
        crate::db::migrate(&pool).await.expect("执行迁移");
        Some(Self {
            pool,
            name,
            admin_url,
            url,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let name = std::mem::take(&mut self.name);
        let admin_url = std::mem::take(&mut self.admin_url);
        // 另起线程清理：这里可能正处在测试的异步运行时里，不能直接阻塞等待。
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async {
                if let Ok(mut admin) = PgConnection::connect(&admin_url).await {
                    let _ =
                        sqlx::query(&format!("drop database if exists \"{name}\" with (force)"))
                            .execute(&mut admin)
                            .await;
                    let _ = admin.close().await;
                }
            });
        });
        let _ = cleanup.join();
    }
}
