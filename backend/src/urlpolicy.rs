//! 媒体地址规则：哪些地址可以交给用户的浏览器去直连。
//!
//! 后台只把地址写进 JSON 或跳转头，从不替用户去取。这里保证交出去的地址是公网上的 HTTPS 资源，
//! 不会把浏览器指向内网、带凭据的地址或其它协议。

use url::{Host, Url};

const MAX_URL_BYTES: usize = 4096;

/// 地址规则。正式构建只有 [`MediaUrlPolicy::strict`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaUrlPolicy {
    allow_loopback_http: bool,
}

impl MediaUrlPolicy {
    /// 只接受公网域名上的 HTTPS 地址。
    pub const fn strict() -> Self {
        Self {
            allow_loopback_http: false,
        }
    }

    /// 额外接受本机回环地址上的 HTTP，供演示和端到端测试连接本机的模拟源站。
    #[cfg(feature = "demo")]
    pub const fn demo() -> Self {
        Self {
            allow_loopback_http: true,
        }
    }

    /// 检查一个地址。通过时返回去掉片段的规范形式。
    pub fn check(&self, raw: &str) -> Option<Url> {
        if raw.len() > MAX_URL_BYTES {
            return None;
        }
        let mut url = Url::parse(raw.trim()).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let accepted = match url.scheme() {
            "https" => {
                matches!(url.port_or_known_default(), Some(443 | 1024..=65535))
                    && matches!(url.host(), Some(Host::Domain(domain)) if public_domain(domain))
            }
            "http" if self.allow_loopback_http => match url.host() {
                Some(Host::Ipv4(address)) => address.is_loopback(),
                Some(Host::Domain(domain)) => domain == "localhost",
                _ => false,
            },
            _ => false,
        };
        if !accepted {
            return None;
        }
        url.set_fragment(None);
        Some(url)
    }

    /// 页面安全策略里，媒体、图片和内嵌页面允许的来源。
    pub fn csp_sources(&self) -> &'static str {
        if self.allow_loopback_http {
            "https: http://127.0.0.1:* http://localhost:*"
        } else {
            "https:"
        }
    }
}

fn public_domain(domain: &str) -> bool {
    const PRIVATE_SUFFIXES: [&str; 6] = [
        ".local",
        ".localhost",
        ".internal",
        ".lan",
        ".home.arpa",
        ".invalid",
    ];
    domain.contains('.')
        && !domain.ends_with('.')
        && !PRIVATE_SUFFIXES
            .iter()
            .any(|suffix| domain.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_accepts_public_https_only() {
        let policy = MediaUrlPolicy::strict();
        let ok = policy
            .check("https://cdn.example.com/v/1.mp4?e=1#t=3")
            .unwrap();
        assert_eq!(ok.as_str(), "https://cdn.example.com/v/1.mp4?e=1");
        assert!(policy
            .check("https://cdn.example.com:8443/a.m3u8")
            .is_some());
        for bad in [
            "http://cdn.example.com/a.mp4",
            "https://user:pass@cdn.example.com/a.mp4",
            "https://user@cdn.example.com/a.mp4",
            "https://127.0.0.1/a.mp4",
            "https://[::1]/a.mp4",
            "https://10.0.0.8/a.mp4",
            "https://localhost/a.mp4",
            "https://intranet/a.mp4",
            "https://media.internal/a.mp4",
            "https://printer.local/a.mp4",
            "https://cdn.example.com:80/a.mp4",
            "ftp://cdn.example.com/a.mp4",
            "data:video/mp4;base64,AAAA",
            "blob:https://example.com/1",
            "javascript:alert(1)",
            "//cdn.example.com/a.mp4",
            "/media/play/1",
            "",
        ] {
            assert!(policy.check(bad).is_none(), "不该接受 {bad}");
        }
        assert!(policy
            .check(&format!("https://cdn.example.com/{}", "a".repeat(5000)))
            .is_none());
        assert_eq!(policy.csp_sources(), "https:");
    }

    #[test]
    fn demo_adds_loopback_http_and_nothing_else() {
        let policy = MediaUrlPolicy::demo();
        assert!(policy.check("http://127.0.0.1:9000/open/a.webm").is_some());
        assert!(policy.check("http://localhost:9000/open/a.webm").is_some());
        assert!(policy.check("https://cdn.example.com/a.mp4").is_some());
        assert!(policy.check("http://192.168.1.10/a.webm").is_none());
        assert!(policy.check("http://cdn.example.com/a.webm").is_none());
    }
}
