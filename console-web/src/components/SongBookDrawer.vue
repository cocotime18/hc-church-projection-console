<script setup lang="ts">
// 诗歌本抽屉（6.3 `#drawer` buildSongDrawer 结构：dq 搜索行 + .dsong > .dlibs 歌库树 + .dright > .dlist + .dlyric）
// W4：真数据 —— `songs.search {q}` 拉歌库（搜歌名/歌词），选中看分段歌词；「＋ 添加到节目单」/双击歌名 → `item.addSong`。
// W9b：搜索 chips（歌名/包括歌词 → songs.search byName/withLyric）+ 跨歌拼接模式（store.spliceMode → plan.splice）。
// P0-3（2026-12-28，照搬 6.3 08-library-bible / 07-panels 诗歌本管理）：
//   `songs.tree` 真实歌库树 + 点击筛选（全部/内置/默认/我的歌库/自建库/大歌库）；
//   「存前台《xxx》进我的歌库」、添加诗歌、添加歌库、改歌词（只改我的歌库）、删自建歌库；
//   双击/加入场次时把我方歌库名（lib）带给 core，绑定 songId → 中栏改词只回写我的歌库。
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { askConfirm, askText, closeDrawerMask, closePanel, itemAddSong, showToast, store } from '../stores/console'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { mockSongs } from '../mock/mock'
import { clampDrawerWidth, migrateSongWidth, readStoredNumOrNull, resetSongDrawerWidth, widthFromLeftEdge } from '../lib/drawerResize'

// T01：诗歌本抽屉左缘拖宽（localStorage v11.drawerW.song）+ 📌 6.3 同款 toast（只改这两点，数据逻辑不动）
const W_KEY_SONG = 'v11.drawerW.song'
function initSongW(): number {
  const iw = typeof window !== 'undefined' ? window.innerWidth : 1280
  const stored = readStoredNumOrNull((k) => localStorage.getItem(k), W_KEY_SONG)
  return migrateSongWidth(stored, iw)
}
const drawerW = ref(initSongW())
const drawerStyle = computed(() => ({ width: `${drawerW.value}px` }))
let draggingW = false
function onResizeMove(ev: MouseEvent): void {
  if (!draggingW) return
  drawerW.value = widthFromLeftEdge(ev.clientX, window.innerWidth)
}
function onResizeUp(): void {
  if (!draggingW) return
  draggingW = false
  window.removeEventListener('mousemove', onResizeMove)
  window.removeEventListener('mouseup', onResizeUp)
  document.body.style.userSelect = ''
  document.body.style.cursor = ''
  try {
    localStorage.setItem(W_KEY_SONG, String(drawerW.value))
  } catch {
    /* 无存储时忽略 */
  }
}
function onResizeStart(e: MouseEvent): void {
  if (e.button !== 0) return
  draggingW = true
  document.body.style.userSelect = 'none'
  document.body.style.cursor = 'col-resize'
  window.addEventListener('mousemove', onResizeMove)
  window.addEventListener('mouseup', onResizeUp)
}
function clampAll(): void {
  drawerW.value = clampDrawerWidth(drawerW.value, window.innerWidth)
}
/** 双击 #dresize：宽度与 localStorage 恢复默认 */
function resetSize(): void {
  const w = resetSongDrawerWidth(window.innerWidth)
  drawerW.value = w
  try {
    localStorage.setItem(W_KEY_SONG, String(w))
  } catch {
    /* 无存储时忽略 */
  }
}
function togglePin(): void {
  store.drawerPinned = !store.drawerPinned
  showToast(store.drawerPinned ? '抽屉已临时固定；点图钉取消' : '已取消固定', 'info')
}

interface SongSection {
  no?: number
  label?: string
  lines?: string[]
  [k: string]: unknown
}
interface Song {
  id?: number
  name: string
  lib?: string
  my?: boolean
  sl?: boolean
  sections?: SongSection[]
  [k: string]: unknown
}
interface TreeLib {
  name: string
  count: number
}

const q = ref('')
const songs = ref<Song[]>([])
const cur = ref<Song | null>(null)
const loading = ref(false)
let timer: number | undefined
/** W9b：搜索 chips 状态（6.3 buildSongDrawer 的 data-c name/lyric/hant，默认全开）。 */
const byName = ref(true)
const withLyric = ref(true)
const allowHant = ref(true)

