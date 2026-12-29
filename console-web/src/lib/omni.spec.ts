import { describe, expect, it } from 'vitest'
import { findPlanHits, highlightParts, planItemText, refActionLabel, refCountLabel } from './omni'

describe('omni（P0-2 全能搜索）', () => {
  it('节目单内按名称/歌词/经文命中，多词都要命中', () => {
    const items = [
      { type: 'poem', name: '恩典之路', sections: [{ lines: ['你是我的主', '引我走正义路'] }] },
      { type: 'bible', name: '约翰福音 3:16', verses: [{ t: '神爱世人' }] },
      { type: 'text', name: '通知', lines: ['今晚七点聚会'] },
    ]
    expect(planItemText(items[0])).toContain('引我走正义路')
    const h1 = findPlanHits(items, '恩典 正义路')
    expect(h1).toHaveLength(1)
    expect(h1[0].index).toBe(0)
    expect(h1[0].name).toBe('恩典之路')
    expect(h1[0].snippet).toContain('正义路')
    expect(findPlanHits(items, '神爱世人')[0].index).toBe(1)
    expect(findPlanHits(items, '不存在')).toHaveLength(0)
  })

  it('高亮切分：不区分大小写、多词', () => {
    const parts = highlightParts('恩典之路 Grace', '恩典 grace')
    expect(parts.filter((p) => p.hit).map((p) => p.text)).toEqual(['恩典', 'Grace'])
    expect(parts.map((p) => p.text).join('')).toBe('恩典之路 Grace')
  })

  it('经文引用动作文案：单节 / 整章 / 多章整段', () => {
    const base = { book: '约翰福音', ch1: 3, v1: 16, ch2: 3, v2: 16, entries: [{ ch: 3, v: 16 }] }
    expect(refActionLabel({ ...base, whole: false })).toBe('加入 约翰福音 3:16')
    expect(refActionLabel({ ...base, whole: true })).toBe('加入整章 约翰福音 3')
    const multi = { book: '创世记', ch1: 1, v1: 1, ch2: 3, v2: 31, whole: true, entries: Array.from({ length: 86 }, (_, i) => ({ ch: 1 + Math.floor(i / 31), v: 1, t: '' })) }
    expect(refActionLabel(multi)).toBe('加入整段 创世记 1-3')
    expect(refCountLabel(multi)).toBe('3 章 · 86 节')
  })
})