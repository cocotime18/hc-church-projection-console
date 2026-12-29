import { describe, expect, it } from 'vitest'
import { tplCanSample, tplSampleFromItem } from './tplSample'
import type { PlanItem, UiTemplate } from '../ipc/types'

const base: UiTemplate = {
  id: 1797330002875,
  name: '999',
  kind: 'song',
  langs: {
    zh: {
      title: { font: 'Microsoft YaHei', fs: 6.05, posY: 1.81, lineHeight: 1.4, bold: true, shadow: 92 },
      body: { font: 'Microsoft YaHei', fs: 6.56, posY: 0, lineHeight: 1.4, bold: true, shadow: 92 },
    },
  },
}

const song = {
  name: '普世欢腾',
  type: 'text',
  titleStyle: { posY: 12, lineHeight: 1.36, font: 'Microsoft YaHei' },
  style: { posY: 12, lineHeight: 1.36, font: 'Microsoft YaHei' },
  pageTextBlocks: [
    [{ type: 'text', role: 'title', text: '普世欢腾', font: 'KaiTi', fs: 8.75, x: 2.95, y: 3.44, lh: 1.4, bold: true, align: 'center', color: '#ffffff' }],
    [{ type: 'text', role: 'body', text: '普世欢腾 救主下降', font: 'KaiTi', fs: 9.5, x: 1.35, y: 22, lh: 1.8, bold: true, align: 'left', color: '#ffee00' }],
  ],
} as unknown as PlanItem

describe('tplSampleFromItem 更新模板取样', () => {
  it('当前页有字块时按字块取样（含标题页），不再回落 style 空壳', () => {
    const tpl = tplSampleFromItem(base, song, 1)
    const zh = tpl.langs!.zh!
    expect(zh.title!.fs).toBe(8.75)
    expect(zh.title!.posY).toBe(3.44)
    expect(zh.title!.font).toBe('KaiTi')
    expect(zh.body!.fs).toBe(9.5)
    expect(zh.body!.posY).toBe(22)
    expect(zh.body!.lineHeight).toBe(1.8)
    expect(zh.body!.posX).toBe(1.35)
    expect(zh.body!.align).toBe('left')
    expect(zh.body!.color).toBe('#ffee00')
    // 模板原有、字块不带的字段保留模板原值
    expect(zh.title!.shadow).toBe(92)
    expect(zh.body!.shadow).toBe(92)
  })

  it('一套模板只存一种字体（取正文块，与 core one_font 同口径）', () => {
    const mixed = {
      ...song,
      pageTextBlocks: [
        [{ type: 'text', role: 'title', text: '普世欢腾', font: 'SimHei', fs: 8, x: 0, y: 2, lh: 1.4, bold: true }],
        [{ type: 'text', role: 'body', text: '歌词', font: 'KaiTi', fs: 6, x: 0, y: 0, lh: 1.3, bold: false }],
      ],
    } as unknown as PlanItem
    const zh = tplSampleFromItem(base, mixed, 1).langs!.zh!
    expect(zh.body!.font).toBe('KaiTi')
    expect(zh.title!.font).toBe('KaiTi')
  })

  it('取不到字块时原样保留模板底子，不会把模板清成默认空壳', () => {
    const empty = { name: '空页', type: 'text' } as unknown as PlanItem
    const tpl = tplSampleFromItem(base, empty, 0)
    expect(tpl.langs!.zh!.title!.fs).toBe(6.05)
    expect(tpl.langs!.zh!.title!.posY).toBe(1.81)
    expect(tpl.langs!.zh!.body!.fs).toBe(6.56)
    expect(tpl.langs!.zh!.body!.lineHeight).toBe(1.4)
  })
})

describe('tplCanSample 取样前保护', () => {
  it('当前页有文字块才允许取样', () => {
    expect(tplCanSample(song, 1)).toBe(true)
    expect(tplCanSample(song, 0)).toBe(true)
  })
  it('当前页没有字块（空页/越界/无节目）拒绝取样', () => {
    expect(tplCanSample(song, 2)).toBe(false)
    expect(tplCanSample({ name: '空页', pageTextBlocks: [[]] } as unknown as PlanItem, 0)).toBe(false)
    expect(tplCanSample({ name: '无块' } as unknown as PlanItem, 0)).toBe(false)
    expect(tplCanSample(undefined, 0)).toBe(false)
  })
  it('自由排版 blocks 非空也算可取样（经文等）', () => {
    const bible = { name: '创世记 1:1', type: 'bible', blocks: [{ type: 'text', role: 'body', fs: 4.2, x: 1, y: 2, lh: 1.2 }] } as unknown as PlanItem
    expect(tplCanSample(bible, 0)).toBe(true)
  })
  it('没有字块但带 style/titleStyle 的经文稿件允许取样（经文样式就存在这两处）', () => {
    const bible = {
      name: '创世记 1:1',
      type: 'bible',
      verses: [{ ref: '创世记 1:1', t: '起初，神创造天地。' }],
      titleStyle: { font: 'Microsoft YaHei', fs: 4.8, posY: 1.28, posX: 1.43, lineHeight: 1.2, bold: true, align: 'center', color: '#ffffff' },
      style: { font: 'Microsoft YaHei', fs: 5.5, posY: 11.54, posX: 1.43, lineHeight: 1.35, bold: false, align: 'left', color: '#ffffaa' },
    } as unknown as PlanItem
    expect(tplCanSample(bible, 0)).toBe(true)
  })
})

