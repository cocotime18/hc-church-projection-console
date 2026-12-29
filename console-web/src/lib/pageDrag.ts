// 2026-12-27 P0-2 页面墙拖动排序：起拖阈值与落点判定（6.3 installPageGridDrag 同口径）。
export const PAGE_DRAG_THRESHOLD = 4

/** 指针移动超过阈值（px）才算拖拽，普通点击 / Ctrl 多选点击不误判成拖动。 */
export function passedDragThreshold(dx: number, dy: number, threshold: number = PAGE_DRAG_THRESHOLD): boolean {
  return Math.hypot(dx, dy) >= threshold
}

/** 松手落点：from/to 必须是当前节目可拖动范围内的合法页（>= floor、< count），且不是原页；否则 null（不移动）。 */
export function pageDropTarget(from: number, to: number, floor: number, count: number): number | null {
  if (!Number.isInteger(from) || !Number.isInteger(to) || !Number.isInteger(floor) || !Number.isInteger(count)) return null
  if (count <= 0 || floor < 0) return null
  if (from < floor || from >= count) return null
  if (to < floor || to >= count) return null
  if (to === from) return null
  return to
}