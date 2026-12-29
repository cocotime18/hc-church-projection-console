import { describe, expect, it } from 'vitest'
import { shouldCloseThemePanelOnMousedown, type ThemePanelClickTarget } from './themePanel'

function fakeTarget(opts: { id?: string; inside?: string[] }): ThemePanelClickTarget {
  const inside = new Set(opts.inside ?? [])
  return {
    id: opts.id,
    closest: (sel: string) => (inside.has(sel) ? {} : null),
  }
}

describe('外观面板点外收起（对齐 6.3）', () => {
  it('点面板内部（皮肤格子/字体下拉）不收', () => {
    expect(shouldCloseThemePanelOnMousedown(fakeTarget({ inside: ['#themePanel'] }))).toBe(false)
  })

  it('点外观入口按钮本体或其内部图标不收（交给按钮 click 自己切换）', () => {
    expect(shouldCloseThemePanelOnMousedown(fakeTarget({ id: 'themeBtn' }))).toBe(false)
    expect(shouldCloseThemePanelOnMousedown(fakeTarget({ id: 'hTheme' }))).toBe(false)
    expect(shouldCloseThemePanelOnMousedown(fakeTarget({ inside: ['.thpill'] }))).toBe(false)
  })

  it('点页面其他地方（节目单/顶栏其它按钮/空白）要收', () => {
    expect(shouldCloseThemePanelOnMousedown(fakeTarget({ inside: ['.nav', 'button'] }))).toBe(true)
    expect(shouldCloseThemePanelOnMousedown(fakeTarget({ inside: ['#progList'] }))).toBe(true)
    expect(shouldCloseThemePanelOnMousedown({} as ThemePanelClickTarget)).toBe(true)
  })

  it('没有 target 时不动（不误关）', () => {
    expect(shouldCloseThemePanelOnMousedown(null)).toBe(false)
    expect(shouldCloseThemePanelOnMousedown(undefined)).toBe(false)
  })
})