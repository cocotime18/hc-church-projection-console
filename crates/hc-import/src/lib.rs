//! P9-4：场次包（.pect/.pcast 容器）/ PPTX 导出 / 竖拼长图（P9-6 PPT 放映脚本在 tools/）。
//!
//! 容器用 zip：`manifest.json`（`{format:"hc-session-pack",version:1,kind:"pect"|"pcast",plan,sections…}`）
//! 加 `files/<相对路径>`（媒体/背景等附件）；导入时校验 manifest 后原样取回 plan 与附件，导出→再导入语义一致。
//! PPTX：最小合法 OOXML 包（[Content_Types].xml、_rels/.rels、ppt/presentation.xml、presentation rels、
//! 每页 `ppt/slides/slideN.xml` + rels），标题页 + 每张幻灯片一个标题/正文文本框；不依赖 Office，WPS/PowerPoint 可开。
//! 长图：把已渲染的页面 PNG 逐张纵向拼接（同宽或按最大宽居中）输出 PNG。

#![forbid(unsafe_code)]

pub mod legacy_plan;
pub use legacy_plan::{convert_legacy_plan, html2text};
pub mod compat;
pub mod portable;

use serde_json::{json, Value};
use std::io::{Cursor, Read, Write};

pub const CRATE_READY: bool = true;

/// 旧版 PC 节目单（`{list:[…]}`）还是新 plan（`{items:[…]}`）？
pub fn is_legacy_plan(v: &Value) -> bool {
    !v.get("items").map(Value::is_array).unwrap_or(false)
        && v.get("list").map(Value::is_array).unwrap_or(false)
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            _ => o.push(c),
        }
    }
    o
}

/// 导出最小合法 PPTX：`slides` 每张是一组文本行（第一行当标题，其余当正文）。返回 zip 字节。
///
/// 之前只写了 presentation + slide，没有 theme / slideMaster / slideLayout，schema 不完整，
/// PowerPoint/WPS 打开直接报「文件遇到错误」。这里补齐最小合法包结构（1 个空白母版 + 1 个版式 + Office 主题），
/// 正文按行拆成独立 `<a:p>`，避免 `<a:t>` 里塞裸换行。
pub fn build_pptx(doc_title: &str, slides: &[Vec<String>]) -> Result<Vec<u8>, String> {
    if slides.is_empty() {
        return Err("PPTX 至少需要 1 页".into());
    }
    let mut cur = Cursor::new(Vec::new());
    let mut zw = zip::ZipWriter::new(&mut cur);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let put = |zw: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
               name: &str,
               data: &[u8]|
     -> Result<(), String> {
        zw.start_file(name, opts).map_err(|e| e.to_string())?;
        zw.write_all(data).map_err(|e| e.to_string())?;
        Ok(())
    };
    let n = slides.len();
    let mut ct = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>
<Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>
<Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>
"#,
    );
    for i in 1..=n {
        ct.push_str(&format!(
            r#"<Override PartName="/ppt/slides/slide{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
"#
        ));
    }
    ct.push_str("</Types>");

    // 母版 id=2147483648，版式 id=2147483649；rId1 给母版，幻灯片从 rId2 起。
    let mut pres = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" saveSubsetFonts="1">
<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
<p:sldIdLst>
"#,
    );
    for i in 1..=n {
        pres.push_str(&format!(
            r#"<p:sldId id="{}" r:id="rId{}"/>"#,
            255 + i,
            i + 1
        ));
    }
    pres.push_str("</p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>");

    let mut prels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>
"#,
    );
    for i in 1..=n {
        prels.push_str(&format!(
            r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i}.xml"/>
"#,
            i + 1
        ));
    }
    prels.push_str("</Relationships>");

    let empty_tree = r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree>"#;

    let master = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>{empty_tree}</p:cSld>
<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>
<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>
<p:txStyles>
<p:titleStyle><a:lvl1pPr algn="l"><a:defRPr sz="4400" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/><a:ea typeface="+mj-ea"/><a:cs typeface="+mj-cs"/></a:defRPr></a:lvl1pPr></p:titleStyle>
<p:bodyStyle><a:lvl1pPr marL="0" indent="0"><a:defRPr sz="2800" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl1pPr></p:bodyStyle>
<p:otherStyle><a:defPPr><a:defRPr lang="zh-CN"/></a:defPPr></p:otherStyle>
</p:txStyles>
</p:sldMaster>"#
    );
    let master_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>
</Relationships>"#;
    let layout = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank" preserve="1">
<p:cSld name="空白">{empty_tree}</p:cSld>
<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>
</p:sldLayout>"#
    );
    let layout_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>
</Relationships>"#;
    let theme = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office Theme">
