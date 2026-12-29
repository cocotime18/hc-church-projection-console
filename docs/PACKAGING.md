# 构建与发布打包

## 前置条件

- Windows 10/11 x64
- PowerShell 7（`pwsh`）
- Rust 1.80+（`rust-toolchain.toml`）
- Node.js 20+ 与 npm
- WebView2 Runtime（开发机一般已自带）

## 构建步骤

```powershell
# 安装前端依赖并跑检查
cd console-web
npm ci
npm test
npm run typecheck
npm run check:imports
cd ..

# 构建 console-web 并内嵌进 Tauri 宿主
pwsh -NoProfile -File scripts\build-console-web.ps1

# 校验依赖边界并运行 Rust 单测
pwsh -NoProfile -File scripts\check-deps.ps1
cargo test --release -p hc-console-ui --lib
cargo test --workspace

# 生成发布目录 dist\HC教会投影控制台V1.0
pwsh -NoProfile -File scripts\package.ps1
```

`scripts/package.ps1` 会：构建前端、编译 release 二进制、组装 `HC投影控制台.exe` 与各服务 exe、复制 `hc.paths.json`/`config/`/运行资源、生成"启动控制台.bat"（先检查 WebView2 再启动），并输出到 `dist\HC教会投影控制台V1.0\`。

## 运行资源

- `content/`：字体、圣经/诗歌/封面等库（公开仓库默认不包含，本地可选提供）。
- `assets/`：Logo 已随仓库提供；背景视频、模板图片、WebView2 离线安装包等大文件默认不提交。
- 缺少可选字体时 `build-console-web.ps1` 会打印提示并跳过；运行时会使用系统回退字体。

## 制作 Windows 安装程序

安装程序为单文件 WinForms 引导器（C# 编译），内嵌压缩后的发布目录并在安装时跳过已存在的 `data/` 下文件以保护用户场次数据：

1. 以 `dist\HC教会投影控制台V1.0\` 为 payload 根目录（排除 `logs/`、`启动控制台.bat` 等启动期文件）。
2. 用 `csc.exe` 编译卸载器与安装器（嵌入 `payload.zip` 与 `assets\app.ico`）。
3. 产物命名为 `HC教会投影控制台V1.0-安装程序.exe`，通过 GitHub Releases 页面作为附件发布（不要提交到 Git 仓库）。

## 发布前检查清单

- [ ] 仓库中无 `data/`、个人素材、真实用户场次、本机路径、用户名、私钥/令牌。
- [ ] `git status` 确认只包含源码、公开文档、Logo 与许可证；`content/`、`assets/` 中非 Logo 资源被忽略。
- [ ] 代码仍可构建、单测与端到端主流程通过（歌曲模板、经文模板、编辑/保存重开、视频/翻页）。
- [ ] 运行 `scripts/verify-dist-clean.ps1` 与 `scripts/verify-dist-hash.ps1` 通过。
- [ ] 安装包仅包含有权分发的内容；若不确认第三方资源授权，发布不含这些资源的源码版本，或在 Release 说明中明确用户自备。
- [ ] Release Notes 写明版本、校验和（SHA-256）、变更与已知问题。
