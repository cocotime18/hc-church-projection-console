import { describe, expect, it } from 'vitest'
import { PptStageGuard } from './pptStageGuard'

describe('PptStageGuard（PPT 放映与投影舞台互不影响）', () => {
  it('开始放映只让位一次，重复同步不重复发 hold；结束恢复一次', () => {
    const g = new PptStageGuard()
    expect(g.active).toBe(false)
    expect(g.syncPlaying(true)).toBe('hold')
    expect(g.active).toBe(true)
    expect(g.syncPlaying(true)).toBeNull()
    expect(g.syncPlaying(false)).toBe('resume')
    expect(g.active).toBe(false)
    expect(g.syncPlaying(false)).toBeNull()
  })

  it('停止后再次放映会重新让位；启动尚未确认时也能提前让位', () => {
    const g = new PptStageGuard()
    expect(g.syncPlaying(true)).toBe('hold')
    expect(g.syncPlaying(false)).toBe('resume')
    expect(g.syncPlaying(true)).toBe('hold')
    expect(g.active).toBe(true)
  })

  it('display.cmd 失败回滚后，下一轮轮询会重试 hold / resume', () => {
    const g = new PptStageGuard()
    expect(g.syncPlaying(true)).toBe('hold')
    g.rollback(false) // 等效第一次 ppt-hold 发送失败
    expect(g.syncPlaying(true)).toBe('hold')

    g.reset()
    g.syncPlaying(true)
    expect(g.syncPlaying(false)).toBe('resume')
    g.rollback(true) // 等效 ppt-resume 发送失败
    expect(g.syncPlaying(false)).toBe('resume')
  })

  it('从未放映/让位时 syncPlaying(false) 不发多余 resume', () => {
    const g = new PptStageGuard()
    expect(g.syncPlaying(false)).toBeNull()
    expect(g.syncPlaying(false)).toBeNull()
  })
})