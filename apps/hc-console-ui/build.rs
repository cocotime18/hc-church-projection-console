fn main() {
    println!("cargo:rerun-if-changed=../../console-web/dist");
    tauri_build::build()
}
