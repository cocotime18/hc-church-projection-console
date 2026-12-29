// 外观（主题）面板点外收起判定（对齐 6.3 12-skin-playback-p1.js：点面板外或点入口以外的地方都收起）。
// 纯函数，方便单测：不依赖 DOM，只要求 target 有 id / closest。

export interface ThemePanelClickTarget {
  id?: string
  closest?: (selector: string) => unknown
}

/** mousedown 目标是否在「外观面板 / 外观入口按钮」之外（是 → 应收起外观面板）。 */
export function shouldCloseThemePanelOnMousedown(target: ThemePanelClickTarget | null | undefined): boolean {
  if (!target) return false
  if (target.id === 'themeBtn' || target.id === 'hTheme') return false
  if (typeof target.closest !== 'function') return true
  if (target.closest('#themePanel')) return false
  if (target.closest('.thpill')) return false
  return true
}