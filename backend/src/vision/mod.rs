//! 封面识别：让一个便宜的图像模型看一眼封面，补出地域、肤色和几个看得见的标签。
//!
//! 围绕成本设计：
//!
//! * 发给模型的是一张很小的封面图（和封面小图同一个规格，不超过 120 KiB），一条固定的提问，
//!   回答限制在一小段 JSON 里。一条作品只看一次，结论存进数据库大家共用。
//! * 一张一张地看，每轮有上限，每天有上限；模型服务不通时这一轮立刻停，不把名单烧完。
//! * 模型只能从固定的取值和词表里挑；表外的回答一律丢弃，所以结论不会越攒越乱。
//!
//! 发出去的只有封面的缩小图，没有标题、编号、来源或任何用户信息。视频和音频与这里无关。
//! 画面里的人看起来像未成年人的，不打标签，直接标记为不展示。

pub mod client;

use std::{sync::Arc, time::Duration};

use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::{
    state::AppState,
    store::{self, items::ItemRow},
    tags::{REAL_CATEGORIES, REGIONS, SKINS},
    thumbs::{self, ThumbError},
};

const BUILTIN_TAGS: &str = include_str!("../../policy/vision_tags.txt");
/// 一条作品最多收模型给的几个标签。
pub const MAX_TAGS: usize = 6;
/// 回答的长度上限（字节）。正常的回答只有一两百个字节。
pub const MAX_REPLY_BYTES: usize = 4096;
/// 回答用不了的作品过这么多天再看一次。
pub const RETRY_DAYS: i32 = 30;
/// 两条之间歇一下。
const PAUSE: Duration = Duration::from_millis(200);
/// 连着这么多条都没问通模型，就认为服务不通，这一轮到此为止。
const MAX_OUTAGE: usize = 3;

/// 模型服务出的问题。和“回答用不了”不同：这类问题不记在作品头上，下一轮再试。
#[derive(Debug, thiserror::Error)]
#[error("模型服务不可用：{0}")]
pub struct ModelError(pub String);

/// 一个能看图回答的模型。正式实现见 [`client::HttpModel`]；测试里换成假的。
pub trait VisionModel: Send + Sync {
    /// 发一条对话请求（OpenAI 兼容格式的正文），拿回模型回答的文字。阻塞调用。
    fn reply(&self, body: Vec<u8>) -> Result<String, ModelError>;
}

/// 封面识别的配置：用哪个模型，以及它能挑的标签。
pub struct Vision {
    pub model: Arc<dyn VisionModel>,
    /// 模型的名字，写进请求里。
    pub name: String,
    pub tags: Vec<String>,
}

impl Vision {
    pub fn new(model: Arc<dyn VisionModel>, name: &str) -> Self {
        Self {
            model,
            name: name.to_owned(),
            tags: builtin_tags(),
        }
    }
}

pub fn builtin_tags() -> Vec<String> {
    BUILTIN_TAGS
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// 模型对一张封面的结论，已经按固定取值筛过。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// 画面里的人看起来像未成年人。
    pub minor: bool,
    /// 画面是真人（照片、视频截图）。
    pub real: bool,
    pub region: &'static str,
    pub skin: &'static str,
    pub tags: Vec<String>,
}

/// 发给模型的请求正文。图片以内嵌的方式带上，模型服务不需要再去任何地方取图。
pub fn request_body(model: &str, tags: &[String], jpeg: &[u8]) -> Vec<u8> {
    let question = format!(
        "Look at this cover image and answer with one JSON object with exactly these keys:\n\
         \"subject\": \"real\" (photo or video frame of real people), \"drawn\" (anime, illustration, \
         game or 3D render) or \"none\" (no person visible).\n\
         \"minor\": true if any person looks like a child or looks under 18, otherwise false.\n\
         \"region\": apparent origin of the main person, one of {regions}, or \"\" when unsure or \
         when subject is not \"real\".\n\
         \"skin\": apparent skin tone of the main person, one of {skins}, or \"\" when unsure.\n\
         \"tags\": at most {MAX_TAGS} entries copied exactly from this list, only those clearly \
         visible, or []: {tags}\n\
         Output the JSON object only.",
        regions = REGIONS.join(", "),
        skins = SKINS.join(", "),
        tags = tags.join("、"),
    );
    let image = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(jpeg)
    );
    json!({
        "model": model,
        "stream": true,
        "messages": [
            {"role": "system", "content": "You label cover images for a media catalogue. Reply with JSON only."},
            {"role": "user", "content": [
                {"type": "text", "text": question},
                {"type": "image_url", "image_url": {"url": image, "detail": "low"}}
            ]}
        ]
    })
    .to_string()
    .into_bytes()
}

