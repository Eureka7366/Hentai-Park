// 直连探针的自动运行器。
//
// 用一个自动化浏览器打开检查页，让它像用户的浏览器那样直接向源站取样本，
// 再把网络层看到的情况（状态码、有没有带来路、嵌入页是否被禁止）补交给后台。
//
// 用法：node run.mjs --page "<检查页的完整链接>" [--class desktop|android] [--timeout 300] [--headed]
//
// 请在一台普通的上网环境里运行（办公电脑、家用网络），不要在后台服务器上运行：
// 要验证的是“用户的浏览器能不能直连”，不是“服务器能不能连”。
// 自动化环境的结果只算“可达”；iPhone / iPad 的结论只认真机，请用手机直接打开检查页。

import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);

const DEVICES = {
  desktop: null,
  android: "Pixel 7",
};

/** 响应头是否禁止被别的站嵌入。 */
export function frameBlocked(headers) {
  const options = (headers["x-frame-options"] || "").toLowerCase();
  if (options.includes("deny") || options.includes("sameorigin")) {
    return true;
  }
  const policy = (headers["content-security-policy"] || "").toLowerCase();
  const ancestors = /frame-ancestors([^;]*)/.exec(policy);
  if (!ancestors) {
    return false;
  }
  const sources = ancestors[1].trim().split(/\s+/).filter(Boolean);
  // 只有明确放行所有站点（* 或 https:）才算可以嵌入。
  return !sources.some((source) => source === "*" || source === "https:" || source === "http:");
}

/**
 * 跑一次检查。
 * @param {{ page: string, clientClass?: "desktop"|"android", timeoutSeconds?: number, headed?: boolean, log?: (line: string) => void }} options
 */
