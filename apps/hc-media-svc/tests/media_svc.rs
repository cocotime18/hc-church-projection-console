//! P6-4 集成测试：真实 `hc-core-svc` + 真实 `hc-media-svc` 进程。
//!
//! 链路：core 收 `media.cmd` → 广播 `MediaCmd` → media-svc 执行 → 上报 `media.stateSet` → 测试读 `media.state`。
//! 覆盖：BGM 播放推进、duck / speaking / smart / loop 状态、**杀 media-svc → 重启 → 按 core 的 MediaState
//! 续播（曲目/位置/音量/循环/闪避）**、stop 归零、音频节目 play / stop。

use hc_ipc::IpcClient;
use serde_json::{json, Value};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

fn write_wav(path: &Path, ms: u32) {
    let rate = 48_000u32;
    let channels = 2u16;
    let frames = rate * ms / 1000;
    let data_len = frames * channels as u32 * 2;
    let mut f = File::create(path).unwrap();
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    f.write_all(&channels.to_le_bytes()).unwrap();
    f.write_all(&rate.to_le_bytes()).unwrap();
    f.write_all(&(rate * channels as u32 * 2).to_le_bytes())
        .unwrap();
    f.write_all(&(channels * 2).to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_len.to_le_bytes()).unwrap();
    f.write_all(&vec![0u8; data_len as usize]).unwrap();
}

fn approx(v: &Value, want: f64) -> bool {
    v.as_f64().is_some_and(|x| (x - want).abs() < 1e-4)
}

fn media_state(rt: &tokio::runtime::Runtime, c: &IpcClient) -> Value {
    rt.block_on(async {
        match c.call("media.state", json!({})).await {
            Ok(v) => v.get("state").cloned().unwrap_or(Value::Null),
            Err(_) => Value::Null,
        }
    })
}

