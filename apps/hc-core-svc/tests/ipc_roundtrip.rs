//! P4-2 集成测试：真实启动 `hc-core-svc` 进程 → 读 stdout `READY <port>` → 用 `IpcClient` 走真实 TCP 环回调用。

use hc_ipc::IpcClient;
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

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

#[test]
fn core_svc_ready_state_dispatch_and_broadcast() {
    let tmp = std::env::temp_dir().join(format!("hc-core-svc-it-{}", std::process::id()));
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

    let token = "it-token-abc123";
    let mut child = Command::new(env!("CARGO_BIN_EXE_hc-core-svc"))
        .current_dir(&tmp)
        .args(["--token", token])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut line = String::new();
        while r.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
            let _ = tx.send(line.trim().to_string());
            line.clear();
        }
    });
    let first = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("core-svc 未在 15s 内输出 READY");
    let port: u16 = first
        .strip_prefix("READY ")
        .unwrap_or_else(|| panic!("首行应为 `READY <port>`，实际: {first}"))
        .trim()
        .parse()
        .unwrap();
    let addr = format!("127.0.0.1:{port}");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let ok = rt.block_on(async {
        // 1) 错 token 被拒（E_AUTH）
        let bad = IpcClient::connect(&addr, "wrong-token", "probe").await;
        assert!(bad.is_err(), "错 token 应被拒");
        assert_eq!(bad.unwrap_err().code, "E_AUTH");

        // 2) 正确 token 建连
        let c = IpcClient::connect(&addr, token, "probe").await.unwrap();
        let mut evs = c.subscribe();

        // 3) state 全量快照
        let state = c.call("state", json!({})).await.unwrap();
        assert!(state.is_object(), "state 应为对象: {state}");

        // 4) 真实命令：nav.itemNext → 回包 + 广播 CursorChanged/StageDoc
        let r = c.call("nav.itemNext", json!({})).await.unwrap();
        assert_eq!(r["ok"], true);
        let mut got: Vec<String> = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && got.len() < 2 {
            match tokio::time::timeout(Duration::from_millis(400), evs.recv()).await {
                Ok(Ok(ev)) => got.push(ev.name),
                _ => break,
            }
        }
        assert!(
            got.iter().any(|n| n == "CursorChanged"),
            "应广播 CursorChanged，实际 {got:?}"
        );
        assert!(
            got.iter().any(|n| n == "StageDoc"),
            "应广播 StageDoc，实际 {got:?}"
        );

        // 5) 未知命令 → E_NOT_FOUND；缺参数 → E_INVALID
        let e = c.call("no.such.cmd", json!({})).await.unwrap_err();
        assert_eq!(e.code, "E_NOT_FOUND");
        let e = c
            .call("item.rename", json!({"index": 0}))
            .await
            .unwrap_err();
        assert_eq!(e.code, "E_INVALID");

        // 6) 变更后再取 state 仍正常
        let state2 = c.call("state", json!({})).await.unwrap();
        assert!(state2.is_object());
        // 7) P8-5：core 把提词器状态写到 data/prompter-state.json（LAN 服务 state_view 读它）
        let ptext = std::fs::read_to_string(tmp.join("data").join("prompter-state.json"))
            .expect("应写出 data/prompter-state.json");
        let pstate: serde_json::Value = serde_json::from_str(&ptext).unwrap();
        assert_eq!(pstate["itemIndex"], state2["itemIndex"]);
        assert_eq!(pstate["itemName"], state2["itemName"]);
        assert_eq!(pstate["itemType"], state2["itemType"]);
        assert_eq!(pstate["pageIndex"], state2["pageIndex"]);
        assert!(pstate["pageTotal"].as_i64().unwrap_or(0) >= 1);
        assert_eq!(pstate["currentAtItem"], pstate["itemIndex"]);
        assert!(pstate["updated"].as_str().unwrap().ends_with('Z'));
        assert!(pstate["currentText"].is_string());
        // 8) P8-5 第二刀：core 同时推 data/live-state.json（stage.v1 信封，电视端兜底页用）
        let ltext = std::fs::read_to_string(tmp.join("data").join("live-state.json"))
            .expect("应写出 data/live-state.json");
        let lstate: serde_json::Value = serde_json::from_str(&ltext).unwrap();
        let env = &lstate["payload"];
        assert_eq!(env["protocol"], "stage.v1");
        assert!(env["seq"].as_i64().unwrap_or(0) > 0);
        assert_eq!(env["itemIndex"], state2["itemIndex"]);
        assert_eq!(env["itemName"], state2["itemName"]);
        assert_eq!(env["payload"]["itemIndex"], state2["itemIndex"]);
        assert_eq!(env["payload"]["meta"], state2["itemName"]);
        assert_eq!(env["payload"]["cls"], "layer mid-pos");
        assert!(env["updated"].is_null());
        assert!(lstate["updated"].as_str().unwrap().ends_with('Z'));
        true
    });

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(ok);
}
