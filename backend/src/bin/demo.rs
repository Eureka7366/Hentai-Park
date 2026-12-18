//! 演示与端到端测试用的后台：数据来自一份固定的 JSON，不装载真实插件，不访问任何源站。
//!
//! 用法：`park-backend-demo --fixture <文件> [--listen 127.0.0.1:0] [--web <前端构建目录>]`
//!
//! 数据库用 `PARK_BACKEND_DATABASE_URL`；没有设置时用 `PARK_BACKEND_TEST_DATABASE_URL`
//! 指向的服务建一个临时库，退出时删除。启动后在标准输出打印一行 `listening http://地址`。

use std::{process::ExitCode, sync::Arc};

use park_backend::{
    db,
    host::{fixture::FixtureHost, SourceHost},
    http, jobs,
    state::{AppState, Settings},
    testing::TestDb,
    urlpolicy::MediaUrlPolicy,
};

const DEFAULT_ADMIN_TOKEN: &str = "demo-admin-token-0123456789";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("park-backend-demo: {message}");
            ExitCode::FAILURE
        }
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == name {
            return args.next();
        }
    }
    None
}

#[tokio::main]
async fn run() -> Result<(), String> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("PARK_BACKEND_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(std::io::stderr)
        .init();

    let fixture = argument("--fixture").ok_or("缺少 --fixture <文件>")?;
    let listen = argument("--listen").unwrap_or_else(|| "127.0.0.1:0".to_owned());
    let text = std::fs::read_to_string(&fixture)
        .map_err(|error| format!("读取 {fixture} 失败：{error}"))?;
    let host: Arc<dyn SourceHost> =
        Arc::new(FixtureHost::from_json(&text).map_err(|error| format!("数据文件不对：{error}"))?);

    // 临时库要活到进程结束。
    let mut temporary = None;
    let pool = match std::env::var("PARK_BACKEND_DATABASE_URL") {
        Ok(url) if !url.is_empty() => {
            let pool = db::connect(&url, 8)
                .await
                .map_err(|error| format!("连接数据库失败：{error}"))?;
            db::migrate(&pool)
                .await
                .map_err(|error| format!("数据库结构迁移失败：{error}"))?;
            pool
        }
        _ => {
            let database = TestDb::create()
                .await
                .ok_or("需要 PARK_BACKEND_DATABASE_URL 或 PARK_BACKEND_TEST_DATABASE_URL")?;
            let pool = database.pool.clone();
            temporary = Some(database);
            pool
        }
    };

    let admin_token = std::env::var("PARK_BACKEND_ADMIN_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
        .unwrap_or_else(|| DEFAULT_ADMIN_TOKEN.to_owned());
    let state = AppState::new(
        pool.clone(),
        host,
        MediaUrlPolicy::demo(),
        Some(&admin_token),
        Settings {
            // 演示时的封面小图放在给定的目录里；不给就不做小图。
            thumbs_dir: argument("--thumbs").map(std::path::PathBuf::from),
            thumbs_all: std::env::var("PARK_BACKEND_THUMBS_ALL").is_ok_and(|value| value == "1"),
            ..Settings::default()
        },
    );
    if let Some(dir) = argument("--web") {
        let app = park_backend::web::WebApp::load(std::path::Path::new(&dir))
            .map_err(|error| format!("读取前端页面失败：{error}"))?;
        state.set_web(app);
    }
    jobs::sync_sources(&state)
        .await
        .map_err(|error| format!("同步数据失败：{error}"))?;

    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|error| format!("监听 {listen} 失败：{error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("读取监听地址失败：{error}"))?;
    println!("listening http://{address}");

    let served = axum::serve(listener, http::build_router(state))
        .with_graceful_shutdown(async {
            let interrupt = tokio::signal::ctrl_c();
            #[cfg(unix)]
            {
                let mut terminate =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("注册 SIGTERM");
                tokio::select! {
                    _ = interrupt => {}
                    _ = terminate.recv() => {}
                }
            }
            #[cfg(not(unix))]
            {
                let _ = interrupt.await;
            }
        })
        .await;
    pool.close().await;
    drop(temporary);
    served.map_err(|error| format!("服务意外结束：{error}"))
}
