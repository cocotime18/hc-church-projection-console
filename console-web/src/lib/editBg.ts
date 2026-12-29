// 2026-12-25（fix6 返工）：编辑台画布底图 `hcimg /bg/<item>/<page>` 的版本签名。
//
// 旧写法：`bgUrl = .../bg/<item>/<page>?v=${store.ui.revision}` —— 只要全局 revision 一变（改个字、调样式、
// 拖一下缩放手柄提交 page.blocksSet、撤销重做…）整张 960×540 底图就换 URL 重渲染重载，画面闪一下、还白烧 CPU。
// 而 `/bg` 只画「背景」（hc-console-ui preview.rs：清掉 title/lines/blocks/images/countdown/notice），
// 所以版本号只应该跟背景相关字段走：节目类型、bg/bgColor/bgThumb、本页 pageBgs/pageBgColors/pageBgThumbs、
// style.dim（压暗），视频节目再带片源 src。换页由 URL 路径里的 page 体现。
//
// 输出：32 位 FNV-1a 的 base36 短串（稳定、URL 短、中文/路径不进 query）。
export function editBgSignature(item: Record<string, unknown> | null | undefined, page: number): string {
  if (!item) return '0'
  const s = (v: unknown): string => (typeof v === 'string' ? v.trim() : v == null ? '' : String(v))
  const at = (k: string): string => {
    const a = item[k]
    return Array.isArray(a) ? s(a[page]) : ''
  }
  const style = (item.style && typeof item.style === 'object' ? item.style : {}) as Record<string, unknown>
  const parts = [
    s(item.type),
    s(item.bg),
    s(item.bgColor),
    s(item.bgThumb),
    at('pageBgs'),
    at('pageBgColors'),
    at('pageBgThumbs'),
    s(style.dim),
  ]
  // 视频节目：/bg 画的是片源海报/黑底，换片（src 变）要换版本
  if (s(item.type) === 'video') parts.push(s(item.src))
  return fnv1a(parts.join('\u0001'))
}

function fnv1a(str: string): string {
  let h = 0x811c9dc5
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i)
    h = Math.imul(h, 0x01000193) >>> 0
  }
  return (h >>> 0).toString(36)
}

// 按页下标存的数组字段（第 i 项 = 第 i 页）。text 节目的 lines / pageBgs / pageTextBlocks / pageImages …都是这种。
const PAGE_SLICE_KEYS = [
  'pageBgs',
  'pageBgColors',
  'pageBgThumbs',
  'pageTextBlocks',
  'pageImages',
  'pageColors',
  'v2Pages',
]

/**
 * 缩略图 `hcimg /thumb/<item>/<page>` 的逐页版本签名（2026-12-25 fix6 返工补充）。
 *
 * 旧写法 `?v=store.ui.revision&s=store.planSeq`：任何一次快照推送（改字 / 改样式 / 拖缩放手柄 / 保存…）planSeq 都 +1，
 * 整列 30~67 张缩略图全部换 URL 重拉重渲染（hcimg 响应头 `Cache-Control: no-store`，换 URL 就一定重新出图）。
 * 改成只按「这一页自己的可见内容」算签名：只有这一页真的变了才换 URL；
 * 删页 / 复制页 / 移动页把别的内容顺延到这一页时，这一页的切片内容也变了 → 签名跟着变，不会留旧图。
 *  - poem：`lines` 是整首歌的平铺歌词池（不是按页），`sections` 第 k 节 = 第 k 页（第 0 页是封面）；
 *  - bible：分页由节选/字块模板推出来，不按下标映射 → 整条节目计入（经文一改本来就整条变）；
 *  - 其余字段（style / titleStyle / name / type / bg / bgThumb / bgColor / src …）原样计入：它们一变影响整条节目的每一页。
 */
export function pageThumbSignature(item: Record<string, unknown> | null | undefined, page: number): string {
  if (!item) return '0'
  const ty = typeof item.type === 'string' ? item.type : 'text'
  if (ty === 'bible') return fnv1a(JSON.stringify(['thumb-whole', page, item]))
  const slim: Record<string, unknown> = {}
  for (const k of Object.keys(item)) {
    const v = item[k]
    if (PAGE_SLICE_KEYS.includes(k) && Array.isArray(v)) slim[k] = v[page] ?? null
    else if (k === 'sections' && Array.isArray(v)) slim[k] = ty === 'poem' ? (page > 0 ? (v[page - 1] ?? null) : v.length) : v
    else if (k === 'lines' && Array.isArray(v)) slim[k] = ty === 'poem' ? v : (v[page] ?? null)
    else slim[k] = v
  }
  return fnv1a(JSON.stringify(['thumb-page', page, slim]))
}

/** 构建版本号：vite define 注入（`__HC_BUILD_REV__`）；vitest / 未注入环境回退 'dev'。 */
export const THUMB_BUILD_REV: string = typeof __HC_BUILD_REV__ === 'string' ? __HC_BUILD_REV__ : 'dev'

/**
 * 缩略图 URL（2026-12-25 V1 2 报告 §5）：`http://hcimg.localhost/thumb/<item>/<page>?v=<内容签名>&c=<会话>&r=<构建版本>`。
 *  - `v=` 页面内容签名（pageThumbSignature）：改字/样式/背景/套模板会变 → 不会读旧图；
 *  - `r=` 构建版本（vite define）：重编 exe 换号 → 换构建后不会命中 WebView2 磁盘缓存里的旧缩略图；
 *  - 服务端 Cache-Control 同步由 3600s 收紧到 300s（apps/hc-console-ui/src/protocol.rs）。
 */
export function thumbUrl(itemIndex: number, page: number, sig: string, session: string): string {
  return `http://hcimg.localhost/thumb/${itemIndex}/${page}?v=${sig}&c=${session}&r=${THUMB_BUILD_REV}`
}