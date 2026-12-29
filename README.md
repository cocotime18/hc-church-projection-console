# HC教会投影控制台

面向教会主日崇拜、祷告会、团契聚会等场景的 Windows 投影控制台：把诗歌、经文、图片、视频、PPT 和通知统一编排成节目单，输出到投影屏，并支持局域网手机遥控、提词器与快速现场编辑。

本项目以 **GPL-3.0-only** 协议开源，当前公开版本为 **V1.0**。

## 背景素材下载（百度网盘分享）

- **百度网盘**：https://pan.baidu.com/s/1O0GUcYXCU9JOS2psLLXNgw?pwd=8si7
- **提取码**：`8si7`
- **分享内容**：`video` 背景视频素材

下载后：在软件「设置 → 本地资源存放路径」指向素材文件夹，回到「背景 / 素材 → 重新扫描」，再点视频卡片应用；也可以直接用 `skills/video-background-generator/scripts/install-bg.ps1` 安装并应用到指定页。

## 下载安装

普通用户无需自行编译：前往 [Releases](https://github.com/cocotime18/hc-church-projection-console/releases/latest) 下载 Windows 安装程序 `HC-Church-Projection-Console-V1.0-Setup.exe`，双击运行并按向导安装。系统要求 Windows 10/11 x64，如缺少 WebView2 Runtime 请按提示安装。

详细的使用、备份与手机遥控步骤见 [用户使用说明](docs/11-用户README.md)。

## 使用文档与 AI 背景技能

- **图文使用指南（HTML）**：[docs/guides/usage-guide.html](docs/guides/usage-guide.html) — 12 章完整说明，含 30 张 V1.0 实机截图；下载后用浏览器打开即可离线查看。
- **临场操作指南长图（JPG）**：[docs/guides/onsite-guide.jpg](docs/guides/onsite-guide.jpg) — 1080 宽竖版长图，按现场场景速查（PPT、加歌、加经文、视频音乐、换背景、改字、通知、手机互联、应急与快捷键），适合打印或存手机。
- **AI 视频背景 Skill**：[skills/video-background-generator/SKILL.md](skills/video-background-generator/SKILL.md) — 让 AI 按主题生成适合叠歌词的 16:9 慢速循环背景视频，并自动安装到软件本机资源目录、触发素材库扫描，可选应用到指定节目/页面；内含 9 类场景提示词模板与自带 core IPC 的 PowerShell 安装脚本。

也可以在 [Releases](https://github.com/cocotime18/hc-church-projection-console/releases/latest) 页面直接下载以上指南文件与 Skill 压缩包。

## 功能概览

- **节目单与场次管理**：多场次卡片、节目排序、加页/删页、逐页编辑、自动保存与备份恢复。
- **歌曲与经文**：歌曲模板、诗歌本、经文模板、多译本经文、投影排版与字体/字号/颜色/描边/阴影调整。
- **编辑工作台**：画布文字块编辑、图片块、形状块、时钟/计时器、逐字富文本样式；文字块锁定与防误输入。
- **视频与背景**：独立视频、页面背景视频、背景声音控制与快速切换。
- **PPT / WPS 放映**：调用本机 PowerPoint 或 WPS 播放演示文稿，支持放映中翻页热键与手机端优先翻页。
- **局域网遥控**：手机网页端控制节目单、跳转节目/页码、查看提词器与公告；支持 PWA 安装。
- **导入导出**：`.HC` / `.7z` 场次包、新版工程包 `.pcast`、旧版工程包 `.pect`、节目单 `.json`、`.pptx` 与便携包 `.zip`。
- **桌面集成**：Tauri 2 + WebView2 主窗口、托盘/快捷键、窗口位置记忆、单实例与异常服务自恢复。

## 技术栈与目录

- `apps/`：Tauri 控制台宿主、核心服务、显示服务、媒体服务、提词器服务、服务网关与 OCR CLI（Rust）。
- `crates/`：领域模型、存储、导入导出、舞台渲染、字体、局域网/来宾页、Windows 集成等（Rust）。
- `console-web/`：Vue 3 + TypeScript + Vite 控制台前端（由 Tauri WebView2 承载）。
- `ui-web/`：投影端、提词器、手机端与来宾端静态页面。
- `scripts/`：前端构建、发布打包、校验与运维脚本（PowerShell）。
- `tests/`：端到端验收、压力/稳定性脚本、金样本与夹具。
- `LICENSES/`：第三方许可证文本；项目主许可证见根目录 `LICENSE`。

## 开发与构建

环境要求：Windows 10/11、PowerShell 7、Rust 1.80+、Node.js 20+、WebView2 Runtime。

```powershell
# 1) 安装前端依赖并跑单测
cd console-web
npm ci
npm test
npm run typecheck

# 2) 构建前端资源（会把 console-web/dist 打进 Tauri 宿主）
cd ..
pwsh -NoProfile -File scripts\build-console-web.ps1

# 3) 构建 Rust 发布产物并打包到 dist\HC教会投影控制台V1.0
pwsh -NoProfile -File scripts\package.ps1
```

说明：`content/`（字体、圣经/诗歌/封面库）、`assets/` 中的视频与模板素材、`tests/fixtures/old-data/` 等默认不随源码仓库分发，原因见下文“内容与许可”。缺少可选字体时构建脚本会跳过并回退到系统字体；要获得完整体验，请自备有合法授权的字体与内容资源放入对应目录。

## 数据与配置

- `hc.paths.json` 定义数据根、字体根、素材根与旧版素材映射。
- 运行数据默认在可执行文件同目录 `data/`（安装版位于用户目录），包含场次 JSON、模板、设置与聊天/提词器状态；请定期备份 `data/`。
- 软件不收集账号、不上传云端；局域网功能仅在本地网络监听。

## 导入导出格式

| 格式 | 用途 |
|---|---|
| `.HC` / `.7z` | HC 场次包（可带素材，支持再次导入） |
| `.pcast` | 新版工程包（`project.json` + 素材 + HC sidecar） |
| `.pect` | 旧版工程包（旧版 index + 素材平铺） |
| `.json` | 无素材节目单 JSON |
| `.pptx` | 每页一张 16:9 幻灯片 |
| `.zip` | 便携包（软件 + 自带场次 + WebView2 安装程序） |

## 内容与许可

- **项目代码**：GNU General Public License v3.0 only，见 [LICENSE](LICENSE)。你可以自由使用、研究、修改和再分发；分发衍生作品时须保留相同许可证并提供对应源码。
- **第三方依赖**：Rust crates 与 npm 包的许可证见 `Cargo.lock` / `console-web/package-lock.json` 及各包元数据；它们与 GPL-3.0 兼容（如 MIT / Apache-2.0 / BSD）。
- **不随仓库分发的内容**：圣经译文、诗歌库、封面图、背景视频、部分商业/第三方字体等可能存在独立版权，默认不进入公开仓库，也不受 GPL 覆盖。请在本地自行放入已获授权的资源；若要在 Release 安装包中捆绑，请先确认每一类内容的授权范围。
- **Logo / 图标**：项目自有的 HC 标识与图标随项目按 GPL-3.0 分发。

## 安全与隐私

- 仓库不包含个人密钥、生产私钥、真实用户场次或本机用户路径；请勿把 `.env`、`*.pem`（私钥）、本地 `data/`、个人素材提交到公开仓库。
- 局域网遥控/来宾页仅设计在可信本地网络使用；不要把相关端口直接暴露到公网。
- 发现安全问题请参阅 [SECURITY.md](SECURITY.md)。

## 参与与发布

- 架构与模块说明见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。
- 构建与发布流程见 [docs/PACKAGING.md](docs/PACKAGING.md)，数据格式见 [docs/DATA_FORMAT.md](docs/DATA_FORMAT.md)。
- 版本变更见 [CHANGELOG.md](CHANGELOG.md)；贡献约定见 [CONTRIBUTING.md](CONTRIBUTING.md)。