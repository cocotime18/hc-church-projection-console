import { describe, expect, it } from 'vitest'
import { bgPathKey, isBareBackgroundVideoPage, isBgSoundOn, isVideoPath, itemHasVisibleText, normalizeBgSoundMap, planPageBg, setBgSoundInMap } from './bgSound'

describe('bgSound 背景视频声音设置', () => {
  it('bgPathKey 与旧版 / Rust 同口径：去 file:/// 解码、反斜杠转 /、小写', () => {
    expect(bgPathKey('  file:///D:/HC%20%E6%8A%95%E5%BD%B1/a.MP4  ')).toBe('d:/hc 投影/a.mp4')
    expect(bgPathKey('D:\\date\\Imports\\A.mp4')).toBe('d:/date/imports/a.mp4')
    expect(bgPathKey('bg.mp4')).toBe('bg.mp4')
    expect(bgPathKey('   ')).toBe('')
  })

  it('isBgSoundOn 兼容绝对路径 / 原始 src / file:/// / 大小写差异，且只认严格 true', () => {
    const settings = { bgSound: { 'd:/date/video/a.mp4': true, 'bg.mp4': true, 'off.mp4': 'true' } }
    expect(isBgSoundOn(settings, 'D:\\date\\video\\a.mp4')).toBe(true)
    expect(isBgSoundOn(settings, 'bg.mp4')).toBe(true)
    expect(isBgSoundOn(settings, 'off.mp4')).toBe(false)
    expect(isBgSoundOn(settings, 'missing.mp4')).toBe(false)
    expect(isBgSoundOn(null, 'bg.mp4')).toBe(false)
    expect(isBgSoundOn({}, 'bg.mp4')).toBe(false)
  })

  it('planPageBg：pageBgs 非空优先，空串/缺省回退 item.bg', () => {
    const it = { bg: 'bg.mp4', pageBgs: ['', 'D:/v/p2.mp4', 7] }
    expect(planPageBg(it, 0)).toBe('bg.mp4')
    expect(planPageBg(it, 1)).toBe('D:/v/p2.mp4')
    expect(planPageBg(it, 2)).toBe('bg.mp4')
    expect(planPageBg(it, 9)).toBe('bg.mp4')
    expect(planPageBg(undefined, 0)).toBe('')
  })

  it('isVideoPath 识别常见视频扩展名与尾部查询串/锚点', () => {
    for (const p of ['a.mp4', 'a.MOV', 'a.webm?x=1', 'a.mkv#t', 'a.m4v']) expect(isVideoPath(p)).toBe(true)
    for (const p of ['a.png', 'a.jpg', 'a.mp3', 'mp4', '']) expect(isVideoPath(p)).toBe(false)
  })

  it('itemHasVisibleText：识别 lines / blocks / pageTextBlocks / sections / verses 任意非空文字', () => {
    expect(itemHasVisibleText({ name: '空页', lines: ['', '   '] })).toBe(false)
    expect(itemHasVisibleText({ name: 'x', lines: ['', '有一句歌词'] })).toBe(true)
    expect(itemHasVisibleText({ blocks: [{ type: 'image', text: '' }, { type: 'text', text: '  ' }] })).toBe(false)
    expect(itemHasVisibleText({ blocks: [{ type: 'text', text: '正文' }] })).toBe(true)
    expect(itemHasVisibleText({ pageTextBlocks: [[], [{ type: 'text', text: '逐页正文' }]] })).toBe(true)
    expect(itemHasVisibleText({ pageTextBlocks: [[{ type: 'text', text: '' }]] })).toBe(false)
    expect(itemHasVisibleText({ sections: [{ lines: ['', '副歌'] }] })).toBe(true)
    expect(itemHasVisibleText({ verses: [{ t: '' }, { t: '神爱世人' }] })).toBe(true)
    expect(itemHasVisibleText(undefined)).toBe(false)
  })

  it('isBareBackgroundVideoPage：日常歌曲/经文/文本页（含当前页空白）不显示背景播放条；空白视频页如「1111」保留', () => {
    // 截图里的「示例教会」：整项有歌词，哪怕当前页 lines[0] 为空也不是纯视频页
    expect(isBareBackgroundVideoPage({ type: 'text', name: '示例教会', lines: ['', '', '有歌词'] })).toBe(false)
    expect(isBareBackgroundVideoPage({ type: 'poem', name: '诗歌', sections: [{ lines: ['歌词'] }] })).toBe(false)
    expect(isBareBackgroundVideoPage({ type: 'bible', name: '经文', verses: [{ t: '经文' }] })).toBe(false)
    // 现场「1111」：整项没有任何文字，只是背景视频
    expect(isBareBackgroundVideoPage({ type: 'text', name: '1111', lines: [''], pageTextBlocks: [[]] })).toBe(true)
    // 单独视频节目由 itemMedia 分支处理，不走背景页判断；倒计时等内容类型也不显示背景播放条
    expect(isBareBackgroundVideoPage({ type: 'video', name: '圣餐视频' })).toBe(false)
    expect(isBareBackgroundVideoPage({ type: 'countdown', name: '倒计时' })).toBe(false)
    expect(isBareBackgroundVideoPage(undefined)).toBe(false)
  })

  it('setBgSoundInMap 开启只写 true，关闭删除键，不改原对象并清掉非 true 脏值', () => {
    const src = { 'a.mp4': true, 'b.mp4': 'true' as unknown as boolean }
    const on = setBgSoundInMap(src, 'C:\\v\\C.MP4', true)
    expect(on).toEqual({ 'a.mp4': true, 'c:/v/c.mp4': true })
    expect(src).toEqual({ 'a.mp4': true, 'b.mp4': 'true' })
    const off = setBgSoundInMap(on, 'a.mp4', false)
    expect(off).toEqual({ 'c:/v/c.mp4': true })
    expect(normalizeBgSoundMap(null)).toEqual({})
    expect(setBgSoundInMap({}, '  ', true)).toEqual({})
  })
})