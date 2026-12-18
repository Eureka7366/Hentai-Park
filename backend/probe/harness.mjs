// 端到端测试和本机演示共用的支撑：演示数据、启动演示后台、调用管理接口。
//
// 演示后台（park-backend-demo）的数据来自一份固定的 JSON，不装载真实插件，不访问任何真实站点。

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

/** 演示后台的管理口令。只存在于本机的演示进程里。 */
export const DEMO_ADMIN_TOKEN = "demo-admin-token-0123456789";

/** 演示后台可执行文件的位置：`PARK_BACKEND_DEMO_BIN`，否则是 `cargo build --features demo` 的产物。 */
export function demoBinary() {
  const name = process.platform === "win32" ? "park-backend-demo.exe" : "park-backend-demo";
  return process.env.PARK_BACKEND_DEMO_BIN || path.join(here, "..", "target", "debug", name);
}

/**
 * 六个模拟源，各代表一种常见的源站规则。`origin` 是模拟源站（mock-origin.mjs）的地址。
 * 每个源一个作品；`embed` 是这个源的嵌入页地址模板（没有则为空）。
 */
export const DEMO_SOURCES = [
  { key: "mock-open", name: "模拟·开放", category: "adult", id: "o1", title: "开放的演示视频", cover: "/cover/o1.png", video: "/open/video.webm", format: "webm", referer: false, embed: null },
  { key: "mock-nocors", name: "模拟·不给跨域许可", category: "adult", id: "n1", title: "不给跨域许可的演示视频", cover: "/cover/n1.png", video: "/nocors/video.webm", format: "webm", referer: false, embed: null },
  { key: "mock-locked", name: "模拟·防盗链", category: "jav", id: "l1", title: "要来路的演示视频", cover: "/cover/l1.png", video: "/locked/video.webm", format: "webm", referer: true, embed: "/embed/{id}" },
  { key: "mock-hls-open", name: "模拟·开放的清单", category: "shortvideo", id: "p1", title: "开放清单的演示视频", cover: "/cover/p1.png", video: "/hls/open/master.m3u8", format: "hls", referer: false, embed: null },
  { key: "mock-hls-guarded", name: "模拟·清单要来路", category: "anime", id: "g1", title: "清单要来路的演示视频", cover: "/cover/g1.png", video: "/hls/guarded/index.m3u8", format: "hls", referer: true, embed: null },
  { key: "mock-hidden", name: "模拟·封面都取不到", category: "recording", id: "x1", title: "封面要来路的演示视频", cover: "/locked/cover.png", video: "/locked/video.webm", format: "webm", referer: true, embed: null },
];

/** 演示后台读取的固定数据。 */
export function demoFixture(origin) {
  return {
    sources: DEMO_SOURCES.map((source) => ({
      key: source.key,
      name: source.name,
      type: "video",
      category: source.category,
      feeds: ["latest"],
      items: [{ id: source.id, title: source.title, cover: `${origin}${source.cover}` }],
      details: { [source.id]: { id: source.id, title: source.title, url: `${origin}/watch/${source.id}` } },
      videos: {
        [source.id]: [
          {
            quality: 360,
            label: "360P",
            url: `${origin}${source.video}`,
            format: source.format,
            ...(source.referer ? { headers: { Referer: `${origin}/` } } : {}),
          },
        ],
      },
    })),
  };
}

/**
 * 启动演示后台并等它就绪。
 * 数据库用 `PARK_BACKEND_TEST_DATABASE_URL` 指向的服务建一个临时库，退出时删除。
 * `web` 是前端构建目录；给了就由演示后台一并提供页面。
 * @returns {Promise<{ url: string, admin: (method: string, route: string, body?: unknown) => Promise<{ status: number, body: any }>, stop: () => Promise<void> }>}
 */
export async function startDemoBackend({ fixture, listen = "127.0.0.1:0", binary = demoBinary(), startTimeoutSeconds = 30, web = null, thumbs = false }) {
  const workdir = mkdtempSync(path.join(tmpdir(), "park-backend-demo-"));
  const fixturePath = path.join(workdir, "fixture.json");
  writeFileSync(fixturePath, JSON.stringify(fixture));
  // thumbs 为真时打开封面小图，文件放在这次运行的临时目录里。
  const extra = [...(web ? ["--web", web] : []), ...(thumbs ? ["--thumbs", path.join(workdir, "thumbs")] : [])];
  const child = spawn(binary, ["--fixture", fixturePath, "--listen", listen, ...extra], {
    env: { ...process.env, PARK_BACKEND_DATABASE_URL: "", PARK_BACKEND_ADMIN_TOKEN: DEMO_ADMIN_TOKEN },
    stdio: ["ignore", "pipe", "inherit"],
  });
  const stop = async () => {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill("SIGTERM");
      await new Promise((resolve) => child.once("exit", resolve));
    }
    rmSync(workdir, { recursive: true, force: true });
  };
  let url;
  try {
    url = await new Promise((resolve, reject) => {
      let buffer = "";
      const timer = setTimeout(
        () => reject(new Error(`演示后台没有在 ${startTimeoutSeconds} 秒内启动`)),
        startTimeoutSeconds * 1000,
      );
      child.stdout.on("data", (chunk) => {
        buffer += chunk;
        const match = /listening (http:\/\/\S+)/.exec(buffer);
        if (match) {
          clearTimeout(timer);
          resolve(match[1]);
        }
      });
      child.once("error", (error) => {
        clearTimeout(timer);
        reject(new Error(`演示后台启动失败：${error.message}`));
      });
      child.once("exit", (code) => {
        clearTimeout(timer);
        reject(new Error(`演示后台提前退出（${code}）`));
      });
    });
  } catch (error) {
    await stop();
    throw error;
  }
  const admin = async (method, route, body) => {
    const response = await fetch(`${url}${route}`, {
      method,
      headers: {
        authorization: `Bearer ${DEMO_ADMIN_TOKEN}`,
        ...(body ? { "content-type": "application/json" } : {}),
      },
      body: body ? JSON.stringify(body) : undefined,
    });
    const text = await response.text();
    return { status: response.status, body: text ? JSON.parse(text) : null };
  };
  return { url, admin, stop };
}
