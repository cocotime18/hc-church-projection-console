<script setup lang="ts">
// 发送投影通知（6.3 `#noticeDlg`：`.hdialog.on > .hdbox > b + #noticeInput + .hdbtns(清除通知/取消/发送)`）
// W5b：notice.set / notice.clear；core 记 NoticeState（30 秒后自动消失，投影/预览端画）。
import { nextTick, onMounted, ref } from 'vue'
import { clearNotice, closePanel, sendNotice, store } from '../../stores/console'

const NOTICE_DEFAULT = '请浙C·C12345车主挪车下!'
const text = ref('')
const inp = ref<HTMLInputElement | null>(null)

onMounted(async () => {
  // 没发过通知时预填默认内容（挪车通知），打开就能直接点发送（6.3 同款）
  text.value = store.ui.notice?.text || NOTICE_DEFAULT
  await nextTick()
  inp.value?.focus()
  inp.value?.select()
})

async function send(): Promise<void> {
  await sendNotice(text.value)
  closePanel()
}
async function clear(): Promise<void> {
  text.value = ''
  await clearNotice()
  closePanel()
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Enter') {
    e.preventDefault()
    void send()
  } else if (e.key === 'Escape') {
    closePanel()
  }
}
</script>

<template>
  <div class="hdialog on" id="noticeDlg" @mousedown.self="closePanel">
    <div class="hdbox">
      <b>发送投影通知</b>
      <input ref="inp" id="noticeInput" v-model="text" maxlength="120" placeholder="例如：请浙C·C12345车主挪车下!" @keydown="onKey">
      <div class="hdbtns">
        <button id="noticeClear" @click="clear">清除通知</button>
        <button id="noticeClose" @click="closePanel">取消</button>
        <button id="noticeSend" class="pri" @click="send">发送</button>
      </div>
    </div>
  </div>
</template>