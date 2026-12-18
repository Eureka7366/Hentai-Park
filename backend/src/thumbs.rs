//! 封面小图：浏览器取不到封面的作品，后台取一次封面，缩成一张很小的 JPEG 存在磁盘上，
//! 以后由后台发给用户。
//!
//! 这是后台唯一自己读图片的地方，边界写死在这里：
//!
//! * 只取作品的封面，一张最多读 [`MAX_SOURCE_BYTES`]；读回来的东西必须能解码成静态图片，
//!   视频和音频解不出来，直接作废。
//! * 发出去的永远是重新编码过的 JPEG，宽不超过 [`THUMB_WIDTH`]，大小不超过
//!   [`MAX_THUMB_BYTES`]；原图不落盘，也不会被发出去。
//! * 文件在数据目录里，不进数据库；数据库只记“有没有”和大小。
//! * 一张一张地取，每轮有上限，磁盘用量有上限。

use std::{
    io::Cursor,
    path::{Path, PathBuf},
    time::Duration,
};

use image::{codecs::jpeg::JpegEncoder, ImageReader, Limits};
use tokio_util::sync::CancellationToken;

use crate::{
    host::HostError,
    state::AppState,
    store::{self, items::ItemRow},
};

/// 小图的宽度上限（像素）。列表里一格在手机上约 180 点宽，两倍屏正好。
pub const THUMB_WIDTH: u32 = 360;
/// 很长的图只留这么高。
pub const THUMB_MAX_HEIGHT: u32 = 720;
/// 向源站取一张封面最多读这么多。
pub const MAX_SOURCE_BYTES: usize = 5 * 1024 * 1024;
/// 一张小图的大小上限，远低于出口检查给这一类的 256 KiB。
pub const MAX_THUMB_BYTES: usize = 120 * 1024;
/// 原图的边长上限，防止解压炸弹。
const MAX_SOURCE_SIDE: u32 = 12_000;
const MAX_DECODE_BYTES: u64 = 192 * 1024 * 1024;
const QUALITIES: [u8; 4] = [72, 58, 44, 30];
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// 两张之间歇一下，对源站保持克制。
const PAUSE: Duration = Duration::from_millis(150);
/// 取失败的封面过这么多天再试。
pub const RETRY_DAYS: i32 = 7;

#[derive(Debug, thiserror::Error)]
pub enum ThumbError {
    #[error("没有配置封面小图的目录")]
    Disabled,
    #[error("封面地址不能用")]
    BadAddress,
    #[error("源站返回了 {0}")]
    Status(u16),
    #[error("取回来的不是能用的图片")]
    NotAnImage,
    #[error("压不到上限以内")]
    TooLarge,
    #[error("写文件失败：{0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// 把一张图片缩成小图。输入不是静态图片就失败。
pub fn encode(bytes: &[u8]) -> Result<Vec<u8>, ThumbError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ThumbError::NotAnImage)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| ThumbError::NotAnImage)?;
    if image.width() == 0 || image.height() == 0 {
        return Err(ThumbError::NotAnImage);
    }
    let small = if image.width() > THUMB_WIDTH || image.height() > THUMB_MAX_HEIGHT {
        image.thumbnail(THUMB_WIDTH, THUMB_MAX_HEIGHT)
    } else {
        image
    }
    .to_rgb8();
    for quality in QUALITIES {
        let mut out = Vec::with_capacity(48 * 1024);
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&small)
            .map_err(|_| ThumbError::NotAnImage)?;
        if out.len() <= MAX_THUMB_BYTES {
            return Ok(out);
        }
    }
    Err(ThumbError::TooLarge)
}

/// 一张小图在磁盘上的位置。按编号分 256 个子目录。
pub fn path(dir: &Path, id: i64) -> PathBuf {
    dir.join(format!("{:02x}", id.rem_euclid(256)))
        .join(format!("{id}.jpg"))
}

fn write(dir: &Path, id: i64, bytes: &[u8]) -> std::io::Result<()> {
    let target = path(dir, id);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // 先写临时文件再改名，读的人不会读到半张。
    let temporary = target.with_extension("tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, &target)
}

/// 读一张小图。没有就是 `None`。
pub async fn read(state: &AppState, id: i64) -> Option<Vec<u8>> {
    let dir = state.settings.thumbs_dir.as_deref()?;
    let bytes = tokio::fs::read(path(dir, id)).await.ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_THUMB_BYTES).then_some(bytes)
}

/// 向源站取一次封面，缩成小图，只放在内存里。
async fn fetch_small(state: &AppState, item: &ItemRow) -> Result<Vec<u8>, ThumbError> {
    let url = state
        .url_policy
        .check(&item.cover_url)
        .ok_or(ThumbError::BadAddress)?;
    let source = item.source_key.clone();
    let response = state
        .host_call(move |host| host.fetch_image(&source, &url, MAX_SOURCE_BYTES, FETCH_TIMEOUT))
        .await?;
    if response.status != 200 {
        return Err(ThumbError::Status(response.status));
    }
    tokio::task::spawn_blocking(move || encode(&response.bytes))
        .await
        .map_err(|_| ThumbError::NotAnImage)?
}

