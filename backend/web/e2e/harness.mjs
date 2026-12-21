// 界面端到端测试的支撑：一份内容丰富些的演示数据，启动模拟源站和演示后台，
// 并让每个模拟源走完“抓取 → 直连检查 → 准入”，和真实上线一个源的流程一样。
//
// 不装载真实插件，不访问任何真实站点。

import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { demoBinary, startDemoBackend } from "../../probe/harness.mjs";
import { makeWebm } from "../../probe/media.mjs";
import { startOrigin } from "../../probe/mock-origin.mjs";
import { runProbe } from "../../probe/run.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

/** 前端构建产物的位置。 */
export const WEB_DIST = path.join(here, "..", "dist");

/** 缺什么就说缺什么；都齐了返回 null。 */
export function missing() {
  if (!process.env.PARK_BACKEND_TEST_DATABASE_URL) return "没有设置 PARK_BACKEND_TEST_DATABASE_URL";
  if (!existsSync(demoBinary())) return `没有演示后台（${demoBinary()}），先执行 cargo build --features demo`;
  if (!existsSync(path.join(WEB_DIST, "index.html"))) return "没有前端构建产物，先执行 npm run build";
  return null;
}

const COLOURS = ["7a4b6c", "2f5d8a", "8a5a2f", "3d7a5c", "6b4fa0", "a04f5d", "4f8aa0", "7d7a3a", "505a78", "8a3f3f", "3f6f8a", "5c4a3d"];
const TAGS = ["巨乳", "人妻", "制服", "中文字幕", "素人", "剧情", "户外", "眼镜"];

function works(origin, prefix, count, size, extra = () => ({})) {
  return Array.from({ length: count }, (_, index) => {
    const id = `${prefix}${index + 1}`;
    const [width, height] = size;
    return {
      id,
      title: `${extra(index).titlePrefix ?? "演示作品"} ${prefix.toUpperCase()}-${String(index + 1).padStart(2, "0")}`,
      cover: `${origin}/art/${width}x${height}/${COLOURS[(index + prefix.length * 3) % COLOURS.length]}.png`,
      coverAspect: Number((width / height).toFixed(3)),
      duration: 95 + index * 137,
      tags: [TAGS[index % TAGS.length], TAGS[(index + 3) % TAGS.length]],
      ...extra(index).fields,
    };
  });
}

const byId = (items, build) => Object.fromEntries(items.map((item) => [item.id, build(item)]));

/**
 * 七个模拟源：直接播（横屏、竖屏）、嵌入源站播放器、只能去源站看、漫画、
 * 封面有防盗链的视频站（封面靠后台存的小图）、小说（正文由后台发）。
 */
