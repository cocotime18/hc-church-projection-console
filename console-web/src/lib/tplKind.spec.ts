// tplKind 单测：模板类别与 core template_kind_for 同口径——只有歌曲（诗歌 / 歌曲文本）和经文有类别，
// 普通文本、通知、倒计时、媒体返回 null（不继承、不能跨类型套用）。
import { describe, expect, it } from 'vitest'
import { tplKindOf } from './tplKind'

describe('lib/tplKind.tplKindOf', () => {
  it('经文 → bible；诗歌 → song', () => {
    expect(tplKindOf({ type: 'bible', name: '创世记 1', verses: [{ t: '起初' }] })).toBe('bible')
    expect(tplKindOf({ type: 'poem', name: '一件礼物', sections: [] })).toBe('song')
  })

  it('歌曲文本：首行＝歌名且 ≥4 行 → song；带 poemSections / songLike → song', () => {
    const song = {
      type: 'text',
      name: '普世欢腾',
      lines: ['普世欢腾', '救主下降', '大地接他君王', '惟愿众心预备地方'],
    }
    expect(tplKindOf(song)).toBe('song')
    expect(tplKindOf({ type: 'text', name: '导入歌', lines: ['一', '二'], poemSections: [{ lines: ['一', '二'] }] })).toBe('song')
    expect(tplKindOf({ type: 'text', name: '某歌', lines: ['一'], songLike: true })).toBe('song')
  })

  it('歌名改长后：首行是歌名开头（如「一同齐声」vs「一同齐声宣扬」）仍判为歌曲文本', () => {
    const legacy = {
      type: 'text',
      name: '一同齐声宣扬',
      lines: [
        '一同齐声',
        '耶稣降生 普天同庆\n两千年前 为你为我',
        '小小君王 在马槽里\n天使天军 报好消息',
        '让我们一同齐声宣扬\n传报大好的消息',
      ],
    }
    expect(tplKindOf(legacy)).toBe('song')
    // 反方向（首行比歌名长）不放宽，避免把普通公告误判成歌曲
    expect(tplKindOf({ type: 'text', name: '祷告', lines: ['祷告 把一切交托给神', '第二行', '第三行', '第四行'] })).toBeNull()
  })

  it('普通文本 / 视频 / 音频 / 缺失 → null（不套模板）', () => {
    expect(tplKindOf({ type: 'text', name: '祷告', lines: ['祷 告\n把 一 切 交 托 给 神'] })).toBeNull()
    expect(tplKindOf({ type: 'text', name: '示例教会', lines: ['主日晚堂', '欢迎参加聚会'] })).toBeNull()
    expect(tplKindOf({ type: 'video', name: '圣餐视频', src: 'a.mp4' })).toBeNull()
    expect(tplKindOf({ type: 'audio', name: '背景音乐', src: 'a.mp3' })).toBeNull()
    expect(tplKindOf(undefined)).toBeNull()
  })
})