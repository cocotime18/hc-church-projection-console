// W9：stores/console 纯函数单测（validSeq / seqPagesOf / applyPush；Tauri 模块打桩，node 环境给 window 计时器垫片）。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => ({ ok: true, result: null })), isTauri: () => false, convertFileSrc: (p: string) => p }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(), save: vi.fn() }))

const g = globalThis as Record<string, unknown>
if (!g.window) {
  g.window = {
    setTimeout: (fn: (...a: unknown[]) => void, ms: number) => setTimeout(fn, ms) as unknown as number,
    clearTimeout: (id: number) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
    addEventListener: () => {},
    removeEventListener: () => {},
    innerWidth: 1480,
    innerHeight: 960,
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
  }
}

import { invoke } from '@tauri-apps/api/core'
import { applyPush, bgmSmartBadge, bgmSmartToastText, clearNotice, displayIsFrozen, inboxClear, inboxDelete, looksLikeSongNameList, noteMaterialsPollFail, openSession, pageCanPaste, pageCopy, pageCopyMany, pageCountOf, pageCut, pageCutMany, pageDeleteMany, pageFloorOf, pageMove, pagePaste, pageSecEditable, parseSongNamesFromText, sendNotice, seqPagesOf, setBgmSmart, setMaterialsStatus, songNameCleanup, songSearchProbes, store, toggleDisplayFreeze, validSeq, videoDuckFactor } from './console'
import type { MaterialsStatus } from '../ipc/types'

const invokeSpy = vi.mocked(invoke)

describe('stores/console 纯函数', () => {
  it('validSeq：只留 0..pageCount-1 的整数页下标，保留顺序与重复', () => {
    expect(validSeq(undefined, 5)).toEqual([])
    expect(validSeq({ type: 'text' }, 5)).toEqual([])
    expect(validSeq({ type: 'text', playSeq: [3, 0, 3, 5, -1, 1.5, '2' as unknown as number, 4] }, 5)).toEqual([3, 0, 3, 2, 4])
    expect(validSeq({ type: 'text', playSeq: [] }, 5)).toEqual([])
  })

  it('seqPagesOf：poem 第 0 页=歌名（title 不参与编排），其后段标签', () => {
    const item = { type: 'poem', sections: [{ label: '主歌', lines: ['a'] }, { lines: ['b'] }] }
    expect(seqPagesOf(item, 3)).toEqual([
      { idx: 0, label: '歌名', title: true },
      { idx: 1, label: '主歌' },
      { idx: 2, label: '第 2 段' },
    ])
  })

  it('seqPagesOf：bible 多页带序号、单页不带', () => {
    expect(seqPagesOf({ type: 'bible', ref: '创世记 1:1', name: '创世记' }, 2)).toEqual([
      { idx: 0, label: '创世记 1:1 · 1' },
      { idx: 1, label: '创世记 1:1 · 2' },
    ])
    expect(seqPagesOf({ type: 'bible', name: '创世记' }, 1)).toEqual([{ idx: 0, label: '创世记' }])
  })

  it('seqPagesOf：video/audio/countdown 只有一页标题（title），text 默认「第 N 页」', () => {
    expect(seqPagesOf({ type: 'video' }, 1)).toEqual([{ idx: 0, label: '视频', title: true }])
    expect(seqPagesOf({ type: 'audio' }, 1)).toEqual([{ idx: 0, label: '音频', title: true }])
    expect(seqPagesOf({ type: 'countdown' }, 1)).toEqual([{ idx: 0, label: '计时', title: true }])
    expect(seqPagesOf({ type: 'text' }, 2)).toEqual([
      { idx: 0, label: '第 1 页' },
      { idx: 1, label: '第 2 页' },
    ])
  })
})