export function webFixture(origin) {
  const open = (item) => [{ quality: 360, label: "360P", url: `${origin}/open/video.webm`, format: "webm" }];
  const locked = (item) => [
    { quality: 360, label: "360P", url: `${origin}/locked/video.webm`, format: "webm", headers: { Referer: `${origin}/` } },
  ];
  const detail = (item) => ({ id: item.id, title: item.title, url: `${origin}/watch/${item.id}`, description: `${item.title} 的简介。` });

  const tube = works(origin, "t", 14, [320, 180]);
  const short = works(origin, "s", 10, [180, 320], () => ({ titlePrefix: "竖屏短片" }));
  // 最后一条没有封面：格子里由浏览器自己取正片开头当封面。
  short[short.length - 1].cover = "";
  // 只在标题中给出同义词，验证无标签作品的兴趣学习。
  short[1].title += " Cosplay";
  short[1].tags = [];
  const jav = works(origin, "j", 6, [320, 216], () => ({ titlePrefix: "嵌入播放", fields: {duration: undefined} }));
  const anime = works(origin, "a", 5, [320, 180], () => ({ titlePrefix: "只能去源站" }));
  const comic = works(origin, "c", 6, [210, 300], () => ({ titlePrefix: "演示本子", fields: { duration: undefined } }));
  const pages = (seed) =>
    Array.from({ length: 8 }, (_, index) => ({
      url: `${origin}/art/400x${560 + index}/${COLOURS[(index + seed) % COLOURS.length]}.png`,
      width: 400,
      height: 560 + index,
    }));

  const guarded = works(origin, "g", 4, [640, 360], () => ({ titlePrefix: "封面防盗链" })).map((item) => ({
    ...item,
    cover: item.cover.replace("/art/", "/locked/art/"),
  }));
  const novel = ["长夜演示", "雨季演示", "短篇演示"].map((title, index) => ({ id: `n${index + 1}`, title, cover: "", tags: [TAGS[index]] }));
  const paragraphs = (label) => Array.from({ length: 12 }, (_, index) => `${label}的第 ${index + 1} 段。这是演示用的文字，没有实际内容。`);

  const stories = works(origin, "story", 2, [640, 400], () => ({ titlePrefix: "音乐节黑场" })).map((item) => ({
    ...item, cover: "", tags: ["音乐节", "乐队"], subtitle: "演出前的幕后故事",
  }));

  return {
    sources: [
      {
        key: "web-tube", name: "界面演示·视频站", type: "video", category: "adult",
        feeds: ["latest", "hot"], defaultFeed: "latest",
        items: tube,
        feedItems: { hot: [tube[4], tube[1], tube[9]] },
        details: {
          ...byId(tube, detail),
          t1: { ...detail(tube[0]), chapters: [{ id: "e1", title: "上集" }, { id: "e2", title: "下集" }] },
        },
        videos: {
          ...byId(tube, open),
          // 第一路返回网页，第二路同分辨率的文件可播。
          t8: [{ url: `${origin}/watch/t8`, quality: 360, format: "webm", preferred: true }, ...open(tube[7])],
        },
      },
      {
        key: "web-short", name: "界面演示·短视频", type: "video", category: "shortvideo",
        feeds: ["latest"],
        items: short,
        details: byId(short, detail),
        videos: byId(short, open),
      },
      {
        key: "web-jav", name: "界面演示·嵌入", type: "video", category: "jav",
        feeds: ["latest"],
        items: jav,
        details: byId(jav, detail),
        videos: byId(jav, locked),
      },
      {
        key: "web-anime", name: "界面演示·去源站", type: "video", category: "anime",
        feeds: ["latest"],
        items: anime,
        details: byId(anime, detail),
        videos: byId(anime, locked),
      },
      {
        key: "web-comic", name: "界面演示·漫画", type: "comic", category: "doujin",
        feeds: ["latest"],
        items: comic,
        details: {
          ...byId(comic, (item) => ({ ...detail(item), chapters: [{ id: "ch1", title: "第一话" }] })),
          c1: { ...detail(comic[0]), chapters: [{ id: "ch1", title: "第一话" }, { id: "ch2", title: "第二话" }] },
        },
        chapters: byId(comic, (item) => ({ pages: pages(Number(item.id.slice(1))) })),
      },
      {
        key: "web-guarded", name: "界面演示·封面防盗链", type: "video", category: "recording",
        feeds: ["latest"],
        imageHeaderValues: { Referer: `${origin}/` },
        items: guarded,
        details: byId(guarded, detail),
        videos: byId(guarded, open),
      },
      {
        key: "web-article", name: "测试图文源", type: "article", category: "feed",
        feeds: ["latest"],
        items: stories,
        details: byId(stories, (item) => ({
          ...detail(item),
          blocks: [
            { type: "text", text: "演出开始前的一段文字。" },
            { type: "image", url: pages(1)[0].url },
            { type: "video", id: "clip" },
            { type: "image", url: pages(1)[1].url },
          ],
        })),
        videos: byId(stories, open),
      },
      {
        key: "web-novel", name: "界面演示·小说", type: "novel", category: "novel",
        feeds: ["latest"],
        items: novel,
        details: {
          ...byId(novel, (item) => ({ ...detail(item), singleChapterId: "_" })),
          n1: { ...detail(novel[0]), chapters: [{ id: "c1", title: "第一章 起" }, { id: "c2", title: "第二章 承" }] },
        },
        textChapters: {
          "n1:c1": { title: "第一章 起", paragraphs: paragraphs("第一章") },
          "n1:c2": { title: "第二章 承", paragraphs: paragraphs("第二章") },
          n2: { title: "", paragraphs: paragraphs("雨季") },
          n3: { title: "", paragraphs: paragraphs("短篇") },
        },
      },
    ],
  };
}

const EMBEDS = { "web-jav": "/embed/{id}" };

/**
 * 启动整套：模拟源站 + 带前端页面的演示后台，每个源都检查并准入。
 * @returns {Promise<{ url: string, origin: Awaited<ReturnType<typeof startOrigin>>, admin: Function, stop: () => Promise<void> }>}
 */
export async function startStack({ listen = "127.0.0.1:0", log = () => {} } = {}) {
  const media = await makeWebm({ seconds: 3 });
  const origin = await startOrigin({ media });
  let demo;
  try {
    const fixture = webFixture(origin.url);
    demo = await startDemoBackend({ fixture, listen, web: WEB_DIST, thumbs: true });
    const call = async (method, route, body) => {
      const reply = await demo.admin(method, route, body);
      if (reply.status !== 200) throw new Error(`${method} ${route} → ${reply.status} ${JSON.stringify(reply.body)}`);
      return reply.body;
    };
    for (const source of fixture.sources) {
      if (EMBEDS[source.key]) {
        await call("PATCH", `/api/v1/admin/sources/${source.key}`, { embed_template: `${origin.url}${EMBEDS[source.key]}` });
      }
      await call("POST", `/api/v1/admin/sources/${source.key}/crawl`);
      const run = await call("POST", `/api/v1/admin/sources/${source.key}/probe-runs`, { items: 2, note: "界面测试" });
      // 没有封面的小说源没有要浏览器测的东西：正文由后台发，发起检查时后台已经确认取得到。
      const browserWork = !["novel", "article"].includes(source.type) || source.items.some((item) => item.cover);
      if (browserWork) await runProbe({ page: `${demo.url}${run.page_path}`, clientClass: "desktop" });
      await call("POST", `/api/v1/admin/probe-runs/${run.id}/evaluate`);
      await call("POST", `/api/v1/admin/sources/${source.key}/status`, { status: "admitted" });
      // 浏览器取不到封面的源，由后台存一份小图。
      if (source.imageHeaderValues) await call("POST", `/api/v1/admin/sources/${source.key}/thumbnails`, { limit: 20 });
      log(`已准入 ${source.key}`);
    }
    // 源站的访问记录从这里重新记：之后的每个请求都来自被测的页面。
    origin.log.length = 0;
  } catch (error) {
    await demo?.stop();
    await origin.close();
    throw error;
  }
  return {
    url: demo.url,
    origin,
    admin: demo.admin,
    stop: async () => {
      await demo.stop();
      await origin.close();
    },
  };
}
