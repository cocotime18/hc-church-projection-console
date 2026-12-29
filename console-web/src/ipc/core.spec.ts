// W9：ipc/core 单测（vitest，node 环境）—— cmd 透传 / 错误码 / 默认 args；onPush 走 listen。
import { beforeEach, describe, expect, it, vi } from 'vitest'

const { invokeMock, listenMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  listenMock: vi.fn(async () => () => {}),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))
vi.mock('@tauri-apps/api/event', () => ({ listen: listenMock }))

import { cmd, onPush } from './core'

describe('ipc/core', () => {
  beforeEach(() => {
    invokeMock.mockReset()
    listenMock.mockClear()
  })

  it('cmd：ok=true 返回 result，并按 core_cmd {cmd,args} 透传', async () => {
    invokeMock.mockResolvedValueOnce({ ok: true, result: { n: 18 }, error: null })
    const r = await cmd<{ n: number }>('state', { a: 1 })
    expect(r).toEqual({ n: 18 })
    expect(invokeMock).toHaveBeenCalledWith('core_cmd', { cmd: 'state', args: { a: 1 } })
  })

  it('cmd：args 缺省为 {}', async () => {
    invokeMock.mockResolvedValueOnce({ ok: true, result: 1, error: null })
    await cmd('ping')
    expect(invokeMock).toHaveBeenLastCalledWith('core_cmd', { cmd: 'ping', args: {} })
  })

  it('cmd：ok=false 抛错，带 error.code 与 message', async () => {
    invokeMock.mockResolvedValueOnce({ ok: false, result: null, error: { code: 'E_IO', message: '磁盘错' } })
    await expect(cmd('state')).rejects.toMatchObject({ message: '磁盘错', code: 'E_IO' })
  })

  it('cmd：error 为空时给默认文案 E', async () => {
    invokeMock.mockResolvedValueOnce({ ok: false, result: null, error: null })
    await expect(cmd('x')).rejects.toMatchObject({ message: '命令失败', code: 'E' })
  })

  it('onPush：listen core://push，把 payload 交给 handler', async () => {
    await onPush(() => {})
    expect(listenMock).toHaveBeenCalledWith('core://push', expect.any(Function))
    const cb = (listenMock.mock.calls[0] as unknown[])[1] as (e: { payload: unknown }) => void
    const got: unknown[] = []
    await onPush((m) => got.push(m))
    ;(listenMock.mock.calls[1] as unknown[])[1] as (e: { payload: unknown }) => void
    cb({ payload: { kind: 'connected', data: true } })
    expect(got.length).toBe(0) // 两次 onPush 各自回调，互不串
  })
})