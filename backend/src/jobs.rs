//! 后台自己定时做的事：同步插件包、按间隔抓取、补封面小图、清理过期的播放地址和抓取记录。

use std::time::Duration;

use tokio::time::{interval_at, Instant, Interval, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::{
    crawl,
    host::HostError,
    state::AppState,
    store::{self, sources::SyncReport},
    thumbs, vision,
};

const PURGE_INTERVAL: Duration = Duration::from_secs(600);
/// 启动后过这么久才开始第一轮抓取，让服务先稳定下来。
const FIRST_CRAWL_DELAY: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// 把插件包里的源同步进数据库。新源默认待定；被移出插件包或不再符合收录范围的已准入源立即停用。
pub async fn sync_sources(state: &AppState) -> Result<SyncReport, JobError> {
    let sources = state.host_call(|host| host.sources()).await?;
    let report = store::sources::sync(&state.db, &sources).await?;
    tracing::info!(
        total = report.total,
        added = report.added.len(),
        changed = report.changed.len(),
        missing = report.missing.len(),
        suspended = report.suspended.len(),
        "插件包已同步"
    );
    if !report.suspended.is_empty() {
        tracing::warn!(sources = ?report.suspended, "这些已准入的源被停用：插件被移除或不再符合收录范围");
    }
    if !report.changed.is_empty() {
        tracing::warn!(sources = ?report.changed, "这些源的插件更新了，需要重新做直连检查");
    }
    Ok(report)
}

/// 一轮定时抓取的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CrawlRound {
    pub succeeded: usize,
    pub failed: usize,
}

/// 逐个抓取打开了定时抓取的源。一个一个来，不并发，对源站保持克制。
pub async fn crawl_round(state: &AppState, pages: u32, shutdown: &CancellationToken) -> CrawlRound {
    let targets = match store::sources::crawl_targets(&state.db).await {
        Ok(targets) => targets,
        Err(error) => {
            tracing::error!(%error, "读取抓取名单失败");
            return CrawlRound::default();
        }
    };
    let mut round = CrawlRound::default();
    for key in targets {
        if shutdown.is_cancelled() {
            break;
        }
        match crawl::crawl_source(state, &key, pages).await {
            Ok(outcome) => {
                round.succeeded += 1;
                tracing::info!(
                    source = %key,
                    seen = outcome.seen,
                    added = outcome.added,
                    filtered = outcome.filtered,
                    "抓取完成"
                );
            }
            Err(error) => {
                round.failed += 1;
                tracing::warn!(source = %key, %error, "抓取失败");
            }
        }
    }
    round
}

/// 一轮清理：过期的播放地址，和超过保留期的抓取记录。
pub async fn purge_round(state: &AppState) {
    match store::play::purge_expired(&state.db).await {
        Ok(0) => {}
        Ok(rows) => tracing::debug!(rows, "清理了过期的播放地址"),
        Err(error) => tracing::warn!(%error, "清理过期的播放地址失败"),
    }
    match store::open::purge_expired(&state.db).await {
        Ok(0) => {}
        Ok(rows) => tracing::debug!(rows, "清理了过期的详情和图片地址缓存"),
        Err(error) => tracing::warn!(%error, "清理详情和图片地址缓存失败"),
    }
    match thumbs::release_stale(state).await {
        Ok(0) => {}
        Ok(files) => tracing::debug!(files, "清掉了不再需要的封面小图"),
        Err(error) => tracing::warn!(%error, "清理封面小图失败"),
    }
    match store::items::expire_hot_ranks(&state.db, store::items::HOT_RANK_DAYS).await {
        Ok(0) => {}
        Ok(rows) => tracing::debug!(rows, "清掉了过期的热门榜名次"),
        Err(error) => tracing::warn!(%error, "清理热门榜名次失败"),
    }
    match store::items::purge_crawl_log(&state.db, store::items::CRAWL_LOG_DAYS).await {
        Ok(0) => {}
        Ok(rows) => tracing::debug!(rows, "清理了过期的抓取记录"),
        Err(error) => tracing::warn!(%error, "清理过期的抓取记录失败"),
    }
}

/// 给刚抓到的作品补封面小图。没有配置小图目录或者上限为 0 时什么都不做。
pub async fn thumb_round(state: &AppState, limit: usize, shutdown: &CancellationToken) {
    if limit == 0 || state.settings.thumbs_dir.is_none() {
        return;
    }
    match thumbs::round(state, None, limit, shutdown).await {
        Ok(round) if round.made + round.failed > 0 || round.disk_full => tracing::info!(
            made = round.made,
            failed = round.failed,
            disk_full = round.disk_full,
            "一轮封面小图结束"
        ),
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "做封面小图失败"),
    }
}

/// 让模型看一批还没看过的封面。没有配置模型或者上限为 0 时什么都不做。
pub async fn vision_round(state: &AppState, limit: usize, shutdown: &CancellationToken) {
    if limit == 0 || state.vision().is_none() {
        return;
    }
    match vision::round(state, None, limit, shutdown).await {
        Ok(round) if round.done + round.failed > 0 || round.outage => tracing::info!(
            done = round.done,
            flagged = round.flagged,
            failed = round.failed,
            daily_limit = round.daily_limit,
            outage = round.outage,
            "一轮封面识别结束"
        ),
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "封面识别失败"),
    }
}

/// 定时任务的安排。
#[derive(Clone, Copy, Debug)]
pub struct Schedule {
    /// 两轮抓取之间的间隔；`None` 表示不定时抓取。
    pub crawl_interval: Option<Duration>,
    pub crawl_pages: u32,
    /// 每轮抓取之后最多做几张封面小图；0 表示不做。
    pub thumbs_per_round: usize,
    /// 每轮抓取之后最多让模型看几张封面；0 表示不做。
    pub vision_per_round: usize,
}

/// 定时任务的主循环，直到收到停止信号。
pub async fn run(state: AppState, schedule: Schedule, shutdown: CancellationToken) {
    let mut purge = interval_at(Instant::now() + PURGE_INTERVAL, PURGE_INTERVAL);
    purge.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut crawl = schedule.crawl_interval.map(|every| {
        let mut interval = interval_at(Instant::now() + FIRST_CRAWL_DELAY, every);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        interval
    });
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = purge.tick() => purge_round(&state).await,
            _ = tick(&mut crawl) => {
                let round = crawl_round(&state, schedule.crawl_pages, &shutdown).await;
                tracing::info!(succeeded = round.succeeded, failed = round.failed, "一轮定时抓取结束");
                thumb_round(&state, schedule.thumbs_per_round, &shutdown).await;
                vision_round(&state, schedule.vision_per_round, &shutdown).await;
            }
        }
    }
}

async fn tick(interval: &mut Option<Interval>) {
    match interval {
        Some(interval) => {
            interval.tick().await;
        }
        None => std::future::pending().await,
    }
}
