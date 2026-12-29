<script setup lang="ts">
// 收件箱（W5d）：6.3 `#inboxModal`（console.html 416–429）+ `14-tail-p3.js` initInbox 380–536
// 数据：core-svc `inbox.list` / `inbox.accept` / `inbox.dismiss` / `inbox.delete` / `inbox.clear`
// （data/inbox/index.json，与手机投递 LAN `/api/inbox` 同一份）。
// 2026-12-29：收件箱右侧加「电脑 ↔ 手机」聊天框（发消息 / 看手机回复）；右键条目可删除，
// 删除 / 清空收件箱时同时删掉电脑上已接收的文件。
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { closePanel, inboxAct, inboxClear, inboxDelete, openCtx, refreshInbox, showToast, store } from '../../stores/console'
import { playPptFile } from '../../stores/ppt'
import { cmd } from '../../ipc/core'
import { CMD } from '../../ipc/commands'
import type { InboxItem } from '../../ipc/types'

const KIND_LABEL: Record<string, string> = { text: '文字', audio: '音乐', video: '视频', ppt: 'PPT', image: '图片', other: '文件' }

/** 6.3：新投递排最上面（items.reverse）。 */
const items = computed<InboxItem[]>(() => store.inbox.items.slice().reverse())

function kindOf(it: InboxItem): string {
  return it.kind === 'text' ? 'text' : it.fileKind || 'other'
}
function fmtBytes(n: number): string {
  const v = Number(n) || 0
  if (v < 1024) return v + ' B'
  if (v < 1024 * 1024) return (v / 1024).toFixed(1) + ' KB'
  return (v / 1024 / 1024).toFixed(1) + ' MB'
}
function fmtTime(ts: string | number | undefined): string {
  try { return new Date(ts ?? '').toLocaleString('zh-CN', { hour12: false }) } catch { return '' }
}
function metaOf(it: InboxItem): string {
  return [it.from ? '来自 ' + it.from : '', fmtTime(it.ts), it.bytes ? fmtBytes(it.bytes) : ''].filter(Boolean).join(' · ')
}
/** PPT「直接放映」：W7b 接上 PPT 演示坞（ppt.ts → ppt_server.ps1 本机 WPS / PowerPoint 原生放映）。
 *  asTemp=true 为「不保存直接播放」：结束放映后删本地副本并移除收件条目；已保存项正常播放。 */
function playPpt(it: InboxItem, asTemp = false): void {
  void playPptFile(String(it.file || ''), asTemp ? it.id : undefined)
}

/** 收发件箱条目右键：删除（同时删除电脑上接收的文件）。 */
function onItemCtx(e: MouseEvent, it: InboxItem): void {
  openCtx(e, [
    { label: '删除（同时删除电脑上的文件）', danger: true, run: () => inboxDelete(it.id) },
  ])
}
/** 收件箱空白处右键：清空收件箱（同时删除电脑上接收的文件）。 */
function onListCtx(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  if (t && t.closest('.ibx-item')) return
  if (!items.value.length) return
  openCtx(e, [
    { label: '清空收件箱（同时删除电脑上的文件）', danger: true, run: () => inboxClear() },
  ])
}

/* ---------- 电脑 ↔ 手机 聊天框（搬到收件箱；互联弹窗不再有发消息入口） ---------- */
interface ChatMsg { id: string; from: string; text: string; ts: number }
const chatInput = ref('')
const chatSending = ref(false)
const chatMessages = ref<ChatMsg[]>([])
const chatEl = ref<HTMLDivElement | null>(null)
let chatTimer: number | undefined
let chatReady = false
let lastPhoneMsgId = ''

