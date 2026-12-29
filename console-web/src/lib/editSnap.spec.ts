// 2026-12-28：编辑台拖动/缩放吸附几何单测（lib/editSnap.ts，从 EditDesk.vue onFDrag 抽出的纯函数）。
import { describe, expect, it } from 'vitest'
import { F_SNAP, clampNum, fCand, fPick, fSnapMove } from './editSnap'
import type { SnapOther } from './editSnap'

const other: SnapOther = { xl: 10, xc: 20, xr: 30, yt: 40, yc: 45, yb: 50 }

describe('lib/editSnap 吸附几何', () => {
  it('clampNum：夹在 [a, b] 区间内', () => {
    expect(clampNum(5, 0, 10)).toBe(5)
    expect(clampNum(-1, 0, 10)).toBe(0)
    expect(clampNum(11, 0, 10)).toBe(10)
  })

  it('fCand：画布 0/50/100 + 其他块的三条参考线', () => {
    expect(fCand([], 'x')).toEqual([0, 50, 100])
    expect(fCand([other], 'x')).toEqual([0, 50, 100, 10, 20, 30])
    expect(fCand([other], 'y')).toEqual([0, 50, 100, 40, 45, 50])
  })

  it('fPick：取 F_SNAP 阈值内最近的候选线，超出返回 null；正好等于阈值算命中', () => {
    expect(F_SNAP).toBe(1.1)
    expect(fPick(49.5, [0, 50, 100])).toEqual({ at: 50, gap: 0.5 })
    expect(fPick(48.8, [0, 50, 100])).toBeNull()
    expect(fPick(48.9, [0, 48.9])).toEqual({ at: 48.9, gap: 0 })
    // 多条在阈值内取最近
    expect(fPick(0.4, [0, 1.2])).toEqual({ at: 0, gap: -0.4 })
  })

  it('fSnapMove：起点/中点/终点三条锚线里取最近的一条', () => {
    // 锚线 10 / 20 / 30，离 0/50/100 都远 → 不吸附
    expect(fSnapMove(10, 20, [0, 50, 100])).toBeNull()
    // 终点 30 贴 29（gap -1）
    expect(fSnapMove(10, 20, [29, 100])).toEqual({ at: 29, gap: -1 })
    // 中点 20 贴 19.5（gap = 19.5 - 20 = -0.5）
    expect(fSnapMove(10, 20, [19.5, 100])).toEqual({ at: 19.5, gap: -0.5 })
    // 起点 0 已对齐 0，优先于终点贴 10.9（gap .9）
    expect(fSnapMove(0, 10, [0, 10.9])).toEqual({ at: 0, gap: 0 })
  })
})