/// 给一个作品做小图并存盘，返回小图的字节数。不记结果，由调用方记。
async fn make(state: &AppState, item: &ItemRow) -> Result<usize, ThumbError> {
    let dir = state
        .settings
        .thumbs_dir
        .clone()
        .ok_or(ThumbError::Disabled)?;
    let small = fetch_small(state, item).await?;
    let id = item.id;
    tokio::task::spawn_blocking(move || {
        write(&dir, id, &small)?;
        Ok(small.len())
    })
    .await
    .map_err(|_| ThumbError::NotAnImage)?
}

/// 一张封面的小图，给封面识别用：磁盘上有就用磁盘上的，没有就现取一张，用完即弃。
pub async fn small_cover(state: &AppState, item: &ItemRow) -> Result<Vec<u8>, ThumbError> {
    if item.thumb_state == "ready" {
        if let Some(bytes) = read(state, item.id).await {
            return Ok(bytes);
        }
    }
    fetch_small(state, item).await
}

/// 一轮做小图的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Round {
    pub made: usize,
    pub failed: usize,
    /// 磁盘用量到了上限，这一轮提前停了。
    pub disk_full: bool,
}

/// 做一轮小图：最多 `limit` 张，一张一张来。`source` 为空表示所有已准入的源。
pub async fn round(
    state: &AppState,
    source: Option<&str>,
    limit: usize,
    shutdown: &CancellationToken,
) -> Result<Round, ThumbError> {
    if state.settings.thumbs_dir.is_none() {
        return Err(ThumbError::Disabled);
    }
    let mut round = Round::default();
    let mut used = store::items::thumb_total_bytes(&state.db).await?.max(0) as u64;
    if used >= state.settings.thumbs_max_bytes {
        round.disk_full = true;
        return Ok(round);
    }
    let targets = store::items::thumb_targets(
        &state.db,
        source,
        state.settings.thumbs_all,
        RETRY_DAYS,
        limit.min(10_000) as i64,
    )
    .await?;
    for (index, item) in targets.iter().enumerate() {
        if shutdown.is_cancelled() {
            break;
        }
        if used >= state.settings.thumbs_max_bytes {
            round.disk_full = true;
            break;
        }
        if index > 0 {
            tokio::time::sleep(PAUSE).await;
        }
        match make(state, item).await {
            Ok(bytes) => {
                store::items::set_thumb(&state.db, item.id, Some(bytes)).await?;
                used += bytes as u64;
                round.made += 1;
            }
            Err(ThumbError::Database(error)) => return Err(error.into()),
            Err(ThumbError::Disabled) => return Err(ThumbError::Disabled),
            Err(error) => {
                tracing::debug!(source = %item.source_key, item = item.id, %error, "封面小图没做成");
                store::items::set_thumb(&state.db, item.id, None).await?;
                round.failed += 1;
            }
        }
    }
    Ok(round)
}

/// 清掉不再需要的小图：源已经不是准入状态，或者作品没有封面了。
pub async fn release_stale(state: &AppState) -> Result<usize, ThumbError> {
    let Some(dir) = state.settings.thumbs_dir.clone() else {
        return Ok(0);
    };
    let ids = store::items::release_stale_thumbs(&state.db, 5000).await?;
    let count = ids.len();
    if count > 0 {
        tokio::task::spawn_blocking(move || {
            for id in ids {
                let _ = std::fs::remove_file(path(&dir, id));
            }
        })
        .await
        .ok();
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = RgbImage::from_fn(width, height, |x, y| {
            Rgb([
                (x * 7 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x + y) % 256) as u8,
            ])
        });
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn large_pictures_become_small_jpegs() {
        let small = encode(&png(1600, 2400)).unwrap();
        assert!(small.starts_with(&[0xFF, 0xD8, 0xFF]), "不是 JPEG");
        assert!(small.len() <= MAX_THUMB_BYTES, "{} 字节", small.len());
        let decoded = image::load_from_memory(&small).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (360, 540));
    }

    #[test]
    fn very_tall_pictures_are_bounded_and_small_ones_keep_their_size() {
        let tall = image::load_from_memory(&encode(&png(800, 8000)).unwrap()).unwrap();
        assert!(tall.height() <= THUMB_MAX_HEIGHT && tall.width() <= THUMB_WIDTH);
        let tiny = image::load_from_memory(&encode(&png(120, 90)).unwrap()).unwrap();
        assert_eq!((tiny.width(), tiny.height()), (120, 90));
    }

    #[test]
    fn anything_that_is_not_a_picture_is_refused() {
        let mut mp4 = vec![0, 0, 0, 0x20];
        mp4.extend_from_slice(b"ftypisom\0\0\x02\0isomiso2avc1mp41");
        mp4.resize(4096, 0);
        for bytes in [
            mp4,
            b"<html><body>403</body></html>".to_vec(),
            b"ID3\x04\0\0\0\0\0\0".to_vec(),
            Vec::new(),
            png(64, 64)[..40].to_vec(),
        ] {
            assert!(matches!(encode(&bytes), Err(ThumbError::NotAnImage)));
        }
    }

    #[test]
    fn files_are_spread_over_subdirectories() {
        let dir = Path::new("/data/thumbs");
        assert_eq!(path(dir, 513), Path::new("/data/thumbs/01/513.jpg"));
        assert_eq!(path(dir, 255), Path::new("/data/thumbs/ff/255.jpg"));
    }
}
