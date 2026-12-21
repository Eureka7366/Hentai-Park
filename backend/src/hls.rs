//! HLS 播放清单的最小解析：只为找出清单里的地址。
//!
//! 探针需要知道“清单过不去，但分片能直连”的源有多少。清单是一段列出地址的文本，
//! 后台只读它来取出第一个分片、密钥和初始化段的地址，交给浏览器去试直连；
//! 分片本身后台从不读取。

use url::Url;

/// 清单文本的体积上限，与仓库运行时对清单的限制一致。
pub const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;

/// 解析结果。只作返回值，立刻被拆开，所以不必装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Playlist {
    /// 主清单：列出各档清晰度的分段清单。
    Master { variants: Vec<Url> },
    /// 分段清单。
    Media(MediaPlaylist),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaPlaylist {
    /// 第一个媒体分片。
    pub segment: Option<Url>,
    /// 第一个解密密钥（`METHOD=NONE` 不算）。
    pub key: Option<Url>,
    /// fMP4 的初始化段。
    pub init: Option<Url>,
    /// 清单是否已结束（点播）。
    pub ended: bool,
}

/// 解析一段清单文本。不是清单时返回 `None`。
pub fn parse(base: &Url, text: &str) -> Option<Playlist> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    if !lines.next()?.starts_with("#EXTM3U") {
        return None;
    }
    let mut variants = Vec::new();
    let mut media = MediaPlaylist::default();
    let mut expect_variant = false;
    let mut expect_segment = false;
    let mut is_media = false;
    for line in lines {
        if let Some(rest) = line.strip_prefix('#') {
            if rest.starts_with("EXT-X-STREAM-INF") {
                expect_variant = true;
            } else if rest.starts_with("EXTINF") {
                is_media = true;
                expect_segment = true;
            } else if let Some(attributes) = rest.strip_prefix("EXT-X-KEY:") {
                is_media = true;
                if media.key.is_none() && attribute(attributes, "METHOD") != Some("NONE") {
                    media.key = attribute(attributes, "URI").and_then(|uri| base.join(uri).ok());
                }
            } else if let Some(attributes) = rest.strip_prefix("EXT-X-MAP:") {
                is_media = true;
                if media.init.is_none() {
                    media.init = attribute(attributes, "URI").and_then(|uri| base.join(uri).ok());
                }
            } else if rest.starts_with("EXT-X-ENDLIST") {
                is_media = true;
                media.ended = true;
            } else if rest.starts_with("EXT-X-TARGETDURATION") {
                is_media = true;
            }
            continue;
        }
        let Ok(url) = base.join(line) else {
            expect_variant = false;
            expect_segment = false;
            continue;
        };
        if expect_variant {
            variants.push(url);
            expect_variant = false;
        } else if expect_segment {
            if media.segment.is_none() {
                media.segment = Some(url);
            }
            expect_segment = false;
        }
    }
    if !variants.is_empty() && !is_media {
        Some(Playlist::Master { variants })
    } else if is_media {
        Some(Playlist::Media(media))
    } else {
        None
    }
}

/// 分片地址表里最多有这么多分片。两小时、每片四秒的点播大约 1800 片。
pub const MAX_TIMELINE_SEGMENTS: usize = 20_000;

/// 主清单里的一档。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    pub url: Url,
    /// 画面高度，清单没写就是 0。
    pub height: u32,
    pub bandwidth: u64,
}

/// 主清单的各档清晰度。音轨单独成轨的主清单（`EXT-X-MEDIA` 带 `URI` 的音频）拼不出来，返回 `None`。
pub fn variants(base: &Url, text: &str) -> Option<Vec<Variant>> {
    let mut found = Vec::new();
    let mut pending: Option<(u32, u64)> = None;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(attributes) = line.strip_prefix("#EXT-X-MEDIA:") {
            if attribute(attributes, "TYPE") == Some("AUDIO")
                && attribute(attributes, "URI").is_some()
            {
                return None;
            }
        } else if let Some(attributes) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let height = attribute(attributes, "RESOLUTION")
                .and_then(|size| size.split_once(['x', 'X']))
                .and_then(|(_, height)| height.parse().ok())
                .unwrap_or(0);
            let bandwidth = attribute(attributes, "BANDWIDTH")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            pending = Some((height, bandwidth));
        } else if !line.starts_with('#') {
            if let (Some((height, bandwidth)), Ok(url)) = (pending.take(), base.join(line)) {
                found.push(Variant {
                    url,
                    height,
                    bandwidth,
                });
            }
        }
    }
    Some(found)
}

