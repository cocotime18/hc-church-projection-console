// T03：中栏歌词视图纯函数单测（6.3 lyricLikeItem 口径 + 分步 push 稳定组合判定）。
import { describe, expect, it } from 'vitest'
import type { Plan, PlanItem, UiState } from '../ipc/types'
import {
  defaultMidViewFor,
  effectiveMidView,
  isLyricLikeItem,
  stableMidViewTarget,
} from './midView'

const item = (over: Partial<PlanItem> = {}): PlanItem => ({ type: 'text', name: '测试', ...over })

function uiFor(plan: Plan, over: Partial<UiState> = {}): UiState {
  const idx = typeof over.itemIndex === 'number' ? over.itemIndex : 0
  const cur = plan.items[idx]
  return {
    name: plan.name ?? '',
    revision: 1,
    dirty: false,
    itemCount: plan.items.length,
    itemIndex: idx,
    itemName: String(cur?.name ?? ''),
    itemType: String(cur?.type ?? ''),
    pageIndex: 0,
    pageCount: 1,
    currentSession: 'sA',
    items: plan.items.map((it) => ({ name: String(it.name ?? ''), type: String(it.type ?? ''), pageCount: 1 })),
    ...over,
  } as UiState
}

describe('lib/midView.isLyricLikeItem（6.3 lyricLikeItem 口径）', () => {
  it('poem / bible 恒为歌词类', () => {
    expect(isLyricLikeItem(item({ type: 'poem', name: '诗歌', sections: [] }))).toBe(true)
    expect(isLyricLikeItem(item({ type: 'bible', name: '创世记', verses: [{ t: '起初' }] }))).toBe(true)
  })

  it('歌曲文本：首行=歌名且 ≥4 行/平均行长≤32，或带非空 poemSections → true', () => {
    const song = item({
      type: 'text',
      name: '普世欢腾',
      lines: ['普世欢腾', '救主下降', '大地接祂君王', '惟愿众心预备地方'],
    })
    expect(isLyricLikeItem(song)).toBe(true)
    expect(isLyricLikeItem(item({ type: 'text', name: '导入歌', lines: ['一'], poemSections: [{ lines: ['一', '二'] }] }))).toBe(true)
  })

  it('歌名改长（首行是歌名开头）仍算歌曲文本：能切歌词视图', () => {
    const legacy = item({
      type: 'text',
      name: '一同齐声宣扬',
      lines: [
        '一同齐声',
        '耶稣降生 普天同庆\n两千年前 为你为我',
        '小小君王 在马槽里\n天使天军 报好消息',
        '让我们一同齐声宣扬\n传报大好的消息',
      ],
    })
    expect(isLyricLikeItem(legacy)).toBe(true)
    expect(defaultMidViewFor(legacy)).toBe('lyrics')
    expect(effectiveMidView('lyrics', legacy)).toBe('lyrics')
  })

  it('普通文本（公告/长段落/首行≠歌名）→ false', () => {
    expect(isLyricLikeItem(item({ type: 'text', name: '祷告', lines: ['祷 告\n把 一 切 交 托 给 神'] }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'text', name: '示例教会', lines: ['主日晚堂', '欢迎参加聚会'] }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'text', name: '公告', lines: ['本周公告', '一', '二', '三'] }))).toBe(false)
  })

  it('不信任误标/残留的 songLike=true：2 行普通公告仍为 false，poemSections=[] 不触发', () => {
    const misTagged = item({ type: 'text', name: '家事公告', lines: ['本周家事', '请大家留意'], songLike: true })
    expect(isLyricLikeItem(misTagged)).toBe(false)
    expect(isLyricLikeItem(item({ type: 'text', name: '公告', lines: ['公告', '第二行'], songLike: true, poemSections: [] }))).toBe(false)
    // songLike=true 但内容本身满足歌曲文本规则时，仍按内容规则判为歌曲（不是靠 songLike）
    expect(isLyricLikeItem(item({
      type: 'text',
      name: '真歌',
      lines: ['真歌', '第一句', '第二句', '第三句'],
      songLike: true,
    }))).toBe(true)
  })

  it('刚好 4 行边界：平均行长 32 → true；平均行长 33 → false', () => {
    const avg32 = item({
      type: 'text',
      name: '歌名',
      lines: ['歌名', '甲'.repeat(42), '乙'.repeat(42), '丙'.repeat(42)], // (2+42+42+42)/4 = 32
    })
    const avg33 = item({
      type: 'text',
      name: '歌名',
      lines: ['歌名', '甲'.repeat(43), '乙'.repeat(43), '丙'.repeat(44)], // (2+43+43+44)/4 = 33
    })
    expect(isLyricLikeItem(avg32)).toBe(true)
    expect(isLyricLikeItem(avg33)).toBe(false)
    // 刚好 3 行即使均长很短也不满足 ≥4 行
    expect(isLyricLikeItem(item({ type: 'text', name: '短歌', lines: ['短歌', '一句', '两句'] }))).toBe(false)
  })

  it('视频/音频/倒计时/图片/PPT/未知类型/空项 → false', () => {
    expect(isLyricLikeItem(item({ type: 'video', name: '视频' }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'audio', name: '音频' }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'countdown', name: '倒计时' }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'image', name: '图片' }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'ppt', name: 'PPT' }))).toBe(false)
    expect(isLyricLikeItem(item({ type: 'custom', name: '其它' }))).toBe(false)
    expect(isLyricLikeItem(item({ type: undefined, name: '未知' }))).toBe(false)
    expect(isLyricLikeItem(undefined)).toBe(false)
    expect(isLyricLikeItem(null)).toBe(false)
  })
})

