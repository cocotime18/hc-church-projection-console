// P1 第二批：新增前端工具函数单测（canAppendImport / resetCountdown / 导入格式表）。
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => ({ ok: true, result: null })), isTauri: () => false, convertFileSrc: (p: string) => p }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(), save: vi.fn() }))

const g = globalThis as Record<string, unknown>
if (!g.window) {
  g.window = {
    setTimeout: (fn: (...a: unknown[]) => void, ms: number) => setTimeout(fn, ms) as unknown as number,
    clearTimeout: (id: number) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
    addEventListener: () => {},
    removeEventListener: () => {},
    innerWidth: 1480,
    innerHeight: 960,
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
  }
}

import { invoke } from '@tauri-apps/api/core'
import { canAppendImport, IMPORT_EXTS, resetCountdown, store, transferState } from './console'

const invokeSpy = vi.mocked(invoke)

describe('P1 第二批工具函数', () => {
  beforeEach(() => {
    invokeSpy.mockClear()
    store.mock = false
    store.toast = null
    store.ui.currentSession = ''
    store.plan = { name: '', items: [] }
    transferState.importMode = 'new'
    transferState.importPick = false
  })

  it('canAppendImport：必须同时有当前场次和当前节目项', () => {
    expect(canAppendImport()).toBe(false)
    store.ui.currentSession = 's1'
    expect(canAppendImport()).toBe(false)
    store.plan = { name: 'P', items: [{ type: 'text', name: 'x' }] }
    store.ui.currentSession = ''
    expect(canAppendImport()).toBe(false)
    store.ui.currentSession = 's1'
    expect(canAppendImport()).toBe(true)
  })

  it('resetCountdown：调用 item.cdReset{startMs} 并提示从原秒数重计', async () => {
    store.plan = { name: 'P', items: [{ type: 'countdown', name: '倒计时', secs: 300 }] }
    const ok = await resetCountdown(0)
    expect(ok).toBe(true)
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', {
      cmd: 'item.cdReset',
      args: { item: 0, startMs: expect.any(Number) },
    })
    expect(store.toast).toMatchObject({ text: '已从 300 秒重新开始计时', level: 'info' })
  })

  it('导入格式表覆盖 6.3 全部后缀，默认导入目标=新场次卡片', () => {
    expect(IMPORT_EXTS).toEqual(expect.arrayContaining(['HC', 'hc', 'pcast', 'pect', 'rar', '7z', 'json']))
    expect(transferState).toMatchObject({ importMode: 'new', importPick: false })
  })
})