<a:themeElements>
<a:clrScheme name="Office">
<a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
<a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
<a:dk2><a:srgbClr val="1F497D"/></a:dk2>
<a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
<a:accent1><a:srgbClr val="4F81BD"/></a:accent1>
<a:accent2><a:srgbClr val="C0504D"/></a:accent2>
<a:accent3><a:srgbClr val="9BBB59"/></a:accent3>
<a:accent4><a:srgbClr val="8064A2"/></a:accent4>
<a:accent5><a:srgbClr val="4BACC6"/></a:accent5>
<a:accent6><a:srgbClr val="F79646"/></a:accent6>
<a:hlink><a:srgbClr val="0000FF"/></a:hlink>
<a:folHlink><a:srgbClr val="800080"/></a:folHlink>
</a:clrScheme>
<a:fontScheme name="Office">
<a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>
<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont>
</a:fontScheme>
<a:fmtScheme name="Office">
<a:fillStyleLst>
<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
</a:fillStyleLst>
<a:lnStyleLst>
<a:ln w="9525" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln>
<a:ln w="25400" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln>
<a:ln w="38100" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln>
</a:lnStyleLst>
<a:effectStyleLst>
<a:effectStyle><a:effectLst/></a:effectStyle>
<a:effectStyle><a:effectLst/></a:effectStyle>
<a:effectStyle><a:effectLst/></a:effectStyle>
</a:effectStyleLst>
<a:bgFillStyleLst>
<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
</a:bgFillStyleLst>
</a:fmtScheme>
</a:themeElements>
<a:objectDefaults/>
<a:extraClrSchemeLst/>
</a:theme>"#;

    put(&mut zw, "[Content_Types].xml", ct.as_bytes())?;
    put(
        &mut zw,
        "_rels/.rels",
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#,
    )?;
    put(&mut zw, "ppt/presentation.xml", pres.as_bytes())?;
    put(&mut zw, "ppt/_rels/presentation.xml.rels", prels.as_bytes())?;
    put(
        &mut zw,
        "ppt/slideMasters/slideMaster1.xml",
        master.as_bytes(),
    )?;
    put(
        &mut zw,
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        master_rels.as_bytes(),
    )?;
    put(
        &mut zw,
        "ppt/slideLayouts/slideLayout1.xml",
        layout.as_bytes(),
    )?;
    put(
        &mut zw,
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        layout_rels.as_bytes(),
    )?;
    put(&mut zw, "ppt/theme/theme1.xml", theme.as_bytes())?;
    for (idx, lines) in slides.iter().enumerate() {
        let i = idx + 1;
        let mut title_paras = String::new();
        let mut title_text = lines.first().map(String::as_str).unwrap_or("");
        if title_text.trim().is_empty() {
            title_text = " ";
        }
        title_paras.push_str(&format!(
            r#"<a:p><a:r><a:rPr lang="zh-CN" sz="4000" b="1"/><a:t>{}</a:t></a:r></a:p>"#,
            xml_escape(title_text)
        ));
        let mut body_paras = String::new();
        let mut body_count = 0usize;
        for l in lines.iter().skip(1) {
            let t = if l.trim().is_empty() { " " } else { l.as_str() };
            body_paras.push_str(&format!(
                r#"<a:p><a:r><a:rPr lang="zh-CN" sz="2400"/><a:t xml:space="preserve">{}</a:t></a:r></a:p>"#,
                xml_escape(t)
            ));
            body_count += 1;
        }
        let mut s = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>
"#,
        );
        s.push_str(&format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="457200"/><a:ext cx="10820400" cy="1143000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720"/><a:lstStyle/>{title_paras}</p:txBody></p:sp>"#
        ));
        if body_count > 0 {
            s.push_str(&format!(
                r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="Body"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="1828800"/><a:ext cx="10820400" cy="4114800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720"/><a:lstStyle/>{body_paras}</p:txBody></p:sp>"#
            ));
        }
        s.push_str("</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>");
        put(&mut zw, &format!("ppt/slides/slide{i}.xml"), s.as_bytes())?;
        put(
            &mut zw,
            &format!("ppt/slides/_rels/slide{i}.xml.rels"),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>"#,
        )?;
    }
    let _ = doc_title;
    zw.finish().map_err(|e| e.to_string())?;
    Ok(cur.into_inner())
}

/// 把多张已渲染页面图（PNG/JPEG 字节）纵向拼成一张 PNG；不同宽按最大宽居中。
pub fn stitch_vertical_png(images: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if images.is_empty() {
        return Err("没有可拼接的页面图".into());
    }
    let mut decoded = Vec::with_capacity(images.len());
    for (i, raw) in images.iter().enumerate() {
        let img = image::load_from_memory(raw)
            .map_err(|e| format!("第 {} 页图片解码失败：{e}", i + 1))?
            .to_rgba8();
        decoded.push(img);
    }
    let max_w = decoded.iter().map(|i| i.width()).max().unwrap_or(1);
    let total_h: u32 = decoded.iter().map(|i| i.height()).sum();
    let mut canvas =
        image::RgbaImage::from_pixel(max_w, total_h.max(1), image::Rgba([0, 0, 0, 255]));
    let mut y = 0i64;
    for img in &decoded {
        let x = ((max_w as i64 - img.width() as i64) / 2).max(0) as u32;
        for (sx, sy, px) in img.enumerate_pixels() {
            canvas.put_pixel(x + sx, y as u32 + sy, *px);
        }
        y += img.height() as i64;
    }
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(canvas)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("长图编码失败：{e}"))?;
    Ok(out.into_inner())
}

