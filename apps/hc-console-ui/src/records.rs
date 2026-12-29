//! A2/A5（W9c）：常用本地媒体记录 / 在线链接记录 —— 6.3 `data/local-media.json`、`data/online-links.json`。
//! 去重 / 上限 10 条 / 改名等逻辑在前端 `console-web/src/lib/records.ts`；这里只做按 kind 读写白名单文件。
//! 附带 `path_exists`（本地记录「可用 / 文件丢失」判定）与 `open_ext_url`（非直链网页交给系统浏览器）。

use serde_json::{json, Value};
use std::path::PathBuf;

fn data_file(kind: &str) -> Result<PathBuf, String> {
    let name = match kind {
        "local" => "local-media.json",
        "online" => "online-links.json",
        _ => return Err(format!("未知记录类型：{kind}")),
    };
    hc_base::paths::Paths::discover()
        .map(|p| p.data_root.join(name))
        .map_err(|e| e.to_string())
}

/// 读 `data/local-media.json` 或 `data/online-links.json`（缺失 / 损坏 → `{version:1,music:[],video:[]}`）。
#[tauri::command]
pub fn media_records_load(kind: String) -> Value {
    data_file(&kind)
        .ok()
        .and_then(|p| std::fs::read(&p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({"version": 1, "music": [], "video": []}))
}

#[tauri::command]
pub fn media_records_save(kind: String, value: Value) -> Result<(), String> {
    let p = data_file(&kind)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    std::fs::write(&p, text).map_err(|e| e.to_string())
}

/// 本地记录「文件还在不在」。
#[tauri::command]
pub fn path_exists(path: String) -> bool {
    let p = path.trim();
    !p.is_empty() && std::path::Path::new(p).exists()
}

/// 在线直链探活（A5 增强）：用系统 curl.exe 发 Range(0-1023) 请求，确认 HTTP 可达且返回媒体而非网页。
/// 返回 `{ok, status, contentType, error?}`；不下载整文件、不改任何状态。
#[tauri::command]
pub fn probe_media_url(url: String) -> Value {
    let u = url.trim();
    let l = u.to_ascii_lowercase();
    if !(l.starts_with("http://") || l.starts_with("https://")) {
        return json!({"ok": false, "error": "只支持 http/https 链接"});
    }
    let out = std::process::Command::new("curl.exe")
        .args([
            "-sS",
            "-L",
            "-r",
            "0-1023",
            "-o",
            "NUL",
            "-m",
            "8",
            "-w",
            "%{http_code}|%{content_type}",
            u,
        ])
        .output();
    match out {
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let mut parts = text.splitn(2, '|');
            let code: u32 = parts.next().unwrap_or("").trim().parse().unwrap_or(0);
            let ct = parts.next().unwrap_or("").trim().to_string();
            let ctl = ct.to_ascii_lowercase();
            if o.status.success() && (200..300).contains(&code) {
                if ctl.starts_with("text/html") {
                    return json!({"ok": false, "status": code, "contentType": ct, "error": "该地址返回的是网页，不是媒体直链"});
                }
                json!({"ok": true, "status": code, "contentType": ct})
            } else {
                let err = if code == 0 {
                    let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    if e.is_empty() {
                        "连接失败或超时".to_string()
                    } else {
                        e
                    }
                } else {
                    format!("HTTP {code}")
                };
                json!({"ok": false, "status": code, "contentType": ct, "error": err})
            }
        }
        Err(e) => json!({"ok": false, "error": format!("探活失败：{e}")}),
    }
}

/// A2/A5：6.3 openInAppBrowserWindow 的替代 —— v1.1 不开内嵌网页窗，非直链网页交给系统默认浏览器。
#[tauri::command]
pub fn open_ext_url(url: String) -> Result<(), String> {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return Err("只支持 http/https 链接".into());
    }
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", u])
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("当前系统不支持".into())
    }
}

