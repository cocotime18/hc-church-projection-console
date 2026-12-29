//! DirectWrite 字体层（docs/05 §1、P3-1）。
//!
//! 1. 加载私有字体：把 `content/fonts/**` 下的 ttf/otf/ttc 用 `AddFontResourceExW(FR_PRIVATE)` 挂进本进程，
//!    DirectWrite 系统字体集合即可枚举/排版这些字体（不改系统、不装字体）。
//! 2. 别名表：旧版用 `@font-face` 把「旧版内部名」（syhtnormal / jiangXiZhuoKai / yshbt …）和
//!    `_fonts_meta.json` 的 `family` 映射到字体文件。这里把别名 → 字体真实 family 名（DWrite 读文件得到）。
//! 3. `resolve_family`：指定字体 → 别名 → `Microsoft YaHei` → 首个可用字族。

use hc_base::err::{HcError, Result};
use hc_base::paths::Paths;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteFontFace3, IDWriteFontFile,
    IDWriteLocalizedStrings, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FACE_TYPE,
    DWRITE_FONT_FILE_TYPE, DWRITE_FONT_SIMULATIONS_NONE,
    DWRITE_INFORMATIONAL_STRING_TYPOGRAPHIC_FAMILY_NAMES,
    DWRITE_INFORMATIONAL_STRING_WIN32_FAMILY_NAMES,
};
use windows::Win32::Graphics::Gdi::{AddFontResourceExW, RemoveFontResourceExW, FR_PRIVATE};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// 旧版 `main.js` 的 `FONT_ALIAS_FILES`（旧版内部名 → 文件），外加旧 `display.html` 的 @font-face 名。
const ALIAS_FILES: &[(&str, &str)] = &[
    ("syhtnormal", "builtin/SourceHanSansCN-Normal.otf"),
    ("syht-normal", "builtin/SourceHanSansCN-Normal.otf"),
    ("syhtbold", "builtin/SourceHanSansCN-Normal.otf"),
    ("syht-bold", "builtin/SourceHanSansCN-Normal.otf"),
    ("SourceHanSansCN", "builtin/SourceHanSansCN-Normal.otf"),
    ("systnormal", "builtin/SourceHanSerifCN-Medium.otf"),
    ("systbold", "builtin/SourceHanSerifCN-Medium.otf"),
    ("syst-normal", "builtin/SourceHanSerifCN-Medium.otf"),
    ("syst-bold", "builtin/SourceHanSerifCN-Medium.otf"),
    ("jiangXiZhuoKai", "builtin/江西拙楷.ttf"),
    ("wenZhangShuFang", "builtin/问藏书房.ttf"),
    ("yshbt", "builtin/优设标题黑.ttf"),
    ("alipuhuiti", "builtin/Alibaba-PuHuiTi-Regular.otf"),
    ("kzgdht", "builtin/kzgdht.ttf"),
    ("poppins", "builtin/Poppins-Bold.ttf"),
    ("ZeitLight", "builtin/Zeit-Light.otf"),
    ("Myfrida", "builtin/Myfrida Bold-Italic.otf"),
    ("pacifico", "builtin/pacifico.ttf"),
    ("round_pop", "builtin/gomarice_round_pop.ttf"),
    ("jianke", "builtin/font_335448_i2m88q76oa40wwmi.ttf"),
    // 旧版包里的 BiauKai（macOS 标楷体）在 Windows 没有，旧版用系统楷体兜底
    ("BiauKai", "C:/Windows/Fonts/simkai.ttf"),
];

/// 字重/字形后缀词（6.3 数据把「族名 + 字重」当字体名写，如「思源宋体 CN Medium」）。
const WEIGHT_WORDS: &[&str] = &[
    "medium", "normal", "regular", "bold", "light", "semibold", "heavy", "italic",
];

/// 字体目录：`fontsRoot` 指向 `content` 时取 `content/fonts`；已指向 fonts 目录则原样用。
fn fonts_dir() -> Option<PathBuf> {
    let root = Paths::discover().ok()?.fonts_root;
    if root
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("fonts"))
    {
        Some(root)
    } else {
        Some(root.join("fonts"))
    }
}

fn to_wide(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// 递归收集字体文件（ttf/otf/ttc）。
#[allow(dead_code)]
fn collect_fonts(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() {
            collect_fonts(&p, out);
        } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            if matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc") {
                out.push(p);
            }
        }
    }
}

