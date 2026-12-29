---
name: hc-video-background-generator
description: 为 HC投影控制台（HC教会投影控制台 V1.0 / HC投影控制台 v1.1+）生成并安装聚会动态视频背景。当用户说“做一段背景视频”“用 AI 生成教会投影背景”“给这首歌/这一页配视频背景”“换一个动态背景/晨光/星空/云海背景并装到软件里”时使用。流程是：按主题写视频生成提示词 → 生成 16:9 无文字无人物、适合叠歌词的慢速循环 MP4 → 把文件装进软件的本机资源目录并触发素材库重新扫描 → 可选应用到指定节目的指定页。不用于修改软件源码。
---

# HC 投影控制台 · AI 视频背景生成与安装

目标：让 AI 一次做对——**先写对提示词，再生成能直接当投影背景的视频，最后装进软件并可选应用到具体页面**。生成的视频要适合会堂大屏：安静、缓慢、中心给歌词留出干净区域，不抢字。

## 一、先问清（最多 2–3 个问题，能从上下文推断就直接做）

1. **主题与氛围**：晨光 / 星空 / 云海 / 湖面 / 十字架 / 抽象光效 / 圣诞 / 复活节等，以及色调（暖金、深蓝、青绿）。
2. **用途**：页面背景（歌词/经文叠在上面）还是独立视频节目？页面背景必须中心干净、低对比、无人物无文字。
3. **应用到哪**：只生成文件，还是装好并应用到当前场次的某个节目/某一页（需要节目下标与页号）。

## 二、核心事实（写提示词和安装前先知道）

- 软件本机资源根目录来自软件根目录 `hc.paths.json` 的 `legacyMediaRoot`（旧版默认 `D:/date`，V1.0 默认 `./legacy-media`，用户可在「设置 → 本地资源存放路径」或背景抽屉中改）。
- 素材库扫描两个子目录：`<legacyMediaRoot>/video`（视频）和 `<legacyMediaRoot>/image`（图片），支持 `mp4 / webm / mov / mkv / m4v`。扫描在软件运行时通过 IPC `materials.scan` 触发，或在界面「背景/素材 → 重新扫描」。
- 作为**页面背景**的视频不会显示视频标识，歌词/经文清晰；独立视频节目才显示视频标识。单页面只放一个视频；超过 50MB 的视频也能正常加载控制栏并播放。
- 软件运行时改内容优先走 IPC，不要在 core 运行时直接改 `data/plan.json` / `materials.json`。页面背景命令是 `page.bgSet {item, page, bg}`，整个节目背景是 `item.setBg {index, bg}`，改完 `saveNow` 并回读。本技能脚本自带 core IPC（读取 `runtime.json` 的 `core_addr/token`），**不依赖软件安装目录里是否有 `hcmd.ps1`**，Windows PowerShell 5.1 / PowerShell 7 都可运行。
- 背景视频缩略图：软件会给视频生成素材库封面；页面缩略图兜底可用视频同目录同名 `.jpg`（如 `晨光云海.mp4` + `晨光云海.jpg`）。安装脚本在系统有 `ffmpeg` 时会自动抽一帧同名海报；没有也不影响播放。

## 三、操作步骤

### 第 1 步：写提示词并生成视频

1. 打开 `references/prompt-templates.md`，按用户主题选一个模板改写；没有合适模板就按模板结构自己组合。
2. 提示词必须包含：
   - **画面**：主体 + 背景 + 色调 + 光线；**缓慢连续运动**（平移/流动/漂浮/缓慢推近），不要快速切换、闪烁、频闪、大量粒子。
   - **构图**：横屏 16:9，中心 60% 区域干净、低对比、细节少，方便叠白色歌词；主体靠边或退后。
   - **限制**：**无文字、无人物、无人脸、无手、无水印、无台标、无标志**；不要出现十字架以外的宗教符号堆砌；不要镜头抖动。
   - **时长/节奏**：10–20 秒，慢动作，首尾尽量可无缝循环；不需要音频（软件背景默认静音，可右键开声音）。
3. 用当前平台可用的视频生成工具生成（如 `video_generation` 或即梦等）；比例 16:9，分辨率优先 1920×1080（至少 1280×720），时长 10–15 秒。一次生成 1–2 条候选即可，不要盲目批量烧额度。
4. 生成后检查视频：能正常播放、时长约 10–20 秒、没有文字/水印/人物闯入、中心适合叠字、首尾跳变不明显。不合格就改提示词重生成，不要硬装。

### 第 2 步：安装到软件本机资源目录

用技能自带脚本（PowerShell 5.1 / 7 均可）：

```powershell
# 只安装文件（默认会尝试触发一次素材库重新扫描）
powershell -NoProfile -ExecutionPolicy Bypass -File "<本技能目录>\scripts\install-bg.ps1" -VideoPath "D:\temp\晨光云海.mp4" -Name "晨光云海"

# 软件不在常见位置时，指定软件根目录（包含 hc.paths.json 的那一层）
powershell -NoProfile -ExecutionPolicy Bypass -File "<本技能目录>\scripts\install-bg.ps1" -VideoPath "D:\temp\晨光云海.mp4" -Name "晨光云海" -AppRoot "D:\HC投影控制台v1.1\dist\HC投影控制台v1.1"

# 安装并应用到第 3 个节目（0 起）的第 1 页；-ApplyWholeItem 表示改整个节目
powershell -NoProfile -ExecutionPolicy Bypass -File "<本技能目录>\scripts\install-bg.ps1" -VideoPath "D:\temp\晨光云海.mp4" -Name "晨光云海" -ApplyItem 3 -ApplyPage 1
```