/// 导出场次包（`.pect` / `.pcast` 同一容器，`kind` 区分）：`manifest.json` + `files/<相对路径>` 附件。
pub fn pack_archive(
    kind: &str,
    plan: &Value,
    files: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, String> {
    let kind = match kind {
        "pect" | "pcast" => kind,
        other => return Err(format!("未知场次包类型：{other}（应为 pect / pcast）")),
    };
    let mut cur = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cur);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let manifest = json!({
            "format": "hc-session-pack",
            "version": 1,
            "kind": kind,
            "plan": plan,
            "files": files.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
        });
        zw.start_file("manifest.json", opts)
            .map_err(|e| e.to_string())?;
        zw.write_all(manifest.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        for (rel, data) in files {
            let rel = rel.trim_start_matches('/').replace('\\', "/");
            if rel.is_empty() || rel.contains("..") || rel == "manifest.json" || rel.contains(':') {
                return Err(format!("附件路径不合法：{rel}"));
            }
            zw.start_file(format!("files/{rel}"), opts)
                .map_err(|e| e.to_string())?;
            zw.write_all(data).map_err(|e| e.to_string())?;
        }
        zw.finish().map_err(|e| e.to_string())?;
    }
    Ok(cur.into_inner())
}

/// 导入场次包的结果：(manifest 里的 plan, 附件列表[(相对路径, 字节)])。
pub type UnpackedArchive = (Value, Vec<(String, Vec<u8>)>);

/// 导入场次包：返回 `(manifest 里的 plan, 附件列表[(相对路径, 字节)])`；不是合法包报错（宽容旧 JSON plan 直接返回）。
pub fn unpack_archive(bytes: &[u8]) -> Result<UnpackedArchive, String> {
    let mut ar = match zip::ZipArchive::new(Cursor::new(bytes)) {
        Ok(a) => a,
        Err(_) => {
            // 宽容：不是 zip 就试直接当 plan JSON（旧 PC 导出的 plan 文件）
            let v: Value =
                serde_json::from_slice(bytes).map_err(|e| format!("场次包解析失败：{e}"))?;
            if v.get("items").map(Value::is_array).unwrap_or(false) || is_legacy_plan(&v) {
                return Ok((v, Vec::new()));
            }
            return Err("场次包缺少 manifest（不是 zip 容器，也不是 plan JSON）".into());
        }
    };
    let mut manifest: Option<Value> = None;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut legacy_plan: Option<Value> = None;
    let mut legacy_index = String::new();
    for i in 0..ar.len() {
        let mut f = ar.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().to_string();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if name == "manifest.json" {
            manifest =
                Some(serde_json::from_slice(&buf).map_err(|e| format!("manifest 损坏：{e}"))?);
        } else if let Some(rel) = name.strip_prefix("files/") {
            if rel.contains("..") {
                return Err(format!("场次包含路径穿越附件：{name}"));
            }
            files.push((rel.to_string(), buf));
        } else {
            // 旧版 .pect/.pcast：zip 里直接放 index（节目单 JSON）+ 素材，宽容识别
            let low = name.to_ascii_lowercase();
            let is_index = low == "index"
                || low.ends_with("/index")
                || low.ends_with("index.json")
                || low.ends_with("plan.json");
            if is_index && legacy_plan.is_none() {
                if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                    if v.get("items").map(Value::is_array).unwrap_or(false) || is_legacy_plan(&v) {
                        legacy_plan = Some(v);
                        legacy_index = name.clone();
                    }
                }
            }
            if name != legacy_index {
                let rel = name.trim_start_matches('/').replace('\\', "/");
                if !rel.is_empty() && !rel.contains("..") && !rel.contains(':') {
                    files.push((rel, buf));
                }
            }
        }
    }
    if manifest.is_none() {
        if let Some(plan) = legacy_plan {
            return Ok((plan, files));
        }
    }
    let m =
        manifest.ok_or_else(|| "场次包缺少 manifest.json（也不是旧版 index 包）".to_string())?;
    if m.get("format").and_then(Value::as_str) != Some("hc-session-pack") {
        if m.get("format").and_then(Value::as_str) == Some("pcast") {
            // 旧版 .pcast（旧版标准 zip）：有 HC sidecar 才能无损还原；纯旧版 project.json 需 projectToPlan 映射
            if let Some((_, side)) = files.iter().find(|(rel, _)| {
                rel.replace('\\', "/")
                    .eq_ignore_ascii_case("hc/extensions.json")
            }) {
                if let Ok(sv) = serde_json::from_slice::<Value>(side) {
                    if sv.get("schema").and_then(Value::as_str) == Some("hc-pcast-sidecar") {
                        if let Some(plan) = sv
                            .get("plan")
                            .filter(|p| p.get("items").map(Value::is_array).unwrap_or(false))
                        {
                            let mut plan = plan.clone();
                            if let Some(mm) = sv.get("mediaMap") {
                                pcast_plan_orig_to_entry(&mut plan, mm);
                            }
                            let media: Vec<(String, Vec<u8>)> = files
                                .iter()
                                .filter(|(rel, _)| rel.to_ascii_lowercase().starts_with("media/"))
                                .cloned()
                                .collect();
                            return Ok((plan, media));
                        }
                    }
                }
            }
            return Err(
                "旧版 .pcast 没有 HC sidecar：旧版 project.json 标准映射（pcast_map）尚未移植，请先用旧版 HC 打开另存或导出 .pect"
                    .into(),
            );
        }
        return Err("场次包 manifest format 不对".into());
    }
    let plan = m
        .get("plan")
        .cloned()
        .ok_or_else(|| "manifest 缺少 plan".to_string())?;
    Ok((plan, files))
}