/// 读本地化字符串：优先 en-us，其次第 0 条。
fn read_localized(ls: &IDWriteLocalizedStrings) -> Option<String> {
    // SAFETY: ls 由 DirectWrite 返回且存活；索引来自 API 自身。
    unsafe {
        let mut idx = 0u32;
        let mut exists = BOOL(0);
        let wide: Vec<u16> = "en-us".encode_utf16().chain(std::iter::once(0)).collect();
        let mut use_idx = 0u32;
        if ls
            .FindLocaleName(PCWSTR::from_raw(wide.as_ptr()), &mut idx, &mut exists)
            .is_ok()
            && exists.as_bool()
        {
            use_idx = idx;
        }
        let len = ls.GetStringLength(use_idx).ok()?;
        let mut buf = vec![0u16; len as usize + 1];
        ls.GetString(use_idx, &mut buf).ok()?;
        let s = String::from_utf16_lossy(&buf[..len as usize]);
        if s.trim().is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// 读一个字族的全部本地化名（去空白、去重）：6.3 数据里写的是中文名（如「思源宋体 CN Medium」「微软雅黑」），
/// DWrite 主名却是 en-us（Source Han Serif CN Medium），需要靠这些别名对回去。
fn read_all_localized(ls: &IDWriteLocalizedStrings) -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: ls 存活；索引范围来自 GetCount。
    unsafe {
        let n = ls.GetCount();
        for i in 0..n {
            let Ok(len) = ls.GetStringLength(i) else {
                continue;
            };
            let mut buf = vec![0u16; len as usize + 1];
            if ls.GetString(i, &mut buf).is_err() {
                continue;
            }
            let s = String::from_utf16_lossy(&buf[..len as usize]);
            let s = s.trim().to_string();
            if !s.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&s)) {
                out.push(s);
            }
        }
    }
    out
}

/// 用 DWrite 读字体文件第 0 个 face 的 family 名（Win32 名优先，退回排版名）。
fn real_family_name(factory: &IDWriteFactory, path: &Path) -> Option<String> {
    let wide = to_wide(path);
    // SAFETY: 路径串本地存活；返回的接口由局部变量持有。
    let file: IDWriteFontFile = unsafe {
        factory
            .CreateFontFileReference(PCWSTR::from_raw(wide.as_ptr()), None)
            .ok()?
    };
    let mut supported = BOOL(0);
    let mut file_type = DWRITE_FONT_FILE_TYPE(0);
    let mut face_type = DWRITE_FONT_FACE_TYPE(0);
    let mut faces = 0u32;
    // SAFETY: 输出指针均指向本地变量。
    unsafe {
        file.Analyze(
            &mut supported,
            &mut file_type,
            Some(&mut face_type),
            &mut faces,
        )
        .ok()?
    };
    if !supported.as_bool() {
        return None;
    }
    // SAFETY: file 存活；face_type 来自 Analyze。
    let face = unsafe {
        factory
            .CreateFontFace(face_type, &[Some(file)], 0, DWRITE_FONT_SIMULATIONS_NONE)
            .ok()?
    };
    // IDWriteFontFace 基接口不带名字查询；Win8+ 的 IDWriteFontFace3 才有 GetInformationalStrings
    let face3: IDWriteFontFace3 = face.cast().ok()?;
    for id in [
        DWRITE_INFORMATIONAL_STRING_WIN32_FAMILY_NAMES,
        DWRITE_INFORMATIONAL_STRING_TYPOGRAPHIC_FAMILY_NAMES,
    ] {
        let mut strings: Option<IDWriteLocalizedStrings> = None;
        let mut exists = BOOL(0);
        // SAFETY: face 存活；strings/exists 为本地可写变量。
        let ok = unsafe { face3.GetInformationalStrings(id, &mut strings, &mut exists) };
        if ok.is_ok() && exists.as_bool() {
            if let Some(ls) = strings {
                if let Some(name) = read_localized(&ls) {
                    return Some(name);
                }
            }
        }
    }
    None
}

pub struct FontRegistry {
    factory: IDWriteFactory,
    system: RefCell<IDWriteFontCollection>,
    families: Vec<String>,
    families_lower: Vec<String>,
    /// 别名（小写）→ (真实字族名, 字体文件)；用到的字体才懒加载挂进进程
    aliases: Vec<(String, String, PathBuf)>,
    /// 系统字族的非英文（如 zh-cn）本地化名（小写）→ 主字族名
    locale_names: Vec<(String, String)>,
    /// 真实字族名（小写）→ 字体文件（按需注册用）
    pending: Vec<(String, PathBuf)>,
    /// 本进程用 AddFontResourceExW 挂进来的字体文件（Drop 时卸载）
    added_fonts: RefCell<Vec<PathBuf>>,
}

