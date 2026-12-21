//! 分片地址表：给“只差播放清单”的源用。
//!
//! 这类源的清单要来路，分片却是开放的。后台读一次清单文本（和探针取样读的是同一样东西，
//! 不超过 2 MiB），把里面的分片地址、时长和密钥地址整理成一张地址表交给浏览器；
//! 浏览器自己拼出清单，之后的每一个字节都直接向源站取。后台不读、不发任何一个分片，
//! 也不发清单本身。只有运营方按源打开、并且探针测出分片能直连的源才走这条路。

use std::time::Duration;

use serde_json::{json, Value};
use time::OffsetDateTime;
use url::Url;

use crate::{
    hls::{self, Playlist, Timeline, TimelineError},
    host::{HostError, SourceHost},
    model::Format,
    play::{self, DEFAULT_EPISODE},
    state::AppState,
    store::{self, items::ItemRow},
    urlpolicy::MediaUrlPolicy,
};

/// 地址表序列化之后的体积上限，留在接口数据的出口上限（1 MiB）之内。
pub const MAX_TABLE_BYTES: usize = 900 * 1024;
/// 主清单里选不高于这个高度的一档。
const MAX_HEIGHT: u32 = 1080;
const MIN_TTL: Duration = Duration::from_secs(15);
const SIGNED_URL_MARGIN: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum SegmentsError {
    #[error("这条内容没有可以拼装的播放清单")]
    NoLines,
    /// 清单读到了，但拼不出来。附带原因码。
    #[error("播放清单拼不出来：{0}")]
    Rejected(&'static str),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// 取一条内容的分片地址表：缓存有效就用缓存，否则向源站读一次清单。
pub async fn resolve(
    state: &AppState,
    item: &ItemRow,
    episode: &str,
) -> Result<Value, SegmentsError> {
    if let Some(body) = store::play::get_segments(&state.db, item.id, episode).await? {
        return Ok(body);
    }
    state
        .play_flights
        .run((item.id, episode.to_owned()), async {
            if let Some(body) = store::play::get_segments(&state.db, item.id, episode).await? {
                return Ok(body);
            }
            let wanted = (episode != DEFAULT_EPISODE).then(|| episode.to_owned());
            let policy = state.url_policy;
            let timeout = state.settings.host_timeout;
            let source = item.source_key.clone();
            let id = item.source_item_id.clone();
            let timeline = state
                .host_call(move |host| Ok(read(host, &source, &id, wanted, &policy, timeout)))
                .await??;
            let now = OffsetDateTime::now_utc();
            let body =
                table(&timeline, &policy).ok_or(SegmentsError::Rejected("unsafe_address"))?;
            if serde_json::to_vec(&body).map_or(usize::MAX, |bytes| bytes.len()) > MAX_TABLE_BYTES {
                return Err(SegmentsError::Rejected("too_large"));
            }
            let first = timeline
                .segments
                .first()
                .map(|segment| segment.url.as_str());
            let expires_at = now + ttl(first, now, state.settings.play_ttl);
            store::play::put_segments(&state.db, item.id, episode, &body, expires_at).await?;
            Ok(body)
        })
        .await
}

/// 缓存多久：默认有效期，或第一个分片地址自带的过期时间（留出余量），取短的。
fn ttl(first: Option<&str>, now: OffsetDateTime, default_ttl: Duration) -> Duration {
    let default_ttl = default_ttl.max(MIN_TTL);
    match first.and_then(|url| play::signed_expiry(url, now)) {
        Some(expiry) => (expiry - now)
            .unsigned_abs()
            .saturating_sub(SIGNED_URL_MARGIN)
            .clamp(MIN_TTL, default_ttl),
        None => default_ttl,
    }
}

/// 向插件取线路，读清单（主清单再读选中的那一档），解析成地址表。会阻塞。
fn read(
    host: &dyn SourceHost,
    source: &str,
    id: &str,
    episode: Option<String>,
    policy: &MediaUrlPolicy,
    timeout: Duration,
) -> Result<Timeline, SegmentsError> {
    let videos = |episode: &str| {
        host.invoke(source, "videos", &[json!(id), json!(episode)], timeout)
            .map(|value| play::parse_lines_with_headers(&value, policy))
    };
    let lines = match episode {
        Some(episode) => videos(&episode)?,
        None => {
            let first = videos("_");
            if matches!(&first, Ok(lines) if !lines.is_empty()) {
                first?
            } else {
                match host
                    .invoke(source, "detail", &[json!(id)], timeout)
                    .ok()
                    .and_then(|detail| play::first_episode(&detail))
                {
                    Some(episode) if episode != "_" => videos(&episode)?,
                    _ => first?,
                }
            }
        }
    };
    let hls_lines = || lines.iter().filter(|(line, _)| line.format == Format::Hls);
    let (line, headers) = hls_lines()
        .find(|(line, _)| line.preferred)
        .or_else(|| hls_lines().next())
        .ok_or(SegmentsError::NoLines)?;
    let fetch = |url: &Url| -> Result<(Url, String), SegmentsError> {
        let response = host.fetch_text(source, url, headers, hls::MAX_PLAYLIST_BYTES, timeout)?;
        if !(200..300).contains(&response.status) {
            return Err(SegmentsError::Rejected("upstream_status"));
        }
        Ok((response.url, response.text))
    };
    let start = Url::parse(&line.url).map_err(|_| SegmentsError::NoLines)?;
    let (base, text) = fetch(&start)?;
    let (base, text) = match hls::parse(&base, &text) {
        Some(Playlist::Media(_)) => (base, text),
        Some(Playlist::Master { .. }) => {
            let variants =
                hls::variants(&base, &text).ok_or(SegmentsError::Rejected("separate_audio"))?;
            let allowed: Vec<_> = variants
                .into_iter()
                .filter(|variant| policy.check(variant.url.as_str()).is_some())
                .collect();
            let variant = hls::pick_variant(&allowed, MAX_HEIGHT)
                .ok_or(SegmentsError::Rejected("no_variant"))?;
            fetch(&variant.url)?
        }
        None => return Err(SegmentsError::Rejected(TimelineError::NotPlaylist.code())),
    };
    hls::timeline(&base, &text).map_err(|error| SegmentsError::Rejected(error.code()))
}

/// 地址表的 JSON。任何一个地址过不了地址规则就整张作废。
/// 分片地址共同的开头和结尾只写一次，两小时的片子也只有几百 KiB。
fn table(timeline: &Timeline, policy: &MediaUrlPolicy) -> Option<Value> {
    let check = |url: &Url| policy.check(url.as_str()).map(String::from);
    let urls: Vec<String> = timeline
        .segments
        .iter()
        .map(|segment| check(&segment.url))
        .collect::<Option<_>>()?;
    let (prefix, suffix) = shared_ends(&urls);
    let keys: Vec<Value> = timeline
        .keys
        .iter()
        .map(|key| Some(json!({"url": check(&key.url)?, "iv": key.iv})))
        .collect::<Option<_>>()?;
    let maps: Vec<Value> = timeline
        .maps
        .iter()
        .map(|map| Some(json!({"url": check(&map.url)?, "range": map.byterange})))
        .collect::<Option<_>>()?;
    let segments: Vec<Value> = timeline
        .segments
        .iter()
        .zip(&urls)
        .map(|(segment, url)| {
            let mut entry = json!({
                "u": url[prefix.len()..url.len() - suffix.len()],
                "d": segment.duration,
            });
            if let Some(key) = segment.key {
                entry["k"] = json!(key);
            }
            if let Some(map) = segment.map {
                entry["m"] = json!(map);
            }
            if let Some(range) = &segment.byterange {
                entry["r"] = json!(range);
            }
            if segment.discontinuity {
                entry["x"] = json!(true);
            }
            entry
        })
        .collect();
    Some(json!({
        "target": timeline.target_duration,
        "sequence": timeline.media_sequence,
        "prefix": prefix,
        "suffix": suffix,
        "keys": keys,
        "maps": maps,
        "segments": segments,
    }))
}

/// 一组地址共同的开头（截到最后一个 `/`）和共同的结尾（从 `?` 起的查询串）。
fn shared_ends(urls: &[String]) -> (String, String) {
    let Some(first) = urls.first() else {
        return (String::new(), String::new());
    };
    let mut prefix = first.rfind('/').map_or(0, |at| at + 1);
    for url in urls {
        let common = first
            .bytes()
            .zip(url.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        prefix = prefix.min(common);
    }
    // 退回到一个 `/` 之后，保证剩下的部分是完整的路径片段。
    let prefix = first[..prefix].rfind('/').map_or(0, |at| at + 1);
    let query = first.find('?').map(|at| &first[at..]).unwrap_or_default();
    let suffix = if !query.is_empty()
        && urls
            .iter()
            .all(|url| url.len() >= prefix + query.len() && url.ends_with(query))
    {
        query
    } else {
        ""
    };
    (first[..prefix].to_owned(), suffix.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> MediaUrlPolicy {
        MediaUrlPolicy::strict()
    }

    fn timeline(text: &str) -> Timeline {
        let base = Url::parse("https://cdn.example.com/v/42/index.m3u8?token=abc").unwrap();
        hls::timeline(&base, text).unwrap()
    }

    #[test]
    fn table_factors_out_shared_ends_and_round_trips() {
        let body = table(
            &timeline("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:4,\nseg-1.ts?token=abc\n#EXTINF:3.5,\nseg-2.ts?token=abc\n#EXT-X-ENDLIST\n"),
            &policy(),
        )
        .unwrap();
        assert_eq!(body["prefix"], "https://cdn.example.com/v/42/");
        assert_eq!(body["suffix"], "?token=abc");
        assert_eq!(
            body["segments"][0],
            json!({"u": "seg-1.ts", "d": "4", "k": 0})
        );
        assert_eq!(body["segments"][1]["u"], "seg-2.ts");
        assert_eq!(
            body["keys"][0]["url"],
            "https://cdn.example.com/v/42/key.bin"
        );
        assert_eq!(body["target"], 4);
    }

    #[test]
    fn shared_ends_never_overlap_or_split_a_path_piece() {
        let urls = |list: &[&str]| list.iter().map(|url| (*url).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            shared_ends(&urls(&[
                "https://a.example.com/x/seg-1.ts",
                "https://a.example.com/x/seg-2.ts"
            ])),
            ("https://a.example.com/x/".to_owned(), String::new())
        );
        assert_eq!(
            shared_ends(&urls(&[
                "https://a.example.com/1/s.ts?t=1",
                "https://b.example.com/2/s.ts?t=2"
            ])),
            ("https://".to_owned(), String::new())
        );
        let one = urls(&["https://a.example.com/x/only.ts?t=1"]);
        let (prefix, suffix) = shared_ends(&one);
        assert_eq!(format!("{prefix}only.ts{suffix}"), one[0]);
        assert_eq!(shared_ends(&[]), (String::new(), String::new()));
    }

    #[test]
    fn one_unsafe_address_voids_the_whole_table() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\nseg-1.ts\n#EXTINF:4,\nhttp://10.0.0.1/seg-2.ts\n#EXT-X-ENDLIST\n";
        assert!(table(&timeline(text), &policy()).is_none());
        let key = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://127.0.0.1/k\"\n#EXTINF:4,\nseg-1.ts\n#EXT-X-ENDLIST\n";
        assert!(table(&timeline(key), &policy()).is_none());
    }

    #[test]
    fn cache_lifetime_follows_signed_addresses() {
        let now = OffsetDateTime::now_utc();
        let default_ttl = Duration::from_secs(600);
        assert_eq!(ttl(None, now, default_ttl), default_ttl);
        let soon = format!(
            "https://cdn.example.com/s.ts?expires={}",
            now.unix_timestamp() + 200
        );
        let left = ttl(Some(&soon), now, default_ttl);
        assert!(
            left <= Duration::from_secs(140) && left >= Duration::from_secs(130),
            "{left:?}"
        );
    }
}
