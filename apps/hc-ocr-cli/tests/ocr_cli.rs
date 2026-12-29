//! P9-3：hc-ocr-cli 吃旧 `ocr_words.ps1` 词框 JSON（--words 夹具）→ 输出 `{ok,title,pages,lines}`。

use serde_json::Value;
use std::process::Command;

#[test]
fn cli_words_fixture_outputs_title_and_pages() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ocr/score_words.json");
    let out = Command::new(env!("CARGO_BIN_EXE_hc-ocr-cli"))
        .args(["--words", fixture.to_str().unwrap()])
        .output()
        .expect("运行 hc-ocr-cli");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).expect("stdout 应为 JSON");
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["title"], "奇异恩典", "{v}");
    let pages = v["pages"].as_array().expect("pages 数组");
    assert!(!pages.is_empty());
    let lines: Vec<&str> = v["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x.as_str())
        .collect();
    assert!(lines.contains(&"我罪已得赦免"), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("前我失丧今被寻回")),
        "{lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("Am") || l.contains("1=G") || l.contains("制谱")),
        "{lines:?}"
    );
    assert!(pages
        .iter()
        .any(|p| p.as_array().unwrap().iter().any(|x| x == "副歌")));
    // 每页 1–4 行
    for p in pages {
        let n = p.as_array().unwrap().len();
        assert!((1..=4).contains(&n), "{p}");
    }
    // --out 写文件路径也支持
    let tmp = std::env::temp_dir().join(format!("hc-ocr-cli-out-{}.json", std::process::id()));
    let out2 = Command::new(env!("CARGO_BIN_EXE_hc-ocr-cli"))
        .args([
            "--words",
            fixture.to_str().unwrap(),
            "--out",
            tmp.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let v2: Value = serde_json::from_str(&std::fs::read_to_string(&tmp).unwrap()).unwrap();
    assert_eq!(v2["title"], "奇异恩典");
    let _ = std::fs::remove_file(tmp);
    // 参数缺失：非零退出 + {ok:false,error}
    let bad = Command::new(env!("CARGO_BIN_EXE_hc-ocr-cli"))
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let ev: Value = serde_json::from_slice(&bad.stderr).unwrap_or(Value::Null);
    assert_eq!(
        ev["ok"],
        false,
        "stderr={}",
        String::from_utf8_lossy(&bad.stderr)
    );
}