/// 读模型的回答。读不出一个合规的 JSON 对象就是 `None`；对象里表外的取值各自丢弃。
pub fn parse_reply(reply: &str, tags: &[String]) -> Option<Verdict> {
    if reply.len() > MAX_REPLY_BYTES {
        return None;
    }
    // 有的模型会在 JSON 外面包一层代码块标记或者多说一句。
    let object = reply.get(reply.find('{')?..=reply.rfind('}')?)?;
    let value: Value = serde_json::from_str(object).ok()?;
    let subject = value["subject"].as_str()?;
    if !matches!(subject, "real" | "drawn" | "none") {
        return None;
    }
    // minor 缺失或者写得不是布尔值：宁可当作回答用不了，也不放过去。
    let minor = value["minor"].as_bool()?;
    let pick = |key: &str, known: &[&'static str]| -> &'static str {
        let given = value[key].as_str().unwrap_or_default().trim();
        known
            .iter()
            .copied()
            .find(|known| *known == given)
            .unwrap_or("")
    };
    let mut chosen: Vec<String> = Vec::new();
    for tag in value["tags"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if let Some(tag) = tag.as_str().map(str::trim) {
            if tags.iter().any(|known| known == tag) && !chosen.iter().any(|seen| seen == tag) {
                chosen.push(tag.to_owned());
            }
        }
        if chosen.len() == MAX_TAGS {
            break;
        }
    }
    Some(Verdict {
        minor,
        real: subject == "real",
        region: if subject == "real" {
            pick("region", &REGIONS)
        } else {
            ""
        },
        skin: if subject == "none" {
            ""
        } else {
            pick("skin", &SKINS)
        },
        tags: if minor { Vec::new() } else { chosen },
    })
}

/// 一轮识别的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Round {
    /// 看过并写入结论的条数。
    pub done: usize,
    /// 其中被标记为不展示的条数。
    pub flagged: usize,
    /// 封面取不到，或者模型的回答用不了。
    pub failed: usize,
    /// 今天的额度用完了。
    pub daily_limit: bool,
    /// 模型服务不通，这一轮提前停了。
    pub outage: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum VisionError {
    #[error("没有配置封面识别用的模型")]
    Disabled,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

enum Looked {
    Verdict(Verdict),
    /// 封面取不到：还没问到模型。
    NoCover(String),
    /// 模型答了，但回答用不了。
    Unusable(String),
    /// 模型服务的问题。
    Outage(String),
}

async fn look(state: &AppState, vision: &Vision, item: &ItemRow) -> Result<Looked, sqlx::Error> {
    let jpeg = match thumbs::small_cover(state, item).await {
        Ok(jpeg) => jpeg,
        Err(ThumbError::Database(error)) => return Err(error),
        Err(error) => return Ok(Looked::NoCover(error.to_string())),
    };
    let body = request_body(&vision.name, &vision.tags, &jpeg);
    let model = vision.model.clone();
    let reply = tokio::task::spawn_blocking(move || model.reply(body)).await;
    Ok(match reply {
        Ok(Ok(reply)) => match parse_reply(&reply, &vision.tags) {
            Some(verdict) => Looked::Verdict(verdict),
            None => Looked::Unusable("模型的回答不是约定的格式".to_owned()),
        },
        Ok(Err(error)) => Looked::Outage(error.0),
        Err(_) => Looked::Outage("调用被中断".to_owned()),
    })
}

/// 做一轮识别：最多 `limit` 条，一条一条来。`source` 为空表示所有已准入的源。
pub async fn round(
    state: &AppState,
    source: Option<&str>,
    limit: usize,
    shutdown: &CancellationToken,
) -> Result<Round, VisionError> {
    let vision = state.vision().ok_or(VisionError::Disabled)?;
    let mut round = Round::default();
    let used = store::items::vision_used_today(&state.db).await?.max(0) as usize;
    let left = state.settings.vision_daily_max.saturating_sub(used);
    if left == 0 {
        round.daily_limit = true;
        return Ok(round);
    }
    let wanted = limit.min(left);
    round.daily_limit = wanted < limit;
    let targets =
        store::items::vision_targets(&state.db, source, RETRY_DAYS, wanted.min(10_000) as i64)
            .await?;
    let mut outage = 0;
    for (index, item) in targets.iter().enumerate() {
        if shutdown.is_cancelled() {
            break;
        }
        if index > 0 {
            tokio::time::sleep(PAUSE).await;
        }
        match look(state, vision, item).await? {
            Looked::Verdict(verdict) => {
                outage = 0;
                // 地域只对真人内容有意义；动画和同人不记。
                let region = if verdict.real && REAL_CATEGORIES.contains(&item.category.as_str()) {
                    verdict.region
                } else {
                    ""
                };
                store::items::set_vision(
                    &state.db,
                    item.id,
                    region,
                    verdict.skin,
                    &verdict.tags,
                    if verdict.minor { "minor" } else { "" },
                )
                .await?;
                round.done += 1;
                round.flagged += usize::from(verdict.minor);
            }
            Looked::NoCover(reason) => {
                tracing::debug!(source = %item.source_key, item = item.id, %reason, "取不到封面，没法识别");
                store::items::set_vision_failed(&state.db, item.id).await?;
                round.failed += 1;
            }
            Looked::Unusable(reason) => {
                outage = 0;
                tracing::debug!(source = %item.source_key, item = item.id, %reason, "这张封面没识别成");
                store::items::set_vision_failed(&state.db, item.id).await?;
                round.failed += 1;
            }
            Looked::Outage(reason) => {
                outage += 1;
                tracing::warn!(%reason, "封面识别的模型没有问通");
                if outage == MAX_OUTAGE {
                    round.outage = true;
                    break;
                }
            }
        }
    }
    Ok(round)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vocabulary_is_small_and_has_no_age_labels() {
        let tags = builtin_tags();
        assert!((10..=40).contains(&tags.len()), "{}", tags.len());
        for word in [
            "萝莉",
            "幼",
            "少女",
            "学生",
            "未成年",
            "正太",
            "loli",
            "teen",
        ] {
            assert!(
                tags.iter().all(|tag| !tag.contains(word)),
                "词表里不该有 {word}"
            );
        }
    }

    #[test]
    fn requests_carry_only_the_picture_and_the_fixed_question() {
        let tags = vec!["眼镜".to_owned(), "泳装".to_owned()];
        let body: Value =
            serde_json::from_slice(&request_body("demo-model", &tags, b"\xFF\xD8\xFFjpeg"))
                .unwrap();
        assert_eq!(body["model"], "demo-model");
        assert_eq!(body["stream"], true);
        let content = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        let question = content[0]["text"].as_str().unwrap();
        assert!(question.contains("眼镜、泳装") && question.contains("jp, cn, kr"));
        let image = content[1]["image_url"]["url"].as_str().unwrap();
        assert!(image.starts_with("data:image/jpeg;base64,/9j/"));
        assert_eq!(content[1]["image_url"]["detail"], "low");
    }

    #[test]
    fn replies_are_filtered_against_the_fixed_values() {
        let tags = builtin_tags();
        let verdict = parse_reply(
            "```json\n{\"subject\":\"real\",\"minor\":false,\"region\":\"jp\",\"skin\":\"fair\",\
             \"tags\":[\"眼镜\",\"眼镜\",\"自己编的\",\"泳装\",7]}\n```",
            &tags,
        )
        .unwrap();
        assert_eq!(
            verdict,
            Verdict {
                minor: false,
                real: true,
                region: "jp",
                skin: "fair",
                tags: vec!["眼镜".into(), "泳装".into()]
            }
        );
        // 表外的取值丢掉；画的内容不记地域；没有人的画面连肤色也不记。
        let drawn = parse_reply(
            r#"{"subject":"drawn","minor":false,"region":"jp","skin":"purple","tags":[]}"#,
            &tags,
        )
        .unwrap();
        assert_eq!((drawn.real, drawn.region, drawn.skin), (false, "", ""));
        let empty = parse_reply(
            r#"{"subject":"none","minor":false,"region":"cn","skin":"tan"}"#,
            &tags,
        )
        .unwrap();
        assert_eq!((empty.region, empty.skin), ("", ""));
        // 像未成年人：只留下这个结论，不带标签。
        let minor = parse_reply(
            r#"{"subject":"real","minor":true,"region":"jp","skin":"fair","tags":["眼镜"]}"#,
            &tags,
        )
        .unwrap();
        assert!(minor.minor && minor.tags.is_empty());
        let many: Vec<&str> = tags.iter().map(String::as_str).take(12).collect();
        let capped = parse_reply(
            &json!({"subject": "real", "minor": false, "tags": many}).to_string(),
            &tags,
        )
        .unwrap();
        assert_eq!(capped.tags.len(), MAX_TAGS);
    }

    #[test]
    fn unusable_replies_are_refused() {
        let tags = builtin_tags();
        for reply in [
            "",
            "I can't help with that.",
            "{not json}",
            r#"{"subject":"photo","minor":false}"#,
            r#"{"subject":"real"}"#,
            r#"{"subject":"real","minor":"no"}"#,
            r#"["real"]"#,
        ] {
            assert_eq!(parse_reply(reply, &tags), None, "{reply}");
        }
        let long = format!(
            r#"{{"subject":"real","minor":false,"x":"{}"}}"#,
            "a".repeat(MAX_REPLY_BYTES)
        );
        assert_eq!(parse_reply(&long, &tags), None);
    }
}
