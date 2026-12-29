// W6a 编辑工作台（6.3 `#editDesk` + 自由字块编辑）：状态与命令。
// 块数据 = `item.pageTextBlocks[page]`（逐页块模型，6.3 pageEditSource / 7.0 rich.rs 同口径）；
// 编辑时前端持有一份「当前页副本」`ed.blocks`，改动 → 防抖 `page.blocksSet {item, page, blocks}`（core 同步 lines）。
import { reactive } from 'vue'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { gotoNav, pageAdd, showToast, store } from './console'
import { prefsGet, prefsSet } from '../lib/shell'
import { num } from '../lib/editBlockStyle'
import type { PlanItem } from '../ipc/types'

export { num }

export interface EdBlock {
  [k: string]: unknown
  x?: number
  y?: number
  w?: number
  h?: number
  fs?: number
  color?: string
  bg?: string
  align?: string
  lh?: number
  bold?: boolean
  italic?: boolean
  underline?: boolean
  strike?: boolean
  font?: string
  text?: string
  type?: string
  role?: string
  rotate?: number
  src?: string
  shape?: string
  opacity?: number
  z?: number
}

export const ed = reactive({
  on: false,
  /** true = 右栏「小编辑」浮窗（只显示精简工具条 + 画布字块），false = 大编辑工作台 */
  quick: false,
  /** 编辑的是哪一项（进工作台时的 store.ui.itemIndex） */
  item: -1,
  /** ed.blocks 属于哪一页（6.3 `__pageEditSIdx`） */
  page: -1,
  /** 当前页字块副本 */
  blocks: [] as EdBlock[],
  /** 选中的块下标（-1 = 没选） */
  sel: -1,
  /** 正在双击改字的块下标（-1 = 没在改字） */
  editing: -1,
  /** 当前页副本有没有未提交的改动（没改动就退出/翻页时不发 page.blocksSet，免得白白弄脏场次） */
  dirty: false,
  /** 撤销栈（6.3 fHist 的轻量版：只在本地记 blocks 快照；core undo 也走一条） */
  hist: [] as string[],
})

export function cloneBlocks<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T
}

/** 当前字块能否在「当前文字」框 / 文字工具条里改字：图片、形状、时钟、计时块没有可写文字。
 *  以前 EditDesk 的 textarea 在选中这类块（或整页只有图片块、没选中可写块）时仍可输入，
 *  但 onTaInput 不写回 ed.blocks，Vue 重渲染又把 DOM 冲掉——属于误导性的假输入；UI 用本函数禁用输入框。 */
export function isEditableTextBlock(b: EdBlock | null | undefined): boolean {
  if (!b) return false
  const t = String(b.type ?? 'text')
  return t !== 'img' && t !== 'shape' && t !== 'clock' && t !== 'timer'
}

function curItem(): PlanItem | undefined {
  return store.plan.items[ed.on ? ed.item : store.ui.itemIndex]
}

export function styleOf(p: PlanItem | undefined): { color?: string; font?: string; lineHeight?: number; scale?: number; dim?: number; shadow?: number; posX?: number; posY?: number } {
  return (p?.style as { color?: string; font?: string; lineHeight?: number; scale?: number; dim?: number; shadow?: number; posX?: number; posY?: number } | undefined) ?? {}
}
export function titleStyleOf(p: PlanItem | undefined): { color?: string; font?: string; lineHeight?: number; scale?: number; shadow?: number } {
  return (p?.titleStyle as { color?: string; font?: string; lineHeight?: number; scale?: number; shadow?: number } | undefined) ?? {}
}

/** 6.3 pageEditSource：旧版逐页导入的文本页（type=text 且 pageTextBlocks 非空）。 */
export function pageEditSource(p: PlanItem | undefined): boolean {
  return !!p && p.type === 'text' && Array.isArray(p.pageTextBlocks) && (p.pageTextBlocks as unknown[]).length > 0
}

export function pageTextBlocksOf(p: PlanItem | undefined): EdBlock[][] | null {
  const pb = p?.pageTextBlocks
  return Array.isArray(pb) ? (pb as EdBlock[][]) : null
}

// 6.3 fExpandWindow/fRestoreWindow：编辑时把右栏预览放大，退出后恢复原停靠状态。
let floatRestore: Record<string, unknown> | null = null