// P0-3：真实歌库树（全部/内置/默认/我的自建库/大歌库）+ 当前筛选
const treeLibs = ref<TreeLib[]>([])
const treeBuiltin = ref(0)
const treeTotal = ref(0)
const treeBig = ref<number | null>(null)
const activeLib = ref('全部歌曲')
const slCount = computed(() => songs.value.filter((s) => s.sl === true).length)

/** 歌曲来源歌库名：mylib 用 lib；大歌库 sl；其余内置。 */
function sourceOf(s: Song): string {
  if (s.my) return s.lib || '默认歌库'
  if (s.sl) return '大歌库'
  return s.lib || '内置歌库'
}
const filtered = computed(() => {
  const f = activeLib.value
  if (f === '全部歌曲') return songs.value
  if (f === '大歌库') return songs.value.filter((s) => s.sl === true)
  return songs.value.filter((s) => !s.sl && sourceOf(s) === f)
})
const emptyHint = computed(() => {
  if (activeLib.value === '大歌库' && !q.value.trim()) {
    const n = treeBig.value ?? slCount.value
    return `大歌库共 ${n} 首：请输入歌名或歌词关键词搜索`
  }
  return '这个歌库/搜索没有歌曲'
})
/** 歌库有 300+ 首：列表只画前 60 行（DOM/AX 太大很卡），其余靠搜索框缩小范围。 */
const LIST_CAP = 60
const shown = computed(() => filtered.value.slice(0, LIST_CAP))

/** 左栏歌库树（含真实计数，6.3 buildSongDrawer 的 dlib 项）。 */
const libTree = computed<{ name: string; count: number; canDelete: boolean; tip?: string }[]>(() => {
  const out: { name: string; count: number; canDelete: boolean; tip?: string }[] = [
    { name: '全部歌曲', count: treeTotal.value || songs.value.length, canDelete: false, tip: '内置歌库 + 我的歌库' },
    { name: '内置歌库', count: treeBuiltin.value, canDelete: false, tip: '随软件内置，只读' },
  ]
  const fixedDefault = treeLibs.value.find((l) => l.name === '默认歌库')
  out.push({ name: '默认歌库', count: fixedDefault?.count ?? 0, canDelete: false, tip: '我的歌库默认分组' })
  for (const l of treeLibs.value) {
    if (l.name === '内置歌库' || l.name === '默认歌库') continue
    out.push({ name: l.name, count: l.count, canDelete: true, tip: '我的自建歌库' })
  }
  out.push({ name: '大歌库', count: treeBig.value ?? slCount.value, canDelete: false, tip: '大歌库（6.8 万首，含繁体版），只读' })
  return out
})

async function loadTree(): Promise<void> {
  if (store.mock) {
    treeBuiltin.value = mockSongs.length
    treeTotal.value = mockSongs.length
    treeLibs.value = []
    treeBig.value = 0
    return
  }
  try {
    const t = await cmd<{ builtin?: number; total?: number; big?: number | null; libs?: TreeLib[] }>(CMD.songsTree)
    treeBuiltin.value = Number(t?.builtin) || 0
    treeTotal.value = Number(t?.total) || treeBuiltin.value
    treeBig.value = t?.big == null ? null : Number(t.big)
    treeLibs.value = Array.isArray(t?.libs) ? t!.libs.map((l) => ({ name: String(l.name), count: Number(l.count) || 0 })) : []
  } catch {
    /* 歌库树拉不到不挡住搜索/加歌 */
  }
}

async function load(keepCur = true): Promise<void> {
  if (store.mock) {
    songs.value = mockSongs.map((s) => ({ name: s.name, sections: [], lib: '内置歌库' }))
    cur.value = songs.value[0] ?? null
    return
  }
  loading.value = true
  const prevName = keepCur ? cur.value?.name : ''
  const prevLib = keepCur ? cur.value?.lib : ''
  try {
    const list = await cmd<Song[]>(CMD.songsSearch, { q: q.value.trim(), byName: byName.value, withLyric: withLyric.value, hant: allowHant.value })
    songs.value = Array.isArray(list) ? list : []
    cur.value =
      songs.value.find((s) => s.name === prevName && (s.lib || '') === (prevLib || '')) ??
      songs.value.find((s) => s.name === prevName) ??
      filtered.value[0] ??
      songs.value[0] ??
      null
  } catch (e) {
    showToast(errText(e), 'error')
  } finally {
    loading.value = false
  }
}

