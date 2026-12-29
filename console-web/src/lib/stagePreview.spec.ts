import { describe, expect, it } from 'vitest'
import { isLocalVideoPath, provisionalPreviewMeta, shouldArmVideoFrame, shouldPlayPreviewVideo, shouldUnloadSlotVideo, slotMediaKey } from './stagePreview'

describe('舞台预览动态背景判定', () => {
  it('本地 mp4/webm/mov 背景识别为视频，图片不误判', () => {
    expect(isLocalVideoPath('D:/data/imports/a/1798128693548.mp4')).toBe(true)
    expect(isLocalVideoPath('D:\\data\\a\\bg.WEBM')).toBe(true)
    expect(isLocalVideoPath('/data/a/bg.mov')).toBe(true)
    expect(isLocalVideoPath('D:/data/imports/a/1798128693547.jpg')).toBe(false)
    expect(isLocalVideoPath('D:/data/imports/a/1798129226001.png')).toBe(false)
    expect(isLocalVideoPath('https://example.com/a.mp4')).toBe(false)
    expect(isLocalVideoPath('assets/a.mp4')).toBe(false)
  })

  it('文本页优先取 pageBgs[page] 的动态视频背景，不沿用上一页', () => {
    const item = {
      type: 'text',
      bg: 'D:/x/item-bg.mp4',
      pageBgs: ['D:/x/p0.mp4', 'D:/x/p1.png', 'D:/x/p2.mp4'],
    }
    expect(provisionalPreviewMeta(item, 0, 0)).toMatchObject({
      kind: 'video', slot: 'bg', videoSrc: 'D:/x/p0.mp4', item: 0, page: 0,
    })
    // 第 2 页是静态图，不能因为第 1 页是视频而继续显示旧视频
    expect(provisionalPreviewMeta(item, 0, 1)).toBeNull()
    expect(provisionalPreviewMeta(item, 0, 2)).toMatchObject({
      kind: 'video', slot: 'bg', videoSrc: 'D:/x/p2.mp4', item: 0, page: 2,
    })
  })

  it('pageBgs 缺页时回落 item.bg；视频节目走 Item 槽', () => {
    expect(provisionalPreviewMeta({ type: 'text', bg: 'D:/x/item.mp4' }, 0, 0)).toMatchObject({
      kind: 'video', slot: 'bg', videoSrc: 'D:/x/item.mp4', item: 0, page: 0,
    })
    expect(provisionalPreviewMeta({ type: 'video', src: 'D:/x/movie.mp4', bg: 'D:/x/poster.png' }, 8, 0)).toMatchObject({
      kind: 'video', slot: 'item', videoSrc: 'D:/x/movie.mp4', item: 8, page: 0,
    })
    expect(provisionalPreviewMeta({ type: 'video', src: '' }, 8, 0)).toBeNull()
  })
})

describe('舞台槽元素复用（2026-12-25 内存优化）', () => {
  it('槽内媒体元素的 key 与 gen 无关：同 kind 恒定，不同 kind 不同 → Vue 复用元素不每页重建', () => {
    expect(slotMediaKey('video')).toBe(slotMediaKey('video'))
    expect(slotMediaKey('image')).toBe(slotMediaKey('image'))
    expect(slotMediaKey('video')).not.toBe(slotMediaKey('image'))
  })
  it('只有视频槽且真有 <video> 元素时，翻槽后才卸载 src 释放解码器', () => {
    expect(shouldUnloadSlotVideo('video', true)).toBe(true)
    expect(shouldUnloadSlotVideo('video', false)).toBe(false)
    expect(shouldUnloadSlotVideo('image', true)).toBe(false)
    expect(shouldUnloadSlotVideo('empty', true)).toBe(false)
  })
  it('rVFC 门闩按帧 key 注册一次：同 key 不重复注册，换页的新 key 必须重新注册', () => {
    expect(shouldArmVideoFrame(undefined, 'k1')).toBe(true)
    expect(shouldArmVideoFrame('k1', 'k1')).toBe(false)
    expect(shouldArmVideoFrame('k1', 'k2')).toBe(true)
  })
})

describe('舞台预览视频默认自动起播', () => {
  it('视频页 meta 匹配当前页即自动挂 <video> 播，不需要额外按钮 key', () => {
    const m = { kind: 'video', slot: 'bg', videoSrc: 'D:/x/bg.mp4', item: 0, page: 0 }
    expect(shouldPlayPreviewVideo(m, 0, 0)).toBe(true)
    expect(shouldPlayPreviewVideo(m, 0, 1)).toBe(false)
    expect(shouldPlayPreviewVideo(m, 3, 0)).toBe(false)
  })
  it('非视频页、缺视频源、加载失败时不挂 <video>', () => {
    expect(shouldPlayPreviewVideo({ kind: 'image', item: 0, page: 0 }, 0, 0)).toBe(false)
    expect(shouldPlayPreviewVideo({ kind: 'video', videoSrc: '', item: 0, page: 0 }, 0, 0)).toBe(false)
    expect(shouldPlayPreviewVideo({ kind: 'video', videoSrc: 'D:/x/bg.mp4', item: 0, page: 0 }, 0, 0, true)).toBe(false)
    expect(shouldPlayPreviewVideo(null, 0, 0)).toBe(false)
  })
})