/// 站内网页窗顶部地址条注入脚本（2026-12-27 P0-4）：Shadow DOM 隔离页面样式，纯 JS 不走 IPC。
/// 结构对位 6.3 `browser/toolbar.html`：← 后退 / → 前进 / ↻ 刷新 / 地址输入 + 打开。
const WEB_PLAYER_TOOLBAR_JS: &str = r##"(() => {
  try {
    if (window.top !== window) return;
    const H = 44;
    const mount = () => {
      if (!document.documentElement || document.getElementById('hc-wp-bar')) return !!document.documentElement;
      const host = document.createElement('div');
      host.id = 'hc-wp-bar';
      host.style.cssText = 'position:fixed;left:0;top:0;right:0;height:' + H + 'px;z-index:2147483647;';
      const root = host.attachShadow({ mode: 'open' });
      root.innerHTML = '<style>'
        + '.bar{display:flex;align-items:center;gap:6px;height:44px;padding:0 8px;box-sizing:border-box;background:#1f2430;color:#e8eaf0;font:13px/1 "Microsoft YaHei",system-ui,sans-serif;box-shadow:0 1px 0 rgba(0,0,0,.45)}'
        + 'button{all:unset;cursor:pointer;min-width:30px;height:28px;padding:0 8px;border-radius:6px;text-align:center;line-height:28px;background:#2e3646;color:#e8eaf0;font:14px/28px "Microsoft YaHei",system-ui,sans-serif}'
        + 'button:hover{background:#3b465c}button:active{background:#4a5873}'
        + 'input{all:unset;flex:1;height:28px;padding:0 10px;border-radius:6px;background:#11151d;color:#dfe3ec;font:13px/28px Consolas,"Microsoft YaHei",monospace;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}'
        + '.tip{font-size:12px;color:#ffb4a8;max-width:260px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}'
        + '</style>'
        + '<div class="bar"><button id="bk" title="后退">←</button><button id="fw" title="前进">→</button><button id="rl" title="刷新">↻</button>'
        + '<input id="ad" spellcheck="false" placeholder="输入网址（http:// 或 https://）后回车"><button id="go">打开</button><span class="tip" id="tip"></span></div>';
      const $ = (id) => root.getElementById(id);
      $('bk').onclick = () => { try { history.back(); } catch (e) {} };
      $('fw').onclick = () => { try { history.forward(); } catch (e) {} };
      $('rl').onclick = () => { try { location.reload(); } catch (e) {} };
      const ad = $('ad'), tip = $('tip');
      const nav = () => {
        let v = (ad.value || '').trim();
        if (!v) return;
        if (!/^https?:\/\//i.test(v)) v = 'https://' + v;
        try { location.href = v; } catch (e) { tip.textContent = '打不开：' + v; }
      };
      $('go').onclick = nav;
      ad.addEventListener('keydown', (e) => { e.stopPropagation(); if (e.key === 'Enter') nav(); });
      ad.value = location.href;
      setInterval(() => { try { if (document.activeElement !== ad && root.activeElement !== ad) ad.value = location.href; } catch (e) {} }, 1000);
      document.documentElement.appendChild(host);
      return true;
    };
    if (!mount()) document.addEventListener('DOMContentLoaded', mount, { once: true });
  } catch (e) {}
})();"##;

/// 校验站内网页窗地址：只收 http/https，解析失败给中文错误（纯函数，单测可覆盖）。
fn parse_web_player_url(u: &str) -> Result<tauri::Url, String> {
    let t = u.trim();
    if !(t.starts_with("http://") || t.starts_with("https://")) {
        return Err("只支持 http/https 链接".into());
    }
    tauri::Url::parse(t).map_err(|e| format!("链接格式不对：{e}"))
}

/// 2026-12-27 P0-4（A2 增强）：非直链网页的站内网页窗（6.3 `openInAppBrowserWindow` 的 Tauri 版）。
/// 已有 label="webplayer" 的窗 → 原地导航并把窗提到前面；没有 → 新建并注入顶部地址条（纯 JS 不走 IPC）。
/// 2026-12-27 CDP 实测修复：必须声明 async —— 同步命令跑在主线程，内部 `build()` 等主线程事件循环会死锁
/// （窗口停在 about:blank，前端 invoke 永不返回）；async 命令由 Tauri 放到运行时线程执行，build 正常回到主线创建。
#[tauri::command]
pub async fn open_web_player(app: tauri::AppHandle, url: String) -> Result<(), String> {
    use tauri::Manager;
    let u = url.trim();
    let parsed = parse_web_player_url(u)?;
    if let Some(win) = app.get_webview_window("webplayer") {
        let js = format!(
            "window.location.href = {};",
            serde_json::to_string(u).map_err(|e| e.to_string())?
        );
        win.eval(&js).map_err(|e| e.to_string())?;
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return Ok(());
    }
    let win =
        tauri::WebviewWindowBuilder::new(&app, "webplayer", tauri::WebviewUrl::External(parsed))
            .title("网页窗 · HC投影控制台")
            .inner_size(1180.0, 800.0)
            .min_inner_size(720.0, 480.0)
            .initialization_script(WEB_PLAYER_TOOLBAR_JS)
            .build()
            .map_err(|e| format!("打开网页窗失败：{e}"))?;
    let _ = win.set_focus();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_web_player_url;

    #[test]
    fn web_player_url_accepts_http_and_rejects_others_2026_12_27() {
        assert!(parse_web_player_url(" https://example.com/a ").is_ok());
        assert!(parse_web_player_url("http://127.0.0.1:9411/player").is_ok());
        assert!(parse_web_player_url("file:///C:/a.html").is_err());
        assert!(parse_web_player_url("javascript:alert(1)").is_err());
        assert!(parse_web_player_url("https://").is_err());
        assert!(parse_web_player_url("not a url").is_err());
    }
}
