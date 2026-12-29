//! T01 缩略图 pts/黑帧断言（真实 MF 解码）：
//! 1) 前 1 秒全黑 + 后 2 秒彩色的视频，save_thumbnail_v2 必须跳过黑首帧，取到 1s 之后的彩色帧；
//! 2) 全黑视频必须失败（不能产出黑封面）。
use hc_media::{save_thumbnail_v2, thumb_is_usable};
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn tmp_out(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hc-thumb-pts-{tag}-{}-{}",
        std::process::id(),
        hc_base::ids::now_ms()
    ));
    let _ = std::fs::create_dir_all(&d);
    d.join("thumb.jpg")
}

#[test]
fn black_first_second_then_color_picks_post_seek_frame() {
    let src = fixture("black_then_color.mp4");
    let out = tmp_out("color");
    assert!(src.exists(), "缺测试夹具 {}", src.display());
    let info = save_thumbnail_v2(&src, &out, 320).expect("应抓到后段彩色帧");
    assert!(
        info.pts_ms >= 1000,
        "取的帧 pts={}ms 必须 >= 1000ms（不能是 seek 前黑首帧）",
        info.pts_ms
    );
    assert!(
        info.used_ms >= 1000,
        "used_ms={} 必须 >= 1000",
        info.used_ms
    );
    assert!(info.width > 0 && info.height > 0 && info.width <= 320);
    assert!(out.exists() && std::fs::metadata(&out).unwrap().len() > 1024);
    assert!(
        thumb_is_usable(&out),
        "生成产物必须通过可用性检测（非黑/可解码）"
    );

    let img = image::open(&out).expect("解码产物 JPEG").to_rgb8();
    let (w, h) = img.dimensions();
    let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
    for p in img.pixels() {
        sr += p[0] as u64;
        sg += p[1] as u64;
        sb += p[2] as u64;
    }
    let n = (w * h) as u64;
    let (ar, ag, ab) = (sr / n, sg / n, sb / n);
    assert!(
        ab > 120 && ab > ar + 60 && ab > ag + 60,
        "产物必须为后段彩色画面（平均 RGB={ar},{ag},{ab}，夹具为蓝底）"
    );
    let _ = std::fs::remove_dir_all(out.parent().unwrap());
}

#[test]
fn all_black_video_returns_error_without_output() {
    let src = fixture("black_only.mp4");
    let out = tmp_out("black");
    assert!(src.exists(), "缺测试夹具 {}", src.display());
    let r = save_thumbnail_v2(&src, &out, 320);
    assert!(r.is_err(), "全黑视频必须返回错误而不是产出黑封面");
    assert!(!out.exists(), "失败时不能留下输出文件");
    let _ = std::fs::remove_dir_all(out.parent().unwrap());
}
