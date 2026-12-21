//! 模型服务的客户端：把一条对话请求发到配置好的地址，读回回答的文字。
//!
//! 用的是仓库网络层里现成的模型客户端：没有 Cookie、没有磁盘缓存、不跟随跳转，
//! 密钥只发往配置的 HTTPS 地址。除了插件运行时，这是后台唯一向外发请求的地方，
//! 而且只发往这一个地址。

use std::sync::Mutex;

use park_net::Transport;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{ModelError, VisionModel, MAX_REPLY_BYTES};

pub struct HttpModel {
    transport: Transport,
    base: String,
    key: String,
    io: Mutex<tokio::runtime::Runtime>,
    cancel: CancellationToken,
}

impl HttpModel {
    /// `base` 是模型服务的接口地址（到 `/v1` 为止），`key` 是密钥。
    /// 除本机地址外必须是 HTTPS。`proxy` 是后台访问外部用的上游代理。
    pub fn new(base: &str, key: &str, proxy: Option<Url>) -> Result<Self, ModelError> {
        let url = Url::parse(base).map_err(|_| ModelError("接口地址不是一个网址".into()))?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        if !(url.scheme() == "https" || (local && url.scheme() == "http" && key.is_empty())) {
            return Err(ModelError("接口地址要以 https:// 开头".into()));
        }
        let transport = Transport::with_system_trust(proxy, Vec::new())
            .map_err(|error| ModelError(format!("网络层初始化失败：{error}")))?;
        let io = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| ModelError(format!("网络运行时启动失败：{error}")))?;
        Ok(Self {
            transport,
            base: base.trim_end_matches('/').to_owned(),
            key: key.to_owned(),
            io: Mutex::new(io),
            cancel: CancellationToken::new(),
        })
    }
}

impl Drop for HttpModel {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl VisionModel for HttpModel {
    fn reply(&self, body: Vec<u8>) -> Result<String, ModelError> {
        let io = self
            .io
            .lock()
            .map_err(|_| ModelError("网络运行时不可用".into()))?;
        let mut text = String::new();
        let mut too_long = false;
        io.block_on(self.transport.model_reply(
            &self.base,
            &self.key,
            body,
            &self.cancel,
            |piece| {
                if text.len() + piece.len() > MAX_REPLY_BYTES {
                    too_long = true;
                } else {
                    text.push_str(&piece);
                }
            },
        ))
        .map_err(|error| ModelError(error.to_string()))?;
        if too_long {
            // 回答长得离谱：当作空回答，由上层按“回答用不了”处理。
            text.clear();
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vision::{builtin_tags, parse_reply, request_body};

    #[test]
    fn only_https_endpoints_are_accepted() {
        assert!(HttpModel::new("http://models.example.com/v1", "key", None).is_err());
        assert!(HttpModel::new("ftp://models.example.com", "key", None).is_err());
        assert!(HttpModel::new("not a url", "key", None).is_err());
        // 本机地址可以不加密，但不能带密钥。
        assert!(HttpModel::new("http://127.0.0.1:9/v1", "key", None).is_err());
        assert!(HttpModel::new("http://127.0.0.1:9/v1", "", None).is_ok());
        assert!(HttpModel::new("https://models.example.com/v1", "key", None).is_ok());
    }

    /// 对着真实的模型服务问一次，确认请求格式对得上。平时不跑：
    /// `PARK_VISION_SMOKE_BASE`、`PARK_VISION_SMOKE_MODEL`（以及需要时的 `_KEY`、`_PROXY`）
    /// 都设置了，再加 `--ignored` 才跑。发出去的是一张合成的色块图。
    #[test]
    #[ignore = "需要真实的模型服务"]
    fn a_real_model_answers_in_the_agreed_format() {
        let get = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let (Some(base), Some(model)) = (
            get("PARK_VISION_SMOKE_BASE"),
            get("PARK_VISION_SMOKE_MODEL"),
        ) else {
            panic!("没有设置 PARK_VISION_SMOKE_BASE 和 PARK_VISION_SMOKE_MODEL");
        };
        let proxy = get("PARK_VISION_SMOKE_PROXY").map(|proxy| Url::parse(&proxy).unwrap());
        let key = get("PARK_VISION_SMOKE_KEY").unwrap_or_default();
        let picture = image::RgbImage::from_fn(360, 240, |x, y| {
            image::Rgb([(x / 2) as u8, (y / 2) as u8, 160])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 70)
            .encode_image(&picture)
            .unwrap();
        let tags = builtin_tags();
        let client = HttpModel::new(&base, &key, proxy).unwrap();
        let reply = client.reply(request_body(&model, &tags, &jpeg)).unwrap();
        println!("模型的回答：{reply}");
        let verdict = parse_reply(&reply, &tags).expect("回答应当是约定的格式");
        assert!(!verdict.minor && !verdict.real, "{verdict:?}");
    }
}
