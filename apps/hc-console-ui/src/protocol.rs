//! `hcimg` 自定义协议（v1.1 W3）：`http://hcimg.localhost/<kind>/<item>/<page>?v=<rev>` → PNG。
//! 路由：`thumb`（320×180 静态海报）/ `preview`（960×540 整页）/ `overlay`（960×540 透明叠加层）/ `bg`（W6a：只要背景）。
//! 渲染在 [`PreviewService`] 的渲染线程串行执行；这里只做路径解析与响应封装（协议注册见 lib.rs）。
use crate::preview::ImgKind;
use tauri::http::{header, Response, StatusCode};

/// 解析请求路径（`/thumb/6/1`）→ (出图类型, item, page)；非法返回 None。
pub fn parse_path(path: &str) -> Option<(ImgKind, usize, usize)> {
    let mut it = path.trim_start_matches('/').split('/');
    let kind = ImgKind::parse(it.next()?)?;
    let item: usize = it.next()?.parse().ok()?;
    let page: usize = it.next()?.parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((kind, item, page))
}

/// 缩略图 HTTP 缓存 TTL 上限（2026-12-25 V1 2 报告 §5）：
/// - 之前 `max-age=3600, immutable`：换 exe / 渲染器升级后 1 小时内仍会命中 WebView2 磁盘缓存里的旧图
///   （URL 里没有构建版本）。
/// - 现在前端 thumb URL 带 `&r=<构建 rev>`（vite define `__HC_BUILD_REV__`）：重编 exe 就换 URL，
///   旧图不会命中；TTL 再收紧到 300s，兜底“同名文件被覆盖”这类 URL 不变的极端情况。
/// - 同一构建内改字/改样式/换背景/套模板都会改 URL 的 `v=`（pageThumbSignature）→ 同样不会读旧图。
pub const THUMB_CACHE_CONTROL: &str = "public, max-age=300";

/// PNG 成功响应。
/// 缩略图（`cacheable=true`）URL 已带内容签名 `v=`、会话 `c=` 与构建版本 `r=`，允许 WebView 缓存，
/// 避免切节目/翻页重挂载时重复 30+ 次 IPC 重拉造成「缩略图陆陆续续出来」；
/// 预览/叠加层/底图仍 no-store（缓存/失效由渲染线程 LRU + 前端 URL 版本控制）。
pub fn png_response(png: Vec<u8>, cacheable: bool) -> Response<Vec<u8>> {
    let cache = if cacheable {
        THUMB_CACHE_CONTROL
    } else {
        "no-store"
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, cache)
        // 2026-12-28 收藏：前端 fetch 预览图转存收藏缩略图需要可读响应（简单 GET 无预检）。
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(png)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

/// 文本错误响应（状态码 + 纯文本说明）。
pub fn error_response(status: StatusCode, msg: String) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(msg.into_bytes())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_path_accepts_three_routes_only() {
        assert_eq!(parse_path("/thumb/6/1"), Some((ImgKind::Thumb, 6, 1)));
        assert_eq!(parse_path("preview/0/0"), Some((ImgKind::Preview, 0, 0)));
        assert_eq!(
            parse_path("/overlay/17/14"),
            Some((ImgKind::Overlay, 17, 14))
        );
        assert_eq!(parse_path("/bg/0/3"), Some((ImgKind::Bg, 0, 3)));
        assert_eq!(parse_path("/live/abc"), None);
        assert_eq!(parse_path("/thumb/6"), None);
        assert_eq!(parse_path("/thumb/6/1/2"), None);
        assert_eq!(parse_path("/thumb/x/1"), None);
    }

    #[test]
    fn png_response_sets_headers() {
        let r = png_response(vec![1, 2, 3], false);
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers().get(header::CONTENT_TYPE).unwrap(), "image/png");
        assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(r.body(), &vec![1, 2, 3]);
        let t = png_response(vec![4], true);
        assert_eq!(
            t.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=300"
        );
        assert!(!THUMB_CACHE_CONTROL.contains("3600"));
        let e = error_response(StatusCode::BAD_REQUEST, "bad".into());
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
    }
}
