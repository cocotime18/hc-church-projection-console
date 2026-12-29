<script setup lang="ts">
// W6a 编辑工作台（6.3 `#editDesk`，console.html 380–406 + 06-text-style-p1..p4 骨架）：
// 顶栏（退出/标题/副标/工具条 jyTool/投影）+ 左栏（可编辑页面 + 当前文字 + 页缩略图）+ 右栏（feditbar 工具条 + 画布）。
// 画布 = 只背景的 hcimg `/bg/<item>/<page>` + `.layer.free` 字块 DOM（.fb，可选中/双击改字，#fsel 选中框）。
// 块改动 → store/editDesk 防抖 `page.blocksSet`（core 写 pageTextBlocks[page] 并同步 lines）→ 预览/投影随之更新。
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { askConfirm, displayIsOpen, openBg, openPanel, saveNow, showToast, store, toggleProjection, wip } from '../stores/console'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { editBgSignature, pageThumbSignature, thumbUrl } from '../lib/editBg'
import {
  baseOf,
  blockStyleOf,
  fSafeHex,
  hasRuns,
  hasShStruct,
  isBoldOn,
  linesOf,
  lineStyle,
  nextBold,
  normalizeRuns,
  rgbToHex,
  runsLines,
  runsPlain,
  shadowFromLevel,
} from '../lib/editBlockStyle'
import type { RunOut } from '../lib/editBlockStyle'
import { clampNum, fCand, fPick, fSnapMove } from '../lib/editSnap'
import type { SnapOther } from '../lib/editSnap'
import {
  FONT_OPTIONS,
  cloneBlocks,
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
  edTouch,
  edUndo,
  exitEditDesk,
  commitNow,
  discardEditDesk,
  isEditableTextBlock,
  num,
  styleOf,
} from '../stores/editDesk'
import type { EdBlock } from '../stores/editDesk'

const item = computed(() => store.plan.items[ed.item] ?? store.plan.items[store.ui.itemIndex])
const pageCount = computed(() => store.ui.pageCount || 0)
const pages = computed(() => Array.from({ length: pageCount.value }, (_, i) => i))
const curPage = computed(() => store.ui.pageIndex)

