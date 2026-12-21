//! 把正式入口（`park-backend` 可执行文件）真的跑起来：读环境变量、迁移数据库、装载插件包、
//! 对外服务，收到停止信号后干净退出。其他测试都是在进程内组装应用，碰不到这条路径。
//!
//! 需要数据库（`PARK_BACKEND_TEST_DATABASE_URL`）。设置了 `PARK_BACKEND_TEST_POLYFILLS` 时装载
//! 仓库里真实的插件包，否则用一个空的插件包。全程不访问网络：定时抓取是关着的。

#![cfg(unix)]

use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use park_backend::{host::catalog::api_version, testing::TestDb};
use serde_json::{json, Value};

const BINARY: &str = env!("CARGO_BIN_EXE_park-backend");
const ADMIN_TOKEN: &str = "entry-test-admin-token-0123456789";
const START_TIMEOUT: Duration = Duration::from_secs(180);
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// 测试中途失败时也要把子进程收掉。
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("不是 JSON：{:?}", self.body))
    }
}

/// 发一个最朴素的 HTTP/1.1 请求。连不上时返回 `None`。
fn get(port: u16, path: &str, headers: &[(&str, &str)]) -> Option<Reply> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .ok()?;
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n")?;
    let head = head.to_ascii_lowercase();
    assert!(
        !head.contains("transfer-encoding"),
        "响应都是整块发出的，不应当分块：{head}"
    );
    Some(Reply {
        status: head.split_whitespace().nth(1)?.parse().ok()?,
        head,
        body: body.to_owned(),
    })
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// 插件包目录、垫片文件和包里的插件数量。
fn bundle(scratch: &Path) -> (PathBuf, PathBuf, usize) {
    match std::env::var("PARK_BACKEND_TEST_POLYFILLS") {
        Ok(polyfills) if !polyfills.is_empty() => {
            let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/sources");
            let index: Value =
                serde_json::from_slice(&fs::read(sources.join("index.json")).unwrap()).unwrap();
            let count = index["sources"].as_array().unwrap().len();
            (sources, PathBuf::from(polyfills), count)
        }
        _ => {
            if std::env::var("PARK_BACKEND_REQUIRE_RUNTIME").is_ok_and(|value| value == "1") {
                panic!("PARK_BACKEND_REQUIRE_RUNTIME=1，但没有设置 PARK_BACKEND_TEST_POLYFILLS");
            }
            let sources = scratch.join("sources");
            fs::create_dir_all(&sources).unwrap();
            fs::write(
                sources.join("index.json"),
                json!({"apiVersion": api_version(), "sources": []}).to_string(),
            )
            .unwrap();
            let polyfills = scratch.join("park_polyfills.js");
            fs::write(&polyfills, "").unwrap();
            (sources, polyfills, 0)
        }
    }
}

