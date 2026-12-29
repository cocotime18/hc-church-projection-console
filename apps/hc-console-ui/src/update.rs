//! A11（W9c）：版本更新 / 回滚 —— 6.3 `core/updater.js` 精简移植（Tauri 宿主侧）。
//! - 配置：`config/update.json`（`{url}`；留空 → NO_SERVER，不假装已检查）+ 公钥 `config/update-public.pem`。
//! - 状态：`<exe 目录>/updates/update-state.json`（环境变量 `HC_UPDATE_ROOT` 可改）。
//! - 命令（前端 SetPanel 的「检查更新 / 回滚」，6.3 13-settings-search-boot.js 同流程）：
//!   `update_state` → `update_check` → `update_download` → `update_stage` → `update_apply` / `update_rollback`。
//! - 校验：清单 `signed` 的 canonical JSON 做 RSA-SHA256(PKCS#1 v1.5) 验签（纯 Rust，无外部依赖）；包做 SHA-256 校验。
//! - 替换：独立 PowerShell 脚本（先备份旧目录，复制失败自动还原），与 6.3 同款。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_MANIFEST: u64 = 1024 * 1024;

fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn config_dir() -> Option<PathBuf> {
    hc_base::paths::Paths::discover()
        .ok()
        .map(|p| p.root.join("config"))
}

fn updates_root() -> PathBuf {
    if let Ok(r) = std::env::var("HC_UPDATE_ROOT") {
        if !r.trim().is_empty() {
            return PathBuf::from(r);
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("updates")))
        .unwrap_or_else(|| PathBuf::from("updates"))
}

fn read_state() -> Value {
    std::fs::read(updates_root().join("update-state.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn write_state(patch: Value) -> Value {
    let dir = updates_root();
    let _ = std::fs::create_dir_all(&dir);
    let mut cur = read_state();
    if let (Some(c), Some(p)) = (cur.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            c.insert(k.clone(), v.clone());
        }
        c.insert("at".into(), json!(now_iso()));
    }
    let _ = std::fs::write(
        dir.join("update-state.json"),
        serde_json::to_string_pretty(&cur).unwrap_or_default(),
    );
    cur
}

fn now_iso() -> String {
    // 只用 epoch 毫秒的 ISO 近似即可（状态文件给人看）
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("epoch-{ms}")
}

// ---------- 小工具：base64 / SHA-256 / 大数模幂 / RSA 验签 ----------

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for c in s.chars() {
        if c.is_whitespace() {
            continue;
        }
        let v = match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            '=' => break,
            _ => return None,
        };
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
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
                .wrapping_add(K[i])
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
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// 大端字节 → 小端 u32 limbs。
fn bn_from_be(bytes: &[u8]) -> Vec<u32> {
    let mut b = bytes.to_vec();
    while b.len() % 4 != 0 {
        b.insert(0, 0);
    }
    let mut limbs: Vec<u32> = b
        .chunks(4)
        .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    limbs.reverse();
    while limbs.len() > 1 && *limbs.last().unwrap() == 0 {
        limbs.pop();
    }
    limbs
}

fn bn_to_be(v: &[u32], k: usize) -> Vec<u8> {
    let mut out = vec![0u8; k];
    for (i, limb) in v.iter().enumerate() {
        for (j, byte) in limb.to_be_bytes().iter().enumerate() {
            let pos = k as isize - 1 - (i * 4 + (3 - j)) as isize;
            if pos >= 0 {
                out[pos as usize] = *byte;
            }
        }
    }
    out
}

fn bn_cmp(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    let na = a.len();
    let nb = b.len();
    if na != nb {
        return na.cmp(&nb);
    }
    for i in (0..na).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    std::cmp::Ordering::Equal
}

fn bn_sub(a: &mut Vec<u32>, b: &[u32]) {
    let mut borrow: i64 = 0;
    for (i, limb) in a.iter_mut().enumerate() {
        let bi = *b.get(i).unwrap_or(&0) as i64;
        let mut d = *limb as i64 - bi - borrow;
        if d < 0 {
            d += 1i64 << 32;
            borrow = 1;
        } else {
            borrow = 0;
        }
        *limb = d as u32;
    }
    while a.len() > 1 && *a.last().unwrap() == 0 {
        a.pop();
    }
}

fn bn_mul(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry: u64 = 0;
        for (j, &y) in b.iter().enumerate() {
            let p = x as u64 * y as u64 + out[i + j] as u64 + carry;
            out[i + j] = p as u32;
            carry = p >> 32;
        }
        let mut k = i + b.len();
        while carry > 0 {
            let s = out[k] as u64 + carry;
            out[k] = s as u32;
            carry = s >> 32;
            k += 1;
        }
    }
    while out.len() > 1 && *out.last().unwrap() == 0 {
        out.pop();
    }
    out
}

