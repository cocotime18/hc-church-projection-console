<script setup lang="ts">
// 左栏节目单（6.3 `#progList .item` 结构：`.n` 编号 + `.nm > .nmt` 名字 + kindmk 图标）
// W4：单击选中（nav.goto）、双击名字改名（item.rename）、右键菜单（上移/下移/复制/剪切/粘贴到其后/改名/删除）、
//     按住拖动排序（drop 在行上半=插到前面、下半=插到后面 → item.move，同 6.3 buildProgram）。
// W13：多选模型——Ctrl+A 全选、Ctrl+click 切换、Shift+click 范围选、点空白清选；
//      选中集合支持批量删除 / 复制 / 剪切 / 粘贴到其后，右键菜单按集合作用；单选行为与撤销保持不变。
import { onBeforeUnmount, onMounted, ref } from 'vue'
import {
  askText,
  closeCtx,
  gotoNav,
  itemCopy,
  itemCopyMany,
  itemCut,
  itemCutMany,
  itemDel,
  itemDelMany,
  itemMove,
  itemPasteAfter,
  itemRename,
  openCtx,
  pageCopy,
  pageCopyMany,
  pageCut,
  pageCutMany,
  pageDeleteMany,
  pageFloorOf,
  pagePaste,
  pageSecEditable,
  pageCountOf,
  showToast,
  store,
  type CtxItem,
} from '../stores/console'
import { effectiveMidView } from '../lib/midView'
import { tplKindOf } from '../lib/tplKind'
import { saveFavorite } from '../lib/favorites'
import type { PlanItem } from '../ipc/types'
import { ed } from '../stores/editDesk'
import MarqueeText from './MarqueeText.vue'

const MK_NOTE =
  '<svg class="kindmk" viewBox="0 0 20 20" aria-hidden="true"><title>歌曲</title>' +
  '<circle cx="5.9" cy="15.2" r="2.1" fill="currentColor"/>' +
  '<circle cx="15.2" cy="12.8" r="2.1" fill="currentColor"/>' +
  '<path d="M8 15.2V5.1L17.3 3v9.8" stroke="currentColor" stroke-width="1.35" fill="none" stroke-linecap="round"/></svg>'
const MK_VIDEO =
  '<svg class="kindmk" viewBox="0 0 24 24" aria-hidden="true"><title>视频</title>' +
  '<rect x="2.2" y="5" width="19.6" height="14" rx="3" fill="currentColor"/>' +
  '<path d="M9.8 8.9v6.2l5.4-3.1z" fill="#fff"/></svg>'
const MK_BOOK =
  '<svg class="kindmk" viewBox="0 0 24 24" aria-hidden="true"><title>经文</title>' +
  '<path d="M3.3 6.7c2.7-1.4 5.4-1.4 8.1 0v13.3c-2.7-1.5-5.4-1.5-8.1 0z" fill="currentColor"/>' +
  '<path d="M20.7 6.7c-2.7-1.4-5.4-1.4-8.1 0v13.3c2.7-1.5 5.4-1.5 8.1 0z" fill="currentColor"/></svg>'

/** 与 6.3 `HC.kind.of` 同口径：经文→书本；诗歌→乐曲符；导入成 text 的歌曲文本也挂乐曲符；视频节目/含视频背景项挂视频 logo。 */
function kindOf(p: PlanItem): string {
  const kind = tplKindOf(p)
  if (kind === 'bible') return MK_BOOK
  if (kind === 'song') return MK_NOTE
  return ''
}
/** 2026-12-28：只有单独的「视频节目」挂视频 logo；背景视频（文本/诗歌页的背景素材）不挂。 */
function videoMark(p: PlanItem): string {
  return String(p.type ?? '') === 'video' ? MK_VIDEO : ''
}
function videoMarkTitle(p: PlanItem): string {
  return String(p.type ?? '') === 'video' ? '视频节目' : ''
}

// ---- 多选状态 ----
/** 当前选中的节目项下标集合（与单选 itemIndex 并存：高亮 .on 仍指向当前项）。 */
const selected = ref<Set<number>>(new Set())
/** 最近一次点击的下标，作为 Shift 范围选的锚点。 */
const anchor = ref(-1)

function selSorted(): number[] {
  return [...selected.value].sort((a, b) => a - b)
}
function clearSel(): void {
  selected.value = new Set()
  anchor.value = -1
}
function setSel(i: number): void {
  selected.value = new Set([i])
  anchor.value = i
}
function toggleSel(i: number): void {
  const s = new Set(selected.value)
  if (s.has(i)) s.delete(i)
  else s.add(i)
  selected.value = s
  anchor.value = i
}
function rangeSel(from: number, to: number): void {
  const lo = Math.min(from, to)
  const hi = Math.max(from, to)
  const s = new Set<number>()
  for (let i = lo; i <= hi; i++) s.add(i)
  selected.value = s
  anchor.value = to
}
function selectAll(): void {
  const n = store.ui.itemCount
  selected.value = new Set<number>(Array.from({ length: n }, (_, i) => i))
  anchor.value = n - 1
}

