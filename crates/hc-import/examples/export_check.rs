//! 临时验证工具：对真实场次跑 pcast/pect 导出并打印摘要。
//! 用法：cargo run --release -p hc-import --example export_check -- <plan.json> <out_dir> <assets_dir>
use serde_json::Value;
use std::io::Read;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let plan_path = &args[1];
    let out_dir = Path::new(&args[2]);
    let assets = Path::new(&args[3]);
    std::fs::create_dir_all(out_dir).unwrap();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(plan_path).unwrap()).unwrap();
    let plan = if v.get("plan").is_some() {
        v["plan"].clone()
    } else {
        v
    };

    let t0 = std::time::Instant::now();
    let (bytes, rep) = hc_import::compat::pack_pcast(&plan, assets, "1.1.0").unwrap();
    let p1 = out_dir.join("check.pcast");
    std::fs::write(&p1, &bytes).unwrap();
    println!(
        "pcast: {} bytes, media={} mediaBytes={} missing={} ({:?})",
        bytes.len(),
        rep.media,
        rep.media_bytes,
        rep.missing,
        t0.elapsed()
    );

    let t0 = std::time::Instant::now();
    let (bytes, rep) = hc_import::compat::pack_pect_old(&plan, assets, "1.1.0").unwrap();
    let p2 = out_dir.join("check.pect");
    std::fs::write(&p2, &bytes).unwrap();
    println!(
        "pect: {} bytes, media={} mediaBytes={} missing={} ({:?})",
        bytes.len(),
        rep.media,
        rep.media_bytes,
        rep.missing,
        t0.elapsed()
    );

    let mut ar = zip::ZipArchive::new(std::fs::File::open(&p1).unwrap()).unwrap();
    let names: Vec<String> = (0..ar.len())
        .map(|i| ar.by_index(i).unwrap().name().to_string())
        .collect();
    println!("pcast entries: {}", names.len());
    for n in names.iter().take(14) {
        println!("  {n}");
    }
    let mut s = String::new();
    ar.by_name("project.json")
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    let proj: Value = serde_json::from_str(&s).unwrap();
    println!(
        "project: name={} items={} itemCount={} music={}",
        proj["name"],
        proj["list"].as_array().map(|a| a.len()).unwrap_or(0),
        proj["itemCount"],
        proj["musicList"].as_array().map(|a| a.len()).unwrap_or(0)
    );
    for (i, it) in proj["list"].as_array().unwrap().iter().enumerate() {
        let pages = it["list"].as_array().cloned().unwrap_or_default();
        let comps: usize = pages
            .iter()
            .map(|p| p["componentList"].as_array().map(|a| a.len()).unwrap_or(0))
            .sum();
        let first = pages
            .first()
            .map(|p| {
                p["componentList"]
                    .as_array()
                    .and_then(|a| a.first())
                    .map(|c| {
                        format!(
                            "{} fs={} fsPx={} font={}",
                            c["type"],
                            c["style"]["fontSize"],
                            c["style"]["fontSize"],
                            c["style"]["fontFamily"]
                        )
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        println!(
            "  item[{:2}] name={} type={} pages={} comps={} bgImg={} bgSrc={} | {}",
            i,
            it["name"],
            it["type"],
            pages.len(),
            comps,
            it["bgImg"],
            it["bgSrc"],
            first
        );
    }
    let mut s2 = String::new();
    ar.by_name("hc/extensions.json")
        .unwrap()
        .read_to_string(&mut s2)
        .unwrap();
    let side: Value = serde_json::from_str(&s2).unwrap();
    println!(
        "sidecar: schema={} mediaMap={} planItems={}",
        side["schema"],
        side["mediaMap"].as_object().map(|o| o.len()).unwrap_or(0),
        side["plan"]["items"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0)
    );
}
