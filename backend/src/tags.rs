//! 标签：把源站的标签归一成统一的标签，并按规则补方向、地域和肤色。
//!
//! 归一分三步：仓库的标签词包（按站点，译成简体中文）→ 别名表（跨站合并同义写法）→
//! 清理后的原文。原始标签仍然保存在 `items.source_tags`，这里只产生推荐和搜索用的那一份。

use std::{collections::HashMap, fs, io, path::Path};

use serde_json::Value;

const BUILTIN_ALIASES: &str = include_str!("../policy/tag_aliases.txt");
const BUILTIN_FACETS: &str = include_str!("../policy/facet_rules.txt");

/// 一条作品最多保留的归一标签数。
pub const MAX_TAGS: usize = 32;
const MAX_TAG_CHARS: usize = 32;
/// 单个词包文件的上限，与仓库对词包的限制一致。
const MAX_PACK_BYTES: u64 = 8 * 1024 * 1024;

/// 说的是人或元数据、不描述内容的命名空间：作者另有字段，语言另有字段。
const DROPPED_NAMESPACES: [&str; 6] = [
    "artist",
    "group",
    "language",
    "cosplayer",
    "reclass",
    "uploader",
];
/// 描述内容的命名空间，归一时去掉前缀。
const CONTENT_NAMESPACES: [&str; 8] = [
    "tag",
    "female",
    "male",
    "mixed",
    "other",
    "parody",
    "character",
    "location",
];
/// 没有命名空间的标签在词包里按这个顺序找。
const LOOKUP_ORDER: [&str; 5] = ["tag", "female", "mixed", "other", "male"];
/// 没有自己词包的图库和同人站，借用这个站的词包（它们多半沿用同一套英文标签）。
const SHARED_COMIC_PACK: &str = "ehentai";