describe('stores/console.applyPush', () => {
  beforeEach(() => {
    store.toast = null
  })

  it('state → store.ui 且 connected=true', () => {
    const ui = { name: 'S', revision: 7, dirty: false, itemCount: 18, itemIndex: 1, itemName: '祷告', itemType: 'text', pageIndex: 0, pageCount: 9, currentSession: 'x', items: [] }
    applyPush({ kind: 'state', data: ui })
    expect(store.ui).toMatchObject({ itemName: '祷告', pageCount: 9, revision: 7 })
    expect(store.connected).toBe(true)
  })

  it('sessions → store.sessions + currentSession', () => {
    applyPush({ kind: 'sessions', data: { current: 's1', list: [{ id: 's1', name: 'A', at: '', count: 1 }] } })
    expect(store.sessions.length).toBe(1)
    expect(store.currentSession).toBe('s1')
  })

  it('templates / snapshot / connected', () => {
    applyPush({ kind: 'templates', data: [{ name: '999', kind: 'song' }] })
    expect(store.templates.length).toBe(1)
    const seq = store.planSeq
    applyPush({ kind: 'snapshot', data: { plan: { name: 'P', items: [{ name: 'x' }] }, itemIndex: 0, pageIndex: 0, settings: { scale: 1.6 } } })
    expect(store.plan.name).toBe('P')
    expect(store.planSeq).toBe(seq + 1)
    applyPush({ kind: 'connected', data: false })
    expect(store.connected).toBe(false)
  })

  it('recovered → 弹出「状态服务已重启，未保存改动已从磁盘恢复」', () => {
    applyPush({ kind: 'recovered', data: { from_disk: true } })
    expect(store.toast).toMatchObject({ text: '状态服务已重启，未保存改动已从磁盘恢复', level: 'info' })
  })

  it('toast → store.toast 文案与级别', () => {
    applyPush({ kind: 'toast', data: { text: '已保存', level: 'info' } })
    expect(store.toast).toMatchObject({ text: '已保存', level: 'info' })
    applyPush({ kind: 'toast', data: { text: '出错了' } })
    expect(store.toast).toMatchObject({ text: '出错了', level: 'info' })
  })

  it('T01 materials 状态写入重置 pollFails/materialsAt；连续失败累加（fresh 解锁依赖）', () => {
    store.materialsPollFails = 2
    noteMaterialsPollFail()
    expect(store.materialsPollFails).toBe(3)
    noteMaterialsPollFail()
    expect(store.materialsPollFails).toBe(4)

    const before = Date.now()
    const scan = { phase: 'scan', job: 2 } as MaterialsStatus
    setMaterialsStatus(scan)
    expect(store.materials).toMatchObject({ phase: 'scan', job: 2 })
    expect(store.materialsPollFails).toBe(0)
    expect(store.materialsAt).toBeGreaterThanOrEqual(before)

    store.materialsPollFails = 3
    applyPush({ kind: 'materials', data: { phase: 'idle', job: 2 } as MaterialsStatus })
    expect(store.materials).toMatchObject({ phase: 'idle', job: 2 })
    expect(store.materialsPollFails).toBe(0)
    expect(store.materialsAt).toBeGreaterThanOrEqual(before)

    store.materials = null
    store.materialsAt = 0
    store.materialsPollFails = 0
  })
})
describe('W9d：《歌名》清单批量加（6.3 parseSongNamesFromText / looksLikeSongNameList / songNameCleanup）', () => {
  it('parseSongNamesFromText：按顺序提《》歌名、去调号/副歌/括号备注、同名去重、一个书名号拆多首', () => {
    const t = '《忠心到永远G升A➕我的生命献给你副歌》\n《奇异恩典》\n《奇异恩典》\n《恩典太美丽（副歌）》'
    expect(parseSongNamesFromText(t)).toEqual(['忠心到永远', '我的生命献给你', '奇异恩典', '恩典太美丽'])
    expect(parseSongNamesFromText('今天唱《活着为要敬拜你》和《1=G 宝贵十架》')).toEqual(['活着为要敬拜你', '宝贵十架'])
  })
  it('looksLikeSongNameList：多书名号=歌单；单书名号带长歌词行=一首歌词（不是歌单）', () => {
    expect(looksLikeSongNameList('《奇异恩典》《宝贵十架》')).toBe(true)
    expect(looksLikeSongNameList('《奇异恩典》')).toBe(true)
    const lyric = '《奇异恩典》\n奇异恩典 何等甘甜 我罪已得赦免 前我失丧今被寻回 瞎眼今得看见\n'
    expect(looksLikeSongNameList(lyric)).toBe(false)
  })
  it('songSearchProbes：全名搜不到就逐级缩短成前 7/6/5/4/3 字', () => {
    expect(songSearchProbes('忠心到永远')).toEqual(['忠心到永远', '忠心到永', '忠心到'])
    expect(songSearchProbes('恩典')).toEqual(['恩典'])
  })
})

