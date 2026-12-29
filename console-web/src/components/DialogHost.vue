<script setup lang="ts">
// 通用对话框（W4）：6.3 `#hDlg` 的 `.hdialog.on > .hdbox` 样式；状态在 store.ask（askText / askConfirm）。
import { nextTick, ref, watch } from 'vue'
import { store } from '../stores/console'

const inp = ref<HTMLInputElement | HTMLTextAreaElement | null>(null)

function finish(v: string | boolean | null): void {
  const a = store.ask
  if (!a) return
  store.ask = null
  a.resolve(v)
}
function ok(): void {
  const a = store.ask
  if (!a) return
  finish(a.mode === 'text' ? a.value : true)
}
function cancel(): void {
  const a = store.ask
  if (!a) return
  finish(a.mode === 'text' ? null : false)
}

watch(
  () => store.ask,
  async (a) => {
    if (!a) return
    await nextTick()
    const el = inp.value
    if (el) {
      el.focus()
      if (a.mode === 'text' && !a.multiline) el.select()
    }
  },
)
</script>

<template>
  <!-- 收藏面板（z-index 400）里改名/确认框要盖在它上面（右键菜单 450 之下）；其它时候保持 6.3 的 95 -->
  <div v-if="store.ask" class="hdialog on" id="hDlg" :style="store.panel === 'fav' ? { zIndex: 460 } : undefined" @mousedown.self="cancel">
    <div class="hdbox">
      <b>{{ store.ask.title }}</b>
      <template v-if="store.ask.mode === 'text'">
        <textarea
          v-if="store.ask.multiline"
          ref="inp"
          v-model="store.ask.value"
          class="hdtext"
          rows="8"
          :placeholder="store.ask.hint"
          @keydown.ctrl.enter.prevent="ok"
        ></textarea>
        <input
          v-else
          ref="inp"
          v-model="store.ask.value"
          maxlength="60"
          :placeholder="store.ask.hint"
          @keyup.enter="ok"
          @keyup.esc="cancel"
        >
      </template>
      <div v-else class="hdhint">{{ store.ask.hint }}</div>
      <div class="hdbtns">
        <button @click="cancel">取消</button>
        <button :class="{ danger: store.ask.danger }" @click="ok">{{ store.ask.okText }}</button>
      </div>
    </div>
  </div>
</template>