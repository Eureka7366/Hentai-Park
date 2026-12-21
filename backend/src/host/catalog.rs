//! 用仓库的插件运行时（`park-runtime`）装载并调用站点插件。
//!
//! 插件包来自仓库的 `assets/sources/`。启动时把它同步进运行时的数据目录：
//! 新插件登记，内容变了的按运行时的安装流程更新，保留各站点已有的状态。
//! 所有网络请求都经过 `park-net`：只走 HTTPS 公网地址，单个响应不超过 16 MiB，
//! 这些限制由运行时保证。

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use http::{HeaderMap, HeaderName, HeaderValue, Method};
use park_net::{Purpose, Request, Sessions, Transport};
use park_runtime::{Invocation, SourceCatalog};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{unwrap_reply, HostError, ImageResponse, SourceDescriptor, SourceHost, TextResponse};

/// 仓库本体的版本，用来核对插件的 `minAppVersion`。
pub const APP_VERSION: &str = env!("PARK_APP_VERSION");
const PUBLIC_CONTRACT: &str = include_str!("../../../assets/public-contract.json");
const SYNC_TIMEOUT: Duration = Duration::from_secs(300);

/// 插件协议的版本号，取自仓库的公共契约。
pub fn api_version() -> u64 {
    serde_json::from_str::<Value>(PUBLIC_CONTRACT)
        .ok()
        .and_then(|contract| contract["sourceProtocol"]["apiVersion"].as_u64())
        .expect("assets/public-contract.json 缺少 sourceProtocol.apiVersion")
}

#[derive(Clone, Debug)]
pub struct CatalogOptions {
    /// 运行时的数据目录：登记表、各站点状态和会话都在这里。
    pub data_dir: PathBuf,
    /// 插件包目录，即仓库的 `assets/sources`。
    pub sources_dir: PathBuf,
    /// 运行时垫片文件，由 `clients/web/scripts/build-polyfills.mjs` 生成。
    pub polyfills: PathBuf,
    /// 插件访问源站时使用的上游代理。
    pub proxy: Option<Url>,
    /// 运营方确认这是面向成年人的内部服务。声明了访问确认的站点需要它才能自动确认。
    pub adult_confirmed: bool,
}

/// 同步插件包的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundleReport {
    pub total: usize,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub failed: Vec<(String, String)>,
}

pub struct CatalogHost {
    catalog: SourceCatalog,
    sessions: Arc<Sessions>,
    transport: Arc<Transport>,
    bundled: BTreeSet<String>,
    /// 各插件的清单摘要。插件包只在启动时装载，所以读一次就够。
    descriptors: Vec<SourceDescriptor>,
    cancel: CancellationToken,
    /// 读清单文本用的网络运行时。只在析构时取走，见 `Drop`。
    io: Mutex<Option<tokio::runtime::Runtime>>,
}