describe('通知：sendNotice / clearNotice（6.3 setNotice 同口径）', () => {
  beforeEach(() => {
    store.mock = false
    invokeSpy.mockClear()
  })
  afterEach(() => {
    store.mock = true
  })

  it('sendNotice：连续空白归并成一个空格、去首尾空白后再 notice.set', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    await sendNotice('  浙C·C12345  车主\n挪车下! ')
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', expect.objectContaining({
      cmd: 'notice.set',
      args: { text: '浙C·C12345 车主 挪车下!' },
    }))
  })

  it('sendNotice：纯空白 → 走 notice.clear', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    await sendNotice('   \n ')
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', expect.objectContaining({ cmd: 'notice.clear' }))
  })

  it('clearNotice：发 notice.clear', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    await clearNotice()
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', expect.objectContaining({ cmd: 'notice.clear' }))
  })
})

describe('T02：当前场次归一与 openSession 切屏前预取 snapshot', () => {
  afterEach(() => {
    store.mock = true
    store.screen = 'home'
    store.currentSession = ''
    store.plan = { name: '', items: [] }
    store.sessions = []
    store.ui = { ...store.ui, currentSession: '' }
    invokeSpy.mockClear()
  })

  it('applyPush sessions：current 为 null/空/空列表时清空旧 currentSession，不残留 mock 旧 id', () => {
    store.currentSession = 's1797804057903_0_5359'
    applyPush({ kind: 'sessions', data: { current: null, list: [] } })
    expect(store.currentSession).toBe('')
    expect(store.sessions).toEqual([])

    store.currentSession = 's1797804057903_0_5359'
    applyPush({ kind: 'sessions', data: { current: '', list: [] } })
    expect(store.currentSession).toBe('')

    applyPush({ kind: 'sessions', data: { current: ' s1 ', list: [{ id: 's1', name: 'A', at: '', count: 1 }] } })
    expect(store.currentSession).toBe('s1')
  })

  it('applyPush state：currentSession 为 null/空白时归一为 ""', () => {
    const base = { name: 'S', revision: 1, dirty: false, itemCount: 0, itemIndex: 0, itemName: '', itemType: '', pageIndex: 0, pageCount: 0, items: [] }
    applyPush({ kind: 'state', data: { ...base, currentSession: null as unknown as string } })
    expect(store.ui.currentSession).toBe('')
    applyPush({ kind: 'state', data: { ...base, currentSession: '   ' } })
    expect(store.ui.currentSession).toBe('')
    applyPush({ kind: 'state', data: { ...base, currentSession: 's1' } })
    expect(store.ui.currentSession).toBe('s1')
  })

  it('openSession：session.open 返回后先等 display.snapshot，应用新 plan.name 才切 screen=main', async () => {
    store.mock = false
    store.screen = 'home'
    store.plan = { name: '旧场次', items: [] }
    let releaseSnap: (v: unknown) => void = () => {}
    const snapP = new Promise((resolve) => { releaseSnap = resolve })
    invokeSpy
      .mockResolvedValueOnce({ ok: true, result: null })
      .mockResolvedValueOnce(snapP)

    const p = openSession('s1')
    await new Promise((r) => setTimeout(r, 0))
    expect(store.screen).toBe('home')
    expect(store.plan.name).toBe('旧场次')

    releaseSnap({ ok: true, result: { plan: { name: '新场次', items: [] }, itemIndex: 0, pageIndex: 0 } })
    await p
    expect(store.screen).toBe('main')
    expect(store.plan.name).toBe('新场次')
  })

  it('openSession：snapshot 拉取失败时清空旧 plan.name 回退「节目单」后再切 main', async () => {
    store.mock = false
    store.screen = 'home'
    store.plan = { name: '旧场次', items: [] }
    invokeSpy
      .mockResolvedValueOnce({ ok: true, result: null })
      .mockRejectedValueOnce(new Error('snapshot failed'))

    await openSession('s2')
    expect(store.screen).toBe('main')
    expect(store.plan.name).toBe('')
  })
})


