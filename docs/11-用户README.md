# HC教会投影控制台 V1.0 使用说明

## 背景素材下载（百度网盘分享）

- 百度网盘：https://pan.baidu.com/s/1O0GUcYXCU9JOS2psLLXNgw?pwd=8si7
- 提取码：`8si7`
- 分享内容：`video` 背景视频素材

下载后在「设置 → 本地资源存放路径」指向素材目录，再到「背景 / 素材 → 重新扫描」即可在素材库看到；点视频卡片应用到当前页或整个节目。

## 下载与安装

1. 前往 [GitHub Releases](https://github.com/cocotime18/hc-church-projection-console/releases/latest) 下载 `HC-Church-Projection-Console-V1.0-Setup.exe`。
2. 双击运行安装程序，按提示选择安装目录（默认安装到当前用户的本地程序目录）。
3. 若系统缺少 WebView2 Runtime，按安装/启动提示安装 Microsoft Edge WebView2 Runtime。
4. 通过桌面快捷方式或安装目录的启动程序启动；首次启动会自动创建 `data` 目录。

## 图文指南与现场速查

- **完整图文使用指南**：[guides/usage-guide.html](guides/usage-guide.html)（单文件 HTML，30 张 V1.0 实机截图；下载后用浏览器打开）。
- **临场操作指南长图**：[guides/onsite-guide.jpg](guides/onsite-guide.jpg)（1080 宽竖版，按现场场景速查，可打印或存手机）。
- **AI 视频背景 Skill**：[../skills/video-background-generator/SKILL.md](../skills/video-background-generator/SKILL.md)（让 AI 生成晨光/星空/云海/湖面等背景视频并安装到「背景/素材」；附提示词模板与安装脚本）。

## 基本使用

- **首页**：管理场次卡片；点击场次进入节目单；顶部「转移 ▾」导入导出；「互联」打开手机遥控二维码。
- **节目单**：添加歌曲、经文、图片、视频、PPT、通知、时钟/计时器等节目；拖动调整顺序。
- **投影**：连接投影屏/副屏后，按 **F1** 或点右栏「打开投影 F1」打开投影；Esc 逐级关闭面板/退出切屏/关投影。
- **编辑**：选中节目和页面后点右栏「编辑」进入编辑工作台，可改文字、字体、字号、颜色、描边、阴影和位置；改完「保存退出」并 Ctrl+S 保存。
- **转移**：顶栏/首页「转移 ▾」可导入场次包，导出 `.HC/.7z/.pcast/.pect/.json/.pptx` 和便携包。
- **手机遥控**：点顶部「互联」，手机和电脑连同一 Wi‑Fi 后扫对应二维码；提供全部功能 / PPT到收件箱 / PPT不到收件箱 / 上传 / 只翻页 / 节目单六个入口。

## 用 AI 生成视频背景（可选）

仓库自带 `skills/video-background-generator` 技能：对 AI 说“帮我生成一段晨光云海背景并装到软件里”即可。AI 会按 `references/prompt-templates.md` 写提示词，生成 16:9 无文字无人物、中心留白的慢速循环 MP4，再用 `scripts/install-bg.ps1` 复制到 `legacyMediaRoot/video`、对齐素材库目录并触发重新扫描。装好后在软件「背景/素材 → 素材库」点视频卡片，选择「只改这一页」或「改成整个节目」即可应用。

## 数据与备份

- 所有正式场次、模板、设置保存在安装目录的 `data` 文件夹。
- 升级软件不会删除已有 `data`；建议定期在「设置」或通过 `scripts/backup.ps1` 备份整个 `data` 目录。
- 更换电脑时，将旧电脑的 `data` 文件夹复制到新电脑对应位置，或在旧电脑导出便携包/场次包。

## 常见问题

- **界面空白/打不开**：确认已安装 WebView2 Runtime，并检查是否被杀毒软件拦截了服务程序。
- **视频无声**：检查页面背景/视频的“声音”开关及系统默认输出设备。
- **手机打不开遥控页**：确认手机和电脑在同一局域网，且 Windows 防火墙允许对应程序通过专用网络。
- **导出文件找不到**：导出完成后会提示保存路径；建议导出到桌面或专用备份目录。

## 许可与内容说明

本软件代码以 GPL-3.0-only 协议发布，详见安装目录 `LICENSE`。软件不收集或上传个人数据；圣经译本、诗歌库、字体与背景素材如未随包提供，请自行导入有合法授权的内容。
