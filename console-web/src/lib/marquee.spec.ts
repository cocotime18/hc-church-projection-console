import { describe, expect, it } from 'vitest'
import { marqueeMetrics } from './marquee'

describe('marqueeMetrics', () => {
  it('短名称放得下时不滚动', () => {
    expect(marqueeMetrics(120, 60)).toEqual({ overflow: false, dist: 0, duration: 0 })
    // 亚像素误差不算溢出
    expect(marqueeMetrics(120, 120.6).overflow).toBe(false)
  })

  it('长名称溢出时按超出宽度滚动并限制时长', () => {
    const m = marqueeMetrics(120, 260)
    expect(m.overflow).toBe(true)
    expect(m.dist).toBe(140)
    expect(m.duration).toBe(5)
    const huge = marqueeMetrics(100, 2000)
    expect(huge.overflow).toBe(true)
    expect(huge.duration).toBe(14)
    const tiny = marqueeMetrics(100, 140)
    expect(tiny.duration).toBe(2.5)
  })
})