//! 直连探针：新源准入前的检查。
//!
//! 一次检查（run）从这个源最近的作品里取几个样本：封面、正片地址、源站的嵌入页和作品页。
//! 后台只负责取到这些地址；它们能不能在浏览器里直接打开，由真实设备（或自动化浏览器）
//! 打开检查页逐个去试，再把看到的结果交回来。后台自己从不去取样本的内容。

pub mod classify;

use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use url::Url;
use uuid::Uuid;

use crate::{
    hls::{self, Playlist},
    host::{HostError, SourceDescriptor, SourceHost},
    model::{ClientClass, Confidence, Format, Outcome, Part, SampleKind, SourceStatus, Way},
    play,
    state::AppState,
    store::{
        self,
        items::ItemRow,
        probe::{NewResult, NewSample, RunRow},
        sources::NewCapability,
    },
    urlpolicy::MediaUrlPolicy,
};

/// 检查页链接的有效期。样本地址本身通常更早失效。
pub const RUN_LIFETIME: Duration = Duration::from_secs(24 * 3600);
const MAX_ITEMS: usize = 5;
const MAX_EVIDENCE_BYTES: usize = 16 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("没有这个源")]
    UnknownSource,
    #[error("这个源不在收录范围内：{0}")]
    NotEligible(String),
    #[error("这个源还没有抓到作品，先抓取一次")]
    NoItems,
    #[error("没有取到任何可检查的样本")]
    NoSamples(Vec<String>),
    #[error("没有这次检查，或口令不对")]
    UnknownRun,
    #[error("这次检查已经过期，请重新发起")]
    Expired,
    #[error("样本不属于这次检查")]
    UnknownSample,
    #[error("提交的内容不合规：{0}")]
    Invalid(&'static str),
    #[error("插件在这次检查之后更新了，请重新检查")]
    Stale,
    #[error("这次检查还没有可以下结论的结果，先在设备上打开检查页")]
    NoResults,
    #[error("还没有针对当前插件版本的检查结论")]
    NotEvaluated,
    #[error("检查结论里没有任何一种浏览器能看这个源的内容")]
    NothingWatchable,
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

#[derive(Clone, Debug, Serialize)]
pub struct CreatedRun {
    pub id: Uuid,
    /// 检查页链接里的口令，只在创建时给出一次。
    pub token: String,
    pub samples: usize,
    /// 取样过程中没取到的东西，供排查。
    pub notes: Vec<String>,
}

/// 发起一次检查：取样本，建记录。
pub async fn create_run(
    state: &AppState,
    source_key: &str,
    items: Option<usize>,
    note: &str,
) -> Result<CreatedRun, ProbeError> {
    let source = store::sources::get(&state.db, source_key)
        .await?
        .ok_or(ProbeError::UnknownSource)?;
    if !source.eligible() {
        return Err(ProbeError::NotEligible(if source.present {
            source.eligibility.clone()
        } else {
            "plugin_removed".to_owned()
        }));
    }
    let descriptor = state
        .host_call(|host| host.sources())
        .await?
        .into_iter()
        .find(|descriptor| descriptor.key == source_key)
        .ok_or(ProbeError::UnknownSource)?;
    let wanted = items
        .unwrap_or(state.settings.probe_items)
        .clamp(1, MAX_ITEMS);
    let rows = store::items::recent_for_source(&state.db, source_key, wanted as i64).await?;
    if rows.is_empty() {
        return Err(ProbeError::NoItems);
    }
    let first = rows[0].clone();

    let mut samples = Vec::new();
    let mut notes = Vec::new();
    for item in rows {
        let descriptor = descriptor.clone();
        let template = source.embed_template.clone();
        let policy = state.url_policy;
        let timeout = state.settings.host_timeout;
        let (found, problems) = state
            .host_call(move |host| {
                Ok(item_samples(
                    host,
                    &descriptor,
                    template.as_deref(),
                    &item,
                    &policy,
                    timeout,
                ))
            })
            .await?;
        samples.extend(found);
        notes.extend(problems);
    }
    if Part::for_media_kind(&source.kind) == Some(Part::Text) {
        // 小说的正文由后台取来再发，和浏览器无关：这里确认插件真的给得出正文就行。
        // 封面（如果有）照常交给浏览器测。
        let result = if first.media_kind == "article" {
            crate::article::fetch(state, &first)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        } else {
            text_check(state, &descriptor, &first).await
        };
        if let Err(problem) = result {
            notes.push(problem);
            return Err(ProbeError::NoSamples(notes));
        }
    } else if !samples.iter().any(|sample| sample.kind != SampleKind::Page) {
        return Err(ProbeError::NoSamples(notes));
    }

    let id = Uuid::new_v4();
    let token = hex::encode(rand::random::<[u8; 24]>());
    store::probe::create_run(
        &state.db,
        id,
        source_key,
        &descriptor.sha256,
        &hex::encode(Sha256::digest(token.as_bytes())),
        &note.chars().take(200).collect::<String>(),
        &samples,
    )
    .await?;
    Ok(CreatedRun {
        id,
        token,
        samples: samples.len(),
        notes,
    })
}

/// 核对口令和有效期后取出一次检查。
pub async fn open_run(state: &AppState, id: Uuid, token: &str) -> Result<RunRow, ProbeError> {
    let run = store::probe::run(&state.db, id)
        .await?
        .ok_or(ProbeError::UnknownRun)?;
    let presented = hex::encode(Sha256::digest(token.as_bytes()));
    if !bool::from(presented.as_bytes().ct_eq(run.token_sha256.as_bytes())) {
        return Err(ProbeError::UnknownRun);
    }
    if OffsetDateTime::now_utc() - run.created_at > RUN_LIFETIME {
        return Err(ProbeError::Expired);
    }
    Ok(run)
}

/// 一台设备交回的一份结果。
#[derive(Clone, Debug)]
pub struct Submission<'a> {
    pub sample_id: i64,
    pub client_class: ClientClass,
    pub session: &'a str,
    pub emulated: bool,
    pub evidence: Value,
    pub user_agent: &'a str,
}