/// 新版工程包 `.pcast` sidecar：`mediaMap { entry: { origPath, … } }` → 把 plan 里的 `origPath` 串改写成 `entry`（media/…），
/// 之后 `rewrite_plan_media` 就能按 entry 把路径落到本次解包的 out_dir。
fn pcast_plan_orig_to_entry(plan: &mut Value, media_map: &Value) {
    let mut map: Vec<(String, String)> = Vec::new();
    if let Some(o) = media_map.as_object() {
        for (entry, info) in o {
            if let Some(op) = info.get("origPath").and_then(Value::as_str) {
                map.push((op.replace('\\', "/"), entry.clone()));
            }
        }
    }
    fn walk(v: &mut Value, map: &[(String, String)]) {
        match v {
            Value::String(s) => {
                let norm = s.replace('\\', "/");
                for (orig, entry) in map {
                    if norm == *orig {
                        *s = entry.clone();
                        return;
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, map)),
            Value::Object(o) => o.values_mut().for_each(|x| walk(x, map)),
            _ => {}
        }
    }
    walk(plan, &map);
}

/// 大场次包流式解包：zip 条目直接流式写盘到 `out_dir`，内存里只保留路径占位（不把几百 MB 视频读进内存）。
/// 返回 `(raw plan/index, [(相对路径, 空字节占位)], 已落盘附件数)`。
/// 支持：hc-session-pack（manifest.plan）/ 旧版 `index`=plan JSON / 旧版工程包 `index`=`pc-console-pect`（取 index.plan，
/// `@media/NNNN_x` 由 rewrite_plan_media 按文件名落到 out_dir/media/…）/ 新版工程包 `.pcast`（`hc/extensions.json`
/// sidecar：plan + mediaMap 的 origPath→entry 改写）。
/// 场次包解包结果：`(plan JSON, 写出的附件列表, 实际解出的条目数)`。
type UnpackedZip = (Value, Vec<(String, Vec<u8>)>, usize);

#[allow(clippy::type_complexity)]
pub fn unpack_zip_stream_to_dir(
    path: &std::path::Path,
    out_dir: &std::path::Path,
) -> Result<UnpackedZip, String> {
    unpack_zip_stream_to_dir_with_progress(path, out_dir, None)
}

/// P2-2：带进度回调的 zip 流式解包。回调参数 `(已处理条目, 总条目)`。
pub fn unpack_zip_stream_to_dir_with_progress(
    path: &std::path::Path,
    out_dir: &std::path::Path,
    mut on_progress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<UnpackedZip, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("打开场次包失败：{e}"))?;
    let mut ar = zip::ZipArchive::new(f).map_err(|e| format!("场次包解析失败：{e}"))?;
    let total_entries = ar.len();
    let mut manifest: Option<Value> = None;
    let mut legacy_plan: Option<Value> = None;
    let mut pect_plan: Option<Value> = None;
    let mut sidecar_plan: Option<Value> = None;
    let mut legacy_index = String::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut extracted = 0usize;
    for i in 0..ar.len() {
        if let Some(cb) = on_progress.as_deref_mut() {
            cb(i, total_entries);
        }
        let mut ent = ar.by_index(i).map_err(|e| e.to_string())?;
        let name = ent.name().to_string();
        if name.ends_with('/') {
            continue;
        }
        let low = name.to_ascii_lowercase();
        if name == "manifest.json" {
            let mut buf = Vec::new();
            ent.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            manifest =
                Some(serde_json::from_slice(&buf).map_err(|e| format!("manifest 损坏：{e}"))?);
            continue;
        }
        // 新版工程包 sidecar：hc/extensions.json（不进 out_dir，只取 plan）
        if low == "hc/extensions.json" {
            let mut buf = Vec::new();
            ent.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            if let Ok(sv) = serde_json::from_slice::<Value>(&buf) {
                if sv.get("schema").and_then(Value::as_str) == Some("hc-pcast-sidecar") {
                    if let Some(plan) = sv
                        .get("plan")
                        .filter(|p| p.get("items").map(Value::is_array).unwrap_or(false))
                    {
                        let mut plan = plan.clone();
                        if let Some(mm) = sv.get("mediaMap") {
                            pcast_plan_orig_to_entry(&mut plan, mm);
                        }
                        sidecar_plan = Some(plan);
                    }
                }
            }
            continue;
        }
        if low == "project.json" {
            continue; // 旧版工程体：有 sidecar 时以 plan 为准
        }
        let is_index = low == "index"
            || low.ends_with("/index")
            || low.ends_with("index.json")
            || low.ends_with("plan.json");
        if is_index && legacy_plan.is_none() && pect_plan.is_none() {
            let mut buf = Vec::new();
            ent.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                if v.get("items").map(Value::is_array).unwrap_or(false) || is_legacy_plan(&v) {
                    legacy_plan = Some(v);
                    legacy_index = name.clone();
                } else if v.get("format").and_then(Value::as_str) == Some("pc-console-pect")
                    && v.get("plan")
                        .map(|p| p.get("items").map(Value::is_array).unwrap_or(false))
                        .unwrap_or(false)
                {
                    // 旧版工程包 .pect：index={format:"pc-console-pect", plan:{…}, media:[…]}
                    pect_plan = v.get("plan").cloned();
                    legacy_index = name.clone();
                }
            }
            continue;
        }
        let rel = name
            .strip_prefix("files/")
            .unwrap_or(&name)
            .trim_start_matches('/')
            .replace('\\', "/");
        if is_index && name == legacy_index {
            continue;
        }
        if rel.is_empty() || rel.contains("..") || rel.contains(':') || rel == "manifest.json" {
            continue;
        }
        let dest = out_dir.join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("建目录失败：{e}"))?;
        }
        let mut out = std::fs::File::create(&dest).map_err(|e| format!("写附件失败：{e}"))?;
        std::io::copy(&mut ent, &mut out).map_err(|e| format!("写附件失败：{e}"))?;
        extracted += 1;
        files.push((rel, Vec::new()));
    }
    if let Some(cb) = on_progress {
        cb(total_entries, total_entries);
    }
    if let Some(plan) = legacy_plan {
        return Ok((plan, files, extracted));
    }
    if let Some(plan) = pect_plan {
        return Ok((plan, files, extracted));
    }
    if let Some(plan) = sidecar_plan {
        return Ok((plan, files, extracted));
    }
    let m =
        manifest.ok_or_else(|| "场次包缺少 manifest.json（也不是旧版 index 包）".to_string())?;
    if m.get("format").and_then(Value::as_str) != Some("hc-session-pack") {
        return Err("场次包 manifest format 不对".into());
    }
    let plan = m
        .get("plan")
        .cloned()
        .ok_or_else(|| "manifest 缺少 plan".to_string())?;
    Ok((plan, files, extracted))
}
/// 读场次包文件（zip `.pect/.pcast` 或 7z 封装的旧 `.pect`）；返回 `(raw plan/index, 附件列表)`。
pub fn unpack_file_archive(path: &std::path::Path) -> Result<UnpackedArchive, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取场次包失败：{e}"))?;
    if bytes.len() >= 6 && bytes[..6] == [0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c] {
        return unpack_7z_archive(path);
    }
    unpack_archive(&bytes)
}

