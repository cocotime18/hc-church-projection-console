//! W7c：旧版导出 —— 新版 `.pcast`（新版工程包 zip）与旧版 `.pect`（`pc-console-pect` v2 容器）。
//!
//! 移植自 6.3：`tools/pcast_map.js`（`planToProject` / `deriveComponent` / `textPages` / `poemPages` /
//! `videoPage` / `songPage` / `defaultSongTemplate`）、`tools/pcast_format.js`（manifest / `media/<kind>/<sha256(路径)>`）、
//! `tools/pcast_pack.js`（`hc/extensions.json` sidecar）、`tools/pect_pack.js`（`packPlan` + index）。
//! 纯 std + serde_json + zip；sha1/sha256 自带实现（不引新依赖）。

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const W: f64 = 1920.0;
const H: f64 = 1080.0;
const PX_X: f64 = W / 100.0;
const PX_Y: f64 = H / 100.0;

const IMAGE_EXT: &[&str] = &[
    "bmp", "gif", "jfif", "jpe", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp",
];
const VIDEO_EXT: &[&str] = &[
    "avi", "flv", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "webm", "wmv",
];
const AUDIO_EXT: &[&str] = &["aac", "flac", "m4a", "mp3", "oga", "ogg", "wav", "wma"];
/// 旧版媒体总表（pcast_format.js MEDIA_EXT_RE）
const PCAST_MEDIA_EXT: &[&str] = &[
    "bmp", "gif", "jfif", "jpe", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp", "avi", "flv",
    "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "webm", "wmv", "aac", "flac", "m4a", "mp3", "oga",
    "ogg", "wav", "wma",
];
/// 旧版 .pect packPlan 认的媒体扩展（pect_pack.js MEDIA_EXT）
const PECT_MEDIA_EXT: &[&str] = &[
    "mp4", "webm", "mov", "m4v", "mkv", "avi", "jpg", "jpeg", "png", "webp", "gif", "bmp", "mp3",
    "wav", "m4a", "aac", "ogg", "wmv", "flv",
];

