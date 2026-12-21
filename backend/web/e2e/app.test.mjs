// 界面的端到端测试：真实浏览器 + 演示后台 + 本机模拟源站，全程不接触任何真实站点。
//
// 除了界面行为，这里再从浏览器一侧确认一遍“不中转”：页面向后台发的所有请求里，
// 没有一个回的是视频或音频；图片只有后台存的封面小图（很小的 JPEG）这一种，
// 其余视频和图片的字节都是浏览器直接向（模拟）源站取的。
//
// 运行前：cargo build --features demo（在 backend/ 下），npm run build（在 backend/web 下），
// 环境变量 PARK_BACKEND_TEST_DATABASE_URL 指向一个 PostgreSQL。
// 缺少条件时跳过；PARK_BACKEND_REQUIRE_E2E=1 时改为失败。

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { after, before, test } from "node:test";

import { missing, startStack } from "./harness.mjs";

// 自动化浏览器用 probe 目录里装的那一份。
const require = createRequire(new URL("../../probe/", import.meta.url));
const reason = missing();
if (reason && process.env.PARK_BACKEND_REQUIRE_E2E === "1") throw new Error(reason);
const skip = reason ? { skip: reason } : {};

let stack;
let browser;
/** 页面向后台发出的每个请求的回答。 */
const fromBackend = [];
const problems = [];

