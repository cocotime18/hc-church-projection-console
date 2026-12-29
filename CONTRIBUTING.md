# 贡献指南

1. 先阅读 `README.md`、`docs/ARCHITECTURE.md` 与 `docs/DATA_FORMAT.md`。
2. Windows 下按 `docs/PACKAGING.md` 准备环境并确认 `npm test`、`cargo test --release -p hc-console-ui --lib` 通过。
3. 改动涉及歌曲模板、经文模板、编辑/保存重开、导入导出或渲染时，请同时补充对应单元测试或端到端脚本。
4. 提交前检查 `git status`，不要提交 `data/`、`content/`、个人素材、日志、构建产物、密钥或含个人路径的夹具。
5. 提交说明请写清楚改动目的、测试结果与影响范围。
6. 贡献的代码默认按项目许可证 GPL-3.0-only 授权；请勿提交来源不明或未获授权的歌词、圣经译本、字体、视频与图片。