const title = computed(() => String(item.value?.name || '正在编辑'))
/** 2026-12-28：大编辑台「保存退出」——先落盘当前页字块，再保存场次文件，最后退出。 */
async function saveAndExitEdit(): Promise<void> {
  if (store.mock) { exitEditDesk(); return }
  await commitNow()
  await saveNow()
  exitEditDesk()
}
/** 2026-12-28：大编辑台「不保存退出」——丢弃本次未保存改动（重载上次保存的场次），再退出。 */
async function discardAndExitEdit(): Promise<void> {
  const id = store.currentSession || store.ui.currentSession
  discardEditDesk()
  if (store.mock || !id) return
  try {
    await cmd(CMD.sessionOpen, { id })
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}
const typeLabel = computed(() => {
  const t = String(item.value?.type ?? 'text')
  return t === 'bible' ? '经文' : t === 'poem' ? '诗歌' : t === 'text' ? '文字' : ''
})
const sub = computed(() => `${typeLabel.value} · 第 ${curPage.value + 1} / ${pageCount.value} 页`)

/** 画布底图：只背景（hcimg `/bg`，W6a 新增），字块用 DOM 叠在上面。
 *  2026-12-25（fix6 返工）：版本号只跟背景字段走（editBgSignature 纯函数带单测），**不再带全局 revision** ——
 *  改字 / 改样式 / 拖缩放手柄提交只动 pageTextBlocks，不重载底图（仅真正换背景、换片或换页才换 URL）。 */
const bgSig = computed(() => editBgSignature(item.value as Record<string, unknown> | undefined, curPage.value))
// 2026-12-25（fix6 返工第二轮）：URL 里不能再带 `s=store.planSeq` —— 每次快照推送 planSeq 都会 +1，
// 实测改字/改样式/拖缩放手柄后底图 URL 仍从 `s=16→17→18→19` 一路换，隐藏层又把 960×540 的 /bg 重新拉了一遍
// （实测 bg 层 src 跟着变）。现在版本只由 bgSig + 换页/换节目/换场次（路径与 c）决定：改字改样式拖缩放 URL 完全不变。
const bgUrl = computed(
  () => `http://hcimg.localhost/bg/${store.ui.itemIndex}/${curPage.value}?v=${bgSig.value}&c=${store.currentSession}`,
)
// 底图双缓冲：新页/新背景的 /bg 图先在隐藏层加载完再翻上来（同一个 <img> 原地换 src 在 WebView2 会闪空）
const bgLayers = reactive<{ a: string; b: string; shown: 'a' | 'b' }>({ a: '', b: '', shown: 'a' })
watch(
  bgUrl,
  (u) => {
    if (!u) return
    if (bgLayers[bgLayers.shown] === u) return
    const other: 'a' | 'b' = bgLayers.shown === 'a' ? 'b' : 'a'
    if (bgLayers[other] === u) {
      bgLayers.shown = other
      return
    }
    bgLayers[other] = u
  },
  { immediate: true },
)
function onBgLayerLoad(layer: 'a' | 'b', e: Event): void {
  const el = e.currentTarget as HTMLImageElement | null
  if (!el || el.dataset.src !== bgUrl.value) return
  if (bgLayers.shown !== layer) bgLayers.shown = layer
}
// 左栏页缩略图：逐页内容签名（pageThumbSignature）——提交只改当前页，只有这一页的缩略图换 URL；
// 不再带全局 revision / planSeq（旧写法每次提交整列缩略图全部换 URL 重拉重渲染）。
function thumbSrc(i: number): string {
  return thumbUrl(store.ui.itemIndex, i, pageThumbSignature(item.value as Record<string, unknown> | undefined, i), store.currentSession)
}

// ---------- 字块样式（照 6.3 renderPreview 的 free 分支） ----------
// 纯函数已抽到 lib/editBlockStyle.ts（带单测）：下面只保留读取当前 item 的薄包装，样式计算口径不变。

function fbStyle(b: EdBlock): Record<string, string> {
  return blockStyleOf(b, styleOf(item.value), String(item.value?.type ?? ''))
}

// 阴影 / 描边 CSS、逐行文本与对齐的纯函数见 lib/editBlockStyle.ts。

// ---------- W6c-2 逐字富文本 runs（hc-model TextRun：{text, fs?, color?, bold?, font?} + italic/underline/strike；hc-stage 已按 runs 画） ----------
// 纯函数（baseOf / runStyleStr / runsLines / rgbToHex / runsPlain / normalizeRuns）在 lib/editBlockStyle.ts；
// 这里保留依赖 contenteditable DOM 的取文/取 runs（plainFromEl / runsFromEl）。
/** 从 contenteditable DOM 取纯文字（.fbl/div 之间换行，<br> 换行；尾随换行去掉）——与 runs 的 text 对齐用。 */
function plainFromEl(el: HTMLElement): string {
  const parts: string[] = []
  const walk = (n: Node): void => {
    if (n.nodeType === 3) { parts.push(String(n.nodeValue ?? '').replace(/\u00a0/g, ' ')); return }
    if (n.nodeType !== 1) return
    const e = n as HTMLElement
    const tag = e.tagName
    if (tag === 'BR') { parts.push('\n'); return }
    const block = tag === 'DIV' || tag === 'P'
    if (block && e !== el && e.childNodes.length === 1 && (e.firstChild as HTMLElement)?.tagName === 'BR') { parts.push('\n'); return }
    e.childNodes.forEach(walk)
    if (block && e !== el) parts.push('\n')
  }
  el.childNodes.forEach(walk)
  return parts.join('').replace(/\n+$/, '')
}
/** 从 contenteditable DOM（span/b/i/u/s 包裹）→ runs（整段覆盖；与 base 相同的不写，返回含全文字的数组）。 */
function runsFromEl(el: HTMLElement, b: EdBlock): RunOut[] {
  const base = baseOf(b, styleOf(item.value))
  interface St { fs?: number; color?: string; bold?: boolean; font?: string; italic?: boolean; underline?: boolean; strike?: boolean }
  const out: RunOut[] = []
  const key = (st: St): string => [st.fs ?? '', st.color ?? '', st.bold === undefined ? '' : st.bold ? 1 : 0, st.font ?? '', st.italic ? 1 : '', st.underline ? 1 : '', st.strike ? 1 : ''].join('|')
  let curKey = ''
  let buf = ''
  let curSt: St = {}
  const flush = (): void => {
    if (!buf) return
    const r: RunOut = { text: buf }
    if (curSt.fs != null) r.fs = curSt.fs
    if (curSt.color) r.color = curSt.color
    if (curSt.bold !== undefined) r.bold = curSt.bold
    if (curSt.font) r.font = curSt.font
    if (curSt.italic) r.italic = true
    if (curSt.underline) r.underline = true
    if (curSt.strike) r.strike = true
    out.push(r)
    buf = ''
  }
  const pushText = (t: string, st: St): void => {
    const k = key(st)
    if (k !== curKey) { flush(); curSt = st; curKey = k }
    buf += t
  }
  const styleFrom = (e: HTMLElement, parent: St): St => {
    const st: St = { ...parent }
    const tag = e.tagName
    if (tag === 'B' || tag === 'STRONG') st.bold = true
    if (tag === 'I' || tag === 'EM') st.italic = true
    if (tag === 'U') st.underline = true
    if (tag === 'S' || tag === 'STRIKE') st.strike = true
    const inl = e.style
    if (inl.fontSize) {
      const m = /([\d.]+)\s*cqw/.exec(inl.fontSize)
      if (m) st.fs = +(Math.max(1.2, Math.min(15, +m[1]))).toFixed(2)
    }
    if (inl.color) { const h = rgbToHex(inl.color); if (h) st.color = h }
    if (inl.fontFamily) st.font = inl.fontFamily.split(',')[0].replace(/['"]/g, '').trim()
    if (inl.fontWeight) {
      if (inl.fontWeight === 'bold' || Number(inl.fontWeight) >= 600) st.bold = true
      else if (Number(inl.fontWeight) > 0 && Number(inl.fontWeight) < 600) st.bold = false
    }
    if (inl.fontStyle === 'italic') st.italic = true
    if (inl.textDecoration && inl.textDecoration.includes('underline')) st.underline = true
    if (inl.textDecoration && inl.textDecoration.includes('line-through')) st.strike = true
    return st
  }
  const walk = (n: Node, st: St): void => {
    if (n.nodeType === 3) { pushText(String(n.nodeValue ?? '').replace(/\u00a0/g, ' '), st); return }
    if (n.nodeType !== 1) return
    const e = n as HTMLElement
    const tag = e.tagName
    if (tag === 'BR') { pushText('\n', st); return }
    const block = tag === 'DIV' || tag === 'P'
    if (block && e !== el && e.childNodes.length === 1 && (e.firstChild as HTMLElement)?.tagName === 'BR') { pushText('\n', st); return }
    const st2 = styleFrom(e, st)
    e.childNodes.forEach((c) => walk(c, st2))
    if (block && e !== el) pushText('\n', st2)
  }
  el.childNodes.forEach((c) => walk(c, {}))
  flush()
  // 末 run 尾随换行 trim + 与 base 相同的覆盖去掉（纯函数在 lib/editBlockStyle.ts，带单测）
  return normalizeRuns(out, base)
}

// ---------- 选中框 #fsel ----------

const stageEl = ref<HTMLElement | null>(null)
const fbEls: Record<number, HTMLElement | null> = {}
const selRect = reactive({ on: false, left: 0, top: 0, width: 0, height: 0 })

function refreshSelBox(): void {
  const el = ed.sel >= 0 ? fbEls[ed.sel] : null
  const st = stageEl.value
  if (!el || !st) {
    selRect.on = false
    return
  }
  const r = el.getBoundingClientRect()
  const s = st.getBoundingClientRect()
  selRect.left = r.left - s.left
  selRect.top = r.top - s.top
  selRect.width = r.width
  selRect.height = r.height
  selRect.on = true
}
const selBoxStyle = computed(() => ({
  left: selRect.left + 'px',
  top: selRect.top + 'px',
  width: selRect.width + 'px',
  height: selRect.height + 'px',
}))

// ---------- 拖块移动 / 手柄缩放（6.3 startFDrag / onFDrag / endFDrag + 吸附参考线） ----------

interface DragState {
  i: number
  mode: string
  others: SnapOther[]
  hPct: number
  sx: number
  sy: number
  sw: number
  sh: number
  x0: number
  y0: number
  w0: number
  h0: number
  moved: boolean
}

// 吸附几何（clampNum / fCand / fPick / fSnapMove / F_SNAP）在 lib/editSnap.ts，带单测。
let drag: DragState | null = null
/** 吸附参考线（#fgv 竖线 / #fgh 横线），null=不显示 */
const guide = reactive({ v: null as number | null, h: null as number | null })

/** 各块当前渲染高度的百分比（6.3 fBlockHeights：每块未写 h 时按实际行数算）。 */
function blockHeightsPct(stH: number): number[] {
  const out: number[] = []
  if (stH <= 0) return out
  ed.blocks.forEach((_, k) => {
    const el = fbEls[k]
    if (el) out[k] = (el.getBoundingClientRect().height / stH) * 100
  })
  return out
}

function startFDrag(e: MouseEvent, i: number, mode: string): void {
  const b = ed.blocks[i]
  const stEl = stageEl.value
  if (!b || !stEl) return
  e.preventDefault()
  e.stopPropagation()
  edPushHist()
  const st = stEl.getBoundingClientRect()
  const hs = blockHeightsPct(st.height)
  const others: SnapOther[] = []
  ed.blocks.forEach((o, k) => {
    if (k === i) return
    const x = num(o.x, 0)
    const y = num(o.y, 0)
    const w = num(o.w, 84)
    const h = hs[k] || 5
    others.push({ xl: x, xc: x + w / 2, xr: x + w, yt: y, yc: y + h / 2, yb: y + h })
  })
  drag = {
    i,
    mode,
    others,
    hPct: hs[i] || 5,
    sx: e.clientX,
    sy: e.clientY,
    sw: st.width,
    sh: st.height,
    x0: num(b.x, 0),
    y0: num(b.y, 0),
    w0: num(b.w, 84),
    h0: b.h != null && num(b.h, 0) > 0 ? num(b.h, 0) : hs[i] || 5,
    moved: false,
  }
  ed.sel = i
  document.body.style.cursor = mode === 'move' ? 'grabbing' : mode === 'n' || mode === 's' ? 'ns-resize' : mode === 'e' || mode === 'w' ? 'ew-resize' : 'nwse-resize'
  window.addEventListener('mousemove', onFDrag)
  window.addEventListener('mouseup', endFDrag)
  refreshSelBox()
}

function onFDrag(e: MouseEvent): void {
  const d = drag
  if (!d) return
  const b = ed.blocks[d.i]
  if (!b) return
  d.moved = true
  const dxp = ((e.clientX - d.sx) / d.sw) * 100
  const dyp = ((e.clientY - d.sy) / d.sh) * 100
  const candsX = fCand(d.others, 'x')
  if (d.mode === 'move') {
    let nx = clampNum(d.x0 + dxp, 0, 100 - d.w0)
    let ny = clampNum(d.y0 + dyp, 0, Math.max(0, 100 - Math.min(d.hPct, 100)))
    const sx = fSnapMove(nx, d.w0, candsX)
    if (sx) {
      nx = clampNum(nx + sx.gap, 0, 100 - d.w0)
      guide.v = sx.at
    } else guide.v = null
    const sy = fSnapMove(ny, d.hPct, fCand(d.others, 'y'))
    if (sy) {
      ny = clampNum(ny + sy.gap, 0, Math.max(0, 100 - d.hPct))
      guide.h = sy.at
    } else guide.h = null
    b.x = +nx.toFixed(2)
    b.y = +ny.toFixed(2)
  } else {
    // 手柄缩放：上下中点只改高，左右中点只改宽；四个角（nw/ne/sw/se）宽高一起改
    const horiz = d.mode.includes('e') || d.mode.includes('w')
    const vert = d.mode.includes('n') || d.mode.includes('s')
    if (horiz) {
      const leftSide = d.mode.includes('w')
      const R = d.x0 + d.w0
      let nx: number
      let nw: number
      if (leftSide) {
        nx = clampNum(d.x0 + dxp, 0, Math.max(0, R - 8))
        nw = R - nx
        const s = fPick(nx, candsX)
        if (s) {
          nx = clampNum(nx + s.gap, 0, R - 8)
          nw = R - nx
          guide.v = s.at
        } else guide.v = null
      } else {
        nw = clampNum(d.w0 + dxp, 8, 100 - d.x0)
        nx = d.x0
        const s = fPick(nx + nw, candsX)
        if (s) {
          nw = clampNum(nw + s.gap, 8, 100 - d.x0)
          guide.v = s.at
        } else guide.v = null
      }
      b.x = +nx.toFixed(2)
      b.w = +nw.toFixed(2)
    }
    if (vert) {
      const topSide = d.mode.includes('n')
      const B = d.y0 + d.h0
      let ny: number
      let nh: number
      if (topSide) {
        ny = clampNum(d.y0 + dyp, 0, Math.max(0, B - 4))
        nh = B - ny
      } else {
        nh = clampNum(d.h0 + dyp, 4, 100 - d.y0)
        ny = d.y0
      }
      b.y = +ny.toFixed(2)
      b.h = +nh.toFixed(2)
    }
  }
  refreshSelBox()
}

function endFDrag(): void {
  if (!drag) return
  const d = drag
  drag = null
  document.body.style.cursor = ''
  guide.v = null
  guide.h = null
  window.removeEventListener('mousemove', onFDrag)
  window.removeEventListener('mouseup', endFDrag)
  if (d.moved) edTouch()
  refreshSelBox()
}

/** #fed 上的手柄（.fh[data-h]）按下 → 按手柄方向缩放选中块。 */
function onFedDown(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  const h = t?.closest?.('.fh') as HTMLElement | null
  if (!h) return
  if (e.button !== 0) return
  e.preventDefault()
  if (ed.sel >= 0) startFDrag(e, ed.sel, h.dataset.h || 'se')
}

/** 字块上按下：选中 + 开始拖动（正在改字/双击第二下不拖块，6.3 layer mousedown 同口径）。 */
function onBlockDown(i: number, e: MouseEvent): void {
  if (e.button !== 0) return
  if (ed.editing === i) return // 正在改字：让浏览器自己拖选文字
  if (e.detail >= 2) return // 双击的第二下不拖块
  if (ed.editing >= 0) {
    commitEditing(ed.editing)
    return
  }
  edSelect(i)
  startFDrag(e, i, 'move')
}

let pendingCaret: Range | null = null

function onDbl(i: number, e: MouseEvent): void {
  const b = ed.blocks[i]
  if (!b || b.type === 'img' || b.type === 'shape' || b.type === 'clock' || b.type === 'timer') return
  pendingCaret = null
  try {
    const doc = document as Document & { caretRangeFromPoint?: (x: number, y: number) => Range | null }
    if (doc.caretRangeFromPoint) pendingCaret = doc.caretRangeFromPoint(e.clientX, e.clientY)
  } catch {
    pendingCaret = null
  }
  edStartEdit(i)
  void nextTick(() => focusEditing(i))
}

function focusEditing(i: number): void {
  const el = fbEls[i]
  if (!el) return
  el.focus()
  const sel = window.getSelection()
  if (!sel) return
  if (pendingCaret && el.contains(pendingCaret.startContainer)) {
    sel.removeAllRanges()
    sel.addRange(pendingCaret)
  } else if (!(sel.rangeCount && el.contains(sel.anchorNode))) {
    const r = document.createRange()
    r.selectNodeContents(el)
    r.collapse(false)
    sel.removeAllRanges()
    sel.addRange(r)
  }
  pendingCaret = null
}

function commitEditing(i: number): void {
  const el = fbEls[i]
  if (!el || ed.editing !== i) return
  const b = ed.blocks[i]
  const plain = plainFromEl(el)
  if (b) {
    const runs = runsFromEl(el, b)
    if (runsPlain(runs)) b.runs = runs
    else delete b.runs
  }
  edCommitEditText(i, plain)
}

// ---------- W6c-2 逐字样式：改字时拖选几个字 → A−/A＋/字号/颜色/字体/B/I 只改选中的字 ----------
// 6.3 口径：wrapRichSelection 把选区包成 span(内联样式)/b/i；数据在提交时从 DOM 提取成 block.runs。
let richRange: Range | null = null
function activeEdEl(): HTMLElement | null {
  if (ed.editing < 0) return null
  return fbEls[ed.editing] ?? null
}
function onSelChange(): void {
  const el = activeEdEl()
  const sel = window.getSelection()
  if (el && sel && sel.rangeCount && sel.anchorNode && el.contains(sel.anchorNode)) {
    richRange = sel.getRangeAt(0).cloneRange()
  } else if (!el) {
    richRange = null
  }
}
/** 当前有「改字态里拖选出来的非空选区」→ 工具条按钮只改选中的字。 */
function richSelOn(): boolean {
  const el = activeEdEl()
  return !!el && !!richRange && !richRange.collapsed && el.contains(richRange.startContainer)
}
function richFontNow(): number {
  const sel = window.getSelection()
  let node: Node | null = sel && sel.rangeCount ? sel.getRangeAt(0).startContainer : null
  if (!node) return num(sb.value?.fs, 4)
  if (node.nodeType === 3) node = node.parentElement
  const fb = (node as HTMLElement | null)?.closest?.('.fb') as HTMLElement | null
  const layer = stageEl.value
  if (!fb || !layer || !layer.clientWidth) return num(sb.value?.fs, 4)
  return +(((parseFloat(getComputedStyle(fb).fontSize) || 60) / layer.clientWidth) * 100).toFixed(2)
}
/** 6.3 wrapRichSelection：把选区 extract → 包一层 tag/span(style) → 插回；选区换成新节点内容；C 指针更新。 */
function richWrap(style: Record<string, string> | null, tag = 'span'): boolean {
  const el = activeEdEl()
  if (!el || !richRange || richRange.collapsed) return false
  const range = richRange.cloneRange()
  let node: HTMLElement
  try {
    const frag = range.extractContents()
    node = document.createElement(tag)
    if (style) Object.assign(node.style, style)
    node.appendChild(frag)
    range.insertNode(node)
  } catch {
    return false
  }
  const nr = document.createRange()
  nr.selectNodeContents(node)
  const sel = window.getSelection()
  sel?.removeAllRanges()
  sel?.addRange(nr)
  richRange = nr.cloneRange()
  return true
}
function richSize(v: number): boolean {
  return richWrap({ fontSize: Math.round(Math.max(1.2, Math.min(15, v)) * 100) / 100 + 'cqw' })
}
function richColor(hex: string): boolean {
  return richWrap({ color: hex })
}
function richFont(fam: string): boolean {
  return richWrap({ fontFamily: fam })
}
function richTag(tag: string): boolean {
  return richWrap(null, tag)
}

function onBlockBlur(i: number): void {
  if (ed.editing !== i) return
  window.setTimeout(() => {
    if (ed.editing !== i) return
    const ae = document.activeElement as HTMLElement | null
    if (ae && (ae.closest('#feditbar') || ae.closest('#fed') || ae.closest('#fbCtx'))) return
    if (ctx.on) return
    commitEditing(i)
  }, 0)
}

function onBlockKey(i: number, e: KeyboardEvent): void {
  if (e.key === 'Escape') {
    e.preventDefault()
    commitEditing(i)
  } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
    e.preventDefault()
    commitEditing(i)
  }
}

// ---------- 工具条（W6b 全套：6.3 decorateFree + fToolAct） ----------

const sb = computed(() => ed.blocks[ed.sel] ?? null)

function hexOf(c: string): string {
  const m = /^#?([0-9a-f]{6})$/i.exec(String(c).trim())
  return m ? '#' + m[1].toLowerCase() : '#ffffff'
}
const curColor = computed(() => hexOf(sb.value?.color || styleOf(item.value).color || '#ffffff'))
const colorInput = ref<HTMLInputElement | null>(null)
function onColor(e: Event): void {
  if (ed.sel < 0) return
  const v = (e.target as HTMLInputElement).value
  if (richSelOn()) { richColor(v); return }
  edPushHist()
  edPatchBlock(ed.sel, { color: v, colorUse: true })
}

const curFs = computed(() => num(sb.value?.fs, 4))
function setBlockFs(v: number): void {
  if (ed.sel < 0 || !sb.value) return
  const fs = Math.round(Math.max(1.2, Math.min(15, v)) * 100) / 100
  if (richSelOn()) {
    richSize(fs)
    return
  }
  edPushHist()
  sb.value.fs = fs
  edTouch()
}
function bumpFs(delta: number): void {
  if (ed.sel < 0) return
  setBlockFs(curFs.value + delta)
}
function onFsInput(e: Event): void {
  if (ed.sel < 0) return
  const v = Number((e.target as HTMLInputElement).value)
  if (!Number.isFinite(v) || v <= 0) return
  setBlockFs(v)
}

const curBold = computed(() => isBoldOn(sb.value))
function toggleBold(): void {
  if (richSelOn()) {
    // 选中的字已有加粗 → 强制 400 取消；否则 700 加粗（不再盲目套 <b>，否则第二次点不掉）
    const sel = window.getSelection()
    const node = sel && sel.rangeCount ? sel.getRangeAt(0).startContainer : null
    const elNode = node ? (node.nodeType === 3 ? node.parentElement : (node as HTMLElement)) : null
    const fw = elNode ? getComputedStyle(elNode).fontWeight : '400'
    const boldNow = fw === 'bold' || Number(fw) >= 600
    richWrap({ fontWeight: boldNow ? '400' : '700' })
    return
  }
  mutSel((b) => { b.bold = nextBold(b) })
}
const curItalic = computed(() => sb.value?.italic === true)
function toggleItalic(): void {
  if (richSelOn()) { richTag('i'); return }
  mutSel((b) => { b.italic = b.italic !== true })
}
const curUnderline = computed(() => !!sb.value?.underline)
function toggleUnderline(): void {
  if (richSelOn()) { richTag('u'); return }
  mutSel((b) => { b.underline = !b.underline })
}
const curAlign = computed(() => {
  const b = sb.value
  if (!b) return 'center'
  const arr = Array.isArray(b.aligns) ? (b.aligns as string[]) : []
  const base = String(b.align || 'center')
  const lines = linesOf(b)
  return arr.length === lines.length && lines.length > 0 && arr.every((a) => a === base) ? base : ''
})

const curFont = computed(() => String(sb.value?.font || styleOf(item.value).font || 'Microsoft YaHei'))
const fontOpts = computed(() => {
  const list = FONT_OPTIONS.slice()
  if (!list.some((f) => f.v === curFont.value)) list.unshift({ v: curFont.value, t: curFont.value })
  return list
})
function onFont(e: Event): void {
  if (ed.sel < 0) return
  const fam = (e.target as HTMLSelectElement).value
  if (richSelOn()) { richFont(fam); return }
  edPushHist()
  edPatchBlock(ed.sel, { font: fam })
}

/** 直接改选中块（hist = 记一步撤销，默认记）。 */
function mutSel(fn: (b: EdBlock) => void, hist = true): void {
  const b = sb.value
  if (ed.sel < 0 || !b) return
  if (hist) edPushHist()
  fn(b)
  edTouch()
}

// 行距 ↕− / ↕＋
function bumpLh(delta: number): void {
  mutSel((b) => { b.lh = Math.round(Math.max(0.8, Math.min(3, num(b.lh, 1.25) + delta)) * 100) / 100 })
}

// 逐行对齐下拉（#fLineSel）：-1 = 整块对齐；i ≥ 0 = 只改第 i 行
const lineSel = ref<number>(-1)
const selLineCount = computed(() => String(sb.value?.text ?? '').split('\n').length)
watch(() => ed.sel, () => { lineSel.value = -1 })

function actAlign(a: 'left' | 'center' | 'right'): void {
  mutSel((b) => {
    const li = lineSel.value
    if (li >= 0 && li < selLineCount.value) {
      const lines = String(b.text ?? '').split('\n')
      const arr = Array.isArray(b.aligns) ? (b.aligns as string[]).slice() : lines.map(() => String(b.align || 'center'))
      while (arr.length < lines.length) arr.push(String(b.align || 'center'))
      arr[li] = a
      b.aligns = arr
    } else {
      b.align = a
      delete b.aligns
    }
  })
}

// ---- 竖向位置（#fPosBar）：只改 y，不改高度 / 文字 / 对齐 ----
const posAxis = ref<'y' | 'x'>('y')
const posBlock = computed<EdBlock | null>(() => {
  const b = sb.value
  if (!b) return null
  if (['img', 'shape', 'clock', 'timer'].includes(String(b.type ?? 'text'))) return null
  return b
})
const posHeight = computed(() => {
  const b = posBlock.value
  if (!b) return 0
  if (b.h != null && Number.isFinite(Number(b.h))) return Math.max(0, Math.min(100, num(b.h, 0)))
  const sh = stageEl.value?.getBoundingClientRect().height || 0
  if (!sh) return 0
  return Math.max(0, Math.min(100, (selRect.height / sh) * 100))
})
const posMaxY = computed(() => Math.max(0, 100 - posHeight.value))
const posMidY = computed(() => +(posMaxY.value / 2).toFixed(2))
const curY = computed(() => num(posBlock.value?.y, 0))
const posYLabel = computed(() => {
  const y = curY.value
  return (Math.abs(y - Math.round(y)) < 0.05 ? String(Math.round(y)) : y.toFixed(1)) + '%'
})
const posTopOn = computed(() => !!posBlock.value && Math.abs(curY.value) < 0.6)
const posMidOn = computed(() => !!posBlock.value && Math.abs(curY.value - posMidY.value) < 0.6)
const posWidth = computed(() => Math.max(0, Math.min(100, num(posBlock.value?.w, 100))))
const posMaxX = computed(() => Math.max(0, 100 - posWidth.value))
const posMidX = computed(() => +(posMaxX.value / 2).toFixed(2))
const curX = computed(() => num(posBlock.value?.x, 0))
const posXLabel = computed(() => {
  const x = curX.value
  return (Math.abs(x - Math.round(x)) < 0.05 ? String(Math.round(x)) : x.toFixed(1)) + '%'
})
const posLeftOn = computed(() => !!posBlock.value && Math.abs(curX.value) < 0.6)
const posCenterOn = computed(() => !!posBlock.value && Math.abs(curX.value - posMidX.value) < 0.6)
const posRightOn = computed(() => !!posBlock.value && Math.abs(curX.value - posMaxX.value) < 0.6)

function setSelBlockY(targetY: number, live = false): void {
  const b = posBlock.value
  if (!b) { showToast('先点一下文字块', 'info'); return }
  const y = +(Math.max(0, Math.min(posMaxY.value, num(targetY, 0)))).toFixed(2)
  if (!live && Math.abs(y - num(b.y, 0)) > 0.01) edPushHist()
  b.y = y
  edTouch()
  refreshSelBox()
}
function setSelBlockX(targetX: number, live = false): void {
  const b = posBlock.value
  if (!b) { showToast('先点一下文字块', 'info'); return }
  const x = +(Math.max(0, Math.min(posMaxX.value, num(targetX, 0)))).toFixed(2)
  if (!live && Math.abs(x - num(b.x, 0)) > 0.01) edPushHist()
  b.x = x
  edTouch()
  refreshSelBox()
}
function posAct(k: 'posTop' | 'posMid' | 'posUp' | 'posDown' | 'posLeft' | 'posCenter' | 'posRight' | 'posLeftStep' | 'posRightStep'): void {
  const b = posBlock.value
  if (!b) { showToast('先点一下文字块', 'info'); return }
  if (k === 'posTop') return setSelBlockY(0)
  if (k === 'posMid') return setSelBlockY(posMidY.value)
  if (k === 'posUp') return setSelBlockY(num(b.y, 0) - 1)
  if (k === 'posDown') return setSelBlockY(num(b.y, 0) + 1)
  if (k === 'posLeft') return setSelBlockX(0)
  if (k === 'posCenter') return setSelBlockX(posMidX.value)
  if (k === 'posRight') return setSelBlockX(posMaxX.value)
  setSelBlockX(num(b.x, 0) + (k === 'posLeftStep' ? -1 : 1))
}
function posPick(k: 'posUp' | 'posDown' | 'posLeftStep' | 'posRightStep'): void {
  posAxis.value = (k === 'posUp' || k === 'posDown') ? 'y' : 'x'
  posAct(k)
}
function onXRange(e: Event): void {
  setSelBlockX(Number((e.target as HTMLInputElement).value), true)
}
function onXChange(e: Event): void {
  setSelBlockX(Number((e.target as HTMLInputElement).value), false)
}
function onYRange(e: Event): void {
  setSelBlockY(Number((e.target as HTMLInputElement).value), true)
}
function onYChange(e: Event): void {
  setSelBlockY(Number((e.target as HTMLInputElement).value), false)
}

// ---- 阴影 / 描边常驻面板（#shPanel / #stPanel / #shPresets） ----
interface ShPreset { name: string; css: string; off?: boolean; legacy?: boolean; shX?: number; shY?: number; shB?: number; shA?: number; shColor?: string; stroke?: boolean; strokeW?: number; strokeColor?: string }
const SH_PRESETS: ShPreset[] = [
  { name: '歌词默认', css: 'text-shadow:0 .05em .09em rgba(0,0,0,.72),0 0 .02em rgba(0,0,0,.43)', legacy: true },
  { name: '轻柔和', css: 'text-shadow:0 .02em .05em rgba(0,0,0,.45)', shX: 0, shY: 2, shB: 5, shA: 45, shColor: '#000000' },
  { name: '清晰投影', css: 'text-shadow:0 .03em .08em rgba(0,0,0,.9),0 0 .02em rgba(0,0,0,.6)', shX: 0, shY: 3, shB: 8, shA: 90, shColor: '#000000' },
  { name: '四周光晕', css: 'text-shadow:0 0 .16em rgba(0,0,0,.8)', shX: 0, shY: 0, shB: 16, shA: 80, shColor: '#000000' },
  { name: '厚重立体', css: 'text-shadow:.01em .10em .20em rgba(0,0,0,1)', shX: 1, shY: 10, shB: 20, shA: 100, shColor: '#000000' },
]
const SH_LEGACY_INDEX = SH_PRESETS.findIndex((z) => z.legacy)
function presetStyle(css: string): Record<string, string> {
  const out: Record<string, string> = {}
  css.split(';').forEach((p) => {
    const i = p.indexOf(':')
    if (i < 0) return
    const k = p.slice(0, i).trim()
    const v = p.slice(i + 1).trim()
    if (k === 'text-shadow') out.textShadow = v
    else if (k === '-webkit-text-stroke') out.WebkitTextStroke = v
  })
  return out
}
function shValuesOf(b: EdBlock | null): { shX: number; shY: number; shB: number; shA: number; shColor: string } {
  if (b && hasShStruct(b)) {
    return {
      shX: Math.round(num(b.shX, 0)),
      shY: Math.round(num(b.shY, 0)),
      shB: Math.round(num(b.shB, 0)),
      shA: Math.round(b.shA == null ? 85 : num(b.shA, 85)),
      shColor: fSafeHex(b.shColor || '#000000'),
    }
  }
  return { shX: 0, shY: 6, shB: 12, shA: 85, shColor: '#000000' }
}
const shVals = computed(() => shValuesOf(sb.value))
const shOn = computed(() => {
  const b = sb.value
  if (!b) return false
  return hasShStruct(b) || !!(b.shadow && String(b.shadow) !== 'none' && String(b.shadow) !== 'false')
})
const stOn = computed(() => !!(sb.value && sb.value.stroke && num(sb.value.strokeW, 0) > 0))
const stWVal = computed(() => (sb.value && sb.value.stroke ? Math.round(num(sb.value.strokeW, 0)) : 0))
const stColorVal = computed(() => fSafeHex(sb.value?.strokeColor || '#ffffff'))
const shadowPreset = computed(() => {
  const b = sb.value
  if (!b) return -1
  if (!hasShStruct(b)) {
    if (SH_LEGACY_INDEX >= 0 && b.shadow === shadowFromLevel(85)) return SH_LEGACY_INDEX
    return -1
  }
  for (let i = 0; i < SH_PRESETS.length; i++) {
    const z = SH_PRESETS[i]
    if (z.shX != null && b.shX === z.shX && b.shY === z.shY && b.shB === z.shB && b.shA === z.shA) return i
  }
  return -1
})

function toggleFx(fx: 'shadow' | 'stroke'): void {
  mutSel((b) => {
    if (fx === 'shadow') {
      const on = shOn.value
      if (on) {
        delete b.shX; delete b.shY; delete b.shB; delete b.shA; delete b.shColor
        b.shadow = 'false'
      } else {
        if (b.shadow === 'false' || b.shadow === 'none') delete b.shadow
        b.shX = 0; b.shY = 6; b.shB = 12; b.shA = 85
        b.shColor = fSafeHex(b.shColor || '#000000')
      }
      showToast(on ? '阴影已关闭' : '阴影已打开', 'info')
    } else {
      const on = stOn.value
      if (on) { delete b.stroke; delete b.strokeW }
      else { b.stroke = true; b.strokeW = num(b.strokeW, 0) > 0 ? num(b.strokeW, 0) : 2 }
      showToast(on ? '描边已关闭' : '描边已打开', 'info')
    }
  })
}
function applyShadowPreset(i: number): void {
  const z = SH_PRESETS[i]
  if (!z) return
  mutSel((b) => {
    ;['shX', 'shY', 'shB', 'shA', 'shColor', 'shadow', 'stroke', 'strokeW', 'strokeColor'].forEach((k) => delete b[k])
    if (z.off) b.shadow = 'false'
    else if (z.legacy) { delete b.shadow; b.shadow = shadowFromLevel(85) }
    else {
      delete b.shadow
      b.shX = z.shX; b.shY = z.shY; b.shB = z.shB; b.shA = z.shA
      b.shColor = z.shColor || '#000000'
      if (z.stroke) { b.stroke = true; b.strokeW = z.strokeW; b.strokeColor = z.strokeColor }
    }
  })
}
function onFxInput(id: string, e: Event): void {
  const b = sb.value
  if (!b) return
  const t = e.target as HTMLInputElement
  const v = Number(t.value)
  if (id === 'shX' || id === 'shY' || id === 'shB' || id === 'shA') {
    const cur = shValuesOf(b)
    Object.assign(b, { ...cur, [id]: v, shColor: cur.shColor || '#000000' })
  } else if (id === 'stW') {
    if (v > 0) Object.assign(b, { stroke: true, strokeW: v })
    else { delete b.stroke; delete b.strokeW }
  } else if (id === 'shColor') b.shColor = fSafeHex(t.value)
  else if (id === 'stColor') b.strokeColor = fSafeHex(t.value)
  else return
  edTouch()
}

// ---- 计时器行（选中块 type === timer 时才出现） ----
const fTimerSecs = ref<HTMLInputElement | null>(null)
function applyTimer(): void {
  const b = sb.value
  if (!b || b.type !== 'timer') return
  const raw = fTimerSecs.value ? Number(fTimerSecs.value.value) : num(b.timerSecs, 600)
  const sec = Math.max(1, Math.min(7200, Math.round(raw || 60)))
  edPushHist()
  b.timerSecs = sec
  b.timerStart = Date.now()
  edTouch()
  showToast(`计时器已设为 ${Math.floor(sec / 60)} 分 ${sec % 60} 秒，重新开始计时`, 'info')
}

// ---- Word 式色板 #cpop（6.3 07-panels-p1） ----
const CPOP_HUES = [0, 14, 28, 45, 80, 140, 168, 196, 220, 265]
const CPOP_ROWS = [[26, 88], [38, 86], [50, 82], [62, 76], [74, 68], [86, 58]]
function hsl2hex(h: number, s: number, l: number): string {
  s /= 100
  l /= 100
  const k = (n: number): number => (n + h / 30) % 12
  const a = s * Math.min(l, 1 - l)
  const f = (n: number): number => l - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)))
  const to = (n: number): string => Math.round(255 * f(n)).toString(16).padStart(2, '0')
  return ('#' + to(0) + to(8) + to(4)).toUpperCase()
}
function hexOk(v: unknown): boolean {
  return /^#[0-9a-f]{6}$/i.test(String(v == null ? '' : v).trim())
}
const cpopGrid = computed<string[]>(() => {
  const out: string[] = []
  CPOP_ROWS.forEach(([l, s]) => CPOP_HUES.forEach((hue) => out.push(hsl2hex(hue, s, l))))
  for (let i = 0; i < 10; i++) {
    const v = Math.round(255 * (1 - i / 9))
    out.push('#' + [v, v, v].map((n) => n.toString(16).padStart(2, '0')).join('').toUpperCase())
  }
  return out
})
function recentColors(): string[] {
  try {
    const a = JSON.parse(localStorage.getItem('ui.recentColors') || '[]')
    return Array.isArray(a) ? a.filter(hexOk) : []
  } catch { return [] }
}
function pushRecentColor(c: string): void {
  const h = String(c || '').toUpperCase()
  if (!hexOk(h)) return
  const arr = recentColors().filter((x) => String(x).toUpperCase() !== h)
  arr.unshift(h)
  try { localStorage.setItem('ui.recentColors', JSON.stringify(arr.slice(0, 10))) } catch { /* 隐私模式忽略 */ }
}
const cpop = reactive({ on: false, target: '', x: 0, y: 0, cur: '', hex: '', r: '', g: '', b: '' })
const cpopRecent = ref<string[]>([])
function colorValOf(id: string): string {
  if (id === 'fColor') return curColor.value
  if (id === 'shColor') return shVals.value.shColor
  if (id === 'stColor') return stColorVal.value
  return '#ffffff'
}
function cpopOpen(id: string, e: MouseEvent): void {
  const a = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const cur = String(colorValOf(id) || '').toUpperCase()
  cpop.target = id
  cpop.cur = hexOk(cur) ? cur : ''
  cpop.hex = cpop.cur
  const n = cpop.cur ? parseInt(cpop.cur.slice(1), 16) : -1
  cpop.r = n >= 0 ? String((n >> 16) & 255) : ''
  cpop.g = n >= 0 ? String((n >> 8) & 255) : ''
  cpop.b = n >= 0 ? String(n & 255) : ''
  cpopRecent.value = recentColors()
  cpop.x = Math.max(8, Math.min(Math.round(a.left), window.innerWidth - 308))
  let y = a.bottom + 6
  if (y + 330 > window.innerHeight) y = a.top - 330 - 6
  cpop.y = Math.max(8, Math.round(y))
  cpop.on = true
}
function cpopClose(): void {
  cpop.on = false
  cpop.target = ''
}
function cpopApply(hex: string): void {
  if (!hexOk(hex) || !cpop.target) return
  const h = String(hex).toUpperCase()
  const id = cpop.target
  pushRecentColor(h)
  if (id === 'fColor') {
    if (richSelOn()) { richColor(h); cpopClose(); return }
    if (ed.sel >= 0) { edPushHist(); edPatchBlock(ed.sel, { color: h, colorUse: true }) }
  } else if (id === 'shColor') {
    if (sb.value) { sb.value.shColor = h; edTouch() }
  } else if (id === 'stColor') {
    if (sb.value) { sb.value.strokeColor = h; edTouch() }
  }
  cpopClose()
}
function cpopUse(): void {
  let c = String(cpop.hex || '').trim()
  if (!hexOk(c) && c && c[0] !== '#') c = '#' + c
  if (!hexOk(c)) {
    const r = Number(cpop.r)
    const g = Number(cpop.g)
    const b = Number(cpop.b)
    if (cpop.r !== '' && cpop.g !== '' && cpop.b !== '' && [r, g, b].every((n) => Number.isFinite(n) && n >= 0 && n <= 255)) {
      c = '#' + [r, g, b].map((n) => Math.round(n).toString(16).padStart(2, '0')).join('')
    }
  }
  if (hexOk(c)) cpopApply(c)
  else showToast('写成 #RRGGBB，或把 R / G / B 三个数填上（0–255）', 'info')
}