async function expandFloatForEdit(): Promise<void> {
  let saved: Record<string, unknown> = {}
  try {
    saved = JSON.parse(localStorage.getItem('floatRect') || '{}') as Record<string, unknown>
  } catch { saved = {} }
  try {
    const pre = await prefsGet()
    if (pre?.floatRect && typeof pre.floatRect === 'object') {
      saved = { ...saved, ...(pre.floatRect as Record<string, unknown>) }
    }
  } catch { /* 读不到就用 localStorage */ }
  const W = window.innerWidth
  const H = window.innerHeight
  const maxDock = Math.max(260, W - 960)
  const docked = saved.docked === undefined ? true : !!saved.docked
  const width = Number(saved.width)
  floatRestore = docked && Number.isFinite(width) && width <= maxDock + 4
    ? { ...saved }
    : { left: W - maxDock, top: 0, width: maxDock, height: H, docked: true }
  const left = Math.max(240, Math.round(W * 0.16))
  const rect = {
    left,
    top: 8,
    width: Math.max(640, W - left - 8),
    height: H - 16,
    docked: false,
  }
  try { localStorage.setItem('fEditOpen', '1') } catch {}
  try { localStorage.setItem('floatRect', JSON.stringify(rect)) } catch {}
  void prefsSet({ floatRect: rect })
}

async function restoreFloatAfterEdit(): Promise<void> {
  if (!floatRestore) return
  const rect = floatRestore
  floatRestore = null
  try { localStorage.removeItem('fEditOpen') } catch {}
  try { localStorage.setItem('floatRect', JSON.stringify(rect)) } catch {}
  void prefsSet({ floatRect: rect })
}

/** 6.3 pageToBlocks：把当前页抄成起手字块（歌名页 / 歌词页 / 经文页 / 文本页）。 */
export function pageToBlocks(p: PlanItem, page: number): EdBlock[] {
  const col = String(styleOf(p).color || '#ffffff')
  const type = String(p.type ?? 'text')
  const out: EdBlock[] = []
  if (type === 'poem') {
    if (page === 0) {
      out.push({ x: 8, y: 38, w: 84, fs: 6.3, color: col, align: 'center', lh: 1.24, bold: true, text: String(p.name ?? '') })
    } else {
      const sec = (p.sections ?? [])[page - 1] as { lines?: string[] } | undefined
      // 歌曲正文的起排位置跟节目 style 走（新歌已从默认模板继承 posX/posY，6.3 同口径）：
      // 模板设的 x/y/w 没同步到这里时，编辑器里看正文还停在旧的 8/30/84，像模板没套上。
      const st = styleOf(p)
      const posX = st.posX == null ? 8 : Math.min(49, Math.max(0, num(st.posX, 8)))
      const posY = st.posY == null ? 30 : num(st.posY, 30)
      out.push({ x: posX, y: posY, w: 100 - posX * 2, fs: 4.2, color: col, align: 'center', lh: 1.5, bold: false, text: (sec?.lines ?? []).join('\n') })
    }
  } else if (type === 'bible') {
    // v1.1 经文按每页 4 节铺行（verses[page*4 .. +4]，节号前缀）。
    // 投影上经文页没有单独的标题行（page_content 只给正文行），编辑页也不再生造「创世记 1」标题块，
    // 正文从页顶起排，把整页空间用满。
    const vs = (p.verses ?? []) as { v?: number | string; t?: string }[]
    const body = vs
      .slice(page * 4, page * 4 + 4)
      .map((v) => {
        const t = String(v.t ?? '').trim()
        if (!t) return ''
        const no = v.v == null || v.v === '' ? '' : String(v.v)
        return no ? `${no} ${t}` : t
      })
      .filter(Boolean)
      .join('\n')
    if (body) out.push({ x: 1.43, y: 1.28, w: 97.14, h: 97.44, fs: 4.8, color: col, align: 'left', lh: 1.2, bold: true, role: 'body', text: body })
  } else {
    const pb = pageTextBlocksOf(p)?.[page]
    if (Array.isArray(pb) && pb.length) pb.forEach((b) => out.push(cloneBlocks(b)))
    else {
      const lines = (p.lines ?? []) as string[]
      const text = String(lines[page] ?? lines[0] ?? '')
      out.push({ x: 8, y: 34, w: 84, fs: 4.2, color: col, align: 'center', lh: 1.5, bold: false, text })
    }
  }
  // 图和形状块没有文字，但必须留在编辑层里（6.3 同）
  return out.filter((b) => String(b.text ?? '').trim() || ['img', 'shape', 'clock', 'timer'].includes(String(b.type ?? '')))
}

