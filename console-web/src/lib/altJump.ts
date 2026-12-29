// Alt+1~9 跳段时，哪些焦点元素虽然“可编辑”但仍应允许跳转（6.3 同款）：
// - 歌曲行右侧编号框 .songno：在里面按 Alt+数字就是要直达该标记页；
// - 歌词/经文行 .tx（contenteditable）：点行本身就会聚焦它，Alt+数字仍应直达标记页/段落。
export interface AltJumpFocusInfo {
  tagName?: string
  className?: string
  isContentEditable?: boolean
  inLyricList?: boolean
}

export function isAltJumpFocusTarget(info: AltJumpFocusInfo | null | undefined): boolean {
  if (!info) return false
  const cls = info.className ?? ''
  if (info.tagName === 'INPUT' && /\bsongno\b/.test(cls)) return true
  if (info.isContentEditable && /\btx\b/.test(cls) && info.inLyricList) return true
  return false
}