/// a mod m（逐位长除）。
fn bn_mod(a: &[u32], m: &[u32]) -> Vec<u32> {
    if bn_cmp(a, m) == std::cmp::Ordering::Less {
        return a.to_vec();
    }
    let bits = a.len() * 32 - a.last().map(|x| x.leading_zeros() as usize).unwrap_or(0);
    let mut r: Vec<u32> = vec![0];
    for i in (0..bits).rev() {
        // r <<= 1
        let mut carry = (a[i / 32] >> (i % 32)) & 1;
        for limb in r.iter_mut() {
            let nc = *limb >> 31;
            *limb = (*limb << 1) | carry;
            carry = nc;
        }
        if carry != 0 {
            r.push(carry);
        }
        if bn_cmp(&r, m) != std::cmp::Ordering::Less {
            bn_sub(&mut r, m);
        }
    }
    while r.len() > 1 && *r.last().unwrap() == 0 {
        r.pop();
    }
    r
}

fn bn_modpow(base: &[u32], exp: &[u32], m: &[u32]) -> Vec<u32> {
    let mut result: Vec<u32> = vec![1];
    let mut b = bn_mod(base, m);
    let ebits = exp.len() * 32 - exp.last().map(|x| x.leading_zeros() as usize).unwrap_or(0);
    for i in 0..ebits {
        if (exp[i / 32] >> (i % 32)) & 1 == 1 {
            result = bn_mod(&bn_mul(&result, &b), m);
        }
        b = bn_mod(&bn_mul(&b, &b), m);
    }
    result
}

