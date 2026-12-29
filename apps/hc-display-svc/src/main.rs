//! hc-display.exe：投影窗口进程（P5 首版：连 core → 拉快照 → hc-stage Direct2D 直画 Win32 窗口）。
//! 参数：`--core <addr> --token <hex>`（缺省读 `%TEMP%/hc-console/runtime.json`）；`--offscreen <out.bmp>` 离屏渲一帧（测试用）。
#![forbid(unsafe_code)]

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
            "{} {} (hc-display-svc)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    hc_base::watch::spawn_guards_from_env();
    let core = arg_value("--core");
    let token = arg_value("--token");
    let offscreen = arg_value("--offscreen").map(std::path::PathBuf::from);
    let headless = offscreen.is_some();
    if let Err(e) = hc_display::run(core, token, offscreen) {
        eprintln!("hc-display-svc: {e}");
        std::process::exit(1);
    }
    if headless {
        // 无窗口模式：写完 BMP 直接结束进程（后台 IPC 线程随进程回收）
        std::process::exit(0);
    }
}
