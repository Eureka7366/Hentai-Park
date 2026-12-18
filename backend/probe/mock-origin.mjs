// 本机模拟源站。
//
// 用来在不接触任何真实站点的前提下验证探针和“不中转”：它模拟几种常见的源站规则
// （完全开放、要求来路、不给跨域许可、清单要来路但分片开放、禁止被嵌入），并记下
// 收到的每一个请求，测试据此断言“媒体字节是浏览器直接取的，后台没有经手”。
//
// 单独运行：node mock-origin.mjs [端口]

import http from "node:http";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";

/** 一张纯色 PNG。 */
export function solidPng(width = 320, height = 180, [r, g, b] = [38, 70, 160]) {
  const row = Buffer.alloc(1 + width * 3);
  for (let x = 0; x < width; x += 1) {
    row[1 + x * 3] = r;
    row[2 + x * 3] = g;
    row[3 + x * 3] = b;
  }
  const raw = Buffer.concat(Array.from({ length: height }, () => row));
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const head = Buffer.alloc(4);
    head.writeUInt32BE(data.length);
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(zlib.crc32(body) >>> 0);
    return Buffer.concat([head, body, tail]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", zlib.deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** 一段形似 MPEG-TS 的假分片：检查只看能不能取到，不解码。 */
function fakeSegment() {
  const bytes = Buffer.alloc(188 * 24);
  for (let offset = 0; offset < bytes.length; offset += 188) {
    bytes[offset] = 0x47;
  }
  return bytes;
}

const html = (title, body) =>
  `<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>${title}</title>` +
  `<body style="margin:0;background:#000;color:#fff;font-family:sans-serif">${body}</body></html>`;

/**
 * 启动模拟源站。
 * @param {{ media?: Buffer, port?: number }} options media 是一段浏览器能播放的 WebM。
 */
export async function startOrigin({ media = Buffer.alloc(0), port = 0 } = {}) {
  const log = [];
  const png = solidPng();
  const segment = fakeSegment();
  const arts = {};
  let base = "";

  const cors = { "access-control-allow-origin": "*", "timing-allow-origin": "*" };
  const hasOwnReferer = (request) => (request.headers.referer || "").startsWith(base);

  /** 路径 → 这条规则怎么回答。 */
  function answer(request, path) {
    const media206 = (headers) => ({ kind: "media", type: "video/webm", body: media, headers });
    const playlist = (text, headers) => ({
      status: 200,
      type: "application/vnd.apple.mpegurl",
      body: Buffer.from(text),
      headers,
    });
    const forbidden = { status: 403, type: "text/plain; charset=utf-8", body: Buffer.from("需要来路") };

    // 完全开放：给跨域许可，不看来路。
    if (path === "/open/video.webm") return media206(cors);
    // 防盗链：没有本站来路就拒绝。
    if (path === "/locked/video.webm") return hasOwnReferer(request) ? media206({}) : forbidden;
    if (path === "/locked/cover.png") {
      return hasOwnReferer(request) ? { status: 200, type: "image/png", body: png } : forbidden;
    }
    // 不给跨域许可：<video> 能直接播，脚本读不到。
    if (path === "/nocors/video.webm") return media206({});
    if (path.startsWith("/cover/")) return { status: 200, type: "image/png", body: png };
    // 指定尺寸和颜色的图：/art/宽x高/rrggbb.png，给界面测试当封面和漫画页。
    // 前面加 /locked 的是防盗链版本：没有本站来路就拒绝。
    const guarded = path.startsWith("/locked/art/");
    if (guarded && !hasOwnReferer(request)) return forbidden;
    const art = /^\/art\/(\d{2,3})x(\d{2,4})\/([0-9a-f]{6})\.png$/.exec(guarded ? path.slice("/locked".length) : path);
    if (art) {
      const body = (arts[art[0]] ??= solidPng(Number(art[1]), Math.min(Number(art[2]), 1600), [0, 2, 4].map((at) => parseInt(art[3].slice(at, at + 2), 16))));
      return { status: 200, type: "image/png", body, headers: cors };
    }

    // 开放的 HLS：清单和分片都给跨域许可。
    if (path === "/hls/open/master.m3u8") {
      return playlist("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\n360/index.m3u8\n", cors);
    }
    if (path === "/hls/open/360/index.m3u8") {
      return playlist(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg-000.ts\n#EXTINF:4.0,\nseg-001.ts\n#EXT-X-ENDLIST\n",
        cors,
      );
    }
    // 清单要来路、分片开放：“只差播放清单”的源。
    if (path === "/hls/guarded/index.m3u8") {
      return hasOwnReferer(request)
        ? playlist(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg-000.ts\n#EXTINF:4.0,\nseg-001.ts\n#EXT-X-ENDLIST\n",
            {},
          )
        : forbidden;
    }
    if (/^\/hls\/(open\/360|guarded)\/seg-\d+\.ts$/.test(path)) {
      return { status: 200, type: "video/mp2t", body: segment, headers: cors };
    }

    // 源站自己的嵌入播放页：页面在源站的域名下，所以它取视频时带着本站来路。
    if (path.startsWith("/embed/")) {
      return {
        status: 200,
        type: "text/html; charset=utf-8",
        body: Buffer.from(
          html("嵌入播放页", '<video src="/locked/video.webm" autoplay muted playsinline controls style="width:100%;height:100vh"></video>'),
        ),
      };
    }
    // 禁止被别的站嵌入。
    if (path.startsWith("/embed-denied/")) {
      return {
        status: 200,
        type: "text/html; charset=utf-8",
        body: Buffer.from(html("禁止嵌入", "<p>本页禁止被嵌入</p>")),
        headers: { "x-frame-options": "DENY" },
      };
    }
    if (path.startsWith("/watch/")) {
      return { status: 200, type: "text/html; charset=utf-8", body: Buffer.from(html("作品页", "<p>演示作品页</p>")) };
    }
    return { status: 404, type: "text/plain; charset=utf-8", body: Buffer.from("not found") };
  }

  const server = http.createServer((request, response) => {
    const url = new URL(request.url, "http://origin.invalid");
    const path = url.pathname;
    if (path === "/__log") {
      response.writeHead(200, { "content-type": "application/json", ...cors });
      response.end(JSON.stringify(log));
      return;
    }
    if (path === "/__reset") {
      log.length = 0;
      response.writeHead(204, cors);
      response.end();
      return;
    }
    if (request.method === "OPTIONS") {
      response.writeHead(204, { ...cors, "access-control-allow-headers": "range" });
      response.end();
      return;
    }

    const reply = answer(request, path);
    let status = reply.status ?? 200;
    let body = reply.body;
    const headers = { "content-type": reply.type, "cache-control": "no-store", ...(reply.headers || {}) };
    if (reply.kind === "media") {
      headers["accept-ranges"] = "bytes";
      const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range || "");
      if (range && body.length) {
        const start = Math.min(Number(range[1]), body.length - 1);
        const end = range[2] ? Math.min(Number(range[2]), body.length - 1) : body.length - 1;
        headers["content-range"] = `bytes ${start}-${end}/${body.length}`;
        body = body.subarray(start, end + 1);
        status = 206;
      }
    }
    headers["content-length"] = body.length;
    const sent = request.method === "HEAD" ? 0 : body.length;
    log.push({
      method: request.method,
      path,
      status,
      bytes: sent,
      referer: request.headers.referer || null,
      origin: request.headers.origin || null,
      range: request.headers.range || null,
      // 后台（固定数据源）读清单时不带浏览器标识，据此区分“谁来取的”。
      browser: /Mozilla\//.test(request.headers["user-agent"] || ""),
    });
    response.writeHead(status, headers);
    response.end(request.method === "HEAD" ? undefined : body);
  });

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", resolve);
  });
  base = `http://127.0.0.1:${server.address().port}`;
  return {
    url: base,
    log,
    close: () =>
      new Promise((resolve) => {
        server.closeAllConnections?.();
        server.close(() => resolve());
      }),
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const origin = await startOrigin({ port: Number(process.argv[2] || 9080) });
  console.log(`模拟源站：${origin.url}（没有视频样本，/open/video.webm 会是空的）`);
}
