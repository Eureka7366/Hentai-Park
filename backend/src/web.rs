//! 前端页面：启动时把构建好的静态文件读进内存，之后只从内存发。
//!
//! 只收页面、脚本、样式、图标和应用清单这几种文件，别的一律不读：
//! 这个目录里即使被放进了视频或图片，也发不出去。

use std::{collections::HashMap, fs, path::Path};

use bytes::Bytes;
use sha2::{Digest, Sha256};

use crate::egress::EgressClass;

const MAX_FILES: usize = 200;

#[derive(Clone, Debug)]
pub struct WebFile {
    pub content_type: &'static str,
    pub body: Bytes,
    /// 内容摘要，用作 ETag。
    pub etag: String,
    /// 文件名里带内容摘要（构建工具生成的），可以让浏览器长期缓存。
    pub immutable: bool,
}

#[derive(Clone, Debug)]
pub struct WebApp {
    pub index: WebFile,
    /// 页面目录下的其他文件，键是相对路径，如 `assets/app-1a2b3c4d.js`。
    files: HashMap<String, WebFile>,
}

/// 按扩展名决定内容类型。不在这张表里的文件不读、不发。
fn content_type(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1 {
        "js" => Some("text/javascript; charset=utf-8"),
        "css" => Some("text/css; charset=utf-8"),
        "svg" => Some("image/svg+xml"),
        "webmanifest" => Some("application/manifest+json"),
        "woff2" => Some("font/woff2"),
        _ => None,
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn file(content_type: &'static str, body: Vec<u8>, immutable: bool) -> WebFile {
    WebFile {
        content_type,
        etag: format!("\"{}\"", &hex::encode(Sha256::digest(&body))[..32]),
        body: Bytes::from(body),
        immutable,
    }
}

impl WebApp {
    /// 读入构建产物目录：`index.html`、根目录下的图标与清单、`assets/` 下的脚本和样式。
    pub fn load(dir: &Path) -> Result<Self, String> {
        let read = |path: &Path, max: usize| -> Result<Vec<u8>, String> {
            let body =
                fs::read(path).map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
            if body.len() > max {
                return Err(format!(
                    "{} 有 {} 字节，超过这类文件的上限 {max}",
                    path.display(),
                    body.len()
                ));
            }
            Ok(body)
        };
        let index = file(
            "text/html; charset=utf-8",
            read(&dir.join("index.html"), EgressClass::Page.max_bytes())?,
            false,
        );
        let mut files = HashMap::new();
        for (folder, immutable) in [("", false), ("assets", true)] {
            let Ok(entries) = fs::read_dir(dir.join(folder)) else {
                continue;
            };
            for entry in entries {
                let entry = entry.map_err(|error| format!("读取页面目录失败：{error}"))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(content_type) = content_type(&name).filter(|_| safe_name(&name)) else {
                    continue;
                };
                if !entry.path().is_file() {
                    continue;
                }
                if files.len() == MAX_FILES {
                    return Err(format!("页面目录里的文件超过 {MAX_FILES} 个"));
                }
                let body = read(&entry.path(), EgressClass::Asset.max_bytes())?;
                let key = if folder.is_empty() {
                    name
                } else {
                    format!("{folder}/{name}")
                };
                files.insert(key, file(content_type, body, immutable));
            }
        }
        Ok(Self { index, files })
    }

    pub fn get(&self, path: &str) -> Option<&WebFile> {
        self.files.get(path)
    }

    pub fn len(&self) -> usize {
        self.files.len() + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_only_page_files() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, body: &[u8]| {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        };
        write("index.html", b"<!doctype html><title>t</title>");
        write("icon.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>");
        write("manifest.webmanifest", b"{}");
        write("assets/app-abc123.js", b"console.log(1)");
        write("assets/app-abc123.css", b"body{}");
        // 这些都不该被读进来。
        write("assets/clip.mp4", b"\0\0\0\x18ftypmp42");
        write("assets/cover.png", b"\x89PNG");
        write("assets/app.js.map", b"{}");
        write("assets/.hidden.js", b"x");
        write("assets/nested/deep.js", b"x");
        let app = WebApp::load(dir.path()).unwrap();
        assert_eq!(app.len(), 5);
        assert_eq!(app.index.content_type, "text/html; charset=utf-8");
        let script = app.get("assets/app-abc123.js").unwrap();
        assert!(script.immutable && script.content_type.starts_with("text/javascript"));
        assert!(!app.get("icon.svg").unwrap().immutable);
        assert_eq!(
            app.get("manifest.webmanifest").unwrap().content_type,
            "application/manifest+json"
        );
        for missing in [
            "assets/clip.mp4",
            "assets/cover.png",
            "assets/app.js.map",
            "assets/nested/deep.js",
            "index.html",
        ] {
            assert!(app.get(missing).is_none(), "{missing}");
        }
        assert!(script.etag.starts_with('"') && script.etag.len() == 34);
    }

    #[test]
    fn refuses_missing_or_oversized_pages() {
        let dir = tempfile::tempdir().unwrap();
        assert!(WebApp::load(dir.path()).unwrap_err().contains("index.html"));
        fs::write(dir.path().join("index.html"), vec![b'a'; 300 * 1024]).unwrap();
        assert!(WebApp::load(dir.path()).unwrap_err().contains("上限"));
        fs::write(dir.path().join("index.html"), b"ok").unwrap();
        fs::create_dir(dir.path().join("assets")).unwrap();
        fs::write(
            dir.path().join("assets/big.js"),
            vec![b'a'; 3 * 1024 * 1024],
        )
        .unwrap();
        assert!(WebApp::load(dir.path()).unwrap_err().contains("上限"));
    }
}
