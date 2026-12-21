//! 探针的判定：一份设备交回的证据算什么结论，一个源最后归到哪种看法。
//!
//! 规则都在这一个文件里，检查页只负责如实上报它看到了什么。

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::{
    model::{ClientClass, Confidence, Format, Outcome, Part, SampleKind, Way},
    store::sources::NewCapability,
};

/// 通过的观察至少占这么多，才认为这部分内容在这类浏览器上可用。
const PASS_RATIO: f64 = 2.0 / 3.0;

/// 一份结果收不收。iPhone 和 iPad 的结论只认真机上手动检查的：自动化浏览器换个外形
/// 并不是那里的浏览器，它的播放规则和解码能力都不一样，不能替真机下结论。
pub fn accepted(client_class: ClientClass, emulated: bool) -> bool {
    !(emulated && client_class == ClientClass::Ios)
}

/// 从一份证据得出结论。证据的字段由检查页（`assets/probe/probe.js`）和
/// 自动运行器（`probe/run.mjs`）填写。
pub fn derive_outcome(kind: SampleKind, format: Option<Format>, evidence: &Value) -> Outcome {
    match kind {
        SampleKind::Page => Outcome::Skipped,
        SampleKind::Cover | SampleKind::Image => match event(&evidence["element"]) {
            Some("loaded") => Outcome::Played,
            Some(_) => Outcome::Failed,
            None => Outcome::Skipped,
        },
        SampleKind::Embed => embed_outcome(evidence),
        SampleKind::Video | SampleKind::Audio => {
            let direct = if format == Some(Format::Hls) {
                hls_outcome(evidence)
            } else {
                file_outcome(evidence)
            };
            through_entry(direct, evidence)
        }
    }
}

fn event(value: &Value) -> Option<&str> {
    value["event"].as_str()
}

/// 播放元素的结果：真的播起来了算“已播放”，只读到了时长等信息算“可达”。
fn element_outcome(value: &Value) -> Option<Outcome> {
    match event(value)? {
        "playing" => Some(Outcome::Played),
        "loadedmetadata" => Some(Outcome::Reachable),
        "unsupported" => None,
        _ => Some(Outcome::Failed),
    }
}

fn fetched(value: &Value) -> bool {
    value["ok"] == true
}

/// 自动运行器在网络层看到这个地址成功返回。
fn network_ok(evidence: &Value) -> bool {
    evidence["network"]["status"]
        .as_u64()
        .is_some_and(|status| (200..300).contains(&status))
}

fn file_outcome(evidence: &Value) -> Outcome {
    match element_outcome(&evidence["element"]) {
        Some(Outcome::Failed) if evidence["codec"]["supported"] == false => {
            // 这个浏览器不带解码器（自动化环境常见）：播不了不能说明地址不通。
            if network_ok(evidence) || fetched(&evidence["fetch"]) {
                Outcome::Reachable
            } else {
                Outcome::Unsupported
            }
        }
        Some(outcome) => outcome,
        None => Outcome::Skipped,
    }
}

fn hls_outcome(evidence: &Value) -> Outcome {
    let hls = &evidence["hls"];
    if hls.is_null() {
        return Outcome::Skipped;
    }
    let native = element_outcome(&hls["native"]);
    if let Some(outcome @ (Outcome::Played | Outcome::Reachable)) = native {
        return outcome;
    }
    let optional_ok = |name: &str| hls[name].is_null() || fetched(&hls[name]);
    let scripted = hls["mse"] == true
        && fetched(&hls["playlist"])
        && fetched(&hls["segment"])
        && optional_ok("key")
        && optional_ok("init");
    if scripted {
        // 清单和分片都能跨域直接取到，脚本播放器可以工作；探针本身不带播放器，所以只算“可达”。
        Outcome::Reachable
    } else if native.is_none() && hls["mse"] != true {
        Outcome::Unsupported
    } else {
        Outcome::Failed
    }
}