describe('经文模板取样（无字块，按 style/titleStyle）', () => {
  const baseBible: UiTemplate = {
    id: 1797337665299,
    name: '999',
    kind: 'bible',
    langs: {
      zh: {
        title: { font: 'Microsoft YaHei', fs: 4.2, posY: 1.28, posX: 1.43, lineHeight: 1.2, bold: true, align: 'center', color: '#ffffff', shadow: 92, dim: 16 },
        body: { font: 'Microsoft YaHei', fs: 4.2, posY: 11.54, posX: 1.43, lineHeight: 1.2, bold: true, align: 'left', color: '#ffffff', shadow: 92, dim: 16 },
      },
    },
  }
  const bible = {
    name: '创世记 1:1',
    type: 'bible',
    verses: [{ ref: '创世记 1:1', t: '起初，神创造天地。' }],
    titleStyle: { font: 'Microsoft YaHei', fs: 4.8, posY: 1.5, posX: 1.43, lineHeight: 1.25, bold: true, align: 'center', color: '#ffffff', shadow: 92, dim: 16 },
    style: { font: 'KaiTi', fs: 5.5, posY: 12.5, posX: 1.43, lineHeight: 1.35, bold: false, align: 'left', color: '#ffffaa', shadow: 92, dim: 16 },
  } as unknown as PlanItem

  it('经文的标题/正文从 item.titleStyle / item.style 取样，一套模板统一成正文那种字体', () => {
    const zh = tplSampleFromItem(baseBible, bible, 0).langs!.zh!
    expect(zh.title!.fs).toBe(4.8)
    expect(zh.title!.posY).toBe(1.5)
    expect(zh.title!.lineHeight).toBe(1.25)
    expect(zh.body!.fs).toBe(5.5)
    expect(zh.body!.posY).toBe(12.5)
    expect(zh.body!.lineHeight).toBe(1.35)
    expect(zh.body!.align).toBe('left')
    expect(zh.body!.color).toBe('#ffffaa')
    expect(zh.body!.bold).toBe(false)
    expect(zh.title!.font).toBe('KaiTi')
    expect(zh.body!.font).toBe('KaiTi')
    expect(zh.title!.shadow).toBe(92)
  })

  it('经文没有 style/titleStyle 时保留模板原值，不变默认空壳', () => {
    const bare = { name: '创世记 1:1', type: 'bible', verses: [] } as unknown as PlanItem
    const zh = tplSampleFromItem(baseBible, bare, 0).langs!.zh!
    expect(zh.title!.fs).toBe(4.2)
    expect(zh.body!.fs).toBe(4.2)
    expect(zh.body!.posY).toBe(11.54)
  })
})

describe('整页式模板 face 取样（6.3 saveCurTpl 同口径）', () => {
  it('自由排版节目取样时把 blocks 存成 face.blocks，文字清空、字体统一，保留非文字块', () => {
    const freeSong = {
      name: '一件礼物',
      type: 'poem',
      layout: 'free',
      style: { font: 'KaiTi', posY: 11, lineHeight: 1.3, color: '#ffffff', align: 'left', bold: true },
      titleStyle: { font: 'KaiTi', posY: 2, lineHeight: 1.4, color: '#ffffff', align: 'center', bold: true },
      blocks: [
        { type: 'text', role: 'title', text: '一件礼物', x: 0, y: 1.81, w: 100, fs: 6.05, font: 'SimHei', color: '#ffffff', align: 'center', lh: 1.4, bold: true, richByPage: { 0: '<b>x</b>' } },
        { type: 'text', role: 'body', text: '第一句歌词\n第二句歌词', x: 0, y: 20, w: 100, fs: 6.56, font: 'KaiTi', color: '#ffffff', align: 'center', lh: 1.16, bold: true },
        { type: 'shape', role: 'deco', x: 10, y: 10, w: 20, h: 5 },
      ],
    } as unknown as PlanItem
    const tpl = tplSampleFromItem({ ...base, kind: 'song' }, freeSong, 0)
    const face = tpl.face as { blocks: Record<string, unknown>[] }
    expect(Array.isArray(face?.blocks)).toBe(true)
    expect(face.blocks).toHaveLength(3)
    expect(face.blocks[0]!.text).toBe('')
    expect(face.blocks[0]!.font).toBe('KaiTi')
    expect(face.blocks[0]!.richByPage).toBeUndefined()
    expect(face.blocks[1]!.text).toBe('')
    expect(face.blocks[1]!.font).toBe('KaiTi')
    expect(face.blocks[1]!.y).toBe(20)
    expect(face.blocks[2]).toMatchObject({ type: 'shape', role: 'deco', w: 20 })
    expect(tpl.bg).toBeUndefined()
  })

  it('当前页不是自由排版且有旧 face 时删除 face，不把旧整页布局带到新模板', () => {
    const old = { ...base, face: { blocks: [{ type: 'text', role: 'title', text: '旧' }] } } as UiTemplate
    const tpl = tplSampleFromItem(old, song, 1)
    expect(tpl.face).toBeUndefined()
  })

  it('_freeBlocks 备份也作为 face 来源（退出自由排版后仍可取样）', () => {
    const withBackup = {
      ...song,
      name: '带备份',
      _freeBlocks: [{ type: 'text', role: 'body', text: '旧正文', font: 'KaiTi', x: 1, y: 2, lh: 1.3 }],
    } as unknown as PlanItem
    const tpl = tplSampleFromItem(base, withBackup, 1)
    const face = tpl.face as { blocks: Record<string, unknown>[] }
    expect(face.blocks).toHaveLength(1)
    expect(face.blocks[0]!.text).toBe('')
    expect(face.blocks[0]!.font).toBe('KaiTi')
  })
})