/// 选一档：不高于 `max_height` 的最高一档；都更高就取最低的一档。
pub fn pick_variant(variants: &[Variant], max_height: u32) -> Option<&Variant> {
    variants
        .iter()
        .filter(|variant| variant.height <= max_height)
        .max_by_key(|variant| (variant.height, variant.bandwidth))
        .or_else(|| {
            variants
                .iter()
                .min_by_key(|variant| (variant.height, variant.bandwidth))
        })
}

/// 分段清单里的全部地址和时长：浏览器拿着它就能自己拼出一份清单。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timeline {
    pub target_duration: u32,
    pub media_sequence: u64,
    pub keys: Vec<TimelineKey>,
    pub maps: Vec<TimelineMap>,
    pub segments: Vec<TimelineSegment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineKey {
    pub url: Url,
    /// 清单里写的初始向量，原样保留。
    pub iv: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineMap {
    pub url: Url,
    pub byterange: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineSegment {
    pub url: Url,
    /// 时长，清单里的十进制写法，原样保留。
    pub duration: String,
    /// 用哪一把密钥（`keys` 的下标）；`None` 表示不加密。
    pub key: Option<usize>,
    /// 用哪一个初始化段（`maps` 的下标）。
    pub map: Option<usize>,
    pub byterange: Option<String>,
    pub discontinuity: bool,
}

/// 为什么拼不出来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineError {
    NotPlaylist,
    /// 直播清单（没有结束标记）。
    Live,
    /// 标准 AES-128 以外的加密方式。
    Protected,
    /// 分片太多，或清单里有读不懂的地方。
    Unsupported,
}

impl TimelineError {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotPlaylist => "not_playlist",
            Self::Live => "live",
            Self::Protected => "protected",
            Self::Unsupported => "unsupported",
        }
    }
}

fn plain_number(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 16
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        && text.bytes().filter(|byte| *byte == b'.').count() <= 1
}

