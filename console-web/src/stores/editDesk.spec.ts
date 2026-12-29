// 2026-12-28：编辑台状态流转单测（stores/editDesk.ts）。
// 覆盖：进/退出编辑台、改字、改样式（patch）、加字块、加页/翻页前提交、防抖提交、撤销、dirty 与 page.blocksSet 参数。
// 说明：console 商店与 core 通道打桩（node 环境），只验证 editDesk 自身的状态机与发给 core 的命令。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => ({ ok: true, result: null })), isTauri: () => false, convertFileSrc: (p: string) => p }))
vi.mock('../ipc/core', () => ({ cmd: vi.fn(async () => null) }))
vi.mock('./console', () => ({
  store: { mock: false, plan: { items: [] }, ui: { itemIndex: 0, pageIndex: 0, pageCount: 0 }, toast: null },
  showToast: vi.fn(),
  gotoNav: vi.fn(async () => {}),
  pageAdd: vi.fn(async () => {}),
}))

const g = globalThis as Record<string, unknown>
if (!g.localStorage) {
  g.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} }
}
if (!g.window) {
  g.window = {
    setTimeout: (fn: (...a: unknown[]) => void, ms: number) => setTimeout(fn, ms) as unknown as number,
    clearTimeout: (id: number) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
    addEventListener: () => {},
    removeEventListener: () => {},
    innerWidth: 1480,
    innerHeight: 960,
    localStorage: g.localStorage,
  }
}

import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { gotoNav, pageAdd, showToast, store } from './console'
import {
  blocksFromStore,
  commitNow,
  discardEditDesk,
  ed,
  edAddPage,
  edAddTextBlock,
  edCommitEditText,
  edGotoPage,
  edPatchBlock,
  edPushHist,
  edReloadForPage,
  edSelect,
  edSetBlockText,
  edStartEdit,
  edStopEdit,
  edTouch,
  edUndo,
  enterEditDesk,
  enterQuickEdit,
  exitEditDesk,
  isEditableTextBlock,
  pageToBlocks,
  selBlock,
} from './editDesk'
import type { PlanItem } from '../ipc/types'

const cmdSpy = vi.mocked(cmd)
const pageAddSpy = vi.mocked(pageAdd)
const gotoNavSpy = vi.mocked(gotoNav)
const toastSpy = vi.mocked(showToast)

describe('pageToBlocks 歌曲正文位置继承模板', () => {
  const song = {
    name: '坚强的爱',
    type: 'poem',
    sections: [{ no: 1, label: '', lines: ['第一句', '第二句'] }],
    style: { posX: 1.35, posY: 0.5, color: '#ffffff' },
    titleStyle: { posX: 2.95, posY: 3.44, color: '#ffffff' },
  } as unknown as PlanItem

  it('歌词页使用 style 的 posX/posY，而不是写死的 8/30', () => {
    const [b] = pageToBlocks(song, 1)
    expect(b.text).toBe('第一句\n第二句')
    expect(b.x).toBe(1.35)
    expect(b.y).toBe(0.5)
    expect(b.w).toBeCloseTo(100 - 1.35 * 2, 5)
  })

  it('没有 style 位置时回退原默认值与手工块不变', () => {
    const bare = { name: '旧歌', type: 'poem', sections: [{ lines: ['词'] }], style: {} } as unknown as PlanItem
    const [b] = pageToBlocks(bare, 1)
    expect(b.x).toBe(8)
    expect(b.y).toBe(30)
    expect(b.w).toBe(84)
  })

  it('歌曲已有 pageTextBlocks 时优先读回保存的字块，不被样式重算覆盖手工位置', () => {
    const saved = {
      ...song,
      pageTextBlocks: [
        [{ type: 'text', text: '坚强的爱', x: 2.95, y: 3.44, w: 94.1 }],
        [{ type: 'text', text: '手工挪过的正文', x: 5.5, y: 18.25, w: 89 }],
      ],
    } as unknown as PlanItem
    const [b] = blocksFromStore(saved, 1)
    expect(b.text).toBe('手工挪过的正文')
    expect(b.x).toBe(5.5)
    expect(b.y).toBe(18.25)
  })
})

// ---------- 状态流转（2026-12-28 新增：编辑台 + 改字/改样式/加字块/加页/保存链路） ----------

