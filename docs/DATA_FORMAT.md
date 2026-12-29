# 数据格式与配置说明

## 路径配置 `hc.paths.json`

```json
{
  "dataRoot": "./data",
  "fontsRoot": "./content",
  "assetsRoot": "./assets",
  "legacyMediaRoot": "./legacy-media",
  "uiWebRoot": "./ui-web"
}
```

- `dataRoot`：正式数据根目录（场次、模板、设置、备份）。
- `fontsRoot` / `assetsRoot`：字体与素材根目录。
- `legacyMediaRoot`：旧版素材默认根目录，用于兼容旧节目中记录的绝对/相对素材路径。
- `uiWebRoot`：投影端/提词器/手机端静态页面目录。

## `data/` 主要文件

| 文件/目录 | 说明 |
|---|---|
| `plan.json` | 当前节目单（场次内容、页面、块、背景引用） |
| `sessions/` | 各场次卡片 JSON 及索引 `index.json` |
| `templates.json` | 歌曲/经文/文本模板 |
| `settings.json` | 全局设置（字号、显示、背景声音、本地资源路径等） |
| `tags.json` | 用途标签定义 |
| `biblio/` 或经文库文件 | 本地经文数据（视安装内容而定） |
| `assets/` 或资源目录 | 用户粘贴/导入的素材、缩略图 |
| `backup/` 或 `*.bak.json` | 自动备份与手动备份 |

所有 JSON 均使用 UTF-8；写入采用临时文件加原子替换，避免异常断电导致主文件损坏。

## 节目单结构概要

```json
{
  "name": "示例场次",
  "items": [
    {
      "type": "poem",
      "kind": "song",
      "name": "示例诗歌",
      "lines": ["第一行", "第二行"],
      "tpl": "模板名"
    },
    {
      "type": "text",
      "name": "通知",
      "lines": ["本周公告"],
      "pages": [ { "blocks": [ { "type": "text", "text": "本周公告" } ] } ]
    }
  ]
}
```

- `type`：`poem`（诗歌/文本）、`bible`（经文）、`image`、`video`、`ppt`、`notice`、`clock`、`timer` 等。
- `lines`/`pages[].blocks`：兼容旧版逐行结构与新版逐页块结构；含 `runs` 时表示逐字富文本样式。

## 导入导出容器

- **HC 场次包 `.HC` / `.7z`**：ZIP 或 7z 容器，内含 `manifest.json`（`format: hc-session-pack`、`plan`、`sections` 等）与 `files/` 素材。
- **新版工程包 `.pcast`**：ZIP，含 `manifest.json`、`project.json`、`media/<kind>/<hash><ext>` 与 `hc/extensions.json` 无损 sidecar。
- **旧版工程包 `.pect`**：ZIP，`index` 直接为旧版工程 JSON，素材平铺在根目录。
- **便携包 `.zip`**：程序 exe、`content/`、`assets/`、`data/`、`hc.paths.json` 与 `ui-web/`，用于绿色移动。
- **`.pptx`**：最小合法 OOXML 演示文稿，每页一张 16:9 幻灯片。

所有导入路径均做扩展名/结构校验；不自动执行包内脚本，素材仅解压到指定数据目录。