fn plain_byterange(text: &str) -> bool {
    let (length, offset) = text.split_once('@').unwrap_or((text, "0"));
    let digits = |part: &str| {
        !part.is_empty() && part.len() <= 16 && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    digits(length) && digits(offset)
}

fn plain_iv(text: &str) -> bool {
    text.strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .is_some_and(|hex| {
            !hex.is_empty() && hex.len() <= 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

/// 把一份点播的分段清单读成地址表。只接受不加密或标准 AES-128 的清单。
pub fn timeline(base: &Url, text: &str) -> Result<Timeline, TimelineError> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    if !lines.next().is_some_and(|line| line.starts_with("#EXTM3U")) {
        return Err(TimelineError::NotPlaylist);
    }
    let mut timeline = Timeline::default();
    let mut key: Option<usize> = None;
    let mut map: Option<usize> = None;
    let mut duration: Option<String> = None;
    let mut byterange: Option<String> = None;
    let mut discontinuity = false;
    let mut ended = false;
    for line in lines {
        if let Some(rest) = line.strip_prefix('#') {
            if let Some(value) = rest.strip_prefix("EXTINF:") {
                let value = value.split(',').next().unwrap_or_default().trim();
                if !plain_number(value) {
                    return Err(TimelineError::Unsupported);
                }
                duration = Some(value.to_owned());
            } else if let Some(value) = rest.strip_prefix("EXT-X-TARGETDURATION:") {
                timeline.target_duration = value
                    .trim()
                    .parse()
                    .map_err(|_| TimelineError::Unsupported)?;
            } else if let Some(value) = rest.strip_prefix("EXT-X-MEDIA-SEQUENCE:") {
                timeline.media_sequence = value
                    .trim()
                    .parse()
                    .map_err(|_| TimelineError::Unsupported)?;
            } else if let Some(attributes) = rest.strip_prefix("EXT-X-KEY:") {
                match attribute(attributes, "METHOD") {
                    Some("NONE") => key = None,
                    Some("AES-128")
                        if attribute(attributes, "KEYFORMAT")
                            .is_none_or(|format| format == "identity") =>
                    {
                        let url = attribute(attributes, "URI")
                            .and_then(|uri| base.join(uri).ok())
                            .ok_or(TimelineError::Unsupported)?;
                        let iv = attribute(attributes, "IV").map(str::to_owned);
                        if iv.as_deref().is_some_and(|iv| !plain_iv(iv)) {
                            return Err(TimelineError::Unsupported);
                        }
                        let entry = TimelineKey { url, iv };
                        key = Some(
                            timeline
                                .keys
                                .iter()
                                .position(|known| *known == entry)
                                .unwrap_or_else(|| {
                                    timeline.keys.push(entry);
                                    timeline.keys.len() - 1
                                }),
                        );
                    }
                    _ => return Err(TimelineError::Protected),
                }
            } else if rest.starts_with("EXT-X-SESSION-KEY") {
                return Err(TimelineError::Protected);
            } else if let Some(attributes) = rest.strip_prefix("EXT-X-MAP:") {
                let url = attribute(attributes, "URI")
                    .and_then(|uri| base.join(uri).ok())
                    .ok_or(TimelineError::Unsupported)?;
                let range = attribute(attributes, "BYTERANGE").map(str::to_owned);
                if range
                    .as_deref()
                    .is_some_and(|range| !plain_byterange(range))
                {
                    return Err(TimelineError::Unsupported);
                }
                let entry = TimelineMap {
                    url,
                    byterange: range,
                };
                map = Some(
                    timeline
                        .maps
                        .iter()
                        .position(|known| *known == entry)
                        .unwrap_or_else(|| {
                            timeline.maps.push(entry);
                            timeline.maps.len() - 1
                        }),
                );
            } else if let Some(value) = rest.strip_prefix("EXT-X-BYTERANGE:") {
                let value = value.trim();
                if !plain_byterange(value) {
                    return Err(TimelineError::Unsupported);
                }
                byterange = Some(value.to_owned());
            } else if rest.starts_with("EXT-X-DISCONTINUITY-SEQUENCE") {
                // 点播清单从头播，起始编号不影响播放。
            } else if rest.starts_with("EXT-X-DISCONTINUITY") {
                discontinuity = true;
            } else if rest.starts_with("EXT-X-ENDLIST") {
                ended = true;
            } else if rest.starts_with("EXT-X-STREAM-INF") {
                return Err(TimelineError::Unsupported);
            }
            continue;
        }
        let Some(duration) = duration.take() else {
            continue;
        };
        let url = base.join(line).map_err(|_| TimelineError::Unsupported)?;
        if timeline.segments.len() == MAX_TIMELINE_SEGMENTS {
            return Err(TimelineError::Unsupported);
        }
        timeline.segments.push(TimelineSegment {
            url,
            duration,
            key,
            map,
            byterange: byterange.take(),
            discontinuity: std::mem::take(&mut discontinuity),
        });
    }
    if timeline.segments.is_empty() {
        return Err(TimelineError::NotPlaylist);
    }
    if !ended {
        return Err(TimelineError::Live);
    }
    Ok(timeline)
}

/// 读取属性列表里的一个值，去掉引号。属性值里的逗号只会出现在引号内。
fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attributes;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"')?;
            (&quoted[..end], quoted[end + 1..].trim_start_matches(','))
        } else {
            match after.split_once(',') {
                Some((value, next)) => (value, next),
                None => (after, ""),
            }
        };
        if key.trim() == name {
            return Some(value.trim());
        }
        rest = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example.com/v/42/master.m3u8?token=abc").unwrap()
    }

    #[test]
    fn parses_master_playlists() {
        let text = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\n360/index.m3u8?token=abc\n\n#EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1280x720\nhttps://other.example.com/720/index.m3u8\n";
        let Some(Playlist::Master { variants }) = parse(&base(), text) else {
            panic!("应当是主清单");
        };
        assert_eq!(
            variants.iter().map(Url::as_str).collect::<Vec<_>>(),
            [
                "https://cdn.example.com/v/42/360/index.m3u8?token=abc",
                "https://other.example.com/720/index.m3u8",
            ]
        );
    }

    #[test]
    fn parses_media_playlists_with_key_and_init() {
        let text = "\u{feff}#EXTM3U\r\n#EXT-X-TARGETDURATION:6\r\n#EXT-X-KEY:METHOD=AES-128,URI=\"../key.bin?x=1,2\",IV=0x01\r\n#EXT-X-MAP:URI=\"init.mp4\"\r\n#EXTINF:6.0,\r\nseg-0001.m4s\r\n#EXTINF:6.0,\r\nseg-0002.m4s\r\n#EXT-X-ENDLIST\r\n";
        let Some(Playlist::Media(media)) = parse(&base(), text) else {
            panic!("应当是分段清单");
        };
        assert_eq!(
            media.segment.unwrap().as_str(),
            "https://cdn.example.com/v/42/seg-0001.m4s"
        );
        assert_eq!(
            media.key.unwrap().as_str(),
            "https://cdn.example.com/v/key.bin?x=1,2"
        );
        assert_eq!(
            media.init.unwrap().as_str(),
            "https://cdn.example.com/v/42/init.mp4"
        );
        assert!(media.ended);
    }

    #[test]
    fn ignores_key_method_none_and_live_playlists_have_no_end() {
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:4,\n/abs/seg.ts\n";
        let Some(Playlist::Media(media)) = parse(&base(), text) else {
            panic!("应当是分段清单");
        };
        assert_eq!(media.key, None);
        assert_eq!(
            media.segment.unwrap().as_str(),
            "https://cdn.example.com/abs/seg.ts"
        );
        assert!(!media.ended);
    }

    #[test]
    fn rejects_text_that_is_not_a_playlist() {
        assert_eq!(parse(&base(), "<html>403</html>"), None);
        assert_eq!(parse(&base(), ""), None);
        assert_eq!(parse(&base(), "#EXTM3U\n"), None);
    }

    #[test]
    fn reads_variants_and_picks_by_height() {
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\n360.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\n1080.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=9000000,RESOLUTION=3840x2160\n2160.m3u8\n";
        let all = variants(&base(), text).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(pick_variant(&all, 1080).unwrap().height, 1080);
        assert_eq!(pick_variant(&all, 720).unwrap().height, 360);
        assert_eq!(pick_variant(&all, 100).unwrap().height, 360);
        assert!(pick_variant(&[], 1080).is_none());
        // 音轨单独成轨的拼不出来。
        let split = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"ja\",URI=\"audio.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\nv.m3u8\n";
        assert_eq!(variants(&base(), split), None);
    }

    #[test]
    fn timeline_keeps_every_address_and_duration() {
        let text = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:3\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"720@0\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://k.example.com/1\",IV=0x0A\n#EXTINF:6.006,\nseg-1.m4s?t=a\n#EXT-X-BYTERANGE:1000@720\n#EXTINF:5.5,title\nseg-2.m4s?t=a\n#EXT-X-KEY:METHOD=NONE\n#EXT-X-DISCONTINUITY\n#EXTINF:4,\n/abs/seg-3.m4s\n#EXT-X-ENDLIST\n";
        let timeline = timeline(&base(), text).unwrap();
        assert_eq!(timeline.target_duration, 6);
        assert_eq!(timeline.media_sequence, 3);
        assert_eq!(timeline.keys.len(), 1);
        assert_eq!(timeline.keys[0].url.as_str(), "https://k.example.com/1");
        assert_eq!(timeline.keys[0].iv.as_deref(), Some("0x0A"));
        assert_eq!(timeline.maps[0].byterange.as_deref(), Some("720@0"));
        let segments = &timeline.segments;
        assert_eq!(segments.len(), 3);
        assert_eq!(
            segments[0].url.as_str(),
            "https://cdn.example.com/v/42/seg-1.m4s?t=a"
        );
        assert_eq!(segments[0].duration, "6.006");
        assert_eq!((segments[0].key, segments[0].map), (Some(0), Some(0)));
        assert_eq!(segments[1].byterange.as_deref(), Some("1000@720"));
        assert_eq!(segments[1].duration, "5.5");
        assert_eq!(segments[2].key, None);
        assert!(segments[2].discontinuity && !segments[1].discontinuity);
        assert_eq!(
            segments[2].url.as_str(),
            "https://cdn.example.com/abs/seg-3.m4s"
        );
    }

    #[test]
    fn timeline_refuses_what_it_cannot_rebuild() {
        let media = |body: &str| timeline(&base(), &format!("#EXTM3U\n{body}"));
        assert_eq!(media("#EXTINF:4,\na.ts\n"), Err(TimelineError::Live));
        assert_eq!(
            media(
                "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n"
            ),
            Err(TimelineError::Protected)
        );
        assert_eq!(
            media("#EXT-X-KEY:METHOD=AES-128,URI=\"k\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n"),
            Err(TimelineError::Protected)
        );
        assert_eq!(
            media("#EXTINF:4\" onload,\na.ts\n#EXT-X-ENDLIST\n"),
            Err(TimelineError::Unsupported)
        );
        assert_eq!(
            media("#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\n"),
            Err(TimelineError::Unsupported)
        );
        assert_eq!(media("#EXT-X-ENDLIST\n"), Err(TimelineError::NotPlaylist));
        assert_eq!(timeline(&base(), "<html>"), Err(TimelineError::NotPlaylist));
    }

    #[test]
    fn reads_attributes() {
        let attributes = "METHOD=AES-128,URI=\"https://k.example.com/a,b\",IV=0x1";
        assert_eq!(attribute(attributes, "METHOD"), Some("AES-128"));
        assert_eq!(
            attribute(attributes, "URI"),
            Some("https://k.example.com/a,b")
        );
        assert_eq!(attribute(attributes, "IV"), Some("0x1"));
        assert_eq!(attribute(attributes, "KEYFORMAT"), None);
    }
}
