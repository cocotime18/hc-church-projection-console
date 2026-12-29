//! hc-console-ui-svc.exe：控制台窗口进程（v1.1 W2：Tauri 2 宿主 + core IPC 桥）。
//! 参数：`--core <addr> --token <hex>`（缺省读会话目录下 `runtime.json`，路径解析见 `hc_base::session`）。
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
            "{} {} (hc-console-ui-svc)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    hc_base::watch::spawn_guards_from_env();
    if let Ok(p) = hc_base::paths::Paths::discover() {
        let _ = hc_base::log::init("ui", &p.logs_dir, hc_base::log::Level::Info);
    }
    let core = arg_value("--core");
    let token = arg_value("--token");
    if let Err(e) = hc_console_ui::run(core, token) {
        eprintln!("hc-console-ui-svc: {e}");
        std::process::exit(1);
    }
    // 正常关闭主窗：若在 supervisor 下运行，写退出请求让 supervisor 清理全部子进程
    hc_base::watch::request_supervisor_quit();
}