// ---------- 小工具 ----------

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn ext_of(s: &str) -> String {
    let base = s.rsplit(['/', '\\']).next().unwrap_or(s);
    match base.rfind('.') {
        Some(i) if i + 1 < base.len() => base[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn s_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(x)) => x.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// `str(v, d)`：null/缺失 → d（字符串）；否则同 `s_of`。
fn sd(v: Option<&Value>, d: &str) -> String {
    match v {
        None | Some(Value::Null) => d.to_string(),
        other => s_of(other),
    }
}

fn nv(v: Option<&Value>, d: f64) -> f64 {
    match v {
        Some(Value::Number(x)) => x.as_f64().unwrap_or(d),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .unwrap_or(d),
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => d,
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(x)) => x.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        _ => true,
    }
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn jnum(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 9e15 {
        Value::from(x as i64)
    } else {
        Value::from(x)
    }
}

fn is_abs_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\'))
        || s.starts_with('/')
        || s.starts_with('\\')
}

fn is_video_path(s: &str) -> bool {
    VIDEO_EXT.contains(&ext_of(s).as_str())
}
fn is_image_path(s: &str) -> bool {
    IMAGE_EXT.contains(&ext_of(s).as_str())
}

fn is_pcast_media(s: &str) -> bool {
    PCAST_MEDIA_EXT.contains(&ext_of(s).as_str())
}
fn is_pect_media(s: &str) -> bool {
    PECT_MEDIA_EXT.contains(&ext_of(s).as_str())
}

/// 便携包改写路径用：任一种媒体扩展都算。
pub fn is_media_file(s: &str) -> bool {
    is_pcast_media(s) || is_pect_media(s)
}

// ---------- 时间格式（不引 chrono） ----------

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn ymd_hms(ms: i64, off_hours: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms / 1000 + off_hours * 3600;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

fn iso_utc(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = ymd_hms(ms, 0);
    format!(
        "{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{:03}Z",
        ms.rem_euclid(1000)
    )
}

fn local_dt(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = ymd_hms(ms, 8);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

// ---------- sha1 / sha256（纯 Rust） ----------

fn sha1_compress(h: &mut [u32; 5], chunk: &[u8]) {
    let mut w = [0u32; 80];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
    for (i, wi) in w.iter().enumerate() {
        let (f, k) = match i {
            0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
            20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
            _ => (b ^ c ^ d, 0xCA62C1D6),
        };
        let tmp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(*wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = tmp;
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
}

/// 流式 sha1（便携包给大视频按内容去重用）。
pub struct Sha1 {
    h: [u32; 5],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

impl Default for Sha1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha1 {
    pub fn new() -> Self {
        Sha1 {
            h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            buf: [0u8; 64],
            buf_len: 0,
            total: 0,
        }
    }
    pub fn update(&mut self, mut data: &[u8]) {
        self.total += data.len() as u64;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let b = self.buf;
                sha1_compress(&mut self.h, &b);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            sha1_compress(&mut self.h, &data[..64]);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }
    pub fn finish(mut self) -> String {
        let bits = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        self.h.iter().map(|x| format!("{x:08x}")).collect()
    }
}

/// 按文件流算 sha1（1MB 缓冲，不整文件读进内存）。
pub fn sha1_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut s = Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        s.update(&buf[..n]);
    }
    Ok(s.finish())
}

pub fn sha1_hex(data: &[u8]) -> String {
    let mut s = Sha1::new();
    s.update(data);
    s.finish()
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bits = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// ---------- 旧版 .pcast：媒体条目名 ----------

/// 旧版规则：sha256( resolve(源路径).replace(\\, '/').toLowerCase() ) —— 哈希的是路径不是字节。
fn path_hash_norm(p: &str) -> String {
    let s = p.replace('\\', "/");
    let b = s.as_bytes();
    let has_drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    let abs = s.starts_with('/') || has_drive;
    let mut parts: Vec<&str> = Vec::new();
    for seg in s.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    let joined = parts.join("/");
    let out = if abs && !has_drive {
        format!("/{joined}")
    } else {
        joined
    };
    out.to_lowercase()
}

/// 素材 → 包内条目名：`media/<videos|audio|images>/<sha256(path)><ext小写>`；不是媒体返回 None。
pub fn pcast_entry_name(p: &str) -> Option<String> {
    let ext = ext_of(p);
    let kind = if VIDEO_EXT.contains(&ext.as_str()) {
        "videos"
    } else if AUDIO_EXT.contains(&ext.as_str()) {
        "audio"
    } else if IMAGE_EXT.contains(&ext.as_str()) {
        "images"
    } else {
        return None;
    };
    Some(format!(
        "media/{}/{}{}",
        kind,
        sha256_hex(path_hash_norm(p).as_bytes()),
        if ext.is_empty() {
            String::new()
        } else {
            format!(".{ext}")
        }
    ))
}

// ---------- 旧版 .pcast：plan → project ----------

struct PcastCtx<'a> {
    assets_root: &'a Path,
    used: BTreeMap<String, PathBuf>,
    missing: usize,
    /// false：`.pcast` 的 `media/<kind>/<sha256(路径)>.<ext>` 条目名；
    /// true：旧版 `.pect` 的 zip 根目录平铺文件名（`f0001.jpg`…，旧版工程包 index 直接引用根目录文件名）。
    flat: bool,
}

impl PcastCtx<'_> {
    fn rewrite(&mut self, v: &str) -> String {
        if v.is_empty() {
            return String::new();
        }
        if self.flat {
            return self.rewrite_flat(v);
        }
        let low = v.to_ascii_lowercase();
        if low.starts_with("media/") {
            return v.to_string();
        }
        if !is_abs_path(v) && is_pcast_media(v) {
            let rel = v.replace('\\', "/");
            let abs = self.assets_root.join(rel.trim_start_matches("./"));
            if abs.is_file() {
                let abs_s = abs.to_string_lossy().replace('\\', "/");
                if let Some(entry) = pcast_entry_name(&abs_s) {
                    self.used.insert(entry.clone(), abs);
                    return entry;
                }
            }
            return v.to_string();
        }
        if !is_abs_path(v) || !is_pcast_media(v) {
            return v.to_string();
        }
        if let Some(entry) = pcast_entry_name(v) {
            let p = PathBuf::from(v.replace('\\', "/"));
            if p.is_file() {
                self.used.insert(entry.clone(), p);
                return entry;
            }
            self.missing += 1;
            return entry;
        }
        v.to_string()
    }

    /// 旧版 `.pect`：所有素材平铺到 zip 根目录，名称 `f0001.<ext>`（按首次出现顺序）。
    /// 已经分配过的平铺名（二次经过 `plan_to_project` 时）原样返回，避免重复入包。
    fn rewrite_flat(&mut self, v: &str) -> String {
        if !v.contains('/') && !v.contains('\\') && self.used.contains_key(v) {
            return v.to_string();
        }
        let ext = ext_of(v);
        if ext.is_empty() || !is_pcast_media(v) {
            return v.to_string();
        }
        let p = if is_abs_path(v) {
            PathBuf::from(v.replace('\\', "/"))
        } else {
            self.assets_root
                .join(v.replace('\\', "/").trim_start_matches("./"))
        };
        if !p.is_file() {
            if is_abs_path(v) {
                self.missing += 1;
            }
            return v.to_string();
        }
        if let Some((name, _)) = self.used.iter().find(|(_, q)| q.as_path() == p.as_path()) {
            return name.clone();
        }
        let name = format!("f{:04}.{}", self.used.len() + 1, ext);
        self.used.insert(name.clone(), p);
        name
    }

    fn walk(&mut self, v: &Value) -> Value {
        match v {
            Value::Array(a) => Value::Array(a.iter().map(|x| self.walk(x)).collect()),
            Value::Object(o) => {
                let mut m = Map::new();
                for (k, x) in o {
                    m.insert(k.clone(), self.walk(x));
                }
                Value::Object(m)
            }
            Value::String(s) => Value::String(self.rewrite(s)),
            other => other.clone(),
        }
    }
}

fn font_of(v: Option<&Value>) -> String {
    let raw = sd(v, "Microsoft YaHei");
    let first = raw.split(',').next().unwrap_or("");
    let cleaned: String = first
        .chars()
        .filter(|c| !matches!(c, '\\' | '\'' | '"'))
        .collect();
    let t = cleaned.trim().to_string();
    if t.is_empty() {
        "Microsoft YaHei".into()
    } else {
        t
    }
}

fn text_to_html(text: &str) -> String {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }
    text.split('\n')
        .map(|ln| {
            if ln.is_empty() {
                "<div><br></div>".to_string()
            } else {
                format!("<div>{}</div>", esc(ln))
            }
        })
        .collect::<Vec<_>>()
        .join("")
}

fn fmt_clock(secs: f64) -> String {
    let s = secs.max(0.0).round() as i64;
    let m = s / 60;
    let r = s % 60;
    format!("{:02}:{:02}", m, r)
}

/// deriveComponent：HC block → 旧版 component。
fn derive_component(b: &Value, seq: i64, id_base: i64) -> Option<Value> {
    let o = b.as_object()?;
    let g = |k: &str| o.get(k);
    let left = r2(nv(g("x"), 0.0) * PX_X);
    let top = r2(nv(g("y"), 0.0) * PX_Y);
    let width = r2(nv(g("w"), 80.0) * PX_X);
    let height = r2(nv(g("h"), 0.0) * PX_Y);
    let cy = id_base + seq;
    let rotate = nv(g("rotate"), 0.0);
    let ty = s_of(g("type"));

    if ty == "img" {
        return Some(json!({
            "id": cy,
            "alias": "",
            "type": "image",
            "style": { "left": jnum(left), "top": jnum(top), "width": jnum(width), "height": jnum(height), "rotate": jnum(rotate), "border": 0, "borderColor": "" },
            "src": s_of(g("src")),
            "originalWidth": -1,
            "originalHeight": -1,
            "hasGetImageSize": false,
            "width": jnum(width),
            "height": jnum(height),
            "zIndex": nv(g("z"), 0.0),
            "fixedHW": false
        }));
    }
    if ty == "shape" {
        let shape_s = s_of(g("shape")).to_ascii_lowercase();
        let ellipse =
            shape_s.contains("ellipse") || shape_s.contains("round") || shape_s.contains("circle");
        let fill = s_of(g("fill"));
        let border = nv(g("border"), 0.0);
        return Some(json!({
            "id": cy, "alias": "", "type": if ellipse { "round" } else { "rectangle" },
            "style": {
                "left": jnum(left), "top": jnum(top), "width": jnum(width), "height": jnum(height), "rotate": jnum(rotate),
                "border": jnum(border),
                "borderColor": s_of(g("borderColor")),
                "backgroundColor": fill,
                "backgroundColorTransparency": if fill.is_empty() { 0.0 } else { nv(g("fillA"), 1.0).clamp(0.0, 1.0) },
                "borderTransparency": if border > 0.0 { nv(g("borderA"), 1.0).clamp(0.0, 1.0) } else { 0.0 },
                "borderRadius": jnum(if ellipse { nv(g("radius"), 50.0) } else { nv(g("radius"), 0.0) })
            },
            "src": "",
            "originalWidth": -1,
            "originalHeight": -1,
            "zIndex": nv(g("z"), 0.0),
            "fixedHW": false
        }));
    }
    if ty == "video" {
        let meta = o.get("meta").cloned().unwrap_or(Value::Null);
        let mk = |k: &str| meta.get(k);
        return Some(json!({
            "id": cy, "alias": "", "type": "video",
            "style": { "left": jnum(left), "top": jnum(top), "width": jnum(width), "height": jnum(height), "rotate": jnum(rotate), "border": 0, "borderColor": "" },
            "src": s_of(g("src")),
            "name": s_of(mk("name")),
            "img": s_of(mk("img")),
            "originalWidth": jnum(nv(mk("originalWidth"), -1.0)),
            "originalHeight": jnum(nv(mk("originalHeight"), -1.0)),
            "hasGetImageSize": match mk("hasGetImageSize") { None | Some(Value::Null) => Value::Bool(false), Some(v) => v.clone() },
            "width": jnum(nv(mk("width"), 100.0)),
            "height": jnum(nv(mk("height"), 100.0)),
            "fitToStage": truthy(mk("fitToStage")),
            "zIndex": nv(g("z"), 0.0),
            "fixedHW": false
        }));
    }
    if ty == "clock" || ty == "timer" || ty == "countdown" {
        let txt = if ty == "timer" || ty == "countdown" {
            let t = s_of(g("text"));
            if !t.is_empty() {
                t
            } else {
                let secs = nv(g("timerSecs"), 600.0)
                    - ((now_ms() as f64 - nv(g("timerStart"), now_ms() as f64)) / 1000.0).floor();
                fmt_clock(secs)
            }
        } else {
            let t = s_of(g("text"));
            if t.is_empty() {
                "00:00".to_string()
            } else {
                t
            }
        };
        return Some(json!({
            "id": cy, "alias": "", "type": "time",
            "style": {
                "left": jnum(left), "top": jnum(top), "width": jnum(width), "height": jnum(height), "rotate": jnum(rotate),
                "color": s_of(g("color")),
                "lineHeight": jnum(nv(g("lh"), 1.0)),
                "fontSize": (nv(g("fs"), 3.0) * PX_X).round() as i64,
                "fontBold": if truthy(g("bold")) { "bold" } else { "" },
                "fontFamily": format!("{},arial", font_of(g("font"))),
                "fontColor": sd(g("color"), "#FFFFFF"),
                "fontStroke": s_of(g("shadow"))
            },
            "text": txt,
            "scale": 1,
            "fixedTime": false,
            "isRound": false,
            "src": "",
            "zIndex": nv(g("z"), 0.0),
            "fixedHW": false
        }));
    }

    // text（含未知类型兜底）
    let align = s_of(g("align"));
    let align_v = if matches!(align.as_str(), "left" | "center" | "justify" | "right") {
        align
    } else {
        "center".to_string()
    };
    Some(json!({
        "id": cy, "alias": "", "type": "text",
        "style": {
            "left": jnum(left), "top": jnum(top), "width": jnum(width), "height": jnum(height), "rotate": jnum(rotate),
            "color": "",
            "lineHeight": jnum(nv(g("lh"), 1.2)),
            "fontSize": (nv(g("fs"), 3.0) * PX_X).round() as i64,
            "temporaryHeight": jnum(height),
            "textAlign": align_v,
            "verticalAlign": s_of(g("valign")),
            "fontFamily": format!("{},arial", font_of(g("font"))),
            "fontColor": s_of(g("color")),
            "fontBold": if truthy(g("bold")) { "bold" } else { "" },
            "fontStroke": s_of(g("shadow"))
        },
        "zIndex": nv(g("z"), 0.0),
        "fixedHW": false,
        "islive": false,
        "text": text_to_html(&s_of(g("text"))),
        "writingMode": "horizontal",
        "scale": 1,
        "textCategory": 0,
        "isViewEdited": false,
        "src": ""
    }))
}

/// 一页的内部形状（text_pages / poem_pages / video_page 共用）。
struct Pg {
    blocks: Vec<Value>,
    verse: String,
    is_song_name: bool,
    bg_img: String,
    bg_src: String,
    bg_color: String,
}

fn jstr(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn default_text_block(it: &Value, text: &str) -> Value {
    let st = it.get("style").cloned().unwrap_or(Value::Null);
    let g = |k: &str| st.get(k);
    let mut pos_x = nv(g("posX"), 0.0);
    if pos_x == 0.0 {
        pos_x = 4.0;
    }
    let scale = nv(g("scale"), 1.0);
    json!({
        "type": "text", "text": text,
        "x": pos_x, "y": nv(g("posY"), 70.0), "w": 92, "h": 0,
        "fs": scale * 5.0,
        "color": sd(g("color"), "#ffffff"),
        "align": sd(g("align"), "center"),
        "valign": "",
        "lh": nv(g("lineHeight"), 1.36),
        "bold": truthy(g("bold")),
        "font": sd(g("font"), "Microsoft YaHei"),
        "shadow": "", "rotate": 0, "z": 1
    })
}

fn text_pages(it: &Value, now: i64) -> Vec<Pg> {
    let arr = |k: &str| {
        it.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let blocks_arr = arr("pageTextBlocks");
    let lines_arr = arr("lines");
    let bgs = arr("pageBgs");
    let thumbs = arr("pageBgThumbs");
    let colors = arr("pageBgColors");
    let n = blocks_arr.len().max(lines_arr.len()).max(bgs.len());
    let _ = now;
    let mut out = Vec::new();
    for i in 0..n {
        let mut blocks: Vec<Value> = match blocks_arr.get(i) {
            Some(Value::Array(a)) if !a.is_empty() => a.clone(),
            _ => Vec::new(),
        };
        let line = jstr(lines_arr.get(i));
        if blocks.is_empty() && !line.trim().is_empty() {
            blocks.push(default_text_block(it, &line));
        }
        let bgv_raw = jstr(bgs.get(i));
        let bg_v = if is_video_path(&bgv_raw) {
            bgv_raw.clone()
        } else {
            String::new()
        };
        let thumb = jstr(thumbs.get(i));
        let bg_img = if !thumb.is_empty() {
            thumb
        } else if is_image_path(&bgv_raw) {
            bgv_raw.clone()
        } else {
            String::new()
        };
        out.push(Pg {
            blocks,
            verse: String::new(),
            is_song_name: false,
            bg_img,
            bg_src: bg_v,
            bg_color: jstr(colors.get(i)),
        });
    }
    out
}

fn poem_pages(it: &Value) -> Vec<Pg> {
    let arr = |k: &str| {
        it.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let blocks_arr = arr("pageTextBlocks");
    let bgs = arr("pageBgs");
    let thumbs = arr("pageBgThumbs");
    let colors = arr("pageBgColors");
    let mut out = Vec::new();
    if !blocks_arr.is_empty() {
        let secs = arr("sections");
        for i in 0..blocks_arr.len() {
            let blocks = match blocks_arr.get(i) {
                Some(Value::Array(a)) => a.clone(),
                _ => Vec::new(),
            };
            let mut verse = String::new();
            if i >= 1 {
                if let Some(sec) = secs.get(i - 1) {
                    if let Some(ls) = sec.get("lines").and_then(Value::as_array) {
                        verse = ls
                            .iter()
                            .map(|x| s_of(Some(x)))
                            .collect::<Vec<_>>()
                            .join("\n");
                    }
                }
            }
            let bgv_raw = jstr(bgs.get(i));
            let bg_v = if is_video_path(&bgv_raw) {
                bgv_raw.clone()
            } else {
                String::new()
            };
            let thumb = jstr(thumbs.get(i));
            let bg_img = if !thumb.is_empty() {
                thumb
            } else if is_image_path(&bgv_raw) {
                bgv_raw.clone()
            } else {
                String::new()
            };
            out.push(Pg {
                blocks,
                verse,
                is_song_name: i == 0,
                bg_img,
                bg_src: bg_v,
                bg_color: jstr(colors.get(i)),
            });
        }
        return out;
    }
    // HC 原生歌曲：歌名页 + 每段一页
    let bg = jstr(it.get("bg"));
    let bg_src = if is_video_path(&bg) {
        bg.clone()
    } else {
        String::new()
    };
    let bg_img = if is_image_path(&bg) {
        bg.clone()
    } else {
        jstr(it.get("bgThumb"))
    };
    let name = s_of(it.get("name"));
    let title_st = it.get("titleStyle").cloned().unwrap_or(Value::Null);
    out.push(Pg {
        blocks: vec![json!({
            "type": "text", "text": name,
            "x": 9, "y": 32, "w": 82, "h": 26,
            "fs": nv(title_st.get("scale"), 1.0) * 8.0,
            "color": sd(title_st.get("color"), "#ffffff"),
            "align": "center", "valign": "middle", "lh": 1.2, "bold": true,
            "font": sd(title_st.get("font"), "Microsoft YaHei"),
            "shadow": "", "rotate": 0, "z": 1
        })],
        verse: name.clone(),
        is_song_name: true,
        bg_img: bg_img.clone(),
        bg_src: bg_src.clone(),
        bg_color: jstr(it.get("bgColor")),
    });
    let st = it.get("style").cloned().unwrap_or(Value::Null);
    for sec in arr("sections") {
        let verse = match sec.get("lines").and_then(Value::as_array) {
            Some(ls) => ls
                .iter()
                .map(|x| s_of(Some(x)))
                .collect::<Vec<_>>()
                .join("\n"),
            None => String::new(),
        };
        out.push(Pg {
            blocks: vec![json!({
                "type": "text", "text": "",
                "x": 4, "y": 12, "w": 92, "h": 76,
                "fs": nv(st.get("scale"), 1.0) * 6.0,
                "color": sd(st.get("color"), "#ffffff"),
                "align": "center", "valign": "middle",
                "lh": nv(st.get("lineHeight"), 1.36),
                "bold": truthy(st.get("bold")),
                "font": sd(st.get("font"), "Microsoft YaHei"),
                "shadow": "", "rotate": 0, "z": 1
            })],
            verse,
            is_song_name: false,
            bg_img: bg_img.clone(),
            bg_src: bg_src.clone(),
            bg_color: jstr(it.get("bgColor")),
        });
    }
    out
}

fn video_page(it: &Value) -> Pg {
    let src = jstr(it.get("src"));
    let img = jstr(it.get("bgThumb"));
    Pg {
        blocks: vec![json!({
            "type": "video", "src": src, "x": 0, "y": 0, "w": 100, "h": 100, "rotate": 0, "z": 1,
            "meta": { "img": img, "name": s_of(it.get("name")), "fitToStage": true, "originalWidth": -1, "originalHeight": -1, "width": 100, "height": 100 }
        })],
        verse: String::new(),
        is_song_name: false,
        bg_img: if is_image_path(&img) {
            img.clone()
        } else {
            String::new()
        },
        bg_src: if is_video_path(&src) {
            src.clone()
        } else {
            String::new()
        },
        bg_color: s_of(it.get("bgColor")),
    }
}

fn song_text_style(text_category: i64) -> Value {
    json!({
        "left": 28.8, "top": 162, "width": 1862.4, "height": 756, "rotate": 0,
        "color": "", "lineHeight": -1, "fontSize": -1, "temporaryHeight": 0, "singleLine": 0,
        "stroke": "", "fontFamily": "", "fontBold": "", "fontColor": "", "fontStroke": "",
        "textAlign": "center", "verticalAlign": "middle", "textCategory": text_category
    })
}

fn song_template_component(id: i64, text_category: i64) -> Value {
    json!({
        "id": id, "alias": "", "type": "text", "style": song_text_style(text_category),
        "zIndex": 1, "fixedHW": true, "islive": false, "text": "",
        "writingMode": "horizontal", "scale": 1, "textCategory": text_category, "isViewEdited": false, "src": ""
    })
}

fn default_song_template(seed: i64) -> Value {
    let id = seed;
    let comp_id = id + 1;
    let page = |pid: i64, order: i64, tc: i64| {
        json!({
            "id": pid, "order": order, "verse": "", "autoSwitchTime": 0, "content": "", "mark": "",
            "componentList": [song_template_component(comp_id, tc)],
            "templateWidth": 1920, "templateHeight": 1080
        })
    };
    json!({
        "id": id, "name": "默认诗歌", "type": 3,
        "bgImg": "", "bgSrc": "", "bgColor": "#162C33", "isDefault": 1,
        "list": [page(id, 0, 1), page(id + 2, 1, 2)]
    })
}

fn song_page(pg: &Pg, pi: usize, name: &str, ctx: &mut PcastCtx) -> Value {
    let verse = if !pg.verse.is_empty() {
        pg.verse.clone()
    } else if pi == 0 {
        name.to_string()
    } else {
        String::new()
    };
    let mut o = json!({
        "id": format!("verse{pi}"), "order": pi, "verse": verse,
        "autoSwitchTime": 0, "content": "", "mark": ""
    });
    if pi == 0 {
        o["isSongName"] = Value::Bool(true);
    }
    if !pg.bg_img.is_empty() {
        let x = ctx.rewrite(&pg.bg_img);
        o["bgImg"] = Value::String(x);
    }
    if !pg.bg_src.is_empty() {
        let x = ctx.rewrite(&pg.bg_src);
        o["bgSrc"] = Value::String(x);
    }
    if !pg.bg_color.is_empty() {
        o["bgColor"] = Value::String(pg.bg_color.clone());
    }
    o
}

/// planToProject（v1.1 的 plan 没有 `_pcast`/`_pm` 元数据 → 只走 raw=false 的推导分支）。
fn plan_to_project(plan2: &Value, ctx: &mut PcastCtx) -> Value {
    let now = now_ms();
    let src_items = plan2
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let updated_time = {
        let u = s_of(plan2.get("updated"));
        if u.is_empty() {
            local_dt(now)
        } else {
            u
        }
    };
    let mut comp_seq: i64 = 0;
    let id_base = now;
    let mut list: Vec<Value> = Vec::new();
    for (ii, it) in src_items.iter().enumerate() {
        let itype = s_of(it.get("type"));
        let type_num: i64 = match itype.as_str() {
            "poem" => 1,
            "bible" => 2,
            "video" | "audio" => 3,
            _ => 0,
        };
        let mut pages: Vec<Pg> = if itype == "poem" {
            poem_pages(it)
        } else if itype == "video" {
            vec![video_page(it)]
        } else if itype == "audio" {
            vec![Pg {
                blocks: vec![],
                verse: String::new(),
                is_song_name: false,
                bg_img: String::new(),
                bg_src: String::new(),
                bg_color: String::new(),
            }]
        } else {
            text_pages(it, now)
        };
        if pages.is_empty() {
            pages.push(Pg {
                blocks: vec![],
                verse: String::new(),
                is_song_name: false,
                bg_img: String::new(),
                bg_src: String::new(),
                bg_color: String::new(),
            });
        }
        let item_name = s_of(it.get("name"));
        let is_song = type_num == 1;
        let mut out_pages: Vec<Value> = Vec::new();
        if is_song {
            for (pi, pg) in pages.iter().enumerate() {
                out_pages.push(song_page(pg, pi, &item_name, ctx));
            }
        } else {
            for (pi, pg) in pages.iter().enumerate() {
                let mut comps: Vec<Value> = Vec::new();
                for b in &pg.blocks {
                    if let Some(c) = derive_component(b, comp_seq, id_base) {
                        comps.push(c);
                    }
                    comp_seq += 1;
                }
                let mut o = Map::new();
                o.insert("id".into(), Value::from(now + pi as i64));
                o.insert("order".into(), Value::from(pi as i64));
                o.insert("autoSwitchTime".into(), Value::from(0));
                o.insert("content".into(), Value::from(""));
                o.insert("mark".into(), Value::from(""));
                if !comps.is_empty() {
                    o.insert("componentList".into(), Value::Array(comps));
                }
                if !pg.bg_img.is_empty() {
                    let x = ctx.rewrite(&pg.bg_img);
                    o.insert("bgImg".into(), Value::String(x));
                }
                if !pg.bg_src.is_empty() {
                    let x = ctx.rewrite(&pg.bg_src);
                    o.insert("bgSrc".into(), Value::String(x));
                }
                if !pg.bg_color.is_empty() {
                    o.insert("bgColor".into(), Value::String(pg.bg_color.clone()));
                }
                if !pg.verse.is_empty() {
                    o.insert("verse".into(), Value::String(pg.verse.clone()));
                }
                if pg.is_song_name {
                    o.insert("isSongName".into(), Value::Bool(true));
                }
                out_pages.push(Value::Object(o));
            }
        }
        let bg_raw = s_of(it.get("bg"));
        let bg_is_video = is_video_path(&bg_raw);
        let bg_thumb = s_of(it.get("bgThumb"));
        let item_bg_img_src = if !bg_thumb.is_empty() {
            bg_thumb
        } else if !bg_is_video {
            bg_raw.clone()
        } else {
            String::new()
        };
        let item_bg_img = ctx.rewrite(&item_bg_img_src);
        let item_bg_src = if bg_is_video {
            ctx.rewrite(&bg_raw)
        } else {
            String::new()
        };
        let template_content = if type_num == 1 {
            default_song_template(now + ((ii as i64) + 1) * 8)
        } else {
            json!({})
        };
        list.push(json!({
            "order": ii as i64,
            "num": ii as i64,
            "id": now + ii as i64,
            "name": if item_name.is_empty() { "未命名".to_string() } else { item_name },
            "type": type_num,
            "bgImg": item_bg_img,
            "bgSrc": item_bg_src,
            "bgColor": s_of(it.get("bgColor")),
            "isDefault": 1,
            "lyricType": 0,
            "tagId": -1,
            "coverImage": "",
            "templateContent": template_content,
            "isAni": 0,
            "autoSwitchTime": 0,
            "aniCycle": true,
            "liveType": 1,
            "systemId": 0,
            "songId": 0,
            "songAlbumId": 0,
            "songIsEdited": false,
            "isTextDisplayed": 1,
            "list": out_pages,
            "liveList": []
        }));
    }

    // 背景音乐列表
    let music_src = plan2
        .get("musicList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut music_list: Vec<Value> = Vec::new();
    for (i, m) in music_src.iter().enumerate() {
        let src0 = s_of(m.get("src"));
        let src = ctx.rewrite(&src0);
        if src.is_empty() {
            continue;
        }
        let title_raw = s_of(m.get("title"));
        let title = if !title_raw.is_empty() {
            title_raw
        } else {
            let n2 = s_of(m.get("name"));
            if !n2.is_empty() {
                n2
            } else {
                format!("音乐 {}", i + 1)
            }
        };
        music_list.push(json!({
            "order": jnum(nv(m.get("order"), i as f64)),
            "title": title,
            "src": src,
            "categoryId": jnum(nv(m.get("categoryId"), 0.0))
        }));
    }

    // 工程封面
    let mut cover = String::new();
    for it in &src_items {
        let c0 = s_of(it.get("bgThumb"));
        let c = if !c0.is_empty() {
            c0
        } else {
            s_of(it.get("bg"))
        };
        if !c.is_empty() && is_image_path(&c) {
            cover = c;
            break;
        }
    }
    let cover = ctx.rewrite(&cover);

    json!({
        "id": now,
        "name": sd(plan2.get("name"), "未命名场次"),
        "imgUrl": cover,
        "imgIndex": -1,
        "isUpdated": 0,
        "screenSizeType": 10,
        "screenWidth": 1920,
        "screenHeight": 1080,
        "itemCount": list.len(),
        "hasNotify": false,
        "updatedTime": updated_time,
        "imgUrlAbsoluteAddress": "",
        "version": 2,
        "switchShow": 1,
        "list": list,
        "musicList": music_list,
        "audioCategories": [
            { "id": 0, "type": "all", "name": "", "order": 0 },
            { "id": 1, "type": "background", "name": "", "order": 1 },
            { "id": 2, "type": "accompaniment", "name": "", "order": 2 }
        ],
        "notify": {},
        "screenInfo": {
            "displayIndex": -1, "liveIndex": -1, "liveType": 3, "translateAddress": "", "translateScreenID": [],
            "liveTemplateId": 0, "liveImg": "", "stageIndex": -1, "songTemplateId": 0, "songImg": "", "templateList": []
        }
    })
}

fn media_kind_short(p: &str) -> &'static str {
    let e = ext_of(p);
    if VIDEO_EXT.contains(&e.as_str()) {
        "video"
    } else if AUDIO_EXT.contains(&e.as_str()) {
        "audio"
    } else {
        "image"
    }
}

/// 报告：打进去的素材数 / 素材字节数 / 缺失（文件不在本机）数。
#[derive(Debug, Clone, Default)]
pub struct PackReport {
    pub media: usize,
    pub media_bytes: u64,
    pub missing: usize,
}

/// 导出新版工程包 `.pcast`（新版工程包 zip：manifest.json + project.json + media/<kind>/<hash><ext> + hc/extensions.json sidecar）。
pub fn pack_pcast(
    plan: &Value,
    assets_dir: &Path,
    app_version: &str,
) -> Result<(Vec<u8>, PackReport), String> {
    pack_pcast_with_progress(plan, assets_dir, app_version, None)
}

/// P2-2：带进度回调的 .pcast 打包。回调参数 `(已完成素材数, 素材总数, 已写字节, 总字节)`。
pub fn pack_pcast_with_progress(
    plan: &Value,
    assets_dir: &Path,
    app_version: &str,
    mut on_progress: Option<&mut dyn FnMut(usize, usize, u64, u64)>,
) -> Result<(Vec<u8>, PackReport), String> {
    let mut ctx = PcastCtx {
        assets_root: assets_dir,
        used: BTreeMap::new(),
        missing: 0,
        flat: false,
    };
    // 先整棵 plan 改写出媒体引用（登记进 used）——与原 plan 的 mediaMap 对应
    let plan2 = ctx.walk(plan);
    let project = plan_to_project(&plan2, &mut ctx);

    let now = now_ms();
    let iso = iso_utc(now);
    let name = sd(plan.get("name"), "未命名场次");
    let manifest = json!({
        "format": "pcast",
        "formatVersion": 1,
        "minReaderVersion": 1,
        "createdBy": "Projection",
        "appVersion": app_version,
        "createdAt": iso,
        "updatedAt": iso,
        "projectEntry": "project.json"
    });

    // sidecar：旧版不认，本软件（v1.1/6.3）导入时靠它无损还原 plan + 原路径对照表
    let mut media_map = Map::new();
    let mut report = PackReport {
        media: 0,
        media_bytes: 0,
        missing: ctx.missing,
    };
    for (entry, abs) in &ctx.used {
        let bytes = std::fs::metadata(abs).map(|m| m.len()).unwrap_or(0);
        report.media += 1;
        report.media_bytes += bytes;
        let orig = abs.to_string_lossy().replace('\\', "/");
        let base = orig.rsplit('/').next().unwrap_or("").to_string();
        media_map.insert(
            entry.clone(),
            json!({ "kind": media_kind_short(&orig), "bytes": bytes, "name": base, "origPath": orig }),
        );
    }
    let sidecar = json!({
        "schema": "hc-pcast-sidecar",
        "version": 1,
        "createdAt": iso,
        "appVersion": app_version,
        "projectName": name,
        "mediaMap": Value::Object(media_map),
        "plan": plan
    });

    let mut cur = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cur);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zw.start_file("manifest.json", deflated)
            .map_err(|e| e.to_string())?;
        zw.write_all(manifest.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        zw.start_file("project.json", deflated)
            .map_err(|e| e.to_string())?;
        zw.write_all(project.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        zw.start_file("hc/extensions.json", deflated)
            .map_err(|e| e.to_string())?;
        zw.write_all(sidecar.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        let total_media = ctx.used.len();
        let mut done_bytes = 0u64;
        let total_bytes: u64 = ctx
            .used
            .values()
            .map(|abs| std::fs::metadata(abs).map(|m| m.len()).unwrap_or(0))
            .sum();
        for (idx, (entry, abs)) in ctx.used.iter().enumerate() {
            let data =
                std::fs::read(abs).map_err(|e| format!("读素材失败 {}：{e}", abs.display()))?;
            zw.start_file(entry.as_str(), stored)
                .map_err(|e| e.to_string())?;
            zw.write_all(&data).map_err(|e| e.to_string())?;
            done_bytes += data.len() as u64;
            if let Some(cb) = on_progress.as_deref_mut() {
                cb(idx + 1, total_media, done_bytes, total_bytes);
            }
        }
        zw.finish().map_err(|e| e.to_string())?;
    }
    Ok((cur.into_inner(), report))
}

// ---------- 旧版工程包 .pect（flat index：工程 JSON + 根目录平铺素材） ----------

/// 导出旧版工程包 `.pect`：zip 内 `index` 直接是旧版工程包工程 JSON（`plan_to_project` 的输出：`list[].list[].componentList`、
/// 歌曲 `templateContent`、`screenInfo` 等），素材平铺在 zip 根目录（`f0001.jpg`…）。
/// 兼容性：兼容投影软件导入 `.pect` 时解压后直接 `JSON.parse(index)` 当工程读取；旧 `pc-console-pect` 外壳
/// 会被它读成空 `list` → 导入空白，所以这里不再写壳格式。本软件（v1.1）导入时按“旧版 index 包”走 legacy 转换。
pub fn pack_pect_old(
    plan: &Value,
    assets_dir: &Path,
    _app_version: &str,
) -> Result<(Vec<u8>, PackReport), String> {
    let mut ctx = PcastCtx {
        assets_root: assets_dir,
        used: BTreeMap::new(),
        missing: 0,
        flat: true,
    };
    let plan2 = ctx.walk(plan);
    let project = plan_to_project(&plan2, &mut ctx);
    let index_json = serde_json::to_string(&project).map_err(|e| e.to_string())?;

    let total_bytes: u64 = ctx
        .used
        .values()
        .map(|abs| std::fs::metadata(abs).map(|m| m.len()).unwrap_or(0))
        .sum();
    let mut cur = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cur);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zw.start_file("index", deflated)
            .map_err(|e| e.to_string())?;
        zw.write_all(index_json.as_bytes())
            .map_err(|e| e.to_string())?;
        for (name, abs) in &ctx.used {
            let data =
                std::fs::read(abs).map_err(|e| format!("读素材失败 {}：{e}", abs.display()))?;
            zw.start_file(name.as_str(), stored)
                .map_err(|e| e.to_string())?;
            zw.write_all(&data).map_err(|e| e.to_string())?;
        }
        zw.finish().map_err(|e| e.to_string())?;
    }
    let report = PackReport {
        media: ctx.used.len(),
        media_bytes: total_bytes,
        missing: ctx.missing,
    };
    Ok((cur.into_inner(), report))
}

// ---------- 6.3 兼容 .HC（7z：pc-console-pect v2 包装 + @media/ 引用 + 素材目录） ----------

fn find_7z_exe() -> Option<PathBuf> {
    let cands = [
        r"C:\Program Files\7-Zip\7z.exe",
        r"C:\Program Files (x86)\7-Zip\7z.exe",
    ];
    cands
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|d| d.join("7z.exe"))
                    .find(|p| p.is_file())
            })
        })
}

