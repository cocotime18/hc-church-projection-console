import { describe, expect, it } from 'vitest'
import {
  DEFAULT_UI_FONT_PREFS,
  UI_FONTS,
  UI_FONT_SIZES,
  UI_FONT_WEIGHTS,
  normalizeUiFontPrefs,
  resolveUiFontPrefs,
} from './uiFontPrefs'

describe('P2-1 uiFontPrefs', () => {
  it('选项表与 6.3 同口径（16 字体 / 5 字重 / 5 档字号）', () => {
    expect(UI_FONTS).toHaveLength(16)
    expect(UI_FONTS[0]).toMatchObject({ key: 'arke', group: '默认' })
    expect(UI_FONT_WEIGHTS.map((w) => w.key)).toEqual(['300', '400', '500', '600', '700'])
    expect(UI_FONT_SIZES.map((s) => s.key)).toEqual(['90', '100', '110', '120', '125'])
  })

  it('normalize：合法值保留，缺失/非法值回落默认', () => {
    expect(normalizeUiFontPrefs(null)).toEqual(DEFAULT_UI_FONT_PREFS)
    expect(normalizeUiFontPrefs({ font: 'sysKaiTi', weight: '600', size: '120' }))
      .toEqual({ font: 'sysKaiTi', weight: '600', size: '120' })
    expect(normalizeUiFontPrefs({ font: 'nope', weight: '999', size: '77' }))
      .toEqual(DEFAULT_UI_FONT_PREFS)
    // 数字型 weight/size 也接受（localStorage 可能存成数字）
    expect(normalizeUiFontPrefs({ weight: 500 as unknown as string, size: 125 as unknown as string }))
      .toEqual({ font: 'arke', weight: '500', size: '125' })
  })

  it('resolve：字体族/预览文案/缩放换算正确', () => {
    const r = resolveUiFontPrefs({ font: 'tools3000Mono', weight: '700', size: '125' })
    expect(r.group).toBe('Tools3000')
    expect(r.family).toContain('Cascadia Mono')
    expect(r.preview).toBe('Arke 文件管理器 Aa 123')
    expect(r.zoom).toBe(1.25)
  })
})