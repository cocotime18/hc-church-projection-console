<script setup lang="ts">
// 全局右键菜单（W4）：6.3 `.usemenu` 样式；状态在 store.ctx（openCtx/closeCtx）。
import { onBeforeUnmount, onMounted } from 'vue'
import { closeCtx, store, type CtxItem } from '../stores/console'

async function onItem(it: CtxItem): Promise<void> {
  if (it.disabled) return
  closeCtx()
  if (it.run) await it.run()
}

function onDocPointer(e: MouseEvent): void {
  if (!store.ctx) return
  const el = e.target as HTMLElement | null
  if (el && el.closest('.usemenu')) return
  closeCtx()
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape') closeCtx()
}
onMounted(() => {
  document.addEventListener('mousedown', onDocPointer, true)
  document.addEventListener('keydown', onKey)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onDocPointer, true)
  document.removeEventListener('keydown', onKey)
})
</script>

<template>
  <!-- 收藏面板（z-index 400）与收件箱弹窗（z-index 240）打开时，菜单要盖在它们上面 -->
  <div v-if="store.ctx" class="usemenu" :style="{ left: store.ctx.x + 'px', top: store.ctx.y + 'px', zIndex: store.panel === 'fav' ? 450 : store.panel === 'inbox' ? 460 : 130 }" @contextmenu.prevent>
    <template v-for="(it, i) in store.ctx.items" :key="i">
      <div v-if="it.sep" style="height:1px;background:var(--line);margin:3px 0"></div>
      <button
        v-else
        :class="{ clr: it.danger }"
        :disabled="it.disabled"
        :style="it.disabled ? 'opacity:.35;cursor:default' : ''"
        @click.stop="onItem(it)"
      >{{ it.label }}</button>
    </template>
  </div>
</template>