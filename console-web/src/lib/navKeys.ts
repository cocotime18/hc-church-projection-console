// 2026-12-27 P0-1（对齐 6.3 全局键盘导航 04-render-save-p2.js）：
//   ← → 换节目（首尾循环，由调用方用 gotoNav 取模）；↑ ↓ / 空格 换段（页）。
//   带 Ctrl / Alt / Meta 的方向键与空格不拦（6.3 同口径：输入法切词、字块微调不误切）。
export type NavKeyAction = 'prevItem' | 'nextItem' | 'prevPage' | 'nextPage'

/** 把一次键盘事件映射成导航动作；不是导航键 / 带修饰键 → null。 */
export function navKeyAction(
  key: string,
  mods: { ctrlKey?: boolean; altKey?: boolean; metaKey?: boolean } = {},
): NavKeyAction | null {
  if (mods.ctrlKey || mods.altKey || mods.metaKey) return null
  if (key === 'ArrowLeft') return 'prevItem'
  if (key === 'ArrowRight') return 'nextItem'
  if (key === 'ArrowUp') return 'prevPage'
  if (key === 'ArrowDown' || key === ' ' || key === 'Spacebar') return 'nextPage'
  return null
}

/** 首尾循环取模（6.3 (pIdx+1)%len / (pIdx-1+len)%len 同口径）；空列表返回 0。 */
export function cycleIndex(cur: number, delta: 1 | -1, total: number): number {
  if (!Number.isFinite(total) || total <= 0) return 0
  const n = Math.trunc(total)
  const i = Number.isFinite(cur) ? Math.trunc(cur) : 0
  return (((i + delta) % n) + n) % n
}