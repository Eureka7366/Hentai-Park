import { defineConfig } from "vite";

// 开发时把接口和播放入口转给本机的后台。
const backend = process.env.PARK_BACKEND_URL ?? "http://127.0.0.1:8787";

export default defineConfig({
  esbuild: { jsx: "automatic", jsxImportSource: "preact" },
  build: {
    target: "es2022",
    sourcemap: false,
    // 页面的安全策略不允许内联脚本和内联样式。
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    // HLS 播放库单独成块，只在需要时加载；它本身就有五百多 KB。
    chunkSizeWarningLimit: 600,
  },
  server: {
    proxy: { "/api": backend, "/media": backend },
  },
});
