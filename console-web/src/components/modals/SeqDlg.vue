<script setup lang="ts">
// 播放顺序编排弹窗（6.3 `#seqDlg` / openSeqDialog / renderSeqPages / renderSeqLine / seqSave）：
// 只作用于当前节目——点段号追加到末尾、拖块调整先后、× 移出；保存 → `item.setPlaySeq`（item.playSeq）。
import { computed, ref } from 'vue'
import { closePanel, seqPagesOf, setPlaySeq, showToast, store, validSeq } from '../../stores/console'

const itemIdx = store.ui.itemIndex
const item = computed(() => store.plan.items[itemIdx])
// 歌名 / 倒计时 / 视频 / 音频这类标题页不参与编排，编排只列真正的正文页
const pages = computed(() => seqPagesOf(item.value, store.ui.pageCount || 0).filter((p) => !p.title))
const name = computed(() => String(item.value?.name || '当前节目'))

/** 列表里的页在可编排页（非标题页）里的序号，也是上方段号按钮显示的段号 1..N。 */
function ordOf(idx: number): number {
  return pages.value.findIndex((p) => p.idx === idx) + 1 || idx + 1
}
function labelOf(idx: number): { ord: number; label: string } {
  const pg = seqPagesOf(item.value, store.ui.pageCount || 0).find((p) => p.idx === idx)
  const ord = ordOf(idx)
  return { ord, label: pg?.label || `第 ${ord} 段` }
}

const seqEdit = ref<number[]>(validSeq(item.value, store.ui.pageCount || 0).filter((idx) => pages.value.some((p) => p.idx === idx)))
const dragFrom = ref(-1) // 正在拖的编排块位置
const dragPage = ref<number | null>(null) // 正在从上方段号拖下来的页索引
const dropAt = ref<{ pos: number; after: boolean } | null>(null)
const lineOn = ref(false)
const dx = ref(0)
const dy = ref(0)

// 按住标题拖动弹窗（6.3 seqDragWrap / seqHead）
let dragDlg: { sx: number; sy: number; bx: number; by: number } | null = null
function headDown(e: PointerEvent): void {
  if (e.button !== 0) return
  dragDlg = { sx: e.clientX, sy: e.clientY, bx: dx.value, by: dy.value }
  ;(e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId)
  e.preventDefault()
}
function headMove(e: PointerEvent): void {
  if (!dragDlg) return
  dx.value = dragDlg.bx + e.clientX - dragDlg.sx
  dy.value = dragDlg.by + e.clientY - dragDlg.sy
}
function headUp(): void { dragDlg = null }

function insertPage(idx: number, to: number): void {
  if (!pages.value.some((p) => p.idx === idx)) return
  const at = Math.max(0, Math.min(Number.isInteger(to) ? to : seqEdit.value.length, seqEdit.value.length))
  seqEdit.value.splice(at, 0, idx)
  dragFrom.value = -1
  dragPage.value = null
  dropAt.value = null
}
function moveItem(from: number, to: number): void {
  if (!Number.isInteger(from) || from < 0 || from >= seqEdit.value.length) return
  const it = seqEdit.value.splice(from, 1)[0]
  if (it === undefined) return
  if (from < to) to--
  to = Math.max(0, Math.min(to, seqEdit.value.length))
  seqEdit.value.splice(to, 0, it)
  dragFrom.value = -1
  dropAt.value = null
}
function removeAt(pos: number): void { seqEdit.value.splice(pos, 1) }

// —— 上方段号：点击追加到末尾；拖到下方编排区（或块上）插入 ——
function pageDragStart(e: DragEvent, idx: number): void {
  dragPage.value = idx
  dragFrom.value = -1
  try {
    e.dataTransfer?.setData('text/plain', 'page:' + idx)
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'copy'
  } catch { /* ignore */ }
}
function pageDragEnd(): void { dragPage.value = null }

// —— 下方编排块：拖动调整先后 ——
function chipDragStart(e: DragEvent, pos: number): void {
  dragFrom.value = pos
  dragPage.value = null
  try {
    e.dataTransfer?.setData('text/plain', String(pos))
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move'
  } catch { /* ignore */ }
}
function chipDragEnd(): void { dragFrom.value = -1; dropAt.value = null }
function chipDragOver(e: DragEvent, pos: number): void {
  e.preventDefault()
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
  dropAt.value = { pos, after: e.clientX > r.left + r.width / 2 }
  try { if (e.dataTransfer) e.dataTransfer.dropEffect = dragPage.value == null ? 'move' : 'copy' } catch { /* ignore */ }
}
function chipDrop(e: DragEvent, pos: number): void {
  e.preventDefault()
  e.stopPropagation()
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const to = pos + (e.clientX > r.left + r.width / 2 ? 1 : 0)
  if (dragPage.value != null) { insertPage(dragPage.value, to); return }
  let from = dragFrom.value
  if (from < 0) from = parseInt(e.dataTransfer?.getData('text/plain') ?? '', 10)
  moveItem(from, to)
}

