// 节目单名称跑马灯度量：按「可视宽度 / 文本实际宽度」算溢出距离和滚动时长。
// 短名称（不溢出）返回 overflow=false，前端不平移、不挂动画，避免短名称异常滚动。
export interface MarqueeMetrics {
  overflow: boolean
  /** 需要左移的像素数（文本超出可视区的宽度） */
  dist: number
  /** 单程滚动时长（秒） */
  duration: number
}

export function marqueeMetrics(clientW: number, scrollW: number): MarqueeMetrics {
  const c = Number.isFinite(clientW) ? Math.max(0, clientW) : 0
  const s = Number.isFinite(scrollW) ? Math.max(0, scrollW) : 0
  const raw = s - c
  // 1px 内视作没溢出（亚像素/取整误差）
  if (raw <= 1) return { overflow: false, dist: 0, duration: 0 }
  const dist = Math.round(raw)
  // 约 28px/s，限制在 2.5–14 秒，长名称也能完整滚到末尾
  const duration = Math.round(Math.min(14, Math.max(2.5, dist / 28)) * 100) / 100
  return { overflow: true, dist, duration }
}