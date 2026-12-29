import { describe, expect, it } from 'vitest'
import {
  chapterItemRef,
  extractRefCandidate,
  normalizeBibleRefInput,
  parseClipboardScripture,
  refTextFromResolved,
  splitResolvedIntoItems,
  type ResolvedBible,
} from './bibleClip'

const gen13: ResolvedBible = {
  book: '创世记',
  ch1: 1,
  v1: 1,
  ch2: 3,
  v2: 31,
  whole: true,
  entries: [
    { ch: 1, v: 1, t: '起初，神创造天地。' },
    { ch: 1, v: 2, t: '地是空虚混沌。' },
    { ch: 2, v: 1, t: '天地万物都造齐了。' },
    { ch: 3, v: 1, t: '蛇比田野一切的活物更狡猾。' },
  ],
}

describe('bibleClip（P0-4 多章整章 + 剪贴板经文）', () => {
  it('全角数字/冒号/短横规整', () => {
    expect(normalizeBibleRefInput('约３：１６')).toBe('约3:16')
    expect(normalizeBibleRefInput('创１－３')).toBe('创1-3')
    expect(normalizeBibleRefInput('诗 ２３')).toBe('诗23')
  })

  it('创1-3 按章拆成 3 条节目：ref「创世记 1/2/3」，各章内容独立', () => {
    const items = splitResolvedIntoItems(gen13)
    expect(items.map((x) => x.ref)).toEqual(['创世记 1', '创世记 2', '创世记 3'])
    expect(items.map((x) => x.verses.length)).toEqual([2, 1, 1])
    expect(items[0].verses[0].ref).toBe('创世记 1:1')
    expect(items[2].verses[0].t).toContain('蛇')
  })

  it('单章节选保持一条，ref 用 6.3 口径', () => {
    const r: ResolvedBible = { book: '约翰福音', ch1: 3, v1: 16, ch2: 3, v2: 18, whole: false, entries: [{ ch: 3, v: 16, t: '神爱世人' }, { ch: 3, v: 18, t: '信他的' }] }
    expect(refTextFromResolved(r)).toBe('约翰福音 3:16-18')
    const items = splitResolvedIntoItems(r)
    expect(items).toHaveLength(1)
    expect(items[0].ref).toBe('约翰福音 3:16-18')
    expect(items[0].verses).toHaveLength(2)
    expect(chapterItemRef('诗篇', 23, 1, 6, true)).toBe('诗篇 23')
  })

  it('从带引用/括号/正文的行里抠引用', () => {
    expect(extractRefCandidate('约3:16')).toEqual({ ref: '约3:16', rest: '' })
    expect(extractRefCandidate('（创１：１－３）')).toMatchObject({ ref: '创1:1-3' })
    expect(extractRefCandidate('约翰福音 3:16 神爱世人')).toEqual({ ref: '约翰福音3:16', rest: '神爱世人' })
    expect(extractRefCandidate('今晚七点聚会')).toBeNull()
  })

  it('剪贴板经文：带引用行按章拆条（创1-3 → 3 条）', async () => {
    const resolver = async (ref: string) => (ref === '创1-3' ? gen13 : null)
    const items = await parseClipboardScripture('创1-3', resolver)
    expect(items.map((x) => x.ref)).toEqual(['创世记 1', '创世记 2', '创世记 3'])
  })

  it('剪贴板经文：无引用按编号成节 → 一条「剪贴板经文」', async () => {
    const items = await parseClipboardScripture('1. 神爱世人\n2. 甚至将他的独生子赐给他们', async () => null)
    expect(items).toHaveLength(1)
    expect(items[0].ref).toBe('剪贴板经文')
    expect(items[0].verses.map((v) => v.v)).toEqual([1, 2])
    expect(items[0].verses[1].t).toContain('独生子')
  })
})