describe('T04：投影冻结/解冻状态切换', () => {
  beforeEach(() => {
    store.mock = false
    invokeSpy.mockClear()
    store.ui.display = { open: true, frozen: false }
  })
  afterEach(() => {
    store.mock = true
    store.ui.display = { open: false, frozen: false }
  })

  it('未开投影：返回 need_open，不发 display.freeze，不把冻结态写进本地 state', async () => {
    store.ui.display = { open: false, frozen: false }
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { open: false, frozen: false } })
    expect(await toggleDisplayFreeze()).toBe('need_open')
    expect(displayIsFrozen()).toBe(false)
    expect(invokeSpy).toHaveBeenCalledTimes(1)
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', expect.objectContaining({ cmd: 'display.status' }))
  })

  it('打开未冻结：发 display.freeze true；再点解冻发 false 并更新 state.display.frozen', async () => {
    invokeSpy
      .mockResolvedValueOnce({ ok: true, result: { open: true, frozen: false } })
      .mockResolvedValueOnce({ ok: true, result: { frozen: true } })
    expect(await toggleDisplayFreeze()).toBe('frozen')
    expect(displayIsFrozen()).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'display.freeze',
      args: { frozen: true },
    }))

    invokeSpy
      .mockResolvedValueOnce({ ok: true, result: { open: true, frozen: true } })
      .mockResolvedValueOnce({ ok: true, result: null })
    expect(await toggleDisplayFreeze()).toBe('unfrozen')
    expect(displayIsFrozen()).toBe(false)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'display.freeze',
      args: { frozen: false },
    }))
  })

  it('core 返回 false 时以 core 状态为准；命令失败返回 failed 且不改按钮状态', async () => {
    invokeSpy
      .mockResolvedValueOnce({ ok: true, result: { open: true, frozen: false } })
      .mockResolvedValueOnce({ ok: true, result: { frozen: false } })
    expect(await toggleDisplayFreeze()).toBe('unfrozen')
    expect(displayIsFrozen()).toBe(false)

    invokeSpy
      .mockResolvedValueOnce({ ok: true, result: { open: true, frozen: false } })
      .mockRejectedValueOnce(new Error('ipc fail'))
    expect(await toggleDisplayFreeze()).toBe('failed')
    expect(displayIsFrozen()).toBe(false)
  })
})

describe('单页复制/粘贴/剪切（6.3 pageClip 同口径）', () => {
  beforeEach(() => {
    store.mock = false
    invokeSpy.mockClear()
    store.pageClip = null
    store.toast = null
    store.plan = {
      name: 'P',
      items: [
        { name: '示例教会', type: 'text', lines: ['', '', ''] },
        { name: '圣诞单页-花环', type: 'text', lines: [''] },
        { name: '一件礼物', type: 'poem', sections: [{ label: '', lines: ['a'] }, { label: '', lines: ['b'] }] },
        { name: '圣餐视频', type: 'video' },
      ],
    }
    store.ui = { ...store.ui, itemIndex: 0, pageIndex: 0 }
  })
  afterEach(() => {
    store.mock = true
    store.pageClip = null
    store.toast = null
  })

  it('只有 poem/text 可做单页操作；粘贴必须同类型', () => {
    expect(pageSecEditable(store.plan.items[0])).toBe(true)
    expect(pageSecEditable(store.plan.items[2])).toBe(true)
    expect(pageSecEditable(store.plan.items[3])).toBe(false)
    expect(pageCanPaste(store.plan.items[0])).toBe(false)
    store.pageClip = { itemType: 'text', count: 1 }
    expect(pageCanPaste(store.plan.items[0])).toBe(true)
    expect(pageCanPaste(store.plan.items[2])).toBe(false)
  })

  it('pageCopy 发 page.copy 并记下来源类型；pagePaste 发 page.paste 且提示插到第 N 页', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    expect(await pageCopy(1, 0)).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.copy',
      args: { item: 1, page: 0 },
    }))
    expect(store.pageClip).toEqual({ itemType: 'text', count: 1 })
    expect(store.toast?.text).toContain('已复制第 1 页')

    expect(await pagePaste(0, 4)).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.paste',
      args: { item: 0, page: 4 },
    }))
    expect(store.toast?.text).toContain('第 6 页')
  })

  it('歌曲歌名页不复制；跨类型粘贴本地拦截，不发命令', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    expect(await pageCopy(2, 0)).toBe(false)
    expect(store.toast?.text).toContain('歌名页')
    expect(invokeSpy).not.toHaveBeenCalled()

    store.pageClip = { itemType: 'poem', count: 1 }
    expect(await pagePaste(0, 0)).toBe(false)
    expect(store.toast?.text).toContain('另一种节目')
    expect(invokeSpy).not.toHaveBeenCalled()
  })

  it('pageCut 发 page.cut 并写入页面剪贴板', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    expect(await pageCut(0, 2)).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.cut',
      args: { item: 0, page: 2 },
    }))
    expect(store.pageClip).toEqual({ itemType: 'text', count: 1 })
    expect(store.toast?.text).toContain('已剪切第 3 页')
  })
})

