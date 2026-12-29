# 架构说明

## 总体结构

HC教会投影控制台采用“Tauri 2 控制台宿主 + 本地多服务 + WebView2 前端”的单机架构：

- **控制台宿主** `apps/hc-console-ui`：Tauri 2 窗口，内嵌 Vue 3 前端资源，负责窗口管理、调用本地 core IPC、启动/管理 PPT 宿主与提词器窗口。
- **核心服务** `apps/hc-core-svc`：唯一读写 `data/` 的进程，管理节目单、场次、模板、设置、素材索引、公告与导入导出；通过本机 TCP IPC 提供命令。
- **显示服务** `apps/hc-display-svc`：消费节目单和页面状态，在投影窗口渲染文本、图片、视频与背景；上报播放状态。
- **媒体服务** `apps/hc-media-svc`：素材扫描、缩略图、音频播放与媒体缓存。
- **服务网关** `apps/hc-service-svc`：本地 HTTP API、局域网 HTTP/WebSocket、手机/来宾页、SSE 事件与 PWA 静态资源。
- **提词器服务** `apps/hc-prompter-svc`：第二屏/提词器渲染与滚动状态。
- **监督进程** `apps/hc-supervisor`：拉起各服务、健康检查、异常重启、退出清理与单实例约束；发布时改名为 `HC投影控制台.exe`。

## 领域与基础 crate

- `hc-base`：路径发现、日志、配置常量。
- `hc-model`：Plan / Item / Page / Block / Template / Settings 等数据模型与序列化。
- `hc-store`：JSON 存储、原子写入、备份与恢复。
- `hc-core`：核心状态机与业务规则（模板套用、页面块编辑、场次切换）。
- `hc-import`：`.HC/.7z`、`.pcast`、`.pect`、`.pptx`、便携包导入导出与旧版格式兼容。
- `hc-stage`：舞台渲染与字体别名、文本排版、图像/形状/时钟/计时器绘制。
- `hc-display`：投影端页面文档构建与媒体解析。
- `hc-media`：素材目录扫描、媒体类型识别与播放控制。
- `hc-service`：局域网服务、手机端/来宾端接口、鉴权令牌、通知与聊天。
- `hc-ipc`：本地进程间协议（长度前缀 JSON 帧）。
- `hc-win`：Windows 显示器/窗口/热键/进程等系统集成。
- `hc-ocr` / `hc-ocr-cli`：歌谱图片文字识别辅助。

## 端口与隔离

- 默认端口：本地 API `7790`、局域网 `9790`、来宾页 `9774`；均可用启动参数或环境变量覆盖。
- 运行期临时文件位于 `%TEMP%\hc-console-v11\`，与正式 `data/` 隔离。
- 局域网服务仅应暴露在可信本地网络；鉴权令牌由 core 生成并写入运行期文件。

## 前端

- `console-web/`：Vue 3 + TypeScript + Vite；通过 Tauri 命令与 IPC 事件读写 core 状态，`isTauri()` 在纯浏览器下走 mock 数据用于静态预览。
- `ui-web/`：投影端、提词器、手机端、来宾端静态 HTML/CSS/JS，由服务网关托管。
- 样式由 `console-web/public/styles/` 打包进前端 dist；`content/` 与 `assets/` 为运行期资源目录（公开源码仓库默认不包含第三方内容）。
