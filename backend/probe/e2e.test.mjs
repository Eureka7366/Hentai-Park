// 端到端测试：真实的浏览器 + 本机模拟源站 + 演示后台。
//
// 证明三件事：
// 1. 探针在真实浏览器里能分辨“开放 / 要来路 / 只差播放清单 / 封面都取不到”这几种源；
// 2. 浏览器向源站取内容时不带来路，媒体字节由浏览器直接取，后台一个字节也没经手；
// 3. 准入之后，经后台的跳转入口真的能播。
//
// 需要：先在 backend/ 下执行 cargo build --features demo；环境变量
// PARK_BACKEND_TEST_DATABASE_URL 指向一个 PostgreSQL（测试会建临时库，结束时删除）。

import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import test, { after, before } from "node:test";

import { demoBinary, demoFixture, startDemoBackend } from "./harness.mjs";
import { makeWebm } from "./media.mjs";
import { startOrigin } from "./mock-origin.mjs";
import { frameBlocked, runProbe } from "./run.mjs";

const require = createRequire(import.meta.url);
const binary = demoBinary();
const skip = !process.env.PARK_BACKEND_TEST_DATABASE_URL
  ? "没有设置 PARK_BACKEND_TEST_DATABASE_URL"
  : !existsSync(binary)
    ? `没有找到 ${binary}，先执行 cargo build --features demo`
    : false;
if (skip && process.env.PARK_BACKEND_REQUIRE_E2E === "1") {
  throw new Error(`PARK_BACKEND_REQUIRE_E2E=1，但端到端测试无法运行：${skip}`);
}

let origin;
let backend;
let demo;
let media;

const admin = (method, route, body) => demo.admin(method, route, body);

async function ok(method, route, body) {
  const reply = await admin(method, route, body);
  assert.equal(reply.status, 200, `${method} ${route} → ${reply.status} ${JSON.stringify(reply.body)}`);
  return reply.body;
}

/** 抓取并发起一次检查，返回检查页的完整链接和编号。 */
async function startRun(source) {
  await ok("POST", `/api/v1/admin/sources/${source}/crawl`);
  const created = await ok("POST", `/api/v1/admin/sources/${source}/probe-runs`, { items: 3, note: "端到端测试" });
  return { id: created.id, page: `${backend}${created.page_path}` };
}

const capability = (rows, part, clientClass = "desktop") =>
  rows.find((row) => row.part === part && row.client_class === clientClass);

before(async () => {
  if (skip) {
    return;
  }
  media = await makeWebm();
  origin = await startOrigin({ media });
  demo = await startDemoBackend({ fixture: demoFixture(origin.url), binary });
  backend = demo.url;
});

after(async () => {
  await demo?.stop();
  await origin?.close();
});

test("响应头里的嵌入限制能被识别", () => {
  assert.equal(frameBlocked({}), false);
  assert.equal(frameBlocked({ "x-frame-options": "DENY" }), true);
  assert.equal(frameBlocked({ "x-frame-options": "SAMEORIGIN" }), true);
  assert.equal(frameBlocked({ "content-security-policy": "default-src 'self'; frame-ancestors 'self'" }), true);
  assert.equal(frameBlocked({ "content-security-policy": "frame-ancestors 'none'" }), true);
  assert.equal(frameBlocked({ "content-security-policy": "frame-ancestors https://partner.example.com" }), true);
  assert.equal(frameBlocked({ "content-security-policy": "frame-ancestors *" }), false);
  assert.equal(frameBlocked({ "content-security-policy": "default-src 'self'" }), false);
});