describe('页面多选命令（2026-12-25 对齐 6.3 pageMulti / 右键菜单 / 快捷键）', () => {
  beforeEach(() => {
    store.mock = false
    invokeSpy.mockClear()
    invokeSpy.mockResolvedValue({ ok: true, result: null })
    store.pageClip = null
    store.pageMulti = []
    store.toast = null
    store.plan = {
      name: 'P',
      items: [
        { name: '示例教会', type: 'text', lines: ['p0', 'p1', 'p2', 'p3'] },
        { name: '一件礼物', type: 'poem', sections: [{ label: '', lines: ['a'] }, { label: '', lines: ['b'] }, { label: '', lines: ['c'] }] },
        { name: '圣餐视频', type: 'video' },
      ],
    }
    store.ui = { ...store.ui, itemIndex: 0, pageIndex: 1, pageCount: 4, itemCount: 3 }
  })
  afterEach(() => {
    store.mock = true
    store.pageClip = null
    store.pageMulti = []
    store.toast = null
  })

  it('pageFloorOf / pageCountOf 与 6.3 同口径：歌曲有固定歌名页、文本按 lines/pageTextBlocks', () => {
    const poem = store.plan.items[1]
    expect(pageFloorOf(store.plan.items[0])).toBe(0)
    expect(pageFloorOf(poem)).toBe(1)
    expect(pageCountOf(store.plan.items[0])).toBe(4)
    expect(pageCountOf(poem)).toBe(4) // 歌名页 + 3 段
    expect(pageCountOf({ type: 'text', lines: ['a'], pageTextBlocks: [[], [], []] })).toBe(3)
  })

  it('pageCopyMany 去重升序并滤掉歌名页/越界页，发 page.copyMany，记剪贴板为多页且不清多选', async () => {
    store.pageMulti = [1, 3]
    expect(await pageCopyMany(0, [3, 1, 3, 99])).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.copyMany',
      args: { item: 0, pages: [1, 3] },
    }))
    expect(store.pageClip).toEqual({ itemType: 'text', count: 2 })
    expect(store.toast?.text).toContain('已复制选中的 2 页')
    expect(store.pageMulti).toEqual([1, 3]) // 复制不清多选（6.3 同款）

    // 歌曲：歌名页(0)被过滤，只剩 1..3
    expect(await pageCopyMany(1, [0, 1, 2])).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.copyMany',
      args: { item: 1, pages: [1, 2] },
    }))
    expect(store.pageClip).toEqual({ itemType: 'poem', count: 2 })
  })

  it('pageCopyMany 只有歌名页时本地拦截，不发命令', async () => {
    expect(await pageCopyMany(1, [0])).toBe(false)
    expect(store.toast?.text).toContain('歌名页')
    expect(invokeSpy).not.toHaveBeenCalled()
  })

  it('pageCutMany 发 page.cutMany、清多选、剪贴板记多页；超删（低于最少保留页）本地拦截', async () => {
    store.pageMulti = [0, 2]
    expect(await pageCutMany(0, [0, 2])).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.cutMany',
      args: { item: 0, pages: [0, 2] },
    }))
    expect(store.pageClip).toEqual({ itemType: 'text', count: 2 })
    expect(store.pageMulti).toEqual([])
    expect(store.toast?.text).toContain('已剪切选中的 2 页')

    invokeSpy.mockClear()
    // 歌曲 4 页最少留 2 页（歌名页 + 1 段），选 3 页删掉后剩 1 页 → 拦截
    expect(await pageCutMany(1, [1, 2, 3])).toBe(false)
    expect(store.toast?.text).toContain('至少得留一页')
    expect(invokeSpy).not.toHaveBeenCalled()
  })

  it('pageDeleteMany 发 page.delete、清多选并提示可撤销；pageMove 发 page.move 并清多选', async () => {
    store.pageMulti = [1, 2]
    expect(await pageDeleteMany(0, [2, 1])).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.delete',
      args: { item: 0, pages: [1, 2] },
    }))
    expect(store.pageMulti).toEqual([])
    expect(store.toast?.text).toContain('已删除选中的 2 页')
    expect(store.toast?.text).toContain('Ctrl+Z 可恢复')

    expect(await pageDeleteMany(0, [0])).toBe(true)
    expect(store.toast?.text).toContain('已删除第 1 页')

    store.pageMulti = [2]
    expect(await pageMove(0, 2, 1)).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.move',
      args: { item: 0, from: 2, to: 1 },
    }))
    expect(store.pageMulti).toEqual([])
    expect(store.toast?.text).toContain('上移一位')
  })

  it('多页粘贴清多选，提示粘贴页数；applyPush state 换项清多选、同项翻页不清', () => {
    store.pageClip = { itemType: 'text', count: 2 }
    expect(pageCanPaste(store.plan.items[0])).toBe(true)
    store.pageMulti = [1, 2]
    applyPush({ kind: 'state', data: { ...store.ui, pageIndex: 3 } })
    expect(store.pageMulti).toEqual([1, 2])
    applyPush({ kind: 'state', data: { ...store.ui, itemIndex: 1 } })
    expect(store.pageMulti).toEqual([])
  })

  it('pagePaste 多页时后端一次插完并清多选', async () => {
    store.pageClip = { itemType: 'text', count: 2 }
    store.pageMulti = [2]
    expect(await pagePaste(0, 3)).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', expect.objectContaining({
      cmd: 'page.paste',
      args: { item: 0, page: 3 },
    }))
    expect(store.pageMulti).toEqual([])
    expect(store.toast?.text).toContain('已粘贴 2 页')
  })

  it('verse 两次普通单击选连续范围（6.3 anchorArmed 纯逻辑对照）', () => {
    // 与 BibleModal.pickVerse 同口径的状态机（防止以后改回「二次点击取消」）
    const state = { sel: new Set<number>(), anchor: null as number | null, armed: false }
    const pick = (v: number, mods: { shift?: boolean; ctrl?: boolean } = {}) => {
      const all = [1, 2, 3, 4, 5]
      if (mods.shift && state.anchor != null) {
        const a = Math.min(state.anchor, v), z = Math.max(state.anchor, v)
        state.sel = new Set(all.filter((x) => x >= a && x <= z)); state.armed = false; return
      }
      if (mods.ctrl) {
        if (state.sel.has(v)) state.sel.delete(v); else state.sel.add(v)
        state.anchor = v; state.armed = false; return
      }
      if (state.anchor != null && state.anchor !== v && state.armed) {
        const a = Math.min(state.anchor, v), z = Math.max(state.anchor, v)
        state.sel = new Set(all.filter((x) => x >= a && x <= z)); state.armed = false; return
      }
      state.sel = new Set([v]); state.anchor = v; state.armed = true
    }
    pick(3)
    expect([...state.sel]).toEqual([3])
    pick(1)
    expect([...state.sel].sort((a, b) => a - b)).toEqual([1, 2, 3])
    expect(state.armed).toBe(false)
    pick(5)
    expect([...state.sel]).toEqual([5]) // 范围选完后再普通点 = 重新单选上膛
    pick(2, { shift: true })
    expect([...state.sel].sort((a, b) => a - b)).toEqual([2, 3, 4, 5])
  })
})