// —— 下方编排区空白处：拖到这里追加到末尾 ——
function lineDragOver(e: DragEvent): void {
  const t = e.target as HTMLElement | null
  if (t && t.closest('.seqchip')) return
  e.preventDefault()
  lineOn.value = true
  try { if (e.dataTransfer) e.dataTransfer.dropEffect = dragPage.value == null ? 'move' : 'copy' } catch { /* ignore */ }
}
function lineDragLeave(e: DragEvent): void {
  const rel = e.relatedTarget as Node | null
  if (!rel || !(e.currentTarget as HTMLElement).contains(rel)) lineOn.value = false
}
function lineDrop(e: DragEvent): void {
  const t = e.target as HTMLElement | null
  if (t && t.closest('.seqchip')) return
  e.preventDefault()
  lineOn.value = false
  if (dragPage.value != null) { insertPage(dragPage.value, seqEdit.value.length); return }
  let from = dragFrom.value
  if (from < 0) from = parseInt(e.dataTransfer?.getData('text/plain') ?? '', 10)
  moveItem(from, seqEdit.value.length)
}

function clearAll(): void { seqEdit.value = [] }


async function save(): Promise<void> {
  const seq = seqEdit.value.slice()
  if (!(await setPlaySeq(itemIdx, seq))) return
  closePanel()
  if (seq.length) showToast('已编排：' + seq.map((i) => ordOf(i)).join(' → ') + '；上一页 / 下一页按这个顺序走')
  else showToast('已清除编排，恢复普通顺序翻页')
}
</script>

<template>
  <div class="hdialog on" id="seqDlg" @click.self="closePanel">
    <div class="seqdragwrap" id="seqDragWrap" :style="{ transform: `translate(${dx}px,${dy}px)` }">
      <div class="hdbox seqbox" id="seqBox">
        <div class="seqhead" id="seqHead" @pointerdown="headDown" @pointermove="headMove" @pointerup="headUp" @pointercancel="headUp">
          <b>播放顺序编排</b>
          <span class="seqdragtip">按住标题可拖动</span>
        </div>
        <div class="seqsub" id="seqSub">《{{ name }}》共 {{ pages.length }} 段；按下面编排的顺序播放，播到最后一页自动停止。</div>
        <div class="seqpages" id="seqPages">
          <button
            v-for="(pg, i) in pages"
            :key="pg.idx"
            type="button"
            draggable="true"
            :title="`第 ${i + 1} 段 · 点击追加，或拖到下方编排区`"
            @click="seqEdit.push(pg.idx)"
            @dragstart="pageDragStart($event, pg.idx)"
            @dragend="pageDragEnd"
          >
            <b>{{ i + 1 }}</b><span>{{ pg.label || `第 ${i + 1} 段` }}</span>
          </button>
        </div>
        <div class="seqline seqorderline" id="seqLine" :class="{ dropon: lineOn }" @dragover="lineDragOver" @dragleave="lineDragLeave" @drop="lineDrop">
          <div v-if="!seqEdit.length" class="seqempty">还没有编排；点上面的段号开始，比如 1 → 2 → 7。</div>
          <div
            v-for="(idx, pos) in seqEdit"
            :key="pos + ':' + idx"
            class="seqchip seqorder"
            draggable="true"
            :title="`第 ${ordOf(idx)} 段 · ${labelOf(idx).label}`"
            @dragstart="chipDragStart($event, pos)"
            @dragend="chipDragEnd"
            @dragover="chipDragOver($event, pos)"
            @drop="chipDrop($event, pos)"
          >
            <span class="grip" title="按住拖动调整顺序">⋮⋮</span>
            <b>{{ ordOf(idx) }}</b>
            <span>{{ labelOf(idx).label }}</span>
            <button class="rm" type="button" title="移出" @click.stop="removeAt(pos)">×</button>
          </div>
        </div>
        <div class="seqhint">点上面的段号追加到末尾；连续顺序页码会自动合并成区间，例如 1-5。<span id="seqCount">{{ seqEdit.length ? `（共 ${seqEdit.length} 段）` : '' }}</span></div>
        <div class="hdbtns">
          <button id="seqClear" type="button" @click="clearAll">清空</button>
          <button id="seqCancel" type="button" @click="closePanel">取消</button>
          <button id="seqSave" type="button" @click="save">保存并应用</button>
        </div>
      </div>
    </div>
  </div>
</template>