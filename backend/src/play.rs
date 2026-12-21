//! 播放地址：向插件取，存进所有人共用的缓存，交给跳转入口。
//!
//! 后台在这条路上只经手地址。播放器拿到的永远是一条跳转，之后的每一个字节
//! 都由浏览器直接向源站取。

use std::time::Duration;

use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::{
    host::HostError,
    model::Format,
    state::AppState,
    store::{
        self,
        items::ItemRow,
        play::{PlayLine, PlayRow},
    },
    urlpolicy::MediaUrlPolicy,
};

/// 没有指定分集时在缓存里用的键。
pub const DEFAULT_EPISODE: &str = "";
const MAX_LINES: usize = 16;
/// 缓存行在到期前这么久就不再使用，留出跳转和起播的时间。
const EXPIRY_MARGIN: Duration = Duration::from_secs(5);
const MIN_TTL: Duration = Duration::from_secs(15);
/// 地址自带的过期时间再提前这么久，避免播到一半地址失效。
const SIGNED_URL_MARGIN: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum PlayError {
    #[error("这条内容没有可以交给浏览器直连的播放地址")]
    NoLines,
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub lines: Vec<PlayLine>,
    pub resolved_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    /// 这次调用是否真的去问了源站（否则来自缓存）。
    pub fresh: bool,
}

impl From<PlayRow> for Resolved {
    fn from(row: PlayRow) -> Self {
        Self {
            lines: row.lines.0,
            resolved_at: row.resolved_at,
            expires_at: row.expires_at,
            fresh: false,
        }
    }
}

/// 失效上报后的处理结果。
#[derive(Clone, Debug)]
pub enum Recheck {
    /// 地址是刚取的，不重复打扰源站。
    TooSoon,
    /// 已经重新取了地址。
    Refreshed(Resolved),
}

/// 取一条内容的播放地址：缓存有效就用缓存，否则向源站取一次。
/// 同一条内容同时只取一次，其余请求等它的结果。
pub async fn resolve(
    state: &AppState,
    item: &ItemRow,
    episode: &str,
) -> Result<Resolved, PlayError> {
    if let Some(row) = cached(state, item.id, episode).await? {
        return Ok(row.into());
    }
    state
        .play_flights
        .run((item.id, episode.to_owned()), async {
            if let Some(row) = cached(state, item.id, episode).await? {
                return Ok(row.into());
            }
            refresh(state, item, episode).await
        })
        .await
}

/// 播放器上报地址失效：作废缓存并重新取一次。短时间内重复上报不会重复取。
pub async fn recheck(
    state: &AppState,
    item: &ItemRow,
    episode: &str,
) -> Result<Recheck, PlayError> {
    state
        .play_flights
        .run((item.id, episode.to_owned()), async {
            if let Some(row) = store::play::get(&state.db, item.id, episode).await? {
                let age = OffsetDateTime::now_utc() - row.resolved_at;
                if age < state.settings.recheck_cooldown {
                    return Ok(Recheck::TooSoon);
                }
            }
            store::play::delete(&state.db, item.id, episode).await?;
            Ok(Recheck::Refreshed(refresh(state, item, episode).await?))
        })
        .await
}

async fn cached(
    state: &AppState,
    item_id: i64,
    episode: &str,
) -> Result<Option<PlayRow>, sqlx::Error> {
    Ok(store::play::get(&state.db, item_id, episode)
        .await?
        .filter(|row| row.expires_at > OffsetDateTime::now_utc() + EXPIRY_MARGIN))
}

async fn refresh(state: &AppState, item: &ItemRow, episode: &str) -> Result<Resolved, PlayError> {
    let wanted = (episode != DEFAULT_EPISODE).then(|| episode.to_owned());
    let (_, lines) = fetch_lines(state, &item.source_key, &item.source_item_id, wanted).await?;
    if lines.is_empty() {
        return Err(PlayError::NoLines);
    }
    let now = OffsetDateTime::now_utc();
    let expires_at = now + ttl(&lines, now, state.settings.play_ttl);
    let row = store::play::put(&state.db, item.id, episode, &lines, expires_at).await?;
    Ok(Resolved {
        fresh: true,
        ..row.into()
    })
}