/** 搜索 chips（6.3 chips.onclick：toggle + 重搜）；W9c（A7）：「繁体」= 大歌库里的繁体版也一起搜（后端 songs.search hant）。 */
function toggleChip(c: 'name' | 'lyric' | 'hant'): void {
  if (c === 'name') byName.value = !byName.value
  else if (c === 'lyric') withLyric.value = !withLyric.value
  else allowHant.value = !allowHant.value
  void load()
}

function pickLib(name: string): void {
  activeLib.value = name
  if (!filtered.value.some((s) => s === cur.value)) cur.value = filtered.value[0] ?? null
}

onMounted(() => {
  clampAll()
  window.addEventListener('resize', clampAll)
  void loadTree()
  void load()
})
onBeforeUnmount(() => {
  window.removeEventListener('resize', clampAll)
  window.removeEventListener('mousemove', onResizeMove)
  window.removeEventListener('mouseup', onResizeUp)
})
watch(q, () => {
  window.clearTimeout(timer)
  timer = window.setTimeout(() => {
    void load()
  }, 200)
})

function pick(s: Song): void {
  cur.value = s
}

function secTitle(sec: SongSection, i: number): string {
  return sec.label || `第 ${i + 1} 段`
}

/** 当前自建歌库名（不是固定/内置/大歌库时返回名字；否则 null）。 */
const activeSelfLib = computed(() => {
  const n = activeLib.value
  if (!n || n === '全部歌曲' || n === '内置歌库' || n === '默认歌库' || n === '大歌库') return null
  return n
})

function errText(e: unknown): string {
  return String((e as Error)?.message ?? e).replace(/^E_[A-Z_]+:\s*(?:invalid:\s*)?/, '')
}

async function addCur(s?: Song): Promise<void> {
  const song = s ?? cur.value
  if (!song) return
  if (store.mock) {
    showToast('mock 模式不写 core', 'info')
    return
  }
  // W9b：拼接模式（6.3 pickSong：splicePicking → spliceSections → closeDrawer）
  if (store.spliceMode) {
    try {
      await cmd(CMD.planSplice, { song: song.name })
      showToast(`已把《${song.name}》的段落拼到当前节目`, 'info')
      closePanel()
    } catch (e) {
      showToast(errText(e), 'error')
    }
    return
  }
  const sections = (song.sections ?? []).map((sec, i) => ({
    no: Number(sec.no ?? i + 1),
    label: String(sec.label ?? ''),
    lines: (sec.lines ?? []).map((l) => String(l)),
  }))
  if (!sections.length) {
    showToast(`《${song.name}》在歌库里没有分段歌词`, 'info')
    return
  }
  // P0-3：我的歌库歌曲把来源歌库带给 core（core 绑定 songId/songLib → 中栏改词回写我的歌库）；
  // 内置歌库/大歌库只读，带出处标记让「存前台进我的歌库」不会误覆盖同名我的歌库歌曲。
  const lib = song.my ? sourceOf(song) : song.sl ? '大歌库' : '内置歌库'
  if (await itemAddSong(song.name, sections, lib)) {
    showToast(`已把《${song.name}》添加到节目单（${sections.length} 段）`, 'info')
    closePanel()
  }
}

// ---------- P0-3 我的歌库管理 ----------
async function reloadAll(): Promise<void> {
  await loadTree()
  await load()
}

/** 「存前台《xxx》进我的歌库」：按 6.3 adoptFrontSongIntoMyLib 口径——
 *  已有歌库出处（内置/大歌库/我的歌库）不能重复存；无出处时同名 1 首→改词并挂接，0 首→新建，多首→让用户改名。 */
async function adoptCurrent(): Promise<void> {
  if (store.mock) return
  const it = store.plan?.items?.[store.ui.itemIndex] as unknown as { type?: string; name?: string } | undefined
  if (!it || String(it.type ?? '') !== 'poem') {
    showToast('先选中节目单里的一首歌词，再存进我的歌库', 'info')
    return
  }
  const lib = activeSelfLib.value ?? '默认歌库'
  try {
    await cmd(CMD.itemAdoptMylib, { index: store.ui.itemIndex, lib })
    await reloadAll()
  } catch (e) {
    showToast(errText(e), 'error')
  }
}

