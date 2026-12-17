// 本机演示：一条命令把“新源准入”和“不中转”完整走一遍，全程不接触任何真实站点。
//
// 它启动一个本机模拟源站（六种常见的源站规则）和演示后台，用自动化浏览器逐个做直连检查，
// 准入能看的源，再在真实浏览器里经后台的跳转入口播放一段视频，最后把账打印出来：
// 视频字节是谁发的、带没带来路、后台自己发出了多少字节。
//
// 用法（在 backend/probe 下）：
//   node demo.mjs              走完后保持运行，可以在本机浏览器里打开打印出来的链接
//   node demo.mjs --exit       走完就退出
//   node demo.mjs --port 8788  固定演示后台的端口（默认随机）
//
// 需要：先在 backend/ 下执行 cargo build --features demo；环境变量
// PARK_BACKEND_TEST_DATABASE_URL 指向一个 PostgreSQL（演示会建一个临时库，结束时删除）。

import { existsSync } from "node:fs";
import { createRequire } from "node:module";

import { DEMO_SOURCES, demoBinary, demoFixture, startDemoBackend } from "./harness.mjs";
import { makeWebm } from "./media.mjs";
import { startOrigin } from "./mock-origin.mjs";
import { runProbe } from "./run.mjs";

const require = createRequire(import.meta.url);

const WAYS = { direct: "直接播", embed: "嵌入源站播放器", external: "去源站看", hidden: "不展示" };
const COVERS = { direct: "能直连", hidden: "取不到" };
const REFUSALS = {
  nothing_watchable: "封面和正片都取不到，准入了也没有东西可展示",
  not_evaluated: "还没有按当前插件版本做过检查",
  not_eligible: "不在收录范围内",
};

const argument = (name) => {
  const index = process.argv.indexOf(name);
  return index === -1 ? null : process.argv[index + 1] ?? "";
};
const say = (line = "") => console.log(line);
const step = (number, title) => say(`\n[${number}/5] ${title}`);
/** 按显示宽度补空格：一个汉字占两格。 */
const pad = (text, width) => {
  const shown = [...text].reduce((total, character) => total + (character.charCodeAt(0) > 0xff ? 2 : 1), 0);
  return text + " ".repeat(Math.max(1, width - shown));
};
const bytes = (count) => (count >= 1024 ? `${(count / 1024).toFixed(1)} KiB` : `${count} 字节`);

function precheck() {
  const binary = demoBinary();
  if (!process.env.PARK_BACKEND_TEST_DATABASE_URL) {
    return "需要一个 PostgreSQL：把环境变量 PARK_BACKEND_TEST_DATABASE_URL 设成它的地址（演示会建一个临时库，结束时删除）。";
  }
  if (!existsSync(binary)) {
    return `没有找到演示后台（${binary}）。先在 backend/ 下执行：cargo build --features demo`;
  }
  return null;
}

