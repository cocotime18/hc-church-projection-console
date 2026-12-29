import { describe, expect, it } from 'vitest'
import { computePrefetchList, computeVisibleThumbs, thumbNearViewport, thumbShouldUnmount } from './lazyThumb'

const asc = (a: number, b: number) => a - b

describe('页面墙缩略图按需挂载', () => {
  const view = { top: 100, bottom: 800 }

  it('视口内/±margin 内的页卡挂图，远处的不挂', () => {
    expect(thumbNearViewport({ top: 120, bottom: 300 }, view)).toBe(true)
    expect(thumbNearViewport({ top: 850, bottom: 1000 }, view)).toBe(true) // 下方 50px 余量内
    expect(thumbNearViewport({ top: 1050, bottom: 1200 }, view)).toBe(false) // 超出 200px 余量
    expect(thumbNearViewport({ top: -250, bottom: -100 }, view)).toBe(true) // 上方 100px 余量内
    expect(thumbNearViewport({ top: -500, bottom: -350 }, view)).toBe(false)
  })

  it('首帧无尺寸（视口或页卡高度为 0）一律不挂，避免开场全量挂载', () => {
    expect(thumbNearViewport({ top: 0, bottom: 0 }, view)).toBe(false)
    expect(thumbNearViewport({ top: 10, bottom: 160 }, { top: 0, bottom: 0 })).toBe(false)
  })

  it('滚远出 keep 区才回收，keep 区边界内保留（滞回防抖）', () => {
    const v = { top: 100, bottom: 300 } // keep 600：回收线 = -500 / 900
    expect(thumbShouldUnmount({ top: -1400, bottom: -1200 }, v, 600)).toBe(true)
    expect(thumbShouldUnmount({ top: -600, bottom: -400 }, v, 600)).toBe(false)
    expect(thumbShouldUnmount({ top: 1500, bottom: 1700 }, v, 600)).toBe(true)
    expect(thumbShouldUnmount({ top: 800, bottom: 1000 }, v, 600)).toBe(false)
  })

  it('视口无尺寸时不回收（还没布局，别把已挂的摘掉）', () => {
    expect(thumbShouldUnmount({ top: -5000, bottom: -4800 }, { top: 0, bottom: 0 })).toBe(false)
    const mounted = new Set([1, 5])
    expect([...computeVisibleThumbs([{ top: 0, bottom: 10 }], { top: 0, bottom: 0 }, mounted)].sort(asc)).toEqual([1, 5])
  })

  it('一次刷新：near 内必挂；已挂且仍在 keep 内的保留；出 keep 的回收', () => {
    // 14 张卡，每张 100 高（top = 0,100,...,1300）；视口 100..300
    // near ±200 → [-100,500] → 0..5；keep ±300 → [-200,600] → 6 保留（top 600 边界内），7..13 回收
    const rects = Array.from({ length: 14 }, (_, i) => ({ top: i * 100, bottom: i * 100 + 100 }))
    const v = { top: 100, bottom: 300 }
    expect([...computeVisibleThumbs(rects, v, new Set())].sort(asc)).toEqual([0, 1, 2, 3, 4, 5])
    const all = new Set(rects.map((_, i) => i))
    expect([...computeVisibleThumbs(rects, v, all)].sort(asc)).toEqual([0, 1, 2, 3, 4, 5, 6])
  })

  it('首屏 margin=0 只挂可见页卡，出完再按 ±200 预载', () => {
    const rects = Array.from({ length: 14 }, (_, i) => ({ top: i * 100, bottom: i * 100 + 100 }))
    const v = { top: 100, bottom: 300 }
    expect([...computeVisibleThumbs(rects, v, new Set(), { margin: 0, keep: 300 })].sort(asc)).toEqual([0, 1, 2, 3])
    expect([...computeVisibleThumbs(rects, v, new Set(), { margin: 200, keep: 300 })].sort(asc)).toEqual([0, 1, 2, 3, 4, 5])
  })

  it('reset=true（换节目/列宽变了）：不保留 keep 区里的旧挂载，整组重算', () => {
    const rects = Array.from({ length: 14 }, (_, i) => ({ top: i * 100, bottom: i * 100 + 100 }))
    const all = new Set(rects.map((_, i) => i))
    expect([...computeVisibleThumbs(rects, { top: 100, bottom: 300 }, all, { reset: true })].sort(asc)).toEqual([0, 1, 2, 3, 4, 5])
  })
})

describe('页面墙缩略图后台预热清单', () => {
  it('只列还没挂到墙上的页，按页序、带 URL', () => {
    const srcs = ['u0', 'u1', 'u2', 'u3', 'u4']
    const mounted = new Set([0, 1, 2, 3])
    expect(computePrefetchList(srcs, mounted)).toEqual([
      { i: 4, src: 'u4' },
    ])
    expect(computePrefetchList(srcs, new Set([0, 3]))).toEqual([
      { i: 1, src: 'u1' },
      { i: 2, src: 'u2' },
      { i: 4, src: 'u4' },
    ])
  })

  it('空 URL 跳过；整墙都挂上了或没有页 → 空清单', () => {
    expect(computePrefetchList(['u0', '', 'u2'], new Set([0]))).toEqual([{ i: 2, src: 'u2' }])
    expect(computePrefetchList(['u0', 'u1'], new Set([0, 1]))).toEqual([])
    expect(computePrefetchList([], new Set())).toEqual([])
  })
})