async function newLib(): Promise<void> {
  if (store.mock) return
  const v = await askText('添加歌库', '', { hint: '给歌库起个名字（例如：儿童诗歌 / 主日敬拜）' })
  const name = (v ?? '').trim()
  if (!name) return
  try {
    await cmd(CMD.songsLibCreate, { name })
    await loadTree()
    activeLib.value = name
    showToast(`已新建歌库「${name}」`, 'info')
  } catch (e) {
    showToast(errText(e), 'error')
  }
}

async function deleteLib(): Promise<void> {
  const name = activeSelfLib.value
  if (!name || store.mock) return
  const ok = await askConfirm(`删除歌库「${name}」？`, '库里的歌会回到「默认歌库」，不会丢', '删除')
  if (!ok) return
  try {
    await cmd(CMD.songsLibDelete, { name })
    activeLib.value = '全部歌曲'
    await reloadAll()
    showToast(`已删除歌库「${name}」`, 'info')
  } catch (e) {
    showToast(errText(e), 'error')
  }
}

async function newSong(): Promise<void> {
  if (store.mock) return
  const v = await askText('添加诗歌', '', { hint: '输入歌名；歌词加完后再点「改歌词」补上' })
  const name = (v ?? '').trim()
  if (!name) return
  const lib = activeSelfLib.value ?? '默认歌库'
  try {
    await cmd(CMD.songsAdd, { name, lib, sections: [{ label: '', lines: [''] }] })
    await reloadAll()
    cur.value = songs.value.find((s) => s.my && s.name === name) ?? cur.value
    showToast(`已添加诗歌《${name}》到「${lib}」`, 'info')
  } catch (e) {
    showToast(errText(e), 'error')
  }
}

function sectionsToText(secs: SongSection[] | undefined): string {
  return (secs ?? []).map((s) => (s.lines ?? []).join('\n')).join('\n\n')
}
function textToSections(text: string, old: SongSection[] | undefined): SongSection[] {
  const blocks = String(text ?? '').replace(/\r/g, '').split(/\n\s*\n/)
  return blocks
    .map((b, i) => ({
      label: String(old?.[i]?.label ?? ''),
      lines: b.split('\n').map((l) => l.trimEnd()),
    }))
    .filter((s) => s.lines.some((l) => l.trim() !== ''))
}

/** 改歌词：只改「我的歌库」；内置歌库/大歌库只读（先存进我的歌库再改）。 */
async function editLyrics(): Promise<void> {
  const song = cur.value
  if (!song || store.mock) return
  if (!song.my) {
    showToast('内置歌库/大歌库只读：先点「存前台进我的歌库」，再改我的歌库歌词', 'info')
    return
  }
  const v = await askText(`编辑歌词《${song.name}》`, sectionsToText(song.sections), {
    hint: '段与段之间空一行；每行一句歌词。只改「我的歌库」，节目单同名项自动同步',
    multiline: true,
  })
  if (v === null) return
  const sections = textToSections(v, song.sections)
  if (!sections.length) {
    showToast('歌词不能为空', 'info')
    return
  }
  try {
    await cmd(CMD.songsSetLyrics, { id: song.id, sections })
    await reloadAll()
    showToast(`已保存《${song.name}》到我的歌库（当前节目单同名项已同步）`, 'info')
  } catch (e) {
    showToast(errText(e), 'error')
  }
}
</script>

