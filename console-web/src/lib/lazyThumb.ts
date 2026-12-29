// 页面墙缩略图「按需加载 + 及时回收」（2026-12-25 内存/流畅度优化，用户要求恢复 V1 回退的懒加载）：
// 67 页的节目一次性挂 67 个 <img> → 67 次 hcimg IPC 渲染（渲染线程串行）+ 67 张解码纹理驻留 GPU 进程，
// 开墙时缩略图「陆续才出来」且卡顿。改为只挂视口附近的页卡（±margin），滚远后卸载（±keep 外）回收纹理。
export interface RectLite {
  top: number
  bottom: number
}
export interface ViewLite {
  top: number
  bottom: number
}

/** 页卡矩形是否进入「装载区」：视口/页卡尚无有效尺寸（首帧未布局）时一律 false，等 ResizeObserver 再来问。 */
export function thumbNearViewport(r: RectLite, view: ViewLite, margin = 200): boolean {
  if (!(view.bottom > view.top)) return false
  if (!(r.bottom > r.top)) return false
  return r.top <= view.bottom + margin && r.bottom >= view.top - margin
}

/** 已挂载的页卡是否该「回收」（卸载 <img> 释放解码纹理）：出了 keep 区才卸，留滞回避免滚动边缘来回抖动。 */
export function thumbShouldUnmount(r: RectLite, view: ViewLite, keep = 300): boolean {
  if (!(view.bottom > view.top)) return false
  return r.bottom < view.top - keep || r.top > view.bottom + keep
}

/**
 * 一次刷新后应有的「已挂载缩略图」集合：
 * - near（±margin）内的页卡必挂；
 * - 已挂的页卡在 keep 滞回区内保留（滚回来不闪），出 keep 区回收；
 * - reset=true（换节目 / 几何尺寸变了，如入场列宽从瞬态落到实际、窗口缩放）时不保留旧挂载，整组重算；
 * - 视口尚无尺寸（被隐藏/未布局）时保持现状不动，避免误删。
 */
export function computeVisibleThumbs(
  rects: RectLite[],
  view: ViewLite,
  mounted: ReadonlySet<number>,
  opts: { margin?: number; keep?: number; reset?: boolean } = {},
): Set<number> {
  const margin = opts.margin ?? 200
  const keep = opts.keep ?? 300
  const out = new Set<number>()
  if (!(view.bottom > view.top)) {
    for (const i of mounted) out.add(i)
    return out
  }
  for (let i = 0; i < rects.length; i++) {
    const r = rects[i]
    if (thumbNearViewport(r, view, margin)) {
      out.add(i)
      continue
    }
    if (opts.reset) continue
    if (mounted.has(i) && !thumbShouldUnmount(r, view, keep)) out.add(i)
  }
  return out
}

/** 后台预热清单项：页下标 + 缩略图 URL。 */
export interface PrefetchJob {
  i: number
  src: string
}

/**
 * 后台预热清单（2026-12-28）：当前节目里「还没挂到墙上」（不在 mounted 里）且已有 URL 的页，按页序排。
 * 页面墙首屏出完后拿它逐张 new Image() 预热（不往 DOM 挂 <img>，保持按需挂载），滚过去时直接命中缓存。
 */
export function computePrefetchList(srcs: readonly string[], mounted: ReadonlySet<number>): PrefetchJob[] {
  const out: PrefetchJob[] = []
  for (let i = 0; i < srcs.length; i++) {
    const src = srcs[i]
    if (src && !mounted.has(i)) out.push({ i, src })
  }
  return out
}