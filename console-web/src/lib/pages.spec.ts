// W9：lib/pages 单测（itemPages：页墙/歌词 SVG 占位文本推导）。
import { describe, expect, it } from 'vitest'
import { itemPages } from './pages'
import type { Plan, UiState } from '../ipc/types'

const ui = (itemIndex: number, pageCount: number): UiState => ({ ...({} as UiState), itemIndex, pageCount })

describe('lib/pages.itemPages', () => {
  it('无 plan / items 非数组 / 越界 → []', () => {
    expect(itemPages(null, ui(0, 3))).toEqual([])
    expect(itemPages({ items: [] }, ui(0, 3))).toEqual([])
    expect(itemPages({ items: [{ type: 'text', lines: ['a'] }] }, ui(5, 1))).toEqual([])
  })

  it('text 项：按 lines[i] 拆行；缺页 → 占位 [""]', () => {
    const plan: Plan = { items: [{ type: 'text', lines: ['第一行\n第二行', '', '尾行'] }] }
    const out = itemPages(plan, ui(0, 4))
    expect(out.length).toBe(4)
    expect(out[0].lines).toEqual(['第一行', '第二行'])
    expect(out[1].lines).toEqual([''])
    expect(out[2].lines).toEqual(['尾行'])
    expect(out[3].lines).toEqual([''])
    expect(out[0].hue).toBe(150)
    expect(out[1].hue).toBe(197)
  })

  it('poem 项：第 0 页=歌名；其后按 sections[i-1].lines', () => {
    const plan: Plan = {
      items: [{ type: 'poem', name: 'Happy Day', sections: [{ label: '1', lines: ['快乐的一天'] }, { lines: ['副歌'] }] }],
    }
    const out = itemPages(plan, ui(0, 3))
    expect(out[0].lines).toEqual(['Happy Day'])
    expect(out[1].lines).toEqual(['快乐的一天'])
    expect(out[2].lines).toEqual(['副歌'])
  })

  it('bible 项：老经文每 4 节一页（不再每页只取第 1 节）', () => {
    const plan: Plan = {
      items: [{
        type: 'bible',
        name: '创世记',
        verses: [1, 2, 3, 4, 5].map((n) => ({ ref: String(n), t: `第${n}节` })),
      }],
    }
    const out = itemPages(plan, ui(0, 2))
    expect(out[0].lines).toEqual(['¹第1节 ²第2节 ³第3节 ⁴第4节'])
    expect(out[1].lines).toEqual(['⁵第5节'])
  })

  it('bible 项：套字块模板的短经文多节合并同一页，一页显示全部所选经节', () => {
    const plan: Plan = {
      items: [{
        type: 'bible',
        name: '创世记 1:2-5',
        layout: 'free',
        tplLayout: true,
        blocks: [{ role: 'body', fs: 4.8, lh: 1.2, w: 95, h: 80 }],
        verses: [
          { ref: '2', t: '地是空虚混沌。' },
          { ref: '3', t: '神说要有光。' },
          { ref: '4', t: '神看光是好的。' },
          { ref: '5', t: '神就造了空气。' },
        ],
      }],
    }
    const out = itemPages(plan, ui(0, 1))
    expect(out.length).toBe(1)
    expect(out[0].lines[0]).toContain('²地是空虚混沌。')
    expect(out[0].lines[0]).toContain('³神说要有光。')
    expect(out[0].lines[0]).toContain('⁴神看光是好的。')
    expect(out[0].lines[0]).toContain('⁵神就造了空气。')
  })

  it('其它类型（video/audio/…）：每页都是节目名', () => {
    const plan: Plan = { items: [{ type: 'video', name: '圣餐视频' }] }
    const out = itemPages(plan, ui(0, 2))
    expect(out.map((p) => p.lines)).toEqual([['圣餐视频'], ['圣餐视频']])
  })

  it('poem 拼接：仅在拼接歌自己的第一段 joined=true；回到自有段落不画线', () => {
    const plan: Plan = {
      items: [{
        type: 'poem',
        name: '第一首',
        sections: [
          { lines: ['A1'] },
          { lines: ['A2'] },
          { lines: ['B1'], from: '第二首' },
          { lines: ['B2'], from: '第二首' },
          { lines: ['A3'] },
          { lines: ['C1'], from: '第三首' },
        ],
      }],
    }
    const out = itemPages(plan, ui(0, 7))
    // 0=歌名, 1..6 = sections[0..5]；A3 是回到本节目原有段落，上方不画线
    expect(out.map((p) => !!p.joined)).toEqual([false, false, false, true, false, false, true])
  })

  it('poem 追加多段拼接：每首拼接歌只在其第一段画线，同组后续段不重复标', () => {
    const plan: Plan = {
      items: [{
        type: 'poem',
        name: '第一首',
        sections: [
          { lines: ['A1'] },
          { lines: ['B1'], from: '第二首' },
          { lines: ['B2'], from: '第二首' },
          { lines: ['B3'], from: '第二首' },
          { lines: ['C1'], from: '第三首' },
          { lines: ['C2'], from: '第三首' },
        ],
      }],
    }
    const out = itemPages(plan, ui(0, 7))
    expect(out.map((p) => !!p.joined)).toEqual([false, false, true, false, false, true, false])
  })

  it('poem 重复拼接同一首：相邻同来源段之间不画第二条线', () => {
    const plan: Plan = {
      items: [{
        type: 'poem',
        name: '第一首',
        sections: [
          { lines: ['A1'] },
          { lines: ['B1'], from: '同一首' },
          { lines: ['B2'], from: '同一首' },
          { lines: ['B3'], from: '同一首' },
          { lines: ['B4'], from: '同一首' },
        ],
      }],
    }
    const out = itemPages(plan, ui(0, 6))
    expect(out.map((p) => !!p.joined)).toEqual([false, false, true, false, false, false])
  })

  it('poem 删除拼接段后：剩余来源不再产生残留分界（自有段 + 单段拼接）', () => {
    const plan: Plan = {
      items: [{
        type: 'poem',
        name: '第一首',
        sections: [
          { lines: ['A1'] },
          { lines: ['B1'], from: '第二首' },
        ],
      }],
    }
    const out = itemPages(plan, ui(0, 3))
    expect(out.map((p) => !!p.joined)).toEqual([false, false, true])
  })

  it('poem 未拼接：全部段落 joined=false', () => {
    const plan: Plan = {
      items: [{ type: 'poem', name: '独唱', sections: [{ lines: ['一段'] }, { lines: ['二段'] }] }],
    }
    expect(itemPages(plan, ui(0, 3)).map((p) => !!p.joined)).toEqual([false, false, false])
  })

  it('bible / text 项：不参与拼接分界，joined 全为 false', () => {
    const bible: Plan = { items: [{ type: 'bible', verses: [{ t: 'a' }, { t: 'b' }] }] }
    expect(itemPages(bible, ui(0, 2)).map((p) => !!p.joined)).toEqual([false, false])
    const text: Plan = { items: [{ type: 'text', lines: ['x', 'y'] }] }
    expect(itemPages(text, ui(0, 2)).map((p) => !!p.joined)).toEqual([false, false])
  })
})