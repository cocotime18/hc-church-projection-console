import { describe, expect, it } from 'vitest'
import { isAltJumpFocusTarget } from './altJump'

describe('Alt+数字跳转焦点白名单', () => {
  it('歌曲行右侧编号框 .songno 允许跳转', () => {
    expect(isAltJumpFocusTarget({ tagName: 'INPUT', className: 'no-in songno', isContentEditable: false })).toBe(true)
  })
  it('歌词行 .tx（在 #secList 内）即使 contenteditable 也允许跳转', () => {
    expect(isAltJumpFocusTarget({ tagName: 'DIV', className: 'tx', isContentEditable: true, inLyricList: true })).toBe(true)
  })
  it('节目单改名输入框等普通输入框仍阻止跳转', () => {
    expect(isAltJumpFocusTarget({ tagName: 'INPUT', className: 'rename-in', isContentEditable: false })).toBe(false)
    expect(isAltJumpFocusTarget({ tagName: 'TEXTAREA', className: 'tx', isContentEditable: false, inLyricList: true })).toBe(false)
  })
  it('歌词列表外的 contenteditable 仍阻止跳转', () => {
    expect(isAltJumpFocusTarget({ tagName: 'DIV', className: 'tx', isContentEditable: true, inLyricList: false })).toBe(false)
    expect(isAltJumpFocusTarget({ tagName: 'DIV', className: 'edesk-text', isContentEditable: true, inLyricList: true })).toBe(false)
    expect(isAltJumpFocusTarget(null)).toBe(false)
  })
})