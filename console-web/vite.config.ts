import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

// v1.1 控制台前端（施工图 §6.3）：
// - dev: 127.0.0.1:5173（W1 静态验收用；W2 起生产走 Tauri frontendDist=dist）
// - build: console-web/dist → Tauri 内嵌资源；样式/字体由 scripts/dist-assets.mjs 追拷（build 脚本里串上）
export default defineConfig({
  plugins: [vue()],
  base: './',
  // 2026-12-25（V1 2 报告 §5）：构建版本号注入前端，缩略图 URL 带 `&r=<rev>`。
  // 换 exe（重编 dist）→ rev 变 → URL 变，WebView2 不会再命中旧构建留在磁盘缓存里的旧缩略图。
  define: { __HC_BUILD_REV__: JSON.stringify(Date.now().toString(36)) },
  server: { host: '127.0.0.1', port: 5173, strictPort: true },
  build: { outDir: 'dist', emptyOutDir: true, copyPublicDir: false },
})