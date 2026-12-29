//! hc-prompter.exe：HDMI 第二外接显示器「提词屏」窗口（P8-2 第三刀）。
//! 与主投影窗 `hc-display-svc` 完全独立：不订阅 `DisplayCmd`、不读 plan / 主投影光标，只读 `data/prompter-*.json`；
//! 窗口内翻页只写 `prompter-independent.json`（与 LAN 页共用同一份提词稿与翻页进度）。
//! 参数：`--root <dir>`（缺省 `Paths::discover()`）或 `--data <data 目录>`；`--monitor <序号>`（默认 0）；`--windowed`（默认全屏铺满所选显示器）；`--offscreen <out.bmp>`（离屏一帧，测试用）；`--version`。
#![forbid(unsafe_code)]

use hc_display::prompter::{run_screen, ScreenOpts};
use std::path::PathBuf;

fn arg_value(flag: &str) -> Option<String> {
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == flag {
            return it.next();
        }
    }
    None
}

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!(
            "{} {} (hc-prompter-svc)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    let data_dir = if let Some(d) = arg_value("--data") {
        PathBuf::from(d)
    } else {
        let root = arg_value("--root")
            .map(PathBuf::from)
            .or_else(|| hc_base::paths::Paths::discover().ok().map(|p| p.root))
            .unwrap_or_else(|| PathBuf::from("."));
        root.join("data")
    };
    let monitor = arg_value("--monitor")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let fullscreen = arg_value("--windowed").is_none();
    let offscreen = arg_value("--offscreen").map(PathBuf::from);
    let headless = offscreen.is_some();
    let opts = ScreenOpts {
        data_dir: data_dir.clone(),
        monitor,
        fullscreen,
        offscreen,
    };
    if !headless {
        println!(
            "PROMPTER READY monitor={monitor} fullscreen={fullscreen} data={}",
            data_dir.display()
        );
    }
    match run_screen(opts) {
        Ok(()) => {
            // 用过 D2D/WIC 后正常 return 退出偶发卡在 ExitProcess（同 hc-display）：硬退出
            hc_display::hard_exit(0);
        }
        Err(e) => {
            eprintln!("hc-prompter-svc: {e}");
            hc_display::hard_exit(1);
        }
    }
}
