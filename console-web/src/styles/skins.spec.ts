// 17 套经典皮肤：data-theme / color-scheme / 未知旧 t3 key 回退苹果灰 / 清掉旧 t3 属性与内联变量。
import { describe, expect, it } from 'vitest'
import { DEFAULT_SKIN, SKINS, applySkin, normalizeSkinKey, skinOf } from './skins'

const g = globalThis as Record<string, unknown>
if (!g.document) {
  const el = {
    attrs: {} as Record<string, string>,
    style: {} as Record<string, unknown> & { setProperty(k: string, v: string): void; removeProperty(k: string): void },
    setAttribute(k: string, v: string): void { this.attrs[k] = v },
    getAttribute(k: string): string | undefined { return this.attrs[k] },
    removeAttribute(k: string): void { delete this.attrs[k] },
  }
  el.style.setProperty = function (k: string, v: string): void { this[k] = v }
  el.style.removeProperty = function (k: string): void { delete this[k] }
  g.document = { documentElement: el }
}

interface DocStub {
  documentElement: {
    attrs: Record<string, string>
    getAttribute(k: string): string | undefined
    setAttribute(k: string, v: string): void
    removeAttribute(k: string): void
    style: Record<string, unknown> & { setProperty(k: string, v: string): void; removeProperty(k: string): void }
  }
}

function doc(): DocStub['documentElement'] {
  return (g as { document: DocStub }).document.documentElement
}

describe('17 套皮肤 · 压测', () => {
  it('SKINS 17 套、key 唯一、默认苹果灰、未知 key 回落第一套', () => {
    expect(SKINS.length).toBe(17)
    expect(new Set(SKINS.map((s) => s.key)).size).toBe(17)
    expect(DEFAULT_SKIN).toBe('appleLight')
    expect(skinOf('不存在').key).toBe('appleLight')
    expect(applySkin('appleLight')).toMatchObject({ name: '苹果灰', bg: '#f5f5f7', card: '#ffffff', acc: '#007aff', dark: false })
  })

  it('切 17 套皮肤 200 次：每次 data-theme / color-scheme 都对', () => {
    const d = doc()
    for (let i = 0; i < 200; i++) {
      const s = SKINS[i % SKINS.length]
      applySkin(s.key)
      expect(d.getAttribute('data-theme')).toBe(s.key)
      expect(d.style.colorScheme).toBe(s.dark ? 'dark' : 'light')
    }
  })

  it('旧 t3 组合 key 一律回退苹果灰（并清掉旧 t3 属性 / 内联主题变量）', () => {
    const d = doc()
    d.setAttribute('data-mode', 'dark')
    d.setAttribute('data-material', 'porcelain')
    d.setAttribute('data-accent', 'ocean')
    d.setAttribute('data-auto-fallback', '1')
    d.style.setProperty('--bg', '#000')
    d.style.setProperty('--acc', '#2563eb')
    d.style.setProperty('--ui-font', 'KaiTi')
    expect(normalizeSkinKey('t3:light:porcelain:ocean:1')).toBe('appleLight')
    const s = applySkin('t3:light:porcelain:ocean:1')
    expect(s.key).toBe('appleLight')
    expect(d.getAttribute('data-theme')).toBe('appleLight')
    expect(d.getAttribute('data-mode')).toBeUndefined()
    expect(d.getAttribute('data-material')).toBeUndefined()
    expect(d.getAttribute('data-accent')).toBeUndefined()
    expect(d.getAttribute('data-auto-fallback')).toBeUndefined()
    expect(d.style['--bg']).toBeUndefined()
    expect(d.style['--acc']).toBeUndefined()
    // 界面字体变量不属于主题变量，不能被误清
    expect(d.style['--ui-font']).toBe('KaiTi')
    expect(d.style.colorScheme).toBe('light')
  })

  it('深色皮肤：macDark / win11Contrast → dark', () => {
    for (const k of ['macDark', 'win11Contrast']) {
      const s = applySkin(k)
      expect(s.dark).toBe(true)
      expect(doc().getAttribute('data-theme')).toBe(k)
      expect(doc().style.colorScheme).toBe('dark')
    }
  })
})