export async function runProbe({ page: pageUrl, clientClass = "desktop", timeoutSeconds = 300, headed = false, log = () => {} }) {
  if (!(clientClass in DEVICES)) {
    throw new Error("--class 只能是 desktop 或 android；iPhone / iPad 请用真机打开检查页");
  }
  const target = new URL(pageUrl);
  const runId = target.searchParams.get("run");
  const token = target.searchParams.get("token");
  if (!runId || !token) {
    throw new Error("检查页链接里缺少 run 或 token");
  }
  target.searchParams.set("auto", "1");
  target.searchParams.set("emulated", "1");
  target.searchParams.set("client", clientClass);
  const backend = target.origin;
  const api = (path) => `${backend}${path}?token=${encodeURIComponent(token)}`;

  const { chromium, devices } = require("playwright");
  const browser = await chromium.launch({
    headless: !headed,
  });
  try {
    const context = await browser.newContext({
      ...(DEVICES[clientClass] ? devices[DEVICES[clientClass]] : { viewport: { width: 1280, height: 800 } }),
      locale: "zh-CN",
    });
    const page = await context.newPage();

    await page.exposeBinding("__parkObserveFrame", async ({ frame }, id, duration) => {
      if (frame !== page.mainFrame() || !Number.isSafeInteger(id)) return false;
      const node = await page.$(`iframe[data-sample="${id}"]`);
      const child = await node?.contentFrame();
      if (!child) return false;
      const starts = new Map();
      for (let n = 0; n < 12 && !child.isDetached(); n++) {
        await page.waitForTimeout(500);
        const descendants = [child];
        for (let i = 0; i < descendants.length && i < 8; i++) descendants.push(...descendants[i].childFrames());
        const media = (await Promise.all(descendants.slice(0, 8).map((frame) => frame.evaluate((expected) =>
          [...document.querySelectorAll("video,audio")].filter((v) => {
            const rect = v.getBoundingClientRect();
            return !v.paused && v.currentSrc && v.readyState >= 2 && rect.width > 90 &&
              rect.bottom > 0 && rect.top < innerHeight && (!expected || v.duration >= expected * 0.8) &&
              !v.closest('[class*="advert" i], [class*="preroll" i], [class*="ad-container" i]');
          }).map(v => [v.currentSrc, v.currentTime]), duration).catch(() => [])))).flat();
        for (const [src, position] of media) {
          if (!starts.has(src)) starts.set(src, position);
          if (position - starts.get(src) > 0.75) return true;
        }
      }
      return false;
    });
    // 同一请求重定向时，按最终响应判断原地址。
    const seen = new Map();
    page.on("response", async (response) => {
      const url = response.url();
      if (url.startsWith(backend) || seen.has(url)) {
        return;
      }
      const record = { status: response.status(), headers: response.headers(), referer_sent: false };
      seen.set(url, record);
      for (let r = response.request().redirectedFrom(); r; r = r.redirectedFrom()) {
        if (!r.url().startsWith(backend)) seen.set(r.url(), record);
      }
      try {
        const headers = await response.request().allHeaders();
        record.referer_sent = Boolean(headers.referer);
      } catch {
        // 请求已经结束，取不到完整的请求头时保持默认值。
      }
    });
    page.on("requestfailed", (request) => {
      const url = request.url();
      if (!url.startsWith(backend) && !seen.has(url)) {
        seen.set(url, { error: request.failure()?.errorText || "failed", headers: {}, referer_sent: false });
      }
    });

    log(`打开检查页（${clientClass}）…`);
    await page.goto(target.href, { waitUntil: "domcontentloaded" });
    await page.waitForFunction(() => window.__parkProbe && window.__parkProbe.done === true, null, {
      timeout: timeoutSeconds * 1000,
    });
    const probe = await page.evaluate(() => ({
      session: window.__parkProbe.session,
      error: window.__parkProbe.error,
      state: document.body.dataset.state,
      results: window.__parkProbe.results,
    }));
    if (probe.error) {
      throw new Error(`检查页报错：${probe.error}`);
    }
    if (probe.state !== "done") {
      throw new Error("检查页有结果没有提交成功，请检查到后台的网络后重跑");
    }
    // 等还在路上的响应头落定。
    await page.waitForTimeout(300);

    const run = await (await fetch(api(`/api/v1/probe/runs/${runId}`))).json();
    const samples = run.samples.filter((sample) => sample.kind !== "page");
    const observe = (url) => {
      const record = url ? seen.get(url) : null;
      if (!record) {
        return null;
      }
      return record.error
        ? { error: record.error, referer_sent: record.referer_sent }
        : { status: record.status, referer_sent: record.referer_sent };
    };
    const observations = [];
    for (const sample of samples) {
      const network = observe(sample.url);
      if (!network) {
        continue;
      }
      if (sample.kind === "embed") {
        const record = seen.get(sample.url);
        network.frame_blocked = record.error ? true : frameBlocked(record.headers);
      }
      const peeked = sample.detail?.hls || {};
      for (const [name, url] of [
        ["peek_segment", peeked.segment_url],
        ["peek_key", peeked.key_url],
        ["peek_init", peeked.init_url],
      ]) {
        const part = observe(url);
        if (part) {
          network[name] = part;
        }
      }
      observations.push({ sample_id: sample.id, network });
    }

    let outcomes = probe.results.map((entry) => ({ sample_id: entry.sample_id, outcome: entry.outcome }));
    if (observations.length) {
      const response = await fetch(api(`/api/v1/probe/runs/${runId}/network`), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ session: probe.session, client_class: clientClass, observations }),
      });
      if (!response.ok) {
        throw new Error(`补交网络观察失败：HTTP ${response.status}`);
      }
      const refined = new Map((await response.json()).outcomes.map((entry) => [entry.sample_id, entry.outcome]));
      outcomes = outcomes.map((entry) => ({ ...entry, outcome: refined.get(entry.sample_id) ?? entry.outcome }));
    }

    const byId = new Map(samples.map((sample) => [sample.id, sample]));
    const rows = outcomes.map((entry) => {
      const sample = byId.get(entry.sample_id);
      const network = observations.find((observation) => observation.sample_id === entry.sample_id)?.network;
      return {
        sample_id: entry.sample_id,
        kind: sample?.kind,
        format: sample?.format || "",
        url: sample?.url,
        outcome: entry.outcome,
        status: network?.status ?? null,
        referer_sent: network?.referer_sent ?? null,
      };
    });
    return { run: runId, source: run.source.key, clientClass, session: probe.session, rows };
  } finally {
    await browser.close();
  }
}

function argument(name) {
  const index = process.argv.indexOf(name);
  return index === -1 ? null : process.argv[index + 1] ?? "";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const page = argument("--page");
  if (!page) {
    console.error('用法：node run.mjs --page "<检查页的完整链接>" [--class desktop|android] [--timeout 300] [--headed]');
    process.exit(2);
  }
  try {
    const result = await runProbe({
      page,
      clientClass: argument("--class") || "desktop",
      timeoutSeconds: Number(argument("--timeout") || 300),
      headed: process.argv.includes("--headed"),
      log: (line) => console.error(line),
    });
    console.log(`源 ${result.source} · ${result.clientClass} · 检查 ${result.run}`);
    for (const row of result.rows) {
      const where = (() => {
        try {
          return new URL(row.url).host;
        } catch {
          return row.url;
        }
      })();
      const kind = `${row.kind}${row.format ? `/${row.format}` : ""}`.padEnd(10);
      const status = row.status === null ? "" : `  HTTP ${row.status}`;
      const referer = row.referer_sent ? "  （带了来路）" : "";
      console.log(`  ${kind} ${String(row.outcome).padEnd(12)} ${where}${status}${referer}`);
    }
    console.log("结果已交回后台。到管理接口查看结论并写入能力表。");
  } catch (error) {
    console.error(`运行失败：${error.message}`);
    process.exit(1);
  }
}