before(async () => {
  if (reason) return;
  stack = await startStack();
  browser = await require("playwright").chromium.launch();
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

const DESKTOP = { viewport: { width: 1280, height: 800 } };
const PHONE = { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true };
// 原生播放控件测试不让嵌入型视频随机占据第一条；嵌入播放另有独立测试。
const DIRECT_PLAYER = { adult: true, onboarded: true, excluded: ["jav"] };

/** 开一个全新的浏览器环境（空的本机存储）。`settings` 预先写进设置；默认跳过年龄确认和首次选择。 */
async function visit(options = DESKTOP, settings = { adult: true, onboarded: true }) {
  const context = await browser.newContext(options);
  if (settings) {
    await context.addInitScript((value) => {
      if (!localStorage.getItem("park.settings.v1")) localStorage.setItem("park.settings.v1", JSON.stringify(value));
    }, settings);
  }
  const page = await context.newPage();
  page.on("console", (message) => {
    if (message.type() === "error") problems.push(`${message.text()} ${message.location().url}`);
  });
  page.on("pageerror", (error) => problems.push(`脚本错误：${error.message}`));
  page.on("response", (response) => {
    if (response.url().startsWith(stack.url)) {
      fromBackend.push({
        path: new URL(response.url()).pathname,
        status: response.status(),
        type: response.headers()["content-type"] ?? "",
      });
    }
  });
  await page.goto(`${stack.url}/`);
  return { page, context };
}

/** 用后台的搜索接口找一条作品的编号。 */
async function idOf(page, title) {
  const id = await page.evaluate(async (query) => {
    const reply = await fetch(`/api/v1/search?q=${encodeURIComponent(query)}&client=desktop&limit=5`);
    return (await reply.json()).items.find((item) => item.title.includes(query))?.id ?? null;
  }, title);
  assert.ok(id, `目录里应该有“${title}”`);
  return id;
}

/** 用设置隔离模拟源，顶栏只展示媒体类型。 */
const visitCategory = (key) => visit(DESKTOP, {
  adult: true, onboarded: true,
  excluded: ["adult", "shortvideo", "recording", "anime", "jav", "doujin", "novel", "feed"].filter((name) => name !== key),
});

const onlyCategory = (page, key) =>
  page.waitForFunction((wanted) => {
    const tiles = [...document.querySelectorAll(".tile")];
    return tiles.length > 0 && tiles.every((tile) => tile.dataset.category === wanted);
  }, key);

const openItem = (page, id) => page.evaluate((value) => void (location.hash = `#/item/${value}`), id);
const fromBrowser = (path) => stack.origin.log.filter((entry) => entry.browser && entry.path.startsWith(path));

test("首次进入：确认年龄、挑兴趣，然后看到带类型标记的格子", skip, async () => {
  const { page, context } = await visit(DESKTOP, null);
  await page.getByRole("heading", { name: "仅限成年人" }).waitFor();
  assert.equal(await page.locator(".tile").count(), 0, "确认年龄之前不显示任何内容");
  await page.getByRole("button", { name: "我已年满 18 岁" }).click();
  await page.getByRole("heading", { name: "挑几个感兴趣的" }).waitFor();
  await page.getByRole("button", { name: "人妻", exact: true }).click();
  await page.getByRole("button", { name: "选好了（1）" }).click();
  await page.locator(".tile").first().waitFor();
  const kinds = await page.locator(".tile .badge-kind .kind-icon").evaluateAll(icons => icons.map(icon => icon.getAttribute("aria-label")));
  assert.ok(kinds.length >= 10);
  assert.ok(kinds.every(kind => ["视频", "图片", "音频", "小说", "吃瓜"].includes(kind)));
  assert.ok(kinds.includes("视频") && kinds.includes("图片"));
  // 刷新后不再问。
  await page.reload();
  await page.locator(".tile").first().waitFor();
  await context.close();
});

test("选了分类就只推荐这个分类", skip, async () => {
  const { page, context } = await visit();
  await page.locator(".tile").first().waitFor();
  const tabs = page.getByRole("navigation", { name: "分类" });
  assert.deepEqual(await tabs.locator("button").allTextContents(), ["综合", "视频", "图片", "音频", "小说", "吃瓜"]);
  assert.equal(await tabs.locator("button svg").count(), 6);
  await tabs.getByRole("button", { name: "视频" }).click();
  await page.waitForFunction(() => {
    const tiles = [...document.querySelectorAll(".tile")];
    return tiles.length > 0 && tiles.every((tile) => tile.dataset.kind === "video") &&
      new Set(tiles.map(tile => tile.dataset.category)).size > 1;
  });
  await tabs.getByRole("button", { name: "吃瓜" }).click();
  await onlyCategory(page, "feed");
  await page.locator('.tile[data-kind="article"] .kind-icon[aria-label="吃瓜"]').first().waitFor();
  // 首页已曝光的作品会在未读内容耗尽后由下一次请求补齐。
  await page.locator('.tile[data-kind="article"]').nth(1).waitFor();
  assert.equal(await page.locator('.tile[data-kind="article"]').count(), 2);
  const query = `/api/v1/search?q=${encodeURIComponent("乐队")}&limit=1`;
  const get = async (path) => (await page.request.get(stack.url + path)).json();
  const first = await get(query + "&category=feed");
  assert.equal(first.next_offset, 1);
  const second = await get(query + "&category=feed&offset=1");
  assert.notEqual(first.items[0].id, second.items[0].id);
  assert.equal(second.next_offset, null);
  assert.equal((await get(query)).items[0].source, "web-article");
  await context.close();
});

test("首页分类随返回恢复位置，点首页则回到综合", skip, async () => {
  const { page, context } = await visit(PHONE, { adult: true, onboarded: true, watchableOnly: true });
  const tabs = page.getByRole("navigation", { name: "分类" });
  const main = page.getByRole("navigation", { name: "主导航" });
  const view = page.locator(".view:not(.is-hidden)");
  const historyLength = await page.evaluate(() => history.length);
  await tabs.getByRole("button", { name: "视频" }).click();
  await page.waitForURL("**/#/?category=video");
  assert.equal(await page.evaluate(() => history.length), historyLength);
  const link = view.locator('.tile[data-kind="video"] .tile-link[href*="category=video"]').nth(6);
  await link.evaluate(node => node.scrollIntoView({ block: "center" }));
  const href = await link.getAttribute("href");
  const top = await view.evaluate(node => node.scrollTop);
  assert.ok(top > 0);
  assert.match(href, /category=video/);
  const checkVideoList = async () => {
    await tabs.getByRole("button", { name: "视频", pressed: true }).waitFor();
    assert.equal(await link.getAttribute("href"), href);
    assert.equal(await view.evaluate(node => node.scrollTop), top);
  };
  await link.click();
  await page.getByRole("button", { name: "返回", exact: true }).click();
  await checkVideoList();
  await main.getByRole("link", { name: "搜索" }).click();
  await page.getByRole("searchbox").waitFor();
  await page.goBack();
  await checkVideoList();
  await main.getByRole("link", { name: "搜索" }).click();
  await page.getByRole("searchbox").waitFor();
  const mixed = page.waitForRequest(req => req.url().endsWith("/api/v1/recommend") && req.postDataJSON().category === null);
  await main.getByRole("link", { name: "首页", exact: true }).click();
  await mixed;
  await tabs.getByRole("button", { name: "综合", pressed: true }).waitFor();
  await view.locator('.tile:not([data-kind="video"])').first().waitFor();
  await context.close();
});

test("沉浸模式点首页取消筛选，慢速分类请求不会混入综合", skip, async () => {
  const { page, context } = await visit(DESKTOP, { adult: true, onboarded: true, mode: "swipe" });
  const tabs = page.getByRole("navigation", { name: "分类" });
  await page.locator(".slide").first().waitFor();
  const pending = Promise.withResolvers();
  await page.route("**/api/v1/recommend", async route => {
    if (route.request().postDataJSON().category === "novel") pending.resolve(route);
    else await route.continue();
  });
  await tabs.getByRole("button", { name: "小说" }).click();
  const held = await pending.promise;
  const mixed = page.waitForRequest(req => req.url().endsWith("/api/v1/recommend") && req.postDataJSON().category === null);
  await page.getByRole("link", { name: "首页", exact: true }).click();
  assert.equal((await mixed).postDataJSON().mode, "swipe");
  await tabs.getByRole("button", { name: "综合", pressed: true }).waitFor();
  await page.locator(".slide").first().waitFor();
  const titles = () => page.locator(".slide").evaluateAll(nodes => nodes.map(node => node.getAttribute("aria-label")));
  const before = await titles();
  await held.continue();
  await held.request().response();
  assert.deepEqual(await titles(), before);
  await context.close();
});

test("吃瓜图文可搜索、放大切图，收藏和历史可回读", skip, async () => {
  const { page, context } = await visit();
  await page.getByRole("link", { name: "搜索" }).click();
  await page.getByRole("searchbox").waitFor();
  const view = page.locator(".view:not(.is-hidden)");
  await view.getByRole("button", { name: "吃瓜" }).click();
  await view.getByRole("link", { name: "音乐节", exact: true }).click();
  const title = await view.locator(".tile-title").first().textContent();
  const story = view.getByRole("link", { name: title, exact: true });
  await story.click();
  await page.locator(".article-reader > p").waitFor();
  await page.getByRole("button", { name: "放大插图 1" }).click();
  await page.getByRole("button", { name: "下一张" }).click();
  await page.locator(".lightbox-count").filter({ hasText: "2 / 2" }).waitFor();
  await page.keyboard.press("Escape");
  await page.locator(".lightbox").waitFor({ state: "detached" });
  await page.locator(".detail").getByRole("button", { name: "收藏", exact: true }).click();
  await page.locator(".detail").getByRole("button", { name: "返回", exact: true }).click();
  await story.waitFor();
  await page.getByRole("link", { name: "收藏" }).click();
  await page.waitForURL("**/#/library");
  await page.reload();
  await story.waitFor();
  await view.getByRole("button", { name: "历史", exact: true }).click();
  await story.click();
  await page.locator(".article-reader h1").waitFor();
  await page.locator(".article-footer").getByRole("link", { name: "乐队", exact: true }).click();
  await page.waitForURL("**/search?*category=feed");
  await page.reload();
  await story.waitFor();
  assert.equal(await view.getByRole("button", { name: "吃瓜" }).getAttribute("aria-pressed"), "true");
  await context.close();
});

test("图文插图解码失败时显示位置，不留下空白的放大按钮", skip, async () => {
  const { page, context } = await visit(PHONE);
  await page.route("**/art/400x560/*.png", route =>
    route.fulfill({ status: 200, contentType: "image/png", body: "invalid-image" }));
  await page.getByRole("button", { name: "吃瓜" }).click();
  await onlyCategory(page, "feed");
  await page.locator(".tile-link").first().click();
  await page.getByText("第 1 张图片加载失败", { exact: true }).waitFor();
  assert.equal(await page.getByRole("button", { name: "放大插图 1" }).count(), 0);
  await page.getByRole("button", { name: "放大插图 2" }).waitFor();
  await context.close();
});

test("手机吃瓜沉浸模式支持阅读全文与混排视频", skip, async () => {
  const { page, context } = await visit(PHONE);
  await page.getByRole("button", { name: "吃瓜" }).click();
  await onlyCategory(page, "feed");
  await page.getByRole("button", { name: "沉浸" }).click();
  const first = page.locator('.slide[data-kind="article"]').first();
  await first.locator(".article-teaser").waitFor();
  assert.equal(await page.locator(".slide video, .slide-progress").count(), 0);
  await first.getByRole("link", { name: "阅读全文" }).click();
  const start = page.getByRole("button", { name: "播放视频", exact: true });
  const clip = page.locator(".article-clip video");
  await start.click();
  await page.waitForFunction(() => document.querySelector(".article-clip video")?.currentTime > 0.1);
  assert.equal(await page.locator(".article-waiting").count(), 0);
  assert.equal(await clip.evaluate((element) => element.controls), true);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await context.close();
});

test("能直接播的：浏览器跟着跳转直接向源站取，后台不经手", skip, async () => {
  const { page, context } = await visit();
  const id = await idOf(page, "T-03");
  stack.origin.log.length = 0;
  await openItem(page, id);
  const video = page.locator(".detail video.stage-video");
  await video.waitFor();
  await page.waitForFunction(() => (document.querySelector(".detail video")?.currentTime ?? 0) > 0.3);
  assert.match(await video.evaluate((element) => element.currentSrc), /\/media\/play\/\d+/, "播放元素指向后台的跳转入口");
  await checkBoost(page, video, video);
  const fetched = fromBrowser("/open/video.webm");
  assert.ok(fetched.some((entry) => entry.bytes > 0), "视频字节是浏览器直接向源站取的");
  assert.ok(fetched.every((entry) => entry.referer === null), "取视频时不带来路");
  const entry = fromBackend.filter((reply) => reply.path.startsWith("/media/play/"));
  assert.ok(entry.length > 0 && entry.every((reply) => reply.status === 302), "后台对播放入口只回跳转");
  // 标题、标签、分集都在。
  await page.getByRole("heading", { level: 1, name: /T-03/ }).waitFor();
  assert.ok((await page.locator(".detail .chip.is-tag").count()) >= 1);
  // 返回后回到列表。
  await page.getByRole("button", { name: "返回" }).click();
  await page.locator(".detail").waitFor({ state: "detached" });
  await context.close();
});

test("分集：换一集会重新取这一集的地址", skip, async () => {
  const { page, context } = await visit();
  await openItem(page, await idOf(page, "T-01"));
  const episodes = page.getByRole("navigation", { name: "分集" });
  await episodes.getByRole("button", { name: "下集" }).click();
  await page.waitForFunction(() => document.querySelector("[aria-label='分集'] [aria-pressed='true']")?.textContent === "下集");
  await page.waitForFunction(() => (document.querySelector(".detail video")?.currentTime ?? 0) > 0.2);
  await context.close();
});

test("同分辨率的备用线路也会逐条尝试", skip, async () => {
  const { page, context } = await visit();
  const id = await idOf(page, "T-08");
  await openItem(page, id);
  await page.waitForFunction(() => document.querySelector(".detail video")?.currentTime > 0.2);
  const url = new URL(await page.locator(".detail video").evaluate(v => v.currentSrc));
  assert.equal(url.pathname, "/media/play/" + id);
  assert.equal(url.searchParams.get("line"), "1");
  await context.close();
});

test("刷流切换时只保留当前源站播放器", skip, async () => {
  const { page, context } = await visitCategory("jav");
  await page.getByRole("button", { name: "沉浸" }).click();
  const player = page.locator(".slide iframe.stage-frame");
  await player.waitFor();
  const original = await player.getAttribute("src");
  await page.locator(".slide.is-embedded:has(iframe)").getByRole("button", { name: "下一条" }).click();
  await page.waitForFunction(src => {
    const frames = document.querySelectorAll(".slide iframe");
    return frames.length === 1 && frames[0].src !== src;
  }, original);
  assert.equal(await page.locator(".slide .slide-surface,.slide .slide-progress").count(), 0);
  await context.close();
});

test("不能直接播的：嵌入源站自己的播放器", skip, async () => {
  const { page, context } = await visit();
  await openItem(page, await idOf(page, "J-02"));
  const frame = page.locator(".detail iframe.stage-frame");
  await frame.waitFor();
  const source = await frame.getAttribute("src");
  assert.ok(source.startsWith(`${stack.origin.url}/embed/`), "嵌的是源站的页面");
  const sandbox = await frame.getAttribute("sandbox");
  assert.ok(!sandbox.includes("allow-top-navigation") && !sandbox.includes("allow-popups"), "嵌入页不能把本页带走，也不能弹窗");
  assert.equal(await page.locator(".detail video").count(), 0, "这种情况下我们自己不放视频");
  await context.close();
});

test("标记去源站的格子直接跳转", skip, async () => {
  const { page, context } = await visit();
  await page.getByRole("button", { name: "视频", exact: true }).click();
  const original = page.url();
  await context.route(stack.origin.url + "/watch/**", (route) => route.fulfill({ body: "Demo" }));
  const popup = page.waitForEvent("popup");
  await page.locator(".tile-link:has(.badge-way)").first().click();
  const tab = await popup;
  await tab.waitForURL(stack.origin.url + "/watch/**");
  assert.ok(await tab.evaluate(() => !window.opener && !document.referrer));
  assert.equal(page.url(), original);
  assert.ok(await page.locator(".tile").first().isVisible());
  await context.close();
});

test("嵌入也不行的：只给去源站的链接", skip, async () => {
  const { page, context } = await visit();
  await openItem(page, await idOf(page, "A-02"));
  const link = page.locator(".stage").getByRole("link", { name: "去源站看" });
  await link.waitFor();
  assert.ok((await link.getAttribute("href")).startsWith(`${stack.origin.url}/watch/`));
  assert.equal(await link.getAttribute("target"), "_blank");
  assert.equal(await link.getAttribute("rel"), "noopener noreferrer");
  assert.equal(await page.locator(".detail video, .detail iframe").count(), 0);
  await context.close();
});

test("漫画：图片由浏览器直接向源站取，不带来路", skip, async () => {
  const { page, context } = await visit();
  const id = await idOf(page, "C-01");
  stack.origin.log.length = 0;
  await openItem(page, id);
  await page.locator(".reader img.reader-page").first().waitFor();
  assert.equal(await page.locator(".reader img.reader-page").count(), 8);
  await page.waitForFunction(() => document.querySelector(".reader img")?.naturalWidth > 0);
  const sources = await page.locator(".reader img").evaluateAll((images) => images.map((image) => image.src));
  assert.ok(sources.every((source) => source.startsWith(`${stack.origin.url}/art/`)), "图片地址都是源站的");
  const fetched = fromBrowser("/art/400x");
  assert.ok(fetched.length >= 1 && fetched.every((entry) => entry.referer === null), "取图时不带来路");
  await page.getByRole("navigation", { name: "分集" }).getByRole("button", { name: "第二话" }).click();
  await page.locator(".reader img.reader-page").first().waitFor();
  await context.close();
});

test("缩略图打开大图，左右切换后回到原位置", skip, async () => {
  const { page, context } = await visit(PHONE);
  await page.getByRole("button", { name: "图片", exact: true }).click();
  await page.locator('.tile[data-kind="comic"] .tile-link').first().click();
  const thumbs = page.locator(".reader-thumb");
  await thumbs.first().waitFor();
  assert.equal(await thumbs.count(), 8);
  // 在同一帧读取位置，详情入场动画期间也能验证网格对齐。
  const positions = await thumbs.evaluateAll(nodes => nodes.map(node => node.getBoundingClientRect().y));
  assert.equal(positions[0], positions[1]);
  assert.ok(positions[3] > positions[0]);
  await thumbs.nth(2).tap();
  const box = page.locator("dialog.lightbox");
  await box.getByRole("button", { name: "下一张" }).tap();
  await box.getByText("4 / 8").waitFor();
  await box.getByRole("button", { name: "上一张" }).tap();
  await box.getByText("3 / 8").waitFor();
  await box.locator("img").tap();
  await box.waitFor({ state: "detached" });
  await thumbs.nth(2).tap();
  await box.waitFor({ state: "visible" });
  await page.keyboard.press("ArrowLeft");
  await box.getByText("2 / 8").waitFor();
  await page.keyboard.press("Escape");
  await box.waitFor({ state: "detached" });
  assert.ok(await thumbs.nth(2).isVisible());
  await context.close();
});

test("桌面刷流占满内容区，小说可以预览并打开", skip, async () => {
  const { page, context } = await visit(DESKTOP, DIRECT_PLAYER);
  await page.getByRole("button", { name: "视频", exact: true }).click();
  await page.getByRole("button", { name: "沉浸" }).click();
  const video = page.locator(".slide-video");
  await video.waitFor();
  assert.equal((await video.boundingBox()).width, (await page.locator(".swipe").boundingBox()).width);
  await page.getByRole("button", { name: "小说", exact: true }).click();
  await page.locator(".slide-excerpt p:not(:empty)").first().waitFor();
  await page.locator(".slide-excerpt").first().click();
  await page.locator(".text-reader").waitFor();
  await context.close();
});

test("小说：没有封面就显示文字封面，正文由后台给，能翻章", skip, async () => {
  const { page, context } = await visit();
  await page.getByRole("navigation", { name: "分类" }).getByRole("button", { name: "小说" }).click();
  await onlyCategory(page, "novel");
  // 首页上露过面的也要在分类里出现：新的给完了，会接着给看过的。
  await page.waitForFunction(() => document.querySelectorAll(".tile").length === 3);
  assert.equal(await page.locator(".tile-cover-text").count(), 3);
  assert.equal(await page.locator(".tile img").count(), 0, "没有封面的小说不去取任何图");
  const id = await idOf(page, "长夜演示");
  stack.origin.log.length = 0;
  await openItem(page, id);
  await page.locator(".text-reader p").first().waitFor();
  assert.equal(await page.locator(".text-reader-title").innerText(), "第一章 起");
  assert.equal(await page.locator(".text-reader p").count(), 12);
  assert.match(await page.locator(".text-reader p").first().innerText(), /第一章的第 1 段/);
  await page.getByRole("button", { name: "下一章" }).click();
  await page.locator(".text-reader-title", { hasText: "第二章 承" }).waitFor();
  assert.ok(await page.getByRole("button", { name: "下一章" }).isDisabled());
  assert.deepEqual(fromBrowser("/"), [], "读小说时浏览器不碰源站");
  assert.equal(await page.locator(".detail video, .detail iframe, .detail img").count(), 0);
  await context.close();
});

test("封面有防盗链的源：格子里用的是后台存的小图，浏览器不去碰源站的封面", skip, async () => {
  const { page, context } = await visitCategory("recording");
  stack.origin.log.length = 0;
  await onlyCategory(page, "recording");
  await page.waitForFunction(() => document.querySelectorAll(".tile img").length === 4);
  await page.waitForFunction(() => [...document.querySelectorAll(".tile img")].every((image) => image.naturalWidth > 0));
  const covers = await page.locator(".tile img").evaluateAll((images) => images.map((image) => [new URL(image.src).pathname, image.naturalWidth]));
  assert.equal(covers.length, 4);
  assert.ok(covers.every(([path, width]) => /^\/thumb\/\d+$/.test(path) && width === 360), JSON.stringify(covers));
  assert.deepEqual(fromBrowser("/locked/art/"), []);
  // 正片照常由浏览器直连源站。
  await page.locator(".tile-link").first().click();
  await page.waitForFunction(() => document.querySelector(".detail video")?.currentTime > 0);
  assert.ok(fromBrowser("/open/video.webm").length >= 1);
  await context.close();
});

test("没有封面的视频：浏览器自己取正片开头当封面，后台只给跳转", skip, async () => {
  const { page, context } = await visitCategory("shortvideo");
  const plays = [];
  page.on("response", (response) => {
    if (new URL(response.url()).pathname.startsWith("/media/play/")) plays.push(response.status());
  });
  await onlyCategory(page, "shortvideo");
  const bare = page.locator(".tile", { hasText: "竖屏短片 S-10" });
  await bare.scrollIntoViewIfNeeded();
  await bare.locator('.tile-frame[data-stage="still"]').waitFor();
  // 留下的是一张画面，播放元素已经撤掉、连接已经断开。
  assert.equal(await bare.locator("video").count(), 0);
  assert.ok(await bare.locator("canvas.is-on").evaluate((canvas) => canvas.width > 0 && canvas.height > 0));
  assert.ok(plays.length > 0 && plays.every((status) => status === 302), `后台只回跳转：${plays}`);
  // 其余有封面的格子不受影响。
  assert.equal(await page.locator(".tile-frame").count(), 1);
  await context.close();
});

test("搜索：按标签找，点标签也能搜", skip, async () => {
  const { page, context } = await visit();
  await page.getByRole("link", { name: "搜索" }).click();
  await page.getByRole("searchbox", { name: "搜索" }).waitFor();
  const tabs = page.locator(".view:not(.is-hidden)").getByRole("navigation", { name: "分类" });
  await tabs.getByRole("button", { name: "图片", exact: true }).click();
  await page.locator(".view:not(.is-hidden)").getByRole("link", { name: "眼镜" }).waitFor();
  await tabs.getByRole("button", { name: "综合", exact: true }).click();
  await page.getByRole("searchbox", { name: "搜索" }).fill("眼镜");
  await page.keyboard.press("Enter");
  await page.locator(".view:not(.is-hidden) .tile").first().waitFor();
  const tags = await page.locator(".view:not(.is-hidden) .tile-tag").allTextContents();
  assert.ok(tags.length > 0 && tags.every((text) => text.includes("眼镜")));
  for (const [tab, kind] of [["图片", "图片"], ["视频", "视频"]]) {
    await page.getByRole("navigation", { name: "分类" }).getByRole("button", { name: tab, exact: true }).click();
    await page.waitForFunction((name) => {
      const badges = [...document.querySelectorAll(".view:not(.is-hidden) .tile .badge-kind")];
      return badges.length && badges.every((badge) => badge.querySelector(".kind-icon")?.getAttribute("aria-label") === name);
    }, kind);
  }
  await page.getByRole("button", { name: "清空" }).click();
  await page.locator(".view:not(.is-hidden)").getByRole("link", { name: "制服" }).click();
  await page.waitForFunction(() => location.hash.includes(encodeURIComponent("制服")));
  await page.locator(".view:not(.is-hidden) .tile").first().waitFor();
  await page.getByRole("searchbox", { name: "搜索" }).fill("绝对搜不到的词");
  await page.keyboard.press("Enter");
  await page.getByText("没有找到“绝对搜不到的词”").waitFor();
  await context.close();
});

test("收藏和历史只存在本机，刷新后还在", skip, async () => {
  const { page, context } = await visit();
  await page.locator(".tile").first().waitFor();
  const title = await page.locator(".tile .tile-title").first().textContent();
  await page.locator(".tile .tile-menu").first().click();
  await page.getByRole("menuitem", { name: "收藏" }).click();
  await page.locator(".tile .badge-fav").first().waitFor();
  await openItem(page, await idOf(page, "T-07"));
  await page.locator(".detail video").waitFor();
  await page.getByRole("button", { name: "返回" }).click();
  await page.locator(".detail").waitFor({ state: "detached" });
  await page.reload();
  await page.getByRole("link", { name: "收藏" }).click();
  const library = page.locator(".view:not(.is-hidden)");
  await library.getByRole("group", { name: "收藏和历史" }).waitFor();
  await library.locator(".tile").first().waitFor();
  assert.deepEqual(await library.locator(".tile-title").allTextContents(), [title]);
  await library.getByRole("button", { name: "历史" }).click();
  await library.getByText(/T-07/).waitFor();
  await library.getByRole("button", { name: "清空历史" }).click();
  await library.getByText("还没有看过的内容").waitFor();
  await context.close();
});

test("不感兴趣：这条从列表里拿掉，之后也不再给", skip, async () => {
  const { page, context } = await visit();
  await page.locator(".tile").first().waitFor();
  const title = await page.locator(".tile .tile-title").first().textContent();
  await page.locator(".tile .tile-menu").first().click();
  await page.getByRole("menuitem", { name: "不感兴趣" }).click();
  await page.waitForFunction((gone) => ![...document.querySelectorAll(".tile-title")].some((node) => node.textContent === gone), title);
  await page.getByRole("button", { name: "换一批" }).click();
  await page.locator(".tile").first().waitFor();
  await page.waitForTimeout(500);
  const again = await page.locator(".tile .tile-title").allTextContents();
  assert.ok(again.length > 0 && !again.includes(title));
  await context.close();
});

async function checkBoost(page, surface, video) {
  const box = await surface.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.locator(".speed-hint").waitFor({ timeout: 3000 });
  assert.equal(await video.evaluate((v) => v.playbackRate), 2);
  await page.mouse.up();
  assert.deepEqual(await video.evaluate((v) => [v.playbackRate, v.paused]), [1, false]);
}

test("另一个浏览器从卡片直接得到已保存的张数", skip, async () => {
  for (const first of [true, false]) {
    const { page, context } = await visit(PHONE);
    const lookups = [];
    page.on("request", request => {
      if (request.url().includes("/pages?")) lookups.push(request.url());
    });
    await page.getByRole("button", { name: "图片", exact: true }).click();
    await page.waitForFunction(() => document.querySelectorAll(".tile .badge-kind .badge-sep").length === 6 &&
      [...document.querySelectorAll(".tile .badge-kind .badge-sep")].every(el => el.textContent === "8P"));
    if (!first) assert.equal(lookups.length, 0);
    await context.close();
  }
});

test("图集显示页数，沉浸模式自动翻页，可以跳转和暂停", skip, async () => {
  const { page, context } = await visit(PHONE);
  await page.getByRole("button", { name: "图片", exact: true }).click();
  await page.locator(".badge-sep", { hasText: "8P" }).first().waitFor();
  await page.getByRole("button", { name: "沉浸" }).click();
  await page.getByText("1/8", { exact: true }).waitFor();
  await page.getByText("2/8", { exact: true }).waitFor({ timeout: 6000 });
  await page.getByRole("button", { name: "第 5 张" }).click();
  await page.getByText("5/8", { exact: true }).waitFor();
  await page.locator(".slide:has(.album-progress) .slide-surface").tap();
  const slide = page.locator(".slide:has(.album-progress)");
  await slide.getByRole("button", { name: "继续自动翻页" }).waitFor();
  assert.equal(await slide.locator(".slide-play").count(), 0);
  await slide.getByRole("button", { name: "下一张" }).tap();
  await slide.getByText("6/8", { exact: true }).waitFor();
  await slide.getByRole("button", { name: "上一张" }).tap();
  await slide.getByText("5/8", { exact: true }).waitFor();
  await slide.getByRole("button", { name: "继续自动翻页" }).tap();
  await page.mouse.move(180, 320);
  await page.mouse.down();
  await slide.locator(".speed-hint").waitFor({ timeout: 1200 });
  await slide.getByText("6/8", { exact: true }).waitFor({ timeout: 1900 });
  await page.mouse.up();
  await slide.locator(".speed-hint").waitFor({ state: "detached" });
  assert.equal(await slide.locator(".image-arrow").count(), 0);
  await context.close();
});

test("浏览器拦截有声播放后自动静音重试", skip, async () => {
  const { page, context } = await visit(DESKTOP, { ...DIRECT_PLAYER, muted: false });
  await page.evaluate(() => {
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () {
      if (!this.muted) {
        this.dataset.blocked = "true";
        return Promise.reject(new DOMException("Muted only", "NotAllowedError"));
      }
      return play.call(this);
    };
  });
  await page.getByRole("button", { name: "视频", exact: true }).click();
  await page.getByRole("button", { name: "沉浸" }).click();
  await page.waitForFunction(() => {
    const video = document.querySelector(".slide video[data-blocked]");
    return video?.muted && video.currentTime > 0.15;
  });
  await context.close();
});

test("沉浸模式：一次只放一条，上下切换", skip, async () => {
  const { page, context } = await visit(PHONE, DIRECT_PLAYER);
  await page.locator(".tile").first().waitFor();
  await page.getByRole("navigation", { name: "分类" }).getByRole("button", { name: "视频", exact: true }).click();
  await page.getByRole("button", { name: "沉浸" }).click();
  await page.locator(".slide video").waitFor();
  await page.waitForFunction(() => (document.querySelector(".slide video")?.currentTime ?? 0) > 0.2);
  assert.equal(await page.locator(".slide video").evaluate((video) => video.muted), true, "默认静音，才能自动播放");
  await checkBoost(page, page.locator(".slide:has(video) .slide-surface"), page.locator(".slide video"));
  const slider = page.locator(".slide-progress");
  const bounds = await slider.boundingBox();
  await page.mouse.move(bounds.x + 10, bounds.y + 18);
  await page.mouse.down();
  await page.mouse.move(bounds.x + bounds.width * 0.7, bounds.y + 18, { steps: 6 });
  await page.mouse.up();
  assert.ok(await slider.evaluate((input) => input.valueAsNumber > 0.6));
  assert.ok(await page.locator(".slide video").evaluate((v) => v.currentTime / v.duration > 0.6));
  const first = await page.locator(".slide:has(video) h2").textContent();
  await page.locator(".swipe").evaluate((element) => element.scrollBy(0, element.clientHeight));
  await page.waitForFunction((before) => {
    const now = document.querySelector(".slide:has(video) h2")?.textContent;
    return now && now !== before;
  }, first);
  assert.equal(await page.locator(".slide video").count(), 1, "只有当前这条有播放元素");
  // 视频分页只包含可直接播放的内容。
  assert.equal(await page.locator(".slide .badge-way").count(), 0);
  await context.close();
});

test("悬停预览：鼠标停在能直接播的视频上才播，移开就停", skip, async () => {
  const { page, context } = await visitCategory("adult");
  await onlyCategory(page, "adult");
  assert.equal(await page.locator(".tile video.tile-preview").count(), 0, "不悬停时格子里没有预览");
  await page.locator(".tile .tile-cover").first().hover();
  await page.locator(".tile video.tile-preview.is-playing").waitFor();
  assert.equal(await page.locator(".tile video.tile-preview").evaluate((video) => video.muted), true);
  await page.mouse.move(2, 400);
  await page.locator(".tile video.tile-preview").waitFor({ state: "detached" });
  await context.close();
});

test("手机上没有悬停预览", skip, async () => {
  const { page, context } = await visit(PHONE);
  await page.locator(".tile").first().waitFor();
  await page.locator(".tile .tile-cover").first().dispatchEvent("mouseenter");
  await page.waitForTimeout(900);
  assert.equal(await page.locator(".tile video.tile-preview").count(), 0);
  // 底部导航在，页面不横向溢出。
  assert.ok(await page.getByRole("navigation", { name: "主导航" }).isVisible());
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth));
  await context.close();
});