/// 记下一份结果，结论由后台按证据判定。
pub async fn submit(
    state: &AppState,
    run: &RunRow,
    submission: Submission<'_>,
) -> Result<Outcome, ProbeError> {
    check_session(submission.session)?;
    if !classify::accepted(submission.client_class, submission.emulated) {
        return Err(ProbeError::Invalid(
            "iPhone 和 iPad 的结果只认真机，自动化环境的不收",
        ));
    }
    if !submission.evidence.is_object() {
        return Err(ProbeError::Invalid("evidence 必须是对象"));
    }
    if submission.evidence.to_string().len() > MAX_EVIDENCE_BYTES {
        return Err(ProbeError::Invalid("evidence 太大"));
    }
    let sample = store::probe::sample(&state.db, run.id, submission.sample_id)
        .await?
        .ok_or(ProbeError::UnknownSample)?;
    let kind = sample.kind().ok_or(ProbeError::UnknownSample)?;
    let outcome = classify::derive_outcome(kind, sample.format(), &submission.evidence);
    store::probe::upsert_result(
        &state.db,
        &NewResult {
            run_id: run.id,
            sample_id: sample.id,
            client_class: submission.client_class,
            session: submission.session,
            emulated: submission.emulated,
            outcome,
            evidence: &submission.evidence,
            user_agent: &submission.user_agent.chars().take(400).collect::<String>(),
        },
    )
    .await?;
    Ok(outcome)
}

/// 自动运行器补交它在网络层看到的情况（状态码、是否带了来路、嵌入页是否被禁止）。
/// 合并进这台设备已有的结果并重新判定。
pub async fn submit_network(
    state: &AppState,
    run: &RunRow,
    sample_id: i64,
    client_class: ClientClass,
    session: &str,
    network: Value,
    user_agent: &str,
) -> Result<Outcome, ProbeError> {
    check_session(session)?;
    if !network.is_object() {
        return Err(ProbeError::Invalid("network 必须是对象"));
    }
    let existing = store::probe::result(&state.db, sample_id, session).await?;
    // 补交的请求来自运行器本身，不是那个浏览器：保留浏览器交结果时记下的标识。
    let recorded_agent = existing
        .as_ref()
        .map(|row| row.user_agent.clone())
        .filter(|agent| !agent.is_empty());
    let mut evidence = existing
        .map(|row| row.evidence.0)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    evidence["network"] = network;
    submit(
        state,
        run,
        Submission {
            sample_id,
            client_class,
            session,
            emulated: true,
            evidence,
            user_agent: recorded_agent.as_deref().unwrap_or(user_agent),
        },
    )
    .await
}

fn check_session(session: &str) -> Result<(), ProbeError> {
    let valid = (8..=64).contains(&session.len())
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    valid
        .then_some(())
        .ok_or(ProbeError::Invalid("session 格式不对"))
}