/** 默认选中第一块文字（不要落在图片/形状上，6.3 decorateFree）。 */
function defaultSel(): number {
  const ti = ed.blocks.findIndex((b) => b && b.type !== 'img' && b.type !== 'shape')
  return ti >= 0 ? ti : ed.blocks.length ? 0 : -1
}

/** 从 store 的当前页重建块副本（不改 ed.item/ed.page/选中）。 */
export function blocksFromStore(p: PlanItem, page: number): EdBlock[] {
  if (pageEditSource(p)) {
    const pb = pageTextBlocksOf(p)?.[page]
    return Array.isArray(pb) ? cloneBlocks(pb) : []
  }
  // 歌曲页新增时 core 会按模板生成 pageTextBlocks，手工调整也写回这里；
  // 必须优先读真实上屏字块，否则重新打开编辑台会用样式重算并覆盖手工位置。
  const saved = pageTextBlocksOf(p)?.[page]
  if (Array.isArray(saved) && saved.length) return cloneBlocks(saved)
  if (p.layout === 'free' && Array.isArray(p.blocks) && (p.blocks as unknown[]).length) {
    return cloneBlocks(p.blocks as EdBlock[])
  }
  return pageToBlocks(p, page)
}

/** 按当前页重建编辑副本（6.3 loadPageEditCopy）。 */
export function loadPageBlocks(): void {
  const page = store.ui.pageIndex
  const itemIdx = store.ui.itemIndex
  const p = store.plan.items[itemIdx]
  ed.item = itemIdx
  ed.page = page
  ed.editing = -1
  ed.dirty = false
  if (!p) {
    ed.blocks = []
    ed.sel = -1
    return
  }
  ed.blocks = blocksFromStore(p, page)
  ed.sel = defaultSel()
}

/** 外部（套模板 / 套全部 / 撤销）改了 core 里的当前页字块：本地没有未提交改动时把副本同步过来。
 *  以前只在翻页/切节目时重载，套完模板画面还是旧字块，看着像「套了没反应」。 */
export function edSyncFromCore(): void {
  if (!ed.on || ed.dirty) return
  const p = store.plan.items[ed.item]
  if (!p) return
  const bs = blocksFromStore(p, ed.page)
  if (JSON.stringify(bs) === JSON.stringify(ed.blocks)) return
  ed.blocks = bs
  if (ed.sel >= bs.length) ed.sel = defaultSel()
}

// ---------- 提交（防抖 page.blocksSet） ----------

let commitTimer: number | undefined
let committing: Promise<boolean> | null = null

function scheduleCommit(): void {
  ed.dirty = true
  window.clearTimeout(commitTimer)
  commitTimer = window.setTimeout(() => {
    void commitNow()
  }, 140)
}

/** 立即提交当前页字块到 core（page.blocksSet）：core 写 pageTextBlocks[page] 并同步 lines。没改动不发。 */
export async function commitNow(): Promise<boolean> {
  window.clearTimeout(commitTimer)
  commitTimer = undefined
  if (committing) {
    await committing
    committing = null
  }
  if (!ed.on || store.mock || !ed.dirty) return false
  const item = ed.item
  const page = ed.page
  const blocks = cloneBlocks(ed.blocks)
  const run = async (): Promise<boolean> => {
    try {
      await cmd(CMD.pageBlocksSet, { item, page, blocks })
      return true
    } catch (e) {
      showToast('保存字块失败：' + String((e as Error)?.message ?? e), 'error')
      return false
    }
  }
  committing = run()
  const ok = await committing
  committing = null
  if (ok && ed.item === item && ed.page === page) ed.dirty = false
  return ok
}

// ---------- 进入 / 退出 ----------