function songItem(): Record<string, unknown> {
  return {
    name: '坚强的爱',
    type: 'poem',
    sections: [{ lines: ['第一句', '第二句'] }, { lines: ['副歌一', '副歌二'] }],
    style: { color: '#ffffff', posX: 5, posY: 20 },
  }
}

const TITLE_BLOCK = { x: 8, y: 38, w: 84, fs: 6.3, color: '#ffffff', align: 'center', lh: 1.24, bold: true, text: '坚强的爱' }

function setup(items: unknown[] = [songItem()], ui: { itemIndex?: number; pageIndex?: number; pageCount?: number } = {}) {
  const s = store as unknown as Record<string, unknown>
  s.mock = false
  s.plan = { name: '测试节目单', items }
  s.ui = {
    name: '测试',
    revision: 0,
    dirty: false,
    itemCount: items.length,
    itemIndex: 0,
    itemName: '',
    itemType: '',
    pageIndex: 0,
    pageCount: 2,
    currentSession: '',
    items: [],
    ...ui,
  }
  s.toast = null
  ed.on = false
  ed.quick = false
  ed.item = -1
  ed.page = -1
  ed.blocks = []
  ed.sel = -1
  ed.editing = -1
  ed.dirty = false
  ed.hist = []
  cmdSpy.mockReset()
  cmdSpy.mockResolvedValue(null)
  pageAddSpy.mockReset()
  pageAddSpy.mockResolvedValue(undefined)
  gotoNavSpy.mockReset()
  gotoNavSpy.mockResolvedValue(undefined)
  toastSpy.mockReset()
}

beforeEach(() => {
  setup()
})

afterEach(() => {
  vi.useRealTimers()
})

