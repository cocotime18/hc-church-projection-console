<script setup lang="ts">
// W9c（A5/A2）：添加在线音乐 / 添加在线视频 —— 6.3 #hMusicDlg（openLinkDialog / submitLinkDialog / renderOnlineLinkList）。
// 直链（mp3/mp4…）直接加入节目/音乐列表；网页链接存记录后站内网页窗打开（2026-12-27 P0-4，6.3 openInAppBrowserWindow 对位）。
import { computed, ref, watch } from 'vue'
import { addOnlineMusic, addOnlineVideo, closeOnlineLinkDialog, showToast, store } from '../../stores/console'
import {
  defaultOnlineLinkName,
  deleteOnlineRecord,
  isDirectOnlineLink,
  loadOnlineLinks,
  openWebPlayer,
  probeMediaUrl,
  saveOnlineLink,
  saveOnlineRecordName,
  type MediaKind,
  type OnlineRec,
} from '../../lib/records'

const kind = computed<MediaKind>(() => (store.linkDlg?.kind === 'video' ? 'video' : 'music'))
const isVideo = computed(() => kind.value === 'video')
const records = ref<OnlineRec[]>([])
const url = ref('')
const title = ref('')
const msg = ref('')
const busy = ref(false)

async function refresh(): Promise<void> {
  const d = await loadOnlineLinks()
  records.value = d[kind.value] || []
}

watch(
  () => store.linkDlg,
  (v) => {
    if (!v) return
    url.value = ''
    title.value = ''
    msg.value = ''
    busy.value = false
    void refresh()
  },
  { immediate: true },
)

async function submit(): Promise<void> {
  const raw = url.value.trim()
  const t = title.value.trim()
  if (!/^https?:\/\//i.test(raw)) {
    msg.value = '请粘贴以 http:// 或 https:// 开头的链接'
    return
  }
  busy.value = true
  // 直链先探活：不可达 / 404 / 返回网页 → 明确报错，不保存记录、不入列表、不播
  if (isDirectOnlineLink(kind.value, raw)) {
    const pr = await probeMediaUrl(raw)
    if (!pr.ok) {
      busy.value = false
      msg.value = `链接无法播放：${pr.error || '不可达或超时'}。请检查地址或网络后重试（未添加）。`
      return
    }
  }
  const saved = await saveOnlineLink(kind.value, raw, t)
  busy.value = false
  if (!saved.ok || !saved.record) {
    msg.value =
      saved.reason === 'full'
        ? '记录已满（10 条），请先在列表里删掉一条再添加。'
        : saved.reason === 'write'
          ? '记录保存失败，请稍后再试。'
          : '链接格式不对，只支持 http/https。'
    await refresh()
    return
  }
  const rec = saved.record
  await refresh()
  if (isDirectOnlineLink(kind.value, rec.url)) {
    if (kind.value === 'video') await addOnlineVideo(rec.url, rec.name)
    else await addOnlineMusic(rec.url, rec.name)
    closeOnlineLinkDialog()
    return
  }
  const ok = await openWebPlayer(rec.url)
  msg.value = ok
    ? '已保存到记录，并在站内网页窗打开；在页面上点播放即可。'
    : '记录已保存，但网页窗打不开，请检查链接。'
  if (ok) {
    showToast('已保存并打开：' + (rec.name || defaultOnlineLinkName(rec.url, kind.value)), 'info')
    window.setTimeout(closeOnlineLinkDialog, 600)
  }
}

async function onBrowser(): Promise<void> {
  const raw = url.value.trim()
  if (!/^https?:\/\//i.test(raw)) {
    showToast('请先粘贴链接', 'info')
    return
  }
  const ok = await openWebPlayer(raw)
  msg.value = ok ? '已在站内网页窗打开网页，页面上点播放即可。' : '网页窗打不开，请检查链接。'
}