export function enterEditDesk(): void {
  const p = store.plan.items[store.ui.itemIndex]
  if (!p) {
    showToast('先在左边选一个节目', 'info')
    return
  }
  if (String(p.type ?? '') === 'countdown') {
    showToast('倒计时页不能改字', 'info')
    return
  }
  if (ed.on && ed.quick && ed.item === store.ui.itemIndex && ed.page === store.ui.pageIndex) {
    // 小编辑原地切大编辑：先把小窗 DOM 里的选区逐字样式同步进副本（只改 DOM 没触发 input 的情况），
    // 再沿用当前字块副本与 dirty，避免丢刚改的字或选区加粗
    if (ed.editing >= 0 && typeof document !== 'undefined') {
      const qel = document.querySelector('#qeLayer .qe-fb.editing') as HTMLElement | null
      if (qel) qel.dispatchEvent(new Event('input', { bubbles: true }))
    }
    ed.quick = false
    ed.editing = -1
    void expandFloatForEdit()
    showToast('编辑工作台：左侧点页面，上方改内容 / 样式', 'info')
    return
  }
  ed.on = true
  ed.quick = false
  ed.item = store.ui.itemIndex
  ed.hist = []
  loadPageBlocks()
  void expandFloatForEdit()
  showToast('编辑工作台：左侧点页面，上方改内容 / 样式', 'info')
}

/** 6.3 右栏小编辑（点画布文字弹出）：同一套字块副本，但不进大编辑工作台、不放大右栏。 */
export function enterQuickEdit(blockIndex = -1): void {
  const p = store.plan.items[store.ui.itemIndex]
  if (!p) {
    showToast('先在左边选一个节目', 'info')
    return
  }
  if (String(p.type ?? '') === 'countdown') {
    showToast('倒计时页不能改字', 'info')
    return
  }
  if (ed.on && ed.quick && ed.item === store.ui.itemIndex && ed.page === store.ui.pageIndex) {
    if (blockIndex >= 0 && blockIndex < ed.blocks.length) ed.sel = blockIndex
    return
  }
  ed.on = true
  ed.quick = true
  ed.item = store.ui.itemIndex
  ed.hist = []
  ed.dirty = false
  loadPageBlocks()
  if (blockIndex >= 0 && blockIndex < ed.blocks.length) ed.sel = blockIndex
  else {
    const first = ed.blocks.findIndex((b) => b && b.type !== 'img' && b.type !== 'shape')
    ed.sel = first >= 0 ? first : ed.blocks.length ? 0 : -1
  }
  ed.editing = -1
  showToast('小编辑：点文字直接改，上方工具条改样式', 'info')
}

export function exitEditDesk(): void {
  if (!ed.on) return
  // 小窗改字里刚做了「选区 B/I」等只改 DOM 的操作时，先触发一次 input 让 QuickEditCanvas 提取 runs，
  // 否则直接退出（点外面 / Esc / 点空白）会把这次选区样式丢掉。
  if (ed.quick && ed.editing >= 0 && typeof document !== 'undefined') {
    const qel = document.querySelector('#qeLayer .qe-fb.editing') as HTMLElement | null
    if (qel) qel.dispatchEvent(new Event('input', { bubbles: true }))
  }
  const wasQuick = ed.quick
  const item = ed.item
  const page = ed.page
  const blocks = cloneBlocks(ed.blocks)
  const dirty = ed.dirty
  // 退出前把没提交的改动落下去（不阻塞 UI 收尾）
  window.clearTimeout(commitTimer)
  commitTimer = undefined
  if (dirty && !store.mock) {
    void cmd(CMD.pageBlocksSet, { item, page, blocks }).catch(() => {})
  }
  ed.on = false
  ed.quick = false
  ed.editing = -1
  ed.sel = -1
  ed.dirty = false
  ed.hist = []
  void restoreFloatAfterEdit()
  showToast(wasQuick ? '已退出小编辑' : '已退出编辑工作台', 'info')
}

/** 2026-12-28：大编辑台「不保存退出」——不写回当前页字块（丢弃尚未提交的输入），
 *  调用方随后重载场次文件，把本次编辑已提交但未保存的改动一并还原。 */
export function discardEditDesk(): void {
  if (!ed.on) return
  const wasQuick = ed.quick
  window.clearTimeout(commitTimer)
  commitTimer = undefined
  ed.on = false
  ed.quick = false
  ed.editing = -1
  ed.sel = -1
  ed.dirty = false
  ed.hist = []
  void restoreFloatAfterEdit()
  showToast(wasQuick ? '已退出小编辑' : '已放弃未保存改动并退出', 'info')
}