struct HcCtx<'a> {
    assets_root: &'a Path,
    media: Vec<Value>,
    by_src: BTreeMap<String, String>,     // sha1 → key
    pack_media: BTreeMap<String, String>, // norm orig → key
    missing: usize,
}

impl HcCtx<'_> {
    fn walk(&mut self, v: &mut Value) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(|x| self.walk(x)),
            Value::Object(o) => o.values_mut().for_each(|x| self.walk(x)),
            Value::String(s) => {
                if let Some(repl) = self.rewrite(s) {
                    *s = repl;
                }
            }
            _ => {}
        }
    }

    fn rewrite(&mut self, orig: &str) -> Option<String> {
        if orig.is_empty() || orig.starts_with('@') || orig.starts_with("media/") {
            return None;
        }
        if !is_pcast_media(orig) {
            return None;
        }
        let p = if is_abs_path(orig) {
            PathBuf::from(orig.replace('\\', "/"))
        } else {
            let rel = orig.replace('\\', "/");
            self.assets_root.join(rel.trim_start_matches("./"))
        };
        let meta = match std::fs::metadata(&p) {
            Ok(m) if m.is_file() => m,
            _ => {
                if is_abs_path(orig) {
                    self.missing += 1;
                }
                return None;
            }
        };
        let norm = p.to_string_lossy().replace('\\', "/");
        if let Some(k) = self.pack_media.get(&norm) {
            return Some(format!("@{k}"));
        }
        let sha1 = match sha1_file(&p) {
            Ok(x) => x,
            Err(_) => {
                self.missing += 1;
                return None;
            }
        };
        if let Some(prev) = self.by_src.get(&sha1) {
            self.pack_media.insert(norm, prev.clone());
            return Some(format!("@{prev}"));
        }
        let n = self.media.len() + 1;
        let base_raw = norm.rsplit('/').next().unwrap_or("").to_string();
        let base: String = base_raw
            .chars()
            .map(|c| {
                if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                    || (c as u32) < 0x20
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let key = format!("media/{:04}_{}", n, base);
        self.media.push(json!({
            "key": key,
            "src": norm,
            "bytes": meta.len(),
            "sha1": sha1,
            "type": media_kind_short(&norm),
            "muted": true
        }));
        self.by_src.insert(sha1, key.clone());
        self.pack_media.insert(norm, key.clone());
        Some(format!("@{key}"))
    }
}

fn js_num_json(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                return v.clone();
            }
            if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 {
                    return Value::from(f as i64);
                }
            }
            v.clone()
        }
        Value::Array(a) => Value::Array(a.iter().map(js_num_json).collect()),
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, x) in o {
                m.insert(k.clone(), js_num_json(x));
            }
            Value::Object(m)
        }
        _ => v.clone(),
    }
}