/// 实拍类的分类：地域只对它们有意义。
/// 真人内容的分类。地域只对它们有意义。
pub const REAL_CATEGORIES: [&str; 5] = ["jav", "adult", "shortvideo", "recording", "gallery"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facets {
    pub region: &'static str,
    pub skin: &'static str,
}

#[derive(Clone, Debug)]
struct FacetRule {
    region: bool,
    value: &'static str,
    /// 与整个标签比较的词（已清理）。
    tags: Vec<String>,
    /// 还要在标题里按子串找的词。
    title_terms: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TagBook {
    /// 站点 → 词包（键已转小写，形如 `female:big breasts`）。
    packs: HashMap<String, HashMap<String, String>>,
    aliases: HashMap<String, String>,
    facet_rules: Vec<FacetRule>,
}

impl TagBook {
    /// 只带编译进程序的别名表和规则，没有词包。
    pub fn builtin() -> Self {
        let mut book = Self::default();
        for line in lines(BUILTIN_ALIASES) {
            let Some((canonical, aliases)) = line.split_once('=') else {
                continue;
            };
            let canonical = canonical.trim();
            for alias in aliases.split('|').chain([canonical]) {
                let alias = clean(alias);
                if !alias.is_empty() {
                    book.aliases.insert(alias, canonical.to_owned());
                }
            }
        }
        for line in lines(BUILTIN_FACETS) {
            let Some((head, terms)) = line.split_once('=') else {
                continue;
            };
            let mut head = head.split_whitespace();
            let (Some(dimension), Some(value)) = (head.next(), head.next()) else {
                continue;
            };
            let Some(value) = facet_value(dimension, value) else {
                continue;
            };
            let mut rule = FacetRule {
                region: dimension == "region",
                value,
                tags: Vec::new(),
                title_terms: Vec::new(),
            };
            for term in terms.split('|').map(str::trim) {
                match term.strip_prefix('*') {
                    Some(term) => rule.title_terms.push(term.to_lowercase()),
                    None if !term.is_empty() => rule.tags.push(clean(term)),
                    None => {}
                }
            }
            book.facet_rules.push(rule);
        }
        book
    }

    /// 读入仓库的标签词包目录（`<站点>/zh-Hans.json`）。返回读到的词条数。
    /// 目录不存在不算错：没有词包时只用别名表。
    pub fn load_packs(&mut self, dir: &Path) -> io::Result<usize> {
        let mut total = 0;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let file = entry.path().join("zh-Hans.json");
            let Ok(meta) = fs::metadata(&file) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_PACK_BYTES {
                continue;
            }
            let Ok(value) = serde_json::from_slice::<Value>(&fs::read(&file)?) else {
                tracing::warn!(file = %file.display(), "标签词包不是合法的 JSON，已跳过");
                continue;
            };
            total += self.add_pack(&entry.file_name().to_string_lossy(), &value);
        }
        Ok(total)
    }

    /// 加入一个词包，返回收下的词条数。
    pub fn add_pack(&mut self, source: &str, pack: &Value) -> usize {
        let Some(tags) = pack["tags"].as_object() else {
            return 0;
        };
        let map = self.packs.entry(source.to_owned()).or_default();
        let before = map.len();
        for (key, label) in tags {
            let label = label.as_str().map(str::trim).unwrap_or_default();
            if label.is_empty() || label.chars().count() > MAX_TAG_CHARS {
                continue;
            }
            map.insert(key.to_lowercase(), label.to_owned());
        }
        map.len() - before
    }

    pub fn pack_count(&self) -> usize {
        self.packs.len()
    }

    /// 把一个源站标签归一。不描述内容的（作者、语言等）和没法用的返回 `None`。
    pub fn normalize(&self, source: &str, kind: &str, raw: &str) -> Option<String> {
        let raw = raw.trim().trim_start_matches(['#', '＃']).trim();
        if raw.is_empty() {
            return None;
        }
        let lowered = raw.to_lowercase();
        let (namespace, label) = match lowered.split_once(':') {
            Some((namespace, label)) if DROPPED_NAMESPACES.contains(&namespace) => {
                let _ = label;
                return None;
            }
            Some((namespace, label)) if CONTENT_NAMESPACES.contains(&namespace) => {
                (Some(namespace), label.trim())
            }
            _ => (None, lowered.as_str()),
        };
        let from_pack = |pack: &str| {
            let pack = self.packs.get(pack)?;
            match namespace {
                Some(namespace) => pack.get(&format!("{namespace}:{label}")),
                None => LOOKUP_ORDER
                    .iter()
                    .find_map(|namespace| pack.get(&format!("{namespace}:{label}")))
                    .or_else(|| pack.get(label)),
            }
        };
        let translated = from_pack(source).or_else(|| {
            (kind == "comic" && source != SHARED_COMIC_PACK)
                .then(|| from_pack(SHARED_COMIC_PACK))
                .flatten()
        });
        let cleaned = clean(translated.map(String::as_str).unwrap_or(label));
        let tag = match self.aliases.get(&cleaned) {
            Some(canonical) => canonical.clone(),
            // 词包的译文保留原样（大小写、专名）；没有词包的用清理后的原文。
            None => translated.cloned().unwrap_or(cleaned),
        };
        let chars = tag.chars().count();
        if chars == 0 || chars > MAX_TAG_CHARS || tag.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        Some(tag)
    }

    /// 归一一条作品的全部标签：去重、限数量，保持源站给的顺序。
    pub fn normalize_all(&self, source: &str, kind: &str, raw: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for tag in raw {
            if let Some(tag) = self.normalize(source, kind, tag) {
                if !out.contains(&tag) {
                    out.push(tag);
                    if out.len() == MAX_TAGS {
                        break;
                    }
                }
            }
        }
        out
    }

    /// 搜索词按同一套别名归一，这样搜“big tits”和搜“巨乳”找到的是同一批。
    pub fn canonical_query(&self, text: &str) -> Option<String> {
        self.aliases.get(&clean(text)).cloned()
    }

    /// 来源没给标签时，也用同义词匹配标题，避免过短的英文缩写误命中。
    pub fn query_aliases(&self, text: &str) -> impl Iterator<Item = &str> {
        let canonical = self.canonical_query(text);
        self.aliases.iter().filter_map(move |(alias, tag)| {
            (Some(tag) == canonical.as_ref() && alias.len() >= 3).then_some(alias.as_str())
        })
    }

    /// 只从受控别名表提取搜索提示，与查询时匹配标题的词保持一致。
    pub fn title_suggestions<'a>(&'a self, title: &'a str) -> impl Iterator<Item = &'a str> {
        self.aliases.iter().filter_map(move |(alias, tag)| {
            (alias.len() >= 3 && title.contains(alias)).then_some(tag.as_str())
        })
    }

    /// 按规则认地域和肤色。认不出的留空。
    pub fn facets(&self, category: &str, title: &str, raw: &[String], tags: &[String]) -> Facets {
        let real = REAL_CATEGORIES.contains(&category);
        let cleaned: Vec<String> = raw
            .iter()
            .map(|tag| {
                let lowered = tag.to_lowercase();
                match lowered.split_once(':') {
                    Some((namespace, label)) if CONTENT_NAMESPACES.contains(&namespace) => {
                        clean(label)
                    }
                    _ => clean(&lowered),
                }
            })
            .chain(tags.iter().map(|tag| clean(tag)))
            .collect();
        let title = title.to_lowercase();
        let mut facets = Facets::default();
        for rule in &self.facet_rules {
            // 地域只对实拍类有意义；二次元作品里的“日本”说的不是出演的人。
            if rule.region && !real {
                continue;
            }
            let slot = if rule.region {
                &mut facets.region
            } else {
                &mut facets.skin
            };
            if !slot.is_empty() {
                continue;
            }
            let hit = rule.tags.iter().any(|term| cleaned.contains(term))
                || (rule.region && rule.title_terms.iter().any(|term| title.contains(term)));
            if hit {
                *slot = rule.value;
            }
        }
        if facets.region.is_empty() && category == "jav" {
            facets.region = "jp";
        }
        facets
    }
}

/// 封面方向。没有宽高比时按作品类型给不出结论，留空。
pub fn orientation(aspect: Option<f32>) -> &'static str {
    match aspect {
        Some(aspect) if aspect >= 1.15 => "landscape",
        Some(aspect) if aspect <= 0.87 => "portrait",
        Some(_) => "square",
        None => "",
    }
}

