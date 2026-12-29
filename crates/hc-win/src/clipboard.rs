//! 剪贴板图片读取（P7-8 `Ctrl+V` 贴图）：`CF_DIBV5` / `CF_DIB` → `(宽, 高, RGBA)`。
//!
//! 只做只读快照：打开剪贴板 → 取 HANDLE → 拷出字节 → 关剪贴板；DIB 解析是纯函数 `decode_dib`（可单测）。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_DIBV5: u32 = 17;

/// 读剪贴板里的 Unicode 文本（`CF_UNICODETEXT`）——V1-5②「≡ 复制歌词加歌」用。
/// WebView2 里 `navigator.clipboard.readText()` 在没有可信用户激活时会一直挂起，改走宿主只读快照更稳。
/// 没有文本 / 打开失败 → None。
pub fn get_clipboard_text() -> Option<String> {
    // SAFETY: 标准剪贴板只读流程；指针只在 GlobalLock..GlobalUnlock 之间使用，剪贴板保证关闭。
    unsafe {
        OpenClipboard(None).ok()?;
        let res = (|| -> Option<String> {
            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
                return None;
            }
            let h: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            if h.0.is_null() {
                return None;
            }
            let hg = HGLOBAL(h.0);
            let ptr = GlobalLock(hg) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut n = 0usize;
            while n < 2_000_000 && *ptr.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n));
            let _ = GlobalUnlock(hg);
            Some(s)
        })();
        let _ = CloseClipboard();
        res
    }
}

