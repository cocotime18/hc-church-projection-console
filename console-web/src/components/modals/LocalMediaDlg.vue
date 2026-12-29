<script setup lang="ts">
// W9c（A5）：常用本地音乐 / 常用本地视频记录 —— 6.3 #hLocalDlg（openLocalMediaDialog / renderLocalMediaList / playLocalRecord / handleLocalPicked）。
// 只保存文件路径（data/local-media.json，最多 10 条，可改名、可删除）；文件丢失显示「文件丢失」。
import { computed, ref, watch } from 'vue'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { addLocalMusic, addVideoItem, closeLocalMediaDialog, showToast, store } from '../../stores/console'
import {
  LOCAL_MEDIA_LIMIT,
  deleteLocalRecord,
  getLocalShowFront,
  loadLocalMedia,
  localFileExists,
  localNameFromPath,
  saveLocalRecord,
  saveLocalRecordName,
  setLocalShowFront,
  type LocalRec,
  type MediaKind,
} from '../../lib/records'

const kind = computed<MediaKind>(() => (store.localDlg?.kind === 'video' ? 'video' : 'music'))
const isVideo = computed(() => kind.value === 'video')
const records = ref<LocalRec[]>([])
const exists = ref<Record<string, boolean>>({})
const showFront = ref(getLocalShowFront())
const msg = ref('')

async function refresh(): Promise<void> {
  const d = await loadLocalMedia()
  const list = d[kind.value] || []
  records.value = list
  const m: Record<string, boolean> = {}
  for (const rec of list) m[rec.id] = await localFileExists(rec.path)
  exists.value = m
}

watch(
  () => store.localDlg,
  (v) => {
    if (!v) return
    msg.value = ''
    showFront.value = getLocalShowFront()
    void refresh()
  },
  { immediate: true },
)

function onShowFront(e: Event): void {
  showFront.value = (e.target as HTMLInputElement).checked
  setLocalShowFront(showFront.value)
  msg.value = showFront.value ? '选中后会立即播放/显示到前台。' : '已取消：只加入列表/节目单，不立即播放或切到投影。'
}

async function afterPick(fp: string, name: string): Promise<void> {
  const saved = await saveLocalRecord(kind.value, fp, name)
  if (isVideo.value) await addVideoItem(fp, name)
  else await addLocalMusic(fp, name, !showFront.value)
  if (!saved.ok) {
    if (saved.reason === 'full') showToast('本地记录已满（10 条），本次仍已加入播放；可先删一条旧记录', 'info')
    else if (saved.reason === 'write') showToast('本地记录保存失败，本次仍已加入播放', 'info')
  }
  window.setTimeout(closeLocalMediaDialog, 450)
}

async function pick(): Promise<void> {
  if (store.mock) return
  let picked: string | string[] | null
  try {
    picked = await openDialog({
      multiple: false,
      title: isVideo.value ? '选择视频' : '选择音乐',
      filters: isVideo.value
        ? [{ name: '视频', extensions: ['mp4', 'webm', 'mov', 'm4v', 'mkv'] }]
        : [{ name: '音频', extensions: ['mp3', 'm4a', 'aac', 'wav', 'flac', 'ogg'] }],
    })
  } catch (e) {
    showToast('打开文件框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  const fp = Array.isArray(picked) ? picked[0] : picked
  if (!fp) return
  await afterPick(fp, localNameFromPath(fp, undefined, kind.value))
}

async function playRec(rec: LocalRec): Promise<void> {
  if (!(await localFileExists(rec.path))) {
    msg.value = '这个文件已经不在了，记录保留但无法播放；可以删掉它，或重新选择同名文件。'
    await refresh()
    return
  }
  if (isVideo.value) await addVideoItem(rec.path, rec.name)
  else await addLocalMusic(rec.path, rec.name, !showFront.value)
  closeLocalMediaDialog()
}

async function delRec(rec: LocalRec): Promise<void> {
  const removed = await deleteLocalRecord(kind.value, rec.id)
  if (!removed) return
  await refresh()
  showToast('已删除本地记录：' + removed.name, 'info')
}

async function onRename(e: Event, rec: LocalRec): Promise<void> {
  await saveLocalRecordName(kind.value, rec.id, (e.target as HTMLInputElement).value)
  await refresh()
}
</script>

<template>
  <div class="hdialog" :class="{ on: !!store.localDlg }" id="hLocalDlg" @click.self="closeLocalMediaDialog">
    <div class="hdbox musicbox localbox">
      <b id="hlTitle">{{ isVideo ? '添加本地视频' : '添加本地音乐' }}</b>
      <div class="mhint" id="hlHint">{{ isVideo
        ? '点下面的记录，把本地视频加入节目单并播放；只保存文件路径，文件移动或删除后会显示不可用。最多 10 条，可改名、可删除。'
        : '点下面的记录，把本地音乐加入音乐列表并播放；只保存文件路径，文件移动或删除后会显示不可用。最多 10 条，可改名、可删除。' }}</div>
      <div class="hmsaved">
        <div class="hmsaved-h"><b id="hlSavedTitle">{{ isVideo ? '常用本地视频' : '常用本地音乐' }}</b><span id="hlCount">{{ records.length }} / {{ LOCAL_MEDIA_LIMIT }}</span></div>
        <div class="hmlist" id="hlList">
          <div v-if="!records.length" class="hmempty">还没有本地{{ isVideo ? '视频' : '音乐' }}记录。点下方「选择本地{{ isVideo ? '视频' : '音乐' }}…」添加。</div>
          <div v-for="rec in records" :key="rec.id" class="hmrec" :class="{ lost: !exists[rec.id] }" :data-id="rec.id">
            <div class="hmrec-main">
              <input class="hmrec-name" maxlength="60" :value="rec.name" placeholder="给这个文件起个名字" @change="onRename($event, rec)">
              <div class="hmrec-url" :title="rec.path">{{ rec.path }}</div>
            </div>
            <span class="hmrec-kind">{{ exists[rec.id] ? '可用' : '文件丢失' }}</span>
            <button class="hmrec-open" data-a="open" type="button" :disabled="!exists[rec.id]" @click="playRec(rec)">播放</button>
            <button class="hmrec-del" data-a="del" type="button" title="删除记录" @click="delRec(rec)">×</button>
          </div>
        </div>
      </div>
      <div class="hmrow">
        <button id="hlPick" type="button" @click="pick">{{ isVideo ? '选择本地视频…' : '选择本地音乐…' }}</button>
        <span class="sp"></span>
        <button id="hlClose" type="button" @click="closeLocalMediaDialog">关闭</button>
      </div>
      <div class="hmfgrow">
        <label><input id="hlShowFront" type="checkbox" :checked="showFront" @change="onShowFront"> 选中后显示到前台</label>
        <span>取消勾选：只加入列表/节目单，不立即播放或切到投影</span>
      </div>
      <div id="hlMsg">{{ msg }}</div>
    </div>
  </div>
</template>