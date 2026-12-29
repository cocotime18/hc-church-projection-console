import { describe, expect, it } from 'vitest'
import { MATERIALS_FRESH_MAX_FAILS, MATERIALS_FRESH_STALE_MS, MaterialsLifecycle, isMaterialsFresh, needsThumb, scanButtonBusy, thumbVersion, uniqIds } from './materials'
import type { MaterialsStatus } from '../ipc/types'

function st(patch: Partial<MaterialsStatus> = {}): MaterialsStatus {
  return {
    phase: 'idle',
    job: 0,
    scanned: 0,
    accepted: 0,
    kept: 0,
    duplicates: 0,
    removed: 0,
    hashed: 0,
    hashTotal: 0,
    thumbTotal: 0,
    thumbDone: 0,
    thumbFailed: 0,
    queuedHi: 0,
    queuedLo: 0,
    startedAt: 0,
    updatedAt: 0,
    finishedAt: 0,
    lastError: null,
    lastResult: null,
    recent: [],
    ...patch,
  }
}

describe('T01 素材状态机 MaterialsLifecycle', () => {
  it('首次 idle 只做基线，不重复 finalize / toast', () => {
    const lc = new MaterialsLifecycle()
    expect(lc.onStatus(st({ phase: 'idle', job: 7 })).finalize).toBe(false)
    expect(lc.onStatus(st({ phase: 'idle', job: 7 })).finalize).toBe(false)
    expect(lc.finalizedJob).toBe(7)
  })

  it('active → idle 恰好 finalize 一次（同一 job 重复 idle 幂等）', () => {
    const lc = new MaterialsLifecycle()
    lc.onStatus(st({ phase: 'idle', job: 3 }))
    expect(lc.onStatus(st({ phase: 'scan', job: 4 })).finalize).toBe(false)
    expect(lc.onStatus(st({ phase: 'commit', job: 4 })).finalize).toBe(false)
    expect(lc.onStatus(st({ phase: 'idle', job: 4 })).finalize).toBe(true)
    expect(lc.onStatus(st({ phase: 'idle', job: 4 })).finalize).toBe(false)
  })

  it('丢 push 只靠 2.5s 轮询：基线后 job+1 直接 idle 也能收敛 finalize', () => {
    const lc = new MaterialsLifecycle()
    lc.onStatus(st({ phase: 'idle', job: 4 }))
    // 中间 active 事件全丢，下一拍轮询直接看到 idle job=5
    expect(lc.onStatus(st({ phase: 'idle', job: 5 })).finalize).toBe(true)
    expect(lc.onStatus(st({ phase: 'idle', job: 5 })).finalize).toBe(false)
  })

  it('扫描中关抽屉再重开：挂载时基线已是 active 同 job，之后 idle 仍会 finalize 一次', () => {
    const lc = new MaterialsLifecycle()
    lc.noteBaseline(st({ phase: 'scan', job: 9 }))
    expect(lc.onStatus(st({ phase: 'scan', job: 9 })).finalize).toBe(false)
    expect(lc.onStatus(st({ phase: 'idle', job: 9 })).finalize).toBe(true)
    expect(lc.onStatus(st({ phase: 'idle', job: 9 })).finalize).toBe(false)
  })

  it('thumbs 阶段 reloadLib=true，但不会误 finalize', () => {
    const lc = new MaterialsLifecycle()
    lc.onStatus(st({ phase: 'idle', job: 1 }))
    const step = lc.onStatus(st({ phase: 'thumbs', job: 2, thumbTotal: 3, thumbDone: 1 }))
    expect(step).toEqual({ finalize: false, reloadLib: true })
    expect(lc.onStatus(st({ phase: 'idle', job: 2 })).finalize).toBe(true)
  })

  it('启动失败复位：starting=false 且后端 idle 时按钮不卡死；活跃相位/starting 期间禁用防重入', () => {
    expect(scanButtonBusy(st({ phase: 'idle', job: 1 }), false, true)).toBe(false)
    expect(scanButtonBusy(st({ phase: 'idle', job: 1 }), true, true)).toBe(true)
    expect(scanButtonBusy(st({ phase: 'scan', job: 2 }), false, true)).toBe(true)
    expect(scanButtonBusy(st({ phase: 'commit', job: 2 }), false, true)).toBe(true)
    expect(scanButtonBusy(st({ phase: 'thumbs', job: 3 }), false, true)).toBe(true)
  })
})