<template>
  <div class="drawer-mask on" id="drawerMask" @click="closeDrawerMask"></div>
  <div class="drawer open songdrawer" :class="{ pinned: store.drawerPinned }" id="drawer" :style="drawerStyle">
    <div class="dresize" id="dresize" title="拖动调整抽屉宽度（双击恢复默认）" @mousedown.prevent="onResizeStart" @dblclick.prevent.stop="resetSize"></div>
    <div class="dh">
      <span id="drawerTitle">{{ store.spliceMode ? '选一首歌 · 拼到当前节目' : '诗歌本' }}</span>
      <button id="drawerPin" class="d-pin" :class="{ on: store.drawerPinned }" title="临时固定抽屉：点外面不关闭（本次有效）" @click.stop="togglePin"><svg class="pin-svg" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M16 9V4h1a1 1 0 0 0 0-2H7a1 1 0 0 0 0 2h1v5c0 1.66-1.34 3-3 3v2h5.97v7l1 1 1-1v-7H19v-2c-1.66 0-3-1.34-3-3z"/></svg></button>
      <button id="drawerClose" @click="closePanel">×</button>
    </div>
    <div class="dq" id="drawerQuery">
      <input v-model="q" type="text" placeholder="搜歌名或一句歌词（空格分开多个词）">
      <div class="dchips">
        <button data-c="name" :class="{ on: byName }" @click="toggleChip('name')">歌名</button>
        <button data-c="lyric" :class="{ on: withLyric }" @click="toggleChip('lyric')">包括歌词</button>
        <button data-c="hant" :class="{ on: allowHant }" title="大歌库里的繁体版也一起搜" @click="toggleChip('hant')">繁体</button>
      </div>
      <span style="align-self:center;color:#8b96a9;font-size:12px;margin-left:auto">{{ loading ? '搜索中…' : `${filtered.length} 首` }}</span>
    </div>
    <div class="dl" id="drawerList" style="padding:0;overflow:hidden">
      <div class="dsong">
        <div class="dlibs">
          <div
            v-for="l in libTree"
            :key="l.name"
            class="dlib"
            :class="{ on: activeLib === l.name }"
            :data-lib="l.name"
            :title="l.tip || l.name"
            @click="pickLib(l.name)"
          ><span>{{ l.name }}</span><em>{{ l.count }}</em></div>
        </div>
        <div class="dright">
          <div class="dlist">
            <div
              v-for="(s, i) in shown"
              :key="sourceOf(s) + '::' + s.name + '::' + i"
              class="ritem"
              :class="{ on: cur === s }"
              @click="pick(s)"
              @dblclick="addCur(s)"
            >
              <span class="tp">{{ (s.sections ?? []).length }}段</span><b>{{ s.name }}</b><span class="srclib">- {{ sourceOf(s) }}</span><em>{{ (s.sections ?? []).length }} 段</em>
            </div>
            <div v-if="filtered.length > shown.length" class="md-empty" style="font-size:12px;padding:6px 4px">
              还有 {{ filtered.length - shown.length }} 首，输入歌名或歌词缩小范围
            </div>
            <div v-if="!filtered.length && !loading" class="md-empty" style="font-size:12px;padding:6px 4px">{{ emptyHint }}</div>
          </div>
          <div class="dlyric">
            <template v-if="cur">
              <div class="dlh">
                <b>{{ cur.name }}</b><span>{{ sourceOf(cur) }} · {{ (cur.sections ?? []).length }} 段</span><span class="sp"></span>
                <button type="button" id="dlAdd" @click="addCur()">{{ store.spliceMode ? '拼到当前节目' : '加入场次' }}</button>
              </div>
              <div class="dlb" id="dlb">
                <template v-if="(cur.sections ?? []).length">
                  <div v-for="(sec, i) in cur.sections ?? []" :key="i" class="sec" :title="secTitle(sec, i)">{{ (sec.lines ?? []).join('\n') }}</div>
                </template>
                <em v-else>这首歌没有歌词内容</em>
              </div>
            </template>
            <div v-else class="dlb dlnone">点左边的歌名，这里显示歌词<br>双击歌名＝直接加入场次</div>
          </div>
        </div>
      </div>
    </div>
    <!-- P0-3：我的歌库管理底栏（6.3 dfoot：存前台进我的歌库 / 加诗 / 加歌库 / 改歌词 / 管理） -->
    <div class="dfoot" id="songFoot">
      <button type="button" id="dfootAdopt" title="把节目单当前歌曲存进我的歌库（默认歌库/当前选中的自建库）" @click="adoptCurrent">存前台进我的歌库</button>
      <button type="button" id="dfootNewSong" title="往我的歌库添加一首新诗" @click="newSong">＋ 添加诗歌</button>
      <button type="button" id="dfootNewLib" title="新建自建歌库" @click="newLib">＋ 添加歌库</button>
      <button type="button" id="dfootEdit" title="编辑当前歌曲歌词（只改我的歌库；内置/大歌库只读）" :disabled="!cur || !cur.my" @click="editLyrics">✎ 改歌词</button>
      <button type="button" id="dfootDelLib" title="删除当前自建歌库（库里的歌回默认歌库）" :disabled="!activeSelfLib" @click="deleteLib">🗑 删歌库</button>
    </div>
  </div>
</template>