describe('智能音量避让：控制台预览本地麦克风（videoDuckFactor + mic 推送）', () => {
  beforeEach(() => {
    store.plan = { name: 'P', items: [{ type: 'video', smartDuck: true }, { type: 'video' }] } as unknown as typeof store.plan
    store.ui = { ...store.ui, itemIndex: 0, itemType: 'video' }
    store.ui.display = { open: false, frozen: false }
    store.settings = { duckLevel: 30 }
    store.mic.available = null
    store.mic.speaking = false
  })
  afterEach(() => {
    store.ui.display = { open: false, frozen: false }
    store.mic.available = null
    store.mic.speaking = false
    store.settings = null
  })

  it('applyPush mic：写入 store.mic.available / speaking', () => {
    applyPush({ kind: 'mic', data: { available: true, speaking: true } })
    expect(store.mic).toEqual({ available: true, speaking: true })
    applyPush({ kind: 'mic', data: { available: false, speaking: false } })
    expect(store.mic).toEqual({ available: false, speaking: false })
  })

  it('未开 smartDuck / 没讲话 / 麦克风不可用 / 投影开着 → 系数 1（不避让）', () => {
    store.mic.available = true
    store.mic.speaking = true
    expect(videoDuckFactor()).toBeCloseTo(0.3)
    store.mic.speaking = false
    expect(videoDuckFactor()).toBe(1)
    store.mic.speaking = true
    store.mic.available = false
    expect(videoDuckFactor()).toBe(1)
    store.mic.available = true
    store.ui.display = { open: true, frozen: false }
    expect(videoDuckFactor()).toBe(1)
    store.ui.display = { open: false, frozen: false }
    store.ui.itemIndex = 1
    expect(videoDuckFactor()).toBe(1)
  })

  it('讲话中按 settings.duckLevel 降音量；缺失/越界按默认 10 / 上限 70 夹紧', () => {
    store.mic.available = true
    store.mic.speaking = true
    store.settings = { duckLevel: 55 }
    expect(videoDuckFactor()).toBeCloseTo(0.55)
    store.settings = { duckLevel: 90 }
    expect(videoDuckFactor()).toBeCloseTo(0.7)
    store.settings = {}
    expect(videoDuckFactor()).toBeCloseTo(0.1)
    store.settings = null
    expect(videoDuckFactor()).toBeCloseTo(0.1)
  })
})