describe('lib/midView.defaultMidViewFor / effectiveMidView', () => {
  const poem = item({ type: 'poem', name: '诗歌' })
  const bible = item({ type: 'bible', name: '创世记' })
  const songText = item({ type: 'text', name: '歌', lines: ['歌', '一', '二', '三'] })
  const plain = item({ type: 'text', name: '公告', lines: ['本周公告', '第二行'] })
  const video = item({ type: 'video', name: '视频' })
  const misTagged = item({ type: 'text', name: '公告', lines: ['本周公告', '第二行'], songLike: true })

  it('默认视图：歌曲/经文/歌曲文本 → lyrics；普通文本/媒体/误标 songLike 公告 → pages', () => {
    expect(defaultMidViewFor(poem)).toBe('lyrics')
    expect(defaultMidViewFor(bible)).toBe('lyrics')
    expect(defaultMidViewFor(songText)).toBe('lyrics')
    expect(defaultMidViewFor(plain)).toBe('pages')
    expect(defaultMidViewFor(video)).toBe('pages')
    expect(defaultMidViewFor(misTagged)).toBe('pages')
    expect(defaultMidViewFor(undefined)).toBe('pages')
  })

  it('有效视图：歌曲类尊重 pages/lyrics；非歌词类无论请求 lyrics 还是 pages 都强制 pages', () => {
    expect(effectiveMidView('pages', poem)).toBe('pages')
    expect(effectiveMidView('lyrics', poem)).toBe('lyrics')
    expect(effectiveMidView('lyrics', bible)).toBe('lyrics')
    expect(effectiveMidView('pages', bible)).toBe('pages')
    expect(effectiveMidView('lyrics', songText)).toBe('lyrics')
    expect(effectiveMidView('lyrics', plain)).toBe('pages')
    expect(effectiveMidView('pages', plain)).toBe('pages')
    expect(effectiveMidView('lyrics', video)).toBe('pages')
    expect(effectiveMidView('lyrics', misTagged)).toBe('pages')
    expect(effectiveMidView('lyrics', undefined)).toBe('pages')
  })
})