fn run_entry(database_url: &str) {
    let scratch = tempfile::tempdir().unwrap();
    let (sources, polyfills, bundled) = bundle(scratch.path());
    let log_path = scratch.path().join("stderr.log");
    let port = free_port();
    let child = Command::new(BINARY)
        .env_clear()
        .env("PARK_BACKEND_LISTEN", format!("127.0.0.1:{port}"))
        .env("PARK_BACKEND_DATABASE_URL", database_url)
        .env("PARK_BACKEND_DATA_DIR", scratch.path().join("data"))
        .env("PARK_BACKEND_SOURCES_DIR", &sources)
        .env("PARK_BACKEND_POLYFILLS", &polyfills)
        .env("PARK_BACKEND_ADMIN_TOKEN", ADMIN_TOKEN)
        // 关掉定时抓取：这条测试不访问任何源站。
        .env("PARK_BACKEND_CRAWL_INTERVAL_SECS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log_path).unwrap())
        .spawn()
        .expect("启动 park-backend");
    let mut running = Running(child);
    let log = || fs::read_to_string(&log_path).unwrap_or_default();

    let started = Instant::now();
    loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            panic!("后台没有启动成功就退出了（{status}）：\n{}", log());
        }
        if get(port, "/readyz", &[]).is_some_and(|reply| reply.status == 200) {
            break;
        }
        assert!(
            started.elapsed() < START_TIMEOUT,
            "后台迟迟没有就绪：\n{}",
            log()
        );
        std::thread::sleep(Duration::from_millis(250));
    }

    let health = get(port, "/healthz", &[]).unwrap();
    assert_eq!(health.status, 200);
    assert_eq!(health.json()["status"], "ok");

    // 没有准入任何源：推荐流是空的，但接口是通的。
    let feed = get(port, "/api/v1/feed?client=ios", &[]).unwrap();
    assert_eq!(feed.status, 200, "{}", feed.body);
    assert_eq!(feed.json()["items"], json!([]));

    // 管理接口要口令；包里的插件全部登记为“待检查”，一个也不会自动准入。
    assert_eq!(get(port, "/api/v1/admin/summary", &[]).unwrap().status, 401);
    let bearer = format!("Bearer {ADMIN_TOKEN}");
    let summary = get(
        port,
        "/api/v1/admin/summary",
        &[("Authorization", bearer.as_str())],
    )
    .unwrap();
    assert_eq!(summary.status, 200, "{}", summary.body);
    let summary = summary.json();
    assert_eq!(summary["sources"]["present"], bundled);
    if bundled > 0 {
        assert_eq!(
            summary["sources"]["by_status"],
            json!({ "pending": bundled })
        );
    }
    assert_eq!(summary["items"]["total"], 0);

    // 断点续传的请求得到的是完整的小文件，不是 206，并且明说不支持分段。
    let ranged = get(port, "/probe/probe.js", &[("Range", "bytes=0-99")]).unwrap();
    assert_eq!(ranged.status, 200);
    assert!(ranged.body.len() > 100, "应当是完整的文件");
    assert!(!ranged.head.contains("content-range"), "{}", ranged.head);
    assert!(
        ranged.head.contains("accept-ranges: none"),
        "{}",
        ranged.head
    );

    let egress = get(
        port,
        "/api/v1/admin/egress",
        &[("Authorization", bearer.as_str())],
    )
    .unwrap()
    .json();
    assert_eq!(egress["violations_total"], 0, "{egress}");

    // 自带的健康检查：服务在跑时成功。容器里服务监听“所有地址”，检查从回环地址去问。
    assert_eq!(healthcheck(&format!("127.0.0.1:{port}")), Some(0));
    assert_eq!(healthcheck(&format!("0.0.0.0:{port}")), Some(0));

    // 停止信号：在时限内以 0 退出，不能 panic。
    let pid = running.0.id().to_string();
    assert!(Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap()
        .success());
    let asked = Instant::now();
    let status = loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            asked.elapsed() < STOP_TIMEOUT,
            "收到停止信号后没有退出：\n{}",
            log()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let log = log();
    assert_eq!(status.code(), Some(0), "退出状态不对：\n{log}");
    assert!(!log.contains("panicked"), "停机时 panic 了：\n{log}");
    assert!(get(port, "/healthz", &[]).is_none(), "退出后端口应当已关闭");
    assert_eq!(healthcheck(&format!("127.0.0.1:{port}")), Some(1));
}

/// 运行 `park-backend healthcheck`，返回退出码。
fn healthcheck(listen: &str) -> Option<i32> {
    Command::new(BINARY)
        .arg("healthcheck")
        .env_clear()
        .env("PARK_BACKEND_LISTEN", listen)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .code()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_entry_starts_serves_and_stops_cleanly() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    let url = db.url().to_owned();
    tokio::task::spawn_blocking(move || run_entry(&url))
        .await
        .unwrap();
}

/// 配置不对时不启动，并把缺的是什么说清楚。
#[test]
fn bad_configuration_is_refused_with_a_reason() {
    let run = |pairs: &[(&str, &str)]| {
        let output = Command::new(BINARY)
            .env_clear()
            .envs(pairs.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };

    let (code, log) = run(&[]);
    assert_eq!(code, Some(1), "{log}");
    assert!(log.contains("PARK_BACKEND_DATABASE_URL"), "{log}");

    let (code, log) = run(&[
        (
            "PARK_BACKEND_DATABASE_URL",
            "postgres://park@127.0.0.1/park",
        ),
        ("PARK_BACKEND_POLYFILLS", "park_polyfills.js"),
        ("PARK_BACKEND_ADMIN_TOKEN", "too-short"),
    ]);
    assert_eq!(code, Some(1), "{log}");
    assert!(log.contains("PARK_BACKEND_ADMIN_TOKEN"), "{log}");
    // 口令本身不进日志。
    assert!(!log.contains("too-short"), "{log}");

    // 不认识的参数：说明用法，不启动。
    let output = Command::new(BINARY)
        .arg("--serve-media")
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("healthcheck"));
}
