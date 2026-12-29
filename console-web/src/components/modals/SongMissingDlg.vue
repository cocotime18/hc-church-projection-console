<script setup lang="ts">
// W9d（A3）：按《歌名》清单批量加歌的「缺歌」全屏页（6.3 #songListMissing）。
// store.songMissing = {found, missing}；每首缺的歌一列：模糊搜索结果直接摆出来，点一下加进场次（item.addSong）。
import { onBeforeUnmount, onMounted, reactive } from 'vue'
import { itemAddSong, searchSongsForMissing, showToast, store } from '../../stores/console'

interface Hit {
  name: string
  sections?: { no?: number; label?: string; lines?: string[] }[]
  sl?: boolean
}
interface Col {
  name: string
  hits: Hit[]
  loading: boolean
  added: string
}

const d = store.songMissing!
const cols = reactive<Col[]>(d.missing.map((name) => ({ name, hits: [], loading: true, added: '' })))

async function loadAll(): Promise<void> {
  await Promise.all(
    cols.map(async (c) => {
      try {
        c.hits = await searchSongsForMissing(c.name)
      } catch {
        c.hits = []
      }
      c.loading = false
    }),
  )
}
function close(): void {
  store.songMissing = null
}
async function pick(c: Col, h: Hit): Promise<void> {
  const secs = (h.sections || []).map((s, i) => ({ no: Number(s.no ?? i + 1), label: String(s.label ?? ''), lines: (s.lines || []).map((l) => String(l)) }))
  if (!secs.length) {
    showToast(`《${h.name}》在歌库里没有分段歌词`, 'info')
    return
  }
  if (await itemAddSong(h.name, secs)) {
    c.added = h.name
    showToast(`已把《${h.name}》添加到节目单`, 'info')
  }
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape') close()
}
onMounted(() => {
  window.addEventListener('keydown', onKey)
  void loadAll()
})
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))
</script>

<template>
  <div class="hdialog on slm" id="songListMissing" @mousedown.self="close">
    <div class="slm-box">
      <div class="slm-top">
        <div class="slm-sum">
          <b>按歌单加歌 · 共 {{ d.found.length + d.missing.length }} 首</b>
          <span class="ok">已加入 {{ d.found.length }} 首</span>
          <span v-if="d.missing.length" class="bad">没找到 {{ d.missing.length }} 首</span>
          <span v-else class="ok">全部找到</span>
        </div>
        <div class="slm-names">
          <span v-if="d.found.length"><em>歌库已有：</em>{{ d.found.join('、') }}</span>
          <span v-if="d.missing.length" class="bad"><em>歌库没有：</em>{{ d.missing.join('、') }}</span>
          <small v-if="d.missing.length">下面按这些名字模糊搜，点结果即加入</small>
        </div>
        <button class="slm-x" type="button" title="关闭（Esc）" @click="close">×</button>
      </div>
      <div class="slm-cols">
        <div v-for="c in cols" :key="c.name" class="slm-col">
          <div class="slm-ch">
            <b>{{ c.name }}</b>
            <span v-if="c.added" class="ok">已加：{{ c.added }}</span>
          </div>
          <div v-if="c.loading" class="slm-empty">搜索中…</div>
          <div v-else-if="!c.hits.length" class="slm-empty">没搜到相近的歌名，先用「复制歌词加歌」把歌词贴进来</div>
          <button v-for="h in c.hits" :key="h.name" class="slm-hit" type="button" @click="pick(c, h)">
            <b>{{ h.name }}</b><span v-if="h.sl" class="srclib">大歌库</span>
          </button>
        </div>
      </div>
      <div class="slm-foot">
        <span>点结果里的歌名就直接加入场次；还找不到就先用「复制歌词加歌」把歌词贴进来</span>
        <span style="flex: 1"></span>
        <button class="pri" type="button" @click="close">完成</button>
      </div>
    </div>
  </div>
</template>