/** 工具条按下：别把正在改字的焦点抢走（input/select 例外，否则取色/下拉弹不出来；6.3 feditbar mousedown 同口径）。 */
function onBarDown(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  if (t?.closest?.('input,select')) return
  e.preventDefault()
}

// ---------- W6c：组件面板 #compPanel + 时钟/倒计时 + 图片块 / 形状块 ----------

const compOn = ref(false)
function openCompPanel(): void { compOn.value = true }
function closeCompPanel(): void { compOn.value = false }

/** 6.3 curSectionText：当前页对应的歌词/经节文字（「当前歌词」「当前经文」组件取用）。 */
function curSectionText(): string {
  const p = item.value
  if (!p) return ''
  if (p.type === 'poem') {
    const s = (p.sections ?? [])[Math.max(0, store.ui.pageIndex - 1)] as { lines?: string[] } | undefined
    return s ? (s.lines ?? []).join('\n') : ''
  }
  if (p.type === 'bible') {
    const vs = (p.verses ?? []) as { t?: string }[]
    const v = vs[Math.min(store.ui.pageIndex, Math.max(0, vs.length - 1))]
    return String(v?.t ?? '')
  }
  const ls = (p.lines ?? []) as string[]
  return String(ls[store.ui.pageIndex] ?? '')
}
function curVerseText(): string {
  const p = item.value
  if (!p || p.type !== 'bible') return '经文'
  const vs = (p.verses ?? []) as { t?: string }[]
  const v = vs[Math.min(store.ui.pageIndex, Math.max(0, vs.length - 1))]
  return String(v?.t ?? '经文')
}
function curBibleChapterText(): string {
  const p = item.value
  if (!p || p.type !== 'bible') return '圣经章节显示'
  const vs = (p.verses ?? []) as { ref?: string; ch?: number }[]
  const v = vs[Math.min(store.ui.pageIndex, Math.max(0, vs.length - 1))]
  const ref = String(v?.ref ?? '').trim()
  if (ref) return ref.replace(/\s*\d+:\d+(?:-\d+)?\s*$/, '')
  const name = String(p.name ?? '').trim()
  const ch = Number(v?.ch ?? 0)
  return name && ch > 0 ? `${name} ${ch}` : '圣经章节显示'
}