/// 向插件取播放线路。没有指定分集时先按单集（`_`）取；取不到再看详情里的分集编号。
/// 返回实际使用的分集编号和通过地址规则的线路。
pub async fn fetch_lines(
    state: &AppState,
    source_key: &str,
    source_item_id: &str,
    episode: Option<String>,
) -> Result<(String, Vec<PlayLine>), HostError> {
    let policy = state.url_policy;
    let timeout = state.settings.host_timeout;
    let source = source_key.to_owned();
    let id = source_item_id.to_owned();
    state
        .host_call(move |host| {
            let videos = |episode: &str| {
                host.invoke(&source, "videos", &[json!(id), json!(episode)], timeout)
                    .map(|value| parse_lines(&value, &policy))
            };
            if let Some(episode) = episode {
                return Ok((episode.clone(), videos(&episode)?));
            }
            let first = videos("_");
            if matches!(&first, Ok(lines) if !lines.is_empty()) {
                return Ok(("_".to_owned(), first?));
            }
            let detail = match host.invoke(&source, "detail", &[json!(id)], timeout) {
                Ok(detail) => detail,
                Err(_) => return first.map(|lines| ("_".to_owned(), lines)),
            };
            match first_episode(&detail) {
                Some(episode) if episode != "_" => Ok((episode.clone(), videos(&episode)?)),
                _ => first.map(|lines| ("_".to_owned(), lines)),
            }
        })
        .await
}

/// 详情里的第一个分集编号：单集作品的 `singleChapterId`，否则 `chapters` 的第一项。
pub fn first_episode(detail: &Value) -> Option<String> {
    let text = |value: &Value| match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    text(&detail["singleChapterId"]).or_else(|| text(&detail["chapters"][0]["id"]))
}

/// 把插件 `videos()` 的返回值变成线路列表。丢掉过不了地址规则的、格式不认识的，
/// 以及只给出内嵌清单的线路（那种线路需要由应用改写清单，浏览器无法直连）。
pub fn parse_lines(value: &Value, policy: &MediaUrlPolicy) -> Vec<PlayLine> {
    parse_lines_with_headers(value, policy)
        .into_iter()
        .map(|(line, _)| line)
        .collect()
}

/// 同 [`parse_lines`]，另外带上插件声明的请求头的值。这些值只在探针读取播放清单时
/// 临时使用，不写入数据库，也不交给浏览器。
pub fn parse_lines_with_headers(
    value: &Value,
    policy: &MediaUrlPolicy,
) -> Vec<(PlayLine, Vec<(String, String)>)> {
    let mut lines = Vec::new();
    for entry in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let Some(url) = entry["url"].as_str().and_then(|url| policy.check(url)) else {
            continue;
        };
        let format = match entry["format"]
            .as_str()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("hls") => Format::Hls,
            None
            | Some("")
            | Some("mp4")
            | Some("webm")
            | Some("mp3")
            | Some("m4a")
            | Some("flac" | "wav" | "aac" | "ogg" | "opus") => {
                if url.path().to_ascii_lowercase().ends_with(".m3u8") {
                    Format::Hls
                } else {
                    Format::File
                }
            }
            Some(_) => continue,
        };
        if !entry["hls"]["manifest"].is_null() {
            continue;
        }
        let quality = entry["quality"]
            .as_f64()
            .filter(|quality| (0.0..=100_000.0).contains(quality))
            .map(|quality| quality as i32)
            .unwrap_or(0);
        let mut headers: Vec<(String, String)> = entry["headers"]
            .as_object()
            .map(|headers| {
                headers
                    .iter()
                    .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        headers.sort();
        lines.push((
            PlayLine {
                quality,
                label: entry["label"]
                    .as_str()
                    .map(|label| label.chars().take(40).collect())
                    .unwrap_or_default(),
                url: url.into(),
                format,
                preferred: entry["preferred"] == true,
                declared_headers: headers.iter().map(|(name, _)| name.clone()).collect(),
            },
            headers,
        ));
        if lines.len() == MAX_LINES {
            break;
        }
    }
    lines
}