/// 文本 → 以 NUL 结尾的 UTF-16 缓冲区（`set_clipboard_text` 用；纯函数可单测）。
fn encode_utf16z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 写剪贴板 Unicode 文本（`CF_UNICODETEXT`）——2026-12-27 P0-3「整份节目单复制/复制名字」用
/// （6.3 copyWholePlan 走系统剪贴板 `HCPLAN1:` 文本；WebView2 里写剪贴板同样怕失焦/无激活，改走宿主）。
/// 成功 → Ok；打开/分配/写入失败 → Err(说明)。
pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    let wide = encode_utf16z(text);
    let bytes = wide.len() * std::mem::size_of::<u16>();
    // SAFETY: 标准剪贴板写流程：Open → Empty → GlobalAlloc/GlobalLock 拷入 → SetClipboardData 交所有权 →
    // Close；SetClipboardData 成功后内存归系统（不能再 GlobalFree），失败则自行 GlobalFree。
    unsafe {
        OpenClipboard(None).map_err(|e| format!("打开剪贴板失败：{e}"))?;
        let res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("清空剪贴板失败：{e}"))?;
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes)
                .map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
            if h.0.is_null() {
                return Err("分配剪贴板内存失败：句柄为空".into());
            }
            let ptr = GlobalLock(h) as *mut u16;
            if ptr.is_null() {
                let _ = GlobalFree(h);
                return Err("锁定剪贴板内存失败".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(h);
            if SetClipboardData(CF_UNICODETEXT, HANDLE(h.0)).is_err() {
                let _ = GlobalFree(h);
                return Err("写剪贴板失败（SetClipboardData）".into());
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        res
    }
}

/// 按已注册格式名读剪贴板字节（PNG / image/png 等自定义位图流；DIB 走 `get_clipboard_rgba`）。
/// 未注册、不可用或无数据 → None。
pub fn read_clipboard_bytes(format_name: &str) -> Option<Vec<u8>> {
    // SAFETY: 标准剪贴板只读流程；句柄/指针只在 GlobalLock..GlobalUnlock 之间使用，剪贴板保证关闭。
    unsafe {
        OpenClipboard(None).ok()?;
        let res = (|| -> Option<Vec<u8>> {
            let wide: Vec<u16> = format_name
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let fmt = RegisterClipboardFormatW(PCWSTR(wide.as_ptr()));
            if fmt == 0 || !IsClipboardFormatAvailable(fmt).is_ok() {
                return None;
            }
            let h: HANDLE = GetClipboardData(fmt).ok()?;
            if h.0.is_null() {
                return None;
            }
            let hg = HGLOBAL(h.0);
            let ptr = GlobalLock(hg) as *const u8;
            if ptr.is_null() {
                return None;
            }
            let size = GlobalSize(hg);
            let data = std::slice::from_raw_parts(ptr, size).to_vec();
            let _ = GlobalUnlock(hg);
            Some(data)
        })();
        let _ = CloseClipboard();
        res
    }
}

/// 读剪贴板里的位图（先 CF_DIBV5 再 CF_DIB）→ `(w, h, RGBA8)`；没有图片/打开失败 → None。
pub fn get_clipboard_rgba() -> Option<(u32, u32, Vec<u8>)> {
    // SAFETY: 标准剪贴板只读流程；句柄/指针只在 GlobalLock..GlobalUnlock 之间使用，剪贴板保证关闭。
    unsafe {
        OpenClipboard(None).ok()?;
        let res = (|| -> Option<(u32, u32, Vec<u8>)> {
            let fmt = if IsClipboardFormatAvailable(CF_DIBV5).is_ok() {
                CF_DIBV5
            } else if IsClipboardFormatAvailable(CF_DIB).is_ok() {
                CF_DIB
            } else {
                return None;
            };
            let h: HANDLE = GetClipboardData(fmt).ok()?;
            if h.0.is_null() {
                return None;
            }
            let hg = HGLOBAL(h.0);
            let ptr = GlobalLock(hg) as *const u8;
            if ptr.is_null() {
                return None;
            }
            let size = GlobalSize(hg);
            let data = std::slice::from_raw_parts(ptr, size);
            let out = decode_dib(data);
            let _ = GlobalUnlock(hg);
            out
        })();
        let _ = CloseClipboard();
        res
    }
}

/// 解析 Windows DIB（BITMAPINFOHEADER 40 / BITMAPV4 108 / BITMAPV5 124）→ `(w, h, RGBA8)`。
/// 支持 32bpp、24bpp（BI_RGB / BI_BITFIELDS）；自底向上/自顶向下都行。
pub fn decode_dib(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.len() < 40 {
        return None;
    }
    let u32_at =
        |o: usize| -> u32 { u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) };
    let i32_at =
        |o: usize| -> i32 { i32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) };
    let u16_at = |o: usize| -> u16 { u16::from_le_bytes([data[o], data[o + 1]]) };
    let hdr = u32_at(0) as usize;
    if hdr < 40 || data.len() < hdr {
        return None;
    }
    let w = i32_at(4);
    let h_raw = i32_at(8);
    let bpp = u16_at(14) as usize;
    let comp = u32_at(16);
    if w <= 0 || h_raw == 0 || (bpp != 32 && bpp != 24) {
        return None;
    }
    let top_down = h_raw < 0;
    let h = h_raw.unsigned_abs();
    // BI_BITFIELDS=3：40 字节头后面紧跟 3 个色掩码（12 字节）；V4/V5 头里自带
    let mut pix_off = hdr;
    let (r_mask, g_mask, b_mask) = if comp == 3 {
        let mo = if hdr >= 52 { 40 } else { hdr };
        if data.len() < mo + 12 {
            return None;
        }
        if hdr < 52 {
            pix_off += 12;
        }
        (u32_at(mo), u32_at(mo + 4), u32_at(mo + 8))
    } else if comp == 0 {
        (0x00ff_0000, 0x0000_ff00, 0x0000_00ff)
    } else {
        return None; // 压缩 DIB（RLE/JPEG/PNG 内嵌）不支持
    };
    let stride = (w as usize * bpp).div_ceil(32) * 4;
    if data.len() < pix_off + stride * h as usize {
        return None;
    }
    let shift = |m: u32| -> (u32, u32) {
        let s = m.trailing_zeros();
        let bits = (m >> s).count_ones();
        (s, bits.max(1))
    };
    let (rs, rb) = shift(r_mask);
    let (gs, gb) = shift(g_mask);
    let (bs, bb) = shift(b_mask);
    let pick = |px: u32, m: u32, s: u32, bits: u32| -> u8 {
        if m == 0 {
            return 0;
        }
        let v = (px & m) >> s;
        let max = (1u32 << bits) - 1;
        ((v * 255 + max / 2) / max) as u8
    };
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        let src_row = if top_down { y } else { h as usize - 1 - y };
        let row = pix_off + src_row * stride;
        for x in 0..w as usize {
            let (r, g, b) = if bpp == 24 {
                // 24bpp：BGR 三字节（行已按 4 字节对齐）
                let o = row + x * 3;
                (data[o + 2], data[o + 1], data[o])
            } else {
                let px = u32_at(row + x * 4);
                (
                    pick(px, r_mask, rs, rb),
                    pick(px, g_mask, gs, gb),
                    pick(px, b_mask, bs, bb),
                )
            };
            let di = (y * w as usize + x) * 4;
            out[di] = r;
            out[di + 1] = g;
            out[di + 2] = b;
            out[di + 3] = 255;
        }
    }
    Some((w as u32, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib32(w: i32, h: i32, top_down_pixels: &[(u8, u8, u8, u8)]) -> Vec<u8> {
        // 40 字节 BITMAPINFOHEADER + 32bpp 像素（默认自底向上：内存第一行=最下一行）
        let hh = h.unsigned_abs() as usize;
        let mut d = vec![0u8; 40 + w as usize * hh * 4];
        d[0..4].copy_from_slice(&40u32.to_le_bytes());
        d[4..8].copy_from_slice(&w.to_le_bytes());
        d[8..12].copy_from_slice(&h.to_le_bytes());
        d[12..14].copy_from_slice(&1u16.to_le_bytes());
        d[14..16].copy_from_slice(&32u16.to_le_bytes());
        for (i, (r, g, b, a)) in top_down_pixels.iter().enumerate() {
            let o = 40 + i * 4;
            d[o] = *b;
            d[o + 1] = *g;
            d[o + 2] = *r;
            d[o + 3] = *a;
        }
        d
    }

    #[test]
    fn encode_utf16z_has_nul_terminator() {
        let w = encode_utf16z("节目单A");
        assert_eq!(w.last(), Some(&0));
        assert_eq!(w.len(), 5, "4 个 UTF-16 码元 + NUL");
        assert_eq!(w[0], '节' as u16);
        assert_eq!(encode_utf16z(""), vec![0]);
    }

    #[test]
    fn decode_dib32_bottom_up_and_top_down() {
        // 自底向上 2×2：内存行0=下面一行(蓝,绿)，行1=上面一行(红,白)
        let d = dib32(
            2,
            2,
            &[
                (0, 0, 255, 0),
                (0, 255, 0, 0),
                (255, 0, 0, 0),
                (255, 255, 255, 0),
            ],
        );
        let (w, h, rgba) = decode_dib(&d).unwrap();
        assert_eq!((w, h), (2, 2));
        // 输出第 0 行应是「红,白」
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&rgba[4..8], &[255, 255, 255, 255]);
        // 第 1 行应是「蓝,绿」
        assert_eq!(&rgba[8..12], &[0, 0, 255, 255]);
        assert_eq!(&rgba[12..16], &[0, 255, 0, 255]);
        // 自顶向下（height=-2）：第一行就是上面一行
        let d2 = dib32(
            2,
            -2,
            &[
                (255, 0, 0, 0),
                (255, 255, 255, 0),
                (0, 0, 255, 0),
                (0, 255, 0, 0),
            ],
        );
        let (_, _, rgba2) = decode_dib(&d2).unwrap();
        assert_eq!(&rgba2[0..4], &[255, 0, 0, 255]);
        assert_eq!(&rgba2[8..12], &[0, 0, 255, 255]);
    }

    #[test]
    fn decode_dib24_padded_rows_and_garbage() {
        // 24bpp，宽 1 → 每行 3 字节补到 4 字节；自底向上 1×2
        let mut d = vec![0u8; 40 + 8];
        d[0..4].copy_from_slice(&40u32.to_le_bytes());
        d[4..8].copy_from_slice(&1i32.to_le_bytes());
        d[8..12].copy_from_slice(&2i32.to_le_bytes());
        d[14..16].copy_from_slice(&24u16.to_le_bytes());
        // 内存行0（下面）= 蓝(255,0,0 BGR)；行1（上面）= 红(0,0,255 BGR)
        d[40..43].copy_from_slice(&[255, 0, 0]);
        d[44..47].copy_from_slice(&[0, 0, 255]);
        let (w, h, rgba) = decode_dib(&d).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255], "上行=红");
        assert_eq!(&rgba[4..8], &[0, 0, 255, 255], "下行=蓝");
        // 垃圾输入不 panic
        assert!(decode_dib(&[]).is_none());
        assert!(decode_dib(&[0u8; 39]).is_none());
        assert!(decode_dib(&[0u8; 80]).is_none());
    }
}