describe('stores/editDesk 编辑台状态流转（加页 / 改字 / 改样式 / 撤销 / 提交）', () => {
  it('enterEditDesk：没节目/倒计时不能进；诗歌进入后载入当前页字块并默认选第一块文字', () => {
    setup([])
    enterEditDesk()
    expect(ed.on).toBe(false)
    expect(toastSpy).toHaveBeenCalledWith('先在左边选一个节目', 'info')

    setup([{ type: 'countdown' }])
    enterEditDesk()
    expect(ed.on).toBe(false)
    expect(toastSpy).toHaveBeenCalledWith('倒计时页不能改字', 'info')

    setup([songItem()], { pageIndex: 1, pageCount: 2 })
    enterEditDesk()
    expect(ed.on).toBe(true)
    expect(ed.item).toBe(0)
    expect(ed.page).toBe(1)
    expect(ed.blocks).toEqual([{ x: 5, y: 20, w: 90, fs: 4.2, color: '#ffffff', align: 'center', lh: 1.5, bold: false, text: '第一句\n第二句' }])
    expect(ed.sel).toBe(0)
    expect(ed.dirty).toBe(false)
    expect(ed.hist).toEqual([])
  })

  it('edSelect 越界忽略；edStartEdit 图片/形状块不能改字，文字块可进改字态', () => {
    setup()
    enterEditDesk()
    ed.blocks = [{ text: 'a' }, { type: 'img' }, { type: 'shape' }]
    ed.sel = 0

    edSelect(9)
    expect(ed.sel).toBe(0)
    edSelect(-1)
    expect(ed.sel).toBe(0)
    edSelect(2)
    expect(ed.sel).toBe(2)

    edStartEdit(1)
    expect(ed.editing).toBe(-1)
    expect(ed.sel).toBe(2)
    edStartEdit(2)
    expect(ed.editing).toBe(-1)
    edStartEdit(0)
    expect(ed.sel).toBe(0)
    expect(ed.editing).toBe(0)
    edStopEdit()
    expect(ed.editing).toBe(-1)
  })

  it('edCommitEditText：写回文本、退出改字态、标脏；commitNow 发 page.blocksSet 并清脏', async () => {
    setup()
    enterEditDesk()
    edStartEdit(0)
    edCommitEditText(0, '改过的标题')
    expect(ed.blocks[0].text).toBe('改过的标题')
    expect(ed.editing).toBe(-1)
    expect(ed.dirty).toBe(true)
    expect(cmdSpy).not.toHaveBeenCalled()

    await expect(commitNow()).resolves.toBe(true)
    expect(cmdSpy).toHaveBeenCalledTimes(1)
    expect(cmdSpy).toHaveBeenCalledWith(CMD.pageBlocksSet, { item: 0, page: 0, blocks: ed.blocks })
    expect(ed.dirty).toBe(false)
  })

  it('commitNow：没标脏 / 没进编辑台 / mock 模式都不发命令；失败保留脏并弹错', async () => {
    setup()
    await expect(commitNow()).resolves.toBe(false)
    expect(cmdSpy).not.toHaveBeenCalled()

    enterEditDesk()
    await expect(commitNow()).resolves.toBe(false)
    expect(cmdSpy).not.toHaveBeenCalled()

    edPatchBlock(0, { text: '改了' })
    expect(ed.dirty).toBe(true)

    ;(store as unknown as Record<string, unknown>).mock = true
    await expect(commitNow()).resolves.toBe(false)
    expect(cmdSpy).not.toHaveBeenCalled()
    ;(store as unknown as Record<string, unknown>).mock = false

    cmdSpy.mockRejectedValueOnce(new Error('磁盘满'))
    await expect(commitNow()).resolves.toBe(false)
    expect(ed.dirty).toBe(true)
    expect(toastSpy).toHaveBeenCalledWith('保存字块失败：磁盘满', 'error')
  })

  it('commitNow 发的是快照：提交在途时再改 ed.blocks 不会污染已发出的参数', async () => {
    setup()
    enterEditDesk()
    edPatchBlock(0, { text: '第一版' })
    const p = commitNow()
    ed.blocks[0].text = '第二版'
    await p
    const arg = cmdSpy.mock.calls[0][1] as { blocks: { text?: string }[] }
    expect(arg.blocks[0].text).toBe('第一版')
  })

  it('edAddTextBlock：记撤销快照、追加「新文字」块（颜色跟 style.color）、选中并进入改字态', async () => {
    setup()
    enterEditDesk()
    const before = JSON.stringify(ed.blocks)
    edAddTextBlock()
    expect(ed.hist).toEqual([before])
    expect(ed.blocks).toHaveLength(2)
    expect(ed.blocks[1]).toEqual({ x: 10, y: 40, w: 80, fs: 4.2, color: '#ffffff', align: 'center', lh: 1.5, bold: false, text: '新文字' })
    expect(ed.sel).toBe(1)
    expect(ed.editing).toBe(1)
    expect(ed.dirty).toBe(true)
    await commitNow()
    expect(cmdSpy).toHaveBeenCalledTimes(1)
    expect((cmdSpy.mock.calls[0][1] as { blocks: unknown[] }).blocks).toHaveLength(2)
  })

  it('edUndo：优先本地撤销栈回滚字块并提交；无历史时走 core undo 并重载当前页', async () => {
    setup()
    enterEditDesk()
    edPushHist()
    ed.blocks[0].text = '改过'
    edTouch()
    ed.sel = 3
    ed.editing = 2

    await edUndo()
    expect(ed.blocks).toEqual([TITLE_BLOCK])
    expect(ed.sel).toBe(0)
    expect(ed.editing).toBe(-1)
    expect(cmdSpy).toHaveBeenCalledWith(CMD.pageBlocksSet, { item: 0, page: 0, blocks: ed.blocks })
    expect(ed.dirty).toBe(false)

    // 没有本地历史 → 发 core undo，等 core 推回后重载当前页
    cmdSpy.mockClear()
    ed.blocks = [{ text: '临时内容' }]
    ed.dirty = false
    ed.hist = []
    await edUndo()
    expect(cmdSpy).toHaveBeenNthCalledWith(1, CMD.undo)
    expect(ed.blocks).toEqual([TITLE_BLOCK])
    expect(ed.page).toBe(0)
  })

  it('edAddPage：先提交未保存改动再 pageAdd；不在编辑台时不动', async () => {
    setup()
    enterEditDesk()
    edPatchBlock(0, { text: '改标题' })
    await edAddPage()
    expect(cmdSpy).toHaveBeenCalledWith(CMD.pageBlocksSet, expect.objectContaining({ item: 0, page: 0 }))
    expect(pageAddSpy).toHaveBeenCalledTimes(1)
    expect(cmdSpy.mock.invocationCallOrder[0]).toBeLessThan(pageAddSpy.mock.invocationCallOrder[0])

    ed.on = false
    cmdSpy.mockClear()
    pageAddSpy.mockClear()
    await edAddPage()
    expect(cmdSpy).not.toHaveBeenCalled()
    expect(pageAddSpy).not.toHaveBeenCalled()
  })

  it('edGotoPage：翻页前先提交当前页，再 gotoNav(编辑项, 目标页)；同页不动', async () => {
    setup()
    enterEditDesk()
    await edGotoPage(0)
    expect(gotoNavSpy).not.toHaveBeenCalled()

    edPatchBlock(0, { text: '改标题' })
    await edGotoPage(1)
    expect(cmdSpy).toHaveBeenCalledTimes(1)
    expect(gotoNavSpy).toHaveBeenCalledWith(0, 1)

    ed.on = false
    await edGotoPage(2)
    expect(gotoNavSpy).toHaveBeenCalledTimes(1)
  })

  it('edReloadForPage：页变了先提交旧页再按新页重建；页没变不动', async () => {
    setup()
    enterEditDesk()
    await edReloadForPage()
    expect(cmdSpy).not.toHaveBeenCalled()
    expect(ed.blocks).toEqual([TITLE_BLOCK])

    edPatchBlock(0, { text: '改标题' })
    ;(store as unknown as { ui: { pageIndex: number } }).ui.pageIndex = 1
    await edReloadForPage()
    expect(cmdSpy).toHaveBeenCalledWith(CMD.pageBlocksSet, expect.objectContaining({ page: 0 }))
    expect(ed.page).toBe(1)
    expect(ed.blocks[0].text).toBe('第一句\n第二句')
    expect(ed.dirty).toBe(false)
  })

  it('exitEditDesk：有未提交改动立刻落盘 page.blocksSet，再清状态', () => {
    setup()
    enterEditDesk()
    edPatchBlock(0, { text: '没提交的改动' })
    expect(ed.dirty).toBe(true)

    exitEditDesk()
    expect(cmdSpy).toHaveBeenCalledTimes(1)
    expect(cmdSpy).toHaveBeenCalledWith(CMD.pageBlocksSet, expect.objectContaining({ item: 0, page: 0 }))
    const arg = cmdSpy.mock.calls[0][1] as { blocks: { text?: string }[] }
    expect(arg.blocks[0].text).toBe('没提交的改动')
    expect(ed.on).toBe(false)
    expect(ed.editing).toBe(-1)
    expect(ed.sel).toBe(-1)
    expect(ed.dirty).toBe(false)
    expect(ed.hist).toEqual([])
    expect(toastSpy).toHaveBeenCalledWith('已退出编辑工作台', 'info')

    cmdSpy.mockClear()
    exitEditDesk()
    expect(cmdSpy).not.toHaveBeenCalled()
  })

  it('discardEditDesk：不落盘 page.blocksSet（丢弃未提交改动），直接清状态退出', () => {
    setup()
    enterEditDesk()
    edPatchBlock(0, { text: '不保存的改动' })
    expect(ed.dirty).toBe(true)

    discardEditDesk()
    expect(cmdSpy).not.toHaveBeenCalled()
    expect(ed.on).toBe(false)
    expect(ed.editing).toBe(-1)
    expect(ed.sel).toBe(-1)
    expect(ed.dirty).toBe(false)
    expect(ed.hist).toEqual([])
    expect(toastSpy).toHaveBeenCalledWith('已放弃未保存改动并退出', 'info')
  })

  it('edTouch：140ms 防抖后再提交，期间多次改动只发一次 page.blocksSet', async () => {
    setup()
    enterEditDesk()
    vi.useFakeTimers()
    edPatchBlock(0, { text: '一' })
    edSetBlockText(0, '二')
    edTouch()
    expect(cmdSpy).not.toHaveBeenCalled()

    await vi.advanceTimersByTimeAsync(139)
    expect(cmdSpy).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1)
    expect(cmdSpy).toHaveBeenCalledTimes(1)
    const arg = cmdSpy.mock.calls[0][1] as { blocks: { text?: string }[] }
    expect(arg.blocks[0].text).toBe('二')
    expect(ed.dirty).toBe(false)
  })

  it('edPatchBlock 合并样式字段不改其他字段；edPushHist 最多留 40 条快照', () => {
    setup()
    enterEditDesk()
    edPatchBlock(0, { color: '#ff0000', bold: true, align: 'left' })
    expect(ed.blocks[0]).toMatchObject({ ...TITLE_BLOCK, color: '#ff0000', bold: true, align: 'left' })
    expect(ed.dirty).toBe(true)

    for (let i = 0; i < 45; i++) edPushHist()
    expect(ed.hist).toHaveLength(40)
  })

  it('selBlock：返回当前选中块，越界/未选返回 null', () => {
    setup()
    enterEditDesk()
    expect(selBlock()?.text).toBe('坚强的爱')
    ed.sel = 5
    expect(selBlock()).toBe(null)
    ed.sel = -1
    expect(selBlock()).toBe(null)
  })

  it('enterQuickEdit：右栏小编辑走同一份字块副本但不放大右栏；退出落盘并提示小编辑', () => {
    setup([songItem()], { pageIndex: 1, pageCount: 2 })
    enterQuickEdit(0)
    expect(ed.on).toBe(true)
    expect(ed.quick).toBe(true)
    expect(ed.item).toBe(0)
    expect(ed.page).toBe(1)
    expect(ed.sel).toBe(0)
    expect(ed.blocks[0].text).toBe('第一句\n第二句')
    edPatchBlock(0, { bold: true })
    expect(ed.dirty).toBe(true)

    exitEditDesk()
    expect(cmdSpy).toHaveBeenCalledWith(CMD.pageBlocksSet, expect.objectContaining({ item: 0, page: 1 }))
    const arg = cmdSpy.mock.calls[0][1] as { blocks: { bold?: boolean }[] }
    expect(arg.blocks[0].bold).toBe(true)
    expect(ed.on).toBe(false)
    expect(ed.quick).toBe(false)
    expect(toastSpy).toHaveBeenCalledWith('已退出小编辑', 'info')
  })

  it('enterQuickEdit 默认选第一块文字；小编辑原地进大编辑保留未提交字块与 dirty', () => {
    setup([songItem()], { pageIndex: 1, pageCount: 2 })
    enterQuickEdit()
    expect(ed.sel).toBe(0)
    expect(ed.blocks[0].text).toBe('第一句\n第二句')
    edPatchBlock(0, { text: '小编辑刚改的字' })
    enterEditDesk()
    expect(ed.on).toBe(true)
    expect(ed.quick).toBe(false)
    expect(ed.blocks[0].text).toBe('小编辑刚改的字')
    expect(ed.dirty).toBe(true)
  })
})

