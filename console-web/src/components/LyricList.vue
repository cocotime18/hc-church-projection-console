<script setup lang="ts">
// 中栏歌词/段落列表（6.3 `#secList .sec`：`.idx` + `.tx[contenteditable]` + 歌曲行 `.no-in.songno`）
// W4：单击行 → nav.goto 到该页；直接点进 `.tx` 改字，失焦即提交（item.setText，多行 \n）；歌名页/媒体页不可编辑。
// 6.3 同款：歌曲每行右侧留一个空白小方框 `.no-in.songno`，可填数字/备注，Alt+数字直达该页。
// P0-1（2026-12-28，照搬 6.3 03-lyrics-p4 / 03-lyrics-p3 / 02-schedule addBlankAfter）：
//   双击 Enter 在光标处拆成两页；行首 Backspace 并到上一页；整行为空/全选 Backspace/Delete 删除此段；
//   右键：下面加空白段/行、复制本段、粘贴（诗歌新开一段不覆盖原段）、删除此段；Tab/Shift+Tab 换行、Esc 失焦。
import { computed, nextTick } from 'vue'
import {
  clipReadText,
  clipWriteText,
  gotoNav,
  itemSecOp,
  itemSetText,
  openCtx,
  openPanel,
  pageLabelSet,
  showToast,
  store,
} from '../stores/console'
import { itemPages } from '../lib/pages'
import { tplKindOf } from '../lib/tplKind'
import {
  doubleEnterSplit,
  isWholeSelection,
  normalizeEditText,
  resolveLyricKey,
  splitAtCaret,
} from '../lib/lyricKeys'
import type { PlanItem } from '../ipc/types'
import { saveFavorite } from '../lib/favorites'

const pages = computed(() => itemPages(store.plan, store.ui))
const cur = computed(() => store.ui.pageIndex)
const curItem = computed<PlanItem | undefined>(() => store.plan?.items?.[store.ui.itemIndex])
const isSong = computed(() => tplKindOf(curItem.value) === 'song')

function kindOf(): string {
  return String(curItem.value?.type ?? 'text')
}
function editable(i: number): boolean {
  const it = curItem.value
  const kind = String(it?.type ?? 'text')
  if (kind === 'poem') return i > 0
  return kind === 'text' || kind === 'bible'
}

/** 歌曲页右侧标记框：诗歌歌名页（第 0 页）不标，其余歌曲页都有（和 6.3 一致）。 */
function haveLabelCell(i: number): boolean {
  if (!isSong.value) return false
  const kind = String(curItem.value?.type ?? '')
  if (kind === 'poem') return i > 0
  return true
}

function labelOf(i: number): string {
  const it = curItem.value as unknown as Record<string, unknown> | undefined
  if (!it) return ''
  const labels = Array.isArray(it.lineLabels) ? (it.lineLabels as unknown[]) : []
  const raw = labels[i]
  if (raw != null && String(raw).trim() !== '') return String(raw)
  if (String(it.type ?? '') === 'poem' && i >= 1) {
    const secs = it.sections as { label?: unknown }[] | undefined
    return String(secs?.[i - 1]?.label ?? '')
  }
  return ''
}

function onLabelInput(i: number, e: Event): void {
  const el = e.target as HTMLInputElement | null
  const v = String(el?.value ?? '').trim().slice(0, 20)
  void pageLabelSet(store.ui.itemIndex, i, v)
}

function onLabelFocus(i: number): void {
  if (store.ui.pageIndex !== i) void gotoNav(store.ui.itemIndex, i)
}

function blurEl(e: Event): void {
  const el = e.target as HTMLElement | null
  if (el && typeof el.blur === 'function') el.blur()
}

// 行级操作（拆/并/删/加）会让行下标与 DOM 重排：操作期间旧行失焦产生的 blur 提交必须忽略，
// 否则拆页后旧 DOM 的整段文字会把刚拆好的上一页覆盖回去（经文“拆成两页”还会重复一段）。
let secOpBusy = false

async function commit(i: number, e: FocusEvent): Promise<void> {
  const el = e.target as HTMLElement
  if (secOpBusy || !el.isConnected || rowEl(i) !== el) return
  const text = normalizeEditText(el.innerText)
  const orig = (pages.value[i]?.lines ?? []).join('\n')
  if (text === orig) return
  const ok = await itemSetText(store.ui.itemIndex, i, text)
  if (!ok) el.innerText = orig
}