impl FontRegistry {
    /// P10 性能：启动时不再把 content/fonts 下 160MB+ 字体全部挂进进程，
    /// 只枚举系统字族 + 解析别名目标；真正 resolve_family 使用到某字体时才 AddFontResourceExW 并刷新集合。
    pub fn new() -> Result<FontRegistry> {
        // SAFETY: COM 初始化按线程调用；已初始化（RPC_E_CHANGED_MODE 等）时忽略错误。
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // 1) DWrite 工厂 + 系统字体集合（暂不挂私有字体）
        // SAFETY: DWriteCreateFactory 返回共享工厂，接口类型由泛型 T 决定。
        let factory: IDWriteFactory = unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| HcError::Invalid(format!("DWriteCreateFactory: {e}")))?
        };
        let mut coll: Option<IDWriteFontCollection> = None;
        // SAFETY: 传出的指针由本地 Option 持有，调用期间有效。
        unsafe {
            factory
                .GetSystemFontCollection(&mut coll, false)
                .map_err(|e| HcError::Invalid(format!("GetSystemFontCollection: {e}")))?;
        }
        let system = coll.ok_or_else(|| HcError::Invalid("系统字体集合为空".into()))?;

        let mut families = Vec::new();
        let mut locale_names: Vec<(String, String)> = Vec::new();
        // SAFETY: 系统字体集合只读枚举；索引范围来自 GetFontFamilyCount。
        unsafe {
            let n = system.GetFontFamilyCount();
            for i in 0..n {
                let Ok(fam) = system.GetFontFamily(i) else {
                    continue;
                };
                let Ok(names) = fam.GetFamilyNames() else {
                    continue;
                };
                if let Some(s) = read_localized(&names) {
                    for alt in read_all_localized(&names) {
                        let low = alt.to_lowercase();
                        if low != s.to_lowercase() && !locale_names.iter().any(|(k, _)| k == &low) {
                            locale_names.push((low, s.clone()));
                        }
                    }
                    if !families.contains(&s) {
                        families.push(s);
                    }
                }
            }
        }

        // 2) 别名 → (真实字族名, 字体文件)；不挂载，只登记
        let mut aliases: Vec<(String, String, PathBuf)> = Vec::new();
        let mut pending: Vec<(String, PathBuf)> = Vec::new();
        let mut resolved_files: Vec<(PathBuf, Option<String>)> = Vec::new();
        let mut alias_targets: Vec<(String, PathBuf)> = Vec::new();
        let fonts_root = fonts_dir();
        if let Some(dir) = &fonts_root {
            for (alias, rel) in ALIAS_FILES {
                alias_targets.push((alias.to_string(), dir.join(rel)));
            }
            let meta_path = dir.join("builtin/_fonts_meta.json");
            if let Ok(raw) = std::fs::read(&meta_path) {
                if let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&raw) {
                    for item in arr {
                        let alias = item.get("family").and_then(|v| v.as_str()).unwrap_or("");
                        let file = item.get("file").and_then(|v| v.as_str()).unwrap_or("");
                        if !alias.trim().is_empty() && !file.trim().is_empty() {
                            alias_targets.push((alias.to_string(), dir.join("builtin").join(file)));
                        }
                    }
                }
            }
        }
        for (alias, path) in &alias_targets {
            if !path.is_file() {
                continue;
            }
            let real = match resolved_files.iter().find(|(p, _)| p == path) {
                Some((_, r)) => r.clone(),
                None => {
                    let r = real_family_name(&factory, path);
                    resolved_files.push((path.clone(), r.clone()));
                    r
                }
            };
            if let Some(real) = real {
                let a = alias.trim().to_lowercase();
                if !a.is_empty() && !aliases.iter().any(|(x, _, _)| x == &a) {
                    aliases.push((a, real.clone(), path.clone()));
                }
                let rlow = real.to_lowercase();
                if !pending.iter().any(|(f, _)| f == &rlow) {
                    pending.push((rlow, path.clone()));
                }
                if !families.iter().any(|f| f.eq_ignore_ascii_case(&real)) {
                    families.push(real);
                }
            }
        }
        families.sort_by_key(|s| s.to_lowercase());
        let families_lower: Vec<String> = families.iter().map(|s| s.to_lowercase()).collect();

        Ok(FontRegistry {
            factory,
            system: RefCell::new(system),
            families,
            families_lower,
            aliases,
            locale_names,
            pending,
            added_fonts: RefCell::new(Vec::new()),
        })
    }

    fn ensure_font(&self, path: &Path) {
        if self.added_fonts.borrow().iter().any(|p| p == path) {
            return;
        }
        let wide = to_wide(path);
        // SAFETY: 宽字符串以 0 结尾并在调用期间存活。
        let n = unsafe { AddFontResourceExW(PCWSTR::from_raw(wide.as_ptr()), FR_PRIVATE, None) };
        if n > 0 {
            self.added_fonts.borrow_mut().push(path.to_path_buf());
            let mut coll: Option<IDWriteFontCollection> = None;
            // SAFETY: 重新取包含新挂字体的系统集合，替换旧集合。
            unsafe {
                if self
                    .factory
                    .GetSystemFontCollection(&mut coll, false)
                    .is_ok()
                {
                    if let Some(c) = coll {
                        *self.system.borrow_mut() = c;
                    }
                }
            }
        }
    }

    pub fn factory(&self) -> &IDWriteFactory {
        &self.factory
    }

    /// 当前系统字体集合（克隆 COM 接口；懒加载字体后自动是最新集合）。
    pub fn system_collection(&self) -> IDWriteFontCollection {
        self.system.borrow().clone()
    }

    pub fn families(&self) -> &[String] {
        &self.families
    }

    pub fn family_count(&self) -> usize {
        self.families.len()
    }

    /// 本进程已按需挂入的私有字体文件数。
    pub fn private_font_files(&self) -> usize {
        self.added_fonts.borrow().len()
    }

    /// 字族是否存在（忽略大小写）。
    pub fn has_family(&self, name: &str) -> bool {
        let low = name.trim().to_lowercase();
        self.families_lower.contains(&low)
    }

    /// 别名数。
    pub fn alias_count(&self) -> usize {
        self.aliases.len()
    }

    /// 别名（旧版 @font-face 名）→ 真实字族名。
    pub fn alias_target(&self, alias: &str) -> Option<&str> {
        let low = alias.trim().to_lowercase();
        self.aliases
            .iter()
            .find(|(a, _, _)| a == &low)
            .map(|(_, r, _)| r.as_str())
    }

    /// DWrite 系统集合里是否真有这个字族（CreateTextFormat 只认集合里的名字）。
    fn dwrite_family_exists(&self, name: &str) -> bool {
        let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut idx = 0u32;
        let mut exists = BOOL(0);
        // SAFETY: 宽字符串调用期间存活；输出变量为本地。
        let ok = unsafe {
            self.system
                .borrow()
                .FindFamilyName(PCWSTR::from_raw(w.as_ptr()), &mut idx, &mut exists)
        };
        ok.is_ok() && exists.as_bool()
    }

    /// 别名/文件读出来的族名若集合里没有（如「Source Han Serif CN Medium」实际只有「Source Han Serif CN」），
    /// 去掉字重后缀再找。
    fn usable_family(&self, real: &str) -> String {
        if self.dwrite_family_exists(real) {
            return real.to_string();
        }
        if let Some((head, tail)) = real.rsplit_once(' ') {
            if WEIGHT_WORDS.iter().any(|w| w.eq_ignore_ascii_case(tail)) {
                let head = head.trim_end();
                if self.dwrite_family_exists(head) {
                    return head.to_string();
                }
            }
        }
        real.to_string()
    }

    /// 回退链：指定字体（真实字族名或旧版别名）→ 按需挂该字体 → `Microsoft YaHei` → 首个可用字族。
    pub fn resolve_family(&self, requested: &str) -> String {
        let req = requested.trim();
        if !req.is_empty() {
            let low = req.to_lowercase();
            if let Some((_, real, path)) = self.aliases.iter().find(|(a, _, _)| a == &low) {
                self.ensure_font(path);
                return self.usable_family(real);
            }
            if let Some((_, path)) = self.pending.iter().find(|(f, _)| f == &low) {
                self.ensure_font(path);
            }
            if self.has_family(req) {
                return self.usable_family(req);
            }
            // 6.3 数据用中文本地化名（如「思源宋体 CN Medium」「微软雅黑」）→ 对回 DWrite 主名
            if let Some((_, real)) = self.locale_names.iter().find(|(k, _)| k == &low) {
                return self.usable_family(real);
            }
            // 「<族名> <字重名>」写法（如「思源宋体 CN Medium」）：去掉字重后缀再对一次
            if let Some((head, tail)) = low.rsplit_once(' ') {
                if WEIGHT_WORDS.contains(&tail) {
                    let head = head.trim_end();
                    if let Some((_, real)) = self.locale_names.iter().find(|(k, _)| k == head) {
                        return self.usable_family(real);
                    }
                    if self.has_family(head) {
                        return self.usable_family(head);
                    }
                }
            }
        }
        const FALLBACK: &str = "Microsoft YaHei";
        if self.has_family(FALLBACK) {
            return FALLBACK.to_string();
        }
        self.families
            .first()
            .cloned()
            .unwrap_or_else(|| FALLBACK.to_string())
    }
}

