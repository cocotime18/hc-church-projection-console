//! P9-2：素材库（`data/materials.json`）读写 + 目录扫描（移植旧 `tools/material_scan.ps1` / main.js 1788–2254 的筛选口径）。
//!
//! 旧版 `materials.json`（schema 2）形状：
//! `{schema, machine, scannedAt, updatedAt, roots:[{key,label,path}], policy, stats, tags, groups, cols, deletedIds, items}`；
//! item：`{id, path, name, width, height, seconds, size, cover, kind:"视频"|"图片", tag, source, sourceLabel, fingerprint, group}`。
//! 视频时长/分辨率探测在 `hc-media`（MF）；这里扫描先落「已知的」：图片尺寸读文件头（PNG/GIF/BMP/JPEG/WEBP），
//! 视频按扩展名 + 大小收录（秒数/宽高留给后续媒体探测回填），保证纯文件扫描可单测、可 round-trip。
//!
//! T01 修订：扫描自动去重（规范化路径 + 同大小候选 SHA-256 内容哈希），保留项/分组/槽位采用确定性全序规则
//! （见 `scan_with_options` 内部注释）；只做索引层过滤，绝不删除或改写任何源文件。

use hc_base::err::Result;
use hc_model::MaterialFile;
use hc_store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const VIDEO_EXTS: [&str; 5] = ["mp4", "webm", "mov", "mkv", "m4v"];
pub const IMAGE_EXTS: [&str; 8] = ["jpg", "jpeg", "png", "webp", "bmp", "gif", "jfif", "jpe"];
pub const KIND_VIDEO: &str = "视频";
pub const KIND_IMAGE: &str = "图片";

/// 扫描进度（后台线程节流上报；不持任何锁）。
#[derive(Debug, Clone, Default)]
pub struct ScanProgress {
    pub scanned: u64,
    pub accepted: u64,
    pub hashed: u64,
    pub hash_total: u64,
    pub path_duplicates: u64,
    pub content_duplicates: u64,
}

/// 扫描钩子：用户排序（settings.materialOrder）、进度回调、IO 让路（投影忙时由调用方 sleep）。
pub struct ScanHooks<'a> {
    pub user_order: &'a [String],
    pub on_progress: Option<&'a mut dyn FnMut(&ScanProgress)>,
    pub on_io_slice: Option<&'a mut dyn FnMut()>,
}

impl<'a> ScanHooks<'a> {
    pub fn empty() -> Self {
        Self {
            user_order: &[],
            on_progress: None,
            on_io_slice: None,
        }
    }
}

/// 读 `data/materials.json` 原文（Map 承载，保留未知字段）。
pub fn load(store: &Store) -> Result<MaterialFile> {
    store.load_materials()
}

/// 写回 `data/materials.json`（原子写 + 留 .bak）。
pub fn save(store: &Store, m: &MaterialFile) -> Result<()> {
    store.save_materials(m)
}

/// 扩展名 → 素材类型（视频/图片）；其它返回 None。
pub fn kind_of(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if VIDEO_EXTS.contains(&ext.as_str()) {
        Some(KIND_VIDEO)
    } else if IMAGE_EXTS.contains(&ext.as_str()) {
        Some(KIND_IMAGE)
    } else {
        None
    }
}

/// 读图片宽高（文件头解析；读不出/格式不支持返回 None）。
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    let bytes = std::fs::read(path).ok()?;
    image_dimensions_of(&bytes)
}

/// 纯字节版图片宽高（单测直接喂构造头）。
pub fn image_dimensions_of(b: &[u8]) -> Option<(u32, u32)> {
    // PNG：8 字节签名 + IHDR（宽高大端 u32 @16/@20）
    if b.len() >= 24 && b.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
        let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    // GIF87a/89a：宽高小端 u16 @6/@8
    if b.len() >= 10 && (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([b[6], b[7]]) as u32;
        let h = u16::from_le_bytes([b[8], b[9]]) as u32;
        return (w > 0 && h > 0).then_some((w, h));
    }
    // BMP："BM" + 宽高小端 i32 @18/@22（高可为负）
    if b.len() >= 26 && b.starts_with(b"BM") {
        let w = i32::from_le_bytes([b[18], b[19], b[20], b[21]]).unsigned_abs();
        let h = i32::from_le_bytes([b[22], b[23], b[24], b[25]]).unsigned_abs();
        return (w > 0 && h > 0).then_some((w, h));
    }
    // JPEG：扫段找 SOF（C0–CF 除 C4/C8/CC），高 @+5 宽 @+7 大端
    if b.len() >= 4 && b[0] == 0xff && b[1] == 0xd8 {
        let mut i = 2usize;
        while i + 9 < b.len() {
            if b[i] != 0xff {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            if m == 0xd8 || m == 0x01 || (0xd0..=0xd7).contains(&m) {
                i += 2;
                continue;
            }
            if m == 0xd9 || m == 0xda {
                break;
            }
            let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            if len < 2 {
                break;
            }
            if (0xc0..=0xcf).contains(&m) && m != 0xc4 && m != 0xc8 && m != 0xcc {
                let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            i += 2 + len;
        }
    }
    // WEBP：RIFF....WEBP + VP8X（宽-1/高-1 24 位小端）
    if b.len() >= 30 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" && &b[12..16] == b"VP8X" {
        let w = 1 + (b[24] as u32 | (b[25] as u32) << 8 | (b[26] as u32) << 16);
        let h = 1 + (b[27] as u32 | (b[28] as u32) << 8 | (b[29] as u32) << 16);
        return (w > 0 && h > 0).then_some((w, h));
    }
    None
}

/// 递归列目录里的视频/图片文件（跳过 `.` 开头目录/文件；按路径排序保证顺序稳定）。
pub fn walk_media_files(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 8 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk_media_files(&p, out, depth + 1);
        } else if p.is_file() && kind_of(&p).is_some() {
            out.push(p);
        }
    }
}

