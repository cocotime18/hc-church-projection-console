//! hc-service.exe：局域网服务进程（P8-2 第二刀：提词器 LAN 9780 真入口可跑；本地 API 7780 / 来宾 9764 后续刀接）
//! 规格：docs/01-施工图.md P8-2/P8-6；接线见 docs/03-模块接口.md §1.11。
#![forbid(unsafe_code)]

use hc_service::lan::{local_ip, now_iso, write_json_atomic, LAN_PORT};
use hc_service::{
    start_api, start_guest, start_lan_pair_handle, ApiCtx, CoreLink, GuestConfig, LanConfig,
    LanHandle, API_PORT, GUEST_PORT,
};
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::time::Duration;

fn arg_val(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// P8-6 第二刀：连 core（role `service`）订阅事件，经 [`LanHandle`] 推到局域网（WS display/prompter、SSE buildState）。
/// core 重启/断线每 800 ms 重连；没给 `--core/--token`（独立跑 LAN 演练）时不起这条任务，LAN 照常服务。
async fn core_event_loop(core: String, token: String, lan: LanHandle, link: CoreLink) {
    let mut first = true;
    loop {
        hc_base::watch::beat();
        let (addr, tok) = if first {
            first = false;
            (core.clone(), token.clone())
        } else {
            // B1：core 重启会换端口 → 重连时读 runtime.json（失败回退启动地址）
            let (c, t) = (core.clone(), token.clone());
            tokio::task::spawn_blocking(move || {
                hc_base::runtime::resolve_reconnect_target(Some(c), Some(t))
            })
            .await
            .unwrap_or_default()
        };
        if addr.is_empty() || tok.is_empty() {
            tokio::time::sleep(Duration::from_millis(300)).await;
            continue;
        }
        match hc_ipc::IpcClient::connect_with_retry(
            &addr,
            &tok,
            "service",
            Duration::from_millis(800),
        )
        .await
        {
            Ok(cli) => {
                println!("[lan] 已连 core {addr}，订阅事件做推送");
                // P8-1 第一刀：同一条连接也给本地 API 7780 转发 Req 用（IpcClient 是 Arc 克隆，多路复用）
                *link.write().await = Some(cli.clone());
                let mut rx = cli.subscribe();
                // 连上先补推一次当前盘面（core 可能在 service 重启期间换过页/节目单）
                lan.on_core_event("Recovered", &serde_json::json!({}));
                let mut tick = tokio::time::interval(Duration::from_millis(300));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        ev = rx.recv() => match ev {
                            Ok(ev) => lan.on_core_event(&ev.name, &ev.payload),
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                                eprintln!("[lan] core 事件积压丢 {n} 条，补推一次当前状态");
                                lan.on_core_event("Recovered", &serde_json::json!({}));
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        },
                        _ = tick.tick() => {
                            hc_base::watch::beat();
                            // IpcClient 读任务断线只置 connected=false，events sender 仍被 link 持有，rx.recv() 不会自动 Closed
                            if !cli.is_connected() {
                                break;
                            }
                        },
                    }
                }
                eprintln!("[lan] core 事件通道断开，准备重连");
            }
            Err(e) => eprintln!("[lan] 连 core 失败（稍后重试）: {e}"),
        }
        *link.write().await = None;
        hc_base::watch::beat();
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!(
            "{} {} (hc-service-svc)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    hc_base::watch::spawn_guards_from_env();
    let explicit_root = arg_val(&args, "--root").map(PathBuf::from);
    let discovered = hc_base::paths::Paths::discover().ok();
    let root = explicit_root
        .clone()
        .or_else(|| discovered.as_ref().map(|p| p.root.clone()))
        .unwrap_or_else(|| PathBuf::from("."));
    let bind: IpAddr = arg_val(&args, "--bind")
        .and_then(|s| s.parse().ok())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    // 端口：--port 优先，其次环境变量 HC_LAN_PORT（supervisor 不传 --port，演练/多实例靠它避让），否则默认 9780
    let port: u16 = arg_val(&args, "--port")
        .or_else(|| std::env::var("HC_LAN_PORT").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(LAN_PORT);
    // 外网入口端口（旧版 9382 / P4）：只挂投递与只读；`--external-port N` 或环境变量 HC_EXTERNAL_PORT，0/缺省=关闭
    let ext_port: u16 = arg_val(&args, "--external-port")
        .or_else(|| std::env::var("HC_EXTERNAL_PORT").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // 本地 API 端口（P8-1 第一刀）：`--api-port` 或环境变量 `HC_API_PORT`，0=系统临时端口（测试），缺省 7780
    let api_port: u16 = arg_val(&args, "--api-port")
        .or_else(|| std::env::var("HC_API_PORT").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(API_PORT);
    // P8-3 第一刀：来宾 HTTPS 服务端口（`--guest-port` / env `HC_GUEST_PORT`；0=不起，缺省 9764）
    let guest_port: u16 = arg_val(&args, "--guest-port")
        .or_else(|| std::env::var("HC_GUEST_PORT").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(GUEST_PORT);
    // 事件订阅目标：supervisor 起客户端子进程时总带 `--core <addr> --token <hex>`（独立跑 LAN 演练时不带 → 不连 core）
    let core_target: Option<(String, String)> =
        match (arg_val(&args, "--core"), arg_val(&args, "--token")) {
            (Some(a), Some(t)) if !a.is_empty() && !t.is_empty() => Some((a, t)),
            _ => None,
        };
    // 数据目录：没显式传 `--root` 时以 hc.paths.json 的 dataRoot 为准（与 core/display/console-ui 一致）。
    // 以前固定用 root/data：从 dist 目录启动时 root=dist\HC投影控制台v1.1，会读到 dist\...\data 旧副本，
    // 导致 LAN 提词页/手机页/收件箱全读旧数据（提词器小窗卡在旧页不跟随）。
    let data_dir = match (&explicit_root, discovered.as_ref()) {
        (None, Some(p)) => p.data_root.clone(),
        _ => root.join("data"),
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[lan] 创建运行时失败: {e}");
            std::process::exit(2);
        }
    };
    let core_link: CoreLink = std::sync::Arc::new(tokio::sync::RwLock::new(None));
    rt.block_on(async move {
        let cfg = LanConfig {
            bind,
            port,
            data_dir: data_dir.clone(),
        };
        match start_lan_pair_handle(cfg, ext_port).await {
            Ok((addr, ext_addr, handle, lan_handle)) => {
                // P8-6 第三刀：LAN 写路径（/api/step、/api/goto）与本地 API 共用同一个 CoreLink 转 core
                lan_handle.attach_core(core_link.clone());
                if let Some((core, token)) = core_target {
                    tokio::spawn(core_event_loop(core, token, lan_handle, core_link.clone()));
                }
                // P8-1 第一刀：本地可编程接口 127.0.0.1:7780（/api/call 转发 core；起不来只报错，不影响 LAN）
                {
                    let api_ctx = ApiCtx {
                        data_dir: data_dir.clone(),
                        port: api_port,
                        core: core_link.clone(),
                    };
                    tokio::spawn(async move {
                        match start_api(api_ctx, api_port).await {
                            Ok((api_addr, _api_handle)) => {
                                println!("API READY {api_addr}");
                                println!(
                                    "[api] 本地编程接口: http://{api_addr}/api/call（帮助 http://{api_addr}/api/help）"
                                );
                            }
                            Err(e) => eprintln!("[api] 本地 API 启动失败（LAN 照常）: {e}"),
                        }
                    });
                }
                // P8-3 第一刀：来宾 HTTPS 9764（自签证书；缺 guest/display 令牌或端口被占只报错，不影响 LAN）
                if guest_port > 0 {
                    let gcfg = GuestConfig {
                        data_dir: data_dir.clone(),
                        bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                        port: guest_port,
                        gateway_port: addr.port(),
                    };
                    let gip = local_ip().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
                    tokio::spawn(async move {
                        match start_guest(gcfg).await {
                            Ok((ga, _g_handle)) => {
                                println!("GUEST READY https://{gip}:{}/guest", ga.port());
                            }
                            Err(e) => eprintln!("[guest] 来宾服务未启动（LAN 照常）: {e}"),
                        }
                    });
                }
                let ip = local_ip().unwrap_or(addr.ip());
                let url = format!("http://{ip}:{}/prompter", addr.port());
                let ext_info = match ext_addr {
                    Some(ea) => serde_json::json!({
                        "port": ea.port(),
                        "url": format!("http://{ip}:{}/", ea.port()),
                    }),
                    None => serde_json::Value::Null,
                };
                let info = serde_json::json!({
                    "port": addr.port(),
                    "host": ip.to_string(),
                    "url": url,
                    "external": ext_info,
                    "pid": std::process::id(),
                    "at": now_iso(),
                });
                if let Err(e) = write_json_atomic(&data_dir.join("lan.json"), &info) {
                    eprintln!("[lan] 写 lan.json 失败: {e}");
                }
                println!("LAN READY {addr}");
                if let Some(ea) = ext_addr {
                    println!("EXTERNAL READY {ea}");
                    println!(
                        "[lan] 外网入口（仅投递+只读，内网穿透指向这里）: http://{ip}:{}/",
                        ea.port()
                    );
                }
                println!("[lan] 电视/手机提词器地址: {url}");
                println!("[lan] 数据目录: {}", data_dir.display());
                // serve 正常情况下不会返回；返回即监听器出错，退出让 supervisor 拉起
                if let Err(e) = handle.await {
                    eprintln!("[lan] 服务任务异常: {e}");
                    std::process::exit(3);
                }
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("另一个提词服务") {
                    eprintln!("[lan] {msg}");
                    std::process::exit(4);
                }
                eprintln!("[lan] 绑定 {bind}:{port} 失败: {msg}");
                std::process::exit(2);
            }
        }
    });
}
