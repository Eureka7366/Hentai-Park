//! 数据库连接与结构迁移。

use std::time::Duration;

use sqlx::{
    migrate::{MigrateError, Migrator},
    postgres::PgPoolOptions,
    PgPool,
};

/// 编译进程序的迁移脚本，启动时执行。
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

fn options(max_connections: u32) -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(max_connections.max(1))
        .acquire_timeout(Duration::from_secs(10))
}

pub async fn connect(url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    options(max_connections).connect(url).await
}

/// 不立即连接的连接池：第一次用到时才连。
pub fn connect_lazy(url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    options(max_connections).connect_lazy(url)
}

pub async fn migrate(pool: &PgPool) -> Result<(), MigrateError> {
    MIGRATOR.run(pool).await
}