/// 选一条线路。指定了清晰度时取不高于它的最高一档，没有就取最低一档；
/// 没指定时用插件标记的首选，否则用第一条（插件按自己的偏好排序）。
pub fn pick_line(lines: &[PlayLine], max_quality: Option<i32>) -> Option<&PlayLine> {
    match max_quality {
        Some(max) => lines
            .iter()
            .filter(|line| line.quality <= max)
            .max_by_key(|line| line.quality)
            .or_else(|| lines.iter().min_by_key(|line| line.quality)),
        None => lines
            .iter()
            .find(|line| line.preferred)
            .or_else(|| lines.first()),
    }
}

/// 缓存多久：默认有效期，或地址自带的过期时间（再留出余量），取短的那个。
fn ttl(lines: &[PlayLine], now: OffsetDateTime, default_ttl: Duration) -> Duration {
    let earliest = lines
        .iter()
        .filter_map(|line| signed_expiry(&line.url, now))
        .min();
    match earliest {
        Some(expiry) => {
            let left = (expiry - now)
                .unsigned_abs()
                .saturating_sub(SIGNED_URL_MARGIN);
            left.clamp(MIN_TTL, default_ttl.max(MIN_TTL))
        }
        None => default_ttl.max(MIN_TTL),
    }
}

/// 从地址的查询参数里读出过期时间。只认常见的写法：十位的时间戳，
/// 或 `X-Amz-Date` 加 `X-Amz-Expires`。读不出来就当作没有。
pub fn signed_expiry(url: &str, now: OffsetDateTime) -> Option<OffsetDateTime> {
    const KEYS: [&str; 8] = [
        "expires",
        "expire",
        "e",
        "exp",
        "ex",
        "validto",
        "deadline",
        "x-expires",
    ];
    let url = url::Url::parse(url).ok()?;
    let horizon = now + Duration::from_secs(7 * 24 * 3600);
    let mut amz_date = None;
    let mut amz_expires = None;
    let mut found: Option<OffsetDateTime> = None;
    for (key, value) in url.query_pairs() {
        let key = key.to_ascii_lowercase();
        if key == "x-amz-date" {
            amz_date = parse_amz_date(&value);
        } else if key == "x-amz-expires" {
            amz_expires = value.parse::<u64>().ok();
        } else if KEYS.contains(&key.as_str())
            && value.len() == 10
            && value.bytes().all(|byte| byte.is_ascii_digit())
        {
            let stamp = value
                .parse::<i64>()
                .ok()
                .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok());
            if let Some(stamp) = stamp.filter(|stamp| *stamp > now && *stamp <= horizon) {
                found = Some(found.map_or(stamp, |current| current.min(stamp)));
            }
        }
    }
    if let (Some(date), Some(seconds)) = (amz_date, amz_expires) {
        let stamp = date + Duration::from_secs(seconds);
        if stamp > now && stamp <= horizon {
            found = Some(found.map_or(stamp, |current| current.min(stamp)));
        }
    }
    found
}