impl Drop for FontRegistry {
    fn drop(&mut self) {
        for f in self.added_fonts.borrow().iter() {
            let wide = to_wide(f);
            // SAFETY: 宽字符串本地存活；只卸载本进程自己用 FR_PRIVATE 挂的字体。
            unsafe {
                let _ = RemoveFontResourceExW(PCWSTR::from_raw(wide.as_ptr()), FR_PRIVATE.0, None);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwrite_enumerates_system_fonts_and_resolves_fallback() {
        let reg = FontRegistry::new().unwrap();
        assert!(
            reg.family_count() > 20,
            "系统字体数 = {}",
            reg.family_count()
        );
        // 常见中文字体（Windows 自带）
        assert!(reg.has_family("Microsoft YaHei"), "应有微软雅黑");
        assert!(reg.has_family("microsoft yahei"), "忽略大小写");
        assert_eq!(reg.resolve_family("Microsoft YaHei"), "Microsoft YaHei");
        assert_eq!(reg.resolve_family("不存在的字体XYZ"), "Microsoft YaHei");
        assert_eq!(reg.resolve_family(""), "Microsoft YaHei");
        // 6.3 数据写中文本地化名：微软雅黑 / 思源宋体 CN Medium 要解析到对应字族，不能落回 YaHei
        if reg.locale_names.iter().any(|(k, _)| k == "微软雅黑") {
            assert_eq!(reg.resolve_family("微软雅黑"), "Microsoft YaHei");
        }
        if reg.has_family("Source Han Serif CN") {
            assert_eq!(
                reg.resolve_family("思源宋体 CN Medium"),
                "Source Han Serif CN"
            );
        }
    }

    #[test]
    fn private_fonts_registered_and_aliases_resolve() {
        let meta = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../content/fonts/builtin/_fonts_meta.json");
        if !meta.is_file() {
            eprintln!("skip: optional local builtin fonts not present in content/fonts/builtin");
            return;
        }
        let reg = FontRegistry::new().unwrap();
        assert_eq!(
            reg.private_font_files(),
            0,
            "启动时不应预挂 content/fonts 全部字体（按需懒加载）"
        );
        assert!(reg.alias_count() >= 15, "别名数 = {}", reg.alias_count());
        // 旧节目单里真实用到的别名：syhtnormal / jiangXiZhuoKai / yshbt
        for alias in [
            "syhtnormal",
            "jiangXiZhuoKai",
            "yshbt",
            "alipuhuiti",
            "wenZhangShuFang",
        ] {
            let real = reg.alias_target(alias);
            assert!(real.is_some(), "别名 {alias} 应解析到真实字族");
            let fam = reg.resolve_family(alias);
            assert!(reg.has_family(&fam), "解析出的字族 {fam} 应在字族表里");
            assert_ne!(fam, "Microsoft YaHei", "{alias} 不应落到回退字体");
        }
        // 大小写不敏感
        assert_eq!(
            reg.resolve_family("SYHTNORMAL"),
            reg.resolve_family("syhtnormal")
        );
        // 别名指向的字体真的能被 DWrite 拿来排版（不是豆腐块）
        assert!(
            reg.private_font_files() >= 1 && reg.private_font_files() <= 8,
            "只应懒加载用到的几个字体，实际 {}",
            reg.private_font_files()
        );
        assert!(
            reg.family_count() > 50,
            "登记私有字族后字族数 = {}",
            reg.family_count()
        );
    }
}
