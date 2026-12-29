import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  cmd: vi.fn(),
  showToast: vi.fn(),
  refreshInbox: vi.fn(async () => {}),
  openDialog: vi.fn(),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('../ipc/core', () => ({ cmd: mocks.cmd }))
vi.mock('./console', () => ({ showToast: mocks.showToast, refreshInbox: mocks.refreshInbox }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: mocks.openDialog }))

import { ppt, pptCommand, startPpt } from './ppt'

describe('stores/ppt：PPT 播放与投影舞台互不影响（让位/恢复）', () => {
  const events: string[] = []

  beforeEach(() => {
    events.length = 0
    vi.clearAllMocks()
    ppt.path = 'C:/tmp/demo.pptx'
    ppt.name = 'demo.pptx'
    ppt.screen = '1'
    ppt.busy = false
    ppt.playing = false
    ppt.error = ''
    ppt.total = 0
    ppt.pos = 0
    ppt.runState = 0
    mocks.cmd.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      events.push('cmd:' + name + ':' + String(args?.action))
      return { ok: true }
    })
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === 'ppt_displays') return [{ index: 1, label: '投影/副屏', primary: false }]
      if (name === 'ppt_start') {
        events.push('invoke:ppt_start')
        return { ok: true, playing: true, total: 5, position: 1, provider: 'WPS' }
      }
      return { ok: true }
    })
    // 只用到 window.setInterval；node 环境没有 window 时给最小桩
    if (!(globalThis as Record<string, unknown>).window) {
      vi.stubGlobal('window', { setInterval: vi.fn(() => 1), clearInterval: vi.fn() })
    }
  })

  it('startPpt：先发 display.cmd ppt-hold 让投影窗退位，再启动原生放映', async () => {
    await startPpt()
    expect(ppt.playing).toBe(true)
    const holdIdx = events.indexOf('cmd:display.cmd:ppt-hold')
    const startIdx = events.indexOf('invoke:ppt_start')
    expect(holdIdx).toBeGreaterThanOrEqual(0)
    expect(startIdx).toBeGreaterThan(holdIdx)
  })

  it('pptCommand(end)：放映结束后发 display.cmd ppt-resume 恢复投影窗，且不重复恢复', async () => {
    await startPpt()
    events.length = 0
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === 'ppt_cmd') return { ok: true, playing: false, total: 5, position: 5 }
      return { ok: true }
    })
    await pptCommand('end')
    expect(ppt.playing).toBe(false)
    expect(events).toContain('cmd:display.cmd:ppt-resume')
    expect(events.filter((e) => e === 'cmd:display.cmd:ppt-resume').length).toBe(1)
    events.length = 0
    await pptCommand('prev') // 已不在放映，操作后不会重复发 resume
    expect(events.filter((e) => e === 'cmd:display.cmd:ppt-resume').length).toBe(0)
  })

  it('startPpt 失败：自动发 ppt-resume 还原投影窗，不残留让位状态', async () => {
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === 'ppt_displays') return [{ index: 1, label: '投影/副屏', primary: false }]
      if (name === 'ppt_start') return { ok: false, error: 'PPT 打不开' }
      return { ok: true }
    })
    await startPpt()
    expect(ppt.playing).toBe(false)
    expect(events.filter((e) => e === 'cmd:display.cmd:ppt-hold').length).toBe(1)
    expect(events.filter((e) => e === 'cmd:display.cmd:ppt-resume').length).toBe(1)
    expect(mocks.showToast).toHaveBeenCalled()
  })
})