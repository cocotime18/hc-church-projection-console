// P2 第三批：界面字体设置持久化 + 导入/导出进度推送。
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => ({ ok: true, result: null })), isTauri: () => false, convertFileSrc: (p: string) => p }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(), save: vi.fn() }))

const mem = new Map<string, string>()
const fakeStorage = {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => { mem.set(k, String(v)) },
  removeItem: (k: string) => { mem.delete(k) },
}
const g = globalThis as Record<string, unknown>
if (!g.window) {
  g.window = {
    setTimeout: (fn: (...a: unknown[]) => void, ms: number) => setTimeout(fn, ms) as unknown as number,
    clearTimeout: (id: number) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
    addEventListener: () => {},
    removeEventListener: () => {},
    innerWidth: 1480,
    innerHeight: 960,
    localStorage: fakeStorage,
  }
}
if (!g.localStorage) g.localStorage = fakeStorage

import { applyPush, applyUiFontPrefs, hydrateUiFontPrefs, store } from './console'
import { UI_FONT_PREF_KEY } from '../lib/uiFontPrefs'

describe('P2 第三批 store', () => {
  beforeEach(() => {
    mem.clear()
    store.mock = true
    store.toast = null
    store.transferPb = { active: false, dir: 'export', pct: 0, msg: '', phase: 'idle' }
    store.uiFont = 'arke'
    store.uiFontWeight = '400'
    store.uiFontSize = '100'
  })

  it('applyUiFontPrefs：写入 store / localStorage，只改界面设置不动 plan', () => {
    const planBefore = JSON.stringify(store.plan)
    const r = applyUiFontPrefs({ font: 'sysKaiTi', weight: '600', size: '120' })
    expect(r).toEqual({ font: 'sysKaiTi', weight: '600', size: '120' })
    expect(store.uiFont).toBe('sysKaiTi')
    expect(store.uiFontWeight).toBe('600')
    expect(store.uiFontSize).toBe('120')
    expect(JSON.parse(mem.get(UI_FONT_PREF_KEY) || '{}')).toEqual({ font: 'sysKaiTi', weight: '600', size: '120' })
    expect(JSON.stringify(store.plan)).toBe(planBefore)
  })

  it('hydrateUiFontPrefs：重开时从 localStorage 恢复并校正非法值', () => {
    mem.set(UI_FONT_PREF_KEY, JSON.stringify({ font: 'sysSimSun', weight: '700', size: '125' }))
    hydrateUiFontPrefs()
    expect([store.uiFont, store.uiFontWeight, store.uiFontSize]).toEqual(['sysSimSun', '700', '125'])
    mem.set(UI_FONT_PREF_KEY, '{broken json')
    hydrateUiFontPrefs()
    expect([store.uiFont, store.uiFontWeight, store.uiFontSize]).toEqual(['arke', '400', '100'])
  })

  it('applyPush transfer：运行中更新百分比/文案，非运行态忽略', () => {
    store.transferPb = { active: true, dir: 'export', pct: 2, msg: '开始', phase: 'running' }
    applyPush({ kind: 'transfer', data: { dir: 'export', pct: 47, msg: '正在打包素材 1/3' } })
    expect(store.transferPb).toMatchObject({ pct: 47, msg: '正在打包素材 1/3', phase: 'running' })
    applyPush({ kind: 'transfer', data: { pct: 150, msg: 'x' } })
    expect(store.transferPb.pct).toBe(100)
    store.transferPb.phase = 'done'
    applyPush({ kind: 'transfer', data: { pct: 30, msg: 'stale' } })
    expect(store.transferPb).toMatchObject({ pct: 100, msg: 'x', phase: 'done' })
  })
})