- 脚本做五件事：定位软件根目录与 `legacyMediaRoot` → 复制视频到 `<legacyMediaRoot>/video/<名称>.mp4`（默认不覆盖已有同名不同内容文件，需要 `-Force`）→ 软件在运行时把素材库扫描根对齐到 `<legacyMediaRoot>/video` 与 `<legacyMediaRoot>/image` → 调用 core IPC 的 `materials.scan` 重新扫描 → 计算 SHA256 并输出 JSON 回执；如果传了 `-ApplyItem` 则再调用 `page.bgSet`（或 `item.setBg`）+ `saveNow` 并回读 `display.snapshot` 校验 `applied.verified`。
- 如果软件没在运行：脚本仍会把视频复制到位并创建目录，`rescan.attempted=false`；等软件打开后在界面点「重新扫描」即可（脚本下次运行或软件设置本地资源路径也会对齐 roots）。
- 如果软件跑在隔离/测试环境，用 `-RuntimePath` 指定对应 `runtime.json`（默认 `%TEMP%\hc-console-v11\runtime.json`）。

### 第 3 步：在界面应用（用户在场时优先用界面确认）

1. 打开「背景 / 素材」（顶部「背景/素材」按钮，或页面右键 →「换这一页的背景」）。
2. 确认下拉是「素材库（本机短视频·全部 N）」；看不到新视频就点「重新扫描」，等扫描完成。
3. 选中要改的页，在顶部选替换范围：「只改这一页（第 P 页）」或「改成整个节目（全部 N 页）」。
4. 点新视频卡片一下立即生效（只改背景不动文字）。放到投影前先在右侧预览确认。

### 第 4 步：回读验收与汇报

- 文件验收：脚本回执里的 `installedPath`、`bytes`、`sha256` 与源文件一致。
- 扫描验收：脚本回执 `rescan.ok=true` 表示已排队扫描；等待几秒后可在界面素材库看到，或（源码仓库/带 `hcmd.ps1` 的环境）调 `.\scripts\hcmd.ps1 -Cmd materials.load`，在 `body.result.items` 里确认出现该文件名且 `kind` 为「视频」。
- 应用验收（如果应用了）：脚本回执 `applied.verified=true` 且 `applied.dirty=false` 表示已通过 IPC 回读 `display.snapshot` 并保存；也可手动调 `display.snapshot` 核对对应 `plan.items[i].pageBgs[page]`（或 `bg`）等于安装路径。最后提醒用户在界面/投影上实际看一遍播放效果。
- 向用户汇报：视频文件路径与大小、是否已扫描入库、应用到哪个节目第几页、提示词摘要。**不要声称“已生效”而不回读。**

## 四、提示词避坑

- ❌ 不要让画面铺满高对比细节（树叶、火焰、密集粒子、快速水流）→ 歌词看不清。
- ❌ 不要写“教堂内部有人”“讲员”“人群”“文字经文”“字幕”“logo”。
- ✅ 常用安全主题：晨光云海、星空银河、湖面倒影、远山薄雾、柔焦光斑、十字架剪影配 sunrise、柔和的圣光射线、圣诞暖灯虚化（中心虚化）、复活节晨光空墓远景（无人）。
- ✅ 节奏关键词：`slow motion`, `gentle drift`, `soft flowing`, `seamless loop`, `cinematic`, `shallow depth of field`, `clean center`, `low contrast center`.
- ✅ 时长 10–15 秒；不要做 30 秒以上的重文件，除非用户明确要求长片。

## 五、常见问题

- **扫描不到新视频**：确认文件在 `<legacyMediaRoot>/video`；确认软件根目录选对；点「重新扫描」；查看 `materials.load` 的 `roots` 是否指向该目录。若改过本地资源路径，重启软件全量生效。
- **有视频但缩略图黑/暂无封面**：点素材库「全部补齐/重建缩略图」，等后台生成；或重新扫描。
- **路径有权限问题**：不要把 `legacyMediaRoot` 放在 `C:\Program Files` 等受保护目录；在软件「设置 → 本地资源存放路径」改到 `D:\date` 或 `D:\HC-Media` 等可写目录。
- **应用后投影没变**：确认改的是当前投影页；若已开投影且处于冻结状态，先解冻或重选页；确认 `display.snapshot` 中 `pageBgs` 已写入。
- **不想保留某背景**：在素材库卡片右上角 `×` 只是移出素材库索引，不删本机文件；需要彻底删除再手动删文件。

## 六、脚本与参考

- `scripts/install-bg.ps1`：安装/扫描/可选应用，输出 JSON。
- `references/prompt-templates.md`：按场景准备的提示词模板与负面提示词。
- 软件内对应界面：`背景/素材` → `已入库背景 / 素材库 / 自定义书签 / ＋添加文件夹 / 设置本地资源存放路径`；页面右键 → `换这一页的背景`。