/// 按一次检查目前收到的结果算出能力表（不写库）。
pub async fn preview(state: &AppState, run: &RunRow) -> Result<Vec<NewCapability>, ProbeError> {
    let source = store::sources::get(&state.db, &run.source_key)
        .await?
        .ok_or(ProbeError::UnknownSource)?;
    let samples = store::probe::samples(&state.db, run.id).await?;
    let results = store::probe::results(&state.db, run.id).await?;
    let page_samples = samples
        .iter()
        .filter(|sample| sample.kind() == Some(SampleKind::Page))
        .count();
    let observations: Vec<_> = results
        .iter()
        .filter_map(|result| {
            let sample = samples
                .iter()
                .find(|sample| sample.id == result.sample_id)?;
            Some(classify::Observation {
                kind: sample.kind()?,
                format: sample.format(),
                client_class: result.client_class()?,
                emulated: result.emulated,
                outcome: result.outcome(),
                evidence: &result.evidence.0,
            })
        })
        .collect();
    // 源的目录分类不一定与实际作品一致，混合源按作品类型独立归类。
    if matches!(
        Part::for_media_kind(&source.kind),
        Some(Part::Video | Part::Audio)
    ) {
        let mut rows =
            classify::classify(None, page_samples, source.assemble_playlists, &observations);
        let kinds: Vec<(i64,String)> = sqlx::query_as(
            "select distinct i.id,i.media_kind from items i join probe_samples s on s.item_id=i.id where s.run_id=$1")
            .bind(run.id).fetch_all(&state.db).await?;
        for part in [Part::Video, Part::Audio] {
            let belongs = |sample: &store::probe::SampleRow| {
                kinds.iter().any(|(id, kind)| {
                    sample.item_id == Some(*id) && Part::for_media_kind(kind) == Some(part)
                })
            };
            if !samples.iter().any(belongs) {
                continue;
            }
            let count = samples
                .iter()
                .filter(|s| belongs(s) && s.kind() == Some(SampleKind::Page))
                .count();
            let subset: Vec<_> = results
                .iter()
                .filter_map(|result| {
                    let s = samples
                        .iter()
                        .find(|s| s.id == result.sample_id && belongs(s))?;
                    Some(classify::Observation {
                        kind: s.kind()?,
                        format: s.format(),
                        client_class: result.client_class()?,
                        emulated: result.emulated,
                        outcome: result.outcome(),
                        evidence: &result.evidence.0,
                    })
                })
                .collect();
            rows.extend(
                classify::classify(Some(part), count, source.assemble_playlists, &subset)
                    .into_iter()
                    .filter(|row| row.part == part),
            );
        }
        return Ok(rows);
    }
    if Part::for_media_kind(&source.kind) != Some(Part::Text) {
        return Ok(classify::classify(
            Part::for_media_kind(&source.kind),
            page_samples,
            source.assemble_playlists,
            &observations,
        ));
    }
    // 小说：封面按浏览器测到的算；正文由后台发，发起检查时已经确认过取得到，
    // 所以三类浏览器都能看。
    let mut rows = classify::classify(None, page_samples, source.assemble_playlists, &observations);
    rows.extend(ClientClass::ALL.iter().map(|&client_class| NewCapability {
        part: Part::Text,
        client_class,
        way: Way::Direct,
        confidence: Confidence::Verified,
        playlist_only: false,
        tested: 1,
        passed: 1,
        evidence: json!({"served_by": "backend"}),
    }));
    Ok(rows)
}

/// 确认一个小说源给得出正文：取样本作品第一章，要有内容。失败时返回原因。
async fn text_check(
    state: &AppState,
    descriptor: &SourceDescriptor,
    item: &ItemRow,
) -> Result<(), String> {
    let id = &item.source_item_id;
    if !descriptor.can_text_chapter {
        return Err(format!("{id}: 这个源没有取正文的方法"));
    }
    let chapter = match crate::open::detail(state, item).await {
        Ok(detail) => detail.chapters.0.first().map(|chapter| chapter.id.clone()),
        Err(_) => None,
    }
    .unwrap_or_else(|| crate::open::SINGLE_CHAPTER.to_owned());
    crate::open::fetch_text(state, &descriptor.key, id, &chapter)
        .await
        .map(|_| ())
        .map_err(|error| format!("{id}: textChapter {error}"))
}

