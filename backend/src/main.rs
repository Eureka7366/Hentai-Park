//! 后台的启动入口。
//!
//! 不带参数：启动服务。`healthcheck`：问一下本机正在运行的服务是否就绪（给容器的健康检查用）。

use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::Path,
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use park_backend::{
    config::{Config, DEFAULT_LISTEN},
    db,
    host::{
        catalog::{CatalogHost, CatalogOptions},
        SourceHost,
    },
    http, jobs,
    state::{AppState, Settings},
    tags::TagBook,
    urlpolicy::MediaUrlPolicy,
    vision::{client::HttpModel, Vision},
    web::WebApp,
};
use tokio_util::sync::CancellationToken;

const DATABASE_ATTEMPTS: u32 = 10;
const DATABASE_RETRY: Duration = Duration::from_secs(3);
const STOP_GRACE: Duration = Duration::from_secs(10);
const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            init_logging();
            match run() {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => {
                    tracing::error!("{message}");
                    ExitCode::FAILURE
                }
            }
        }
        ["healthcheck"] => healthcheck(),
        ["--version"] => {
            println!("park-backend {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("用法：park-backend [healthcheck | --version]\n配置全部来自 PARK_BACKEND_* 环境变量。");
            ExitCode::from(2)
        }
    }
}

/// 问本机正在运行的服务是否就绪（`/readyz`）。运行镜像里没有 curl，所以自带一个。
fn healthcheck() -> ExitCode {
    let listen = std::env::var("PARK_BACKEND_LISTEN")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
    let Ok(mut address) = listen.parse::<SocketAddr>() else {
        eprintln!("PARK_BACKEND_LISTEN 的值不对：要写成 地址:端口");
        return ExitCode::FAILURE;
    };
    // 服务监听在“所有地址”上时，从本机回环地址去问。
    if address.ip().is_unspecified() {
        address.set_ip(match address.ip() {
            IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    let ready = || -> std::io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(&address, HEALTHCHECK_TIMEOUT)?;
        stream.set_read_timeout(Some(HEALTHCHECK_TIMEOUT))?;
        stream.set_write_timeout(Some(HEALTHCHECK_TIMEOUT))?;
        stream
            .write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut status_line = [0u8; 12];
        stream.read_exact(&mut status_line)?;
        Ok(&status_line == b"HTTP/1.1 200")
    };
    if matches!(ready(), Ok(true)) {
        ExitCode::SUCCESS
    } else {
        eprintln!("{address} 上的服务没有就绪");
        ExitCode::FAILURE
    }
}

fn init_logging() {
    use tracing_subscriber::{fmt, EnvFilter};
    let filter = std::env::var("PARK_BACKEND_LOG")
        .ok()
        .and_then(|text| EnvFilter::try_new(text).ok())
        .unwrap_or_else(|| EnvFilter::new("info"));
    let json = std::env::var("PARK_BACKEND_LOG_FORMAT").is_ok_and(|format| format == "json");
    // 只有直接输出到终端时才上色；写进文件或日志系统的不带控制字符。
    let builder = fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr);
    if json {
        builder.json().init();
    } else {
        builder.init();
    }
}

fn install_storage_key(data_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let key_file = data_dir.join("source-storage.key");
    if !key_file.try_exists()? {
        let mut pending = tempfile::NamedTempFile::new_in(data_dir)?;
        pending.write_all(&rand::random::<[u8; 32]>())?;
        pending.as_file().sync_all()?;
        if let Err(error) = pending.persist_noclobber(&key_file) {
            if error.error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.error);
            }
        }
        #[cfg(unix)]
        fs::File::open(data_dir)?.sync_all()?;
    }
    let metadata = fs::symlink_metadata(&key_file)?;
    if !metadata.is_file() || metadata.len() != 32 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    park_storage::privacy::install(fs::read(key_file)?)
}