fn find_7z() -> Option<std::path::PathBuf> {
    let cands = [
        r"C:\Program Files\7-Zip\7z.exe",
        r"C:\Program Files (x86)\7-Zip\7z.exe",
    ];
    cands
        .iter()
        .map(std::path::PathBuf::from)
        .find(|p| p.is_file())
        .or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|d| d.join("7z.exe"))
                    .find(|p| p.is_file())
            })
        })
}

fn collect_dir_files(
    base: &std::path::Path,
    dir: &std::path::Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("读临时解包目录失败：{e}"))?;
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() {
            collect_dir_files(base, &p, out)?;
        } else if p.is_file() {
            let rel = p
                .strip_prefix(base)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let data = std::fs::read(&p).map_err(|e| format!("读解包文件失败：{e}"))?;
            out.push((rel, data));
        }
    }
    Ok(())
}

/// 旧版 `.pect`（7-Zip 容器：根目录 `index` + 平铺素材）解包 → `(legacy index JSON, 附件列表)`。
pub fn unpack_7z_archive(path: &std::path::Path) -> Result<UnpackedArchive, String> {
    let seven = find_7z().ok_or_else(|| {
        "本机找不到 7-Zip（需要 C:\\Program Files\\7-Zip\\7z.exe 解 .pect 7z 容器）".to_string()
    })?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("hc-pect-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("建临时目录失败：{e}"))?;
    let out_arg = format!("-o{}", tmp.display());
    let res = std::process::Command::new(&seven)
        .args(["x", "-y", "-bd", &out_arg])
        .arg(path)
        .output();
    let cleanup = |dir: &std::path::Path| {
        let _ = std::fs::remove_dir_all(dir);
    };
    let output = match res {
        Ok(o) => o,
        Err(e) => {
            cleanup(&tmp);
            return Err(format!("启动 7-Zip 失败：{e}"));
        }
    };
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        let msg2 = String::from_utf8_lossy(&output.stdout);
        cleanup(&tmp);
        return Err(format!(
            "解包 .pect 失败：{}",
            if !msg.trim().is_empty() {
                msg.trim()
            } else {
                msg2.trim()
            }
        ));
    }
    let mut all: Vec<(String, Vec<u8>)> = Vec::new();
    let collect = collect_dir_files(&tmp, &tmp, &mut all);
    cleanup(&tmp);
    collect?;
    let mut index: Option<Value> = None;
    let mut index_rel = String::new();
    for (rel, data) in &all {
        let low = rel.to_ascii_lowercase();
        let base = low.rsplit('/').next().unwrap_or(&low);
        if base == "index" || base == "index.json" || base == "plan.json" {
            let trimmed: &[u8] = data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data);
            if let Ok(v) = serde_json::from_slice::<Value>(trimmed) {
                let plan_only = v.get("items").map(Value::is_array).unwrap_or(false);
                if plan_only || is_legacy_plan(&v) {
                    index = Some(v);
                    index_rel = rel.clone();
                    break;
                }
                // P1-8：6.3 同款场次包 `index`：`{format:"pc-console-pect", plan:{items:[…]}}`
                if let Some(pv) = v.get("plan").filter(|p| {
                    p.get("items").map(Value::is_array).unwrap_or(false) || is_legacy_plan(p)
                }) {
                    index = Some(pv.clone());
                    index_rel = rel.clone();
                    break;
                }
            }
        }
    }
    let idx = index.ok_or_else(|| ".pect 里没有可解析的 index / index.json".to_string())?;
    let files = all
        .into_iter()
        .filter(|(rel, _)| *rel != index_rel)
        .collect();
    Ok((idx, files))
}

pub use compat::pack_hc_7z;