fn der_tlv(b: &[u8], off: usize) -> Option<(u8, usize, usize)> {
    let tag = *b.get(off)?;
    let l0 = *b.get(off + 1)?;
    let (len, hdr) = if l0 & 0x80 == 0 {
        (l0 as usize, 2)
    } else {
        let n = (l0 & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut v = 0usize;
        for i in 0..n {
            v = (v << 8) | *b.get(off + 2 + i)? as usize;
        }
        (v, 2 + n)
    };
    Some((tag, off + hdr, len))
}

/// 从 SPKI PEM 里取 (modulus, exponent) 的大端字节。
fn parse_rsa_pub_pem(pem: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let body: String = pem
        .lines()
        .filter(|l| !l.trim_start().starts_with("-----"))
        .collect::<Vec<_>>()
        .join("");
    let der = b64_decode(&body).ok_or("公钥 base64 解不开")?;
    let (t, s, l) = der_tlv(&der, 0).ok_or("公钥不是 DER")?;
    if t != 0x30 {
        return Err("公钥不是 SEQUENCE".into());
    }
    // 第 1 个子元素：算法 SEQUENCE → 跳过
    let (_, _, l1) = der_tlv(&der, s).ok_or("公钥缺算法段")?;
    let alg_total = (s + l1 - s).min(l); // 仅用于定位
    let _ = alg_total;
    let alg_end = {
        let (_, cs, cl) = der_tlv(&der, s).unwrap();
        cs + cl
    };
    // 第 2 个子元素：BIT STRING
    let (tb, bs, _bl) = der_tlv(&der, alg_end).ok_or("公钥缺 BIT STRING")?;
    if tb != 0x03 {
        return Err("公钥第 2 段不是 BIT STRING".into());
    }
    let inner = bs + 1; // 跳过 unused-bits 字节
    let (t2, s2, _l2) = der_tlv(&der, inner).ok_or("RSAPublicKey 解析失败")?;
    if t2 != 0x30 {
        return Err("RSAPublicKey 不是 SEQUENCE".into());
    }
    let (ta, na_s, na_l) = der_tlv(&der, s2).ok_or("缺 modulus")?;
    if ta != 0x02 {
        return Err("modulus 不是 INTEGER".into());
    }
    let mut n = der[na_s..na_s + na_l].to_vec();
    while n.first() == Some(&0) {
        n.remove(0);
    }
    let (te, e_s, e_l) = der_tlv(&der, na_s + na_l).ok_or("缺 exponent")?;
    if te != 0x02 {
        return Err("exponent 不是 INTEGER".into());
    }
    let mut e = der[e_s..e_s + e_l].to_vec();
    while e.first() == Some(&0) {
        e.remove(0);
    }
    Ok((n, e))
}

/// RSASSA-PKCS1-v1_5 + SHA-256 验签。
fn rsa_verify_sha256(pub_pem: &str, msg: &[u8], sig: &[u8]) -> Result<bool, String> {
    let (n_be, e_be) = parse_rsa_pub_pem(pub_pem)?;
    let k = n_be.len();
    let n = bn_from_be(&n_be);
    let e = bn_from_be(&e_be);
    let s = bn_from_be(sig);
    if bn_cmp(&s, &n) != std::cmp::Ordering::Less {
        return Ok(false);
    }
    let m = bn_modpow(&s, &e, &n);
    let em = bn_to_be(&m, k);
    let digest = sha256(msg);
    // DigestInfo prefix for SHA-256
    const PREFIX: [u8; 19] = [
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    let mut want = vec![0x00, 0x01];
    let t_len = k - 3 - PREFIX.len() - digest.len();
    if k < PREFIX.len() + digest.len() + 11 {
        return Ok(false);
    }
    want.extend(std::iter::repeat(0xffu8).take(t_len));
    want.push(0x00);
    want.extend_from_slice(&PREFIX);
    want.extend_from_slice(&digest);
    Ok(em == want)
}

// ---------- 6.3 updater.js 同款逻辑 ----------

fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canonical(&m[*k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        _ => serde_json::to_string(v).unwrap_or_default(),
    }
}

fn compare_version(a: &str, b: &str) -> i32 {
    let pa: Vec<i64> = a
        .trim_start_matches(['v', 'V'])
        .split(['.', '-'])
        .map(|x| x.parse::<i64>().unwrap_or(0))
        .collect();
    let pb: Vec<i64> = b
        .trim_start_matches(['v', 'V'])
        .split(['.', '-'])
        .map(|x| x.parse::<i64>().unwrap_or(0))
        .collect();
    for i in 0..pa.len().max(pb.len()) {
        let x = *pa.get(i).unwrap_or(&0);
        let y = *pb.get(i).unwrap_or(&0);
        if x > y {
            return 1;
        }
        if x < y {
            return -1;
        }
    }
    0
}

fn config_url() -> String {
    config_dir()
        .and_then(|d| std::fs::read(d.join("update.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("url").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn is_http_url(u: &str) -> bool {
    u.starts_with("http://") || u.starts_with("https://")
}

/// curl 下载到 dest（10 次重定向、限大小）。返回下载字节数。
fn curl_to(url: &str, dest: &Path, max_bytes: u64) -> Result<u64, String> {
    if !is_http_url(url) {
        return Err("只支持 http/https".into());
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = Command::new("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            "30",
            "--max-filesize",
            &max_bytes.to_string(),
            "-o",
            &dest.to_string_lossy(),
            url,
        ])
        .output()
        .map_err(|e| format!("调不起 curl：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.lines().last().unwrap_or("").trim().to_string();
        return Err(format!("下载失败：{msg}"));
    }
    std::fs::metadata(dest)
        .map(|m| m.len())
        .map_err(|e| e.to_string())
}

fn verify_manifest(manifest: &Value, current: &str) -> Result<Value, String> {
    let signed = manifest.get("signed").ok_or("清单缺少 signed")?;
    let sig_b64 = manifest
        .get("signature")
        .and_then(Value::as_str)
        .ok_or("清单缺少 signature")?;
    let pem_path = config_dir()
        .ok_or("找不到 config 目录")?
        .join("update-public.pem");
    let pem =
        std::fs::read_to_string(&pem_path).map_err(|_| "缺少更新公钥 config/update-public.pem")?;
    let sig = b64_decode(sig_b64).ok_or("签名不是 base64")?;
    let ok = rsa_verify_sha256(&pem, canonical(signed).as_bytes(), &sig).unwrap_or(false);
    if !ok {
        return Err("清单签名无效".into());
    }
    let version = signed.get("version").and_then(Value::as_str).unwrap_or("");
    let file = signed.get("file").and_then(Value::as_object);
    let file_ok = file
        .map(|f| {
            f.get("url")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                && f.get("sha256")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
        })
        .unwrap_or(false);
    if version.is_empty() || !file_ok {
        return Err("清单字段不完整".into());
    }
    let mut out = signed.clone();
    if let Some(o) = out.as_object_mut() {
        o.insert("newer".into(), json!(compare_version(version, current) > 0));
    }
    Ok(out)
}

// ---------- Tauri 命令 ----------

#[tauri::command]
pub fn update_state() -> Value {
    json!({ "root": updates_root().to_string_lossy(), "state": read_state(), "current": current_version() })
}

#[tauri::command]
pub fn update_check() -> Value {
    let url = config_url();
    if url.trim().is_empty() {
        let r = json!({
            "ok": false, "code": "NO_SERVER",
            "message": "未配置更新服务器。在 config/update.json 填 manifest.json 地址后再检查。",
            "current": current_version()
        });
        write_state(json!({ "lastCheck": r, "status": "error" }));
        return r;
    }
    let tmp = std::env::temp_dir().join(format!("hc-update-manifest-{}.json", std::process::id()));
    let res = (|| -> Result<Value, String> {
        curl_to(&url, &tmp, MAX_MANIFEST)?;
        let buf = std::fs::read(&tmp).map_err(|e| e.to_string())?;
        let manifest: Value =
            serde_json::from_slice(&buf).map_err(|e| format!("清单不是 JSON：{e}"))?;
        let signed = verify_manifest(&manifest, &current_version())?;
        let latest = signed
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let f = signed.get("file").cloned().unwrap_or(Value::Null);
        let file_url = f
            .get("url")
            .and_then(Value::as_str)
            .map(|s| {
                if is_http_url(s) {
                    s.to_string()
                } else {
                    // 相对 URL：按 manifest 地址补全（简化：取 url 最后一段目录）
                    match url.rfind('/') {
                        Some(i) => format!("{}{}", &url[..=i], s),
                        None => s.to_string(),
                    }
                }
            })
            .unwrap_or_default();
        let available = signed
            .get("newer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let result = json!({
            "ok": true, "current": current_version(), "latest": latest,
            "available": available, "manifest": signed, "fileUrl": file_url
        });
        write_state(
            json!({ "lastCheck": result, "status": if available { "available" } else { "uptodate" } }),
        );
        Ok(result)
    })();
    let _ = std::fs::remove_file(&tmp);
    match res {
        Ok(v) => v,
        Err(e) => {
            let r = json!({ "ok": false, "code": "CHECK_FAILED", "message": e, "current": current_version() });
            write_state(json!({ "lastCheck": r, "status": "error" }));
            r
        }
    }
}

#[tauri::command]
pub fn update_download(manifest: Value, file_url: String) -> Value {
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0");
    let ver: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = updates_root();
    let dest = dir.join(format!("update-{ver}.pkg"));
    let sha = manifest
        .get("file")
        .and_then(|f| f.get("sha256"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let size = manifest
        .get("file")
        .and_then(|f| f.get("size"))
        .and_then(Value::as_u64);
    let res = (|| -> Result<Value, String> {
        let n = curl_to(&file_url, &dest, 2 * 1024 * 1024 * 1024)?;
        let bytes = std::fs::read(&dest).map_err(|e| e.to_string())?;
        let got = hex(&sha256(&bytes));
        if !sha.is_empty() && got != sha {
            return Err("SHA-256 不符".into());
        }
        if let Some(sz) = size {
            if sz != n {
                return Err("文件大小不符".into());
            }
        }
        write_state(
            json!({ "status": "downloaded", "version": version, "package": dest.to_string_lossy(), "sha256": got, "size": n }),
        );
        Ok(json!({ "ok": true, "file": dest.to_string_lossy(), "sha256": got, "size": n }))
    })();
    res.unwrap_or_else(|e| json!({ "ok": false, "code": "DOWNLOAD_FAILED", "message": e }))
}

#[tauri::command]
pub fn update_stage(file: String, manifest: Value) -> Value {
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0");
    let ver: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = updates_root().join(format!("staged-{ver}"));
    let res = (|| -> Result<Value, String> {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let f = std::fs::File::open(&file).map_err(|e| format!("打不开安装包：{e}"))?;
        let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("不是 zip 包：{e}"))?;
        if zip.len() > 20000 {
            return Err("压缩包条目过多".into());
        }
        for i in 0..zip.len() {
            let mut e = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = e.name().replace('\\', "/");
            if name.is_empty() || name.ends_with('/') {
                continue;
            }
            if name.starts_with('/') || name.contains("../") || name.contains(':') {
                return Err(format!("压缩包路径不安全：{name}"));
            }
            let out = dir.join(&name);
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
        }
        // 只有一个顶层目录 → 当作 payload 根
        let mut root = dir.clone();
        let mut tops: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .filter_map(|x| x.ok().map(|e| e.path()))
            .collect();
        if tops.len() == 1 && tops[0].is_dir() {
            root = tops.remove(0);
        }
        let has_payload = [
            "hc-supervisor.exe",
            "hc-console-ui-svc.exe",
            "index.html",
            "ui-web",
        ]
        .iter()
        .any(|n| root.join(n).exists());
        if !has_payload {
            return Err("安装包缺少可执行文件或控制台文件".into());
        }
        let state = write_state(
            json!({ "status": "staged", "version": version, "package": file, "staged": root.to_string_lossy() }),
        );
        Ok(json!({ "ok": true, "staged": root.to_string_lossy(), "state": state }))
    })();
    res.unwrap_or_else(|e| json!({ "ok": false, "code": "STAGE_FAILED", "message": e }))
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[tauri::command]
pub fn update_apply() -> Value {
    let st = read_state();
    let staged = st
        .get("staged")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if staged.is_empty() || !Path::new(&staged).exists() {
        return json!({ "ok": false, "code": "NO_STAGE", "message": "没有已解包的更新" });
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            return json!({ "ok": false, "code": "NO_TARGET", "message": format!("取不到当前程序路径：{e}") })
        }
    };
    let target = match exe.parent() {
        Some(p) => p.to_path_buf(),
        None => return json!({ "ok": false, "code": "NO_TARGET", "message": "没有目标目录" }),
    };
    let exe_name = exe
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let backup = target
        .parent()
        .map(|p| p.join(format!("rollback-{}", now_iso())))
        .unwrap_or_else(|| target.join(format!("rollback-{}", now_iso())));
    // stage 位于目标目录的 updates\\ 下：脚本先把旧目录整体移到备份位置，之后必须改从备份目录里取 staged 包，
    // 否则 Move-Item 之后 Copy-Item 的源路径已不存在（try 内失败 → 自动还原并 exit 1）。
    let staged_after = match Path::new(&staged).strip_prefix(&target) {
        Ok(rel) => backup.join(rel).to_string_lossy().to_string(),
        Err(_) => staged.clone(),
    };
    let script = updates_root().join(format!("apply-{}.ps1", now_ms()));
    let body = format!(
        "$ErrorActionPreference = 'Stop'\n$target = {t}\n$stage = {s}\n$backup = {b}\n$exe = Join-Path $target {e}\n[Environment]::CurrentDirectory = [IO.Path]::GetDirectoryName($target)\nSet-Location -LiteralPath ([Environment]::CurrentDirectory)\nWait-Process -Id {pid} -Timeout 60 -ErrorAction SilentlyContinue\nif (!(Test-Path -LiteralPath $target)) {{ throw 'target directory missing' }}\n$moved = $false\nfor ($i = 0; $i -lt 40; $i++) {{ try {{ Move-Item -LiteralPath $target -Destination $backup -Force -ErrorAction Stop; $moved = $true; break }} catch {{ Start-Sleep -Milliseconds 500 }} }}\nif (-not $moved) {{ throw 'move target failed' }}\ntry {{\n  New-Item -ItemType Directory -Path $target -Force | Out-Null\n  Copy-Item -Path (Join-Path $stage '*') -Destination $target -Recurse -Force\n  Start-Process -FilePath $exe -WorkingDirectory $target\n  Start-Sleep -Seconds 8\n  $p = Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($exe)) -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -and ($_.Path -ieq $exe) }}\n  if (-not $p) {{ throw 'new version did not start' }}\n  exit 0\n}} catch {{\n  if (Test-Path -LiteralPath $target) {{ Remove-Item -LiteralPath $target -Recurse -Force }}\n  Move-Item -LiteralPath $backup -Destination $target -Force\n  exit 1\n}}\n",
        t = ps_quote(&target.to_string_lossy()),
        s = ps_quote(&staged_after),
        b = ps_quote(&backup.to_string_lossy()),
        e = ps_quote(&exe_name),
        pid = std::process::id()
    );
    let _ = std::fs::write(&script, format!("\u{feff}{body}"));
    write_state(
        json!({ "status": "applying", "version": st.get("version").cloned().unwrap_or(Value::Null), "backup": backup.to_string_lossy(), "script": script.to_string_lossy() }),
    );
    let script_s = script.to_string_lossy().to_string();
    match Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script_s.as_str(),
        ])
        .spawn()
    {
        Ok(_) => {
            json!({ "ok": true, "script": script.to_string_lossy(), "backup": backup.to_string_lossy() })
        }
        Err(e) => json!({ "ok": false, "code": "APPLY_FAILED", "message": e.to_string() }),
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[tauri::command]
pub fn update_rollback() -> Value {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            return json!({ "ok": false, "code": "NO_TARGET", "message": format!("取不到当前程序路径：{e}") })
        }
    };
    let target = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    // apply 把旧版本备份到「目标目录的上一级」：rollback-<时间戳>（不是 updates\）。
    // 回滚扫描必须在上一级目录找，否则重启后在新版本里点回滚永远 NO_BACKUP。
    let scan_dir = target
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| target.clone());
    let mut backups: Vec<PathBuf> = std::fs::read_dir(&scan_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().starts_with("rollback-"))
                        .unwrap_or(false)
                        && p.is_dir()
                })
                .collect()
        })
        .unwrap_or_default();
    if backups.is_empty() {
        return json!({ "ok": false, "code": "NO_BACKUP", "message": "没有可回滚的备份" });
    }
    backups.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    let backup = backups.pop().unwrap();
    let exe_name = exe
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let script = scan_dir.join(format!("rollback-{}.ps1", now_ms()));
    let failed = scan_dir.join(format!("failed-{}", now_ms()));
    let body = format!(
        "$ErrorActionPreference = 'Stop'\n$target = {t}\n$backup = {b}\n$failed = {f}\n[Environment]::CurrentDirectory = [IO.Path]::GetDirectoryName($target)\nSet-Location -LiteralPath ([Environment]::CurrentDirectory)\nWait-Process -Id {pid} -Timeout 60 -ErrorAction SilentlyContinue\nif (Test-Path -LiteralPath $target) {{\n  $m = $false\n  for ($i = 0; $i -lt 40; $i++) {{ try {{ Move-Item -LiteralPath $target -Destination $failed -Force -ErrorAction Stop; $m = $true; break }} catch {{ Start-Sleep -Milliseconds 500 }} }}\n  if (-not $m) {{ throw 'move target failed' }}\n}}\n$m2 = $false\nfor ($i = 0; $i -lt 40; $i++) {{ try {{ Move-Item -LiteralPath $backup -Destination $target -Force -ErrorAction Stop; $m2 = $true; break }} catch {{ Start-Sleep -Milliseconds 500 }} }}\nif (-not $m2) {{ throw 'restore backup failed' }}\nStart-Process -FilePath (Join-Path $target {e}) -WorkingDirectory $target\n",
        t = ps_quote(&target.to_string_lossy()),
        b = ps_quote(&backup.to_string_lossy()),
        f = ps_quote(&failed.to_string_lossy()),
        e = ps_quote(&exe_name),
        pid = std::process::id()
    );
    let _ = std::fs::write(&script, format!("\u{feff}{body}"));
    write_state(
        json!({ "status": "rollingback", "backup": backup.to_string_lossy(), "script": script.to_string_lossy() }),
    );
    let script_s = script.to_string_lossy().to_string();
    match Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script_s.as_str(),
        ])
        .spawn()
    {
        Ok(_) => json!({ "ok": true, "backup": backup.to_string_lossy() }),
        Err(e) => json!({ "ok": false, "code": "ROLLBACK_FAILED", "message": e.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_vector() {
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn bn_modpow_small() {
        // 2^10 mod 1000 = 24
        assert_eq!(bn_modpow(&[2], &[10], &[1000]), vec![24]);
        // 3^200 mod 50 = 3^200 mod 50 → 3^20=... 用逐次手算不值，改验费马小定理：2^12 mod 13 = 1
        assert_eq!(bn_modpow(&[2], &[12], &[13]), vec![1]);
    }

    #[test]
    fn version_compare_like_old() {
        assert_eq!(compare_version("1.2.0", "1.1.9"), 1);
        assert_eq!(compare_version("v1.0", "1.0.0"), 0);
        assert_eq!(compare_version("1.0", "2.0"), -1);
    }

    #[test]
    fn canonical_sorts_object_keys() {
        let v = json!({"b": 1, "a": [1, {"z": true, "y": "x"}]});
        assert_eq!(canonical(&v), r#"{"a":[1,{"y":"x","z":true}],"b":1}"#);
    }

    #[test]
    fn check_without_server_is_no_server() {
        // config/update.json 的 url 留空 → NO_SERVER（不假装已检查）
        let r = update_check();
        assert_eq!(r["ok"], false);
        assert_eq!(r["code"], "NO_SERVER");
        assert_eq!(r["current"], current_version());
    }
}
