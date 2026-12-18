//! 后台各处共用的取值范围。数据库里的检查约束与这里保持一致。

use serde::{Deserialize, Serialize};

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vmeta])* #[serde(rename = $text)] $variant),+
        }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
            pub fn parse(text: &str) -> Option<Self> {
                match text { $($text => Some(Self::$variant),)+ _ => None }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

text_enum! {
    /// 浏览器类别。直连能力按类别分别记录，没测过的类别一律不展示。
    ClientClass {
        Ios => "ios",
        Android => "android",
        Desktop => "desktop",
    }
}

impl ClientClass {
    /// 从 User-Agent 推断。iPad 的“桌面版网站”模式会自称 Mac，前端应当用 `client` 参数明确告知。
    pub fn from_user_agent(user_agent: &str) -> Self {
        if ["iPhone", "iPad", "iPod"]
            .iter()
            .any(|mark| user_agent.contains(mark))
        {
            Self::Ios
        } else if user_agent.contains("Android") {
            Self::Android
        } else {
            Self::Desktop
        }
    }
}

text_enum! {
    /// 能力表按内容的哪一部分记录。
    Part {
        Cover => "cover",
        Video => "video",
        Audio => "audio",
        Image => "image",
        /// 小说正文。由后台自己发给浏览器，不靠直连，所以和浏览器类别无关。
        Text => "text",
    }
}

impl Part {
    /// 作品类型对应的正片部分。
    pub fn for_media_kind(media_kind: &str) -> Option<Self> {
        match media_kind {
            "video" => Some(Self::Video),
            "voice" => Some(Self::Audio),
            "comic" => Some(Self::Image),
            "novel" => Some(Self::Text),
            _ => None,
        }
    }
}

text_enum! {
    /// 用户怎么看到这份内容。顺序即优先级。
    Way {
        /// 用我们自己的播放器，浏览器直接向源站取内容。
        Direct => "direct",
        /// 嵌入源站的官方播放页。
        Embed => "embed",
        /// 只展示封面，点击后去源站看。
        External => "external",
        /// 不展示。
        Hidden => "hidden",
    }
}

text_enum! {
    /// 判定的把握程度。
    Confidence {
        /// 在真实浏览器里实际播放或显示成功。
        Verified => "verified",
        /// 只确认了地址能直接取到（模拟环境、缺少解码器或没有实际播放）。
        Reachable => "reachable",
        /// 没有可用依据。
        None => "none",
    }
}

text_enum! {
    /// 源的准入状态。新源默认 `pending`：不可见，也不进推荐池。
    SourceStatus {
        Pending => "pending",
        Admitted => "admitted",
        Suspended => "suspended",
        Rejected => "rejected",
    }
}

text_enum! {
    /// 探针样本的种类。
    SampleKind {
        Cover => "cover",
        Video => "video",
        Audio => "audio",
        Image => "image",
        /// 源站的嵌入播放页。
        Embed => "embed",
        /// 源站的作品页，只作为“去源站看”的依据，不在浏览器里检查。
        Page => "page",
    }
}

text_enum! {
    /// 一个样本在一台设备上的检查结论。
    Outcome {
        /// 实际播放或显示成功。
        Played => "played",
        /// 地址能直接取到，但没有实际播放成功的证据。
        Reachable => "reachable",
        Failed => "failed",
        /// 这台设备的浏览器不具备检查条件，不计入通过率。
        Unsupported => "unsupported",
        Skipped => "skipped",
    }
}

text_enum! {
    /// 媒体地址的封装形式。
    Format {
        /// 单个文件，浏览器可以直接播放（MP4、WebM、MP3 等）。
        File => "file",
        Hls => "hls",
    }
}

/// 仓库的大分类里，第一批纳入推荐的十一个。
pub const FIRST_BATCH_CATEGORIES: [&str; 11] = [
    "gallery",
    "illustration",
    "doujin",
    "anime",
    "jav",
    "adult",
    "shortvideo",
    "aiDrama",
    "recording",
    "asmr",
    "novel",
];

/// 整类不收录的分类：吃瓜图文（含未经同意的真人内容的风险）和直播。
pub const EXCLUDED_CATEGORIES: [&str; 2] = ["feed", "live"];

pub fn category_in_scope(category: &str) -> bool {
    FIRST_BATCH_CATEGORIES.contains(&category)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips() {
        for class in ClientClass::ALL {
            assert_eq!(ClientClass::parse(class.as_str()), Some(*class));
        }
        assert_eq!(Way::parse("direct"), Some(Way::Direct));
        assert_eq!(Way::parse("relay"), None);
        assert_eq!(
            serde_json::to_string(&Way::External).unwrap(),
            "\"external\""
        );
        assert_eq!(
            serde_json::from_str::<Outcome>("\"played\"").unwrap(),
            Outcome::Played
        );
    }

    #[test]
    fn user_agents_map_to_classes() {
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";
        let android = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36";
        let desktop = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
        assert_eq!(ClientClass::from_user_agent(iphone), ClientClass::Ios);
        assert_eq!(ClientClass::from_user_agent(android), ClientClass::Android);
        assert_eq!(ClientClass::from_user_agent(desktop), ClientClass::Desktop);
        assert_eq!(ClientClass::from_user_agent(""), ClientClass::Desktop);
    }

    #[test]
    fn scope_excludes_gossip_and_live() {
        for category in EXCLUDED_CATEGORIES {
            assert!(!category_in_scope(category));
        }
        assert!(category_in_scope("jav"));
        assert!(!category_in_scope("tavern"));
        assert_eq!(Part::for_media_kind("voice"), Some(Part::Audio));
        assert_eq!(Part::for_media_kind("novel"), Some(Part::Text));
        assert_eq!(Part::for_media_kind("game"), None);
    }
}