/// 正式播放时地址是经我们的跳转入口交给播放器的。直连过了但经入口不过，等于不能用。
fn through_entry(direct: Outcome, evidence: &Value) -> Outcome {
    let entry = &evidence["entry"];
    if entry.is_null() || !matches!(direct, Outcome::Played | Outcome::Reachable) {
        return direct;
    }
    if evidence["codec"]["supported"] == false {
        return direct;
    }
    let entry_outcome = match element_outcome(entry) {
        Some(outcome) => outcome,
        None if fetched(entry) => Outcome::Reachable,
        None => Outcome::Failed,
    };
    match (direct, entry_outcome) {
        (_, Outcome::Failed) => Outcome::Failed,
        (Outcome::Played, Outcome::Played) => Outcome::Played,
        _ => Outcome::Reachable,
    }
}

fn embed_outcome(evidence: &Value) -> Outcome {
    match evidence["manual"].as_str() {
        Some("yes") => return Outcome::Played,
        Some("no") => return Outcome::Failed,
        _ => {}
    }
    let network = &evidence["network"];
    if evidence["frame"]["event"] == "playing" {
        return Outcome::Played;
    }
    if network["frame_blocked"] == true {
        Outcome::Failed
    } else if network["frame_blocked"] == false && network_ok(evidence) {
        Outcome::Reachable
    } else if network["status"].is_u64() {
        Outcome::Failed
    } else {
        Outcome::Skipped
    }
}

/// 这份证据是否说明“只差播放清单”：后台读到的清单里的分片（以及密钥、初始化段），
/// 这台设备不带来路也能直接取到。
pub fn playlist_only(evidence: &Value) -> bool {
    let hls = &evidence["hls"];
    // 即便网络层收到 206，脚本也可能因 CORS 无权读分片。
    let reachable = |name: &str| fetched(&hls[name]);
    let optional = |name: &str| hls[name].is_null() || reachable(name);
    reachable("peek_segment") && optional("peek_key") && optional("peek_init")
}

/// 这份证据是否说明浏览器能自己拼清单来播：除了“只差播放清单”，还要有脚本播放器
/// 需要的媒体源扩展。
pub fn assemblable(evidence: &Value) -> bool {
    playlist_only(evidence) && evidence["hls"]["mse"] == true
}

/// 一台设备对一个样本的一次观察。
#[derive(Clone, Debug)]
pub struct Observation<'a> {
    pub kind: SampleKind,
    pub format: Option<Format>,
    pub client_class: ClientClass,
    pub emulated: bool,
    pub outcome: Outcome,
    pub evidence: &'a Value,
}

#[derive(Default)]
struct Tally {
    played: i32,
    reachable: i32,
    failed: i32,
    unsupported: i32,
    emulated_only: bool,
}

impl Tally {
    fn tested(&self) -> i32 {
        self.played + self.reachable + self.failed
    }

    fn passed(&self) -> i32 {
        self.played + self.reachable
    }

    fn passes(&self) -> bool {
        self.tested() > 0 && f64::from(self.passed()) >= f64::from(self.tested()) * PASS_RATIO
    }

    fn confidence(&self) -> Confidence {
        if !self.passes() {
            Confidence::None
        } else if !self.emulated_only && self.reachable == 0 {
            Confidence::Verified
        } else {
            Confidence::Reachable
        }
    }

    fn evidence(&self) -> Value {
        json!({
            "played": self.played, "reachable": self.reachable, "failed": self.failed,
            "unsupported": self.unsupported, "emulated_only": self.emulated_only,
        })
    }
}

