<script setup lang="ts">
// W8b-2：独立提词浮窗（6.3 #prompterFloat，14-tail-p3.js 180–322）：可拖动 / 图钉置顶 / 右下缩放；关闭只隐藏，iframe 不重建。
// rect 存 localStorage `prompterFloatRect`；高度按 16:9 由宽度算（拖右下只改宽度，同 6.3 floatHeightForWidth）。
import { onMounted, ref, watch } from 'vue'
import { prom, promFloatSrc } from '../stores/prompter'

const MIN_W = 360
const MIN_H = 240
const DEF_W = 560
let barH = 34

interface Rect {
  left: number
  top: number
  width: number
  height: number
}

const barEl = ref<HTMLElement | null>(null)
const rect = ref<Rect>(loadRect())
const src = ref('')
const frameReady = ref(false)

function floatHeightForWidth(w: number): number {
  // 浮窗标题栏之外的可视区固定 16:9
  return Math.max(MIN_H, Math.round((w * 9) / 16) + barH)
}
function clampRect(r: Rect): Rect {
  const w = Math.max(MIN_W, r.width)
  const h = floatHeightForWidth(w)
  const left = Math.min(Math.max(0, r.left), Math.max(0, window.innerWidth - w))
  const top = Math.min(Math.max(0, r.top), Math.max(0, window.innerHeight - h))
  return { left, top, width: w, height: h }
}
function loadRect(): Rect {
  const dflt: Rect = {
    left: Math.max(0, Math.round((window.innerWidth - DEF_W) / 2)),
    top: Math.max(0, Math.round((window.innerHeight - floatHeightForWidth(DEF_W)) / 2)),
    width: DEF_W,
    height: floatHeightForWidth(DEF_W),
  }
  try {
    const raw = localStorage.getItem('prompterFloatRect')
    if (raw) {
      const s = JSON.parse(raw) as Rect
      if (s && Number.isFinite(s.width) && Number.isFinite(s.height) && Number.isFinite(s.left) && Number.isFinite(s.top)) {
        return clampRect(s)
      }
    }
  } catch {
    /* ignore */
  }
  return dflt
}
function saveRect(): void {
  try {
    localStorage.setItem('prompterFloatRect', JSON.stringify(rect.value))
  } catch {
    /* ignore */
  }
}

function onBarDown(e: MouseEvent): void {
  if (prom.pinned) return
  const t = e.target as HTMLElement | null
  if (t && t.closest && t.closest('button')) return
  e.preventDefault()
  const sx = e.clientX
  const sy = e.clientY
  const sl = rect.value.left
  const st = rect.value.top
  const onMove = (ev: MouseEvent): void => {
    rect.value = clampRect({ left: sl + ev.clientX - sx, top: st + ev.clientY - sy, width: rect.value.width, height: rect.value.height })
  }
  const onUp = (): void => {
    document.removeEventListener('mousemove', onMove)
    document.removeEventListener('mouseup', onUp)
    saveRect()
  }
  document.addEventListener('mousemove', onMove)
  document.addEventListener('mouseup', onUp)
}
function onResizeDown(e: MouseEvent): void {
  if (prom.pinned) return
  e.preventDefault()
  const sx = e.clientX
  const sw = rect.value.width
  const onMove = (ev: MouseEvent): void => {
    rect.value = clampRect({ left: rect.value.left, top: rect.value.top, width: sw + ev.clientX - sx, height: rect.value.height })
  }
  const onUp = (): void => {
    document.removeEventListener('mousemove', onMove)
    document.removeEventListener('mouseup', onUp)
    saveRect()
  }
  document.addEventListener('mousemove', onMove)
  document.addEventListener('mouseup', onUp)
}
function togglePin(): void {
  prom.pinned = !prom.pinned
}
function close(): void {
  prom.floatOn = false
}

watch(
  () => prom.floatOn,
  (on) => {
    if (on && !frameReady.value) {
      src.value = promFloatSrc()
      frameReady.value = true
    }
  },
)
onMounted(() => {
  barH = barEl.value?.offsetHeight || 34
  rect.value = clampRect(rect.value)
})
</script>

<template>
  <div
    class="pfloat"
    id="prompterFloat"
    :class="{ pinned: prom.pinned }"
    :style="{
      display: prom.floatOn ? 'flex' : 'none',
      left: rect.left + 'px',
      top: rect.top + 'px',
      width: rect.width + 'px',
      height: rect.height + 'px',
    }"
  >
    <div class="pfloat-bar" id="pfloatBar" ref="barEl" @mousedown="onBarDown">
      <span class="pfloat-handle">⠿</span>
      <span class="pfloat-title">独立提词</span>
      <button type="button" class="pfloat-ico pin" id="pfloatPin" title="钉住 / 置顶" @click="togglePin"><svg class="pin-svg" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M16 9V4h1a1 1 0 0 0 0-2H7a1 1 0 0 0 0 2h1v5c0 1.66-1.34 3-3 3v2h5.97v7l1 1 1-1v-7H19v-2c-1.66 0-3-1.34-3-3z"/></svg></button>
      <button type="button" class="pfloat-ico" id="pfloatClose" title="关闭" @click="close">×</button>
    </div>
    <div class="pfloat-body">
      <iframe id="pfloatFrame" title="独立提词浮窗" :src="src"></iframe>
    </div>
    <div class="pfloat-resize" id="pfloatResize" title="拖拽缩放" @mousedown="onResizeDown"></div>
  </div>
</template>