function onRowClick(e: MouseEvent, i: number): void {
  if (e.ctrlKey || e.metaKey) {
    toggleSel(i)
    return
  }
  if (e.shiftKey && anchor.value >= 0) {
    rangeSel(anchor.value, i)
    return
  }
  setSel(i)
  gotoNav(i)
}

async function renameAt(i: number): Promise<void> {
  const cur = store.ui.items[i]?.name ?? ''
  const v = await askText('节目名字', cur)
  if (v !== null) await itemRename(i, v)
}

function onCtx(e: MouseEvent, i: number): void {
  closeCtx()
  // 右键未落在已选集合上时，只选中这一项，避免对静默多选中的项误操作。
  if (!selected.value.has(i)) setSel(i)
  const n = selSorted().length
  const multi = n > 1
  const copyLabel = multi ? `⧉ 复制 ${n} 项` : '⧉ 复制'
  const cutLabel = multi ? `✂ 剪切 ${n} 项` : '✂ 剪切'
  const delLabel = multi ? `✕ 删除 ${n} 项…` : '✕ 删除…'
  const items: CtxItem[] = [
    { label: '↑ 上移', disabled: i <= 0, run: () => itemMove(i, i - 1) },
    { label: '↓ 下移', disabled: i >= store.ui.itemCount - 1, run: () => itemMove(i, i + 1) },
    { sep: true, label: '' },
    {
      label: copyLabel,
      run: () => (multi ? void itemCopyMany(selSorted()) : void itemCopy(i)),
    },
    {
      label: cutLabel,
      run: () => {
        void (multi ? itemCutMany(selSorted()) : itemCut(i)).then(() => clearSel())
      },
    },
    { label: '⊞ 粘贴到其后', run: () => itemPasteAfter(i) },
    { label: '★ 收藏整个节目', run: () => void saveFavorite({ kind: 'item', itemIndex: i }) },
    { sep: true, label: '' },
    { label: '✎ 改名…', run: () => renameAt(i) },
    {
      label: delLabel,
      danger: true,
      run: () => void itemDelMany(selSorted()).then(() => clearSel()),
    },
  ]
  openCtx(e, items)
}

// 拖动排序
const dragFrom = ref(-1)
const dragOver = ref(-1)
const dropAfter = ref(false)
function onDragStart(e: DragEvent, i: number): void {
  dragFrom.value = i
  if (e.dataTransfer) {
    e.dataTransfer.setData('text/plain', String(i))
    e.dataTransfer.effectAllowed = 'move'
  }
}
function onDragOver(e: DragEvent, i: number): void {
  if (dragFrom.value < 0) return
  e.preventDefault()
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
  dropAfter.value = e.clientY - r.top > r.height / 2
  dragOver.value = i
}
function onDrop(e: DragEvent, i: number): void {
  e.preventDefault()
  const from = dragFrom.value
  dragFrom.value = -1
  dragOver.value = -1
  if (from < 0 || from === i) return
  let to = dropAfter.value ? i + 1 : i
  if (from < to) to--
  void itemMove(from, to)
}
function onDragEnd(): void {
  dragFrom.value = -1
  dragOver.value = -1
}

