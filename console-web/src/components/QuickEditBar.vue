<script setup lang="ts">
// 1.1 右栏「小编辑」精简工具条（参考旧版 6.3 右栏 feditbar 小窗口，只保留用户指定的一组按钮）：
// 编辑 | 字体 | A− 字号 A＋ | 颜色 | B | I | ↕− ↕＋ | 左 中 右 | 整块对齐 / 第 N 行 | 完成
// 与 EditDesk 的工具条共用 stores/editDesk 的块数据和防抖提交；不进大编辑工作台。
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { showToast, store } from '../stores/console'
import { ed, edPushHist, edTouch, exitEditDesk, FONT_OPTIONS, num, styleOf } from '../stores/editDesk'
import type { EdBlock } from '../stores/editDesk'
import { applyWholeBlockBold, fSafeHex, isBoldOn, nextBold } from '../lib/editBlockStyle'

const sb = computed<EdBlock | null>(() => (ed.sel >= 0 ? ed.blocks[ed.sel] ?? null : null))
const item = computed(() => store.plan.items[ed.item] ?? store.plan.items[store.ui.itemIndex])

function mutSel(fn: (b: EdBlock) => void): void {
  const b = sb.value
  if (ed.sel < 0 || !b) { showToast('先点一下要改的文字块', 'info'); return }
  edPushHist()
  fn(b)
  edTouch()
}

const curFont = computed(() => String(sb.value?.font || styleOf(item.value).font || 'Microsoft YaHei'))
const fontOpts = computed(() => {
  const list = FONT_OPTIONS.slice()
  if (!list.some((f) => f.v === curFont.value)) list.unshift({ v: curFont.value, t: curFont.value })
  return list
})
function onFont(e: Event): void {
  const fam = (e.target as HTMLSelectElement).value
  mutSel((b) => { b.font = fam })
}

const curFs = computed(() => num(sb.value?.fs, 4))
function setFs(v: number): void {
  if (!Number.isFinite(v)) return
  mutSel((b) => { b.fs = Math.round(Math.max(1.2, Math.min(15, v)) * 100) / 100 })
}
function bumpFs(d: number): void { setFs(curFs.value + d) }
function onFsInput(e: Event): void {
  const v = Number((e.target as HTMLInputElement).value)
  if (Number.isFinite(v) && v > 0) setFs(v)
}

const colorInput = ref<HTMLInputElement | null>(null)
const curColor = computed(() => fSafeHex(sb.value?.color || styleOf(item.value).color || '#ffffff'))
function pickColor(): void { colorInput.value?.click() }
function onColor(e: Event): void {
  const hex = fSafeHex((e.target as HTMLInputElement).value)
  mutSel((b) => { b.color = hex })
}

const curBold = computed(() => isBoldOn(sb.value))
/**
 * 小窗里拖选了字（或双击选词）再点 B：像大编辑 / 6.3 richToggle 一样只改选中的字，
 * 按“选区实际字重”取反并在 DOM 包一层显式 400/700 的 span（优设标题黑 yshbt 的块级字重固定 400，
 * 只有逐字 span 能压过它，所以不这样做会出现点了 B 没反应）。
 * 不立即写回 ed.blocks：避免 Vue 重绘把选区清掉，退出/失焦时由 syncEditingBlock 统一提取 runs。
 */
function wrapSelectionBold(el: HTMLElement): boolean {
  const sel = window.getSelection()
  if (!sel || !sel.rangeCount) return false
  const r0 = sel.getRangeAt(0)
  if (r0.collapsed || !el.contains(r0.commonAncestorContainer)) return false
  let nd: Node | null = r0.startContainer
  let elNode: HTMLElement | null = nd.nodeType === 3 ? nd.parentElement : (nd as HTMLElement)
  if (!elNode) elNode = el
  const fw = getComputedStyle(elNode).fontWeight
  const boldNow = fw === 'bold' || Number(fw) >= 600
  const range = r0.cloneRange()
  let node: HTMLElement
  try {
    const frag = range.extractContents()
    node = document.createElement('span')
    node.style.fontWeight = boldNow ? '400' : '700'
    node.appendChild(frag)
    range.insertNode(node)
  } catch {
    return false
  }
  const nr = document.createRange()
  nr.selectNodeContents(node)
  sel.removeAllRanges()
  sel.addRange(nr)
  return true
}
function toggleBold(): void {
  const el = document.querySelector('#qeLayer .qe-fb.editing') as HTMLElement | null
  if (el && wrapSelectionBold(el)) {
    edPushHist()
    return
  }
  mutSel((b) => {
    b.bold = nextBold(b)
    applyWholeBlockBold(b, b.bold === true)
  })
}
const curItalic = computed(() => sb.value?.italic === true)
function toggleItalic(): void {
  mutSel((b) => { b.italic = !curItalic.value })
}

