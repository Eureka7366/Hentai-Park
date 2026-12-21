// 生成一小段浏览器能播放的 WebM，供端到端测试当作“源站上的视频”。
// 用自动化浏览器现场录一段画布动画，不依赖任何素材文件。

import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

export async function makeWebm({ seconds = 1.5 } = {}) {
  const { chromium } = require("playwright");
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    const base64 = await page.evaluate(async (milliseconds) => {
      const canvas = document.createElement("canvas");
      canvas.width = 320;
      canvas.height = 180;
      const context = canvas.getContext("2d");
      let frame = 0;
      const draw = () => {
        context.fillStyle = `hsl(${(frame * 9) % 360} 55% 38%)`;
        context.fillRect(0, 0, canvas.width, canvas.height);
        context.fillStyle = "#fff";
        context.font = "28px sans-serif";
        context.fillText(`demo ${frame}`, 24, 100);
        frame += 1;
      };
      draw();
      const timer = setInterval(draw, 40);
      const type = MediaRecorder.isTypeSupported("video/webm;codecs=vp9")
        ? "video/webm;codecs=vp9"
        : "video/webm;codecs=vp8";
      const recorder = new MediaRecorder(canvas.captureStream(25), { mimeType: type, videoBitsPerSecond: 400_000 });
      const chunks = [];
      recorder.ondataavailable = (event) => {
        if (event.data.size) {
          chunks.push(event.data);
        }
      };
      const stopped = new Promise((resolve) => {
        recorder.onstop = resolve;
      });
      recorder.start();
      await new Promise((resolve) => setTimeout(resolve, milliseconds));
      recorder.stop();
      await stopped;
      clearInterval(timer);
      const bytes = new Uint8Array(await new Blob(chunks).arrayBuffer());
      let binary = "";
      for (let offset = 0; offset < bytes.length; offset += 0x8000) {
        binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
      }
      return btoa(binary);
    }, seconds * 1000);
    const media = Buffer.from(base64, "base64");
    if (media.length < 1024) {
      throw new Error("没有录到视频");
    }
    return media;
  } finally {
    await browser.close();
  }
}