// 2026-12-25（fix6 返工）：内置音乐「智能暂停 / 智能音量避让」—— 0 首歌时不再只亮蓝/灰没提示。
describe('内置音乐智能暂停 / 智能音量避让：点击提示 + 状态徽标', () => {
  it('bgmSmartToastText：照 6.3 11-media-ppt-links-p2.js 450-467 的开启/关闭文案', () => {
    expect(bgmSmartToastText('pause', 'none', 10)).toBe('智能暂停已开启：话筒讲话时歌曲直接停止播放')
    expect(bgmSmartToastText('duck', 'none', 10)).toBe('智能音量避让已开启：话筒讲话时歌曲音量降到 10%')
    expect(bgmSmartToastText('none', 'pause', 10)).toBe('智能暂停已关闭')
    expect(bgmSmartToastText('none', 'duck', 10)).toBe('智能音量避让已关闭')
    expect(bgmSmartToastText('none', 'none', 10)).toBe('')
  })

  it('bgmSmartToastText：避让百分比跟 duckLevel 走，缺失按 10、越界夹到 0..70', () => {
    expect(bgmSmartToastText('duck', 'none', 25)).toBe('智能音量避让已开启：话筒讲话时歌曲音量降到 25%')
    expect(bgmSmartToastText('duck', 'none', undefined)).toBe('智能音量避让已开启：话筒讲话时歌曲音量降到 10%')
    expect(bgmSmartToastText('duck', 'none', 90)).toBe('智能音量避让已开启：话筒讲话时歌曲音量降到 70%')
    expect(bgmSmartToastText('duck', 'none', -5)).toBe('智能音量避让已开启：话筒讲话时歌曲音量降到 0%')
  })

  it('bgmSmartBadge：未开启 → 未开启（无蓝态）', () => {
    expect(bgmSmartBadge(null)).toMatchObject({ text: '未开启', cls: '' })
    expect(bgmSmartBadge({ smart_mode: 'none', mic: 'off', playing: false })).toMatchObject({ text: '未开启', cls: '' })
  })

  it('bgmSmartBadge：已开启但 0 首歌 / 歌停了 → 明确写「待播放（开始播放音乐后自动监听）」+ title 说明', () => {
    for (const mode of ['pause', 'duck']) {
      const ui = bgmSmartBadge({ smart_mode: mode, mic: 'off', playing: false })
      expect(ui.text).toBe('待播放（开始播放音乐后自动监听）')
      expect(ui.cls).toBe('on')
      expect(ui.tip).toContain('开始播放')
      expect(ui.tip.length).toBeGreaterThan(8)
    }
    // 有歌在播、正在起麦 → 准备监听；不再显示「待播放」
    expect(bgmSmartBadge({ smart_mode: 'pause', mic: 'off', playing: true })).toMatchObject({ text: '准备监听', cls: 'on' })
    // 所有亮蓝/讲话态都必须带非空 title 提示
    expect(bgmSmartBadge({ smart_mode: 'duck', mic: 'listening', playing: true, speaking: false }).tip.length).toBeGreaterThan(0)
  })

  it('bgmSmartBadge：麦克风不可用 / 监听中 / 暂停中 / 讲话避让（duck_level 优先、其次 settings.duckLevel）', () => {
    expect(bgmSmartBadge({ smart_mode: 'pause', mic: 'unavailable', playing: true })).toMatchObject({ text: '麦克风不可用', cls: 'error' })
    expect(bgmSmartBadge({ smart_mode: 'pause', mic: 'listening', playing: true, holding: false })).toMatchObject({ text: '监听中', cls: 'on' })
    expect(bgmSmartBadge({ smart_mode: 'pause', mic: 'listening', playing: false, holding: true, speaking: true })).toMatchObject({ text: '话筒讲话 · 已暂停', cls: 'speaking' })
    expect(bgmSmartBadge({ smart_mode: 'pause', mic: 'listening', playing: false, holding: true, speaking: false })).toMatchObject({ text: '已暂停 · 点播放恢复', cls: 'speaking' })
    expect(bgmSmartBadge({ smart_mode: 'duck', mic: 'listening', playing: true, speaking: true, duck_level: 10 }, 30)).toMatchObject({ text: '讲话中 · 音量 10%', cls: 'speaking' })
    // media-svc 没上报 duck_level 时回退 settings.duckLevel
    expect(bgmSmartBadge({ smart_mode: 'duck', mic: 'listening', playing: true, speaking: true }, 30)).toMatchObject({ text: '讲话中 · 音量 30%', cls: 'speaking' })
    expect(bgmSmartBadge({ smart_mode: 'duck', mic: 'listening', playing: false, speaking: true })).toMatchObject({ text: '讲话中', cls: 'speaking' })
    expect(bgmSmartBadge({ smart_mode: 'duck', mic: 'listening', playing: true, speaking: false })).toMatchObject({ text: '监听中', cls: 'on' })
  })

  it('setBgmSmart：成功下发 media.cmd smart 后弹 toast（0 首歌也弹）；关闭时按 prevMode 区分文案', async () => {
    store.mock = false
    try {
      store.toast = null
      store.settings = { duckLevel: 10 }
      invokeSpy.mockClear()
      invokeSpy.mockResolvedValue({ ok: true, result: null } as never)
      await setBgmSmart('pause', 'none')
      expect(invokeSpy).toHaveBeenCalledWith('core_cmd', expect.objectContaining({ cmd: 'media.cmd', args: { target: 'bgm', action: 'smart', args: { mode: 'pause' } } }))
      expect(store.toast).toMatchObject({ text: '智能暂停已开启：话筒讲话时歌曲直接停止播放', level: 'info' })
      await setBgmSmart('duck', 'pause')
      expect(store.toast).toMatchObject({ text: '智能音量避让已开启：话筒讲话时歌曲音量降到 10%' })
      await setBgmSmart('none', 'duck')
      expect(store.toast).toMatchObject({ text: '智能音量避让已关闭' })
      await setBgmSmart('none', 'pause')
      expect(store.toast).toMatchObject({ text: '智能暂停已关闭' })
      // 下发失败不弹成功 toast
      store.toast = null
      invokeSpy.mockResolvedValue({ ok: false, error: 'x' } as never)
      await setBgmSmart('pause', 'none')
      const failedToast = store.toast as { text?: string } | null
      expect(failedToast?.text ?? '').not.toContain('智能暂停已开启')
    } finally {
      store.mock = true
      store.settings = null
    }
  })
})

