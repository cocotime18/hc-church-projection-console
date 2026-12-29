import { describe, expect, it } from 'vitest'
import {
  doubleEnterSplit,
  isWholeSelection,
  normalizeEditText,
  resolveLyricKey,
  splitAtCaret,
} from './lyricKeys'

const base = { page: 1, kind: 'poem', text: '第一行\n第二行', selStart: 2, selEnd: 2 }

describe('lyricKeys（P0-1 歌词区行级键位）', () => {
  it('规整 innerText：去 \\r 与末尾一个换行', () => {
    expect(normalizeEditText('a\r\nb\n')).toBe('a\nb')
    expect(normalizeEditText('a\n\n')).toBe('a\n')
  })

  it('光标处拆成 before/after', () => {
    expect(splitAtCaret('abc\ndef', 3)).toEqual({ before: 'abc', after: '\ndef' })
    expect(splitAtCaret('abc', 99)).toEqual({ before: 'abc', after: '' })
  })

  it('第一次 Enter 换行，500ms 内第二次 Enter 拆页；超时不拆', () => {
    expect(resolveLyricKey({ ...base, key: 'Enter', lastEnterAt: 0, now: 1000 })).toBe('newline')
    expect(resolveLyricKey({ ...base, key: 'Enter', lastEnterAt: 1000, now: 1300 })).toBe('split')
    expect(resolveLyricKey({ ...base, key: 'Enter', lastEnterAt: 1000, now: 1700 })).toBe('newline')
    expect(resolveLyricKey({ ...base, key: 'Enter', shiftKey: true, lastEnterAt: 1000, now: 1200 })).toBeNull()
    expect(resolveLyricKey({ ...base, key: 'Enter', ctrlKey: true })).toBe('blur')
  })

  it('连按两次 Enter 收掉尾随空行（末尾/中间都收，光标在既有换行后只收新插的一个）', () => {
    expect(doubleEnterSplit('第一行\n第二行\n', '')).toEqual({ before: '第一行\n第二行', after: '' })
    expect(doubleEnterSplit('第一行\n', '')).toEqual({ before: '第一行', after: '' })
    expect(doubleEnterSplit('第一节\n', ' 主恩浩大')).toEqual({ before: '第一节', after: ' 主恩浩大' })
    expect(doubleEnterSplit('第一行\n\n', '第二行')).toEqual({ before: '第一行\n', after: '第二行' })
    expect(doubleEnterSplit('abc', 'def')).toEqual({ before: 'abc', after: 'def' })
  })

  it('行首 Backspace：诗歌曲第 2 页起并到上一页，第 1 页不并（上面是歌名页）', () => {
    const atStart = { ...base, key: 'Backspace', selStart: 0, selEnd: 0 }
    expect(resolveLyricKey({ ...atStart, page: 2 })).toBe('mergePrev')
    expect(resolveLyricKey({ ...atStart, page: 1 })).toBeNull()
    expect(resolveLyricKey({ ...atStart, kind: 'text', page: 1 })).toBe('mergePrev')
    expect(resolveLyricKey({ ...atStart, kind: 'text', page: 0 })).toBeNull()
    expect(resolveLyricKey({ ...atStart, kind: 'bible', page: 2 })).toBeNull()
  })

  it('整行为空或整行全选时 Backspace/Delete 删除这一段', () => {
    expect(isWholeSelection('   ', 0, 0)).toBe(true)
    expect(isWholeSelection('abc', 0, 3)).toBe(true)
    expect(isWholeSelection('abc', 1, 3)).toBe(false)
    expect(resolveLyricKey({ ...base, key: 'Backspace', text: '', selStart: 0, selEnd: 0 })).toBe('deleteSection')
    expect(resolveLyricKey({ ...base, key: 'Delete', text: 'abc', selStart: 0, selEnd: 3 })).toBe('deleteSection')
    expect(resolveLyricKey({ ...base, key: 'Delete', text: 'abc', selStart: 0, selEnd: 2 })).toBeNull()
  })

  it('Tab / Shift+Tab 上下行，Escape 失焦', () => {
    expect(resolveLyricKey({ ...base, key: 'Tab' })).toBe('nextRow')
    expect(resolveLyricKey({ ...base, key: 'Tab', shiftKey: true })).toBe('prevRow')
    expect(resolveLyricKey({ ...base, key: 'Escape' })).toBe('blur')
  })
})