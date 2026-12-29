//! P8-2 第三刀：hc-prompter-svc 真进程入口冒烟——离屏渲一帧 BMP（用真实提词器夹具），且不碰主投影/稿件文件。

use std::path::PathBuf;
use std::process::Command;

#[test]
fn prompter_screen_entry_renders_offscreen_bmp_from_real_fixture() {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("hc-prompter-entry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    // 真实提词器夹具属于本地私有数据，不在公开仓库中；缺失时跳过本冒烟测试。
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let fixture_files = [
        "prompter-script.json",
        "prompter-independent.json",
        "prompter-state.json",
    ];
    if !fixture_files.iter().all(|f| src.join(f).is_file()) {
        eprintln!("skip: optional local prompter fixture not present in data/");
        return;
    }
    for f in fixture_files {
        std::fs::copy(src.join(f), data.join(f)).unwrap();
    }
    let script_before = std::fs::read(data.join("prompter-script.json")).unwrap();
    let state_before = std::fs::read(data.join("prompter-state.json")).unwrap();
    let out = dir.join("shot.bmp");
    let st = Command::new(env!("CARGO_BIN_EXE_hc-prompter-svc"))
        .args([
            "--data",
            data.to_str().unwrap(),
            "--offscreen",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success(), "离屏出图应退出 0: {st:?}");
    let bytes = std::fs::read(&out).expect("应写出 BMP");
    assert_eq!(&bytes[0..2], b"BM", "应是 BMP 文件头");
    assert!(bytes.len() > 20_000, "BMP 不应是空图: {} 字节", bytes.len());
    // 只读稿子/主投影状态：一个字节都没动
    assert_eq!(
        std::fs::read(data.join("prompter-script.json")).unwrap(),
        script_before
    );
    assert_eq!(
        std::fs::read(data.join("prompter-state.json")).unwrap(),
        state_before
    );

    // --version 可用
    let v = Command::new(env!("CARGO_BIN_EXE_hc-prompter-svc"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(v.status.success());
    assert!(String::from_utf8_lossy(&v.stdout).contains("hc-prompter-svc"));
    let _ = std::fs::remove_dir_all(&dir);
}
