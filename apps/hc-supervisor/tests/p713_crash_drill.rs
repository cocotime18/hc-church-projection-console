//! P7-13 崩溃演练（真机，默认 `#[ignore]`；手动：`cargo test -p hc-supervisor --test p713_crash_drill -- --ignored --nocapture`）。
//!
//! 覆盖 08 §D 的 UI 侧两条（core 那半见 `fault_injection.rs`）：
//! - 杀 `hc-console-ui`（`Stop-Process -Force`）→ supervisor 自动拉起新 PID（目标 ≤1 s，断言放宽 5 s），
//!   core / display 不动，当前项/页仍停在崩溃前（core 未崩）；
//! - 杀 `hc-display`（投影进程）→ supervisor 自动拉起新 PID，console-ui / core 不动、core 地址不变。
//!
//! 会真实弹出控制台主窗与投影窗几秒，所以不进 `verify.ps1` 的默认 `cargo test`。

mod common;

use hc_ipc::IpcClient;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for ent in std::fs::read_dir(src).unwrap() {
        let ent = ent.unwrap();
        let p = ent.path();
        let to = dst.join(ent.file_name());
        if p.is_dir() {
            copy_dir(&p, &to);
        } else {
            std::fs::copy(&p, &to).unwrap();
        }
    }
}

fn runtime_path() -> PathBuf {
    hc_base::runtime::runtime_json_path()
}

fn read_runtime() -> Option<Value> {
    std::fs::read(runtime_path())
        .ok()
        .and_then(|r| serde_json::from_slice(&r).ok())
}