async function openRec(rec: OnlineRec): Promise<void> {
  if (isDirectOnlineLink(kind.value, rec.url)) {
    const ok = kind.value === 'video' ? await addOnlineVideo(rec.url, rec.name) : await addOnlineMusic(rec.url, rec.name)
    if (!ok) {
      msg.value = `链接无法播放：${rec.name || rec.url} 不可达或已失效。`
      return
    }
    closeOnlineLinkDialog()
    return
  }
  const ok = await openWebPlayer(rec.url)
  msg.value = ok ? '已在站内网页窗打开网页，页面上点播放即可。' : '网页窗打不开，请检查链接。'
  if (ok) {
    showToast('已打开网页：' + (rec.name || defaultOnlineLinkName(rec.url, kind.value)), 'info')
    window.setTimeout(closeOnlineLinkDialog, 600)
  }
}

async function delRec(rec: OnlineRec): Promise<void> {
  const removed = await deleteOnlineRecord(kind.value, rec.id)
  if (!removed) return
  await refresh()
  showToast('已删除记录：' + (removed.name || defaultOnlineLinkName(removed.url, kind.value)), 'info')
}

async function onRename(e: Event, rec: OnlineRec): Promise<void> {
  await saveOnlineRecordName(kind.value, rec.id, (e.target as HTMLInputElement).value)
  await refresh()
}
</script>

<template>
  <div class="hdialog" :class="{ on: !!store.linkDlg }" id="hMusicDlg" @click.self="closeOnlineLinkDialog">
    <div class="hdbox musicbox">
      <b id="hmDlgTitle">{{ isVideo ? '添加在线视频' : '添加在线音乐' }}</b>
      <div class="mhint" id="hmHint">{{ isVideo
        ? '支持 mp4 / webm / mov 等视频直链；其它视频网页会在站内网页窗打开，点页面播放。最多保存 10 条记录，可改名、可删除。'
        : '支持 mp3 / m4a / aac / wav 等音频直链；微信专辑、文章等网页会在站内网页窗打开，点页面播放。最多保存 10 条记录，可改名、可删除。' }}</div>
      <div class="hmsaved">
        <div class="hmsaved-h"><b id="hmSavedTitle">{{ isVideo ? '常用视频链接' : '常用音乐链接' }}</b><span id="hmCount">{{ records.length }} / 10</span></div>
        <div class="hmlist" id="hmList">
          <div v-if="!records.length" class="hmempty">还没有保存的链接。添加后会出现在这里，下次直接点开。</div>
          <div v-for="rec in records" :key="rec.id" class="hmrec" :data-id="rec.id">
            <div class="hmrec-main">
              <input class="hmrec-name" maxlength="40" :value="rec.name" placeholder="给这条链接起个名字" @change="onRename($event, rec)">
              <div class="hmrec-url" :title="rec.url">{{ rec.url }}</div>
            </div>
            <span class="hmrec-kind">{{ isDirectOnlineLink(kind, rec.url) ? '直链' : '网页' }}</span>
            <button class="hmrec-open" data-a="open" type="button" @click="openRec(rec)">打开</button>
            <button class="hmrec-del" data-a="del" type="button" title="删除链接" @click="delRec(rec)">×</button>
          </div>
        </div>
      </div>
      <div class="hmnew">新增链接</div>
      <input id="hmUrl" v-model="url" type="url" :placeholder="isVideo ? '粘贴视频链接，例如 https://.../video.mp4' : '粘贴音乐链接，例如 https://.../music.mp3'">
      <input id="hmTitle" v-model="title" maxlength="40" placeholder="名称（可不填，列表里可再改）">
      <div class="hmrow">
        <button id="hmBrowser" type="button" @click="onBrowser">打开网页窗口</button>
        <span class="sp"></span>
        <button id="hmCancel" type="button" @click="closeOnlineLinkDialog">取消</button>
        <button id="hmOk" type="button" :disabled="busy" @click="submit">{{ isVideo ? '添加视频' : '添加并播放' }}</button>
      </div>
      <div id="hmMsg">{{ msg }}</div>
    </div>
  </div>
</template>