/** 6.3 addComponent：时间 / 计时器 / 歌名 / 歌词 / 经文 / 通知 → 当前页加一块。 */
function addComponent(kind: string): void {
  if (!ed.on) return
  const p = item.value
  if (!p) return
  edPushHist()
  const col = String(styleOf(p).color || '#ffffff')
  let b: EdBlock
  if (kind === 'clock') b = { type: 'clock', x: 33, y: 10, w: 34, fs: 7, color: col, align: 'center', bold: true }
  else if (kind === 'timer') b = { type: 'timer', x: 30, y: 10, w: 40, fs: 7, color: col, align: 'center', bold: true, timerSecs: 600, timerStart: Date.now() }
  else if (kind === 'songTitle') b = { x: 10, y: 10, w: 80, fs: 5, color: col, align: 'center', text: String(p.name || '诗歌歌名') }
  else if (kind === 'songLyrics') b = { x: 10, y: 38, w: 80, fs: 4, color: col, align: 'center', text: curSectionText() || '诗歌歌词' }
  else if (kind === 'verse') b = { x: 8, y: 38, w: 84, fs: 3.6, color: col, align: 'center', text: curVerseText() }
  else if (kind === 'bibleChapter') b = { x: 10, y: 10, w: 80, fs: 5, color: col, align: 'center', bold: true, text: curBibleChapterText() }
  else b = { x: 20, y: 72, w: 60, fs: 3.4, color: col, align: 'center', text: '通知：' }
  ed.blocks.push(b)
  ed.sel = ed.blocks.length - 1
  ed.editing = -1
  closeCompPanel()
  edTouch()
  showToast('组件已加入：可以拖动、双击改字', 'info')
}