function fmtChatTime(ts: number): string {
  const d = new Date(Number(ts) || 0)
  if (!Number.isFinite(d.getTime()) || d.getTime() <= 0) return ''
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`
}
async function scrollChat(): Promise<void> {
  await nextTick()
  if (chatEl.value) chatEl.value.scrollTop = chatEl.value.scrollHeight
}
async function loadChat(): Promise<void> {
  try {
    const r = await cmd<{ ok?: boolean; messages?: ChatMsg[] }>(CMD.lanChat, {})
    if (!r || r.ok === false || !Array.isArray(r.messages)) return
    chatMessages.value = r.messages
    const latestPhone = [...r.messages].reverse().find((m) => m.from === 'phone')
    if (latestPhone && latestPhone.id !== lastPhoneMsgId) {
      if (chatReady) showToast(`手机回复：${latestPhone.text}`, 'info')
      lastPhoneMsgId = latestPhone.id
    } else if (!latestPhone) {
      lastPhoneMsgId = ''
    }
    chatReady = true
    await scrollChat()
  } catch {
    /* 轮询失败不打扰 */
  }
}
async function sendChat(): Promise<void> {
  const text = chatInput.value.trim()
  if (!text) { showToast('先写一条消息内容', 'info'); return }
  if (chatSending.value) return
  chatSending.value = true
  try {
    const r = await cmd<{ ok?: boolean; error?: string }>(CMD.lanNotify, { text })
    if (!r || r.ok === false) { showToast(r?.error || '发送失败', 'error'); return }
    chatInput.value = ''
    showToast('已发到手机（手机顶部会提醒，可回复）', 'info')
    await loadChat()
  } catch (e) {
    showToast('发送失败：' + String((e as Error)?.message ?? e), 'error')
  } finally {
    chatSending.value = false
  }
}

onMounted(() => {
  void loadChat()
  chatTimer = window.setInterval(() => { void loadChat() }, 1500)
})
onBeforeUnmount(() => {
  if (chatTimer) window.clearInterval(chatTimer)
})
</script>

<template>
  <div class="bmodal on" id="inboxModal" @click.self="closePanel">
    <div class="bdialog" id="inboxDialog" style="width:min(1040px,95vw);height:min(680px,86vh);min-width:560px;min-height:420px">
      <div class="bdhead">
        <span class="bdtitle">收件箱</span>
        <span class="bdvertext" id="inboxCount">共 {{ items.length }} 条 · 待处理 {{ store.inbox.unread }}</span>
        <span class="bdspacer"></span>
        <button id="inboxClear" class="bdclose ibx-clearBtn" style="width:auto;padding:0 10px;font-size:12px" :disabled="!items.length" title="清空条目并删除电脑上已接收的文件" @click="inboxClear">清空收件箱</button>
        <button id="inboxRefresh" class="bdclose" style="width:auto;padding:0 10px;font-size:12px" @click="refreshInbox(true)">刷新</button>
        <button class="bdclose" id="inboxClose" title="关闭" @click="closePanel">×</button>
      </div>
      <div class="bdbody ibx-dialogBody" style="padding:14px">
        <div class="ibx-wrap">
          <div class="ibx-left" id="inboxList" @contextmenu.prevent.stop="onListCtx">
            <div v-if="!items.length" class="ibx-empty">收件箱是空的</div>
            <div v-for="it in items" :key="it.id" class="ibx-item" :class="{ accepted: it.status === 'accepted' }" :data-id="it.id" @contextmenu.prevent.stop="onItemCtx($event, it)">
              <div class="ibx-head">
                <span class="ibx-kind">{{ KIND_LABEL[kindOf(it)] || kindOf(it) }}</span>
                <span class="ibx-name">{{ it.name || '未命名' }}</span>
                <span class="ibx-meta">{{ metaOf(it) }}</span>
                <span class="ibx-sp"></span>
                <template v-if="it.status === 'accepted'">
                  <span class="ibx-meta">已收下</span>
                  <button v-if="kindOf(it) === 'ppt' && it.file" data-act="play" @click="playPpt(it)">播放</button>
                </template>
                <template v-else>
                  <template v-if="kindOf(it) === 'ppt' && it.file">
                    <button class="primary" data-act="save" @click="inboxAct(it.id, 'accept')">保存到电脑</button>
                    <button data-act="play" @click="playPpt(it, true)">不保存到电脑，直接播放</button>
                  </template>
                  <template v-else>
                    <button class="primary" data-act="accept" @click="inboxAct(it.id, 'accept')">收下</button>
                  </template>
                  <button data-act="dismiss" @click="inboxAct(it.id, 'dismiss')">忽略</button>
                </template>
              </div>
              <div v-if="it.kind === 'text'" class="ibx-body">{{ it.text || '' }}</div>
              <div v-else class="ibx-body"><div class="ibx-path">{{ it.file || '' }}</div></div>
            </div>
            <div v-if="items.length" class="ibx-ctxHint">右键条目可删除（同时删除电脑上的文件）</div>
          </div>
          <div class="ibx-chatBox" id="inboxChatBox">
            <div class="ibx-chatHead">
              <span>💬 电脑 ↔ 手机消息</span>
              <span class="ibx-chatSub">手机端「回复」后实时显示在这里</span>
            </div>
            <div id="inboxChat" ref="chatEl" class="ibx-chatList">
              <div v-if="!chatMessages.length" class="ibx-chatEmpty">还没有消息；发到手机后，手机顶部会提醒并可回复</div>
              <div v-for="m in chatMessages" :key="m.id" class="ibxChatRow" :class="m.from === 'phone' ? 'phone' : 'pc'">
                <div class="ibxChatMeta">{{ m.from === 'phone' ? '📱 手机' : '💻 电脑' }}<span v-if="fmtChatTime(m.ts)"> · {{ fmtChatTime(m.ts) }}</span></div>
                <div class="ibxChatText">{{ m.text }}</div>
              </div>
            </div>
            <div class="ibx-chatInputRow">
              <input
                id="inboxMsgInput"
                v-model="chatInput"
                maxlength="200"
                placeholder="给扫码手机发消息，例如：请下一节负责人上台准备"
                @keydown.enter="sendChat"
              >
              <button id="inboxMsgSend" type="button" :disabled="chatSending" @click="sendChat">发送</button>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ibx-clearBtn { color: #c0392b; }
.ibx-clearBtn:disabled { opacity: .35; cursor: default; }
.ibx-dialogBody { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden; }
.ibx-wrap { display: flex; gap: 14px; flex: 1; min-height: 0; min-width: 0; }
.ibx-left { flex: 1; min-width: 0; overflow: auto; display: flex; flex-direction: column; gap: 8px; }
.ibx-ctxHint { font-size: 11px; color: var(--muted); text-align: center; padding: 4px 0 8px; }
.ibx-chatBox { width: 318px; flex: none; display: flex; flex-direction: column; min-height: 0; border: 1px solid var(--line); border-radius: 10px; background: var(--card2); overflow: hidden; }
.ibx-chatHead { display: flex; flex-direction: column; gap: 2px; padding: 9px 12px; border-bottom: 1px solid var(--line); font-size: 13px; font-weight: 600; }
.ibx-chatSub { font-size: 11px; font-weight: 400; color: var(--muted); }
.ibx-chatList { flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: 7px; padding: 10px; }
.ibx-chatEmpty { font-size: 12px; color: var(--muted); text-align: center; padding: 18px 6px; line-height: 1.6; }
.ibxChatRow { max-width: 86%; padding: 6px 9px; border-radius: 9px; font-size: 12.5px; line-height: 1.45; }
.ibxChatRow.pc { align-self: flex-start; background: rgba(115, 169, 255, 0.12); border: 1px solid rgba(115, 169, 255, 0.25); }
.ibxChatRow.phone { align-self: flex-end; background: rgba(232, 185, 106, 0.14); border: 1px solid rgba(232, 185, 106, 0.35); }
.ibxChatMeta { font-size: 10px; color: var(--muted); margin-bottom: 2px; }
.ibxChatText { white-space: pre-wrap; word-break: break-word; }
.ibx-chatInputRow { display: flex; gap: 6px; padding: 8px; border-top: 1px solid var(--line); }
.ibx-chatInputRow input { flex: 1; min-width: 0; padding: 7px 9px; border: 1px solid var(--line); border-radius: 7px; background: var(--card); color: var(--ink); font: inherit; font-size: 12.5px; }
.ibx-chatInputRow button { flex: none; padding: 5px 12px; }
@media (max-width: 760px) {
  .ibx-wrap { flex-direction: column; }
  .ibx-chatBox { width: auto; max-height: 46%; }
}
</style>