// 节目单快捷键（与右键菜单同口径）：Ctrl+A 全选、Ctrl+C 复制、Ctrl+X 剪切、Ctrl+V 粘贴到其后、Delete 删除选中集合。
// 2026-12-25 对齐 6.3：页面视图（poem/text 且有效视图是 pages）优先走「页」快捷键——
//   Ctrl+A 选中本节目全部页 / Ctrl+C 复制选中页 / Ctrl+X 剪切选中页 / Ctrl+V 粘到选中最大页或当前页之后 /
//   Delete(Backspace) 删选中页（没有多选删当前页）/ Ctrl+Delete 才删整个节目；Ctrl+Z 不在这截，交给 MainView 全局撤销。
// 编辑台打开时、焦点在输入框/可编辑区时不截。
function onListKey(e: KeyboardEvent): void {
  const t = e.target as HTMLElement | null
  const typing = !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)
  if (ed.on || typing) return
  const mod = e.ctrlKey || e.metaKey
  const k = e.key.toLowerCase()
  // 按住快捷键的自动重复只吞掉，不连续粘贴/剪切/复制；否则一次长按会连插几十页把界面拖死。
  if (e.repeat) {
    if (mod && (k === 'c' || k === 'x' || k === 'v' || k === 'a')) e.preventDefault()
    return
  }
  const curItem = store.plan.items[store.ui.itemIndex]
  const pageMode = effectiveMidView(store.midView, curItem) === 'pages' && pageSecEditable(curItem)
  if (pageMode) {
    const idxItem = store.ui.itemIndex
    const idxs = [...new Set(store.pageMulti)].sort((a, b) => a - b)
    const multi = idxs.length > 0
    if (mod && k === 'a') {
      e.preventDefault()
      const n = pageCountOf(curItem)
      const floor = pageFloorOf(curItem)
      const all: number[] = []
      for (let i = floor; i < n; i++) all.push(i)
      store.pageMulti = all
      showToast(`已选中本节目 ${all.length} 页：Ctrl+C 复制 / Delete 删除 / 右键更多`, 'info')
      return
    }
    if (mod && k === 'z') return // 交给 MainView.onKey 的全局撤销/重做
    if (mod && k === 'y') return
    if (mod && k === 'c') {
      const selTxt = String((typeof window.getSelection === 'function' && window.getSelection()) || '').trim()
      if (selTxt) return
      e.preventDefault()
      if (multi) void pageCopyMany(idxItem, idxs)
      else void pageCopy(idxItem, store.ui.pageIndex)
      return
    }
    if (mod && k === 'x') {
      e.preventDefault()
      if (multi) void pageCutMany(idxItem, idxs)
      else void pageCut(idxItem, store.ui.pageIndex)
      return
    }
    if (mod && k === 'v') {
      e.preventDefault()
      const at = multi ? Math.max(...idxs) : store.ui.pageIndex
      void pagePaste(idxItem, at)
      return
    }
    if ((e.key === 'Delete' || e.key === 'Backspace') && mod) {
      e.preventDefault()
      void itemDelMany([idxItem]).then(() => clearSel())
      return
    }
    if (e.key === 'Delete' || e.key === 'Backspace') {
      e.preventDefault()
      if (multi) void pageDeleteMany(idxItem, idxs)
      else void pageDeleteMany(idxItem, [store.ui.pageIndex])
      return
    }
    return
  }
  if (mod && k === 'a') {
    // 歌词/经文歌词视图里的 Ctrl+A 交给歌词页全选文本（MainView），左栏节目单不再抢选
    const cur = store.ui.itemIndex
    if (effectiveMidView(store.midView, store.plan?.items?.[cur]) !== 'pages') return
    e.preventDefault()
    selectAll()
    return
  }
  const all = selSorted()
  // 没有显式多选时，回退到当前单选项（保持旧行为）。
  const targets = all.length ? all : store.ui.itemIndex >= 0 ? [store.ui.itemIndex] : []
  if (!targets.length) return
  if (mod && k === 'c') {
    const selTxt = String((typeof window.getSelection === 'function' && window.getSelection()) || '').trim()
    if (selTxt) return
    e.preventDefault()
    void (targets.length > 1 ? itemCopyMany(targets) : itemCopy(targets[0]))
    return
  }
  if (mod && k === 'x') {
    e.preventDefault()
    void (targets.length > 1 ? itemCutMany(targets) : itemCut(targets[0])).then(() => clearSel())
    return
  }
  if (mod && k === 'v') {
    e.preventDefault()
    void itemPasteAfter(targets[targets.length - 1])
    return
  }
  if (e.key === 'Delete' || e.key === 'Backspace') {
    e.preventDefault()
    void itemDelMany(targets).then(() => clearSel())
  }
}
onMounted(() => window.addEventListener('keydown', onListKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onListKey))
</script>

<template>
  <div id="progList" @click.self="clearSel">
    <div
      v-for="(p, i) in store.ui.items"
      :key="i"
      class="item"
      :class="{
        on: i === store.ui.itemIndex,
        sel: selected.has(i),
        dragging: dragFrom === i,
        'drag-before': dragFrom >= 0 && dragFrom !== i && dragOver === i && !dropAfter,
        'drag-after': dragFrom >= 0 && dragFrom !== i && dragOver === i && dropAfter,
      }"
      draggable="true"
      @click="onRowClick($event, i)"
      @dblclick="gotoNav(i)"
      @contextmenu.prevent.stop="onCtx($event, i)"
      @dragstart="onDragStart($event, i)"
      @dragover="onDragOver($event, i)"
      @drop="onDrop($event, i)"
      @dragend="onDragEnd"
    >
      <span class="n">{{ i + 1 }}.</span>
      <span class="nm">
        <MarqueeText class="nmt" :text="p.name" title="双击改名" @dblclick.stop="renameAt(i)" />
        <span v-if="kindOf(store.plan.items[i] ?? p)" v-html="kindOf(store.plan.items[i] ?? p)"></span>
        <span
          v-if="videoMark(store.plan.items[i] ?? p)"
          class="vidmk"
          :title="videoMarkTitle(store.plan.items[i] ?? p)"
          v-html="videoMark(store.plan.items[i] ?? p)"
        ></span>
              </span>
    </div>
  </div>
</template>

<style scoped>
/* 用途标签已按用户要求整体移除 */
.vidmk { display: inline-flex; align-items: center; flex: 0 0 auto; }
.vidmk :deep(.kindmk) { width: 14.5px; height: 14.5px; color: #3478f6; }
.item:hover .vidmk :deep(.kindmk) { color: #2563eb; }
.item.on .vidmk :deep(.kindmk) { color: #2563eb; }
</style>
