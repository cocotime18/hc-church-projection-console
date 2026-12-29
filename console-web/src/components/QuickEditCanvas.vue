<script setup lang="ts">
// 右栏「小编辑」浮窗画布（照 6.3 右栏 freeEdit 小窗口）：
// 只显示背景（/bg）+ 当前页字块；点字块直接改字；样式由上方 QuickEditBar 的精简工具条改。
// 与 EditDesk 共用 stores/editDesk 的同一份 ed.blocks / dirty / page.blocksSet 提交链路，退出/切页都会落盘。
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, watch } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import { store } from '../stores/console'
import { ed, edReloadForPage, edStartEdit, edTouch, styleOf } from '../stores/editDesk'
import type { EdBlock } from '../stores/editDesk'
import {
  baseOf,
  blockStyleOf,
  hasRuns,
  lineStyle,
  linesOf,
  normalizeRuns,
  rgbToHex,
  runsLines,
  runsPlain,
} from '../lib/editBlockStyle'
import type { RunOut } from '../lib/editBlockStyle'

const item = computed(() => store.plan.items[ed.item] ?? store.plan.items[store.ui.itemIndex])
const itemType = computed(() => String(item.value?.type ?? ''))
const blockEls = reactive<Record<number, HTMLElement | null>>({})
const failedImgs = reactive<Record<number, boolean>>({})

function fbStyle(b: EdBlock): Record<string, string> {
  return blockStyleOf(b, styleOf(item.value), itemType.value)
}
function isTextBlock(b: EdBlock): boolean {
  const t = String(b.type ?? 'text')
  return t !== 'img' && t !== 'shape'
}
function isDynBlock(b: EdBlock): boolean {
  const t = String(b.type ?? 'text')
  return ['clock', 'timer', 'songTitle', 'songLyrics', 'verse', 'bibleChapter', 'notice'].includes(t)
}
function imgSrc(b: EdBlock): string {
  const s = String(b.src || '').trim()
  if (!s) return ''
  try { return convertFileSrc(s) } catch { return s }
}

// ---------- DOM → 纯文字 / runs（与 EditDesk 同口径，小编辑也保住逐字格式） ----------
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
    if (inl.textDecoration.includes('underline')) st.underline = true
    if (inl.textDecoration.includes('line-through')) st.strike = true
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
  return normalizeRuns(out, base)
}

function syncEditingBlock(i: number): void {
  const el = blockEls[i]
  const b = ed.blocks[i]
  if (!el || !b) return
  const text = plainFromEl(el)
  const runs = runsFromEl(el, b)
  b.text = text
  if (runs.length && runsPlain(runs)) b.runs = runs
  else delete b.runs
  edTouch()
}
function commitEditing(i: number): void {
  if (ed.editing !== i) return
  syncEditingBlock(i)
  ed.editing = -1
}
function onBlockInput(i: number): void {
  if (ed.editing === i) syncEditingBlock(i)
}

function onBlockDown(e: MouseEvent, i: number): void {
  e.stopPropagation()
  const b = ed.blocks[i]
  if (!b) return
  if (ed.editing === i) return // 已在本块改字：放行，让用户拖选文字
  e.preventDefault()
  if (ed.editing >= 0) commitEditing(ed.editing)
  if (isTextBlock(b) && !isDynBlock(b)) {
    edStartEdit(i)
    void nextTick(() => focusBlock(i))
  } else {
    ed.sel = i
  }
}

function focusBlock(i: number): void {
  const el = blockEls[i]
  if (!el) return
  el.focus()
  const sel = window.getSelection()
  if (!sel) return
  const r = document.createRange()
  r.selectNodeContents(el)
  r.collapse(false)
  sel.removeAllRanges()
  sel.addRange(r)
}

function onBlockBlur(i: number): void {
  if (ed.editing !== i) return
  window.setTimeout(() => {
    if (ed.editing !== i) return
    const ae = document.activeElement as HTMLElement | null
    if (ae && ae.closest('#qeditbar')) return
    // 工具条改样式触发防抖提交后，core 回包重绘偶尔会把 contenteditable 的焦点丢到 body：
    // 小编辑还开着、本块仍处于 editing 时把焦点收回来，用户点完 B 可以继续打字（不必再点一次字块）。
    if (ed.on && ed.quick && ed.editing === i && (!ae || ae === document.body)) {
      focusBlock(i)
      return
    }
    commitEditing(i)
  }, 30)
}

function onBlockKey(i: number, e: KeyboardEvent): void {
  if (e.key === 'Escape' || (e.key === 'Enter' && (e.ctrlKey || e.metaKey))) {
    e.preventDefault()
    e.stopPropagation()
    commitEditing(i)
  }
}

watch(() => ed.editing, (i) => {
  if (i >= 0) void nextTick(() => focusBlock(i))
})

// 注意：core 每次推 state 都会整体替换 store.ui（console.ts applyState），
// 不能直接 watch(() => [pageIndex, itemIndex])——新数组每次都被判为变化，
// 会把正在改字的 ed.editing 清掉（表现为点完 B 刚提交就失去焦点）。这里只在页码/节目真的变了才重载。
watch(
  () => [store.ui.pageIndex, store.ui.itemIndex] as const,
  async (n, o) => {
    if (o && n[0] === o[0] && n[1] === o[1]) return
    if (ed.on && ed.quick) {
      ed.editing = -1
      await edReloadForPage()
    }
  },
)

onMounted(() => {
  if (ed.editing >= 0) void nextTick(() => focusBlock(ed.editing))
})
onBeforeUnmount(() => {
  if (ed.editing >= 0) commitEditing(ed.editing)
})
</script>

<template>
  <div class="layer free qe-layer" id="qeLayer">
    <div
      v-for="(b, i) in ed.blocks"
      :key="i"
      :ref="(el) => { blockEls[i] = el as HTMLElement | null }"
      class="fb qe-fb"
      :class="{
        sel: ed.sel === i,
        editing: ed.editing === i,
        fbimg: b.type === 'img',
        fbshape: b.type === 'shape',
      }"
      :data-bi="i"
      :style="fbStyle(b)"
      :contenteditable="ed.editing === i ? 'true' : undefined"
      @mousedown="onBlockDown($event, i)"
      @input="onBlockInput(i)"
      @blur="onBlockBlur(i)"
      @keydown="onBlockKey(i, $event)"
    >
      <template v-if="b.type === 'img'">
        <img v-if="!failedImgs[i] && imgSrc(b)" :src="imgSrc(b)" alt="" draggable="false" @error="failedImgs[i] = true">
        <span v-else class="qeb-imgmiss">图片缺失</span>
      </template>
      <template v-else-if="b.type === 'shape'"></template>
      <template v-else-if="isDynBlock(b)">
        <div class="fbl" :style="lineStyle(b, 0)">{{ b.text || '［' + String(b.type) + '］' }}</div>
      </template>
      <template v-else-if="hasRuns(b)">
        <div v-for="(ln, k) in runsLines(b)" :key="k" class="fbl" :style="lineStyle(b, k)" v-html="ln"></div>
      </template>
      <template v-else>
        <div v-for="(ln, k) in linesOf(b)" :key="k" class="fbl" :style="lineStyle(b, k)">{{ ln }}</div>
      </template>
    </div>
    <div v-if="!ed.blocks.length" class="qe-empty">这一页没有可改的文字块</div>
  </div>
</template>