fn wait_state<F: FnMut(&Value) -> bool>(
    rt: &tokio::runtime::Runtime,
    c: &IpcClient,
    timeout: Duration,
    mut pred: F,
) -> Option<Value> {
    let t = Instant::now();
    while t.elapsed() < timeout {
        let st = media_state(rt, c);
        if pred(&st) {
            return Some(st);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn send_cmd(rt: &tokio::runtime::Runtime, c: &IpcClient, target: &str, action: &str, args: Value) {
    let r = rt.block_on(async {
        c.call(
            "media.cmd",
            json!({"target": target, "action": action, "args": args}),
        )
        .await
    });
    assert!(
        r.is_ok(),
        "media.cmd {target}.{action} 应成功: {:?}",
        r.err()
    );
}

fn spawn_media(exe: &Path, addr: &str, token: &str, cwd: &Path, err_name: &str) -> Child {
    let err = File::create(cwd.join(err_name)).unwrap();
    Command::new(exe)
        .current_dir(cwd)
        .args(["--core", addr, "--token", token])
        .env("HC_DISABLE_MIC", "1") // 集成测试不依赖真实麦克风（生产默认开启）
        .stdout(Stdio::null())
        .stderr(Stdio::from(err))
        .spawn()
        .unwrap()
}

#[test]
fn media_svc_plays_ducks_reports_and_recovers_after_kill() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-media-svc"));
    let dir = exe.parent().unwrap().to_path_buf();
    let core_exe = dir.join("hc-core-svc.exe");
    if !core_exe.exists() {
        eprintln!("skip: 同目录未找到 hc-core-svc.exe（先 cargo build --workspace）");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("hc-media-it-{}", std::process::id()));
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
    let long_wav = tmp.join("long.wav");
    let short_wav = tmp.join("short.wav");
    write_wav(&long_wav, 12_000);
    write_wav(&short_wav, 1_500);

    let token = "media-it-token-64";
    let mut core = Command::new(&core_exe)
        .current_dir(&tmp)
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = core.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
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
    let addr = format!("127.0.0.1:{port}");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let c = rt
        .block_on(async { IpcClient::connect(&addr, token, "probe").await })
        .unwrap();
    let long_s = long_wav.to_string_lossy().to_string();

    // 1) 起第一个 media-svc：初始状态上报（无曲目、默认音量 0.8、duckLevel 70）
    let mut media = spawn_media(&exe, &addr, token, &tmp, "media1.err");
    let init = wait_state(&rt, &c, Duration::from_secs(8), |s| {
        s.is_object() && s["target"] == "none" && approx(&s["bgm"]["volume"], 0.8)
    });
    let init = init.unwrap_or_else(|| {
        panic!(
            "8s 内未见 media-svc 初始 MediaState：{:?}\nstderr={}",
            media_state(&rt, &c),
            std::fs::read_to_string(tmp.join("media1.err")).unwrap_or_default()
        )
    });
    assert!(approx(&init["bgm"]["duck_level"], 70.0));
    assert_eq!(init["playing"], false);

    // 2) bgm.play {path, loop:false, volume:0.5} → 播放推进
    send_cmd(
        &rt,
        &c,
        "bgm",
        "play",
        json!({"path": long_s, "loop": false, "volume": 0.5}),
    );
    let st = wait_state(&rt, &c, Duration::from_secs(6), |s| {
        s["bgm"]["playing"] == true && s["bgm"]["position_ms"].as_i64().unwrap_or(0) >= 300
    })
    .unwrap_or_else(|| {
        panic!(
            "bgm 未开播/未推进：{:?}\nstderr={}",
            media_state(&rt, &c),
            std::fs::read_to_string(tmp.join("media1.err")).unwrap_or_default()
        )
    });
    assert_eq!(st["target"], "bgm");
    assert_eq!(st["title"], "long");
    assert!((st["bgm"]["volume"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    assert_eq!(st["bgm"]["loop"], false);
    assert_eq!(st["bgm"]["ducked"], false);

    // 3) duck(30) + smart(duck) + speaking(true) + loop(true) → 闪避：有效音量 min(0.5, 0.30)=0.30
    send_cmd(&rt, &c, "bgm", "duck", json!({"level": 30}));
    send_cmd(&rt, &c, "bgm", "smart", json!({"mode": "duck"}));
    send_cmd(&rt, &c, "bgm", "speaking", json!({"speaking": true}));
    send_cmd(&rt, &c, "bgm", "loop", json!({"on": true}));
    let st = wait_state(&rt, &c, Duration::from_secs(3), |s| {
        s["bgm"]["ducked"] == true
            && s["bgm"]["loop"] == true
            && (s["bgm"]["effective_volume"].as_f64().unwrap_or(1.0) - 0.3).abs() < 0.01
    })
    .unwrap_or_else(|| panic!("闪避状态未上报：{:?}", media_state(&rt, &c)));
    assert_eq!(st["ducked"], true);
    assert!(approx(&st["bgm"]["duck_level"], 30.0));
    assert_eq!(st["bgm"]["speaking"], true);
    assert_eq!(st["bgm"]["smart_mode"], "duck");
    assert!((st["bgm"]["effective_volume"].as_f64().unwrap() - 0.3).abs() < 1e-6);
    // 2026-12-25：智能模式 + 音乐在播时，麦克风状态要上报（测试环境 HC_DISABLE_MIC=1 → unavailable，不能假装监听中）
    assert_eq!(st["bgm"]["mic"], "unavailable");
    assert_eq!(st["bgm"]["holding"], false);

    // 4) 播到 ≥3s 后杀 media-svc：core 的 MediaState 停在最后上报值
    let st = wait_state(&rt, &c, Duration::from_secs(8), |s| {
        s["bgm"]["playing"] == true && s["bgm"]["position_ms"].as_i64().unwrap_or(0) >= 3000
    })
    .expect("bgm 应播到 3s");
    let pos_before = st["bgm"]["position_ms"].as_i64().unwrap();
    media.kill().unwrap();
    let _ = media.wait();

    // 5) 重新拉起第二个 media-svc：启动时按 media.state 恢复（曲目/位置/音量/循环/闪避）
    let mut media2 = spawn_media(&exe, &addr, token, &tmp, "media2.err");
    let resumed = wait_state(&rt, &c, Duration::from_secs(10), |s| {
        s["bgm"]["playing"] == true && s["bgm"]["position_ms"].as_i64() != Some(pos_before)
    });
    let resumed = resumed.unwrap_or_else(|| {
        panic!(
            "重启后 media-svc 未恢复播放（pos_before={pos_before}）：{:?}\nstderr={}",
            media_state(&rt, &c),
            std::fs::read_to_string(tmp.join("media2.err")).unwrap_or_default()
        )
    });
    let pos_after = resumed["bgm"]["position_ms"].as_i64().unwrap();
    assert!(
        pos_after >= pos_before - 150 && pos_after <= pos_before + 2500,
        "应按位置续播（≤1s 容差）：pos_before={pos_before} pos_after={pos_after}"
    );
    assert_eq!(resumed["bgm"]["path"], json!(long_s));
    assert_eq!(resumed["title"], "long");
    assert!(
        (resumed["bgm"]["volume"].as_f64().unwrap() - 0.5).abs() < 1e-6,
        "音量恢复"
    );
    assert_eq!(resumed["bgm"]["loop"], true, "循环恢复");
    assert!(
        approx(&resumed["bgm"]["duck_level"], 30.0),
        "duckLevel 恢复"
    );
    assert_eq!(resumed["bgm"]["speaking"], true, "讲话状态恢复");
    assert_eq!(resumed["bgm"]["smart_mode"], "duck", "闪避模式恢复");
    assert_eq!(resumed["bgm"]["ducked"], true, "闪避恢复");
    assert!((resumed["bgm"]["effective_volume"].as_f64().unwrap() - 0.3).abs() < 1e-6);
    // 继续推进（不是停在恢复值）
    let st = wait_state(&rt, &c, Duration::from_secs(4), |s| {
        s["bgm"]["position_ms"].as_i64().unwrap_or(0) >= pos_before + 400
    });
    assert!(st.is_some(), "恢复后应继续播放推进");

    // 5b) 智能暂停：讲话中自动挂起暂停（holding=true / playing=false），停话后保持停止不自动恢复（2026-12-28 要求）
    send_cmd(&rt, &c, "bgm", "smart", json!({"mode": "pause"}));
    let held = wait_state(&rt, &c, Duration::from_secs(3), |s| {
        s["bgm"]["smart_mode"] == "pause"
            && s["bgm"]["holding"] == true
            && s["bgm"]["playing"] == false
    })
    .unwrap_or_else(|| panic!("智能暂停讲话中未挂起：{:?}", media_state(&rt, &c)));
    assert_eq!(
        held["bgm"]["mic"], "unavailable",
        "挂起时仍需保留麦克风监听状态"
    );
    send_cmd(&rt, &c, "bgm", "speaking", json!({"speaking": false}));
    let stopped = wait_state(&rt, &c, Duration::from_secs(3), |s| {
        s["bgm"]["speaking"] == false && s["bgm"]["holding"] == true && s["bgm"]["playing"] == false
    })
    .unwrap_or_else(|| panic!("停话后应保持停止：{:?}", media_state(&rt, &c)));
    assert_eq!(
        stopped["bgm"]["smart_mode"], "pause",
        "停话后仍处于智能暂停挂起状态"
    );
    // 手动 play 才恢复播放并清挂起
    send_cmd(&rt, &c, "bgm", "play", json!({}));
    let resumed2 = wait_state(&rt, &c, Duration::from_secs(4), |s| {
        s["bgm"]["holding"] == false && s["bgm"]["playing"] == true
    })
    .unwrap_or_else(|| panic!("手动播放后未恢复播放：{:?}", media_state(&rt, &c)));
    assert_eq!(resumed2["bgm"]["smart_mode"], "pause");

    // 6) bgm.stop → 停住且位置归零
    send_cmd(&rt, &c, "bgm", "stop", json!({}));
    let st = wait_state(&rt, &c, Duration::from_secs(4), |s| {
        s["bgm"]["playing"] == false && s["bgm"]["position_ms"] == 0
    })
    .unwrap_or_else(|| panic!("bgm.stop 后应停住并归零：{:?}", media_state(&rt, &c)));
    assert_eq!(st["bgm"]["playing"], false);
    assert_eq!(st["bgm"]["position_ms"], 0);
    assert_eq!(st["bgm"]["holding"], false);
    assert_eq!(
        st["bgm"]["mic"], "off",
        "音乐停播且未挂起时释放麦克风监听状态"
    );

    // 7) 音频节目：audio.play{short.wav, loop:true, volume:0.6} → 出声并上报；audio.stop → 清空
    let short_s = short_wav.to_string_lossy().to_string();
    send_cmd(
        &rt,
        &c,
        "audio",
        "play",
        json!({"path": short_s, "loop": true, "volume": 0.6}),
    );
    let st = wait_state(&rt, &c, Duration::from_secs(6), |s| {
        s["audio"]["playing"] == true && s["target"] == "audio"
    })
    .unwrap_or_else(|| {
        panic!(
            "音频节目未开播：{:?}\nstderr={}",
            media_state(&rt, &c),
            std::fs::read_to_string(tmp.join("media2.err")).unwrap_or_default()
        )
    });
    assert_eq!(st["audio"]["title"], "short");
    assert!((st["audio"]["volume"].as_f64().unwrap() - 0.6).abs() < 1e-6);
    assert_eq!(st["audio"]["loop"], true);
    assert_eq!(st["title"], "short");
    let st = wait_state(&rt, &c, Duration::from_secs(4), |s| {
        s["audio"]["position_ms"].as_i64().unwrap_or(0) >= 200
    });
    assert!(st.is_some(), "音频节目位置应推进");

    send_cmd(&rt, &c, "audio", "stop", json!({}));
    let st = wait_state(&rt, &c, Duration::from_secs(3), |s| s["audio"].is_null());
    assert!(
        st.is_some(),
        "audio.stop 后 audio 应为 null：{:?}",
        media_state(&rt, &c)
    );
    assert_eq!(st.unwrap()["playing"], false);

    let _ = media2.kill();
    let _ = media2.wait();
    let _ = core.kill();
    let _ = core.wait();
    let _ = std::fs::remove_dir_all(&tmp);
}