/// 导出 6.3 兼容的 \`.HC\`（7z）：\`index\` = pc-console-pect v2（plan 中素材改为 \`@media/0001_原名\`），
/// 包内带 \`media/0001_原名 …\`（sha1 去重），checksums 齐全；6.3 与 v1.1 都能无损导入。
pub fn pack_hc_7z(
    plan: &Value,
    out_path: &Path,
    app_version: &str,
    assets_dir: &Path,
) -> Result<u64, String> {
    if !plan.get("items").map(Value::is_array).unwrap_or(false) {
        return Err("当前场次没有节目单，导不出包".into());
    }
    let items = plan
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    if items == 0 {
        return Err("当前场次没有节目，导不出包".into());
    }
    let seven = find_7z_exe().ok_or_else(|| {
        "本机找不到 7-Zip（需要 \\\\Program Files\\\\7-Zip\\\\7z.exe 导出 .HC/.7z 容器）"
            .to_string()
    })?;
    let stamp = now_ms();
    let tmp = std::env::temp_dir().join(format!("hc-pack-{}-{stamp}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("建临时目录失败：{e}"))?;
    let cleanup = |dir: &Path| {
        let _ = std::fs::remove_dir_all(dir);
    };

    let mut ctx = HcCtx {
        assets_root: assets_dir,
        media: Vec::new(),
        by_src: BTreeMap::new(),
        pack_media: BTreeMap::new(),
        missing: 0,
    };
    let mut packed = plan.clone();
    ctx.walk(&mut packed);
    // 校验和必须用 JS JSON.stringify(plan) 的口径：整数化的 7.0 会变成 7。
    let plan_json = serde_json::to_string(&js_num_json(&packed)).map_err(|e| e.to_string())?;
    let mut checks_media = Map::new();
    for m in &ctx.media {
        let key = s_of(m.get("key"));
        if let Some(sha1) = m.get("sha1").and_then(Value::as_str) {
            checks_media.insert(key, Value::String(sha1.to_string()));
        }
    }
    // 逐条复制/硬链接素材到 media/ 下（同盘硬链接不占空间）
    if !ctx.media.is_empty() {
        std::fs::create_dir_all(tmp.join("media"))
            .map_err(|e| format!("建 media 目录失败：{e}"))?;
        for m in &ctx.media {
            let key = s_of(m.get("key"));
            let src = PathBuf::from(s_of(m.get("src")));
            let dest = tmp.join(&key);
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::hard_link(&src, &dest).is_err() {
                std::fs::copy(&src, &dest)
                    .map_err(|e| format!("复制素材失败 {}：{e}", src.display()))?;
            }
        }
    }
    let now = now_ms();
    let iso = iso_utc(now);
    let name = sd(plan.get("name"), "未命名场次");
    let index = json!({
        "format": "pc-console-pect",
        "version": 2,
        "packageVersion": 2,
        "schemaVersion": 1,
        "app": "pc-console",
        "appVersion": app_version,
        "exportedAt": iso,
        "createdAt": iso,
        "name": name,
        "itemCount": items,
        "packageId": format!("pect{now}"),
        "media": ctx.media,
        "checksums": { "algorithm": "sha1", "plan": sha1_hex(plan_json.as_bytes()), "media": Value::Object(checks_media) },
        "plan": packed,
    });
    std::fs::write(
        tmp.join("index"),
        serde_json::to_vec(&index).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("写 index 失败：{e}"))?;

    let out_tmp = tmp.join("out.7z");
    let mut cmd = std::process::Command::new(&seven);
    cmd.current_dir(&tmp)
        .args(["a", "-t7z", "-mx=5", "-mmt=on", "-y", "-bso1", "-bse1"])
        .arg(&out_tmp)
        .arg("index");
    if !ctx.media.is_empty() {
        cmd.arg("media");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            cleanup(&tmp);
            return Err(format!("启动 7-Zip 失败：{e}"));
        }
    };
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        let msg2 = String::from_utf8_lossy(&output.stdout);
        let m = if !msg.trim().is_empty() {
            msg.trim().to_string()
        } else {
            msg2.trim().to_string()
        };
        cleanup(&tmp);
        return Err(format!("7-Zip 打包 .HC 失败：{m}"));
    }
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::copy(&out_tmp, out_path).is_err() {
        let _ = std::fs::rename(&out_tmp, out_path);
    }
    if !out_path.is_file() {
        cleanup(&tmp);
        return Err("写场次包失败：目标文件未生成".into());
    }
    let bytes = std::fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    cleanup(&tmp);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        // 流式更新与一次性结果一致（跨块 + 非对齐长度）
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 37 % 251) as u8).collect();
        let mut s = Sha1::new();
        for part in data.chunks(7) {
            s.update(part);
        }
        assert_eq!(s.finish(), sha1_hex(&data));
    }

    #[test]
    fn sha256_known() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn entry_names() {
        // 路径哈希规则：小写 + 正斜杠
        let e = pcast_entry_name("D:\\date\\imports\\a\\b.mp4").unwrap();
        let e2 = pcast_entry_name("d:/date/imports/a/b.mp4").unwrap();
        assert_eq!(e, e2);
        assert!(e.starts_with("media/videos/"));
        assert!(e.ends_with(".mp4"));
        assert!(pcast_entry_name("D:/x/readme.txt").is_none());
    }

    #[test]
    fn project_basic() {
        let plan = json!({
            "version": 2, "name": "测试场次", "updated": "2026-12-22 10:00:00",
            "items": [
                { "type": "text", "name": "示例教会", "lines": ["示例晚堂"],
                  "style": {"posX": 4, "posY": 70, "scale": 1, "color": "#ffffff", "font": "Microsoft YaHei", "align": "center", "lineHeight": 1.36},
                  "pageTextBlocks": [[{"type": "text", "text": "示例晚堂", "x": 28.21, "y": 3.82, "w": 50.62, "h": 25.37, "fs": 11.88, "color": "#f57018", "align": "center", "valign": "middle", "lh": 1.2, "bold": false, "font": "yshbt", "shadow": "", "rotate": 0, "z": 28}]] },
                { "type": "poem", "name": "一首歌", "sections": [{ "lines": ["第一段"] }], "lines": [], "style": {}, "titleStyle": {} }
            ],
            "musicList": []
        });
        let dir = std::env::temp_dir();
        let (bytes, rep) = pack_pcast(&plan, &dir, "1.1.0").unwrap();
        assert_eq!(rep.missing, 0);
        assert!(bytes.len() > 100);
        let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let names: Vec<String> = (0..ar.len())
            .map(|i| ar.by_index(i).unwrap().name().to_string())
            .collect();
        assert!(names.iter().any(|n| n == "manifest.json"));
        assert!(names.iter().any(|n| n == "project.json"));
        assert!(names.iter().any(|n| n == "hc/extensions.json"));
        let mut s = String::new();
        std::io::Read::read_to_string(&mut ar.by_name("project.json").unwrap(), &mut s).unwrap();
        let p: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(p["name"], "测试场次");
        assert_eq!(p["list"][0]["type"], 0);
        assert_eq!(p["list"][1]["type"], 1);
        let fs = p["list"][0]["list"][0]["componentList"][0]["style"]["fontSize"]
            .as_i64()
            .unwrap();
        assert_eq!(fs, 228); // 11.88 * 19.2 = 228.096 → 228
        assert_eq!(p["list"][1]["list"][0]["isSongName"], true);
        assert_eq!(p["list"][1]["templateContent"]["name"], "默认诗歌");
    }

    #[test]
    fn p2_pcast_pack_reports_media_progress() {
        let dir = std::env::temp_dir().join(format!("hc-pcast-prog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("p2-prog.mp4");
        std::fs::write(&media, vec![7u8; 1024]).unwrap();
        let plan = json!({
            "version": 2, "name": "进度测试",
            "items": [{ "type": "video", "name": "视频", "src": media.to_string_lossy().replace('\\', "/"), "lines": [] }],
            "musicList": []
        });
        let mut seen: Vec<(usize, usize, u64, u64)> = Vec::new();
        {
            let mut cb = |i: usize, n: usize, d: u64, t: u64| seen.push((i, n, d, t));
            let (_bytes, rep) =
                pack_pcast_with_progress(&plan, &dir, "1.1.0", Some(&mut cb)).unwrap();
            assert_eq!(rep.media, 1);
        }
        assert!(!seen.is_empty(), "打包素材必须回报进度");
        assert_eq!(*seen.last().unwrap(), (1, 1, 1024, 1024));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pect_basic() {
        let plan = json!({ "version": 2, "name": "纯文字", "items": [{ "type": "text", "name": "x", "lines": ["a"] }], "musicList": [] });
        let (bytes, rep) = pack_pect_old(&plan, Path::new("."), "1.1.0").unwrap();
        assert_eq!(rep.media, 0);
        let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut ar.by_name("index").unwrap(), &mut s).unwrap();
        let idx: Value = serde_json::from_str(&s).unwrap();
        // 旧版工程包 index 直接是工程 JSON（不是 pc-console-pect 外壳）
        assert!(idx.get("format").is_none());
        assert_eq!(idx["version"], 2);
        assert_eq!(idx["name"], "纯文字");
        assert_eq!(idx["list"][0]["name"], "x");
        assert_eq!(
            idx["list"][0]["list"][0]["componentList"][0]["type"],
            "text"
        );
        assert!(
            crate::is_legacy_plan(&idx),
            "1.1 导入端必须按旧版 index 识别"
        );
        // 1.1 自己也能再导入（legacy → 新 plan）
        let cur = ar.into_inner();
        let (raw, files) = crate::unpack_archive(cur.get_ref().as_slice()).unwrap();
        assert!(crate::is_legacy_plan(&raw));
        assert!(files.is_empty());
        let converted = crate::convert_legacy_plan(&raw).unwrap();
        assert_eq!(converted["items"][0]["name"], "x");
    }

    #[test]
    fn pect_flat_media_and_song_pages() {
        let dir = std::env::temp_dir().join(format!("hc-pect-flat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("封面 图.jpg");
        std::fs::write(&img, [1u8, 2, 3, 4]).unwrap();
        let plan = json!({
            "version": 2, "name": "图片歌本",
            "items": [
                { "type": "text", "name": "图片页", "bgThumb": img.to_string_lossy().replace('\\', "/"), "lines": [""],
                  "pageTextBlocks": [[{ "type": "img", "src": img.to_string_lossy().replace('\\', "/"), "x": 10, "y": 20, "w": 50, "h": 40, "z": 1 }]],
                  "pageBgs": [""], "pageBgThumbs": [""], "pageBgColors": [""] },
                { "type": "poem", "name": "一首歌", "sections": [{ "lines": ["第一段"] }] }
            ],
            "musicList": []
        });
        let (bytes, rep) = pack_pect_old(&plan, &dir, "1.1.0").unwrap();
        assert_eq!(rep.media, 1);
        assert_eq!(rep.missing, 0);
        let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let names: Vec<String> = (0..ar.len())
            .map(|i| ar.by_index(i).unwrap().name().to_string())
            .collect();
        assert_eq!(
            names,
            vec!["index".to_string(), "f0001.jpg".to_string()],
            "素材必须平铺在 zip 根目录"
        );
        let mut s = String::new();
        std::io::Read::read_to_string(&mut ar.by_name("index").unwrap(), &mut s).unwrap();
        let idx: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(
            idx["list"][0]["list"][0]["componentList"][0]["src"],
            "f0001.jpg"
        );
        assert_eq!(idx["imgUrl"], "f0001.jpg");
        assert_eq!(idx["list"][1]["type"], 1);
        assert_eq!(idx["list"][1]["list"][0]["isSongName"], true);
        assert!(idx["list"][1]["templateContent"]["id"].is_number());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
