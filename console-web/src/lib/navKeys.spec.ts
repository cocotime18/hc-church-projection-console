// 2026-12-27 P0-1：全局键盘导航映射单测（对齐 6.3 04-render-save-p2.js）。
import { describe, expect, it } from 'vitest'
import { cycleIndex, navKeyAction } from './navKeys'

describe('lib/navKeys', () => {
  it('←→ 换节目、↑↓ 与空格换段', () => {
    expect(navKeyAction('ArrowLeft')).toBe('prevItem')
    expect(navKeyAction('ArrowRight')).toBe('nextItem')
    expect(navKeyAction('ArrowUp')).toBe('prevPage')
    expect(navKeyAction('ArrowDown')).toBe('nextPage')
    expect(navKeyAction(' ')).toBe('nextPage')
    expect(navKeyAction('Spacebar')).toBe('nextPage')
  })

  it('带 Ctrl / Alt / Meta 的方向键与空格不拦（6.3 同口径）', () => {
    expect(navKeyAction('ArrowLeft', { altKey: true })).toBeNull()
    expect(navKeyAction('ArrowRight', { ctrlKey: true })).toBeNull()
    expect(navKeyAction('ArrowDown', { ctrlKey: true })).toBeNull()
    expect(navKeyAction('ArrowUp', { metaKey: true })).toBeNull()
    expect(navKeyAction(' ', { altKey: true })).toBeNull()
  })

  it('其它键不映射', () => {
    expect(navKeyAction('Enter')).toBeNull()
    expect(navKeyAction('Escape')).toBeNull()
    expect(navKeyAction('PageDown')).toBeNull()
    expect(navKeyAction('a')).toBeNull()
  })

  it('cycleIndex：首尾循环取模（含越界/空列表/负下标）', () => {
    expect(cycleIndex(0, 1, 5)).toBe(1)
    expect(cycleIndex(4, 1, 5)).toBe(0)
    expect(cycleIndex(0, -1, 5)).toBe(4)
    expect(cycleIndex(2, -1, 5)).toBe(1)
    expect(cycleIndex(0, 1, 1)).toBe(0)
    expect(cycleIndex(3, 1, 0)).toBe(0)
    expect(cycleIndex(-1, 1, 5)).toBe(0)
    expect(cycleIndex(9, 1, 5)).toBe(0)
  })
})