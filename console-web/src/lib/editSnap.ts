// 2026-12-28：编辑台拖动/缩放的吸附几何纯函数（从 components/EditDesk.vue 的 startFDrag/onFDrag 原样抽出，行为不变）。
// 目的：拖块、贴边、对齐参考线的判定脱离 DOM / 鼠标事件，可直接单测。

export interface SnapOther {
  xl: number
  xc: number
  xr: number
  yt: number
  yc: number
  yb: number
}

/** 吸附阈值（百分比，6.3 fSnap 同口径） */
export const F_SNAP = 1.1

export function clampNum(v: number, a: number, b: number): number {
  return Math.max(a, Math.min(b, v))
}

/** 吸附候选线：画布边界 0/50/100 + 其他块的三条参考线。 */
export function fCand(others: SnapOther[], axis: 'x' | 'y'): number[] {
  const arr = [0, 50, 100]
  others.forEach((o) => {
    if (axis === 'x') arr.push(o.xl, o.xc, o.xr)
    else arr.push(o.yt, o.yc, o.yb)
  })
  return arr
}

/** 单个坐标点离最近候选线的距离；超过 F_SNAP 返回 null。 */
export function fPick(v: number, cands: number[]): { at: number; gap: number } | null {
  let best: { at: number; gap: number } | null = null
  cands.forEach((c) => {
    const gap = c - v
    if (Math.abs(gap) <= F_SNAP && (!best || Math.abs(gap) < Math.abs(best.gap))) best = { at: c, gap }
  })
  return best
}

/** 移动块吸附：起点 / 中点 / 终点三条锚线，取离候选线最近的一条。 */
export function fSnapMove(v: number, size: number, cands: number[]): { at: number; gap: number } | null {
  const anchors = [v, v + size / 2, v + size]
  let best: { at: number; gap: number } | null = null
  anchors.forEach((a) => {
    const s = fPick(a, cands)
    if (s && (!best || Math.abs(s.gap) < Math.abs(best.gap))) best = s
  })
  return best
}