/** 编辑台内翻页 / 切节目后（core state 推来新 pageIndex/itemIndex）重建副本。 */
export async function edReloadForPage(): Promise<void> {
  if (!ed.on) return
  const pageChanged = store.ui.pageIndex !== ed.page
  const itemChanged = store.ui.itemIndex !== ed.item
  if (!pageChanged && !itemChanged) return
  // 先把上一页的改动落回它自己那页（commitNow 用 ed.item/ed.page/ed.blocks，此刻还没换）
  if (ed.page >= 0) await commitNow()
  loadPageBlocks()
}

// ---------- 块操作 ----------

export function edSelect(i: number): void {
  if (i < 0 || i >= ed.blocks.length) return
  ed.sel = i
}

export function edStartEdit(i: number): void {
  const b = ed.blocks[i]
  if (!b) return
  const t = String(b.type ?? 'text')
  if (t === 'img' || t === 'shape') return
  ed.sel = i
  ed.editing = i
}

export function edStopEdit(): void {
  ed.editing = -1
}

/** 双击改字提交（contenteditable 里 innerText → block.text），并提交。 */
export function edCommitEditText(i: number, text: string): void {
  const b = ed.blocks[i]
  if (b) b.text = text
  ed.editing = -1
  scheduleCommit()
}

export function edSetBlockText(i: number, text: string): void {
  const b = ed.blocks[i]
  if (!b) return
  b.text = text
  scheduleCommit()
}

export function edPatchBlock(i: number, patch: Partial<EdBlock>): void {
  const b = ed.blocks[i]
  if (!b) return
  Object.assign(b, patch)
  scheduleCommit()
}

/** 拖拽/缩放这类「直接改块字段（x/y/w/h）」之后调用：标脏 + 防抖提交。 */
export function edTouch(): void {
  scheduleCommit()
}

/** 拖拽前记一笔撤销历史（6.3 fPushHist）。 */
export function edPushHist(): void {
  ed.hist.push(JSON.stringify(ed.blocks))
  if (ed.hist.length > 40) ed.hist.shift()
}

export function edAddTextBlock(): void {
  edPushHist()
  const color = String(styleOf(curItem()).color || '#ffffff')
  ed.blocks.push({ x: 10, y: 40, w: 80, fs: 4.2, color, align: 'center', lh: 1.5, bold: false, text: '新文字' })
  ed.sel = ed.blocks.length - 1
  ed.editing = ed.sel
  scheduleCommit()
}

/** 撤销：优先本地历史；没有历史就走 core undo（page.blocksSet 进撤销栈）再重载。 */
export async function edUndo(): Promise<void> {
  if (!ed.on || store.mock) return
  const prev = ed.hist.pop()
  if (prev) {
    try {
      ed.blocks = JSON.parse(prev) as EdBlock[]
      ed.sel = defaultSel()
      ed.editing = -1
      ed.dirty = true
      await commitNow()
      return
    } catch {
      /* 落到 core undo */
    }
  }
  await commitNow()
  try {
    await cmd(CMD.undo)
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
    return
  }
  await new Promise((r) => setTimeout(r, 260))
  loadPageBlocks()
}

export async function edGotoPage(page: number): Promise<void> {
  if (!ed.on) return
  if (page === store.ui.pageIndex && page === ed.page) return
  await commitNow()
  await gotoNav(ed.item, page)
}

export async function edAddPage(): Promise<void> {
  if (!ed.on) return
  await commitNow()
  await pageAdd() // core 会把光标带到新页（state.pageIndex 变 → 触发 edReloadForPage）
}

/** 当前选中块（没选返回 null）。 */
export function selBlock(): EdBlock | null {
  return ed.sel >= 0 && ed.sel < ed.blocks.length ? ed.blocks[ed.sel] : null
}

/** 字体下拉：系统常见 + 内置（与 6.3 fillFontSelect 近似）。 */
export const FONT_OPTIONS: { v: string; t: string }[] = [
  { v: 'Microsoft YaHei', t: '微软雅黑' },
  { v: 'SimHei', t: '黑体' },
  { v: 'SimSun', t: '宋体' },
  { v: 'KaiTi', t: '楷体' },
  { v: 'SourceHanSansCN', t: '思源黑体' },
  { v: 'SourceHanSerifCN', t: '思源宋体' },
]