test("设置：只看能在这里看的、排除分类、推荐强度、主题", skip, async () => {
  const { page, context } = await visit();
  await page.locator(".tile").first().waitFor();
  await page.getByRole("link", { name: "设置" }).click();
  const settings = page.locator(".view:not(.is-hidden)");
  await settings.getByRole("switch", { name: /只看能在这里看的/ }).check();
  await settings.getByRole("group", { name: "推荐强度" }).getByRole("button", { name: "大胆" }).click();
  await settings.getByRole("button", { name: "同人" }).click();
  await settings.getByRole("group", { name: "主题" }).getByRole("button", { name: "深色" }).click();
  await page.waitForFunction(() => document.documentElement.dataset.theme === "dark");
  const request = page.waitForRequest((candidate) => candidate.url().endsWith("/api/v1/recommend"));
  await page.getByRole("link", { name: "首页", exact: true }).click();
  const body = (await request).postDataJSON();
  assert.equal(body.watchable, true);
  assert.equal(body.profile.strength, "bold");
  assert.deepEqual(body.exclude_categories, ["doujin"]);
  await page.locator(".tile").first().waitFor();
  await page.waitForTimeout(300);
  assert.equal(await page.locator(".view:not(.is-hidden) .badge-way").count(), 0, "不再有“去源站看”的格子");
  const categories = await page.locator(".view:not(.is-hidden) .tile").evaluateAll(tiles => tiles.map(tile => tile.dataset.category));
  assert.ok(categories.length > 0 && !categories.includes("doujin"));
  await context.close();
});