// 时钟 / 倒计时（6.3 clockNow / fmt）：每秒走一格，只改显示文本
const nowTick = ref(Date.now())
let tickTimer: number | undefined
function clockNow(): string {
  const d = new Date(nowTick.value)
  const p2 = (n: number): string => String(n).padStart(2, '0')
  return p2(d.getHours()) + ':' + p2(d.getMinutes()) + ':' + p2(d.getSeconds())
}
function timerLeft(b: EdBlock): number {
  const total = Math.max(0, Math.round(num(b.timerSecs, 600)))
  const started = num(b.timerStart, nowTick.value) || nowTick.value
  return Math.max(0, total - Math.floor((nowTick.value - started) / 1000))
}
function fmtLeft(s: number): string {
  return String(Math.floor(s / 60)).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0')
}
const hasDyn = computed(() => ed.blocks.some((b) => b.type === 'clock' || b.type === 'timer'))
watch(
  hasDyn,
  (on) => {
    window.clearInterval(tickTimer)
    tickTimer = undefined
    if (on) tickTimer = window.setInterval(() => { nowTick.value = Date.now() }, 1000)
  },
  { immediate: true },
)
function isDyn(b: EdBlock): boolean { return b.type === 'clock' || b.type === 'timer' }
function dynText(b: EdBlock): string { return b.type === 'clock' ? clockNow() : fmtLeft(timerLeft(b)) }