/// 一次写入能力表的结果。
#[derive(Clone, Debug, PartialEq)]
pub struct Evaluated {
    /// 这次检查写入的记录。
    pub rows: Vec<NewCapability>,
    /// 这次没有测、沿用旧结论的浏览器类别。
    pub kept_classes: Vec<String>,
}

/// 把一次检查的结论写成这个源的能力表。准入状态不变。
///
/// 只替换这次检查得出了结论的浏览器类别；其余类别按同一个插件版本测出的旧结论保留。
/// 还没有任何结论的检查不能写入：否则一次误操作就会清空这个源的能力表。
pub async fn evaluate(state: &AppState, run_id: Uuid) -> Result<Evaluated, ProbeError> {
    let run = store::probe::run(&state.db, run_id)
        .await?
        .ok_or(ProbeError::UnknownRun)?;
    let source = store::sources::get(&state.db, &run.source_key)
        .await?
        .ok_or(ProbeError::UnknownSource)?;
    if source.script_sha256 != run.script_sha256 {
        return Err(ProbeError::Stale);
    }
    let rows = preview(state, &run).await?;
    if rows.is_empty() {
        return Err(ProbeError::NoResults);
    }
    // 插件摘要在写入的同一个事务里再核对一次。
    let kept_classes = store::sources::replace_capabilities(
        &state.db,
        &run.source_key,
        &run.script_sha256,
        run.id,
        &rows,
    )
    .await?
    .ok_or(ProbeError::Stale)?;
    Ok(Evaluated { rows, kept_classes })
}

/// 准入：能力表必须是按当前插件版本测出来的，并且至少有一类浏览器能看正片。
pub async fn admit(state: &AppState, source_key: &str) -> Result<(), ProbeError> {
    let source = store::sources::get(&state.db, source_key)
        .await?
        .ok_or(ProbeError::UnknownSource)?;
    if !source.eligible() {
        return Err(ProbeError::NotEligible(source.eligibility));
    }
    if source.tested_sha256.as_deref() != Some(source.script_sha256.as_str()) {
        return Err(ProbeError::NotEvaluated);
    }
    let watchable = store::sources::capabilities(&state.db, source_key)
        .await?
        .iter()
        .any(|row| row.part != Part::Cover.as_str() && row.way != Way::Hidden.as_str());
    if !watchable {
        return Err(ProbeError::NothingWatchable);
    }
    store::sources::set_status(&state.db, source_key, SourceStatus::Admitted, "").await?;
    Ok(())
}

