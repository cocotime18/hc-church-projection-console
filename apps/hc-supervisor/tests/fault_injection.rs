//! P4-4 故障注入：强杀 core → supervisor 自动重启（新端口）→ 客户端重连 → state 为最近保存的 plan.json → 收到 Recovered{from_disk:true}。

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
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn taskkill(pid: u64) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[test]
fn kill_core_restarts_and_client_gets_recovered() {
    let _lock = common::acquire_lock();
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    if !dir.join("hc-core-svc.exe").exists() {
        eprintln!("skip: 同目录未找到 hc-core-svc.exe（先 cargo build --workspace）");
        return;
    }
    let _ = std::fs::remove_file(runtime_path());

    let tmp = std::env::temp_dir().join(format!("hc-fault-it-{}", std::process::id()));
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

    let token = "fault-inject-token-77";
    let mut sup = Command::new(&exe)
        .current_dir(&tmp)
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = common::KillGuard::new(sup.id());

    // 1) 首启：runtime.json 有 core_addr / pid / restarts.core = 0
    let rt0 = wait_runtime("首启 core_addr", |v| {
        v["core_addr"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    });
    let addr1 = rt0["core_addr"].as_str().unwrap().to_string();
    let pid1 = rt0["children"]["core"].as_u64().unwrap();
    assert_eq!(rt0["restarts"]["core"].as_u64(), Some(0));

    let rt = tokio::runtime::Runtime::new().unwrap();
    // 2) 改名并 saveNow 写盘（供 core 重启后核对“最近保存”）
    rt.block_on(async {
        let c = IpcClient::connect(&addr1, token, "probe").await.unwrap();
        let r = c
            .call(
                "item.rename",
                serde_json::json!({"index": 0, "name": "故障注入保存名"}),
            )
            .await
            .unwrap();
        assert_eq!(r["ok"], true, "rename: {r}");
        let r = c.call("saveNow", serde_json::json!({})).await.unwrap();
        assert_eq!(r["ok"], true, "saveNow: {r}");
        let st = c.call("state", serde_json::json!({})).await.unwrap();
        assert_eq!(st["itemName"], "故障注入保存名", "state: {st}");
        // 尚未重启的 core 不应发 Recovered（旧连接期间无事件）
    });
    let plan_text = std::fs::read_to_string(tmp.join("data").join("plan.json")).unwrap();
    assert!(
        plan_text.contains("故障注入保存名"),
        "saveNow 应把改名写进 plan.json"
    );

    // 3) 故障注入：强杀 core 进程
    taskkill(pid1);

    // 4) supervisor 应自动重启 core：新端口、新 pid、restarts.core >= 1
    let rt1 = wait_runtime("core 重启后新 core_addr", |v| {
        v["core_addr"]
            .as_str()
            .map(|s| !s.is_empty() && s != addr1)
            .unwrap_or(false)
            && v["restarts"]["core"].as_u64().unwrap_or(0) >= 1
    });
    let addr2 = rt1["core_addr"].as_str().unwrap().to_string();
    let pid2 = rt1["children"]["core"].as_u64().unwrap();
    assert_ne!(pid2, pid1, "重启后应是新 core 进程");
    assert!(rt1["restarts"]["core"].as_u64().unwrap() >= 1);

    // 5) 客户端重连（connect_with_retry）→ state 为最近保存 → 收到 Recovered{from_disk:true}
    rt.block_on(async {
        let c = IpcClient::connect_with_retry(&addr2, token, "console-ui", Duration::from_secs(5))
            .await
            .unwrap();
        let mut evs = c.subscribe();
        let st = c.call("state", serde_json::json!({})).await.unwrap();
        assert_eq!(
            st["itemName"], "故障注入保存名",
            "重启后应从磁盘恢复最近保存的 plan.json: {st}"
        );
        let ev = tokio::time::timeout(Duration::from_secs(3), evs.recv())
            .await
            .expect("重连后应收到 Recovered 事件")
            .unwrap();
        assert_eq!(ev.name, "Recovered");
        assert_eq!(ev.payload["from_disk"], true);

        // supervisor.status：通过 core-svc 读 runtime.json（含各子进程重启次数）
        let ss = c
            .call("supervisor.status", serde_json::json!({}))
            .await
            .unwrap();
        assert!(
            ss["restarts"]["core"].as_u64().unwrap_or(0) >= 1,
            "supervisor.status: {ss}"
        );
        assert_eq!(ss["core_addr"], addr2);
        assert_eq!(ss["children"]["core"].as_u64(), Some(pid2));
    });

    // 6) 清理：杀 supervisor，再按 runtime.json 把残留子进程杀掉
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