describe('T01 §4.2.1 fresh 新鲜度与断线/连续失败自动解锁', () => {
  it('fresh 判定：connected、连续失败<3、8 秒内更新三者同时满足才新鲜', () => {
    expect(MATERIALS_FRESH_MAX_FAILS).toBe(3)
    expect(MATERIALS_FRESH_STALE_MS).toBe(8000)
    const now = 100_000
    // 正常新鲜
    expect(isMaterialsFresh({ connected: true, pollFails: 0, at: now - 1000, now })).toBe(true)
    expect(isMaterialsFresh({ connected: true, pollFails: 2, at: now - 1000, now })).toBe(true)
    // 断线 → 立即不新鲜
    expect(isMaterialsFresh({ connected: false, pollFails: 0, at: now - 1000, now })).toBe(false)
    // 连续失败达到 3 次 → 不新鲜
    expect(isMaterialsFresh({ connected: true, pollFails: 3, at: now - 1000, now })).toBe(false)
    expect(isMaterialsFresh({ connected: true, pollFails: 5, at: now - 1000, now })).toBe(false)
    // 8 秒边界：<8000 新鲜，>=8000 过期
    expect(isMaterialsFresh({ connected: true, pollFails: 0, at: now - 7999, now })).toBe(true)
    expect(isMaterialsFresh({ connected: true, pollFails: 0, at: now - 8000, now })).toBe(false)
    expect(isMaterialsFresh({ connected: true, pollFails: 0, at: now - 9000, now })).toBe(false)
    // 从未收到过 status（at=0）→ 不新鲜
    expect(isMaterialsFresh({ connected: true, pollFails: 0, at: 0, now })).toBe(false)
  })

  it('fresh=false 时旧 active（scan/commit/thumbs）自动解锁按钮；starting 在途仍禁用', () => {
    const scan = st({ phase: 'scan', job: 6 })
    const commit = st({ phase: 'commit', job: 6 })
    const thumbs = st({ phase: 'thumbs', job: 6 })
    expect(scanButtonBusy(scan, false, false)).toBe(false)
    expect(scanButtonBusy(commit, false, false)).toBe(false)
    expect(scanButtonBusy(thumbs, false, false)).toBe(false)
    expect(scanButtonBusy(scan, true, false)).toBe(true)
    // 新鲜时仍保持禁用不误解锁
    expect(scanButtonBusy(scan, false, true)).toBe(true)
  })

  it('断线 / 连续 ≥3 次 poll 失败 / 超 8 秒：fresh 失效解锁；重连 phase=idle 收敛解除旧 active', () => {
    const active = st({ phase: 'scan', job: 6 })
    const now = 50_000
    // 断线（connected=false）
    const freshOffline = isMaterialsFresh({ connected: false, pollFails: 0, at: now - 500, now })
    expect(freshOffline).toBe(false)
    expect(scanButtonBusy(active, false, freshOffline)).toBe(false)
    // 连续 3 次 poll 失败
    const fresh3 = isMaterialsFresh({ connected: true, pollFails: 3, at: now - 500, now })
    expect(fresh3).toBe(false)
    expect(scanButtonBusy(active, false, fresh3)).toBe(false)
    // 超过 8 秒无更新
    const freshStale = isMaterialsFresh({ connected: true, pollFails: 1, at: now - 8001, now })
    expect(freshStale).toBe(false)
    expect(scanButtonBusy(active, false, freshStale)).toBe(false)
    // 重连后拿到 idle 新状态：fresh 恢复，lifecycle 收敛 finalize，按钮回到可用
    const lc = new MaterialsLifecycle()
    lc.onStatus(active)
    expect(lc.onStatus(st({ phase: 'idle', job: 6 })).finalize).toBe(true)
    const freshBack = isMaterialsFresh({ connected: true, pollFails: 0, at: now, now: now + 100 })
    expect(freshBack).toBe(true)
    expect(scanButtonBusy(st({ phase: 'idle', job: 6 }), false, freshBack)).toBe(false)
  })
})

describe('T01 缩略图懒加载判定', () => {
  it('缺 cover / 相对 cover / 缺 thumbSrc / 出错 id 需要补图；绝对 cover+thumbSrc 不重复请求', () => {
    const base = { id: 'a', path: 'D:/date/video/a.mp4' }
    expect(needsThumb({ ...base, cover: '', thumbSrc: '' })).toBe(true)
    expect(needsThumb({ ...base, cover: 'thumbs/a.jpg', thumbSrc: '1|2' })).toBe(true)
    expect(needsThumb({ ...base, cover: 'D:/data/thumbs/a.jpg', thumbSrc: '' })).toBe(true)
    expect(needsThumb({ ...base, cover: 'D:/data/thumbs/a.jpg', thumbSrc: '1|2' })).toBe(false)
    expect(needsThumb({ ...base, cover: 'D:/data/thumbs/a.jpg', thumbSrc: '1|2' }, new Set(['a']))).toBe(true)
  })
  it('URL 缓存版本取正整数；批量 ids 去重保序', () => {
    expect(thumbVersion({ thumbAt: 123 })).toBe(123)
    expect(thumbVersion({})).toBe(0)
    expect(uniqIds(['b', 'a', 'b', ' ', 'c'])).toEqual(['b', 'a', 'c'])
  })
})