/// 稳定短 id：FNV-1a 64 位十六进制（同路径稳定，旧版 16 hex 长度）。
pub fn stable_id(path: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for byte in path.as_bytes() {
        h ^= *byte as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn policy_u64(policy: &Value, key: &str) -> Option<u64> {
    policy.get(key).and_then(Value::as_u64)
}

fn human_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// 规范化路径键（仅用于路径去重，不改变输出 path/id）：canonicalize 优先，失败退回小写 `/` 路径。
fn norm_path_key(p: &Path) -> String {
    match std::fs::canonicalize(p) {
        Ok(c) => {
            let s = c.to_string_lossy().replace('\\', "/");
            let s = s.strip_prefix("//?/").unwrap_or(&s).to_string();
            s.trim_end_matches('/').to_lowercase()
        }
        Err(_) => human_path(p).trim_end_matches('/').to_lowercase(),
    }
}

/// `^[0-9a-fA-F]{16,}\.[a-z0-9]+$` 或纯数字名（导入/缓存生成的顺手名），用于“人类可读文件名优先”。
fn is_autoish_name(name: &str) -> bool {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let hex = stem.len() >= 16 && stem.chars().all(|c| c.is_ascii_hexdigit());
    let digits = stem.len() >= 10 && stem.chars().all(|c| c.is_ascii_digit());
    hex || digits
}

fn sha256_file(
    path: &Path,
    on_io_slice: &mut Option<&mut dyn FnMut()>,
) -> std::result::Result<String, std::io::Error> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut since_yield: usize = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        since_yield += n;
        if since_yield >= 4 * 1024 * 1024 {
            since_yield = 0;
            if let Some(cb) = on_io_slice.as_deref_mut() {
                cb();
            }
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

#[derive(Clone)]
struct Cand {
    id: String,
    path: String,
    name: String,
    kind: &'static str,
    size: u64,
    width: u32,
    height: u32,
    tag: String,
    source: String,
    source_label: String,
    norm: String,
    old_index: Option<usize>,
    old_group: String,
    content_hash: String,
}

fn old_items(existing: &MaterialFile) -> Vec<Value> {
    existing
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn old_str(it: Option<&Value>, key: &str) -> String {
    it.and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// 扫描 `roots`（旧式 `[{key,label,path}]` 或直接字符串路径数组），按 `policy` 过滤生成新 `materials.json`。
/// 兼容旧调用：无用户排序、无进度/限速钩子。
pub fn scan(
    existing: &MaterialFile,
    roots: &Value,
    policy: &Value,
    machine: &str,
    now_iso: &str,
) -> MaterialFile {
    scan_with_options(
        existing,
        roots,
        policy,
        machine,
        now_iso,
        ScanHooks::empty(),
    )
}

/// T01 扫描主实现（纯后台线程可安全调用：只读源文件 + 返回新 MaterialFile，不写盘、不删源文件）。
///
/// 去重与保留规则（确定性全序，详见方案 §4.3.1）：
/// 1. `deletedIds` 在路径/内容去重之前过滤，计 `removed`（不计 duplicates）；
/// 2. 路径重复按规范化路径键去重，计 `pathDuplicates`；
/// 3. 仅对同大小候选组算 SHA-256，同 `(size, sha256)` 为内容重复组；
/// 4. 组内保留项按 `(hasGroup, rank(id), autoishName, norm, id)` 字典序最小者：
///    `rank(id) = user_order 下标 | 100000 + oldIndex | u64::MAX`；
/// 5. 保留项自身的非空 group 优先，否则继承组内排序最高的非空 group；
/// 6. 保留项占组内最小的旧槽位（`min oldIndex`），其余旧项相对顺序不变，新项按扫描顺序追加。
pub fn scan_with_options(
    existing: &MaterialFile,
    roots: &Value,
    policy: &Value,
    machine: &str,
    now_iso: &str,
    mut hooks: ScanHooks<'_>,
) -> MaterialFile {
    let root_list: Vec<Value> = match roots {
        Value::Array(a) => a.clone(),
        _ => Vec::new(),
    };
    let deleted: HashSet<String> = existing
        .get("deletedIds")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let olds = old_items(existing);
    let old_len = olds.len();
    let mut old_index_by_id: HashMap<String, usize> = HashMap::new();
    let mut old_by_id: HashMap<String, Value> = HashMap::new();
    for (i, it) in olds.iter().enumerate() {
        if let Some(id) = it.get("id").and_then(Value::as_str) {
            old_index_by_id.entry(id.to_string()).or_insert(i);
            old_by_id
                .entry(id.to_string())
                .or_insert_with(|| it.clone());
        }
    }
    let user_pos: HashMap<String, usize> = hooks
        .user_order
        .iter()
        .enumerate()
        .map(|(i, id)| (id.clone(), i))
        .collect();

    let tag = root_list
        .iter()
        .filter_map(|r| {
            r.get("label")
                .or_else(|| r.get("key"))
                .and_then(Value::as_str)
        })
        .next()
        .unwrap_or("本机素材总库")
        .to_string();
    let max_size_mb = policy_u64(policy, "maxSizeMB").unwrap_or(300);
    let min_w = policy_u64(policy, "minWidth").unwrap_or(640) as u32;
    let max_w = policy_u64(policy, "maxWidth").unwrap_or(4096) as u32;
    let min_h = policy_u64(policy, "minHeight").unwrap_or(360) as u32;
    let max_h = policy_u64(policy, "maxHeight").unwrap_or(2160) as u32;

    let mut stats = json!({
        "scanned": 0u64, "accepted": 0u64, "duplicates": 0u64, "kept": 0u64,
        "pathDuplicates": 0u64, "contentDuplicates": 0u64, "removed": 0u64, "hashErrors": 0u64,
        "rejected": {"private": 0u64, "duration": 0u64, "resolution": 0u64, "aspect": 0u64, "size": 0u64, "other": 0u64}
    });
    let bump = |stats: &mut Value, path: &str| {
        // 注意：serde_json 的 Value::pointer 需要前导 '/'，这里直接按对象键自增，避免计数器永远被写成 1。
        let Some(o) = stats.as_object_mut() else {
            return;
        };
        if let Some((a, b)) = path.split_once('/') {
            let entry = o.entry(a.to_string()).or_insert_with(|| json!({}));
            let Some(sub) = entry.as_object_mut() else {
                return;
            };
            let cur = sub.get(b).and_then(Value::as_u64).unwrap_or(0) + 1;
            sub.insert(b.to_string(), json!(cur));
        } else {
            let cur = o.get(path).and_then(Value::as_u64).unwrap_or(0) + 1;
            o.insert(path.to_string(), json!(cur));
        }
    };
    let mut prog = ScanProgress::default();

    // 阶段 1：遍历 + 过滤 + 路径去重 + deletedIds 过滤
    let mut cands: Vec<Cand> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    for r in &root_list {
        let dir = r
            .as_str()
            .map(str::to_string)
            .or_else(|| r.get("path").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        if dir.is_empty() {
            continue;
        }
        let mut files = Vec::new();
        walk_media_files(Path::new(&dir), &mut files, 0);
        for p in files {
            let Some(kind) = kind_of(&p) else { continue };
            bump(&mut stats, "scanned");
            prog.scanned += 1;
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if size > max_size_mb * 1024 * 1024 {
                bump(&mut stats, "rejected/size");
                continue;
            }
            let mut w = 0u32;
            let mut h = 0u32;
            if kind == KIND_IMAGE {
                match image_dimensions(&p) {
                    Some((iw, ih)) => {
                        w = iw;
                        h = ih;
                    }
                    None => {
                        bump(&mut stats, "rejected/other");
                        continue;
                    }
                }
                if w < min_w || w > max_w || h < min_h || h > max_h {
                    bump(&mut stats, "rejected/resolution");
                    continue;
                }
            }
            let path_out = human_path(&p);
            let id = stable_id(&path_out);
            if deleted.contains(&id) {
                bump(&mut stats, "removed");
                continue;
            }
            let norm = norm_path_key(&p);
            if !seen_paths.insert(norm.clone()) {
                bump(&mut stats, "pathDuplicates");
                bump(&mut stats, "duplicates");
                prog.path_duplicates += 1;
                continue;
            }
            bump(&mut stats, "accepted");
            prog.accepted += 1;
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let oi = old_index_by_id.get(&id).copied();
            let old_group = old_str(oi.and_then(|i| olds.get(i)), "group");
            cands.push(Cand {
                id,
                path: path_out,
                name,
                kind,
                size,
                width: w,
                height: h,
                tag: tag.clone(),
                source: r
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or("app")
                    .to_string(),
                source_label: tag.clone(),
                norm,
                old_index: oi,
                old_group,
                content_hash: String::new(),
            });
            if let Some(cb) = hooks.on_progress.as_deref_mut() {
                if prog.scanned % 50 == 0 {
                    cb(&prog);
                }
            }
        }
    }

    // 阶段 2：同大小候选哈希
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, c) in cands.iter().enumerate() {
        by_size.entry(c.size).or_default().push(i);
    }
    let mut hash_targets: Vec<usize> = Vec::new();
    for idxs in by_size.values() {
        if idxs.len() > 1 {
            hash_targets.extend(idxs.iter().copied());
        }
    }
    hash_targets.sort_unstable();
    prog.hash_total = hash_targets.len() as u64;
    if let Some(cb) = hooks.on_progress.as_deref_mut() {
        cb(&prog);
    }
    for &i in &hash_targets {
        let p = PathBuf::from(&cands[i].path);
        match sha256_file(&p, &mut hooks.on_io_slice) {
            Ok(h) => cands[i].content_hash = h,
            Err(_) => bump(&mut stats, "hashErrors"),
        }
        prog.hashed += 1;
        if let Some(cb) = hooks.on_progress.as_deref_mut() {
            if prog.hashed % 4 == 0 || prog.hashed as usize == hash_targets.len() {
                cb(&prog);
            }
        }
    }

    // 阶段 3：内容去重组 + 确定性保留项
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, c) in cands.iter().enumerate() {
        let key = if c.content_hash.is_empty() {
            format!("u:{i}")
        } else {
            format!("{}|{}", c.size, c.content_hash)
        };
        groups.entry(key).or_default().push(i);
    }

    let rank_of = |c: &Cand| -> u64 {
        if let Some(pos) = user_pos.get(&c.id) {
            *pos as u64
        } else if let Some(oi) = c.old_index {
            100_000 + oi as u64
        } else {
            u64::MAX
        }
    };
    // 组内排序：hasGroup(0 有) < rank < humanName(0 人类) < norm < id
    let cmp_cand = |a: &Cand, b: &Cand| -> std::cmp::Ordering {
        let ga = if !a.old_group.is_empty() { 0u8 } else { 1u8 };
        let gb = if !b.old_group.is_empty() { 0u8 } else { 1u8 };
        ga.cmp(&gb)
            .then_with(|| rank_of(a).cmp(&rank_of(b)))
            .then_with(|| {
                let ha = if is_autoish_name(&a.name) { 1u8 } else { 0u8 };
                let hb = if is_autoish_name(&b.name) { 1u8 } else { 0u8 };
                ha.cmp(&hb)
            })
            .then_with(|| a.norm.cmp(&b.norm))
            .then_with(|| a.id.cmp(&b.id))
    };

    struct Picked {
        winner: usize,
        group: String,
        slot: Option<usize>,
    }
    let mut picked: Vec<Picked> = Vec::new();
    let mut content_dups: u64 = 0;
    let mut keys: Vec<String> = groups.keys().cloned().collect();
    keys.sort();
    for key in keys {
        let mut members = groups.remove(&key).unwrap_or_default();
        if members.is_empty() {
            continue;
        }
        // 确定性：先按 (old_index, id) 稳定排序，再按全序比较器排序
        members.sort_by(|&a, &b| {
            let ca = &cands[a];
            let cb = &cands[b];
            ca.old_index
                .unwrap_or(usize::MAX)
                .cmp(&cb.old_index.unwrap_or(usize::MAX))
                .then_with(|| ca.id.cmp(&cb.id))
        });
        members.sort_by(|&a, &b| cmp_cand(&cands[a], &cands[b]));
        let winner = members[0];
        let group = members
            .iter()
            .map(|&i| cands[i].old_group.clone())
            .find(|g| !g.is_empty())
            .unwrap_or_default();
        let slot = members.iter().filter_map(|&i| cands[i].old_index).min();
        if members.len() > 1 {
            content_dups += members.len() as u64 - 1;
        }
        picked.push(Picked {
            winner,
            group,
            slot,
        });
    }
    if let Some(o) = stats.as_object_mut() {
        let cur = o
            .get("contentDuplicates")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        o.insert("contentDuplicates".into(), json!(cur + content_dups));
        let cur_dup = o.get("duplicates").and_then(Value::as_u64).unwrap_or(0);
        o.insert("duplicates".into(), json!(cur_dup + content_dups));
        let cur_kept = o.get("kept").and_then(Value::as_u64).unwrap_or(0);
        let _ = cur_kept;
    }
    prog.content_duplicates = content_dups;

    // groups 并集：旧 groups + 保留项继承出来的非空分组（保持既有顺序，新增追加）
    let mut out_groups: Vec<String> = existing
        .get("groups")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_else(|| {
            vec![
                "常用".into(),
                "风景".into(),
                "舞台灯效".into(),
                "节日".into(),
            ]
        });
    for p in &picked {
        if !p.group.is_empty() && !out_groups.iter().any(|g| g == &p.group) {
            out_groups.push(p.group.clone());
        }
    }

    let make_item = |c: &Cand, group: &str| -> Value {
        let oldv = c.old_index.and_then(|_| old_by_id.get(&c.id));
        let old_cover = old_str(oldv, "cover");
        // 旧的相对路径 cover 一律清空，等 ensureThumbs 校验/回填绝对路径；绝对路径保留（worker 会验证可用性）
        let cover = if old_cover.contains(":/") || old_cover.starts_with('/') {
            old_cover
        } else {
            String::new()
        };
        let mut v = json!({
            "id": c.id,
            "path": c.path,
            "name": c.name,
            "width": c.width,
            "height": c.height,
            "seconds": 0,
            "size": c.size,
            "cover": cover,
            "kind": c.kind,
            "tag": c.tag,
            "source": c.source,
            "sourceLabel": c.source_label,
            "fingerprint": format!("{}|0|{}|{}", c.size, c.width, c.height),
            "group": group,
        });
        if !c.content_hash.is_empty() {
            v["contentHash"] = json!(c.content_hash);
        }
        if let Some(ov) = oldv {
            for k in ["thumbAt", "thumbSrc", "thumbFailAt"] {
                if let Some(x) = ov.get(k) {
                    v[k] = x.clone();
                }
            }
        }
        v
    };

    // 阶段 4：槽位排序（保留项占组内最小旧槽位；新项按扫描顺序追加）
    let mut slot_map: HashMap<usize, usize> = HashMap::new(); // old slot -> picked idx
    let mut new_picked: Vec<usize> = Vec::new();
    for (pi, p) in picked.iter().enumerate() {
        if let Some(s) = p.slot {
            slot_map.insert(s, pi);
        } else {
            new_picked.push(pi);
        }
    }
    let mut items: Vec<Value> = Vec::new();
    let mut emitted: HashSet<usize> = HashSet::new();
    for s in 0..old_len {
        if let Some(&pi) = slot_map.get(&s) {
            if emitted.insert(pi) {
                let p = &picked[pi];
                items.push(make_item(&cands[p.winner], &p.group));
            }
        }
    }
    // 极端兼容：如果某个 group 的 min slot 不在 0..old_len（不应发生），按 picked 顺序补出
    for (pi, p) in picked.iter().enumerate() {
        if p.slot.is_none() {
            continue;
        }
        if emitted.insert(pi) {
            items.push(make_item(&cands[p.winner], &p.group));
        }
    }
    new_picked.sort_by_key(|&pi| picked[pi].winner);
    for pi in new_picked {
        let p = &picked[pi];
        items.push(make_item(&cands[p.winner], &p.group));
    }

    let kept = items.len() as u64;
    if let Some(o) = stats.as_object_mut() {
        o.insert("kept".into(), json!(kept));
    }

    let mut out = existing.clone();
    let fill = |m: &mut MaterialFile, k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    if !out.contains_key("schema") {
        fill(&mut out, "schema", json!(2));
    }
    fill(&mut out, "machine", json!(machine));
    fill(&mut out, "scannedAt", json!(now_iso));
    fill(&mut out, "updatedAt", json!(now_iso));
    fill(&mut out, "roots", Value::Array(root_list));
    fill(&mut out, "policy", policy.clone());
    fill(&mut out, "stats", stats);
    if !out.get("tags").map(Value::is_array).unwrap_or(false) {
        fill(&mut out, "tags", json!([tag]));
    }
    fill(&mut out, "groups", json!(out_groups));
    if !out.contains_key("cols") {
        fill(&mut out, "cols", json!(0));
    }
    if !out.get("deletedIds").map(Value::is_array).unwrap_or(false) {
        fill(&mut out, "deletedIds", json!([]));
    }
    fill(&mut out, "items", Value::Array(items));
    if let Some(cb) = hooks.on_progress.as_deref_mut() {
        cb(&prog);
    }
    out
}

/// 扫描目录并写回 `data/materials.json`（成功返回新 MaterialFile）。
pub fn scan_and_save(
    store: &Store,
    roots: &Value,
    policy: &Value,
    machine: &str,
) -> Result<MaterialFile> {
    let existing = match load(store) {
        Ok(m) => m,
        Err(_) => MaterialFile::new(),
    };
    let mf = scan(&existing, roots, policy, machine, &hc_base::time::now_iso());
    save(store, &mf)?;
    Ok(mf)
}

/// 从 `data/materials.json` 里按条件取条目（旧 `lib.items` 口径：tag / kind / kw / limit，默认 60）。
pub fn query(
    m: &MaterialFile,
    tag: &str,
    kind: &str,
    kw: &str,
    limit: usize,
) -> (usize, Vec<Value>) {
    let kw = kw.to_lowercase();
    let all = m
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut total = 0usize;
    let mut out = Vec::new();
    for it in &all {
        let t = it.get("tag").and_then(Value::as_str).unwrap_or("");
        let k = it.get("kind").and_then(Value::as_str).unwrap_or("");
        if !tag.is_empty() && t != tag {
            continue;
        }
        if !kind.is_empty() && k != kind {
            continue;
        }
        if !kw.is_empty() {
            let name = it
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let path = it
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            if !name.contains(&kw) && !path.contains(&kw) {
                continue;
            }
        }
        total += 1;
        if out.len() < limit {
            let size = it.get("size").and_then(Value::as_f64).unwrap_or(0.0);
            let mb = ((size / 1_048_576.0) * 10.0).round() / 10.0;
            out.push(json!({
                "name": it.get("name").cloned().unwrap_or(Value::Null),
                "tag": t,
                "kind": k,
                "file": it.get("path").cloned().unwrap_or(Value::Null),
                "mb": mb,
            }));
        }
    }
    (total, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hc_base::paths::Paths;
    use std::path::PathBuf;

    /// 构造只有 PNG 签名的假图（宽高在 IHDR 里，足够文件头解析）。
    fn fake_png(w: u32, h: u32) -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        b.extend_from_slice(&[0, 0, 0, 13]);
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 2, 0, 0, 0]);
        b
    }

    fn fake_jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08];
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&[1, 1, 0x11, 0]);
        b
    }

    #[test]
    fn old_materials_roundtrip_and_query() {
        let root = std::env::temp_dir().join(format!("hc-mat-rt-{}", hc_base::ids::now_ms()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
        let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
        std::fs::copy(fx.join("materials.json"), data.join("materials.json")).unwrap();
        let store = Store::open(Paths::load(&root).unwrap()).unwrap();
        let orig = load(&store).unwrap();
        let orig_items = orig["items"].as_array().unwrap().len();
        assert!(orig_items > 100, "旧素材库应上百条: {orig_items}");
        save(&store, &orig).unwrap();
        assert_eq!(
            load(&store).unwrap(),
            orig,
            "旧 materials.json round-trip 应完全一致"
        );
        // 查询（旧 lib.items 口径）：tag/kind/kw/limit
        let (total, items) = query(&orig, "", "视频", "", 5);
        assert!(total >= 5 && items.len() == 5);
        assert!(items
            .iter()
            .all(|x| x["kind"] == "视频" && x["mb"].is_number()));
        let (_, imgs) = query(&orig, "", "图片", "", 1000);
        assert!(imgs.iter().all(|x| x["kind"] == "图片"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn image_dimension_headers_and_scan_policy() {
        assert_eq!(image_dimensions_of(&fake_png(800, 450)), Some((800, 450)));
        assert_eq!(
            image_dimensions_of(&fake_jpeg(1920, 1080)),
            Some((1920, 1080))
        );
        let gif = b"GIF89a\x20\x01\xe0\x00\x00\x00";
        assert_eq!(image_dimensions_of(gif), Some((288, 224)));
        assert_eq!(image_dimensions_of(b"not an image"), None);

        let root = std::env::temp_dir().join(format!("hc-mat-scan-{}", hc_base::ids::now_ms()));
        let src = root.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(src.join(".hidden")).unwrap();
        std::fs::write(src.join("good.png"), fake_png(800, 450)).unwrap();
        std::fs::write(src.join("sub").join("photo.jpg"), fake_jpeg(1280, 720)).unwrap();
        std::fs::write(src.join("small.png"), fake_png(320, 180)).unwrap();
        std::fs::write(src.join("clip.mp4"), vec![0u8; 2048]).unwrap();
        std::fs::write(src.join("note.txt"), b"ignore").unwrap();
        std::fs::write(src.join(".hidden").join("secret.png"), fake_png(800, 450)).unwrap();
        let existing = MaterialFile::new();
        let roots = json!([{"key": "app", "label": "本机素材总库", "path": src.to_string_lossy()}]);
        let policy = json!({"maxSizeMB": 10, "minWidth": 640, "maxWidth": 4096, "minHeight": 360, "maxHeight": 2160});
        let mf = scan(
            &existing,
            &roots,
            &policy,
            "TEST-MACHINE",
            "2026-12-20T00:00:00Z",
        );
        let items = mf["items"].as_array().unwrap();
        let names: Vec<&str> = items.iter().filter_map(|i| i["name"].as_str()).collect();
        assert_eq!(
            names,
            vec!["clip.mp4", "good.png", "photo.jpg"],
            "{names:?}"
        );
        assert_eq!(items[0]["kind"], KIND_VIDEO);
        assert_eq!(items[1]["kind"], KIND_IMAGE);
        assert_eq!(items[1]["width"], 800);
        assert_eq!(items[2]["height"], 720);
        assert_eq!(
            mf["stats"]["rejected"]["resolution"], 1,
            "{:?}",
            mf["stats"]
        );
        assert_eq!(mf["stats"]["kept"], 3);
        assert_eq!(mf["machine"], "TEST-MACHINE");
        assert_eq!(mf["roots"], roots);
        // id 稳定、切到 data 原子写/读
        assert_eq!(items[1]["id"].as_str().unwrap().len(), 16);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
        let store = Store::open(Paths::load(&root).unwrap()).unwrap();
        let saved = scan_and_save(&store, &roots, &policy, "TEST-MACHINE").unwrap();
        assert_eq!(load(&store).unwrap(), saved);
        assert_eq!(saved["items"].as_array().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(root);
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "hc-mat-{tag}-{}-{}",
            hc_base::ids::now_ms(),
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        root
    }

    fn scan_dir(root: &Path, existing: &Value, user_order: &[String]) -> MaterialFile {
        let src = root.join("src");
        let roots = json!([{"key": "app", "label": "本机素材总库", "path": src.to_string_lossy()}]);
        let policy = json!({"maxSizeMB": 50, "minWidth": 1, "maxWidth": 99999, "minHeight": 1, "maxHeight": 99999});
        let mut hooks = ScanHooks::empty();
        hooks.user_order = user_order;
        let emap: MaterialFile = existing.as_object().cloned().unwrap_or_default();
        scan_with_options(&emap, &roots, &policy, "T", "2026-12-24T00:00:00Z", hooks)
    }

    #[test]
    fn dedupe_uses_material_order_rank_deterministically() {
        let root = tmpdir("dedupe-rank");
        let src = root.join("src");
        let bytes = vec![7u8; 4096];
        std::fs::write(src.join("A.mp4"), &bytes).unwrap();
        std::fs::write(src.join("B.mp4"), &bytes).unwrap();
        let ida = stable_id(&human_path(&src.join("A.mp4")));
        let idb = stable_id(&human_path(&src.join("B.mp4")));
        // 旧 items 里 A 在前，但用户 materialOrder 是 [B, A] → 保留 B
        let existing = json!({
            "items": [
                {"id": ida, "path": human_path(&src.join("A.mp4")), "name": "A.mp4", "size": 4096, "group": "", "cover": ""},
                {"id": idb, "path": human_path(&src.join("B.mp4")), "name": "B.mp4", "size": 4096, "group": "", "cover": ""}
            ],
            "groups": ["常用"],
            "deletedIds": []
        });
        let mf = scan_dir(&root, &existing, &[idb.clone(), ida.clone()]);
        let items = mf["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], idb.as_str());
        assert_eq!(mf["stats"]["contentDuplicates"], 1);
        assert_eq!(mf["stats"]["duplicates"], 1);
        assert_eq!(mf["stats"]["kept"], 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dedupe_prefers_grouped_copy_and_inherits_group() {
        let root = tmpdir("dedupe-group");
        let src = root.join("src");
        let bytes = vec![9u8; 4096];
        std::fs::write(src.join("A.mp4"), &bytes).unwrap();
        std::fs::write(src.join("B.mp4"), &bytes).unwrap();
        let ida = stable_id(&human_path(&src.join("A.mp4")));
        let idb = stable_id(&human_path(&src.join("B.mp4")));
        let existing = json!({
            "items": [
                {"id": ida, "path": human_path(&src.join("A.mp4")), "name": "A.mp4", "size": 4096, "group": "", "cover": ""},
                {"id": idb, "path": human_path(&src.join("B.mp4")), "name": "B.mp4", "size": 4096, "group": "风景", "cover": ""}
            ],
            "groups": ["常用", "风景"],
            "deletedIds": []
        });
        // 有分组者 B 胜出，且占旧槽位 0（组内最小旧槽位）
        let mf = scan_dir(&root, &existing, &[]);
        let items = mf["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], idb.as_str());
        assert_eq!(items[0]["group"], "风景");
        assert_eq!(items[0]["contentHash"].as_str().unwrap().len(), 64);

        // 保留项无分组、被弃项有分组 → 继承被弃项分组
        let existing2 = json!({
            "items": [
                {"id": ida, "path": human_path(&src.join("A.mp4")), "name": "A.mp4", "size": 4096, "group": "风景", "cover": ""},
                {"id": idb, "path": human_path(&src.join("B.mp4")), "name": "B.mp4", "size": 4096, "group": "", "cover": ""}
            ],
            "groups": ["常用", "风景"],
            "deletedIds": []
        });
        let _ = idb;
        // B 的 rank 更靠前（oldIndex 1 > 0? A old 0 先）— 这里 A 未分组、B 未分组时保 A；给 A 分组后仍保 A 但组保留
        let mf2 = scan_dir(&root, &existing2, &[]);
        let items2 = mf2["items"].as_array().unwrap();
        assert_eq!(items2.len(), 1);
        assert_eq!(items2[0]["group"], "风景");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dedupe_keeps_earliest_slot_and_relative_order() {
        let root = tmpdir("dedupe-slot");
        let src = root.join("src");
        std::fs::write(src.join("A.mp4"), vec![1u8; 4096]).unwrap();
        std::fs::write(src.join("M.mp4"), vec![2u8; 5000]).unwrap();
        std::fs::write(src.join("B.mp4"), vec![1u8; 4096]).unwrap();
        std::fs::write(src.join("Z.mp4"), vec![3u8; 6000]).unwrap();
        let id = |n: &str| stable_id(&human_path(&src.join(n)));
        let existing = json!({
            "items": [
                {"id": id("Z.mp4"), "path": human_path(&src.join("Z.mp4")), "name": "Z.mp4", "size": 6000, "group": "", "cover": ""},
                {"id": id("M.mp4"), "path": human_path(&src.join("M.mp4")), "name": "M.mp4", "size": 5000, "group": "", "cover": ""},
                {"id": id("B.mp4"), "path": human_path(&src.join("B.mp4")), "name": "B.mp4", "size": 4096, "group": "", "cover": ""},
                {"id": id("A.mp4"), "path": human_path(&src.join("A.mp4")), "name": "A.mp4", "size": 4096, "group": "", "cover": ""}
            ],
            "groups": ["常用"], "deletedIds": []
        });
        // old order: Z,M,B,A; user_order 让 A 胜出（rank 0），但组内最小旧槽位是 B 的 2 → 输出顺序 Z,M,A
        let order = vec![id("A.mp4"), id("Z.mp4"), id("M.mp4"), id("B.mp4")];
        let mf = scan_dir(&root, &existing, &order);
        let names: Vec<&str> = mf["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["name"].as_str())
            .collect();
        assert_eq!(names, vec!["Z.mp4", "M.mp4", "A.mp4"], "{names:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn deleted_ids_filtered_before_content_dedupe_and_not_counted_as_duplicates() {
        let root = tmpdir("dedupe-deleted");
        let src = root.join("src");
        std::fs::write(src.join("A.mp4"), vec![5u8; 4096]).unwrap();
        std::fs::write(src.join("B.mp4"), vec![5u8; 4096]).unwrap();
        let id = |n: &str| stable_id(&human_path(&src.join(n)));
        let existing = json!({
            "items": [],
            "groups": ["常用"],
            "deletedIds": [id("A.mp4")]
        });
        let mf = scan_dir(&root, &existing, &[]);
        let items = mf["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "删掉 A 后 B 不应被 A 压成重复丢弃");
        assert_eq!(items[0]["id"], id("B.mp4").as_str());
        assert_eq!(mf["stats"]["removed"], 1);
        assert_eq!(mf["stats"]["duplicates"], 0);
        assert_eq!(mf["stats"]["contentDuplicates"], 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn same_size_different_content_both_kept_and_path_duplicate_roots_deduped() {
        let root = tmpdir("dedupe-samesize");
        let src = root.join("src");
        std::fs::write(src.join("A.mp4"), vec![1u8; 4096]).unwrap();
        std::fs::write(src.join("B.mp4"), vec![2u8; 4096]).unwrap();
        let roots = json!([
            {"key": "app", "label": "素材", "path": src.to_string_lossy()},
            {"key": "app", "label": "素材", "path": format!("{}/", src.to_string_lossy())}
        ]);
        let policy = json!({"maxSizeMB": 50});
        let mf = scan(
            &MaterialFile::new(),
            &roots,
            &policy,
            "T",
            "2026-12-24T00:00:00Z",
        );
        let names: Vec<&str> = mf["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["name"].as_str())
            .collect();
        assert_eq!(names, vec!["A.mp4", "B.mp4"]);
        // 两个根各扫到 A/B：重复路径 2 条、接受 2 条、扫描 4 条；计数必须真实累计
        // （防 serde_json Value::pointer 缺前导 '/' 导致计数器恒写成 1 的回归）
        assert_eq!(mf["stats"]["pathDuplicates"], 2);
        assert_eq!(mf["stats"]["contentDuplicates"], 0);
        assert_eq!(mf["stats"]["kept"], 2);
        assert_eq!(mf["stats"]["scanned"], 4);
        assert_eq!(mf["stats"]["accepted"], 2);
        assert_eq!(mf["stats"]["duplicates"], 2);
        let _ = std::fs::remove_dir_all(root);
    }
}