describe('收件箱删除 / 清空（同步删除电脑上接收的文件）', () => {
  afterEach(() => {
    store.mock = true
    store.toast = null
    invokeSpy.mockReset()
  })

  it('inboxDelete 调 inbox.delete 并刷新收件箱，提示删除文件数量', async () => {
    store.mock = false
    store.toast = null
    invokeSpy.mockImplementation(async (_channel: string, args?: unknown) => {
      const a = (args || {}) as Record<string, unknown>
      if (a.cmd === 'inbox.delete') return { ok: true, result: { ok: true, id: 'ib-a', deleted: ['C:/data/inbox/files/a.mp3'] } }
      if (a.cmd === 'inbox.list') return { ok: true, result: { items: [], unread: 0 } }
      return { ok: true, result: null }
    })
    await inboxDelete('ib-a')
    const cmds = invokeSpy.mock.calls.map((c) => (c[1] as { cmd?: string })?.cmd)
    expect(cmds[0]).toBe('inbox.delete')
    expect(cmds).toContain('inbox.list')
    expect((invokeSpy.mock.calls[0][1] as { args?: unknown })?.args).toEqual({ id: 'ib-a' })
    expect((store.toast as { text?: string } | null)?.text ?? '').toContain('同时删除电脑上的接收文件（1 个）')
  })

  it('inboxClear 调 inbox.clear 并刷新收件箱，提示清空条数与删除文件数', async () => {
    store.mock = false
    store.toast = null
    invokeSpy.mockImplementation(async (_channel: string, args?: unknown) => {
      const a = (args || {}) as Record<string, unknown>
      if (a.cmd === 'inbox.clear') return { ok: true, result: { ok: true, removed: 2, deleted: ['a.mp3', 'b.mp4'] } }
      if (a.cmd === 'inbox.list') return { ok: true, result: { items: [], unread: 0 } }
      return { ok: true, result: null }
    })
    await inboxClear()
    const cmds = invokeSpy.mock.calls.map((c) => (c[1] as { cmd?: string })?.cmd)
    expect(cmds[0]).toBe('inbox.clear')
    expect(cmds).toContain('inbox.list')
    expect((store.toast as { text?: string } | null)?.text ?? '').toContain('已清空收件箱（2 条）')
    expect((store.toast as { text?: string } | null)?.text ?? '').toContain('删除电脑上的接收文件 2 个')
  })
})