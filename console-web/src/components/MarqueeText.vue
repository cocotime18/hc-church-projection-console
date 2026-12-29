<script setup lang="ts">
// 跑马灯文本：名称宽度超过容器时才左右往返滚动展示完整内容；放得下就静止显示（短名称不滚）。
// 外层保留调用方传入的 class（如 .nmt），内层 .mq-in 负责位移。
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { marqueeMetrics } from '../lib/marquee'

const props = defineProps<{ text?: string }>()

const outer = ref<HTMLElement | null>(null)
const inner = ref<HTMLElement | null>(null)
const on = ref(false)
const dist = ref(0)
const dur = ref(0)
let ro: ResizeObserver | null = null
let raf = 0

function measure(): void {
  const o = outer.value
  const i = inner.value
  if (!o || !i) return
  const m = marqueeMetrics(o.clientWidth, i.scrollWidth)
  if (m.overflow !== on.value) on.value = m.overflow
  dist.value = m.dist
  dur.value = m.duration
}

function schedule(): void {
  if (raf) cancelAnimationFrame(raf)
  raf = requestAnimationFrame(() => {
    raf = 0
    measure()
  })
}

onMounted(() => {
  schedule()
  // 字体/样式加载完后宽度可能变化，补测一次
  const fonts = (document as Document & { fonts?: { ready?: Promise<unknown> } }).fonts
  void fonts?.ready?.then(schedule).catch(() => {})
  if (typeof ResizeObserver !== 'undefined' && outer.value) {
    ro = new ResizeObserver(schedule)
    ro.observe(outer.value)
    if (inner.value) ro.observe(inner.value)
  }
})

watch(
  () => props.text,
  () => nextTick(schedule),
)

onBeforeUnmount(() => {
  if (raf) cancelAnimationFrame(raf)
  ro?.disconnect()
  ro = null
})
</script>

<template>
  <span
    ref="outer"
    class="mq"
    :class="{ 'mq-on': on }"
    :style="on ? { '--mq-dist': `-${dist}px`, '--mq-dur': `${dur}s` } : undefined"
  >
    <span ref="inner" class="mq-in">{{ text }}</span>
  </span>
</template>