test("探针在真实浏览器里分辨各种源", { skip, timeout: 240_000 }, async (t) => {
  const evaluated = {};
  const runs = {};

  await t.test("开放的源：直接播，经跳转入口也能播", async () => {
    const run = await startRun("mock-open");
    const result = await runProbe({ page: run.page, clientClass: "desktop" });
    const video = result.rows.find((row) => row.kind === "video");
    assert.equal(video.outcome, "played", JSON.stringify(result.rows));
    assert.equal(video.referer_sent, false, "向源站取视频时不能带来路");
    assert.equal(result.rows.find((row) => row.kind === "cover").outcome, "played");
    const detail = await ok("GET", `/api/v1/admin/probe-runs/${run.id}`);
    const stored = detail.results.find((entry) => entry.sample_id === video.sample_id);
    assert.equal(stored.evidence.element.event, "playing");
    assert.equal(stored.evidence.entry.event, "playing", "经后台的跳转入口也要真的播起来");
    assert.equal(stored.emulated, true);
    evaluated.open = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    assert.equal(capability(evaluated.open, "video").way, "direct");
    // 自动化环境的结果只算“可达”，不算“已验证”。
    assert.equal(capability(evaluated.open, "video").confidence, "reachable");
    assert.equal(capability(evaluated.open, "cover").way, "direct");
    runs.open = run;
  });

  await t.test("安卓外形下同样检查，结果按浏览器类别分开记", async () => {
    const result = await runProbe({ page: runs.open.page, clientClass: "android" });
    assert.equal(result.clientClass, "android");
    assert.equal(result.rows.find((row) => row.kind === "video").outcome, "played");
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${runs.open.id}/evaluate`)).capabilities;
    assert.equal(capability(rows, "video", "android").way, "direct");
    assert.equal(capability(rows, "video", "desktop").way, "direct");
    assert.equal(capability(rows, "video", "ios"), undefined, "没测过的类别没有记录");
  });

  await t.test("iPhone 只认真机：运行器不提供这个外形，检查页也不替它交结果", async () => {
    await assert.rejects(runProbe({ page: runs.open.page, clientClass: "ios" }), /真机/);
    const { chromium } = require("playwright");
    const browser = await chromium.launch();
    try {
      const page = await browser.newPage();
      await page.goto(`${runs.open.page}&client=ios`);
      await page.waitForFunction(() => document.body.dataset.state === "error", null, { timeout: 15_000 });
      assert.match(await page.locator("#failure-text").innerText(), /只认真机/);
    } finally {
      await browser.close();
    }
    const detail = await ok("GET", `/api/v1/admin/probe-runs/${runs.open.id}`);
    assert.ok(detail.results.length > 0);
    assert.ok(detail.results.every((entry) => entry.client_class !== "ios"));
  });

  await t.test("不给跨域许可的普通文件：播放元素照样能直接播", async () => {
    const run = await startRun("mock-nocors");
    const result = await runProbe({ page: run.page });
    assert.equal(result.rows.find((row) => row.kind === "video").outcome, "played");
  });

  await t.test("要来路的源：直连被拒，改用源站的嵌入页", async () => {
    await ok("PATCH", "/api/v1/admin/sources/mock-locked", { embed_template: `${origin.url}/embed/{id}` });
    const run = await startRun("mock-locked");
    const result = await runProbe({ page: run.page });
    const video = result.rows.find((row) => row.kind === "video");
    assert.equal(video.outcome, "failed");
    assert.equal(video.status, 403);
    assert.equal(video.referer_sent, false);
    assert.equal(result.rows.find((row) => row.kind === "embed").outcome, "reachable");
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    assert.equal(capability(rows, "video").way, "embed");
    runs.locked = run;
  });

  await t.test("禁止被嵌入的页面不算能用", async () => {
    await ok("PATCH", "/api/v1/admin/sources/mock-locked", { embed_template: `${origin.url}/embed-denied/{id}` });
    const run = await startRun("mock-locked");
    const result = await runProbe({ page: run.page });
    assert.equal(result.rows.find((row) => row.kind === "embed").outcome, "failed");
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    // 直连和嵌入都不行，但封面能取到、有作品页：只展示封面，去源站看。
    assert.equal(capability(rows, "video").way, "external");
    await ok("PATCH", "/api/v1/admin/sources/mock-locked", { embed_template: `${origin.url}/embed/{id}` });
  });

  await t.test("开放的 HLS：清单和分片都能跨域取到", async () => {
    const run = await startRun("mock-hls-open");
    const result = await runProbe({ page: run.page });
    const video = result.rows.find((row) => row.kind === "video");
    assert.equal(video.outcome, "reachable", JSON.stringify(result.rows));
    const detail = await ok("GET", `/api/v1/admin/probe-runs/${run.id}`);
    const evidence = detail.results.find((entry) => entry.sample_id === video.sample_id).evidence;
    assert.equal(evidence.hls.playlist.ok, true);
    assert.equal(evidence.hls.segment.ok, true);
    assert.equal(evidence.entry.ok, true, "经跳转入口取清单也要成功");
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    assert.equal(capability(rows, "video").way, "direct");
    assert.equal(capability(rows, "video").playlist_only, false);
  });

  await t.test("清单要来路、分片开放：标记为“只差播放清单”", async () => {
    const run = await startRun("mock-hls-guarded");
    const result = await runProbe({ page: run.page });
    assert.equal(result.rows.find((row) => row.kind === "video").outcome, "failed");
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    const video = capability(rows, "video");
    assert.equal(video.way, "external");
    assert.equal(video.playlist_only, true);
    const summary = await ok("GET", "/api/v1/admin/summary");
    assert.equal(summary.ways.desktop.playlist_only, 1);
  });

  await t.test("封面都取不到的源：不展示，也不能准入", async () => {
    const run = await startRun("mock-hidden");
    const result = await runProbe({ page: run.page });
    assert.equal(result.rows.find((row) => row.kind === "cover").outcome, "failed");
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    assert.equal(capability(rows, "cover").way, "hidden");
    assert.equal(capability(rows, "video").way, "hidden");
    const refused = await admin("POST", "/api/v1/admin/sources/mock-hidden/status", { status: "admitted" });
    assert.equal(refused.status, 409);
    assert.equal(refused.body.error.code, "nothing_watchable");
  });

  await t.test("真机流程：人工确认嵌入页，结论是“已验证”", async () => {
    const run = await startRun("mock-locked");
    const { chromium } = require("playwright");
    const browser = await chromium.launch({ args: ["--autoplay-policy=no-user-gesture-required"] });
    try {
      const context = await browser.newContext({ viewport: { width: 390, height: 844 }, locale: "zh-CN" });
      // 让检查页把这次访问当作真机。
      await context.addInitScript(() => {
        Object.defineProperty(Navigator.prototype, "webdriver", { get: () => false });
      });
      const page = await context.newPage();
      await page.goto(run.page);
      await page.getByRole("button", { name: "开始检查" }).click();
      await page.getByRole("heading", { name: "嵌入页确认" }).waitFor({ timeout: 90_000 });
      // 嵌入页里，源站自己的播放器带着本站来路取到了视频。
      const frame = page.frameLocator("#embed-frame iframe");
      await frame.locator("video").waitFor({ timeout: 15_000 });
      await page.waitForFunction(
        () => {
          const frame = document.querySelector("#embed-frame iframe");
          return Boolean(frame) && frame.getAttribute("sandbox") === "allow-scripts allow-same-origin allow-presentation";
        },
        null,
        { timeout: 5_000 },
      );
      await page.getByRole("button", { name: "能播放", exact: true }).click();
      await page.waitForFunction(() => document.body.dataset.state === "done", null, { timeout: 30_000 });
      assert.match(await page.locator("#done-text").innerText(), /结果已经提交/);
    } finally {
      await browser.close();
    }
    const detail = await ok("GET", `/api/v1/admin/probe-runs/${run.id}`);
    assert.ok(detail.results.every((entry) => entry.emulated === false));
    const rows = (await ok("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`)).capabilities;
    assert.equal(capability(rows, "video").way, "embed");
    assert.equal(capability(rows, "video").confidence, "verified");
    assert.equal(capability(rows, "cover").confidence, "verified");
  });

  await t.test("准入之后：经跳转入口真的能播，后台没有经手任何媒体字节", async () => {
    await ok("POST", "/api/v1/admin/sources/mock-open/status", { status: "admitted" });
    const feed = await (await fetch(`${backend}/api/v1/feed?client=desktop`)).json();
    assert.equal(feed.items.length, 1);
    const item = feed.items[0];
    assert.equal(item.way, "direct");
    assert.equal(item.cover.url, `${origin.url}/cover/o1.png`);

    // 入口本身：一条跳转，没有正文。
    const hop = await fetch(`${backend}${item.play.url}?client=desktop`, { redirect: "manual" });
    assert.equal(hop.status, 302);
    assert.equal(hop.headers.get("location"), `${origin.url}/open/video.webm`);
    assert.equal(hop.headers.get("referrer-policy"), "no-referrer");
    assert.equal((await hop.arrayBuffer()).byteLength, 0);

    // 在真实的页面里，把播放器的地址指向入口。
    await fetch(`${origin.url}/__reset`);
    const { chromium } = require("playwright");
    const browser = await chromium.launch({ args: ["--autoplay-policy=no-user-gesture-required"] });
    try {
      const page = await browser.newPage();
      await page.goto(`${backend}/probe`);
      const played = await page.evaluate(
        (source) =>
          new Promise((resolve) => {
            const video = document.createElement("video");
            video.muted = true;
            video.playsInline = true;
            video.addEventListener("timeupdate", () => {
              if (video.currentTime > 0.2) {
                resolve({ ok: true, time: video.currentTime, width: video.videoWidth });
              }
            });
            video.addEventListener("error", () => resolve({ ok: false, code: video.error?.code }));
            setTimeout(() => resolve({ ok: false, code: "timeout" }), 20_000);
            document.body.append(video);
            video.src = source;
            video.play().catch(() => {});
          }),
        `${item.play.url}?client=desktop`,
      );
      assert.deepEqual({ ok: played.ok, width: played.width }, { ok: true, width: 320 });
    } finally {
      await browser.close();
    }
    const requests = origin.log.filter((entry) => entry.path === "/open/video.webm");
    assert.ok(requests.length >= 1, "视频应当由浏览器直接向源站取");
    assert.ok(requests.every((entry) => entry.browser && entry.referer === null), JSON.stringify(requests));
    const servedByOrigin = requests.reduce((total, entry) => total + entry.bytes, 0);
    assert.ok(servedByOrigin >= media.length, `源站应当发出整段视频，实际 ${servedByOrigin} 字节`);

    // 没准入的源、没测过的浏览器类别：入口不给地址。
    const lockedId = (await ok("GET", "/api/v1/admin/sources/mock-locked")).items;
    assert.equal(lockedId, 1);
    assert.equal((await fetch(`${backend}${item.play.url}?client=ios`, { redirect: "manual" })).status, 404);
  });

  await t.test("整场测试的账：来路、字节、后台的出口计数", async () => {
    const log = await (await fetch(`${origin.url}/__log`)).json();
    // 整场测试重置过一次日志，这里再看全程累计的出口计数。
    const egress = await ok("GET", "/api/v1/admin/egress");
    assert.equal(egress.violations_total, 0);
    assert.equal(egress.classes.redirect.bytes, 0);
    assert.equal(egress.classes.thumbnail.responses, 0);
    // 后台全程发出的只有页面、脚本和接口数据，总量远小于一段视频经手一次的量。
    assert.ok(egress.bytes_total < 1024 * 1024, `后台出口总量 ${egress.bytes_total} 字节`);
    for (const entry of log) {
      assert.ok(!String(entry.referer || "").startsWith(backend), `来路泄漏给了源站：${JSON.stringify(entry)}`);
    }
  });

  await t.test("后台自己只向源站读过播放清单", async () => {
    // 重新跑一次要读清单的取样，查看源站日志里“不是浏览器发来的请求”。
    await fetch(`${origin.url}/__reset`);
    await startRun("mock-hls-guarded");
    await startRun("mock-open");
    const log = await (await fetch(`${origin.url}/__log`)).json();
    const fromBackend = log.filter((entry) => !entry.browser);
    assert.ok(fromBackend.length >= 1, "取样时后台应当读过一次清单");
    for (const entry of fromBackend) {
      assert.match(entry.path, /\.m3u8$/, `后台向源站取了清单以外的东西：${JSON.stringify(entry)}`);
    }
    // 取样阶段没有任何浏览器参与，所以视频、分片、封面一个请求都没有。
    assert.deepEqual(
      log.filter((entry) => !entry.path.endsWith(".m3u8")),
      [],
    );
  });
});
