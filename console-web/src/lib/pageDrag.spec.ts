// 2026-12-27 P0-2：页面墙拖动排序纯函数单测。
import { describe, expect, it } from 'vitest'
import { PAGE_DRAG_THRESHOLD, pageDropTarget, passedDragThreshold } from './pageDrag'

describe('lib/pageDrag', () => {
  it('4px 阈值：不到阈值不算拖（普通点击/Ctrl 多选点击）', () => {
    expect(PAGE_DRAG_THRESHOLD).toBe(4)
    expect(passedDragThreshold(0, 0)).toBe(false)
    expect(passedDragThreshold(3, 0)).toBe(false)
    expect(passedDragThreshold(3, 2)).toBe(false) // hypot=3.6
    expect(passedDragThreshold(4, 0)).toBe(true)
    expect(passedDragThreshold(0, -5)).toBe(true)
  })

  it('落点合法：歌名页（poem floor=1）不可落，普通文本 floor=0 可落', () => {
    // 文本 4 页：0→3 合法
    expect(pageDropTarget(0, 3, 0, 4)).toBe(3)
    // 歌曲 5 页（歌名页 0）：1→0 落歌名页不合法；1→4 合法
    expect(pageDropTarget(1, 0, 1, 5)).toBeNull()
    expect(pageDropTarget(1, 4, 1, 5)).toBe(4)
    // 歌名页本身不可拖
    expect(pageDropTarget(0, 2, 1, 5)).toBeNull()
  })

  it('原地/越界/非法输入不移动', () => {
    expect(pageDropTarget(2, 2, 0, 4)).toBeNull()
    expect(pageDropTarget(0, 4, 0, 4)).toBeNull()
    expect(pageDropTarget(0, -1, 0, 4)).toBeNull()
    expect(pageDropTarget(0, 1.5, 0, 4)).toBeNull()
    expect(pageDropTarget(5, 1, 0, 4)).toBeNull()
    expect(pageDropTarget(0, 1, 0, 0)).toBeNull()
  })
})