// 图片块（6.3 insertImgBlock / saveImgAndInsert / pickImgFile）
function imgUrl(src: unknown): string {
  const s = String(src ?? '').trim().replace(/\\/g, '/')
  if (!s) return ''
  try { return convertFileSrc(s) } catch { return '' }
}
const imgBad = reactive<Record<number, boolean>>({})
function imgMiss(b: EdBlock): boolean { return !String(b.src ?? '').trim() }
function imgBroken(b: EdBlock, i: number): boolean { return imgMiss(b) || !!imgBad[i] }
function insertImgBlock(src: string): void {
  edPushHist()
  ed.blocks.push({ type: 'img', src, x: 25, y: 20, w: 50, h: 42 })
  ed.sel = ed.blocks.length - 1
  ed.editing = -1
  edTouch()
  showToast('图片已插入：拖它挪位置，拉四边小方块改大小', 'info')
}
async function saveImgAndInsert(file: File): Promise<void> {
  const buf = new Uint8Array(await file.arrayBuffer())
  let ext = 'png'
  const mt = String(file.type || '')
  if (/jpe?g/i.test(mt) || /\.jpe?g$/i.test(file.name || '')) ext = 'jpg'
  else if (/jfif/i.test(mt) || /\.jfif$/i.test(file.name || '')) ext = 'jpg'
  else if (/gif/i.test(mt)) ext = 'gif'
  else if (/webp/i.test(mt)) ext = 'webp'
  else if (/bmp/i.test(mt)) ext = 'bmp'
  const abs = await invoke<string>('save_pasted_image', { data: Array.from(buf), ext })
  if (!ed.on) return
  insertImgBlock(abs)
}
async function pickImgFile(): Promise<void> {
  if (store.mock) return
  let picked: string | string[] | null
  try {
    picked = await openDialog({
      multiple: false,
      title: '选择图片',
      filters: [{ name: '图片', extensions: ['png', 'jpg', 'jpeg', 'jfif', 'jpe', 'gif', 'webp', 'bmp'] }],
    })
  } catch (e) {
    showToast('打开文件框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  const fp = Array.isArray(picked) ? picked[0] : picked
  if (!fp) return
  try {
    const abs = await invoke<string>('copy_image_to_pasted', { path: fp })
    if (!ed.on) return
    insertImgBlock(abs)
  } catch (e) {
    showToast('插入图片失败：' + String((e as Error)?.message ?? e), 'error')
  }
}
/** 从别处复制图片，在编辑台里直接 Ctrl+V 粘进来（6.3 paste 监听）。 */
/** 从剪贴板贴图片到编辑台：① 先读 WebView2 暴露的 image File（items / files）；② 取不到时走原生剪贴板兜底（CF_DIB 在 WebView2 里常不暴露 File），
 *  读位图 → 拷进 assets/pasted → 插图块。纯文字/富文本粘贴不兜底，避免把旧位图误插进来。 */
async function onPasteImg(e: ClipboardEvent): Promise<void> {
  if (!ed.on) return
  const dt = e.clipboardData
  if (!dt) return
  const fileRe = /\.(png|jpe?g|jfif|jpe|gif|webp|bmp)$/i
  const looksImage = (f: File | undefined | null): f is File =>
    !!f && (/^image\//.test(f.type) || fileRe.test(f.name || ''))
  let file: File | null = null
  for (const it of dt.items ?? []) {
    if (it.kind === 'file') {
      const f = it.getAsFile()
      if (looksImage(f)) { file = f; break }
    }
  }
  if (!file && dt.files && dt.files.length) {
    for (const f of Array.from(dt.files)) {
      if (looksImage(f)) { file = f; break }
    }
  }
  if (file) {
    e.preventDefault()
    saveImgAndInsert(file).catch((err) => showToast('粘贴图片失败：' + String((err as Error)?.message ?? err), 'error'))
    return
  }
  // 纯文字 / 富文本粘贴：交给浏览器默认插入，不兜底剪贴板位图
  const types = new Set<string>(Array.from(dt.types ?? []))
  if (types.has('text/plain') || types.has('text/html')) return
  e.preventDefault()
  void pasteFromNativeClipboard()
}

/** 原生剪贴板读图兜底：clipboard_read_image（DIB/PNG 流）→ 拷进 pasted → 插图块。
 *  焦点不在可编辑区、WebView2 不派发 paste 事件时，由 onDocKey 的 Ctrl+V 直接调这条。 */
async function pasteFromNativeClipboard(): Promise<void> {
  try {
    const r = await invoke<{ path?: string }>('clipboard_read_image')
    if (!r?.path || !ed.on) return
    const abs = await invoke<string>('copy_image_to_pasted', { path: r.path })
    if (!ed.on) return
    insertImgBlock(abs)
  } catch (err) {
    showToast('粘贴图片失败：' + String((err as Error)?.message ?? err), 'error')
  }
}

/** 6.3 fToolAct('shape')：插入形状块（矩形；拖它改位置、拉边改大小）。 */
function addShape(): void {
  if (!ed.on) return
  edPushHist()
  ed.blocks.push({ type: 'shape', shape: 'rect', x: 35, y: 35, w: 30, h: 12, color: '#ffffff', opacity: 0.45 })
  ed.sel = ed.blocks.length - 1
  ed.editing = -1
  edTouch()
  showToast('已插入形状：拖它改位置、拉边改大小', 'info')
}

// ---------- 块右键菜单（6.3 fbCtx）+ 整块复制 / 剪切 / 粘贴 ----------

const ctx = reactive({ on: false, x: 0, y: 0, graphic: false })
let ctxTarget = -1
let fBlockClip: EdBlock | null = null
let clipFallback = ''

async function clipWrite(text: string): Promise<void> {
  clipFallback = text
  try { await navigator.clipboard.writeText(text) } catch { /* 没权限时只留内存兜底 */ }
}
async function clipRead(): Promise<string> {
  try {
    const t = await navigator.clipboard.readText()
    if (t) return t
  } catch { /* 落到内存兜底 */ }
  return clipFallback
}

function hideCtx(): void {
  ctx.on = false
  ctxTarget = -1
}

function onCtx(i: number, e: MouseEvent): void {
  e.preventDefault()
  e.stopPropagation()
  const b = ed.blocks[i]
  if (!b) return
  const graphic = b.type === 'img' || b.type === 'shape'
  if (ed.editing >= 0 && ed.editing !== i) commitEditing(ed.editing)
  edSelect(i)
  ctxTarget = i
  if (!graphic && ed.editing !== i) {
    edStartEdit(i)
    void nextTick(() => focusEditing(i))
  }
  ctx.graphic = graphic
  const w = 236
  const h = graphic ? 76 : 214
  let x = e.clientX
  let y = e.clientY
  if (x + w + 8 > window.innerWidth) x = Math.max(8, window.innerWidth - w - 8)
  if (y + h + 8 > window.innerHeight) y = Math.max(8, window.innerHeight - h - 8)
  ctx.x = x
  ctx.y = y
  ctx.on = true
}

function blockCopy(cut: boolean): void {
  const b = sb.value
  if (ed.sel < 0 || !b) { showToast('先点一下要复制的块', 'info'); return }
  edPushHist()
  fBlockClip = cloneBlocks(b)
  void clipWrite('[投屏块] ' + String(b.text || b.type || ''))
  if (cut) {
    ed.blocks.splice(ed.sel, 1)
    if (ed.sel >= ed.blocks.length) ed.sel = ed.blocks.length - 1
    ed.editing = -1
  }
  edTouch()
  showToast(cut ? '已剪切这个块，可到别的页粘贴' : '已复制这个块，可到别的页粘贴', 'info')
}
function blockPaste(): void {
  if (!fBlockClip) { showToast('还没复制过块', 'info'); return }
  edPushHist()
  const c = cloneBlocks(fBlockClip)
  const w = Math.max(2, num(c.w, 20))
  const h = Math.max(2, num(c.h, 10))
  c.x = +(Math.max(0, Math.min(100 - w, num(c.x, 0) + 3))).toFixed(2)
  c.y = +(Math.max(0, Math.min(100 - h, num(c.y, 0) + 3))).toFixed(2)
  ed.blocks.push(c)
  ed.sel = ed.blocks.length - 1
  ed.editing = -1
  edTouch()
  showToast('已粘贴到本页', 'info')
}

// ---------- V1-2：删块 / 复制块 / 下划线 / 方向键微调（6.3 fToolAct del / dup / underline / 方向键） ----------

function blockName(b: EdBlock): string {
  if (b.type === 'img') return '图片'
  if (b.type === 'shape') return '形状'
  if (b.type === 'clock') return '时钟'
  if (b.type === 'timer') return '计时器'
  return '文字「' + (String(b.text || '').replace(/\s+/g, ' ').trim().slice(0, 12) || '空') + '」'
}
async function deleteBlock(): Promise<void> {
  const b = sb.value
  if (ed.sel < 0 || !b) { showToast('先点一下要删的块', 'info'); return }
  if (ed.blocks.length <= 1) { showToast('最后一块留着，不然这一页就空了', 'info'); return }
  const dname = blockName(b)
  const ok = await askConfirm('删除这一块', `删除这一块${dname}？\n\n删掉后按 Ctrl+Z 还能撤销。`, '删除')
  if (!ok) return
  edPushHist()
  ed.blocks.splice(ed.sel, 1)
  if (ed.sel >= ed.blocks.length) ed.sel = ed.blocks.length - 1
  ed.editing = -1
  edTouch()
  showToast('已删除' + dname + '（Ctrl+Z 可撤销）', 'info')
}
function duplicateBlock(): void {
  const b = sb.value
  if (ed.sel < 0 || !b) { showToast('先点一下要复制的块', 'info'); return }
  edPushHist()
  const c = cloneBlocks(b)
  c.y = Math.max(0, Math.min(96, num(c.y, 0) + 4))
  ed.blocks.push(c)
  ed.sel = ed.blocks.length - 1
  ed.editing = -1
  edTouch()
  showToast('已复制一块，可拖动挪位置', 'info')
}
function nudgeBlock(k: string): void {
  const b = sb.value
  if (ed.sel < 0 || !b) return
  edPushHist()
  const step = 1
  if (k === 'ArrowLeft') b.x = Math.max(0, num(b.x, 0) - step)
  if (k === 'ArrowRight') b.x = Math.min(100 - num(b.w, 20), num(b.x, 0) + step)
  if (k === 'ArrowUp') b.y = Math.max(0, num(b.y, 0) - step)
  if (k === 'ArrowDown') b.y = Math.min(96, num(b.y, 0) + step)
  edTouch()
}

async function ctxAct(act: string): Promise<void> {
  hideCtx()
  if (act === 'block-copy') { blockCopy(false); return }
  if (act === 'block-paste') { blockPaste(); return }
  const i = ed.editing >= 0 ? ed.editing : ctxTarget >= 0 ? ctxTarget : ed.sel
  const el = fbEls[i]
  if (!el) return
  el.focus()
  const sel = window.getSelection()
  const hasSel = !!(sel && sel.rangeCount && String(sel).length > 0 && (sel.anchorNode === el || el.contains(sel.anchorNode)))
  try {
    if (act === 'all') {
      const r = document.createRange()
      r.selectNodeContents(el)
      sel?.removeAllRanges()
      sel?.addRange(r)
      return
    }
    if (act === 'copy') {
      const txt = hasSel && sel ? String(sel) : String(el.innerText || '')
      void clipWrite(txt)
      showToast(hasSel ? '已复制选中的字' : '已复制整块文字', 'info')
      return
    }
    if (act === 'cut') {
      if (!hasSel || !sel) { showToast('先拖选要剪掉的几个字', 'info'); return }
      void clipWrite(String(sel))
      const rg = sel.getRangeAt(0)
      rg.deleteContents()
      rg.collapse(true)
      sel.removeAllRanges()
      sel.addRange(rg)
      showToast('已剪切', 'info')
      return
    }
    if (act === 'paste') {
      const t = await clipRead()
      if (!t) { showToast('剪贴板是空的', 'info'); return }
      el.focus()
      const s0 = window.getSelection()
      if (!s0) return
      if (!s0.rangeCount || !(s0.anchorNode === el || el.contains(s0.anchorNode))) {
        const rr = document.createRange()
        rr.selectNodeContents(el)
        rr.collapse(false)
        s0.removeAllRanges()
        s0.addRange(rr)
      }
      let ok = false
      try { ok = document.execCommand('insertText', false, t) } catch { ok = false }
      if (!ok) {
        const keep = s0.rangeCount ? s0.getRangeAt(0) : null
        if (keep && (keep.startContainer === el || el.contains(keep.startContainer))) {
          keep.deleteContents()
          const tn = document.createTextNode(t)
          keep.insertNode(tn)
          keep.setStartAfter(tn)
          keep.collapse(true)
          s0.removeAllRanges()
          s0.addRange(keep)
        } else {
          el.textContent = (el.textContent || '') + t
        }
      }
    }
  } catch {
    showToast('操作失败，请用快捷键', 'info')
  }
}

// ---------- 左栏「当前文字」 ----------

const taCanEdit = computed(() => isEditableTextBlock(sb.value))
const taValue = computed(() => {
  const b = sb.value
  return isEditableTextBlock(b) ? String(b?.text ?? '') : ''
})
function onTaInput(e: Event): void {
  const v = (e.target as HTMLTextAreaElement).value
  const b = sb.value
  if (ed.sel >= 0 && isEditableTextBlock(b)) edSetBlockText(ed.sel, v)
}

// ---------- 生命周期 / 跟随 core 状态 ----------

watch(
  () => [ed.sel, ed.editing, ed.blocks.length, curPage.value, store.ui.revision, store.ui.pageCount] as const,
  async () => {
    await nextTick()
    refreshSelBox()
  },
  { immediate: true },
)

// 块内容/样式变了（字号、行距、文字多行、阴影…）→ 选中框跟着量一次
watch(
  () => ed.blocks.map((b) => [b.x, b.y, b.w, b.h, b.fs, b.lh, b.font, b.bold, b.italic, b.rotate, b.shX, b.shY, b.shB, b.shA, b.strokeW, b.stroke, b.shadow, b.align, Array.isArray(b.aligns) ? b.aligns.join('/') : '', String(b.text ?? '').length].join(',')).join('|'),
  async () => {
    await nextTick()
    refreshSelBox()
  },
)

watch(
  () => store.ui.pageIndex,
  async () => {
    if (ed.on) await edReloadForPage()
  },
)
watch(
  () => store.ui.itemIndex,
  async () => {
    if (ed.on) await edReloadForPage()
  },
)

function goProj(): void {
  void toggleProjection()
}

function onDocDown(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  if (ctx.on && !t?.closest?.('#fbCtx')) hideCtx()
  if (cpop.on && !t?.closest?.('#cpop') && !t?.closest?.('[data-csw]')) cpopClose()
}
function onDocKey(e: KeyboardEvent): void {
  const k = e.key
  const lk = k.toLowerCase()
  // 快捷键：Ctrl+Z 撤销 / Ctrl+B 粗体 / Ctrl+I 斜体 / Ctrl+U 下划线（6.3 排版键盘）
  if (e.ctrlKey || e.metaKey) {
    if (lk === 'z') { e.preventDefault(); e.stopPropagation(); void edUndo(); return }
    if (lk === 'b') { e.preventDefault(); e.stopPropagation(); toggleBold(); return }
    if (lk === 'i') { e.preventDefault(); e.stopPropagation(); toggleItalic(); return }
    if (lk === 'u') { e.preventDefault(); e.stopPropagation(); toggleUnderline(); return }
    // Ctrl+V：焦点在输入框/可编辑区时交浏览器默认（onPasteImg 走文字/图片链路，不破坏纯文字粘贴）；
    // 焦点不在可编辑元素时 WebView2 常不派发 paste 事件，这里直接走原生剪贴板读图兜底。
    if (lk === 'v') {
      const t = e.target as HTMLElement | null
      const inEditable = !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)
      if (!inEditable) {
        e.preventDefault()
        void pasteFromNativeClipboard()
      }
      return
    }
    return
  }
  if (k === 'Escape') {
    if (ctx.on) { hideCtx(); return }
    if (cpop.on) { cpopClose(); return }
    return
  }
  // 改字态里 Delete/Backspace/方向键交给浏览器自己处理（删字、移动光标）
  if (ed.editing >= 0) return
  if (k === 'Delete' || k === 'Backspace') {
    e.preventDefault()
    void deleteBlock()
    return
  }
  if (k.startsWith('Arrow')) {
    e.preventDefault()
    nudgeBlock(k)
  }
}

onMounted(() => {
  document.body.classList.add('editdesk')
  document.body.classList.add('fedit')
  window.addEventListener('resize', refreshSelBox)
  document.addEventListener('mousedown', onDocDown)
  document.addEventListener('keydown', onDocKey)
  document.addEventListener('selectionchange', onSelChange)
  window.addEventListener('paste', onPasteImg)
  void nextTick(refreshSelBox)
})
onBeforeUnmount(() => {
  document.body.classList.remove('editdesk')
  document.body.classList.remove('fedit')
  window.removeEventListener('resize', refreshSelBox)
  document.removeEventListener('mousedown', onDocDown)
  document.removeEventListener('keydown', onDocKey)
  document.removeEventListener('selectionchange', onSelChange)
  window.removeEventListener('paste', onPasteImg)
  window.clearInterval(tickTimer)
  tickTimer = undefined
})
</script>

<template>
  <div class="edesk on" id="editDesk">
    <div class="edesk-head" id="edeskHead">
      <button class="edesk-exit" id="edeskExit" title="退出编辑工作台" @click="exitEditDesk">× 退出</button>
      <b id="edeskTitle">{{ title }}</b>
      <span class="edesk-sub" id="edeskSub">{{ sub }}</span>
      <div class="edesk-nav" id="edeskNav">
        <div class="jytool" id="jyTool">
          <button data-jy="text" title="插入一个文字块" @click="edAddTextBlock">文字</button>
          <button data-jy="shape" title="插入形状（矩形 / 圆形 / 线条）" @click="addShape">形状</button>
          <button data-jy="songs" title="打开诗歌本" @click="openPanel('songbook')">诗歌本</button>
          <button data-jy="bible" title="打开圣经" @click="openPanel('bible')">圣经</button>
          <button data-jy="bg" title="换背景 / 素材" @click="openBg(-1)">背景</button>
          <button data-jy="img" title="插入图片（也可以从别处复制图片 Ctrl+V 粘贴）" @click="pickImgFile">图片</button>
          <button data-jy="comp" title="时间 / 歌名 / 歌词 / 经文 / 通知" @click="openCompPanel">组件</button>
        </div>
      </div>
      <button id="edeskProj" title="打开/关闭投影（F1）" @click="goProj">{{ displayIsOpen() ? '关闭投影 Esc' : '打开投影 F1' }}</button>
    </div>
    <div class="edesk-body">
      <aside class="edesk-rail">
        <div class="edesk-rail-h">
          <b>可编辑页面</b><span id="edeskPageCount">{{ pageCount }} 页</span>
          <button id="edeskAddPage" title="给当前节目加一页" @click="edAddPage">＋ 添加</button>
        </div>
        <div class="edesk-textbar" id="edeskTextbar">
          <label for="edeskText">当前文字</label>
          <textarea id="edeskText" rows="2" :placeholder="taCanEdit ? '可直接输入当前字块 / 当前页文字；画布里双击也能改' : '当前没有可改字的文字块：先在画布选中文字，或用上方「文字」插入一个'" :disabled="!taCanEdit" :title="taCanEdit ? '' : '图片/形状/时钟/计时块不能改字'" :value="taValue" @input="onTaInput"></textarea>
        </div>
        <div id="edeskPages">
          <div class="pgrid pagegrid" id="pageGrid">
            <div v-for="i in pages" :key="i" class="pgcard" :class="{ on: i === curPage }" :data-pi="i" @click="edGotoPage(i)">
              <div class="pgstage">
                <img class="pgimg" :src="thumbSrc(i)" loading="lazy" alt="">
                <div class="pgdim" style="opacity: 0"></div>
              </div>
            </div>
          </div>
        </div>
      </aside>
      <section class="edesk-right">
        <div class="edesk-grid">
          <section class="edesk-mod">
            <div class="edesk-slot" id="edeskBlockSlot">
              <div class="feditbar" id="feditbar" @mousedown="onBarDown">
                <div class="fbar-row">
                  <b>编辑</b>
                  <span class="fhint">拖选任意几个字，A− / A＋ / 颜色只改选中的字</span>
                  <select id="fFont" title="这块字的字体" :value="curFont" @change="onFont">
                    <option v-for="f in fontOpts" :key="f.v" :value="f.v">{{ f.t }}</option>
                  </select>
                  <button data-f="fs-" title="字号小一点" @click="bumpFs(-0.3)">A−</button>
                  <input id="fSize" type="number" title="字号（cqw，跟屏宽缩放）" min="1.2" max="15" step="0.1" :value="curFs" @change="onFsInput">
                  <button data-f="fs+" title="字号大一点" @click="bumpFs(0.3)">A＋</button>
                  <span class="cwrap">
                    <button type="button" class="csw" data-csw="fColor" title="这块字的颜色（点开色板）" @click="cpopOpen('fColor', $event)"><i id="fColorSw" :style="{ background: curColor }"></i></button>
                    <input id="fColor" ref="colorInput" type="color" class="chide" :value="curColor" @input="onColor">
                  </span>
                  <button data-f="bold" :class="{ on: curBold }" title="粗体开关" @click="toggleBold">B</button>
                  <button data-f="italic" :class="{ on: curItalic }" title="斜体开关（Ctrl+I）" @click="toggleItalic"><i>I</i></button>
                  <button data-f="underline" :class="{ on: curUnderline }" title="下划线开关（Ctrl+U）" @click="toggleUnderline">U</button>
                  <button data-f="lh-" title="行距缩小" @click="bumpLh(-0.12)">↕−</button>
                  <button data-f="lh+" title="行距放大" @click="bumpLh(0.12)">↕＋</button>
                  <button data-f="alL" :class="{ on: curAlign === 'left' }" title="横向靠左（整块）；先在下拉里选「第 N 行」可只改那一行" @click="actAlign('left')">左</button>
                  <button data-f="alC" :class="{ on: curAlign === 'center' }" title="横向居中（整块）；只改左右，不改上下" @click="actAlign('center')">中</button>
                  <button data-f="alR" :class="{ on: curAlign === 'right' }" title="横向靠右（整块）；只改左右，不改上下" @click="actAlign('right')">右</button>
                  <select id="fLineSel" v-model.number="lineSel" title="横向对齐（整块还是单行）：选「整块对齐」→ 点左/中/右改这一块所有行；选「第 N 行」→ 只改那一行。竖向位置不在这里，用下面的「位置」滑块">
                    <option :value="-1">整块对齐</option>
                    <option v-for="(_, i) in selLineCount" :key="i" :value="i">第{{ i + 1 }}行</option>
                  </select>
                  <button data-f="add" title="再加一块文字" @click="edAddTextBlock">＋文字</button>
                  <button data-f="img" title="插入一张图片（也可以从别处复制图片，直接 Ctrl+V 粘贴）" @click="pickImgFile">＋图片</button>
                  <button data-f="comp" title="加入时间 / 歌名 / 歌词 / 经文 / 通知组件" @click="openCompPanel">＋组件</button>
                  <button data-f="dup" title="复制这一块（在下方偏移一份）" @click="duplicateBlock">⧉复制块</button>
                  <button data-f="del" title="删除这一块（Delete；可 Ctrl+Z 撤销）" @click="deleteBlock">✕删除</button>
                  <button data-f="undo" title="撤销（Ctrl+Z）" @click="edUndo">↶撤销</button>
                </div>
                <div class="fbar-row fpos" id="fPosBar" :class="{ off: !posBlock }">
                  <i>位置</i>
                  <span class="posdirs">
                    <button type="button" class="posdir" :class="{ on: posAxis === 'y' }" data-f="posUp" id="fPosUp" title="点箭头切到上下位置并上移 1%" @click="posPick('posUp')">↑</button>
                    <button type="button" class="posdir" :class="{ on: posAxis === 'y' }" data-f="posDown" id="fPosDown" title="点箭头切到上下位置并下移 1%" @click="posPick('posDown')">↓</button>
                    <button type="button" class="posdir" :class="{ on: posAxis === 'x' }" data-f="posLeftStep" id="fPosLeftStep" title="点箭头切到左右位置并左移 1%" @click="posPick('posLeftStep')">←</button>
                    <button type="button" class="posdir" :class="{ on: posAxis === 'x' }" data-f="posRightStep" id="fPosRightStep" title="点箭头切到左右位置并右移 1%" @click="posPick('posRightStep')">→</button>
                  </span>
                  <template v-if="posAxis === 'y'">
                    <button type="button" data-f="posTop" id="fPosTop" :class="{ on: posTopOn }" title="贴画布顶（y=0）" @click="posAct('posTop')">置顶</button>
                    <button type="button" data-f="posMid" id="fPosMid" :class="{ on: posMidOn }" title="竖向居中（按这块自己的高度算）" @click="posAct('posMid')">居中</button>
                    <input type="range" id="fY" min="0" :max="+posMaxY.toFixed(1)" step="0.5" :value="+curY.toFixed(1)" :disabled="!posBlock" title="上下位置（%）" @input="onYRange" @change="onYChange">
                    <b id="fYv">{{ posYLabel }}</b>
                  </template>
                  <template v-else>
                    <button type="button" data-f="posLeft" id="fPosLeft" :class="{ on: posLeftOn }" title="贴画布左边（x=0）" @click="posAct('posLeft')">靠左</button>
                    <button type="button" data-f="posCenter" id="fPosCenter" :class="{ on: posCenterOn }" title="横向居中（按这块自己的宽度算）" @click="posAct('posCenter')">居中</button>
                    <button type="button" data-f="posRight" id="fPosRight" :class="{ on: posRightOn }" title="贴画布右边" @click="posAct('posRight')">靠右</button>
                    <input type="range" id="fX" min="0" :max="+posMaxX.toFixed(1)" step="0.5" :value="+curX.toFixed(1)" :disabled="!posBlock" title="左右位置（%）" @input="onXRange" @change="onXChange">
                    <b id="fXv">{{ posXLabel }}</b>
                  </template>
                  <div class="fpos-extra">
                    <button type="button" class="edesk-exit edesk-exit-inline" id="edeskSaveExit" title="保存所有改动并退出编辑工作台" @click="saveAndExitEdit">保存退出</button>
                    <button type="button" class="edesk-exit edesk-exit-inline" id="edeskDiscardExit" title="不保存本次改动，恢复上次保存并退出" @click="discardAndExitEdit">不保存退出</button>
                    <div class="fpanel" id="shPresets">
                      <span class="lbl">预设</span>
                      <button v-for="(z, i) in SH_PRESETS" :key="i" type="button" class="shp" :class="{ on: shadowPreset === i }" :data-sp="i" :title="z.name" @click="applyShadowPreset(i)">
                        <span class="s" :style="presetStyle(z.css)">Aa</span><em>{{ z.name }}</em>
                      </button>
                    </div>
                  </div>
                </div>
                <div class="fx-panels" id="fxPanels">
                <div class="fpanel" id="shPanel">
                  <span class="fpn">阴影</span>
                  <button type="button" class="fxsw" data-fx="shadow" :class="{ on: shOn }" :title="shOn ? '阴影已开，点一下关掉' : '阴影已关，点一下打开'" @click="toggleFx('shadow')">{{ shOn ? '开' : '关' }}</button>
                  <span class="fsw">颜色<span class="cwrap"><button type="button" class="csw" data-csw="shColor" title="阴影颜色（点开色板）" @click="cpopOpen('shColor', $event)"><i id="shColorSw" :style="{ background: shVals.shColor }"></i></button><input type="color" id="shColor" class="chide" :value="shVals.shColor" @input="onFxInput('shColor', $event)"></span></span>
                  <label class="fl"><span>水平</span><input type="range" id="spX" min="-50" max="50" step="1" :value="shVals.shX" @input="onFxInput('shX', $event)"><b id="spXv">{{ shVals.shX }}</b></label>
                  <label class="fl"><span>垂直</span><input type="range" id="spY" min="-50" max="50" step="1" :value="shVals.shY" @input="onFxInput('shY', $event)"><b id="spYv">{{ shVals.shY }}</b></label>
                  <label class="fl"><span>模糊</span><input type="range" id="spB" min="0" max="100" step="1" :value="shVals.shB" @input="onFxInput('shB', $event)"><b id="spBv">{{ shVals.shB }}</b></label>
                  <label class="fl"><span>不透明度</span><input type="range" id="spA" min="0" max="100" step="1" :value="shVals.shA" @input="onFxInput('shA', $event)"><b id="spAv">{{ shVals.shA }}</b></label>
                </div>
                  <div class="fpanel" id="stPanel">
                    <span class="fpn">描边</span>
                    <button type="button" class="fxsw" data-fx="stroke" :class="{ on: stOn }" :title="stOn ? '描边已开，点一下关掉' : '描边已关，点一下打开'" @click="toggleFx('stroke')">{{ stOn ? '开' : '关' }}</button>
                    <span class="fsw">颜色<span class="cwrap"><button type="button" class="csw" data-csw="stColor" title="描边颜色（点开色板）" @click="cpopOpen('stColor', $event)"><i id="stColorSw" :style="{ background: stColorVal }"></i></button><input type="color" id="stColor" class="chide" :value="stColorVal" @input="onFxInput('stColor', $event)"></span></span>
                    <label class="fl"><span>宽度</span><input type="range" id="stW" min="0" max="20" step="1" :value="stWVal" @input="onFxInput('stW', $event)"><b id="stWv">{{ stWVal }}</b></label>
                  </div>
                </div>
                <div v-if="sb && sb.type === 'timer'" class="fbar-row ftimer-row">
                  <b>计时器</b><span class="fhint">倒计时秒数</span>
                  <input id="fTimerSecs" ref="fTimerSecs" type="number" min="1" max="7200" step="1" :value="Math.round(num(sb.timerSecs, 600))" @change="applyTimer" @keydown.enter.prevent="applyTimer">
                  <button type="button" id="fTimerApply" title="按这个秒数重新开始倒计时" @click="applyTimer">重新计时</button>
                </div>
              </div>
            </div>
          </section>
        </div>
        <main class="edesk-main" id="edeskMain">
          <div ref="stageEl" class="stage" id="stage">
            <img v-if="bgLayers.a" class="stage-img bg-layer" :class="{ on: bgLayers.shown === 'a' }" :data-src="bgLayers.a" :src="bgLayers.a" alt="" draggable="false" @load="onBgLayerLoad('a', $event)" @error="onBgLayerLoad('a', $event)">
            <img v-if="bgLayers.b" class="stage-img bg-layer" :class="{ on: bgLayers.shown === 'b' }" :data-src="bgLayers.b" :src="bgLayers.b" alt="" draggable="false" @load="onBgLayerLoad('b', $event)" @error="onBgLayerLoad('b', $event)">
            <div class="mask" id="maskEl" style="opacity: 0"></div>
            <div class="layer free" id="layer" style="--fsr: 9">
              <div
                v-for="(b, i) in ed.blocks"
                :key="i"
                :ref="(el) => { fbEls[i] = el as HTMLElement | null }"
                class="fb"
                :class="{ sel: i === ed.sel, editing: i === ed.editing, fbimg: b.type === 'img', fbshape: b.type === 'shape', fbmiss: b.type === 'img' && imgBroken(b, i), fbdyn: isDyn(b) }"
                :data-bi="i"
                :style="fbStyle(b)"
                :contenteditable="i === ed.editing ? 'true' : undefined"
                @mousedown.stop="onBlockDown(i, $event)"
                @dblclick.stop="onDbl(i, $event)"
                @contextmenu.prevent.stop="onCtx(i, $event)"
                @blur="onBlockBlur(i)"
                @keydown="onBlockKey(i, $event)"
              >
                <template v-if="b.type === 'img'">
                  <img v-if="!imgBroken(b, i)" :src="imgUrl(b.src)" alt="" @error="imgBad[i] = true">
                  <span v-else>图片丢失<br>{{ String(b.src || '').split(/[\\/]/).pop() || '（没选图）' }}</span>
                </template>
                <template v-else-if="isDyn(b)">
                  <div class="fbl" :style="lineStyle(b, 0)">{{ dynText(b) }}</div>
                </template>
                <template v-else-if="b.type !== 'shape'">
                  <template v-if="hasRuns(b)">
                    <div v-for="(h, li) in runsLines(b)" :key="li" class="fbl" :style="lineStyle(b, li)" v-html="h"></div>
                  </template>
                  <template v-else>
                    <div v-for="(ln, li) in linesOf(b)" :key="li" class="fbl" :style="lineStyle(b, li)">{{ ln }}</div>
                  </template>
                </template>
              </div>
            </div>
            <div id="fed" class="on" @mousedown="onFedDown">
              <div class="fsel" id="fsel" :class="{ on: selRect.on }" :style="selBoxStyle">
                <i class="fh" data-h="nw"></i><i class="fh" data-h="n"></i><i class="fh" data-h="ne"></i>
                <i class="fh" data-h="w"></i><i class="fh" data-h="e"></i>
                <i class="fh" data-h="sw"></i><i class="fh" data-h="s"></i><i class="fh" data-h="se"></i>
              </div>
              <div class="fgv" id="fgv" :style="{ left: (guide.v ?? 0) + '%', display: guide.v != null ? 'block' : 'none' }"></div>
              <div class="fgh" id="fgh" :style="{ top: (guide.h ?? 0) + '%', display: guide.h != null ? 'block' : 'none' }"></div>
            </div>
          </div>
        </main>
      </section>
    </div>
    <div class="comp-mask" id="compPanel" :class="{ on: compOn }" @click.self="closeCompPanel">
      <div class="comp-box">
        <div class="comp-hd"><b>添加组件</b><button id="compClose" @click="closeCompPanel">关闭</button></div>
        <div class="comp-grid">
          <button data-comp="clock" @click="addComponent('clock')"><i>09:10:01</i><span>时间组件</span></button>
          <button data-comp="timer" @click="addComponent('timer')"><i>10:00</i><span>计时器</span></button>
          <button data-comp="songTitle" @click="addComponent('songTitle')"><i>诗歌歌名</i><span>当前歌名</span></button>
          <button data-comp="songLyrics" @click="addComponent('songLyrics')"><i>诗歌歌词</i><span>当前歌词</span></button>
          <button data-comp="verse" @click="addComponent('verse')"><i>圣经经文</i><span>当前经文</span></button>
          <button data-comp="bibleChapter" @click="addComponent('bibleChapter')"><i>圣经章节显示</i><span>当前章节</span></button>
          <button data-comp="notice" @click="addComponent('notice')"><i>通知信息</i><span>静态通知</span></button>
        </div>
      </div>
    </div>
    <div v-if="ctx.on" id="fbCtx" class="fbctx" :style="{ display: 'block', left: ctx.x + 'px', top: ctx.y + 'px' }" @mousedown.prevent.stop @click.stop>
      <button type="button" data-c="block-copy" @click="ctxAct('block-copy')">复制这块（文字 / 图片 / 形状）</button>
      <button type="button" data-c="block-paste" @click="ctxAct('block-paste')">粘贴为新块</button>
      <button v-show="!ctx.graphic" type="button" data-c="cut" @click="ctxAct('cut')">剪切选中的字</button>
      <button v-show="!ctx.graphic" type="button" data-c="copy" @click="ctxAct('copy')">复制选中的字</button>
      <button v-show="!ctx.graphic" type="button" data-c="paste" @click="ctxAct('paste')">粘贴文字</button>
      <button v-show="!ctx.graphic" type="button" data-c="all" @click="ctxAct('all')">全选这块字</button>
    </div>
    <div v-if="cpop.on" id="cpop" class="cpop" :style="{ display: 'block', left: cpop.x + 'px', top: cpop.y + 'px' }" @mousedown.prevent.stop>
      <div class="cpop-t"><span>选取文字颜色</span><button type="button" class="cpop-x" data-cpop-x="1" title="关闭" @click="cpopClose">×</button></div>
      <div class="cpop-grid" id="cpopGrid">
        <i v-for="(c, i) in cpopGrid" :key="i" :data-c="c" :title="c" :class="{ on: c === cpop.cur }" :style="{ background: c }" @click="cpopApply(c)"></i>
      </div>
      <div class="cpop-sep"></div>
      <div class="cpop-lab">使用 RGB 值（可输入）</div>
      <div class="cpop-rgb">
        <input v-model="cpop.hex" type="text" id="cpopHex" placeholder="#FFFFFF" spellcheck="false">
        <input v-model="cpop.r" type="number" id="cpopR" min="0" max="255" placeholder="R">
        <input v-model="cpop.g" type="number" id="cpopG" min="0" max="255" placeholder="G">
        <input v-model="cpop.b" type="number" id="cpopB" min="0" max="255" placeholder="B">
        <button type="button" id="cpopUse" @click="cpopUse">使用</button>
      </div>
      <div class="cpop-sep"></div>
      <div class="cpop-lab">最近使用</div>
      <div class="cpop-recent" id="cpopRecent">
        <template v-if="cpopRecent.length"><i v-for="(c, i) in cpopRecent" :key="i" :data-c="c" :title="c" :style="{ background: c }" @click="cpopApply(c)"></i></template>
        <span v-else class="none">选过的颜色会留在这一行</span>
      </div>
    </div>
  </div>
</template>