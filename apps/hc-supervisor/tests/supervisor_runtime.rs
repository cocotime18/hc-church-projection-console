//! P4-3 集成测试：真实启动 `hc-supervisor` → 等 runtime.json → 通过 IPC 调 core `state` → 到期退出后子进程被清理。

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

#[test]
fn supervisor_boots_core_writes_runtime_and_cleans_up() {
    let _lock = common::acquire_lock();
    // 依赖同目录下由工作区构建出来的 hc-core-svc.exe（cargo test --workspace / verify 会一起构建）
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    if !dir.join("hc-core-svc.exe").exists() {
        eprintln!("skip: 同目录未找到 hc-core-svc.exe（先 cargo build --workspace）");
        return;
    }
    let _ = std::fs::remove_file(runtime_path());

    let tmp = std::env::temp_dir().join(format!("hc-supervisor-it-{}", std::process::id()));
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

    let token = "sup-it-token-9f3a";
    let mut sup = Command::new(&exe)
        .current_dir(&tmp)
        .args([
            "--token",
            token,
            "--root",
            &tmp.to_string_lossy(),
            "--exit-after-ms",
            "2600",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = common::KillGuard::new(sup.id());

    // 1) 等 runtime.json 出现且 core_addr 非空
    let deadline = Instant::now() + Duration::from_secs(12);
    let rt_json: Value = loop {
        if let Ok(raw) = std::fs::read(runtime_path()) {
            if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                if v["core_addr"]
                    .as_str()
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
                {
                    break v;
                }
            }
        }
        assert!(Instant::now() < deadline, "等 runtime.json 超时");
        std::thread::sleep(Duration::from_millis(100));
    };
    let core_addr = rt_json["core_addr"].as_str().unwrap().to_string();
    assert!(core_addr.starts_with("127.0.0.1:"), "core_addr={core_addr}");
    assert_eq!(rt_json["token"].as_str(), Some(token));
    assert!(
        rt_json["children"]["core"].as_u64().is_some(),
        "runtime.json 应含 core pid: {rt_json}"
    );
    assert_eq!(rt_json["supervisor_pid"].as_u64(), Some(sup.id() as u64));

    // 2) 通过 IPC 连 core：错 token 拒、对 token 能取 state
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let bad = IpcClient::connect(&core_addr, "wrong", "probe")
            .await
            .unwrap_err();
        assert_eq!(bad.code, "E_AUTH");
        let c = IpcClient::connect(&core_addr, token, "probe")
            .await
            .unwrap();
        let state = c.call("state", serde_json::json!({})).await.unwrap();
        assert!(state.is_object(), "state 应为对象");
    });

    // 3) 等 supervisor 到期退出
    let deadline = Instant::now() + Duration::from_secs(12);
    let status = loop {
        if let Some(st) = sup.try_wait().unwrap() {
            break st;
        }
        assert!(
            Instant::now() < deadline,
            "supervisor 未在 exit-after-ms 后退出"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "supervisor 应正常退出: {status:?}");

    // 4) 退出后 core 子进程应已被清理（端口连不上）
    let mut cleaned = false;
    for _ in 0..20 {
        if std::net::TcpStream::connect(&core_addr).is_err() {
            cleaned = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(cleaned, "supervisor 退出后 core 端口仍可连：子进程没清理");
    assert!(!runtime_path().exists(), "退出应删除 runtime.json");

    // 5) 监督日志有内容
    let log = std::fs::read_to_string(tmp.join("logs").join("supervisor.log")).unwrap_or_default();
    assert!(
        log.contains("core-svc READY"),
        "supervisor.log 应记录 core READY: {log}"
    );
    assert!(log.contains("退出"), "supervisor.log 应记录退出");

    let _ = std::fs::remove_dir_all(&tmp);
    guard.disarm();
}
