//! 启动配置，全部来自环境变量（`PARK_BACKEND_*`）。
//!
//! 出口检查的类别、白名单和体积上限不是配置项：它们是代码里的常量。

use std::{net::SocketAddr, path::PathBuf, time::Duration};

use url::Url;

/// 管理口令的最短长度。
pub const MIN_ADMIN_TOKEN_CHARS: usize = 24;
/// 没有设置 `PARK_BACKEND_LISTEN` 时的监听地址：只对本机开放。
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8787";

#[derive(Clone, Debug)]
pub struct Config {
    pub listen: SocketAddr,
    pub database_url: String,
    pub db_connections: u32,
    /// 插件运行时的数据目录。
    pub data_dir: PathBuf,
    /// 插件包目录（仓库的 `assets/sources`）。
    pub sources_dir: PathBuf,
    /// 运行时垫片文件。
    pub polyfills: PathBuf,
    /// 标签词包目录（仓库的 `assets/tag_translations`）。目录不存在时只用内置的别名表。
    pub tag_packs_dir: PathBuf,
    /// 前端构建产物的目录（`web/dist`）。不设置时后台只有接口，没有页面。
    pub web_dir: Option<PathBuf>,
    pub admin_token: Option<String>,
    /// 插件访问源站用的上游代理。只影响后台取列表和地址，不影响用户的浏览器。
    pub proxy: Option<Url>,
    pub adult_confirmed: bool,
    /// 定时抓取的间隔；`None` 表示关闭。
    pub crawl_interval: Option<Duration>,
    pub crawl_pages: u32,
    pub host_concurrency: usize,
    /// 每轮抓取之后最多做几张封面小图；0 表示不自动做。
    pub thumbs_per_round: usize,
    /// 封面小图最多占多少磁盘（MiB）。
    pub thumbs_max_mb: u64,
    /// 给所有作品都存小图，而不只是浏览器取不到封面的那些。
    pub thumbs_all: bool,
    /// 封面识别用的模型服务；三项都设置了才打开。
    pub vision: Option<VisionConfig>,
    /// 每轮抓取之后最多让模型看几张封面；0 表示不自动做。
    pub vision_per_round: usize,
    /// 一天最多让模型看几张封面。
    pub vision_daily_max: usize,
}

/// 封面识别用的模型服务。
#[derive(Clone, PartialEq, Eq)]
pub struct VisionConfig {
    /// OpenAI 兼容接口的地址，到 `/v1` 为止。
    pub base: String,
    pub key: String,
    pub model: String,
}

