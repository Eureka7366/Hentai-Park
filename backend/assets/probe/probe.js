// 直连检查页。
//
// 让这台设备的浏览器直接向源站取样本，把看到的现象如实交回后台；结论由后台判定
// （规则在 src/probe/classify.rs）。本页不带任何播放器库，也不经后台取任何内容。
"use strict";

(() => {
  const params = new URLSearchParams(location.search);
  const runId = params.get("run") || "";
  const token = params.get("token") || "";
  const auto = params.get("auto") === "1";
  const emulated = params.get("emulated") === "1" || navigator.webdriver === true;

  const MEDIA_SECONDS = 20;
  const HLS_SECONDS = 25;
  const IMAGE_SECONDS = 15;
  const FETCH_SECONDS = 12;
  const PLAYLIST_BYTES = 512 * 1024;
  // 嵌入页按正式环境同样的限制打开：不能跳走整个页面。严格档不能弹窗、不带来路；
  // 运营方给这个源打开了宽松档时，另外放行弹窗和表单，并带上本站的来路。
  const EMBED_SANDBOX = "allow-scripts allow-same-origin allow-presentation";
  const EMBED_SANDBOX_RELAXED = `${EMBED_SANDBOX} allow-popups allow-popups-to-escape-sandbox allow-forms`;
  const EMBED_ALLOW = "autoplay; fullscreen; encrypted-media; picture-in-picture";

  const KIND_LABELS = { cover: "封面", image: "图片", video: "视频", audio: "音频", embed: "嵌入页" };
  const OUTCOME_LABELS = {
    played: "能直连",
    reachable: "地址可达",
    failed: "不能直连",
    unsupported: "本机无法判断",
    skipped: "未检查",
  };
  // 嵌入页不是“直连”，换一套说法。
  const EMBED_LABELS = { played: "能嵌入", reachable: "页面可达", failed: "不能嵌入" };
  const CLASS_LABELS = { ios: "iPhone / iPad", android: "安卓", desktop: "电脑" };

  const $ = (id) => document.getElementById(id);
  const show = (id, visible = true) => {
    $(id).hidden = !visible;
  };

  function detectClass() {
    const wanted = params.get("client");
    if (wanted === "ios" || wanted === "android" || wanted === "desktop") {
      return wanted;
    }
    const agent = navigator.userAgent;
    // iPad 的“桌面版网站”模式自称 Mac，靠触点数量分辨。
    if (/iPhone|iPad|iPod/.test(agent) || (/Macintosh/.test(agent) && navigator.maxTouchPoints > 1)) {
      return "ios";
    }
    return /Android/.test(agent) ? "android" : "desktop";
  }

  function sessionId() {
    const key = `park-probe-session-${runId}`;
    const fresh = () => {
      const bytes = new Uint8Array(12);
      crypto.getRandomValues(bytes);
      return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
    };
    try {
      const saved = localStorage.getItem(key);
      if (saved && /^[A-Za-z0-9_-]{8,64}$/.test(saved)) {
        return saved;
      }
      const created = fresh();
      localStorage.setItem(key, created);
      return created;
    } catch {
      return fresh();
    }
  }

  const clientClass = detectClass();
  const session = sessionId();
  const state = { run: null, rows: new Map(), results: [], pending: [], submitted: 0, failedSubmit: false };
  // 自动运行器从这里读进度。
  window.__parkProbe = { done: false, session, clientClass, results: state.results, error: null };

  const api = (path) => `${path}${path.includes("?") ? "&" : "?"}token=${encodeURIComponent(token)}`;

  function fail(message) {
    show("intro", false);
    show("progress", false);
    $("failure-text").textContent = message;
    show("failure");
    $("subtitle").textContent = "";
    document.body.dataset.state = "error";
    window.__parkProbe.error = message;
    window.__parkProbe.done = true;
  }

  // ---- 取样本清单 ----

  async function load() {
    if (!/^[0-9a-f-]{36}$/i.test(runId) || !token) {
      fail("链接不完整。请向管理员要一条新的检查链接。");
      return;
    }
    if (emulated && clientClass === "ios") {
      // 后台不收这种结果（规则在 src/probe/classify.rs 的 accepted）。
      fail("iPhone 和 iPad 的检查只认真机，自动化环境的结果不算数。请在 iPhone 或 iPad 上用 Safari 直接打开这条链接。");
      return;
    }
    let response;
    try {
      response = await fetch(api(`/api/v1/probe/runs/${runId}`), { cache: "no-store" });
    } catch {
      fail("连不上后台。请检查网络后刷新本页。");
      return;
    }
    if (response.status === 410) {
      fail("这条检查链接已经过期。请向管理员要一条新的。");
      return;
    }
    if (!response.ok) {
      fail("链接无效。请向管理员要一条新的检查链接。");
      return;
    }
    state.run = await response.json();
    const testable = state.run.samples.filter((sample) => sample.kind !== "page");
    const pages = state.run.samples.length - testable.length;
    $("subtitle").textContent = state.run.note || "检查这个源的内容能否由浏览器直接取到。";
    $("fact-source").textContent = `${state.run.source.name}（${state.run.source.key}）`;
    $("fact-device").textContent = `${CLASS_LABELS[clientClass]}${emulated ? " · 自动化环境" : ""}`;
    $("fact-samples").textContent = `${testable.length} 个${pages ? `，另有 ${pages} 个作品页` : ""}`;
    $("fact-expires").textContent = formatTime(state.run.expires_at);
    document.title = `直连检查 · ${state.run.source.name}`;
    show("intro");
    document.body.dataset.state = "ready";
    if (!testable.length) {
      $("start").disabled = true;
      $("subtitle").textContent = "这次检查没有可以在浏览器里试的样本。";
      return;
    }
    $("start").addEventListener("click", () => start(testable), { once: true });
    if (auto) {
      $("start").click();
    }
  }

  function formatTime(text) {
    const at = new Date(text);
    return Number.isNaN(at.getTime())
      ? "—"
      : at.toLocaleString("zh-CN", { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
  }

  // ---- 界面 ----

  function hostOf(url) {
    try {
      const parsed = new URL(url);
      return `${parsed.host}${parsed.pathname}`;
    } catch {
      return url;
    }
  }

  function addRow(sample) {
    const item = document.createElement("li");
    item.className = "sample";
    const what = document.createElement("span");
    what.className = "what";
    what.textContent = `${KIND_LABELS[sample.kind] || sample.kind}${sample.format === "hls" ? " · HLS" : ""}`;
    const where = document.createElement("span");
    where.className = "where";
    where.textContent = hostOf(sample.url);
    const verdict = document.createElement("span");
    verdict.className = "verdict chip";
    verdict.textContent = "等待";
    const preview = document.createElement("div");
    preview.className = "preview";
    item.append(what, verdict, where, preview);
    $("samples").append(item);
    state.rows.set(sample.id, { verdict, preview });
  }

  function mark(sample, outcome, text) {
    const row = state.rows.get(sample.id);
    if (!row) {
      return;
    }
    const labels = sample.kind === "embed" ? { ...OUTCOME_LABELS, ...EMBED_LABELS } : OUTCOME_LABELS;
    row.verdict.className = `verdict chip ${outcome}`;
    row.verdict.textContent = text || labels[outcome] || outcome;
  }

  function progress(done, total, text) {
    const bar = document.querySelector(".bar");
    bar.setAttribute("aria-valuemax", String(total));
    bar.setAttribute("aria-valuenow", String(done));
    const step = total ? Math.round((done / total) * 10) * 10 : 0;
    $("bar-fill").className = step ? `p${step}` : "";
    $("status").textContent = text;
  }

  // ---- 各种检查 ----

  const finite = (value) => (Number.isFinite(value) ? Math.round(value * 100) / 100 : undefined);

  function testImage(url, slot) {
    return new Promise((resolve) => {
      const image = new Image();
      image.referrerPolicy = "no-referrer";
      image.decoding = "async";
      image.alt = "";
      const timer = setTimeout(() => finish({ event: "timeout" }), IMAGE_SECONDS * 1000);
      const finish = (result) => {
        clearTimeout(timer);
        image.onload = image.onerror = null;
        resolve(result);
      };
      image.onload = () => finish({ event: "loaded", width: image.naturalWidth, height: image.naturalHeight });
      image.onerror = () => finish({ event: "error" });
      slot.replaceChildren(image);
      image.src = url;
    });
  }

  // 用播放元素试一个地址：真的播起来（时间在走）算 playing；只读到了时长等信息算 loadedmetadata。
  function testMedia(tag, url, slot, seconds) {
    return new Promise((resolve) => {
      const element = document.createElement(tag);
      element.muted = true;
      element.playsInline = true;
      element.preload = "auto";
      element.setAttribute("muted", "");
      element.setAttribute("playsinline", "");
      element.setAttribute("webkit-playsinline", "");
      let metadata = null;
      let blocked = false;
      let settled = false;
      const info = () => ({
        duration: finite(element.duration),
        width: element.videoWidth || undefined,
        height: element.videoHeight || undefined,
      });
      const finish = (result) => {
        if (settled) {
          return;
        }
        settled = true;
        clearTimeout(timer);
        // 立刻停止下载：检查只需要开头的一小段。
        element.pause();
        element.removeAttribute("src");
        element.load();
        element.remove();
        resolve(result);
      };
      const timer = setTimeout(
        () => finish(metadata ? { event: "loadedmetadata", ...metadata } : { event: "timeout" }),
        seconds * 1000,
      );
      element.addEventListener("loadedmetadata", () => {
        metadata = info();
        if (blocked) {
          finish({ event: "loadedmetadata", autoplay_blocked: true, ...metadata });
        }
      });
      element.addEventListener("timeupdate", () => {
        if (element.currentTime > 0) {
          finish({ event: "playing", current_time: finite(element.currentTime), ...info() });
        }
      });
      element.addEventListener("error", () => {
        finish({ event: "error", error_code: element.error ? element.error.code : 0 });
      });
      slot.replaceChildren(element);
      element.src = url;
      const attempt = element.play();
      if (attempt && typeof attempt.catch === "function") {
        attempt.catch((error) => {
          if (error && error.name === "NotAllowedError") {
            blocked = true;
            if (metadata) {
              finish({ event: "loadedmetadata", autoplay_blocked: true, ...metadata });
            }
          }
        });
      }
    });
  }

  const passed = (result) => !!result && (result.event === "playing" || result.event === "loadedmetadata");

  // 跨域直接取一个地址，只看响应头就断开，不下载正文。
  async function fetchCheck(url) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), FETCH_SECONDS * 1000);
    try {
      const response = await fetch(url, {
        mode: "cors",
        credentials: "omit",
        cache: "no-store",
        referrerPolicy: "no-referrer",
        signal: controller.signal,
      });
      const result = { ok: response.ok, status: response.status };
      controller.abort();
      return result;
    } catch (error) {
      return { ok: false, error: error && error.name === "AbortError" ? "timeout" : "blocked" };
    } finally {
      clearTimeout(timer);
    }
  }

  // 跨域读一份播放清单的文本（清单很小）。
  async function fetchText(url) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), FETCH_SECONDS * 1000);
    try {
      const response = await fetch(url, {
        mode: "cors",
        credentials: "omit",
        cache: "no-store",
        referrerPolicy: "no-referrer",
        signal: controller.signal,
      });
      const result = { ok: response.ok, status: response.status };
      if (!response.ok) {
        controller.abort();
        return { result };
      }
      const length = Number(response.headers.get("content-length") || 0);
      if (length > PLAYLIST_BYTES) {
        controller.abort();
        return { result: { ok: false, status: response.status, error: "too_large" } };
      }
      const text = await response.text();
      return { result, text: text.slice(0, PLAYLIST_BYTES), url: response.url || url };
    } catch (error) {
      return { result: { ok: false, error: error && error.name === "AbortError" ? "timeout" : "blocked" } };
    } finally {
      clearTimeout(timer);
    }
  }

  // 从清单里取出第一个子清单，或第一个分片、密钥和初始化段的地址。
  function parsePlaylist(base, text) {
    if (!text.replace(/^\uFEFF/, "").trimStart().startsWith("#EXTM3U")) {
      return null;
    }
    const lines = text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
    const resolve = (reference) => {
      try {
        return new URL(reference, base).href;
      } catch {
        return null;
      }
    };
    const attribute = (line, name) => {
      const match = new RegExp(`${name}="([^"]*)"`).exec(line);
      return match ? match[1] : null;
    };
    const found = { variant: null, segment: null, key: null, init: null };
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index];
      if (line.startsWith("#EXT-X-STREAM-INF")) {
        const next = lines.slice(index + 1).find((candidate) => !candidate.startsWith("#"));
        if (next && !found.variant) {
          found.variant = resolve(next);
        }
      } else if (line.startsWith("#EXT-X-KEY") && !found.key && !/METHOD=NONE/.test(line)) {
        const uri = attribute(line, "URI");
        found.key = uri ? resolve(uri) : null;
      } else if (line.startsWith("#EXT-X-MAP") && !found.init) {
        const uri = attribute(line, "URI");
        found.init = uri ? resolve(uri) : null;
      } else if (!line.startsWith("#") && !found.segment && !found.variant) {
        found.segment = resolve(line);
      }
    }
    return found;
  }

  const CODECS = {
    mp4: 'video/mp4; codecs="avc1.42E01E, mp4a.40.2"',
    m4v: 'video/mp4; codecs="avc1.42E01E, mp4a.40.2"',
    mov: 'video/mp4; codecs="avc1.42E01E, mp4a.40.2"',
    webm: "video/webm",
    mp3: "audio/mpeg",
    m4a: 'audio/mp4; codecs="mp4a.40.2"',
    aac: "audio/aac",
    ogg: "audio/ogg",
    opus: 'audio/ogg; codecs="opus"',
    flac: "audio/flac",
    wav: "audio/wav",
  };

  // 这个浏览器带不带这种文件的解码器。自动化环境常常不带 H.264，那时播不了不说明地址不通。
  function codecSupported(url, tag) {
    const probe = document.createElement(tag);
    let extension = "";
    try {
      extension = (new URL(url).pathname.split(".").pop() || "").toLowerCase();
    } catch {
      extension = "";
    }
    if (CODECS[extension]) {
      return probe.canPlayType(CODECS[extension]) !== "";
    }
    // 看不出格式：绝大多数是 MP4。连 MP4 都不能解码的浏览器，结果不可信。
    return probe.canPlayType(tag === "audio" ? CODECS.mp3 : CODECS.mp4) === "" ? false : null;
  }

  const entryUrl = (sample) => (sample.entry_path ? api(sample.entry_path) : null);

  async function testFile(sample, tag, slot) {
    const evidence = {};
    const supported = codecSupported(sample.url, tag);
    if (supported !== null) {
      evidence.codec = { supported };
    }
    evidence.element = await testMedia(tag, sample.url, slot, MEDIA_SECONDS);
    if (!passed(evidence.element)) {
      evidence.fetch = await fetchCheck(sample.url);
    } else if (entryUrl(sample)) {
      // 正式播放时地址是经后台的跳转入口交给播放器的，照样走一遍。
      evidence.entry = await testMedia(tag, entryUrl(sample), slot, MEDIA_SECONDS);
    }
    return evidence;
  }

  async function testHls(sample, slot) {
    const hls = {};
    const evidence = { hls };
    const probe = document.createElement("video");
    const native =
      probe.canPlayType("application/vnd.apple.mpegurl") !== "" || probe.canPlayType("application/x-mpegURL") !== "";
    hls.mse = !!(window.MediaSource || window.ManagedMediaSource);
    hls.native = native ? await testMedia("video", sample.url, slot, HLS_SECONDS) : { event: "unsupported" };
    let scripted = false;
    if (!passed(hls.native)) {
      // 浏览器自己不会放 HLS 时，脚本播放器要能跨域读到清单和分片才行。
      const first = await fetchText(sample.url);
      hls.playlist = first.result;
      let media = first.text ? parsePlaylist(first.url, first.text) : null;
      if (media && media.variant) {
        const second = await fetchText(media.variant);
        hls.variant = second.result;
        if (!second.result.ok) {
          hls.playlist = second.result;
        }
        media = second.text ? parsePlaylist(second.url, second.text) : null;
      }
      if (media && media.segment) {
        hls.segment = await fetchCheck(media.segment);
      }
      if (media && media.key) {
        hls.key = await fetchCheck(media.key);
      }
      if (media && media.init) {
        hls.init = await fetchCheck(media.init);
      }
      scripted =
        hls.mse &&
        !!hls.playlist && hls.playlist.ok &&
        !!hls.segment && hls.segment.ok &&
        (!hls.key || hls.key.ok) &&
        (!hls.init || hls.init.ok);
    }
    if (passed(hls.native)) {
      evidence.entry = await testMedia("video", entryUrl(sample), slot, HLS_SECONDS);
    } else if (scripted) {
      evidence.entry = await fetchCheck(entryUrl(sample));
    } else {
      // 直连不行时，再看后台读到的清单里的分片这台设备能不能直接取到：
      // 能取到，说明这个源“只差播放清单”这一步。
      const peeked = (sample.detail && sample.detail.hls) || {};
      if (peeked.segment_url) {
        hls.peek_segment = await fetchCheck(peeked.segment_url);
      }
      if (peeked.key_url) {
        hls.peek_key = await fetchCheck(peeked.key_url);
      }
      if (peeked.init_url) {
        hls.peek_init = await fetchCheck(peeked.init_url);
      }
    }
    return evidence;
  }

  function embedFrame(sample) {
    const frame = document.createElement("iframe");
    const relaxed = state.run && state.run.source.embed_mode === "relaxed";
    frame.setAttribute("sandbox", relaxed ? EMBED_SANDBOX_RELAXED : EMBED_SANDBOX);
    frame.setAttribute("allow", EMBED_ALLOW);
    frame.setAttribute("allowfullscreen", "");
    frame.referrerPolicy = relaxed ? "strict-origin" : "no-referrer";
    frame.title = "源站的嵌入播放页";
    frame.src = sample.url;
    return frame;
  }

  // 独立运行器能观察子框架的时间进度。普通网页无法读取跨域播放器。
  function testEmbedAutomatically(sample, slot) {
    return new Promise((resolve) => {
      const frame = embedFrame(sample);
      const timer = setTimeout(() => finish("timeout"), 10000);
      const finish = (event) => {
        clearTimeout(timer);
        frame.remove();
        resolve({ frame: { event } });
      };
      frame.dataset.sample = String(sample.id);
      frame.addEventListener("load", async () => {
        const playing = await window.__parkObserveFrame?.(sample.id, sample.detail?.duration).catch(() => false);
        finish(playing ? "playing" : "load");
      }, { once: true });
      slot.replaceChildren(frame);
    });
  }

  function confirmEmbed(sample, index, total) {
    return new Promise((resolve) => {
      const frame = embedFrame(sample);
      $("embed-frame").replaceChildren(frame);
      $("embed-host").textContent = hostOf(sample.url);
      $("embed-count").textContent = total > 1 ? `${index + 1} / ${total}` : "";
      show("embed");
      const calm = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      $("embed").scrollIntoView({ block: "start", behavior: calm ? "auto" : "smooth" });
      const buttons = { yes: $("embed-yes"), no: $("embed-no"), skip: $("embed-skip") };
      const finish = (answer) => {
        for (const button of Object.values(buttons)) {
          button.onclick = null;
        }
        frame.remove();
        show("embed", false);
        resolve(answer ? { manual: answer } : {});
      };
      buttons.yes.onclick = () => finish("yes");
      buttons.no.onclick = () => finish("no");
      buttons.skip.onclick = () => finish(null);
    });
  }

  // ---- 上报 ----

  async function submit(entries) {
    const response = await fetch(api(`/api/v1/probe/runs/${runId}/results`), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ session, client_class: clientClass, emulated, results: entries }),
    });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}`);
    }
    return (await response.json()).outcomes;
  }

  async function report(sample, evidence) {
    const entry = { sample_id: sample.id, evidence };
    state.results.push(entry);
    try {
      const [outcome] = await submit([entry]);
      state.submitted += 1;
      entry.outcome = outcome.outcome;
      mark(sample, outcome.outcome);
    } catch {
      state.pending.push({ sample, entry });
      mark(sample, "skipped", "未提交");
    }
  }

  async function flushPending() {
    const waiting = state.pending.splice(0);
    for (const { sample, entry } of waiting) {
      try {
        const [outcome] = await submit([{ sample_id: entry.sample_id, evidence: entry.evidence }]);
        state.submitted += 1;
        entry.outcome = outcome.outcome;
        mark(sample, outcome.outcome);
      } catch {
        state.pending.push({ sample, entry });
      }
    }
  }

  function finishUp() {
    show("done");
    const counts = { played: 0, reachable: 0, failed: 0, unsupported: 0, skipped: 0 };
    for (const entry of state.results) {
      counts[entry.outcome || "skipped"] += 1;
    }
    const parts = [`${counts.played + counts.reachable} 项通过`, `${counts.failed} 项未通过`];
    if (counts.unsupported + counts.skipped) {
      parts.push(`${counts.unsupported + counts.skipped} 项没有结论`);
    }
    if (state.pending.length) {
      $("done-title").textContent = "检查完成，但有结果没交上去";
      $("done-text").textContent = `${state.pending.length} 项结果没有提交成功。请检查网络后点“重新提交”。`;
      $("retry").hidden = false;
      $("retry").onclick = async () => {
        $("retry").disabled = true;
        await flushPending();
        $("retry").disabled = false;
        finishUp();
      };
    } else {
      $("done-title").textContent = "检查完成";
      $("done-text").textContent = `${parts.join("，")}。结果已经提交，可以关闭本页。`;
      $("retry").hidden = true;
    }
    document.body.dataset.state = state.pending.length ? "pending" : "done";
    window.__parkProbe.done = true;
  }

  // ---- 主流程 ----

  async function start(samples) {
    show("intro", false);
    show("progress");
    document.body.dataset.state = "running";
    for (const sample of samples) {
      addRow(sample);
    }
    const automatic = samples.filter((sample) => sample.kind !== "embed" || emulated);
    const manual = samples.filter((sample) => sample.kind === "embed" && !emulated);
    let done = 0;
    for (const sample of automatic) {
      const row = state.rows.get(sample.id);
      progress(done, samples.length, `正在检查第 ${done + 1} 个，共 ${samples.length} 个…`);
      mark(sample, "running", "检查中");
      let evidence;
      try {
        if (sample.kind === "cover" || sample.kind === "image") {
          evidence = { element: await testImage(sample.url, row.preview) };
        } else if (sample.kind === "embed") {
          evidence = await testEmbedAutomatically(sample, row.preview);
        } else if (sample.format === "hls") {
          evidence = await testHls(sample, row.preview);
        } else {
          evidence = await testFile(sample, sample.kind === "audio" ? "audio" : "video", row.preview);
        }
      } catch (error) {
        evidence = { page_error: String((error && error.message) || error).slice(0, 200) };
      }
      row.preview.replaceChildren();
      await report(sample, evidence);
      done += 1;
    }
    for (const [index, sample] of manual.entries()) {
      progress(done, samples.length, "请确认下面的嵌入页能不能播放。");
      mark(sample, "running", "等待确认");
      await report(sample, await confirmEmbed(sample, index, manual.length));
      done += 1;
    }
    progress(samples.length, samples.length, "全部检查完毕。");
    finishUp();
  }

  load();
})();
