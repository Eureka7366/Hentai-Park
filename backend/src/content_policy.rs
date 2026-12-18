//! 内容底线的第一层：按文字丢弃不收录的内容。
//!
//! 涉及未成年人（或外观、设定为未成年人）的内容，以及未经同意的真人内容，不进入后台。
//! 这里只看源站给的标题、简介、标签和作者，是粗筛；词表在 `policy/blocked_terms.txt`。

/// 编译进程序的词表。
const BUILTIN_TERMS: &str = include_str!("../policy/blocked_terms.txt");

#[derive(Clone, Debug)]
pub struct ContentPolicy {
    /// 整词匹配的词，已规范化成 `" word word "` 的形式。
    words: Vec<String>,
    /// 子串匹配的词，已转成小写。
    substrings: Vec<String>,
}

impl ContentPolicy {
    pub fn builtin() -> Self {
        Self::parse(BUILTIN_TERMS)
    }

    pub fn parse(text: &str) -> Self {
        let mut words = Vec::new();
        let mut substrings = Vec::new();
        for line in text.lines() {
            let term = line.trim();
            if term.is_empty() || term.starts_with('#') {
                continue;
            }
            if term
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b' ')
            {
                words.push(normalize_words(term));
            } else {
                substrings.push(term.to_lowercase());
            }
        }
        Self { words, substrings }
    }

    pub fn len(&self) -> usize {
        self.words.len() + self.substrings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 任何一段文字命中词表就返回命中的词。
    pub fn blocked_term<'a>(&self, texts: impl IntoIterator<Item = &'a str>) -> Option<&str> {
        for text in texts {
            if text.is_empty() {
                continue;
            }
            let lowered = text.to_lowercase();
            if let Some(term) = self
                .substrings
                .iter()
                .find(|term| lowered.contains(term.as_str()))
            {
                return Some(term);
            }
            let normalized = normalize_words(&lowered);
            if let Some(term) = self
                .words
                .iter()
                .find(|term| normalized.contains(term.as_str()))
            {
                return Some(term.trim());
            }
        }
        None
    }
}

/// 把文字变成 `" word word "`：只有英文字母和数字组成词，其余字符（包括中日韩文字）都当作分隔，
/// 这样紧贴着中文的英文词（如“JK制服”）也能按整词匹配。
fn normalize_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push(' ');
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_space && !out.ends_with(' ') {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            pending_space = true;
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_list_loads() {
        let policy = ContentPolicy::builtin();
        assert!(policy.len() > 50);
        assert!(!policy.is_empty());
    }

    #[test]
    fn blocks_minor_related_terms_in_any_field() {
        let policy = ContentPolicy::builtin();
        for text in [
            "Cute LOLI cosplay",
            "shota x onee-san",
            "某某 萝莉 合集",
            "ロリ系 新作",
            "underage",
            "pre-teen",
            "Under-Age",
            "loli合集",
            "kids",
            "未成年",
            "junior-idol image video",
        ] {
            assert!(policy.blocked_term([text]).is_some(), "应当拦下：{text}");
        }
        assert_eq!(
            policy.blocked_term(["普通标题", "", "tag: lolicon"]),
            Some("lolicon")
        );
    }

    #[test]
    fn blocks_non_consensual_real_person_terms() {
        let policy = ContentPolicy::builtin();
        for text in [
            "Hidden-Cam in hotel",
            "spycam",
            "商场偷拍",
            "盗撮",
            "DeepFake of a singer",
            "AI换脸",
            "revenge  porn",
        ] {
            assert!(policy.blocked_term([text]).is_some(), "应当拦下：{text}");
        }
    }

    #[test]
    fn whole_word_terms_do_not_match_inside_other_words() {
        let policy = ContentPolicy::builtin();
        for text in [
            "Skid Row live",
            "kidnapped (movie title)",
            "Minority Report",
            "childish gambino",
            "lolipop",
            "Milf next door",
            "办公室 OL 黑丝",
            "人妻 熟女",
            "College roommates",
            // 高中生、制服是成年演员的题材，文字上不拦；年龄由封面识别判断。
            "女子高生 制服",
            "JK制服",
            "schoolgirl uniform",
            "",
        ] {
            assert_eq!(policy.blocked_term([text]), None, "不该拦下：{text}");
        }
    }

    #[test]
    fn custom_lists_parse_comments_and_blank_lines() {
        let policy = ContentPolicy::parse("# 注释\n\nFoo Bar\n禁词\n");
        assert_eq!(policy.len(), 2);
        assert_eq!(policy.blocked_term(["a foo-bar b"]), Some("foo bar"));
        assert_eq!(policy.blocked_term(["这是禁词吗"]), Some("禁词"));
        assert_eq!(policy.blocked_term(["foobar"]), None);
    }
}
