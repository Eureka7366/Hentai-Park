//! 把仓库本体的版本号带进后台，用来核对插件的 `minAppVersion`。
use std::{env, fs, path::Path};

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("manifest dir");
    let pubspec = Path::new(&manifest).join("../pubspec.yaml");
    println!("cargo:rerun-if-changed={}", pubspec.display());
    println!("cargo:rerun-if-changed=migrations");
    let text = fs::read_to_string(&pubspec).expect("读取仓库根目录的 pubspec.yaml");
    let version = text
        .lines()
        .find_map(|line| line.strip_prefix("version:"))
        .map(|rest| {
            rest.trim()
                .split('+')
                .next()
                .unwrap_or("")
                .trim()
                .to_owned()
        })
        .filter(|v| v.split('.').count() == 3 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .expect("pubspec.yaml 里没有形如 1.2.3 的 version");
    println!("cargo:rustc-env=PARK_APP_VERSION={version}");
}