fn wait_runtime(what: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = read_runtime() {
            if pred(&v) {
                return v;
            }
        }
        if Instant::now() >= deadline {
            panic!(
                "等 runtime.json 条件超时（{what}），当前: {:?}",
                read_runtime()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn taskkill(pid: u64) {
    common::taskkill(pid as u32);
}

#[test]
#[ignore = "P7-13 真机崩溃演练：会短暂弹出控制台/投影窗口；手动 --ignored 跑"]
fn p713_kill_ui_and_display_recover() {
    let _lock = common::acquire_lock();
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    for need in [
        "hc-core-svc.exe",
        "hc-console-ui-svc.exe",
        "hc-display-svc.exe",
    ] {
        if !dir.join(need).exists() {
            eprintln!("skip: 同目录未找到 {need}（先 cargo build --workspace）");
            return;
        }
    }
    let _ = std::fs::remove_file(runtime_path());

    let tmp = std::env::temp_dir().join(format!("hc-p713-drill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    copy_dir(
        &repo_root().join("tests/fixtures/old-data"),
        &tmp.join("data"),
    );
    std::fs::write(
        tmp.join("hc.paths.json"),
        r#"{"dataRoot":"./data","fontsRoot":"./content","assetsRoot":"./assets","legacyMediaRoot":"D:/date","uiWebRoot":"./ui-web"}"#,
    )
    .unwrap();

    let token = "p713-drill-token-7";
    let mut sup = Command::new(&exe)
        .current_dir(&tmp)
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = common::KillGuard::new(sup.id());

    // 1) 首启：runtime.json 里 core / console-ui / display 都在
    let rt0 = wait_runtime("首启 console-ui + display 子进程", |v| {
        v["core_addr"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
            && v["children"]["console-ui"].as_u64().is_some()
            && v["children"]["display"].as_u64().is_some()
    });
    let addr = rt0["core_addr"].as_str().unwrap().to_string();
    let core_pid = rt0["children"]["core"].as_u64().unwrap();
    let ui_pid0 = rt0["children"]["console-ui"].as_u64().unwrap();
    let disp_pid0 = rt0["children"]["display"].as_u64().unwrap();
    assert_eq!(rt0["restarts"]["console-ui"].as_u64(), Some(0));
    assert_eq!(rt0["restarts"]["display"].as_u64(), Some(0));

    let rt = tokio::runtime::Runtime::new().unwrap();
    // 把光标挪到第 16 项第 2 页（崩溃前"当前场次/页"）
    rt.block_on(async {
        let c = IpcClient::connect(&addr, token, "drill").await.unwrap();
        let r = c
            .call("nav.goto", serde_json::json!({"item": 16, "page": 1}))
            .await
            .unwrap();
        assert_eq!(r["ok"], true, "nav.goto: {r}");
    });
    // 等 UI 稳定连上一小会儿，避免刚起就被杀测不到"稳定 UI"
    std::thread::sleep(Duration::from_millis(1200));

    // 2) 故障注入 ①：强杀 console-ui
    let t_ui = Instant::now();
    taskkill(ui_pid0);
    let rt1 = wait_runtime("console-ui 重启（新 pid & restarts>=1）", |v| {
        v["children"]["console-ui"]
            .as_u64()
            .map(|p| p != ui_pid0 && p != 0)
            .unwrap_or(false)
            && v["restarts"]["console-ui"].as_u64().unwrap_or(0) >= 1
    });
    let ui_ms = t_ui.elapsed().as_millis();
    let ui_pid1 = rt1["children"]["console-ui"].as_u64().unwrap();
    assert_ne!(ui_pid1, ui_pid0, "console-ui 应是新进程");
    assert_eq!(
        rt1["children"]["core"].as_u64(),
        Some(core_pid),
        "杀 UI 不应影响 core"
    );
    assert_eq!(
        rt1["children"]["display"].as_u64(),
        Some(disp_pid0),
        "杀 UI 不应影响 display（投影不断）"
    );
    assert_eq!(
        rt1["core_addr"].as_str(),
        Some(addr.as_str()),
        "杀 UI 不应换 core 地址"
    );
    assert!(
        ui_ms <= 5000,
        "console-ui 恢复耗时 {ui_ms} ms 应 ≤ 5 s（规格目标 ≤ 1 s）"
    );
    eprintln!("P7-13 杀 console-ui 恢复耗时 {ui_ms} ms（新 pid {ui_pid1}）");
    // UI 重启后 core 的当前项/页仍在（主窗连回后回到崩溃前）
    rt.block_on(async {
        let c = IpcClient::connect(&addr, token, "drill").await.unwrap();
        let st = c.call("state", serde_json::json!({})).await.unwrap();
        assert_eq!(st["itemIndex"], 16, "重启 UI 后当前项应保留: {st}");
        assert_eq!(st["pageIndex"], 1, "重启 UI 后当前页应保留: {st}");
    });
    std::thread::sleep(Duration::from_millis(1200));
    let rt_stable = wait_runtime("UI 重启后保持稳定", |v| {
        v["children"]["console-ui"].as_u64() == Some(ui_pid1)
            && v["restarts"]["console-ui"].as_u64() == Some(1)
    });
    assert_eq!(rt_stable["children"]["console-ui"].as_u64(), Some(ui_pid1));

    // 3) 故障注入 ②：强杀 display（投影进程）
    let t_disp = Instant::now();
    taskkill(disp_pid0);
    let rt2 = wait_runtime("display 重启（新 pid & restarts>=1）", |v| {
        v["children"]["display"]
            .as_u64()
            .map(|p| p != disp_pid0 && p != 0)
            .unwrap_or(false)
            && v["restarts"]["display"].as_u64().unwrap_or(0) >= 1
    });
    let disp_ms = t_disp.elapsed().as_millis();
    let disp_pid1 = rt2["children"]["display"].as_u64().unwrap();
    assert_ne!(disp_pid1, disp_pid0, "display 应是新进程");
    assert_eq!(
        rt2["children"]["console-ui"].as_u64(),
        Some(ui_pid1),
        "杀 display 不应影响 console-ui"
    );
    assert_eq!(
        rt2["children"]["core"].as_u64(),
        Some(core_pid),
        "杀 display 不应影响 core"
    );
    assert_eq!(
        rt2["core_addr"].as_str(),
        Some(addr.as_str()),
        "杀 display 不应换 core 地址"
    );
    assert!(
        disp_ms <= 5000,
        "display 恢复耗时 {disp_ms} ms 应 ≤ 5 s（规格目标 ≤ 1 s）"
    );
    eprintln!("P7-13 杀 hc-display 恢复耗时 {disp_ms} ms（新 pid {disp_pid1}）");
    rt.block_on(async {
        let c = IpcClient::connect(&addr, token, "drill").await.unwrap();
        let st = c.call("state", serde_json::json!({})).await.unwrap();
        assert_eq!(st["itemIndex"], 16, "display 重启后当前项应保留: {st}");
        assert_eq!(st["pageIndex"], 1, "display 重启后当前页应保留: {st}");
    });

    // 4) 清理：杀 supervisor，再按 runtime.json 把残留子进程杀掉
    let latest = read_runtime();
    let _ = sup.kill();
    let _ = sup.wait();
    if let Some(v) = latest {
        if let Some(ch) = v["children"].as_object() {
            for (_, pid) in ch {
                if let Some(pid) = pid.as_u64() {
                    taskkill(pid);
                }
            }
        }
    }
    let _ = std::fs::remove_file(runtime_path());
    let _ = std::fs::remove_dir_all(&tmp);
    guard.disarm();
}