async function main() {
  const problem = precheck();
  if (problem) {
    console.error(problem);
    return 2;
  }
  const port = argument("--port");
  const stay = !process.argv.includes("--exit");
  let origin;
  let demo;
  const cleanup = async () => {
    await demo?.stop();
    await origin?.close();
  };
  process.once("SIGINT", async () => {
    await cleanup();
    process.exit(0);
  });

  try {
    step(1, "准备：录一小段演示视频，启动模拟源站和演示后台");
    const media = await makeWebm();
    origin = await startOrigin({ media });
    demo = await startDemoBackend({
      fixture: demoFixture(origin.url),
      listen: `127.0.0.1:${port || 0}`,
    });
    say(`      模拟源站 ${origin.url}`);
    say(`      演示后台 ${demo.url}`);
    say(`      演示视频 ${bytes(media.length)}`);

    const call = async (method, route, body) => {
      const reply = await demo.admin(method, route, body);
      if (reply.status !== 200) {
        throw new Error(`${method} ${route} → ${reply.status} ${JSON.stringify(reply.body)}`);
      }
      return reply.body;
    };

    step(2, `对 ${DEMO_SOURCES.length} 个模拟源逐个做直连检查（自动化浏览器，电脑外形）`);
    for (const source of DEMO_SOURCES) {
      if (source.embed) {
        await call("PATCH", `/api/v1/admin/sources/${source.key}`, { embed_template: `${origin.url}${source.embed}` });
      }
      await call("POST", `/api/v1/admin/sources/${source.key}/crawl`);
      const run = await call("POST", `/api/v1/admin/sources/${source.key}/probe-runs`, { items: 3, note: "本机演示" });
      await runProbe({ page: `${demo.url}${run.page_path}`, clientClass: "desktop" });
      const { capabilities } = await call("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`);
      const of = (part) => capabilities.find((row) => row.part === part && row.client_class === "desktop");
      const cover = of("cover");
      const video = of("video");
      const note = video?.playlist_only ? "（只差播放清单）" : "";
      say(
        `      ${pad(source.name, 22)}封面 ${pad(COVERS[cover?.way] || "没测", 8)}正片 ${WAYS[video?.way] || "没有结论"}${note}`,
      );
    }
    say("      自动化浏览器的结果只算“可达”；正式准入要在真机上打开检查页，结论才是“已验证”。");

    step(3, "准入：能看的源准入，看不了的被拒绝");
    let admitted = 0;
    for (const source of DEMO_SOURCES) {
      const reply = await demo.admin("POST", `/api/v1/admin/sources/${source.key}/status`, { status: "admitted" });
      if (reply.status === 200) {
        admitted += 1;
      } else {
        const code = reply.body?.error?.code || String(reply.status);
        say(`      ${source.name} 被拒绝：${REFUSALS[code] || code}`);
      }
    }
    say(`      已准入 ${admitted} 个源`);

    step(4, "推荐流（电脑）里现在能看到的作品");
    const feed = await (await fetch(`${demo.url}/api/v1/feed?client=desktop`)).json();
    let playable = null;
    for (const item of feed.items) {
      let where = "";
      if (item.way === "direct") {
        where = `${demo.url}${item.play.url}?client=desktop`;
        // 第五步用播放元素直接放：挑一个普通文件。HLS 在电脑浏览器上要靠前端的播放器库（第二期）。
        if (DEMO_SOURCES.find((source) => source.key === item.source)?.format !== "hls") {
          playable ??= item;
        }
      } else if (item.way === "embed") {
        const detail = await (await fetch(`${demo.url}/api/v1/items/${item.id}?client=desktop`)).json();
        where = detail.embed?.url || "";
      }
      say(`      ${pad(item.title, 26)}${pad(WAYS[item.way], 18)}${where}`);
    }
    if (!playable) {
      throw new Error("推荐流里没有能直接播的作品，演示无法继续");
    }

    step(5, `在真实浏览器里经后台的跳转入口播放“${playable.title}”`);
    const entry = `${playable.play.url}?client=desktop`;
    const { chromium } = require("playwright");
    const browser = await chromium.launch({ args: ["--autoplay-policy=no-user-gesture-required"] });
    let played;
    try {
      const page = await browser.newPage();
      await page.goto(`${demo.url}/probe`);
      played = await page.evaluate(
        (source) =>
          new Promise((resolve) => {
            const video = document.createElement("video");
            video.muted = true;
            video.playsInline = true;
            video.addEventListener("timeupdate", () => {
              if (video.currentTime > 0.2) {
                resolve({ ok: true, width: video.videoWidth, height: video.videoHeight });
              }
            });
            video.addEventListener("error", () => resolve({ ok: false, code: video.error?.code }));
            setTimeout(() => resolve({ ok: false, code: "timeout" }), 20_000);
            document.body.append(video);
            video.src = source;
            video.play().catch(() => {});
          }),
        entry,
      );
    } finally {
      await browser.close();
    }
    if (!played.ok) {
      throw new Error(`播放失败（${played.code}）`);
    }
    say(`      播放成功，画面 ${played.width}×${played.height}`);

    const videoPath = new URL(DEMO_SOURCES.find((source) => source.key === playable.source).video, origin.url).pathname;
    const fromBrowsers = origin.log.filter((request) => request.browser);
    const fromBackend = origin.log.filter((request) => !request.browser);
    const videoRequests = fromBrowsers.filter((request) => request.path === videoPath);
    const leaked = origin.log.filter((request) => String(request.referer || "").startsWith(demo.url));
    const egress = await call("GET", "/api/v1/admin/egress");
    const sent = (name) => bytes(egress.classes[name].bytes);
    say("      —— 这次演示的账 ——");
    say(
      `      源站发出这段视频 ${bytes(videoRequests.reduce((total, request) => total + request.bytes, 0))}：` +
        `${videoRequests.length} 个请求，全部来自浏览器，带来路的 ${videoRequests.filter((request) => request.referer).length} 个`,
    );
    say(`      源站收到的请求里，把后台地址当来路带过去的：${leaked.length} 个`);
    say(
      `      后台全程发出 ${bytes(egress.bytes_total)}：页面 ${sent("page")}、脚本和样式 ${sent("asset")}、` +
        `接口数据 ${sent("json")}、封面小图 ${sent("thumbnail")}`,
    );
    say(`      后台发出的跳转：${egress.classes.redirect.responses} 次，正文合计 ${sent("redirect")}`);
    say(`      出口检查拦下的响应：${egress.violations_total} 个`);
    const odd = fromBackend.filter((request) => !request.path.endsWith(".m3u8"));
    say(
      `      后台自己向源站发过 ${fromBackend.length} 个请求，` +
        (odd.length ? `其中 ${odd.length} 个不是播放清单：${odd.map((request) => request.path).join("、")}` : "全部是播放清单文本（.m3u8）"),
    );
    if (leaked.length || egress.violations_total || odd.length || egress.classes.redirect.bytes) {
      throw new Error("演示发现了不该出现的流量，见上面的账");
    }

    if (!stay) {
      await cleanup();
      return 0;
    }
    const locked = DEMO_SOURCES.find((source) => source.embed);
    const manual = await call("POST", `/api/v1/admin/sources/${locked.key}/probe-runs`, { items: 3, note: "亲手试一遍" });
    say("\n想亲手试一遍，在本机浏览器里打开：");
    say(`  检查页（${locked.name}，会请你确认嵌入页能不能播）`);
    say(`    ${demo.url}${manual.page_path}`);
    say("  直接播的入口（会被 302 带到模拟源站的视频地址）");
    say(`    ${demo.url}${entry}`);
    say("\n按 Ctrl-C 结束。");
    await new Promise(() => {});
  } catch (error) {
    console.error(`\n演示中断：${error.message}`);
    await cleanup();
    return 1;
  }
  return 0;
}

process.exit(await main());
