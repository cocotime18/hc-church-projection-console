import { describe, expect, it } from 'vitest'
import { mediaLoopOn } from './mediaLoop'

describe('mediaLoopOn 播放控制条循环按钮状态', () => {
  it('单独视频/音频节目：读项上的 loop，缺省关闭；本地点击后以本地为准', () => {
    expect(mediaLoopOn(false, null, undefined)).toBe(false)
    expect(mediaLoopOn(false, null, false)).toBe(false)
    expect(mediaLoopOn(false, null, true)).toBe(true)
    expect(mediaLoopOn(false, true, false)).toBe(true)
    expect(mediaLoopOn(false, false, true)).toBe(false)
  })

  it('背景视频（空白视频页如「1111」）：默认循环亮起，点一下可临时关掉，再点恢复', () => {
    expect(mediaLoopOn(true, null, undefined)).toBe(true)
    expect(mediaLoopOn(true, null, false)).toBe(true)
    expect(mediaLoopOn(true, false, undefined)).toBe(false)
    expect(mediaLoopOn(true, true, undefined)).toBe(true)
  })
})