impl std::fmt::Debug for VisionConfig {
    // 密钥不进日志。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VisionConfig")
            .field("base", &self.base)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("缺少环境变量 {0}")]
    Missing(&'static str),
    #[error("环境变量 {0} 的值不对：{1}")]
    Invalid(&'static str, &'static str),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// 从任意来源读取，便于测试。空字符串等同于没有设置。
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let get = |name: &'static str| {
            lookup(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let number = |name: &'static str, default: u64, min: u64, max: u64| match get(name) {
            None => Ok(default),
            Some(text) => text
                .parse::<u64>()
                .ok()
                .filter(|value| (min..=max).contains(value))
                .ok_or(ConfigError::Invalid(name, "不是范围内的整数")),
        };
        let flag = |name: &'static str| match get(name).as_deref() {
            None | Some("0" | "false" | "no") => Ok(false),
            Some("1" | "true" | "yes") => Ok(true),
            Some(_) => Err(ConfigError::Invalid(name, "只能是 1 或 0")),
        };

        let listen = get("PARK_BACKEND_LISTEN")
            .unwrap_or_else(|| DEFAULT_LISTEN.to_owned())
            .parse()
            .map_err(|_| ConfigError::Invalid("PARK_BACKEND_LISTEN", "要写成 地址:端口"))?;
        let database_url = get("PARK_BACKEND_DATABASE_URL")
            .ok_or(ConfigError::Missing("PARK_BACKEND_DATABASE_URL"))?;
        if !(database_url.starts_with("postgres://") || database_url.starts_with("postgresql://")) {
            return Err(ConfigError::Invalid(
                "PARK_BACKEND_DATABASE_URL",
                "要以 postgres:// 开头",
            ));
        }
        let data_dir =
            PathBuf::from(get("PARK_BACKEND_DATA_DIR").unwrap_or_else(|| "data".to_owned()));
        let sources_dir = PathBuf::from(
            get("PARK_BACKEND_SOURCES_DIR").unwrap_or_else(|| "../assets/sources".to_owned()),
        );
        let polyfills = PathBuf::from(
            get("PARK_BACKEND_POLYFILLS").ok_or(ConfigError::Missing("PARK_BACKEND_POLYFILLS"))?,
        );
        let tag_packs_dir = PathBuf::from(
            get("PARK_BACKEND_TAG_PACKS_DIR")
                .unwrap_or_else(|| "../assets/tag_translations".to_owned()),
        );
        let admin_token = get("PARK_BACKEND_ADMIN_TOKEN");
        if admin_token
            .as_ref()
            .is_some_and(|token| token.chars().count() < MIN_ADMIN_TOKEN_CHARS)
        {
            return Err(ConfigError::Invalid(
                "PARK_BACKEND_ADMIN_TOKEN",
                "太短，至少 24 个字符",
            ));
        }
        let proxy = match get("PARK_BACKEND_PROXY") {
            None => None,
            Some(text) => Some(
                Url::parse(&text)
                    .ok()
                    .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
                    .ok_or(ConfigError::Invalid(
                        "PARK_BACKEND_PROXY",
                        "要是 http 或 https 代理地址（运行时只支持 CONNECT 代理）",
                    ))?,
            ),
        };
        let crawl_interval =
            match number("PARK_BACKEND_CRAWL_INTERVAL_SECS", 1800, 0, 7 * 24 * 3600)? {
                0 => None,
                // 再短就是在刷源站了。
                1..=299 => {
                    return Err(ConfigError::Invalid(
                        "PARK_BACKEND_CRAWL_INTERVAL_SECS",
                        "不能短于 300 秒；0 表示关闭",
                    ))
                }
                seconds => Some(Duration::from_secs(seconds)),
            };
        let vision = match (
            get("PARK_BACKEND_VISION_BASE"),
            get("PARK_BACKEND_VISION_KEY"),
            get("PARK_BACKEND_VISION_MODEL"),
        ) {
            (None, None, None) => None,
            (Some(base), Some(key), Some(model)) => {
                if !Url::parse(&base).is_ok_and(|url| url.scheme() == "https" && url.has_host()) {
                    return Err(ConfigError::Invalid(
                        "PARK_BACKEND_VISION_BASE",
                        "要是 https 地址，例如 https://api.example.com/v1",
                    ));
                }
                Some(VisionConfig { base, key, model })
            }
            _ => {
                return Err(ConfigError::Invalid(
                    "PARK_BACKEND_VISION_BASE",
                    "封面识别要同时设置 VISION_BASE、VISION_KEY 和 VISION_MODEL",
                ))
            }
        };
        Ok(Self {
            listen,
            database_url,
            db_connections: number("PARK_BACKEND_DB_CONNECTIONS", 10, 1, 200)? as u32,
            data_dir,
            sources_dir,
            polyfills,
            tag_packs_dir,
            web_dir: get("PARK_BACKEND_WEB_DIR").map(PathBuf::from),
            admin_token,
            proxy,
            adult_confirmed: flag("PARK_BACKEND_ADULT_CONFIRMED")?,
            crawl_interval,
            crawl_pages: number("PARK_BACKEND_CRAWL_PAGES", 1, 1, 5)? as u32,
            host_concurrency: number("PARK_BACKEND_HOST_CONCURRENCY", 4, 1, 32)? as usize,
            thumbs_per_round: number("PARK_BACKEND_THUMBS_PER_ROUND", 200, 0, 5000)? as usize,
            thumbs_max_mb: number("PARK_BACKEND_THUMBS_MAX_MB", 2048, 16, 1_000_000)?,
            // 不写就是全部都存；写 0 才只存浏览器取不到的。
            thumbs_all: get("PARK_BACKEND_THUMBS_ALL").is_none()
                || flag("PARK_BACKEND_THUMBS_ALL")?,
            vision,
            vision_per_round: number("PARK_BACKEND_VISION_PER_ROUND", 100, 0, 2000)? as usize,
            vision_daily_max: number("PARK_BACKEND_VISION_DAILY_MAX", 1000, 1, 100_000)? as usize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        Config::from_lookup(|name| map.get(name).cloned())
    }

    const BASE: [(&str, &str); 2] = [
        ("PARK_BACKEND_DATABASE_URL", "postgres://park@db/park"),
        ("PARK_BACKEND_POLYFILLS", "/srv/park/park_polyfills.js"),
    ];

    fn with(extra: &[(&'static str, &'static str)]) -> Result<Config, ConfigError> {
        let mut pairs = BASE.to_vec();
        pairs.extend_from_slice(extra);
        config(&pairs)
    }

    #[test]
    fn defaults_are_conservative() {
        let config = with(&[]).unwrap();
        assert_eq!(config.listen.to_string(), "127.0.0.1:8787");
        assert_eq!(config.admin_token, None);
        assert_eq!(config.crawl_interval, Some(Duration::from_secs(1800)));
        assert_eq!(config.crawl_pages, 1);
        assert!(!config.adult_confirmed);
        assert_eq!(config.proxy, None);
        // 封面小图默认所有作品都做，并且有磁盘上限。
        assert!(config.thumbs_all);
        assert_eq!((config.thumbs_per_round, config.thumbs_max_mb), (200, 2048));
        // 封面识别不配置就不做；配置了也有每轮和每天的上限。
        assert_eq!(config.vision, None);
        assert_eq!(
            (config.vision_per_round, config.vision_daily_max),
            (100, 1000)
        );
    }

    #[test]
    fn required_values_are_checked() {
        assert_eq!(
            config(&[]).unwrap_err(),
            ConfigError::Missing("PARK_BACKEND_DATABASE_URL")
        );
        assert_eq!(
            config(&[("PARK_BACKEND_DATABASE_URL", "postgres://park@db/park")]).unwrap_err(),
            ConfigError::Missing("PARK_BACKEND_POLYFILLS")
        );
        assert!(matches!(
            config(&[
                ("PARK_BACKEND_DATABASE_URL", "mysql://park@db/park"),
                ("PARK_BACKEND_POLYFILLS", "p.js")
            ]),
            Err(ConfigError::Invalid("PARK_BACKEND_DATABASE_URL", _))
        ));
    }

    #[test]
    fn values_are_validated() {
        assert!(matches!(
            with(&[("PARK_BACKEND_ADMIN_TOKEN", "short")]),
            Err(ConfigError::Invalid("PARK_BACKEND_ADMIN_TOKEN", _))
        ));
        let token = "0123456789abcdef01234567";
        assert_eq!(
            with(&[("PARK_BACKEND_ADMIN_TOKEN", token)])
                .unwrap()
                .admin_token
                .as_deref(),
            Some(token)
        );
        assert_eq!(
            with(&[("PARK_BACKEND_CRAWL_INTERVAL_SECS", "0")])
                .unwrap()
                .crawl_interval,
            None
        );
        assert!(with(&[("PARK_BACKEND_CRAWL_INTERVAL_SECS", "60")]).is_err());
        assert!(with(&[("PARK_BACKEND_CRAWL_PAGES", "9")]).is_err());
        assert!(with(&[("PARK_BACKEND_LISTEN", "8787")]).is_err());
        assert!(with(&[("PARK_BACKEND_THUMBS_MAX_MB", "1")]).is_err());
        let vision = [
            ("PARK_BACKEND_VISION_BASE", "https://models.example.com/v1"),
            ("PARK_BACKEND_VISION_KEY", "demo-key"),
            ("PARK_BACKEND_VISION_MODEL", "demo-vision"),
        ];
        let config = with(&vision).unwrap();
        assert_eq!(config.vision.as_ref().unwrap().model, "demo-vision");
        assert!(
            !format!("{config:?}").contains("demo-key"),
            "密钥不该出现在调试输出里"
        );
        // 只设一部分，或者不是 https：拒绝启动，而不是悄悄不做。
        assert!(with(&vision[..2]).is_err());
        assert!(with(&[
            ("PARK_BACKEND_VISION_BASE", "http://models.example.com/v1"),
            vision[1],
            vision[2]
        ])
        .is_err());
        assert_eq!(
            with(&[("PARK_BACKEND_THUMBS_PER_ROUND", "0")])
                .unwrap()
                .thumbs_per_round,
            0
        );
        assert!(with(&[("PARK_BACKEND_ADULT_CONFIRMED", "maybe")]).is_err());
        assert!(
            with(&[("PARK_BACKEND_ADULT_CONFIRMED", "1")])
                .unwrap()
                .adult_confirmed
        );
        assert!(with(&[("PARK_BACKEND_PROXY", "socks5://proxy.example.com:1080")]).is_err());
        assert_eq!(
            with(&[("PARK_BACKEND_PROXY", "http://proxy.example.com:3128")])
                .unwrap()
                .proxy
                .unwrap()
                .port(),
            Some(3128)
        );
        // 空值等同于没有设置。
        assert_eq!(
            with(&[("PARK_BACKEND_ADMIN_TOKEN", "  ")])
                .unwrap()
                .admin_token,
            None
        );
    }
}