// ---------- P0-1 行级操作 ----------
const lastEnter = { page: -1, at: 0 }

function rowEl(i: number): HTMLElement | null {
  return document.querySelector<HTMLElement>(`#secList .sec[data-i="${i}"] .tx`)
}

/** 当前 DOM 正文（contenteditable 里是纯文字节点，字面量 \n 即换行；规整掉 \r）。 */
function rawTextOf(el: HTMLElement): string {
  return String(el.textContent ?? '').replace(/\r/g, '')
}

/** 选区相对当前行正文的起止下标（用 Range 前缀长度量）。 */
function selOffsets(el: HTMLElement): { start: number; end: number } {
  try {
    const sel = window.getSelection()
    if (!sel || !sel.rangeCount) return { start: 0, end: 0 }
    const r = sel.getRangeAt(0)
    if (!el.contains(r.startContainer) || !el.contains(r.endContainer)) return { start: 0, end: 0 }
    const pre = document.createRange()
    pre.selectNodeContents(el)
    pre.setEnd(r.startContainer, r.startOffset)
    const start = pre.toString().length
    const pre2 = document.createRange()
    pre2.selectNodeContents(el)
    pre2.setEnd(r.endContainer, r.endOffset)
    const end = pre2.toString().length
    return { start: Math.min(start, end), end: Math.max(start, end) }
  } catch {
    return { start: 0, end: 0 }
  }
}

/** 在光标处插入字面量换行（不让浏览器插 <div>/<br>，保证正文模型始终是带 \n 的纯文本）。 */
function insertNewlineAtCaret(el: HTMLElement): void {
  const sel = window.getSelection()
  if (!sel || !sel.rangeCount) return
  const r = sel.getRangeAt(0)
  if (!el.contains(r.startContainer)) return
  r.deleteContents()
  const node = document.createTextNode('\n')
  r.insertNode(node)
  r.setStartAfter(node)
  r.collapse(true)
  sel.removeAllRanges()
  sel.addRange(r)
}

async function doSecOp(i: number, op: 'addBlank' | 'delete' | 'split' | 'merge' | 'paste', opts: { text?: string; after?: string } = {}): Promise<boolean> {
  secOpBusy = true
  try {
    const ok = await itemSecOp(store.ui.itemIndex, i, op, opts)
    if (!ok) return false
    if (op === 'addBlank') showToast(kindOf() === 'poem' ? '已在下面加一段空白内容' : '已在下面加一行空白内容', 'info')
    else if (op === 'delete') showToast('已删除这一段', 'info')
    else if (op === 'split') showToast((opts.after ?? '') ? '已在光标处拆成两页' : '已在后面新建一页空白页', 'info')
    else if (op === 'merge') showToast('已并到上一页', 'info')
    else showToast(kindOf() === 'poem' ? '已粘到下面新开的一段（原段落没动）' : '已粘贴到这一段', 'info')
    await nextTick()
    if (op === 'addBlank' || op === 'split' || op === 'paste' || op === 'merge') {
      rowEl(store.ui.pageIndex)?.focus()
    }
    return true
  } finally {
    secOpBusy = false
  }
}

function focusAdjacent(i: number, dir: 1 | -1): void {
  const target = rowEl(i + dir)
  if (target) target.focus()
}

