//! P5 集成测试：起真实 `hc-core-svc` → 起 `hc-display-svc --offscreen out.bmp` → 校验 BMP 帧已渲染。

use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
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

#[test]
fn display_offscreen_renders_snapshot_to_bmp() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-display-svc"));
    let dir = exe.parent().unwrap().to_path_buf();
    let core_exe = dir.join("hc-core-svc.exe");
    if !core_exe.exists() {
        eprintln!("skip: 同目录未找到 hc-core-svc.exe（先 cargo build --workspace）");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("hc-display-it-{}", std::process::id()));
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

    let token = "display-it-token-55";
    let mut core = Command::new(&core_exe)
        .current_dir(&tmp)
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = core.stdout.take().unwrap();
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
        .expect("core-svc 未输出 READY");
    let port: u16 = first
        .strip_prefix("READY ")
        .unwrap_or_else(|| panic!("首行应为 READY <port>，实际: {first}"))
        .trim()
        .parse()
        .unwrap();
    assert!(port > 0);

    // 直接验证 display.snapshot 命令可用
    let rt = tokio::runtime::Runtime::new().unwrap();
    let snap_ok = rt.block_on(async {
        let c = hc_ipc::IpcClient::connect(&format!("127.0.0.1:{port}"), token, "probe")
            .await
            .unwrap();
        let s: Value = c
            .call("display.snapshot", serde_json::json!({}))
            .await
            .unwrap();
        s["plan"]["items"].is_array()
            && s["itemIndex"].is_number()
            && s["settings"].is_object()
            && s["settings"]["bgSound"].is_object()
            && s["settings"]["duckLevel"].is_number()
    });
    assert!(
        snap_ok,
        "display.snapshot 应返回 plan + 光标 + settings（P6-5）"
    );

    let out = tmp.join("frame.bmp");
    let mut disp = Command::new(&exe)
        .args([
            "--core",
            &format!("127.0.0.1:{port}"),
            "--token",
            token,
            "--offscreen",
            &out.to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    let status = loop {
        if let Some(st) = disp.try_wait().unwrap() {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = disp.kill();
            let _ = core.kill();
            panic!("display-svc --offscreen 超时未退出");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = core.kill();
    let _ = core.wait();
    assert!(
        status.success(),
        "display-svc 离屏渲染应成功退出: {status:?}"
    );

    let bmp = std::fs::read(&out).expect("应生成 frame.bmp");
    assert_eq!(&bmp[0..2], b"BM");
    assert_eq!(bmp.len(), 54 + 640 * 360 * 3, "应为 640×360 24 位 BMP");
    let lit = bmp[54..].iter().filter(|&&b| b > 24).count();
    assert!(lit > 500, "渲染结果不应是整张纯黑（亮像素 {lit}）");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// P5-10：离屏模式下把第 0 项换成真实视频节目（assets/bg.mp4），应等首帧解码注入后出图——
/// 整页被视频帧铺满（亮像素远多于纯文字页）。
#[test]
fn display_offscreen_injects_video_item_frame() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-display-svc"));
    let dir = exe.parent().unwrap().to_path_buf();
    let core_exe = dir.join("hc-core-svc.exe");
    if !core_exe.exists() {
        eprintln!("skip: 同目录未找到 hc-core-svc.exe（先 cargo build --workspace）");
        return;
    }
    let mp4 = repo_root().join("assets/bg.mp4");
    if !mp4.is_file() {
        eprintln!("skip: optional local video fixture assets/bg.mp4 not present");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("hc-display-video-it-{}", std::process::id()));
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
    // 改 plan.json：把旧数据里的视频项（type=video）挪到第 0 项，src 指向真实的 assets/bg.mp4
    let plan_path = tmp.join("data/plan.json");
    let mut plan: Value = serde_json::from_slice(&std::fs::read(&plan_path).unwrap()).unwrap();
    let items = plan["items"].as_array_mut().expect("plan.items");
    let vi = items
        .iter()
        .position(|it| it["type"] == "video")
        .expect("旧数据里应有 video 项");
    let mut video = items.remove(vi);
    video["src"] = Value::String(mp4.to_string_lossy().to_string());
    video["bg"] = Value::String(String::new());
    video["name"] = Value::String("投影视频测试".into());
    items.insert(0, video);
    std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();

    let token = "display-video-it-token-56";
    let mut core = Command::new(&core_exe)
        .current_dir(&tmp)
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = core.stdout.take().unwrap();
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
        .expect("core-svc 未输出 READY");
    let port: u16 = first
        .strip_prefix("READY ")
        .unwrap_or_else(|| panic!("首行应为 READY <port>，实际: {first}"))
        .trim()
        .parse()
        .unwrap();

    let out = tmp.join("video-frame.bmp");
    let mut disp = Command::new(&exe)
        .args([
            "--core",
            &format!("127.0.0.1:{port}"),
            "--token",
            token,
            "--offscreen",
            &out.to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(st) = disp.try_wait().unwrap() {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = disp.kill();
            let _ = core.kill();
            panic!("display-svc --offscreen（视频帧注入）超时未退出");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = core.kill();
    let _ = core.wait();
    assert!(status.success(), "离屏视频注入应成功退出: {status:?}");
    let bmp = std::fs::read(&out).expect("应生成 video-frame.bmp");
    assert_eq!(&bmp[0..2], b"BM");
    assert_eq!(bmp.len(), 54 + 640 * 360 * 3);
    // 视频帧 contain 铺满 640×360（16:9 源恰好满屏）：亮像素应远多于纯文字页（>500）
    let lit = bmp[54..].iter().filter(|&&b| b > 24).count();
    let total = 640 * 360 * 3;
    assert!(
        lit > total / 10,
        "注入视频帧后画面应有大面積非黑（亮字节 {lit}/{total}）"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}
