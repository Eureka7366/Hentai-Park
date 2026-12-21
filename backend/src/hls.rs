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