function bumpLh(d: number): void {
  mutSel((b) => { b.lh = Math.round(Math.max(0.8, Math.min(3, num(b.lh, 1.25) + d)) * 100) / 100 })
}

const lineSel = ref<number>(-1)
const lineCount = computed(() => String(sb.value?.text ?? '').split('\n').length)
watch(() => ed.sel, () => { lineSel.value = -1 })
const curAlign = computed(() => {
  const b = sb.value
  if (!b) return 'center'
  const arr = Array.isArray(b.aligns) ? (b.aligns as string[]) : []
  const base = String(b.align || 'center')
  const lines = String(b.text ?? '').split('\n')
  return arr.length === lines.length && lines.length > 0 && arr.every((a) => a === base) ? base : ''
})
function actAlign(a: 'left' | 'center' | 'right'): void {
  mutSel((b) => {
    const li = lineSel.value
    if (li >= 0 && li < lineCount.value) {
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

/** 工具条按钮不抢焦点（输入框/下拉除外），避免正在改字时失焦丢光标。 */
function onBarDown(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  if (!t) return
  if (t.closest('select, input')) return
  e.preventDefault()
}
function onDocMouseDown(e: MouseEvent): void {
  if (!ed.on || !ed.quick) return
  const t = e.target as HTMLElement | null
  if (!t) return
  if (t.closest('#qeditbar') || t.closest('#stage')) return // 舞台内点字块交给画布、点空白由 StagePreview 收起
  if (t.closest('#fEdit')) return // 交给 fEdit 原地切大编辑，不先丢当前字块
  exitEditDesk()
}
function onKey(e: KeyboardEvent): void {
  if (!ed.on || !ed.quick) return
  if (e.key === 'Escape') {
    e.preventDefault()
    e.stopPropagation()
    exitEditDesk()
  }
}
onMounted(() => {
  document.addEventListener('mousedown', onDocMouseDown, true)
  document.addEventListener('keydown', onKey, true)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onDocMouseDown, true)
  document.removeEventListener('keydown', onKey, true)
})
</script>

<template>
  <div class="qeditbar" id="qeditbar" @mousedown="onBarDown">
    <b class="qedit-title">编辑</b>
    <select id="qFont" title="这块字的字体" :value="curFont" @change="onFont">
      <option v-for="f in fontOpts" :key="f.v" :value="f.v">{{ f.t }}</option>
    </select>
    <button type="button" data-q="fs-" title="字号小一点" @click="bumpFs(-0.3)">A−</button>
    <input id="qSize" type="number" title="字号（cqw）" min="1.2" max="15" step="0.1" :value="curFs" @change="onFsInput">
    <button type="button" data-q="fs+" title="字号大一点" @click="bumpFs(0.3)">A＋</button>
    <span class="qsw-wrap">
      <button type="button" class="qsw csw" data-q="color" title="文字颜色" @click="pickColor"><i :style="{ background: curColor }"></i></button>
      <input ref="colorInput" id="qColor" type="color" class="chide" :value="curColor" @input="onColor">
    </span>
    <button type="button" data-q="bold" :class="{ on: curBold }" title="粗体开关" @click="toggleBold">B</button>
    <button type="button" data-q="italic" :class="{ on: curItalic }" title="斜体开关" @click="toggleItalic"><i>I</i></button>
    <button type="button" data-q="lh-" title="行距缩小" @click="bumpLh(-0.12)">↕−</button>
    <button type="button" data-q="lh+" title="行距放大" @click="bumpLh(0.12)">↕＋</button>
    <button type="button" data-q="alL" :class="{ on: curAlign === 'left' }" title="靠左" @click="actAlign('left')">左</button>
    <button type="button" data-q="alC" :class="{ on: curAlign === 'center' }" title="居中" @click="actAlign('center')">中</button>
    <button type="button" data-q="alR" :class="{ on: curAlign === 'right' }" title="靠右" @click="actAlign('right')">右</button>
    <select id="qLineSel" v-model.number="lineSel" title="对齐范围：整块或单行">
      <option :value="-1">整块对齐</option>
      <option v-for="(_, i) in lineCount" :key="i" :value="i">第{{ i + 1 }}行</option>
    </select>
  </div>
</template>