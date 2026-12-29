//! P10-2：把 Media Foundation / D3D11 的导入改成延迟加载——不开视频时不把 MF 平台和显卡驱动拉进投影进程。
fn main() {
    for flag in [
        "/DELAYLOAD:mfplat.dll",
        "/DELAYLOAD:mfreadwrite.dll",
        "/DELAYLOAD:d3d11.dll",
    ] {
        println!("cargo:rustc-link-arg-bin=hc-display-svc={flag}");
    }
    println!("cargo:rustc-link-arg-bin=hc-display-svc=delayimp.lib");
}