/// 为一个作品取样本。在阻塞线程里运行。返回样本和没取到的原因。
fn item_samples(
    host: &dyn SourceHost,
    source: &SourceDescriptor,
    embed_template: Option<&str>,
    item: &ItemRow,
    policy: &MediaUrlPolicy,
    timeout: Duration,
) -> (Vec<NewSample>, Vec<String>) {
    let mut samples = Vec::new();
    let mut notes = Vec::new();
    let id = &item.source_item_id;
    let sample = |kind, format, url: String, detail| NewSample {
        item_id: Some(item.id),
        kind,
        format,
        url,
        detail,
    };

    if !item.cover_url.is_empty() {
        samples.push(sample(
            SampleKind::Cover,
            None,
            item.cover_url.clone(),
            json!({"declared_headers": source.image_header_names}),
        ));
    }

    let mut episode = None;
    if source.can_detail {
        match host.invoke(&source.key, "detail", &[json!(id)], timeout) {
            Ok(detail) => {
                episode = play::first_episode(&detail);
                if let Some(page) = detail["url"].as_str().and_then(|url| policy.check(url)) {
                    samples.push(sample(SampleKind::Page, None, page.into(), json!({})));
                }
            }
            Err(error) => notes.push(format!("{id}: detail {}", error.code)),
        }
    }

    if !samples.iter().any(|s| s.kind == SampleKind::Page) {
        if let Some(url) = policy.check(&item.landing_url) {
            samples.push(sample(
                SampleKind::Page,
                None,
                url.into(),
                json!({"origin":"catalog"}),
            ));
        }
    }
    match item.media_kind.as_str() {
        "video" | "voice" => {
            let kind = if item.media_kind == "voice" {
                SampleKind::Audio
            } else {
                SampleKind::Video
            };
            let mut lines = Vec::new();
            let mut used_episode = String::new();
            if source.can_videos {
                let mut candidates: Vec<String> = episode.clone().into_iter().collect();
                if !candidates.iter().any(|candidate| candidate == "_") {
                    candidates.push("_".to_owned());
                }
                for candidate in candidates {
                    match host.invoke(
                        &source.key,
                        "videos",
                        &[json!(id), json!(candidate)],
                        timeout,
                    ) {
                        Ok(value) => {
                            lines = play::parse_lines_with_headers(&value, policy);
                            if !lines.is_empty() {
                                used_episode = candidate;
                                break;
                            }
                            notes.push(format!("{id}: videos 没有可直连的线路"));
                        }
                        Err(error) => notes.push(format!("{id}: videos {}", error.code)),
                    }
                }
            }
            // 首选线路之外，再带上另一种封装形式的第一条，两种都试一遍。
            let plain: Vec<_> = lines.iter().map(|(line, _)| line.clone()).collect();
            let primary = play::pick_line(&plain, None).cloned();
            let mut chosen: Vec<usize> = Vec::new();
            if let Some(primary) = &primary {
                chosen.extend(plain.iter().position(|line| line == primary));
                chosen.extend(plain.iter().position(|line| line.format != primary.format));
            }
            for index in chosen {
                let (line, headers) = &lines[index];
                let mut detail = json!({
                    "label": line.label,
                    "quality": line.quality,
                    "declared_headers": line.declared_headers,
                    "episode": used_episode,
                    "origin": "videos",
                });
                if line.format == Format::Hls {
                    detail["hls"] = peek(host, &source.key, &line.url, headers, policy, timeout);
                }
                samples.push(sample(kind, Some(line.format), line.url.clone(), detail));
            }
            if source.can_web_video {
                let episode = episode.clone().unwrap_or_else(|| "_".to_owned());
                match host.invoke(
                    &source.key,
                    "webVideo",
                    &[json!(id), json!(episode)],
                    timeout,
                ) {
                    Ok(page) => {
                        if let Some(url) = page["url"].as_str().and_then(|url| policy.check(url)) {
                            samples.push(sample(
                                SampleKind::Embed,
                                None,
                                url.into(),
                                json!({"origin": "webVideo","duration": item.duration_seconds}),
                            ));
                        }
                    }
                    Err(error) => notes.push(format!("{id}: webVideo {}", error.code)),
                }
            }
            if let Some(url) = embed_template.and_then(|template| {
                if template == "{page}" {
                    return samples
                        .iter()
                        .find(|s| s.kind == SampleKind::Page)
                        .and_then(|s| policy.check(&s.url));
                }
                episode_embed_url(template, id, episode.as_deref().unwrap_or_default(), policy)
            }) {
                samples.push(sample(
                    SampleKind::Embed,
                    None,
                    url.into(),
                    json!({"origin": "template","duration": item.duration_seconds}),
                ));
            }
        }
        "comic" if source.can_chapter => {
            let chapter = episode.unwrap_or_else(|| "_".to_owned());
            match host.invoke(
                &source.key,
                "chapter",
                &[json!(id), json!(chapter)],
                timeout,
            ) {
                Ok(value) => {
                    let page = &value["pages"][0];
                    let mut url = page["url"].as_str().and_then(|url| policy.check(url));
                    let mut headers = &page["headers"];
                    let resolved;
                    if url.is_none() && !page["token"].is_null() && source.can_resolve_image {
                        let request = json!({
                            "id": id, "chapterId": chapter, "index": 0,
                            "token": page["token"], "retry": 0,
                        });
                        match host.invoke(&source.key, "resolveImage", &[request], timeout) {
                            Ok(image) => {
                                resolved = image;
                                url = resolved["url"].as_str().and_then(|url| policy.check(url));
                                headers = &resolved["headers"];
                            }
                            Err(error) => notes.push(format!("{id}: resolveImage {}", error.code)),
                        }
                    }
                    let declared: Vec<String> = headers
                        .as_object()
                        .map(|headers| headers.keys().cloned().collect())
                        .unwrap_or_else(|| source.image_header_names.clone());
                    match url {
                        Some(url) => samples.push(sample(
                            SampleKind::Image,
                            None,
                            url.into(),
                            json!({"declared_headers": declared, "chapter": chapter}),
                        )),
                        None => notes.push(format!("{id}: chapter 没有可直连的图片地址")),
                    }
                }
                Err(error) => notes.push(format!("{id}: chapter {}", error.code)),
            }
        }
        _ => {}
    }
    (samples, notes)
}

/// 把作品编号填进嵌入页模板。
pub fn embed_url(template: &str, id: &str, policy: &MediaUrlPolicy) -> Option<Url> {
    episode_embed_url(template, id, "", policy)
}