test("画像只在本机：看过的会改变随请求带上的画像，无痕时不记", skip, async () => {
  const { page, context } = await visit();
  await page.locator(".tile").first().waitFor();
  await openItem(page, await idOf(page, "S-02"));
  await page.locator(".detail video").waitFor();
  await page.getByRole("button", { name: "返回" }).click();
  const request = page.waitForRequest((candidate) => candidate.url().endsWith("/api/v1/recommend"));
  await page.getByRole("button", { name: "换一批" }).click();
  const profile = (await request).postDataJSON().profile;
  assert.ok(profile.categories.shortvideo.a >= 1, "打开过的分类记了一次喜欢");
  assert.equal(profile.tags["角色扮演"], 0.5, "标题同义词归入统一兴趣");
  // 无痕：再打开别的，画像不变，也不上报。
  await page.getByRole("link", { name: "设置" }).click();
  await page.locator(".view:not(.is-hidden)").getByRole("switch", { name: /无痕浏览/ }).check();
  const events = [];
  page.on("request", (candidate) => {
    if (candidate.url().endsWith("/api/v1/events")) events.push(candidate.url());
  });
  await openItem(page, await idOf(page, "T-11"));
  await page.locator(".detail video").waitFor();
  await page.waitForTimeout(300);
  const stored = await page.evaluate(() => JSON.stringify(Object.entries(localStorage).filter(([key]) => key.includes("profile"))));
  assert.ok(!stored.includes('"adult":{"a":1') && events.length === 0, "无痕时不记也不上报");
  assert.deepEqual(await page.evaluate(() => JSON.parse(localStorage.getItem("park.history.v1") ?? "[]").length), 1);
  await context.close();
});

test("页面发给后台的请求里，没有视频和音频；图片只有封面小图", skip, () => {
  assert.ok(fromBackend.length > 50, "前面的测试应该已经产生了足够多的请求");
  const media = fromBackend.filter((reply) => /^(video|audio)\//.test(reply.type) || /mpegurl|octet-stream/.test(reply.type));
  assert.deepEqual(media, []);
  // 后台发的图片只有两种：页面自己的图标，和 /thumb/ 下重新压过的小 JPEG。
  const images = fromBackend.filter((reply) => /^image\//.test(reply.type) && reply.type !== "image/svg+xml");
  assert.ok(images.length >= 4, "前面的测试应该取过封面小图");
  assert.deepEqual(images.filter((reply) => !(reply.type === "image/jpeg" && /^\/thumb\/\d+$/.test(reply.path))), []);
  const allowed = /^(text\/html|text\/css|text\/javascript|application\/json|application\/manifest\+json|image\/svg\+xml|image\/jpeg)/;
  const odd = fromBackend.filter((reply) => reply.status === 200 && !allowed.test(reply.type));
  assert.deepEqual(odd, []);
});

test("全程没有脚本错误，也没有触犯页面的安全策略", skip, () => {
  assert.deepEqual(problems, []);
});