/// 把场次包附件落到 `out_dir`（保持相对目录结构；拒绝路径穿越/盘符）；返回写出文件数。
pub fn write_archive_files(
    files: &[(String, Vec<u8>)],
    out_dir: &std::path::Path,
) -> Result<usize, String> {
    let mut n = 0usize;
    for (rel, data) in files {
        let rel_norm = rel.replace('\\', "/");
        let rel_trim = rel_norm.trim_start_matches('/');
        if rel_trim.is_empty()
            || rel_trim.contains("..")
            || rel_trim.contains(':')
            || rel_trim.starts_with("//")
        {
            continue;
        }
        let dest = out_dir.join(rel_trim);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("建目录失败：{e}"))?;
        }
        std::fs::write(&dest, data).map_err(|e| format!("写附件失败：{e}"))?;
        n += 1;
    }
    Ok(n)
}

/// 把节目单 JSON 里引用附件（精确相对路径或同 basename）的字符串改写成解包后的绝对路径；返回改写条数。
pub fn rewrite_plan_media(
    plan: &mut Value,
    out_dir: &std::path::Path,
    files: &[(String, Vec<u8>)],
) -> usize {
    let mut map: Vec<(String, String)> = Vec::new();
    for (rel, _) in files {
        let rel_norm = rel.replace('\\', "/");
        let rel_trim = rel_norm.trim_start_matches('/');
        if rel_trim.is_empty() || rel_trim.contains("..") || rel_trim.contains(':') {
            continue;
        }
        let abs = out_dir.join(rel_trim).to_string_lossy().replace('\\', "/");
        map.push((rel_trim.to_string(), abs.clone()));
        if let Some(base) = rel_trim.rsplit('/').next() {
            if !base.is_empty() && base != rel_trim {
                map.push((base.to_string(), abs));
            }
        }
    }
    fn walk(v: &mut Value, map: &[(String, String)]) -> usize {
        match v {
            Value::String(s) => {
                let t = s.trim();
                let t_unat = t.strip_prefix('@').unwrap_or(t);
                let t2 = t_unat
                    .strip_prefix("./")
                    .unwrap_or(t_unat)
                    .replace('\\', "/");
                for (k, abs) in map {
                    if t2 == *k || t == *k {
                        *s = abs.clone();
                        return 1;
                    }
                }
                // 仅改含路径分隔或媒体扩展名的串，避免误伤普通歌词文本
                let low = t2.to_ascii_lowercase();
                let is_media = low.ends_with(".mp4")
                    || low.ends_with(".webm")
                    || low.ends_with(".mov")
                    || low.ends_with(".mkv")
                    || low.ends_with(".jpg")
                    || low.ends_with(".jpeg")
                    || low.ends_with(".png")
                    || low.ends_with(".webp")
                    || low.ends_with(".gif")
                    || low.ends_with(".bmp")
                    || low.ends_with(".mp3")
                    || low.ends_with(".wav")
                    || low.ends_with(".m4a")
                    || low.ends_with(".aac")
                    || low.ends_with(".ogg");
                if is_media && t2.contains('/') {
                    let base = t2.rsplit('/').next().unwrap_or("");
                    for (k, abs) in map {
                        if base == k {
                            *s = abs.clone();
                            return 1;
                        }
                    }
                }
                0
            }
            Value::Array(a) => a.iter_mut().map(|x| walk(x, map)).sum(),
            Value::Object(o) => o.values_mut().map(|x| walk(x, map)).sum(),
            _ => 0,
        }
    }
    walk(plan, &map)
}
/// 竖拼已渲染的 BGRA 页面位图（`hc-stage::BgraBitmap` 的 w/h/data，data 为预乘 BGRA）为一张 PNG。
pub fn stitch_vertical_bgra(pages: &[(u32, u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("没有可拼接的页面".into());
    }
    let max_w = pages.iter().map(|(w, _, _)| *w).max().unwrap_or(1);
    let total_h: u32 = pages.iter().map(|(_, h, _)| *h).sum();
    let mut canvas =
        image::RgbaImage::from_pixel(max_w, total_h.max(1), image::Rgba([0, 0, 0, 255]));
    let mut y = 0u32;
    for (w, h, data) in pages {
        let x0 = (max_w.saturating_sub(*w)) / 2;
        for row in 0..*h {
            for col in 0..*w {
                let idx = ((row * *w + col) * 4) as usize;
                if idx + 3 >= data.len() {
                    continue;
                }
                let (b, g, r, a) = (data[idx], data[idx + 1], data[idx + 2], data[idx + 3]);
                // 预乘 BGRA → 非预乘 RGBA（a=0 直接当透明）
                let (r, g, b) = if a > 0 && a < 255 {
                    (
                        (r as u32 * 255 / a as u32).min(255) as u8,
                        (g as u32 * 255 / a as u32).min(255) as u8,
                        (b as u32 * 255 / a as u32).min(255) as u8,
                    )
                } else {
                    (r, g, b)
                };
                canvas.put_pixel(x0 + col, y + row, image::Rgba([r, g, b, a]));
            }
        }
        y += *h;
    }
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(canvas)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("长图编码失败：{e}"))?;
    Ok(out.into_inner())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pptx_export_is_valid_zip_with_slides_and_escaped_text() {
        let bytes = build_pptx(
            "主日",
            &[
                vec!["欢迎新朋友".into(), "请坐 <前排> & 安静".into()],
                vec!["第二页".into()],
            ],
        )
        .unwrap();
        let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut names: Vec<String> = (0..ar.len())
            .map(|i| ar.by_index(i).unwrap().name().to_string())
            .collect();
        names.sort();
        for need in [
            "[Content_Types].xml",
            "_rels/.rels",
            "ppt/presentation.xml",
            "ppt/_rels/presentation.xml.rels",
            "ppt/slides/slide1.xml",
            "ppt/slides/slide2.xml",
            "ppt/slideMasters/slideMaster1.xml",
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            "ppt/slideLayouts/slideLayout1.xml",
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            "ppt/theme/theme1.xml",
        ] {
            assert!(names.iter().any(|n| n == need), "缺 {need}: {names:?}");
        }
        let mut s1 = String::new();
        ar.by_name("ppt/slides/slide1.xml")
            .unwrap()
            .read_to_string(&mut s1)
            .unwrap();
        assert!(
            s1.contains("欢迎新朋友") && s1.contains("&lt;前排&gt; &amp; 安静"),
            "{s1}"
        );
        // 正文按行拆段：不能把裸换行塞进 <a:t> 里
        assert!(s1.matches("<a:p>").count() >= 2, "{s1}");
        let mut pres = String::new();
        ar.by_name("ppt/presentation.xml")
            .unwrap()
            .read_to_string(&mut pres)
            .unwrap();
        assert!(
            pres.contains("rId1")
                && pres.contains("rId2")
                && pres.contains("sldMasterId")
                && !pres.contains("slideMasters"),
            "{pres}"
        );
        let mut rels = String::new();
        ar.by_name("ppt/_rels/presentation.xml.rels")
            .unwrap()
            .read_to_string(&mut rels)
            .unwrap();
        assert!(
            rels.contains("slideMasters/slideMaster1.xml")
                && rels.contains("slides/slide1.xml")
                && rels.contains("slides/slide2.xml"),
            "{rels}"
        );
        let mut srel = String::new();
        ar.by_name("ppt/slides/_rels/slide1.xml.rels")
            .unwrap()
            .read_to_string(&mut srel)
            .unwrap();
        assert!(
            srel.contains("../slideLayouts/slideLayout1.xml"),
            "slide1 必须挂版式关系: {srel}"
        );
        assert!(build_pptx("x", &[]).is_err());
    }

    #[test]
    fn long_image_stitches_vertically() {
        let mk = |w: u32, h: u32, rgb: [u8; 3]| -> Vec<u8> {
            let img =
                image::RgbaImage::from_pixel(w, h, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
            let mut c = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut c, image::ImageFormat::Png)
                .unwrap();
            c.into_inner()
        };
        let a = mk(100, 60, [255, 0, 0]);
        let b = mk(80, 40, [0, 0, 255]);
        let out = stitch_vertical_png(&[a, b]).unwrap();
        let img = image::load_from_memory(&out).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (100, 100));
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(50, 70).0, [0, 0, 255, 255]);
        assert!(stitch_vertical_png(&[]).is_err());
    }

    #[test]
    fn session_archive_roundtrip_and_tolerance() {
        let plan =
            json!({"name": "主日", "items": [{"type": "text", "name": "欢迎", "lines": ["你好"]}]});
        let files = vec![
            ("bg/欢迎.mp4".to_string(), vec![1u8, 2, 3, 4]),
            ("thumbs/t1.jpg".to_string(), vec![9u8; 16]),
        ];
        for kind in ["pect", "pcast"] {
            let pack = pack_archive(kind, &plan, &files).unwrap();
            let (p2, f2) = unpack_archive(&pack).unwrap();
            assert_eq!(p2, plan);
            assert_eq!(f2, files);
        }
        // 非法类型/路径拒绝
        assert!(pack_archive("zip", &plan, &[]).is_err());
        assert!(pack_archive("pect", &plan, &[("../evil".into(), vec![1])]).is_err());
        // 宽容：直接给 plan JSON 也认
        let (p3, f3) = unpack_archive(plan.to_string().as_bytes()).unwrap();
        assert_eq!(p3, plan);
        assert!(f3.is_empty());
        assert!(unpack_archive(b"not a pack").is_err());
        // 包损坏/非本格式拒绝
        let mut c = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut c);
            zw.start_file("manifest.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            zw.write_all(br#"{"format":"other"}"#).unwrap();
            zw.finish().unwrap();
        }
        assert!(unpack_archive(&c.into_inner()).is_err());
    }

    #[test]
    fn legacy_index_zip_extract_and_rewrite_media() {
        // 旧版 .pect：zip 内 index(JSON) + media/欢迎.mp4；宽容识别为 plan 并解包改写路径
        let mut cur = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cur);
            let opt = zip::write::SimpleFileOptions::default();
            zw.start_file("index", opt).unwrap();
            zw.write_all(r#"{"name":"旧场次","items":[{"type":"video","name":"欢迎","src":"media/欢迎.mp4"}]}"#.as_bytes())
                .unwrap();
            zw.start_file("media/欢迎.mp4", opt).unwrap();
            zw.write_all(&[1u8, 2, 3]).unwrap();
            zw.finish().unwrap();
        }
        let (mut plan, files) = unpack_archive(&cur.into_inner()).unwrap();
        assert_eq!(plan["name"], "旧场次");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "media/欢迎.mp4");
        let out = std::env::temp_dir().join(format!("hc-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        let n = write_archive_files(&files, &out).unwrap();
        assert_eq!(n, 1);
        assert!(out.join("media").join("欢迎.mp4").is_file());
        let changed = rewrite_plan_media(&mut plan, &out, &files);
        assert_eq!(changed, 1, "{plan}");
        assert!(plan["items"][0]["src"]
            .as_str()
            .unwrap()
            .ends_with("media/欢迎.mp4"));
        // 穿越路径不写
        let bad = vec![("../evil.txt".to_string(), vec![1u8])];
        assert_eq!(write_archive_files(&bad, &out).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn p2_zip_stream_unpack_reports_progress() {
        let dir = std::env::temp_dir().join(format!("hc-prog-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("in.pect");
        {
            let f = std::fs::File::create(&pack).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opt = zip::write::SimpleFileOptions::default();
            zw.start_file("index", opt).unwrap();
            zw.write_all(
                r#"{"name":"进度场次","items":[{"type":"video","name":"v","src":"media/a.mp4"}]}"#
                    .as_bytes(),
            )
            .unwrap();
            zw.start_file("media/a.mp4", opt).unwrap();
            zw.write_all(&[1u8; 4096]).unwrap();
            zw.finish().unwrap();
        }
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut seen: Vec<(usize, usize)> = Vec::new();
        let (plan, files, extracted) = {
            let mut cb = |done: usize, total: usize| seen.push((done, total));
            unpack_zip_stream_to_dir_with_progress(&pack, &out, Some(&mut cb)).unwrap()
        };
        assert_eq!(plan["name"], "进度场次");
        assert_eq!(extracted, 1);
        assert_eq!(files.len(), 1);
        assert!(!seen.is_empty());
        let last = *seen.last().unwrap();
        assert_eq!(last.0, last.1);
        assert!(last.1 >= 2);
        assert!(
            seen.windows(2).all(|w| w[0].0 <= w[1].0),
            "进度必须单调不倒退"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn p1_pack_hc_7z_roundtrip_and_63_index_format() {
        if find_7z().is_none() {
            eprintln!("skip: 本机未装 7-Zip");
            return;
        }
        let plan = serde_json::json!({
            "name": "P1导出测试",
            "items": [
                {"type": "text", "name": "第一项", "lines": ["哈利路亚"]},
                {"type": "countdown", "name": "倒计时", "secs": 300}
            ]
        });
        let out = std::env::temp_dir().join(format!("hc-pack-test-{}.HC", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let bytes = pack_hc_7z(&plan, &out, "1.1.0", std::path::Path::new(".")).unwrap();
        assert!(bytes > 0);
        let raw = std::fs::read(&out).unwrap();
        assert_eq!(
            &raw[..6],
            &[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c],
            "必须是 7z 容器（6.3 pack_detect 认 7z）"
        );
        let (idx, files) = unpack_7z_archive(&out).unwrap();
        assert!(files.is_empty());
        assert_eq!(idx["name"], "P1导出测试");
        assert_eq!(idx["items"].as_array().unwrap().len(), 2);
        assert_eq!(idx["items"][0]["name"], "第一项");
        assert_eq!(idx["items"][1]["secs"], 300);
        // 带素材：@media 引用 + media/ 文件进包 + 1.1 导入能改回本地绝对路径
        let dir = std::env::temp_dir().join(format!("hc-pack-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("p.jpg");
        std::fs::write(&img, [9u8, 8, 7, 6]).unwrap();
        let plan2 = serde_json::json!({
            "name": "带素材导出",
            "items": [{ "type": "text", "name": "图页", "pageImages": [img.to_string_lossy().replace('\\', "/")] }]
        });
        let out2 = dir.join("media.HC");
        let _ = pack_hc_7z(&plan2, &out2, "1.1.0", &dir).unwrap();
        let (idx2, files2) = unpack_7z_archive(&out2).unwrap();
        assert_eq!(files2.len(), 1, "素材必须进包");
        assert!(
            files2[0].0.starts_with("media/0001_p"),
            "素材条目名：{}",
            files2[0].0
        );
        let refstr = idx2["items"][0]["pageImages"][0].as_str().unwrap_or("");
        assert!(
            refstr.starts_with("@media/0001_p"),
            "plan 内素材引用应为 @media：{refstr}"
        );
        let mut plan2r = idx2.clone();
        let od = dir.join("imported");
        let n = rewrite_plan_media(&mut plan2r, &od, &files2);
        assert!(n >= 1, "rewrite_plan_media 必须识别 @media 引用");
        assert!(plan2r["items"][0]["pageImages"][0]
            .as_str()
            .unwrap_or("")
            .contains("imported"));
        let _ = std::fs::remove_dir_all(&dir);
        // 直接校验包内根目录 index 是 6.3 的 pc-console-pect 包装
        let seven = find_7z().unwrap();
        let chk = std::env::temp_dir().join(format!("hc-pack-chk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&chk);
        let ok = std::process::Command::new(&seven)
            .args(["e", "-y", "-bd", &format!("-o{}", chk.display())])
            .arg(&out)
            .arg("index")
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "7z e 失败: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
        let wrapper: Value =
            serde_json::from_slice(&std::fs::read(chk.join("index")).unwrap()).unwrap();
        assert_eq!(wrapper["format"], "pc-console-pect");
        assert_eq!(wrapper["app"], "pc-console");
        assert_eq!(wrapper["plan"]["name"], "P1导出测试");
        assert_eq!(wrapper["plan"]["items"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&chk);
        let _ = std::fs::remove_file(&out);
        // 空节目单拒绝打包
        let e = pack_hc_7z(
            &serde_json::json!({"name": "空", "items": []}),
            &out,
            "1.1.0",
            std::path::Path::new("."),
        )
        .unwrap_err();
        assert!(e.contains("空") || e.contains("没有"), "{e}");
    }
}
