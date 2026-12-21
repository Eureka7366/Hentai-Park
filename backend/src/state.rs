//! 进程内共享的状态。

use std::{
    collections::HashMap,
    future::Future,
    hash::Hash,
    ops::Deref,
    sync::{Arc, Mutex},
    time::Duration,
};

use sha2::{Digest, Sha256};
use sqlx::PgPool;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

use crate::{
    content_policy::ContentPolicy,
    egress::EgressGate,
    host::{HostError, SourceHost},
    tags::TagBook,
    urlpolicy::MediaUrlPolicy,
    vision::Vision,
    web::WebApp,
};

/// 可调的运行参数。出口检查的上限不在这里，它们是代码常量。
#[derive(Clone, Debug)]
pub struct Settings {
    /// 播放地址缓存的默认有效期。地址本身带有更早的过期时间时以它为准。
    pub play_ttl: Duration,
    /// 同一条内容两次“失效后重新取地址”之间的最短间隔，避免被人拿来刷源站。
    pub recheck_cooldown: Duration,
    /// 单次插件调用的时限。
    pub host_timeout: Duration,
    /// 同时进行的插件调用数。
    pub host_concurrency: usize,
    /// 一次探针检查默认取几个作品作样本。
    pub probe_items: usize,
    /// 分类和常见标签的目录在内存里放多久。
    pub catalog_ttl: Duration,
    /// 封面小图存放的目录；`None` 表示不做小图。
    pub thumbs_dir: Option<std::path::PathBuf>,
    /// 是给所有作品都存小图，还是只给浏览器取不到封面的源存。
    pub thumbs_all: bool,
    /// 封面小图总共最多占多少磁盘。
    pub thumbs_max_bytes: u64,
    /// 封面识别一天最多看几张。
    pub vision_daily_max: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            play_ttl: Duration::from_secs(600),
            recheck_cooldown: Duration::from_secs(30),
            host_timeout: Duration::from_secs(45),
            host_concurrency: 4,
            probe_items: 3,
            catalog_ttl: Duration::from_secs(300),
            thumbs_dir: None,
            thumbs_all: false,
            thumbs_max_bytes: 2 * 1024 * 1024 * 1024,
            vision_daily_max: 1000,
        }
    }
}

pub struct Inner {
    pub db: PgPool,
    pub host: Arc<dyn SourceHost>,
    pub gate: Arc<EgressGate>,
    pub url_policy: MediaUrlPolicy,
    pub content_policy: ContentPolicy,
    pub tags: TagBook,
    pub settings: Settings,
    admin_token_sha256: Option<[u8; 32]>,
    host_permits: Semaphore,
    pub(crate) play_flights: Flights<(i64, String)>,
    pub(crate) open_flights: Flights<(i64, String)>,
    web: std::sync::OnceLock<WebApp>,
    vision: std::sync::OnceLock<Vision>,
    /// 分类和常见标签的目录，按浏览器类别各存一份。
    pub(crate) catalog_cache: Mutex<HashMap<&'static str, (std::time::Instant, serde_json::Value)>>,
}

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

impl Deref for AppState {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub fn new(
        db: PgPool,
        host: Arc<dyn SourceHost>,
        url_policy: MediaUrlPolicy,
        admin_token: Option<&str>,
        settings: Settings,
    ) -> Self {
        Self::with_tags(
            db,
            host,
            url_policy,
            admin_token,
            settings,
            TagBook::builtin(),
        )
    }

    /// 同 [`AppState::new`]，另外带上读好的标签词包。
    pub fn with_tags(
        db: PgPool,
        host: Arc<dyn SourceHost>,
        url_policy: MediaUrlPolicy,
        admin_token: Option<&str>,
        settings: Settings,
        tags: TagBook,
    ) -> Self {
        Self(Arc::new(Inner {
            db,
            host,
            gate: EgressGate::new(),
            url_policy,
            content_policy: ContentPolicy::builtin(),
            tags,
            admin_token_sha256: admin_token
                .filter(|token| !token.is_empty())
                .map(|token| Sha256::digest(token.as_bytes()).into()),
            host_permits: Semaphore::new(settings.host_concurrency.max(1)),
            settings,
            play_flights: Flights::default(),
            open_flights: Flights::default(),
            web: std::sync::OnceLock::new(),
            vision: std::sync::OnceLock::new(),
            catalog_cache: Mutex::default(),
        }))
    }

    /// 管理口令是否正确。没有配置口令时管理接口整体关闭。
    pub fn admin_token_matches(&self, presented: &str) -> bool {
        let Some(expected) = &self.admin_token_sha256 else {
            return false;
        };
        let presented: [u8; 32] = Sha256::digest(presented.as_bytes()).into();
        bool::from(expected.ct_eq(&presented))
    }

    /// 挂上前端页面。只在启动时调用一次；没挂的话后台只有接口。
    pub fn set_web(&self, app: WebApp) {
        let _ = self.web.set(app);
    }

    /// 接上封面识别用的模型。只在启动时调用一次；没接的话不做识别。
    pub fn set_vision(&self, vision: Vision) {
        let _ = self.vision.set(vision);
    }

    pub fn vision(&self) -> Option<&Vision> {
        self.vision.get()
    }

    pub fn web(&self) -> Option<&WebApp> {
        self.web.get()
    }

    pub fn admin_enabled(&self) -> bool {
        self.admin_token_sha256.is_some()
    }

    /// 在阻塞线程里调用插件运行时，并限制同时进行的调用数。
    pub async fn host_call<T, F>(&self, call: F) -> Result<T, HostError>
    where
        T: Send + 'static,
        F: FnOnce(&dyn SourceHost) -> Result<T, HostError> + Send + 'static,
    {
        let _permit = self
            .host_permits
            .acquire()
            .await
            .map_err(|_| HostError::new("CANCELLED", "后台正在停止"))?;
        let host = self.host.clone();
        tokio::task::spawn_blocking(move || call(host.as_ref()))
            .await
            .map_err(|_| HostError::new("CANCELLED", "插件调用被中断"))?
    }
}

/// 同一个键同时只跑一份：后来的请求等前一份结束，再各自检查结果是否已经可用。
pub struct Flights<K> {
    locks: Mutex<HashMap<K, Arc<tokio::sync::Mutex<()>>>>,
}

impl<K> Default for Flights<K> {
    fn default() -> Self {
        Self {
            locks: Mutex::default(),
        }
    }
}

impl<K: Clone + Eq + Hash> Flights<K> {
    pub async fn run<T>(&self, key: K, work: impl Future<Output = T>) -> T {
        let lock = {
            let mut locks = self.locks.lock().unwrap_or_else(|error| error.into_inner());
            locks.entry(key.clone()).or_default().clone()
        };
        let guard = lock.lock().await;
        let output = work.await;
        drop(guard);
        let mut locks = self.locks.lock().unwrap_or_else(|error| error.into_inner());
        // 只剩表里的一份和手里的一份，说明没有人在等，可以清掉。
        if locks
            .get(&key)
            .is_some_and(|entry| Arc::strong_count(entry) <= 2)
        {
            locks.remove(&key);
        }
        output
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.locks.lock().map(|locks| locks.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn flights_serialize_work_per_key_and_clean_up() {
        let flights = Arc::new(Flights::<u32>::default());
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let (flights, running, peak) = (flights.clone(), running.clone(), peak.clone());
            tasks.push(tokio::spawn(async move {
                flights
                    .run(7, async {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await;
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        assert_eq!(flights.len(), 0);
    }
}