/// 汇总一类浏览器对一种样本的观察。有真机结果时只看真机，否则才看模拟环境。
fn tally(observations: &[&Observation<'_>]) -> Tally {
    let real: Vec<_> = observations.iter().filter(|o| !o.emulated).collect();
    let emulated_only = real.is_empty();
    let chosen: Vec<_> = if emulated_only {
        observations.iter().collect()
    } else {
        real
    };
    let mut tally = Tally {
        emulated_only,
        ..Tally::default()
    };
    for observation in chosen {
        match observation.outcome {
            Outcome::Played => tally.played += 1,
            Outcome::Reachable => tally.reachable += 1,
            Outcome::Failed => tally.failed += 1,
            Outcome::Unsupported => tally.unsupported += 1,
            Outcome::Skipped => {}
        }
    }
    tally
}

fn sample_kind(part: Part) -> SampleKind {
    match part {
        Part::Cover => SampleKind::Cover,
        Part::Video => SampleKind::Video,
        Part::Audio => SampleKind::Audio,
        Part::Image => SampleKind::Image,
        // 正文不在浏览器里检查：没有对应的样本，调用方不会拿它来分类。
        Part::Text => SampleKind::Page,
    }
}

/// 从一次检查的全部观察得出能力表。
///
/// `body` 是这个源的正片部分（视频、音频或图片），`page_samples` 是取到了源站作品页地址的样本数。
/// `assemble` 是运营方给这个源打开的开关：“只差播放清单”时让浏览器自己拼清单，算作直接播。
/// 只为交回过结果的浏览器类别生成记录：没测过的类别没有记录，也就不展示。
pub fn classify(
    body: Option<Part>,
    page_samples: usize,
    assemble: bool,
    observations: &[Observation<'_>],
) -> Vec<NewCapability> {
    let mut by_class: BTreeMap<ClientClass, Vec<&Observation<'_>>> = BTreeMap::new();
    for observation in observations {
        if !accepted(observation.client_class, observation.emulated) {
            continue;
        }
        by_class
            .entry(observation.client_class)
            .or_default()
            .push(observation);
    }
    let mut rows = Vec::new();
    for (client_class, observations) in by_class {
        let of_kind = |kind: SampleKind| -> Vec<&Observation<'_>> {
            observations
                .iter()
                .copied()
                .filter(|observation| observation.kind == kind)
                .collect()
        };
        let cover = tally(&of_kind(SampleKind::Cover));
        let cover_direct = cover.passes();
        if cover.tested() > 0 {
            rows.push(NewCapability {
                part: Part::Cover,
                client_class,
                way: if cover_direct {
                    Way::Direct
                } else {
                    Way::Hidden
                },
                confidence: cover.confidence(),
                playlist_only: false,
                tested: cover.tested(),
                passed: cover.passed(),
                evidence: cover.evidence(),
            });
        }
        let Some(part) = body else {
            continue;
        };
        let direct_observations = of_kind(sample_kind(part));
        let direct = tally(&direct_observations);
        let mut embed = tally(&of_kind(SampleKind::Embed));
        // 200、load 和空白页均不能证明播放器起播。
        embed.failed += embed.reachable;
        embed.reachable = 0;
        // 聚合源可能只有个别作品给出线路。缺少线路的页面也应计入覆盖率。
        // 单项回报无法推断其余页面失败，只在完成整批封面检测后检查页面覆盖率。
        let covers_pages = |t: &Tally| {
            t.passes()
                && (cover.tested() < page_samples as i32
                    || f64::from(t.passed()) >= page_samples as f64 * PASS_RATIO)
        };
        let (way, confidence, counted) = if covers_pages(&direct) {
            (Way::Direct, direct.confidence(), &direct)
        } else if matches!(part, Part::Video | Part::Audio) && covers_pages(&embed) {
            (Way::Embed, embed.confidence(), &embed)
        } else if page_samples > 0 && cover_direct {
            (Way::External, Confidence::None, &direct)
        } else {
            (Way::Hidden, Confidence::None, &direct)
        };
        let hls: Vec<_> = direct_observations
            .iter()
            .filter(|observation| observation.format == Some(Format::Hls))
            .filter(|observation| {
                matches!(
                    observation.outcome,
                    Outcome::Played | Outcome::Reachable | Outcome::Failed
                )
            })
            .collect();
        let rescued = hls
            .iter()
            .filter(|observation| playlist_only(observation.evidence))
            .count();
        let playlist_only = way != Way::Direct
            && !hls.is_empty()
            && rescued as f64 >= hls.len() as f64 * PASS_RATIO;
        // 打开了拼装的源：这些样本在这类浏览器上都能由脚本播放器拼出来播，算直接播。
        // 探针没有真的拼一遍，所以可信度只到“可达”。
        let assembled = assemble
            && playlist_only
            && matches!(part, Part::Video | Part::Audio)
            && hls
                .iter()
                .filter(|observation| assemblable(observation.evidence))
                .count() as f64
                >= hls.len() as f64 * PASS_RATIO;
        let (way, confidence) = if assembled {
            (Way::Direct, Confidence::Reachable)
        } else {
            (way, confidence)
        };
        if direct.tested() + embed.tested() == 0 && way == Way::Hidden {
            // 正片没有任何可用的观察：不下结论，留空。
            continue;
        }
        rows.push(NewCapability {
            part,
            client_class,
            way,
            confidence,
            playlist_only,
            tested: counted.tested(),
            passed: counted.passed(),
            evidence: json!({
                "direct": direct.evidence(),
                "embed": embed.evidence(),
                "page_samples": page_samples,
                "hls_observations": hls.len(),
                "hls_playlist_only": rescued,
            }),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(evidence: Value) -> Outcome {
        derive_outcome(SampleKind::Video, Some(Format::File), &evidence)
    }

    fn hls(evidence: Value) -> Outcome {
        derive_outcome(SampleKind::Video, Some(Format::Hls), &evidence)
    }

    #[test]
    fn images_need_to_actually_load() {
        let image = |evidence| derive_outcome(SampleKind::Cover, None, &evidence);
        assert_eq!(
            image(json!({"element": {"event": "loaded", "width": 320}})),
            Outcome::Played
        );
        assert_eq!(
            image(json!({"element": {"event": "error"}})),
            Outcome::Failed
        );
        assert_eq!(
            image(json!({"element": {"event": "timeout"}})),
            Outcome::Failed
        );
        assert_eq!(image(json!({})), Outcome::Skipped);
        assert_eq!(
            derive_outcome(
                SampleKind::Page,
                None,
                &json!({"element": {"event": "loaded"}})
            ),
            Outcome::Skipped
        );
    }

    #[test]
    fn files_are_judged_by_real_playback() {
        assert_eq!(
            video(json!({"element": {"event": "playing"}})),
            Outcome::Played
        );
        assert_eq!(
            video(json!({"element": {"event": "loadedmetadata"}})),
            Outcome::Reachable
        );
        assert_eq!(
            video(json!({"element": {"event": "error", "error_code": 2}})),
            Outcome::Failed
        );
        assert_eq!(
            video(json!({"element": {"event": "timeout"}})),
            Outcome::Failed
        );
        assert_eq!(video(json!({})), Outcome::Skipped);
    }

    #[test]
    fn missing_codec_falls_back_to_network_evidence() {
        let base =
            json!({"element": {"event": "error", "error_code": 4}, "codec": {"supported": false}});
        assert_eq!(video(base.clone()), Outcome::Unsupported);
        let mut with_network = base.clone();
        with_network["network"] = json!({"status": 206});
        assert_eq!(video(with_network), Outcome::Reachable);
        let mut with_fetch = base.clone();
        with_fetch["fetch"] = json!({"ok": true, "status": 200});
        assert_eq!(video(with_fetch), Outcome::Reachable);
        let mut blocked = base;
        blocked["network"] = json!({"status": 403});
        assert_eq!(video(blocked), Outcome::Unsupported);
        // 解码器在，却播不了：就是失败，网络层 200 也不算。
        assert_eq!(
            video(
                json!({"element": {"event": "error"}, "codec": {"supported": true}, "network": {"status": 200}})
            ),
            Outcome::Failed
        );
    }

    #[test]
    fn entry_redirect_must_work_too() {
        assert_eq!(
            video(json!({"element": {"event": "playing"}, "entry": {"event": "playing"}})),
            Outcome::Played
        );
        assert_eq!(
            video(json!({"element": {"event": "playing"}, "entry": {"event": "error"}})),
            Outcome::Failed
        );
        assert_eq!(
            video(json!({"element": {"event": "playing"}, "entry": {"event": "loadedmetadata"}})),
            Outcome::Reachable
        );
        assert_eq!(
            video(json!({"element": {"event": "error"}, "entry": {"event": "playing"}})),
            Outcome::Failed
        );
    }

    #[test]
    fn hls_passes_natively_or_through_cross_origin_fetches() {
        assert_eq!(
            hls(json!({"hls": {"native": {"event": "playing"}}})),
            Outcome::Played
        );
        let scripted = json!({"hls": {
            "native": {"event": "unsupported"}, "mse": true,
            "playlist": {"ok": true, "status": 200}, "segment": {"ok": true, "status": 206},
            "key": null, "init": null
        }});
        assert_eq!(hls(scripted.clone()), Outcome::Reachable);
        let mut no_segment = scripted.clone();
        no_segment["hls"]["segment"] = json!({"ok": false});
        assert_eq!(hls(no_segment), Outcome::Failed);
        let mut bad_key = scripted.clone();
        bad_key["hls"]["key"] = json!({"ok": false});
        assert_eq!(hls(bad_key), Outcome::Failed);
        assert_eq!(
            hls(json!({"hls": {"native": {"event": "unsupported"}, "mse": false}})),
            Outcome::Unsupported
        );
        assert_eq!(
            hls(
                json!({"hls": {"native": {"event": "error"}, "mse": true, "playlist": {"ok": false}}})
            ),
            Outcome::Failed
        );
        assert_eq!(hls(json!({})), Outcome::Skipped);
        // 脚本方式经入口取清单也要成功。
        let mut entry_ok = scripted.clone();
        entry_ok["entry"] = json!({"ok": true, "status": 200});
        assert_eq!(hls(entry_ok), Outcome::Reachable);
        let mut entry_bad = scripted;
        entry_bad["entry"] = json!({"ok": false});
        assert_eq!(hls(entry_bad), Outcome::Failed);
    }

    #[test]
    fn embed_playback_is_distinct_from_page_reachability() {
        let embed = |evidence| derive_outcome(SampleKind::Embed, None, &evidence);
        assert_eq!(embed(json!({"frame":{"event":"playing"}})), Outcome::Played);
        assert_eq!(embed(json!({"manual": "yes"})), Outcome::Played);
        assert_eq!(
            embed(json!({"manual": "no", "network": {"status": 200, "frame_blocked": false}})),
            Outcome::Failed
        );
        assert_eq!(
            embed(json!({"network": {"status": 200, "frame_blocked": false}})),
            Outcome::Reachable
        );
        assert_eq!(
            embed(json!({"network": {"status": 200, "frame_blocked": true}})),
            Outcome::Failed
        );
        assert_eq!(
            embed(json!({"network": {"status": 404, "frame_blocked": false}})),
            Outcome::Failed
        );
        assert_eq!(
            embed(json!({"element": {"event": "loaded"}})),
            Outcome::Skipped
        );
    }

    #[test]
    fn playlist_only_needs_peeked_parts_reachable() {
        assert!(playlist_only(
            &json!({"hls": {"peek_segment": {"ok": true}}})
        ));
        assert!(playlist_only(
            &json!({"hls": {"peek_segment": {"ok": true}, "peek_key": {"ok": true}}})
        ));
        assert!(!playlist_only(
            &json!({"hls": {"peek_segment": {"ok": true}, "peek_key": {"ok": false}}})
        ));
        assert!(!playlist_only(
            &json!({"hls": {"peek_segment": {"ok": false}}})
        ));
        assert!(!playlist_only(&json!({"hls": {}})));
        assert!(!playlist_only(&json!({
            "hls": {"peek_segment": {"ok": false}},
            "network": {"peek_segment": {"status": 206}}
        })));
    }

    fn observe<'a>(
        kind: SampleKind,
        format: Option<Format>,
        client_class: ClientClass,
        emulated: bool,
        outcome: Outcome,
        evidence: &'a Value,
    ) -> Observation<'a> {
        Observation {
            kind,
            format,
            client_class,
            emulated,
            outcome,
            evidence,
        }
    }

    fn row(
        rows: &[NewCapability],
        part: Part,
        client_class: ClientClass,
    ) -> Option<&NewCapability> {
        rows.iter()
            .find(|row| row.part == part && row.client_class == client_class)
    }

    #[test]
    fn sparse_video_links_keep_the_external_entry() {
        let e = json!({});
        let observations = [
            observe(
                SampleKind::Video,
                Some(Format::File),
                ClientClass::Desktop,
                true,
                Outcome::Played,
                &e,
            ),
            observe(
                SampleKind::Cover,
                None,
                ClientClass::Desktop,
                true,
                Outcome::Played,
                &e,
            ),
        ];
        let mut batch = observations.to_vec();
        batch.extend(vec![observations[1].clone(); 4]);
        let rows = classify(Some(Part::Video), 5, false, &batch);
        assert_eq!(
            row(&rows, Part::Video, ClientClass::Desktop).unwrap().way,
            Way::External
        );
    }

    #[test]
    fn classifies_direct_sources_per_client_class() {
        let empty = json!({});
        let file = Some(Format::File);
        let observations = [
            observe(
                SampleKind::Cover,
                None,
                ClientClass::Ios,
                false,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Ios,
                false,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Ios,
                false,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Ios,
                false,
                Outcome::Failed,
                &empty,
            ),
            observe(
                SampleKind::Cover,
                None,
                ClientClass::Desktop,
                true,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Desktop,
                true,
                Outcome::Played,
                &empty,
            ),
        ];
        let rows = classify(Some(Part::Video), 1, false, &observations);
        let ios = row(&rows, Part::Video, ClientClass::Ios).unwrap();
        assert_eq!(
            (ios.way, ios.confidence),
            (Way::Direct, Confidence::Verified)
        );
        assert_eq!((ios.tested, ios.passed), (3, 2));
        let desktop = row(&rows, Part::Video, ClientClass::Desktop).unwrap();
        assert_eq!(
            (desktop.way, desktop.confidence),
            (Way::Direct, Confidence::Reachable)
        );
        assert_eq!(
            row(&rows, Part::Cover, ClientClass::Ios).unwrap().way,
            Way::Direct
        );
        // 没测过的类别没有记录。
        assert!(row(&rows, Part::Video, ClientClass::Android).is_none());
        assert!(row(&rows, Part::Cover, ClientClass::Android).is_none());
    }

    #[test]
    fn iphone_conclusions_need_a_real_device() {
        assert!(accepted(ClientClass::Ios, false));
        assert!(!accepted(ClientClass::Ios, true));
        assert!(accepted(ClientClass::Android, true));
        assert!(accepted(ClientClass::Desktop, true));

        let empty = json!({});
        let emulated = |kind, format, client_class| {
            observe(kind, format, client_class, true, Outcome::Played, &empty)
        };
        // 自动化环境自称 iPhone 交来的结果，全部通过也不产生任何结论。
        let rows = classify(
            Some(Part::Video),
            1,
            false,
            &[
                emulated(SampleKind::Cover, None, ClientClass::Ios),
                emulated(SampleKind::Video, Some(Format::File), ClientClass::Ios),
                emulated(SampleKind::Cover, None, ClientClass::Android),
                emulated(SampleKind::Video, Some(Format::File), ClientClass::Android),
            ],
        );
        assert!(row(&rows, Part::Cover, ClientClass::Ios).is_none());
        assert!(row(&rows, Part::Video, ClientClass::Ios).is_none());
        assert_eq!(
            row(&rows, Part::Video, ClientClass::Android)
                .unwrap()
                .confidence,
            Confidence::Reachable
        );
        // 混进真机的结果时，只有真机的算数。
        let real_failure = observe(
            SampleKind::Video,
            Some(Format::File),
            ClientClass::Ios,
            false,
            Outcome::Failed,
            &empty,
        );
        let rows = classify(
            Some(Part::Video),
            0,
            false,
            &[
                emulated(SampleKind::Video, Some(Format::File), ClientClass::Ios),
                emulated(SampleKind::Video, Some(Format::File), ClientClass::Ios),
                real_failure,
            ],
        );
        let video = row(&rows, Part::Video, ClientClass::Ios).unwrap();
        assert_eq!(video.way, Way::Hidden);
        assert_eq!((video.tested, video.passed), (1, 0));
    }

    #[test]
    fn real_devices_outrank_emulated_runs() {
        let empty = json!({});
        let file = Some(Format::File);
        let observations = [
            observe(
                SampleKind::Video,
                file,
                ClientClass::Android,
                true,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Android,
                true,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Android,
                false,
                Outcome::Failed,
                &empty,
            ),
        ];
        let rows = classify(Some(Part::Video), 0, false, &observations);
        let android = row(&rows, Part::Video, ClientClass::Android).unwrap();
        assert_eq!(android.way, Way::Hidden);
        assert_eq!((android.tested, android.passed), (1, 0));
    }

    #[test]
    fn falls_back_to_embed_then_external_then_hidden() {
        let empty = json!({});
        let file = Some(Format::File);
        let failing_video = observe(
            SampleKind::Video,
            file,
            ClientClass::Ios,
            false,
            Outcome::Failed,
            &empty,
        );
        let cover = observe(
            SampleKind::Cover,
            None,
            ClientClass::Ios,
            false,
            Outcome::Played,
            &empty,
        );
        let embed = observe(
            SampleKind::Embed,
            None,
            ClientClass::Ios,
            false,
            Outcome::Played,
            &empty,
        );

        let rows = classify(
            Some(Part::Video),
            1,
            false,
            &[failing_video.clone(), cover.clone(), embed],
        );
        let video = row(&rows, Part::Video, ClientClass::Ios).unwrap();
        assert_eq!(
            (video.way, video.confidence),
            (Way::Embed, Confidence::Verified)
        );

        let rows = classify(
            Some(Part::Video),
            1,
            false,
            &[failing_video.clone(), cover.clone()],
        );
        assert_eq!(
            row(&rows, Part::Video, ClientClass::Ios).unwrap().way,
            Way::External
        );

        // 没有源站作品页，或者封面都显示不了：不展示。
        let rows = classify(Some(Part::Video), 0, false, &[failing_video.clone(), cover]);
        assert_eq!(
            row(&rows, Part::Video, ClientClass::Ios).unwrap().way,
            Way::Hidden
        );
        let bad_cover = observe(
            SampleKind::Cover,
            None,
            ClientClass::Ios,
            false,
            Outcome::Failed,
            &empty,
        );
        let rows = classify(Some(Part::Video), 1, false, &[failing_video, bad_cover]);
        assert_eq!(
            row(&rows, Part::Video, ClientClass::Ios).unwrap().way,
            Way::Hidden
        );
        assert_eq!(
            row(&rows, Part::Cover, ClientClass::Ios).unwrap().way,
            Way::Hidden
        );
    }

    #[test]
    fn images_never_use_embed() {
        let empty = json!({});
        let observations = [
            observe(
                SampleKind::Image,
                None,
                ClientClass::Ios,
                false,
                Outcome::Failed,
                &empty,
            ),
            observe(
                SampleKind::Embed,
                None,
                ClientClass::Ios,
                false,
                Outcome::Played,
                &empty,
            ),
            observe(
                SampleKind::Cover,
                None,
                ClientClass::Ios,
                false,
                Outcome::Played,
                &empty,
            ),
        ];
        let rows = classify(Some(Part::Image), 1, false, &observations);
        assert_eq!(
            row(&rows, Part::Image, ClientClass::Ios).unwrap().way,
            Way::External
        );
    }

    #[test]
    fn flags_sources_that_only_lack_the_playlist() {
        let rescued = json!({"hls": {"peek_segment": {"ok": true}}});
        let stuck = json!({"hls": {"peek_segment": {"ok": false}}});
        let hls = Some(Format::Hls);
        let observations = [
            observe(
                SampleKind::Video,
                hls,
                ClientClass::Android,
                false,
                Outcome::Failed,
                &rescued,
            ),
            observe(
                SampleKind::Video,
                hls,
                ClientClass::Android,
                false,
                Outcome::Failed,
                &rescued,
            ),
            observe(
                SampleKind::Video,
                hls,
                ClientClass::Desktop,
                false,
                Outcome::Failed,
                &stuck,
            ),
        ];
        let rows = classify(Some(Part::Video), 0, false, &observations);
        let android = row(&rows, Part::Video, ClientClass::Android).unwrap();
        assert_eq!(android.way, Way::Hidden);
        assert!(android.playlist_only);
        assert!(
            !row(&rows, Part::Video, ClientClass::Desktop)
                .unwrap()
                .playlist_only
        );
        // 已经能直接播的不算“只差清单”。
        let playing = [observe(
            SampleKind::Video,
            hls,
            ClientClass::Ios,
            false,
            Outcome::Played,
            &rescued,
        )];
        let rows = classify(Some(Part::Video), 0, false, &playing);
        assert!(
            !row(&rows, Part::Video, ClientClass::Ios)
                .unwrap()
                .playlist_only
        );
    }

    #[test]
    fn assembly_turns_playlist_only_into_direct_only_when_switched_on() {
        let scripted = json!({"hls": {"mse": true, "peek_segment": {"ok": true}}});
        let no_mse = json!({"hls": {"mse": false, "peek_segment": {"ok": true}}});
        let stuck = json!({"hls": {"mse": true, "peek_segment": {"ok": false}}});
        let hls = Some(Format::Hls);
        let failed = |client_class, evidence| {
            observe(
                SampleKind::Video,
                hls,
                client_class,
                false,
                Outcome::Failed,
                evidence,
            )
        };
        let observations = [
            failed(ClientClass::Desktop, &scripted),
            failed(ClientClass::Desktop, &scripted),
            failed(ClientClass::Ios, &no_mse),
            failed(ClientClass::Android, &stuck),
        ];
        // 开关关着：和以前一样，只是打上标记。
        let rows = classify(Some(Part::Video), 0, false, &observations);
        let desktop = row(&rows, Part::Video, ClientClass::Desktop).unwrap();
        assert_eq!(desktop.way, Way::Hidden);
        assert!(desktop.playlist_only);
        // 开关开着：脚本播放器能拼出来的那类浏览器算直接播，可信度只到“可达”。
        let rows = classify(Some(Part::Video), 0, true, &observations);
        let desktop = row(&rows, Part::Video, ClientClass::Desktop).unwrap();
        assert_eq!(desktop.way, Way::Direct);
        assert_eq!(desktop.confidence, Confidence::Reachable);
        assert!(desktop.playlist_only);
        // 没有媒体源扩展的浏览器拼不了；分片取不到的更不行。
        let ios = row(&rows, Part::Video, ClientClass::Ios).unwrap();
        assert_eq!(ios.way, Way::Hidden);
        assert!(ios.playlist_only);
        let android = row(&rows, Part::Video, ClientClass::Android).unwrap();
        assert_eq!(android.way, Way::Hidden);
        assert!(!android.playlist_only);
        // 图片源不受这个开关影响。
        let image = [observe(
            SampleKind::Image,
            None,
            ClientClass::Desktop,
            false,
            Outcome::Failed,
            &scripted,
        )];
        let rows = classify(Some(Part::Image), 0, true, &image);
        assert_eq!(
            row(&rows, Part::Image, ClientClass::Desktop).unwrap().way,
            Way::Hidden
        );
    }

    #[test]
    fn unsupported_observations_do_not_count() {
        let empty = json!({});
        let file = Some(Format::File);
        let observations = [
            observe(
                SampleKind::Video,
                file,
                ClientClass::Desktop,
                true,
                Outcome::Unsupported,
                &empty,
            ),
            observe(
                SampleKind::Video,
                file,
                ClientClass::Desktop,
                true,
                Outcome::Skipped,
                &empty,
            ),
        ];
        assert!(classify(Some(Part::Video), 0, false, &observations).is_empty());
        assert!(classify(None, 0, false, &observations).is_empty());
    }
}