fn parse_amz_date(text: &str) -> Option<OffsetDateTime> {
    let format = time::macros::format_description!("[year][month][day]T[hour][minute][second]Z");
    time::PrimitiveDateTime::parse(text, format)
        .ok()
        .map(time::PrimitiveDateTime::assume_utc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(quality: i32, preferred: bool) -> PlayLine {
        PlayLine {
            quality,
            label: format!("{quality}P"),
            url: format!("https://cdn.example.com/{quality}.mp4"),
            format: Format::File,
            preferred,
            declared_headers: Vec::new(),
        }
    }

    #[test]
    fn parses_plugin_lines() {
        let value = json!([
            {"quality": 1080, "label": "1080P", "url": "https://cdn.example.com/a.mp4",
             "headers": {"Referer": "https://example.com/", "Origin": "https://example.com"}, "preferred": true},
            {"quality": 720, "label": "720P", "url": "https://cdn.example.com/a.m3u8", "format": "hls"},
            {"quality": 480, "url": "https://cdn.example.com/b/index.m3u8?x=1"},
            {"quality": 360, "url": "http://insecure.example.com/a.mp4"},
            {"quality": 240, "url": "https://cdn.example.com/a.mpd", "format": "dash"},
            {"quality": 144, "url": "https://cdn.example.com/base/", "format": "hls", "hls": {"manifest": "#EXTM3U"}},
            {"label": "无地址"}
        ]);
        let lines = parse_lines(&value, &MediaUrlPolicy::strict());
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].format, Format::File);
        assert_eq!(lines[0].declared_headers, ["Origin", "Referer"]);
        assert!(lines[0].preferred);
        assert_eq!(lines[1].format, Format::Hls);
        assert_eq!(lines[2].format, Format::Hls);
        assert_eq!(lines[2].quality, 480);
        assert!(parse_lines(&json!(null), &MediaUrlPolicy::strict()).is_empty());
        assert!(parse_lines(&json!({"url": "x"}), &MediaUrlPolicy::strict()).is_empty());
    }

    #[test]
    fn picks_lines_by_preference_or_quality() {
        let lines = [line(1080, false), line(720, true), line(480, false)];
        assert_eq!(pick_line(&lines, None).unwrap().quality, 720);
        assert_eq!(pick_line(&lines, Some(800)).unwrap().quality, 720);
        assert_eq!(pick_line(&lines, Some(4000)).unwrap().quality, 1080);
        assert_eq!(pick_line(&lines, Some(100)).unwrap().quality, 480);
        let plain = [line(360, false), line(1080, false)];
        assert_eq!(pick_line(&plain, None).unwrap().quality, 360);
        assert!(pick_line(&[], None).is_none());
    }

    #[test]
    fn reads_first_episode() {
        assert_eq!(
            first_episode(&json!({"singleChapterId": "ep9"})),
            Some("ep9".into())
        );
        assert_eq!(
            first_episode(&json!({"chapters": [{"id": 3, "title": "第一集"}]})),
            Some("3".into())
        );
        assert_eq!(first_episode(&json!({"chapters": null})), None);
        assert_eq!(first_episode(&json!({"singleChapterId": ""})), None);
    }

    #[test]
    fn reads_signed_url_expiry() {
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let at = |seconds: i64| OffsetDateTime::from_unix_timestamp(seconds).unwrap();
        assert_eq!(
            signed_expiry("https://c.example.com/a.mp4?Expires=1800000600&sig=x", now),
            Some(at(1_800_000_600))
        );
        assert_eq!(
            signed_expiry(
                "https://c.example.com/a.mp4?e=1800003600&exp=1800000300",
                now
            ),
            Some(at(1_800_000_300))
        );
        // 已经过去的、太远的、不是十位数字的都不算。
        assert_eq!(
            signed_expiry("https://c.example.com/a.mp4?e=1700000000", now),
            None
        );
        assert_eq!(
            signed_expiry("https://c.example.com/a.mp4?e=1900000000", now),
            None
        );
        assert_eq!(
            signed_expiry("https://c.example.com/a.mp4?e=123", now),
            None
        );
        assert_eq!(
            signed_expiry("https://c.example.com/a.mp4?id=1800000600", now),
            None
        );
        assert_eq!(signed_expiry("https://c.example.com/a.mp4", now), None);
        let amz = "https://b.example.com/a.mp4?X-Amz-Date=20270115T080000Z&X-Amz-Expires=3600";
        let issued = time::macros::datetime!(2027-01-15 08:00:00 UTC);
        assert_eq!(
            signed_expiry(amz, issued + Duration::from_secs(10)),
            Some(issued + Duration::from_secs(3600))
        );
    }

    #[test]
    fn ttl_respects_signed_expiry() {
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let default_ttl = Duration::from_secs(600);
        let with_url = |url: &str| PlayLine {
            url: url.to_owned(),
            ..line(720, false)
        };
        assert_eq!(ttl(&[line(720, false)], now, default_ttl), default_ttl);
        assert_eq!(
            ttl(
                &[with_url("https://c.example.com/a.mp4?e=1800000300")],
                now,
                default_ttl
            ),
            Duration::from_secs(240)
        );
        assert_eq!(
            ttl(
                &[with_url("https://c.example.com/a.mp4?e=1800086400")],
                now,
                default_ttl
            ),
            default_ttl
        );
        assert_eq!(
            ttl(
                &[with_url("https://c.example.com/a.mp4?e=1800000030")],
                now,
                default_ttl
            ),
            MIN_TTL
        );
    }
}