describe('lib/midView.stableMidViewTarget（分步 push 原子组合）', () => {
  const planA: Plan = {
    name: '场次A',
    items: [item({ type: 'text', name: '公告A' }), item({ type: 'poem', name: '歌曲A' })],
  }
  const planB: Plan = {
    name: '场次B',
    items: [item({ type: 'poem', name: '歌曲B' }), item({ type: 'video', name: '视频B' })],
  }

  it('空 plan / 空 ui（冷启动未就绪）→ null，不产出可误归一的默认视图', () => {
    const emptyPlan: Plan = { name: '', items: [] }
    const emptyUi = uiFor(emptyPlan, { name: '', itemCount: 0, itemIndex: 0, itemName: '', itemType: '', currentSession: '' })
    expect(stableMidViewTarget(emptyPlan, emptyUi)).toBeNull()
    expect(stableMidViewTarget(null, emptyUi)).toBeNull()
    expect(stableMidViewTarget(emptyPlan, null)).toBeNull()
  })

  it('一致组合 → 返回当前项与包含 session/index/type 的稳定键', () => {
    const ui = uiFor(planA, { itemIndex: 1, currentSession: 'sA' })
    const target = stableMidViewTarget(planA, ui)
    expect(target).not.toBeNull()
    expect(target?.item).toBe(planA.items[1])
    expect(target?.index).toBe(1)
    expect(target?.session).toBe('sA')
    expect(target?.key).toBe('sA\u00011\u0001poem')
  })

  it('新 state（新场次）配旧 plan → null；新 snapshot 配旧 ui → null；不得错配归一', () => {
    // 新 ui 先到：场次 B/itemIndex 0/歌曲，但 store.plan 仍是场次 A
    const uiB = uiFor(planB, { currentSession: 'sB', itemIndex: 0 })
    expect(stableMidViewTarget(planA, uiB)).toBeNull()
    // 新 plan 先到：planB 配旧 ui（场次 A/itemIndex 1/歌曲A）
    const uiA = uiFor(planA, { currentSession: 'sA', itemIndex: 1 })
    expect(stableMidViewTarget(planB, uiA)).toBeNull()
    // 两边都到齐 → 稳定目标
    expect(stableMidViewTarget(planB, uiB)?.key).toBe('sB\u00010\u0001poem')
  })

  it('同名单场次下新 itemIndex 配旧 plan 的 items（类型/名字对不上）→ null', () => {
    const oldPlan: Plan = {
      name: '同场',
      items: [item({ type: 'text', name: '公告' }), item({ type: 'text', name: '旧文本' })],
    }
    const newUi = uiFor(
      { name: '同场', items: [item({ type: 'text', name: '公告' }), item({ type: 'poem', name: '新歌' })] },
      { itemIndex: 1 },
    )
    expect(stableMidViewTarget(oldPlan, newUi)).toBeNull()
  })

  it('同场次翻页（pageIndex 变化）不换键；仅改名（名字变、session/index/type 不变）键相同', () => {
    const ui0 = uiFor(planA, { itemIndex: 1, currentSession: 'sA', pageIndex: 0 })
    const ui1 = uiFor(planA, { itemIndex: 1, currentSession: 'sA', pageIndex: 3 })
    expect(stableMidViewTarget(planA, ui0)?.key).toBe(stableMidViewTarget(planA, ui1)?.key)

    const renamed: Plan = {
      name: '场次A',
      items: [item({ type: 'text', name: '公告A' }), item({ type: 'poem', name: '歌曲A（改名）' })],
    }
    const uiRenamed = uiFor(renamed, { itemIndex: 1, currentSession: 'sA' })
    expect(stableMidViewTarget(planA, ui0)?.key).toBe(stableMidViewTarget(renamed, uiRenamed)?.key)
  })

  it('跨场次即使 itemIndex/类型相同，稳定键也不同（currentSession 参与键）', () => {
    const sameItems: PlanItem[] = [item({ type: 'poem', name: '诗歌' })]
    const p: Plan = { name: '同名', items: sameItems }
    const kA = stableMidViewTarget(p, uiFor(p, { currentSession: 'sA' }))?.key
    const kB = stableMidViewTarget(p, uiFor(p, { currentSession: 'sB' }))?.key
    expect(kA).toBe('sA\u00010\u0001poem')
    expect(kB).toBe('sB\u00010\u0001poem')
    expect(kA).not.toBe(kB)
  })
})