impl CatalogHost {
    /// 打开数据目录并同步插件包。会阻塞。
    pub fn open(options: &CatalogOptions) -> Result<(Self, BundleReport), HostError> {
        let root = options.data_dir.join("park");
        fs::create_dir_all(&root).map_err(|error| storage("创建数据目录", &error))?;
        if options.adult_confirmed {
            confirm_adult(&root)?;
        }
        let polyfills = fs::read_to_string(&options.polyfills)
            .map_err(|error| storage("读取运行时垫片文件", &error))?;
        let sessions = Arc::new(Sessions::new(&root));
        let transport = Arc::new(
            Transport::with_system_trust(options.proxy.clone(), Vec::new())
                .map_err(|error| HostError::new("NETWORK", format!("初始化网络失败：{error}")))?,
        );
        let catalog = SourceCatalog::new(&root, polyfills, sessions.clone(), transport.clone());
        let io = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| storage("初始化网络运行时", &error))?;
        let mut host = Self {
            catalog,
            sessions,
            transport,
            bundled: BTreeSet::new(),
            descriptors: Vec::new(),
            cancel: CancellationToken::new(),
            io: Mutex::new(Some(io)),
        };
        let report = host.sync_bundle(&options.sources_dir)?;
        host.descriptors = host.read_descriptors()?;
        Ok((host, report))
    }

    /// 停止正在进行和之后的插件调用。
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }

    fn sync_bundle(&mut self, directory: &Path) -> Result<BundleReport, HostError> {
        let index: Value = serde_json::from_slice(
            &fs::read(directory.join("index.json"))
                .map_err(|error| storage("读取插件包的 index.json", &error))?,
        )
        .map_err(|_| HostError::new("CONFIG", "插件包的 index.json 不是合法的 JSON"))?;
        if index["apiVersion"].as_u64() != Some(api_version()) {
            return Err(HostError::new(
                "UNSUPPORTED",
                "插件包的协议版本与后台内置的运行时不一致",
            ));
        }
        let entries = index["sources"]
            .as_array()
            .ok_or_else(|| HostError::new("CONFIG", "插件包的 index.json 缺少 sources"))?;
        let call = Invocation::child(SYNC_TIMEOUT, &self.cancel);
        let before = self.registered(&call)?;
        self.catalog
            .seed(&index, |name| fs::read(directory.join(name)).ok(), &call)
            .map_err(runtime_error)?;
        let after = self.registered(&call)?;

        let mut report = BundleReport {
            total: entries.len(),
            ..BundleReport::default()
        };
        for entry in entries {
            let Some(key) = entry["key"].as_str() else {
                continue;
            };
            self.bundled.insert(key.to_owned());
            if !before.iter().any(|(known, _)| known == key) {
                if after.iter().any(|(known, _)| known == key) {
                    report.added.push(key.to_owned());
                }
                continue;
            }
            let Ok(bytes) = fs::read(directory.join(format!("{key}.js"))) else {
                report
                    .failed
                    .push((key.to_owned(), "插件文件读不到".to_owned()));
                continue;
            };
            let digest = hex::encode(Sha256::digest(&bytes));
            let unchanged = before
                .iter()
                .any(|(known, sha256)| known == key && sha256.eq_ignore_ascii_case(&digest));
            if unchanged {
                continue;
            }
            match self.update(key, bytes, &call) {
                Ok(()) => report.updated.push(key.to_owned()),
                Err(error) => report.failed.push((key.to_owned(), error.to_string())),
            }
        }
        Ok(report)
    }

    fn registered(&self, call: &Invocation) -> Result<Vec<(String, String)>, HostError> {
        let registry = self.catalog.management(call).map_err(runtime_error)?;
        Ok(registry["sources"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        Some((
                            row["key"].as_str()?.to_owned(),
                            row["sha256"].as_str().unwrap_or_default().to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// 插件内容变了：走运行时自己的预览和安装流程，站点状态得以保留。
    fn update(&self, key: &str, bytes: Vec<u8>, call: &Invocation) -> Result<(), HostError> {
        let preview = self
            .catalog
            .preview(
                bytes,
                String::new(),
                None,
                api_version(),
                APP_VERSION,
                call.clone(),
            )
            .map_err(runtime_error)?;
        if preview.manifest["key"] != key {
            return Err(HostError::new(
                "CONFIG",
                "插件文件名与其中声明的 key 不一致",
            ));
        }
        self.catalog
            .install(&preview, "builtin", None, call.clone())
            .map_err(runtime_error)
    }
}

impl CatalogHost {
    /// 读出插件包里每个插件的清单。读不出来的插件跳过并记日志。
    fn read_descriptors(&self) -> Result<Vec<SourceDescriptor>, HostError> {
        let mut sources = Vec::new();
        for entry in self.catalog.installed().map_err(runtime_error)? {
            if !self.bundled.contains(&entry.key) {
                continue;
            }
            let call = Invocation::child(SYNC_TIMEOUT, &self.cancel);
            match self.catalog.manifest_with_digest(&entry.key, call) {
                Ok((manifest, digest)) => {
                    let sha256 = if entry.sha256.is_empty() {
                        digest
                    } else {
                        entry.sha256
                    };
                    if let Some(source) = SourceDescriptor::from_manifest(&manifest, &sha256) {
                        sources.push(source);
                    }
                }
                Err(error) => {
                    tracing::warn!(source = %entry.key, %error, "插件清单读取失败，跳过");
                }
            }
        }
        Ok(sources)
    }
}

impl Drop for CatalogHost {
    /// 最后一个引用可能在异步任务里被释放（停机时就是这样）。网络运行时默认的析构会等它的线程收尾，
    /// 在异步上下文里会直接 panic；这里先让进行中的调用停下，再用不等待的方式关掉它。
    fn drop(&mut self) {
        self.cancel.cancel();
        let slot = match self.io.get_mut() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(runtime) = slot.take() {
            runtime.shutdown_background();
        }
    }
}

impl SourceHost for CatalogHost {
    fn sources(&self) -> Result<Vec<SourceDescriptor>, HostError> {
        Ok(self.descriptors.clone())
    }

    fn invoke(
        &self,
        source: &str,
        method: &str,
        args: &[Value],
        timeout: Duration,
    ) -> Result<Value, HostError> {
        if !self.bundled.contains(source) {
            return Err(HostError::new("CONFIG", "没有这个源"));
        }
        let call = Invocation::child(timeout, &self.cancel).with_native_browser_reads();
        let invoke = |name: &str, params: &[Value]| {
            let (_, reply) = self
                .catalog
                .invoke(source, name, params, call.clone())
                .map_err(runtime_error)?;
            unwrap_reply(reply)
        };
        let mut value = invoke(method, args)?;
        if method == "detail"
            && value["voiceRoot"]["type"] == "directory"
            && value["chapters"].is_null()
        {
            if let Some(root) = args.first().and_then(Value::as_str) {
                let tracks = voice_tracks(root, |dir| {
                    invoke(
                        "voiceDirectory",
                        &[json!(root), json!(dir), json!({"page":1})],
                    )
                });
                if !tracks.is_empty() {
                    value["chapters"] = Value::Array(tracks);
                }
            }
        }
        Ok(value)
    }

    fn fetch_text(
        &self,
        source: &str,
        url: &Url,
        headers: &[(String, String)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<TextResponse, HostError> {
        let response = self.get(source, url, headers, max_bytes, timeout)?;
        let text = String::from_utf8(response.body.to_vec())
            .map_err(|_| HostError::new("PARSE", "响应不是文本"))?;
        Ok(TextResponse {
            status: response.status.as_u16(),
            content_type: content_type(&response.headers),
            text,
            url: response.url,
        })
    }

    fn fetch_image(
        &self,
        source: &str,
        url: &Url,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<ImageResponse, HostError> {
        let headers = self
            .descriptors
            .iter()
            .find(|descriptor| descriptor.key == source)
            .map(|descriptor| descriptor.image_headers.clone())
            .ok_or_else(|| HostError::new("CONFIG", "没有这个源"))?;
        let response = self.get(source, url, &headers, max_bytes, timeout)?;
        Ok(ImageResponse {
            status: response.status.as_u16(),
            content_type: content_type(&response.headers),
            bytes: response.body.to_vec(),
        })
    }
}

impl CatalogHost {
    /// 向源站发一个 GET，读回不超过 `max_bytes` 的响应。后台自己向源站取东西只有这一个口子，
    /// 用它的只有上面两个方法：读播放清单文本，和取封面图。
    fn get(
        &self,
        source: &str,
        url: &Url,
        headers: &[(String, String)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<park_net::Response, HostError> {
        let session = self
            .sessions
            .partition(source, Purpose::ExternalImage)
            .map_err(net_error)?;
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| HostError::new("CONFIG", "请求头名字不合法"))?;
            let value = HeaderValue::from_str(value)
                .map_err(|_| HostError::new("CONFIG", "请求头的值不合法"))?;
            map.insert(name, value);
        }
        let request = Request {
            url: url.clone(),
            method: Method::GET,
            headers: map,
            body: None,
            connect_address: None,
            follow_redirects: true,
        };
        let unavailable = || HostError::new("STORAGE", "网络运行时不可用");
        let io = self.io.lock().map_err(|_| unavailable())?;
        io.as_ref()
            .ok_or_else(unavailable)?
            .block_on(self.transport.execute(
                &session,
                &[],
                request,
                max_bytes,
                timeout,
                &self.cancel,
            ))
            .map_err(net_error)
    }
}

fn content_type(headers: &HeaderMap) -> String {
    headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

fn confirm_adult(root: &Path) -> Result<(), HostError> {
    let path = root.join("settings.json");
    let mut settings = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if settings["adultConfirmed"] == true {
        return Ok(());
    }
    settings["adultConfirmed"] = json!(true);
    fs::write(&path, settings.to_string()).map_err(|error| storage("写入 settings.json", &error))
}

fn storage(what: &str, error: &dyn std::fmt::Display) -> HostError {
    HostError::new("STORAGE", format!("{what}失败：{error}"))
}

fn runtime_error(error: park_runtime::Error) -> HostError {
    HostError::new(error.to_string(), "插件运行时返回错误")
}

fn net_error(error: park_net::Error) -> HostError {
    HostError::new(
        park_runtime::Error::from(error).to_string(),
        format!("网络请求失败：{error}"),
    )
}

/// 浏览有限数量的目录，和详情请求共用超时，避免把文件夹当成音频线路。
fn voice_tracks(root: &str, mut list: impl FnMut(&str) -> Result<Value, HostError>) -> Vec<Value> {
    let mut dirs = std::collections::VecDeque::from([root.to_owned()]);
    let mut tracks = Vec::new();
    let mut seen = BTreeSet::new();
    for _ in 0..6 {
        let Some(dir) = dirs.pop_front() else { break };
        let Ok(page) = list(&dir) else { continue };
        for item in page["items"].as_array().into_iter().flatten().take(100) {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            if !id.starts_with(&format!("{dir}/"))
                || id.chars().count() > crate::open::MAX_EPISODE_CHARS
                || !seen.insert(id.to_owned())
            {
                continue;
            }
            match item["type"].as_str() {
                Some("directory") => dirs.push_back(id.to_owned()),
                Some("audio" | "video") => tracks.push(json!({"id":id,"title":item["name"]})),
                _ => {}
            }
        }
        if !tracks.is_empty() {
            break;
        }
    }
    tracks
}

#[test]
fn archive_keeps_long_encoded_track_ids() {
    let root = "%E4%B8%AD".repeat(30);
    let track = format!("{root}/t/001");
    let tracks = voice_tracks(&root, |_| {
        Ok(json!({"items":[{"type":"audio","id":track}]}))
    });
    assert_eq!(tracks[0]["id"], track);
}

#[test]
fn archive_selects_nested_playable_media_only() {
    let tracks = voice_tracks("/work", |dir| {
        Ok(if dir == "/work" {
            json!({"items":[{"id":"/work/disc","type":"directory"},{"id":"/other/file","type":"audio"}]})
        } else {
            json!({"items":[{"id":"/work/disc/1.mp3","type":"audio","name":"Track"},{"id":"/work/disc/video.mp4","type":"video","name":"Video"},{"id":"/work/disc/img.jpg","type":"image"}]})
        })
    });
    assert_eq!(
        tracks,
        vec![
            json!({"id":"/work/disc/1.mp3","title":"Track"}),
            json!({"id":"/work/disc/video.mp4","title":"Video"})
        ]
    );
}