#[tokio::main]
async fn run() -> Result<(), String> {
    let config = Config::from_env().map_err(|error| format!("配置有误：{error}"))?;
    if config.admin_token.is_none() {
        tracing::warn!("没有设置 PARK_BACKEND_ADMIN_TOKEN：管理接口关闭，新源无法准入");
    }

    let pool = connect_database(&config).await?;
    db::migrate(&pool)
        .await
        .map_err(|error| format!("数据库结构迁移失败：{error}"))?;

    install_storage_key(&config.data_dir)
        .map_err(|error| format!("初始化插件存储密钥失败：{error}"))?;
    let options = CatalogOptions {
        data_dir: config.data_dir.clone(),
        sources_dir: config.sources_dir.clone(),
        polyfills: config.polyfills.clone(),
        proxy: config.proxy.clone(),
        adult_confirmed: config.adult_confirmed,
    };
    let (catalog, bundle) = tokio::task::spawn_blocking(move || CatalogHost::open(&options))
        .await
        .map_err(|_| "装载插件运行时的线程意外结束".to_owned())?
        .map_err(|error| format!("装载插件运行时失败：{error}"))?;
    tracing::info!(
        total = bundle.total,
        added = bundle.added.len(),
        updated = bundle.updated.len(),
        failed = bundle.failed.len(),
        "插件包已装载"
    );
    for (key, reason) in &bundle.failed {
        tracing::warn!(source = %key, %reason, "这个插件没有更新成功，继续使用旧版本");
    }
    let catalog = Arc::new(catalog);
    let host: Arc<dyn SourceHost> = catalog.clone();

    let mut tag_book = TagBook::builtin();
    match tag_book.load_packs(&config.tag_packs_dir) {
        Ok(entries) => tracing::info!(
            packs = tag_book.pack_count(),
            entries,
            dir = %config.tag_packs_dir.display(),
            "标签词包已读入"
        ),
        Err(error) => tracing::warn!(
            %error,
            dir = %config.tag_packs_dir.display(),
            "读标签词包失败，只用内置的别名表"
        ),
    }
    let state = AppState::with_tags(
        pool.clone(),
        host,
        MediaUrlPolicy::strict(),
        config.admin_token.as_deref(),
        Settings {
            host_concurrency: config.host_concurrency,
            thumbs_dir: Some(config.data_dir.join("thumbs")),
            thumbs_all: config.thumbs_all,
            thumbs_max_bytes: config.thumbs_max_mb * 1024 * 1024,
            vision_daily_max: config.vision_daily_max,
            ..Settings::default()
        },
        tag_book,
    );
    if let Some(dir) = &config.web_dir {
        let app = WebApp::load(dir).map_err(|error| format!("读取前端页面失败：{error}"))?;
        tracing::info!(files = app.len(), dir = %dir.display(), "前端页面已读入");
        state.set_web(app);
    }
    if let Some(vision) = &config.vision {
        let model = HttpModel::new(&vision.base, &vision.key, config.proxy.clone())
            .map_err(|error| format!("封面识别的模型接不上：{error}"))?;
        tracing::info!(model = %vision.model, "封面识别已打开");
        state.set_vision(Vision::new(Arc::new(model), &vision.model));
    }
    jobs::sync_sources(&state)
        .await
        .map_err(|error| format!("同步插件包到数据库失败：{error}"))?;

    let shutdown = CancellationToken::new();
    let background = tokio::spawn(jobs::run(
        state.clone(),
        jobs::Schedule {
            crawl_interval: config.crawl_interval,
            crawl_pages: config.crawl_pages,
            thumbs_per_round: config.thumbs_per_round,
            vision_per_round: config.vision_per_round,
        },
        shutdown.clone(),
    ));

    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .map_err(|error| format!("监听 {} 失败：{error}", config.listen))?;
    tracing::info!(listen = %config.listen, "后台已启动");
    let served = axum::serve(listener, http::build_router(state))
        .with_graceful_shutdown(stop_signal())
        .await;

    tracing::info!("正在停止");
    shutdown.cancel();
    catalog.shutdown();
    if tokio::time::timeout(STOP_GRACE, background).await.is_err() {
        tracing::warn!("定时任务没有在时限内停下");
    }
    pool.close().await;
    served.map_err(|error| format!("服务意外结束：{error}"))
}

/// 连接数据库。容器编排里数据库可能晚几秒才就绪，这里等一等。
async fn connect_database(config: &Config) -> Result<sqlx::PgPool, String> {
    let mut attempt = 1;
    loop {
        match db::connect(&config.database_url, config.db_connections).await {
            Ok(pool) => return Ok(pool),
            Err(error) if attempt < DATABASE_ATTEMPTS => {
                tracing::warn!(attempt, %error, "数据库还连不上，稍后重试");
                attempt += 1;
                tokio::time::sleep(DATABASE_RETRY).await;
            }
            Err(error) => return Err(format!("连接数据库失败：{error}")),
        }
    }
}

/// 收到 Ctrl-C 或 SIGTERM 时结束。
async fn stop_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = interrupt => {}
        _ = terminate => {}
    }
}