async function onRowKeydown(i: number, e: KeyboardEvent): Promise<void> {
  if (e.isComposing) return
  const el = e.currentTarget as HTMLElement
  const raw = rawTextOf(el)
  const off = selOffsets(el)
  const text = normalizeEditText(raw)
  const { start, end } = off
  const action = resolveLyricKey({
    key: e.key,
    ctrlKey: e.ctrlKey,
    metaKey: e.metaKey,
    shiftKey: e.shiftKey,
    altKey: e.altKey,
    page: i,
    kind: kindOf(),
    text,
    selStart: Math.min(start, text.length),
    selEnd: Math.min(end, text.length),
    lastEnterAt: lastEnter.page === i ? lastEnter.at : 0,
    now: Date.now(),
  })
  if (!action) return
  if (action === 'blur') {
    e.preventDefault()
    el.blur()
    return
  }
  if (action === 'nextRow' || action === 'prevRow') {
    e.preventDefault()
    focusAdjacent(i, action === 'nextRow' ? 1 : -1)
    return
  }
  if (action === 'newline') {
    e.preventDefault()
    insertNewlineAtCaret(el)
    lastEnter.page = i
    lastEnter.at = Date.now()
    return
  }
  if (action === 'split') {
    e.preventDefault()
    const rawOff = selOffsets(el)
    const parts = splitAtCaret(raw, Math.min(rawOff.end, raw.length))
    const split = doubleEnterSplit(parts.before, parts.after)
    lastEnter.page = -1
    lastEnter.at = 0
    // 未选文字的整行选区：splitAtCaret 已按 end 切；有选区时丢弃选区内容（与浏览器行为近似）。
    await doSecOp(i, 'split', { text: split.before, after: split.after })
    return
  }
  if (action === 'mergePrev') {
    e.preventDefault()
    lastEnter.page = -1
    lastEnter.at = 0
    await doSecOp(i, 'merge', { text })
    return
  }
  if (action === 'deleteSection') {
    e.preventDefault()
    lastEnter.page = -1
    lastEnter.at = 0
    // 双击/全选后整段误删保护同 6.3：只在整行空 / 整行全选时触发（resolveLyricKey 已判定）。
    if (!isWholeSelection(text, start, end)) return
    await doSecOp(i, 'delete')
  }
}

async function copySection(i: number): Promise<void> {
  const text = (pages.value[i]?.lines ?? []).join('\n')
  if (!text.trim()) {
    showToast('这一段没有文字', 'info')
    return
  }
  if (await clipWriteText(text)) showToast('已复制这一段', 'info')
  else showToast('复制失败', 'error')
}

async function pasteSection(i: number): Promise<void> {
  const text = await clipReadText()
  if (!text) {
    showToast('剪贴板是空的', 'info')
    return
  }
  await doSecOp(i, 'paste', { text })
}

function onRowCtx(e: MouseEvent, i: number): void {
  const kind = kindOf()
  if (!editable(i)) return
  const label = kind === 'poem' ? '这一段歌词' : kind === 'bible' ? '这一节经文' : '这一行文字'
  const addItem =
    kind === 'bible'
      ? { label: '＋ 添加经文（打开圣经）', run: () => openPanel('bible') }
      : {
          label: kind === 'poem' ? '＋ 在下面添加空白歌词段' : '＋ 在下面添加空白文字行',
          run: () => void doSecOp(i, 'addBlank'),
        }
  openCtx(e, [
    addItem,
    { label: `★ 收藏这一页（第 ${i + 1} 页）`, run: () => void saveFavorite({ kind: 'page', itemIndex: store.ui.itemIndex, page: i }) },
    { label: `⧉ 复制${label}`, run: () => void copySection(i) },
    { label: `⊞ 粘贴到${label}`, run: () => void pasteSection(i) },
    { sep: true, label: '' },
    { label: `✕ 删除${label}`, run: () => void doSecOp(i, 'delete') },
  ])
}
</script>

<template>
  <div class="list" id="secList">
    <div
      v-for="(pg, i) in pages"
      :key="i"
      class="sec"
      :class="{ on: i === cur, joined: !!pg.joined }"
      :data-i="i"
      @click="gotoNav(store.ui.itemIndex, i)"
      @contextmenu.prevent="onRowCtx($event, i)"
    >
      <span class="idx">{{ i + 1 }}</span>
      <div
        class="tx"
        :contenteditable="editable(i)"
        spellcheck="false"
        @blur="commit(i, $event)"
        @keydown="onRowKeydown(i, $event)"
        @keydown.ctrl.enter.prevent="blurEl"
      >{{ pg.lines.join('\n') }}</div>
      <input
        v-if="haveLabelCell(i)"
        class="no-in songno"
        :class="{ has: !!labelOf(i) }"
        type="text"
        maxlength="20"
        :value="labelOf(i)"
        title="直接填：数字（Alt+数字直达）或任意备注；留空=不标记"
        @click.stop
        @mousedown.stop
        @focus="onLabelFocus(i)"
        @input="onLabelInput(i, $event)"
        @keydown.enter.prevent="blurEl"
      />
    </div>
  </div>
</template>