pub fn episode_embed_url(
    template: &str,
    id: &str,
    episode: &str,
    policy: &MediaUrlPolicy,
) -> Option<Url> {
    if template.contains("{episode}") {
        if episode.is_empty() || episode == "_" || episode == "." || episode == ".." {
            return None;
        }
    } else if !template.contains("{id}") {
        return None;
    }
    policy.check(
        &template
            .replace("{id}", &percent_encode(id))
            .replace("{episode}", &percent_encode(episode)),
    )
}

/// 除字母、数字和 `-._~` 外一律写成 %XX，填在路径或查询串里都安全。
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 检查嵌入页模板是否可用：必须含 `{id}`，填入后要过地址规则。
pub fn valid_embed_template(template: &str, policy: &MediaUrlPolicy) -> bool {
    template == "{page}" || episode_embed_url(template, "sample-1", "episode-1", policy).is_some()
}

/// 读一次播放清单，取出其中第一个分片、密钥和初始化段的地址。只读清单文本，不读分片。
fn peek(
    host: &dyn SourceHost,
    source: &str,
    url: &str,
    headers: &[(String, String)],
    policy: &MediaUrlPolicy,
    timeout: Duration,
) -> Value {
    let read = |url: &Url| -> Result<Playlist, String> {
        let response = host
            .fetch_text(source, url, headers, hls::MAX_PLAYLIST_BYTES, timeout)
            .map_err(|error| error.code)?;
        if !(200..300).contains(&response.status) {
            return Err(format!("HTTP_{}", response.status));
        }
        hls::parse(&response.url, &response.text).ok_or_else(|| "NOT_PLAYLIST".to_owned())
    };
    let checked = |url: Option<Url>| {
        url.and_then(|url| policy.check(url.as_str()))
            .map(String::from)
    };
    let Ok(start) = Url::parse(url) else {
        return json!({"peek_error": "CONFIG"});
    };
    let mut variant_url = None;
    let media = match read(&start) {
        Ok(Playlist::Media(media)) => media,
        Ok(Playlist::Master { variants }) => {
            let Some(variant) = variants
                .into_iter()
                .find(|url| policy.check(url.as_str()).is_some())
            else {
                return json!({"peek_error": "NO_VARIANT"});
            };
            variant_url = Some(variant.clone());
            match read(&variant) {
                Ok(Playlist::Media(media)) => media,
                Ok(Playlist::Master { .. }) => return json!({"peek_error": "NESTED_MASTER"}),
                Err(code) => {
                    return json!({"peek_error": code, "variant_url": checked(variant_url)})
                }
            }
        }
        Err(code) => return json!({"peek_error": code}),
    };
    json!({
        "variant_url": checked(variant_url),
        "segment_url": checked(media.segment),
        "key_url": checked(media.key),
        "init_url": checked(media.init),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_template_needs_an_actual_episode() {
        let policy = MediaUrlPolicy::strict();
        let template = "https://player.example.com/{id}/{episode}";
        assert!(valid_embed_template(template, &policy));
        assert!(valid_embed_template("{page}", &policy));
        assert!(!valid_embed_template("https://example.net/{page}", &policy));
        assert!(embed_url(template, "one", &policy).is_none());
        assert_eq!(
            episode_embed_url(template, "one", "a/b", &policy)
                .unwrap()
                .as_str(),
            "https://player.example.com/one/a%2Fb"
        );
    }

    #[test]
    fn embed_templates_need_a_placeholder_and_a_safe_url() {
        let policy = MediaUrlPolicy::strict();
        assert_eq!(
            embed_url("https://www.example.com/embed/{id}", "a b/1", &policy)
                .unwrap()
                .as_str(),
            "https://www.example.com/embed/a%20b%2F1"
        );
        assert!(valid_embed_template(
            "https://www.example.com/embed/{id}?autoplay=0",
            &policy
        ));
        assert!(!valid_embed_template(
            "https://www.example.com/embed/",
            &policy
        ));
        assert!(!valid_embed_template(
            "http://www.example.com/embed/{id}",
            &policy
        ));
        assert!(!valid_embed_template("javascript:alert('{id}')", &policy));
    }

    #[test]
    fn sessions_are_opaque_identifiers() {
        assert!(check_session("a1b2c3d4").is_ok());
        assert!(check_session("short").is_err());
        assert!(check_session("has space 123").is_err());
        assert!(check_session(&"x".repeat(65)).is_err());
    }
}