/// 地域和肤色的全部取值。规则和封面识别都只能给出这些。
pub const REGIONS: [&str; 7] = ["jp", "cn", "kr", "sea", "western", "latin", "other"];
pub const SKINS: [&str; 3] = ["fair", "tan", "dark"];

fn facet_value(dimension: &str, value: &str) -> Option<&'static str> {
    let values: &[&'static str] = match dimension {
        "region" => &REGIONS,
        "skin" => &SKINS,
        _ => return None,
    };
    values.iter().copied().find(|known| *known == value)
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// 清理成可比较的形式：小写、全角转半角、下划线和连字符当空格、合并空白。
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.trim().chars() {
        let ch = match ch {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch),
            '\u{3000}' => ' ',
            _ => ch,
        };
        if ch.is_whitespace() || ch == '_' || ch == '-' {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.extend(ch.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn book() -> TagBook {
        let mut book = TagBook::builtin();
        book.add_pack(
            "demo",
            &json!({"tags": {"tag:Big-Tits": "大胸", "tag:桐岡さつき": "桐岡さつき", "female:Dark Skin": "褐色皮肤"}}),
        );
        book.add_pack(
            "ehentai",
            &json!({"tags": {"female:stockings": "长筒袜", "artist:pop": "POP", "parody:original": "原创"}}),
        );
        book
    }

    #[test]
    fn different_spellings_become_one_tag() {
        let book = book();
        for raw in [
            "Big Tits",
            "big_tits",
            "#big-tits",
            "ＢＩＧ　ＴＩＴＳ",
            "巨乳",
            "大胸",
        ] {
            assert_eq!(
                book.normalize("other", "video", raw).as_deref(),
                Some("巨乳"),
                "{raw}"
            );
        }
        // 词包译文再过一遍别名表。
        assert_eq!(
            book.normalize("demo", "video", "big-tits").as_deref(),
            Some("巨乳")
        );
        assert_eq!(
            book.normalize("demo", "video", "female:dark skin")
                .as_deref(),
            Some("黑皮")
        );
    }

    #[test]
    fn names_and_unknown_tags_are_kept_as_given() {
        let book = book();
        assert_eq!(
            book.normalize("demo", "video", "桐岡さつき").as_deref(),
            Some("桐岡さつき")
        );
        assert_eq!(
            book.normalize("other", "video", " Some_New-Tag ")
                .as_deref(),
            Some("some new tag")
        );
    }

    #[test]
    fn metadata_namespaces_and_junk_are_dropped() {
        let book = book();
        for raw in [
            "artist:pop",
            "language:chinese",
            "group:x",
            "",
            "  ",
            "#",
            "12345",
        ] {
            assert_eq!(book.normalize("ehentai", "comic", raw), None, "{raw:?}");
        }
        let long = "很".repeat(MAX_TAG_CHARS + 1);
        assert_eq!(book.normalize("other", "video", &long), None);
    }

    #[test]
    fn comic_sites_borrow_the_shared_pack() {
        let book = book();
        assert_eq!(
            book.normalize("hitomi", "comic", "female:stockings")
                .as_deref(),
            Some("长筒袜")
        );
        assert_eq!(
            book.normalize("hitomi", "comic", "parody:original")
                .as_deref(),
            Some("原创")
        );
        // 视频站不借用。
        assert_eq!(
            book.normalize("tube", "video", "parody:original")
                .as_deref(),
            Some("original")
        );
    }

    #[test]
    fn a_work_keeps_order_and_drops_duplicates() {
        let book = book();
        let raw: Vec<String> = ["Big Tits", "busty", "milf", "artist:x", "MILF", "新标签"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            book.normalize_all("other", "video", &raw),
            ["巨乳", "熟女", "新标签"]
        );
        let many: Vec<String> = (0..100).map(|n| format!("tag {n}x")).collect();
        assert_eq!(book.normalize_all("other", "video", &many).len(), MAX_TAGS);
    }

    #[test]
    fn region_and_skin_come_from_tags_and_category() {
        let book = book();
        let strings = |tags: &[&str]| tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        let facets = |category: &str, title: &str, raw: &[&str]| {
            let raw = strings(raw);
            let tags = book.normalize_all("other", "video", &raw);
            book.facets(category, title, &raw, &tags)
        };
        assert_eq!(
            facets("adult", "x", &["Latina", "ebony"]),
            Facets {
                region: "latin",
                skin: "dark"
            }
        );
        assert_eq!(facets("adult", "国产自拍合集", &[]).region, "cn");
        assert_eq!(facets("adult", "x", &["Korean"]).region, "kr");
        // JAV 没有别的依据时算日本；有依据时以依据为准。
        assert_eq!(facets("jav", "x", &[]).region, "jp");
        assert_eq!(facets("jav", "x", &["chinese"]).region, "cn");
        // 二次元不认地域，但肤色标签有效。
        assert_eq!(
            facets("doujin", "日本", &["japanese", "female:dark skin"]),
            Facets {
                region: "",
                skin: "tan"
            }
        );
        assert_eq!(facets("adult", "x", &["blowjob"]), Facets::default());
    }

    #[test]
    fn orientation_follows_cover_aspect() {
        assert_eq!(orientation(Some(1.78)), "landscape");
        assert_eq!(orientation(Some(0.7)), "portrait");
        assert_eq!(orientation(Some(1.0)), "square");
        assert_eq!(orientation(None), "");
    }

    #[test]
    fn search_terms_use_the_same_aliases() {
        let book = book();
        assert_eq!(book.canonical_query("Big-Tits").as_deref(), Some("巨乳"));
        assert_eq!(book.canonical_query("没有的词"), None);
    }

    #[test]
    fn builtin_tables_parse() {
        let book = TagBook::builtin();
        assert!(book.aliases.len() > 200);
        assert!(book.facet_rules.len() >= 10);
        // 别名不能指向两个不同的标签（后写的会悄悄盖掉先写的）。
        let mut seen: HashMap<String, String> = HashMap::new();
        for line in lines(BUILTIN_ALIASES) {
            let (canonical, aliases) = line.split_once('=').unwrap();
            for alias in aliases.split('|') {
                let alias = clean(alias);
                if let Some(previous) = seen.insert(alias.clone(), canonical.trim().to_owned()) {
                    assert_eq!(previous, canonical.trim(), "别名 {alias:?} 出现在两行里");
                }
            }
        }
    }
}