describe('当前文字输入框只对可改字块开放', () => {
  it('文字块（含未写 type 的默认文字块）可改字；图片/形状/时钟/计时块不可改字', () => {
    expect(isEditableTextBlock({ text: '正文' })).toBe(true)
    expect(isEditableTextBlock({ type: 'text', text: '正文' })).toBe(true)
    expect(isEditableTextBlock({ type: 'img', src: 'a.png' })).toBe(false)
    expect(isEditableTextBlock({ type: 'shape', shape: 'rect' })).toBe(false)
    expect(isEditableTextBlock({ type: 'clock', text: '12:00' })).toBe(false)
    expect(isEditableTextBlock({ type: 'timer', text: '00:10' })).toBe(false)
    expect(isEditableTextBlock(null)).toBe(false)
    expect(isEditableTextBlock(undefined)).toBe(false)
  })

  it('整页只有图片块时没有可改字目标，onTaInput 不再产生假输入（edSetBlockText 不写块）', () => {
    setup([{ name: '封面', type: 'text', pageTextBlocks: [[{ type: 'img', src: 'cover.png', x: 0, y: 0, w: 100, h: 100 }]] }], { pageIndex: 0, pageCount: 1 })
    enterEditDesk()
    const b = ed.blocks[ed.sel]
    expect(isEditableTextBlock(b)).toBe(false)
    const before = JSON.stringify(ed.blocks)
    // 与 EditDesk.onTaInput 同口径：不可改字块时不调用 edSetBlockText
    if (ed.sel >= 0 && isEditableTextBlock(b)) edSetBlockText(ed.sel, '假输入不会保存')
    expect(JSON.stringify(ed.blocks)).toBe(before)
    expect(ed.dirty).toBe(false)
  })
})