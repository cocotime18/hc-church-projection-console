<script setup lang="ts">
// 圣经窗（6.3 `#bibleModal` 原样骨架 + 09-bible-window 的 bdbook/bdchap/bdverse/bdpreview 结构）
// W4：真数据 —— `bible.books` 书卷、`bible.chapter {book,ch}` 经文；点节勾选（单击=单节/取消，Ctrl/Shift=多选，同 6.3）；
// 「整章加入」/「加入节选」/「复制」→ `item.addBible`（每节 {ref, v, t}，名字按 6.3 bibleRefText：创世记 1:1 / 创世记 1）。
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { addBibleResolved, clipWriteText, closePanel, itemAddBible, showToast, store } from '../../stores/console'
import { cmd } from '../../ipc/core'
import { CMD } from '../../ipc/commands'
import { mockBibleBooks, mockBibleVerses } from '../../mock/mock'
import { normalizeBibleRefInput, type ResolvedBible } from '../../lib/bibleClip'

interface Book {
  id: number
  name: string
  abb: string
  chapters: number
}
interface ChapterResp {
  book: string
  ch: number
  verses: [number, string][]
}

const OT_COUNT = 39
const books = ref<Book[]>([])
const filter = ref<'all' | 'ot' | 'nt'>('all')
const curBook = ref<Book | null>(null)
const ch = ref(1)
const verses = ref<[number, string][]>([])
const sel = ref<Set<number>>(new Set())
const anchor = ref<number | null>(null)
// 2026-12-25（对齐 6.3 BD.anchorArmed）：普通单击第一节后 anchorArmed=true，再普通单击另一节 = 选连续范围；
// 选完范围 / Ctrl 点选 / Shift 选范围 / 换章换书 / 全选全不选后 anchorArmed=false，需重新点第一节。
const anchorArmed = ref(false)
const loading = ref(false)

// 6.3 09-bible-window-p2.js：圣经窗对齐中栏 .mid + 尺寸跟随 + 右下角拖曳手柄
const maskEl = ref<HTMLDivElement | null>(null)
const dialogEl = ref<HTMLDivElement | null>(null)
const SIZE_KEY = 'hc.bible.panel.size'
const MIN_W = 640
const MIN_H = 260
const PAD_B = 6

// W9b：经文库版本切换（6.3 buildBibleDrawer 的 ver select → switchBibleVersion）：bible.versions → bible.version → 重载书卷/章
const verList = ref<{ key: string; name: string }[]>([])
const curVer = ref('')
const verName = computed(() => verList.value.find((v) => v.key === curVer.value)?.name || verList.value[0]?.name || '中文和合本')

async function loadVersions(): Promise<void> {
  if (store.mock) return
  try {
    const r = await cmd<{ current?: string; name?: string; list?: { key?: string; name?: string }[] }>(CMD.bibleVersions)
    curVer.value = String(r?.current ?? '')
    verList.value = (r?.list ?? [])
      .filter((x) => x && x.key)
      .map((x) => ({ key: String(x.key), name: String(x.name ?? x.key) }))
    if (!verList.value.length && curVer.value) verList.value = [{ key: curVer.value, name: String(r?.name ?? curVer.value) }]
  } catch {
    /* 拉不到就退回静态一项 */
  }
}

async function switchVer(e: Event): Promise<void> {
  const key = (e.target as HTMLSelectElement).value
  if (!key || key === curVer.value || store.mock) return
  try {
    await cmd(CMD.bibleVersion, { key })
    curVer.value = key
    const wantBook = curBook.value?.name
    const wantCh = ch.value
    sel.value = new Set()
    anchor.value = null
    anchorArmed.value = false
    await loadBooks()
    const same = wantBook ? books.value.find((b) => b.name === wantBook) : undefined
    if (same) await goBook(same, wantCh)
    showToast(`经文库：${verList.value.find((v) => v.key === key)?.name ?? key}`, 'info')
  } catch (err) {
    showToast(String((err as Error)?.message ?? err), 'error')
  }
}

/** 书卷色条：对齐 6.3 bdBookColor——按书卷 id 分段的固定深色板（白字）。 */
function bookColor(id: number): string {
  if (id <= 5) return '#6a5b8d'
  if (id <= 17) return '#1f4e79'
  if (id <= 22) return '#4e7a45'
  if (id <= 27) return '#cf8b61'
  if (id <= 39) return '#654b78'
  if (id <= 44) return '#2e6fb3'
  if (id <= 65) return '#345b91'
  return '#86507d'
}
function cleanVerse(t: string): string {
  return String(t ?? '').replace(/<[^>]*>/g, '')
}

const shownBooks = computed(() => {
  if (filter.value === 'all' || books.value.length < 66) return books.value
  return filter.value === 'ot' ? books.value.slice(0, OT_COUNT) : books.value.slice(OT_COUNT)
})
const chapters = computed(() => Array.from({ length: curBook.value?.chapters ?? 0 }, (_, i) => i + 1))
const picked = computed(() => verses.value.filter(([v]) => sel.value.has(v)))
const lastVerse = computed(() => (verses.value.length ? verses.value[verses.value.length - 1][0] : 0))

/** 6.3 bibleRefText：整章 = 「书卷 章」；单节 = 「书卷 章:节」；连续多节 = 「书卷 章:a-b」。 */
const refText = computed(() => {
  const b = curBook.value
  const arr = picked.value
  if (!b || !arr.length) return ''
  const v1 = arr[0][0]
  const v2 = arr[arr.length - 1][0]
  if (v1 === 1 && v2 >= lastVerse.value) return `${b.name} ${ch.value}`
  return `${b.name} ${ch.value}:${v1}${v2 > v1 ? '-' + v2 : ''}`
})

// W9b：速查（6.3 #bdQuery/#bdQueryBtn）：先按引用解析（约3:16 / 创1:1-3 / 诗23）→ 跳过去选中那些节；
// 不是引用就按关键词搜经文（bible.search）列命中，点一条跳过去。
const bq = ref('')
const hits = ref<{ book: string; ch: number; v: number; t: string }[]>([])
/** P0-4：速查解析出的整段/多章引用（`创1-3` / `创1:1-3:3`），提供一键「加入整段」。 */
const rangeRef = ref<ResolvedBible | null>(null)
const rangeLabel = computed(() => {
  const r = rangeRef.value
  if (!r) return ''
  return r.ch1 === r.ch2 ? `${r.book} ${r.ch1}:${r.v1}-${r.v2}` : `${r.book} ${r.ch1}-${r.ch2}`
})
const rangeCount = computed(() => rangeRef.value?.entries?.length ?? 0)

async function jumpHit(h: { book: string; ch: number; v: number }): Promise<void> {
  const bk = books.value.find((b) => b.name === h.book)
  if (!bk) return
  filter.value = 'all'
  await goBook(bk, h.ch)
  sel.value = new Set([h.v])
  anchor.value = h.v
  anchorArmed.value = true
}

async function runQuery(): Promise<void> {
  const raw = bq.value.trim()
  if (!raw || store.mock) return
  rangeRef.value = null
  try {
    const r = await cmd<ResolvedBible>(CMD.bibleResolve, { ref: normalizeBibleRefInput(raw) })
    const bk = books.value.find((b) => b.name === r.book)
    if (bk) {
      filter.value = 'all'
      await goBook(bk, r.ch1 || 1)
      // P0-4：多章整段（创1-3）或跨章/多节整段 → 给出「加入整段」按钮（每章一条节目）
      if ((Number(r.ch2) > Number(r.ch1)) || (r.whole && (r.entries?.length ?? 0) > 1)) {
        rangeRef.value = r
      }
      const set = new Set<number>()
      const c1 = r.ch1 || 1
      const ents = (r.entries ?? []).filter((e) => e.ch === c1).map((e) => e.v)
      if (r.whole) for (const [v] of verses.value) set.add(v)
      else if (ents.length) for (const v of ents) set.add(v)
      else for (const [v] of verses.value) if (v >= (r.v1 || 1) && v <= (r.v2 || 999)) set.add(v)
      sel.value = set
      anchor.value = set.size ? Math.min(...set) : null
      anchorArmed.value = set.size === 1
      hits.value = []
      return
    }
  } catch {
    /* 不是引用 → 按关键词搜 */
  }
  try {
    const list = await cmd<{ book: string; ch: number; v: number; t: string }[]>(CMD.bibleSearch, { kw: raw, limit: 60 })
    hits.value = Array.isArray(list) ? list : []
    if (!hits.value.length) showToast(`没找到「${raw}」`, 'info')
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}

async function goBook(b: Book, c = 1): Promise<void> {
  curBook.value = b
  ch.value = Math.max(1, Math.min(c || 1, b.chapters || 1))
  sel.value = new Set()
  anchor.value = null
  anchorArmed.value = false
  if (store.mock) {
    verses.value = mockBibleVerses.map((v) => [v.n, v.t] as [number, string])
    return
  }
  loading.value = true
  try {
    const r = await cmd<ChapterResp>(CMD.bibleChapter, { book: b.name, ch: ch.value })
    verses.value = Array.isArray(r?.verses) ? r.verses : []
  } catch (e) {
    verses.value = []
    showToast(String((e as Error)?.message ?? e), 'error')
  } finally {
    loading.value = false
  }
}

async function loadBooks(): Promise<void> {
  if (store.mock) {
    books.value = mockBibleBooks.map((b, i) => ({ id: i + 1, name: b.name, abb: b.short, chapters: 50 }))
  } else {
    loading.value = true
    try {
      const list = await cmd<Book[]>(CMD.bibleBooks)
      books.value = Array.isArray(list) ? list : []
    } catch (e) {
      showToast(String((e as Error)?.message ?? e), 'error')
    } finally {
      loading.value = false
    }
  }
  const first = books.value[0]
  if (first) await goBook(first, 1)
}

function pickVerse(v: number, e: MouseEvent): void {
  // 6.3 BD.pickVerse：Shift+点 = 从锚点选连续范围；Ctrl/Meta+点 = 切换单节；
  // 普通单击：若锚点已「上膛」（anchorArmed=true）且点的是另一节 → 选两节之间的连续范围；否则单选这一节并重新上膛。
  if (e.shiftKey && anchor.value != null) {
    const a = Math.min(anchor.value, v)
    const z = Math.max(anchor.value, v)
    sel.value = new Set(verses.value.filter(([x]) => x >= a && x <= z).map(([x]) => x))
    anchorArmed.value = false
    return
  }
  if (e.ctrlKey || e.metaKey) {
    const set = new Set(sel.value)
    if (set.has(v)) set.delete(v)
    else set.add(v)
    sel.value = set
    anchor.value = v
    anchorArmed.value = false
    return
  }
  if (anchor.value != null && anchor.value !== v && anchorArmed.value) {
    const a = Math.min(anchor.value, v)
    const z = Math.max(anchor.value, v)
    sel.value = new Set(verses.value.filter(([x]) => x >= a && x <= z).map(([x]) => x))
    anchorArmed.value = false
    return
  }
  sel.value = new Set([v])
  anchor.value = v
  anchorArmed.value = true
}
function selectAll(): void {
  sel.value = new Set(verses.value.map(([v]) => v))
  anchor.value = null
  anchorArmed.value = false
}
function selectNone(): void {
  sel.value = new Set()
  anchor.value = null
  anchorArmed.value = false
}

async function addPicked(): Promise<void> {
  const b = curBook.value
  const arr = picked.value
  if (!b || !arr.length) return
  const ref = refText.value
  const vs = arr.map(([v, t]) => ({ ref: `${b.name} ${ch.value}:${v}`, v, t: cleanVerse(t) }))
  if (await itemAddBible(ref, vs)) {
    showToast(`已加入：${ref}（${vs.length} 节）`, 'info')
    closePanel()
  }
}

async function addWhole(): Promise<void> {
  const b = curBook.value
  const arr = verses.value
  if (!b || !arr.length) return
  const ref = `${b.name} ${ch.value}`
  const vs = arr.map(([v, t]) => ({ ref: `${b.name} ${ch.value}:${v}`, v, t: cleanVerse(t) }))
  if (await itemAddBible(ref, vs)) {
    showToast(`已加入：${ref}（${vs.length} 节）`, 'info')
    closePanel()
  }
}

/** P0-4：加入速查解析出的整段引用（6.3 addBibleChaptersToPlan：`创1-3` 每章一条，内容与经文库一致）。 */
async function addRange(): Promise<void> {
  const r = rangeRef.value
  if (!r) return
  const ok = await addBibleResolved(r)
  if (ok) closePanel()
}

async function copyPicked(): Promise<void> {
  const arr = picked.value
  if (!arr.length) return
  const text = `${refText.value}\n${arr.map(([v, t]) => `${v}. ${cleanVerse(t)}`).join('\n')}`
  // WebView2 里直接调 navigator.clipboard.writeText 会被拦（表现为选中经文后点「复制」没反应）；
  // 统一走 Tauri 后端的 clipboard_write_text（与诗歌本复制段落同一套），失败时才退回浏览器 API。
  if (!store.mock && await clipWriteText(text)) {
    showToast('已复制经文', 'info')
    return
  }
  try {
    await navigator.clipboard.writeText(text)
    showToast('已复制经文', 'info')
  } catch {
    showToast('复制失败', 'error')
  }
}

/** 6.3 alignToContent：圣经窗遮罩的左右内边距跟随中栏 .mid 矩形，弹窗贴在中栏下方而不是视口左缘。 */
function alignToContent(): number | null {
  const mask = maskEl.value
  const mid = document.querySelector<HTMLElement>('.mid')
  if (!mask || !mid) return null
  const r = mid.getBoundingClientRect()
  if (r.width < 480) return null
  mask.style.paddingLeft = String(Math.round(r.left)) + 'px'
  mask.style.paddingRight = String(Math.max(14, Math.round(window.innerWidth - r.right))) + 'px'
  mask.style.paddingBottom = PAD_B + 'px'
  return Math.round(r.width)
}

function clampSize(w: number, h: number): { w: number; h: number } {
  const maxW = Math.max(MIN_W, window.innerWidth - 28)
  const maxH = Math.max(MIN_H, window.innerHeight - 62 - PAD_B - 6)
  return { w: Math.round(Math.min(Math.max(MIN_W, w), maxW)), h: Math.round(Math.min(Math.max(MIN_H, h), maxH)) }
}

/** 6.3 applySize：有保存尺寸用保存值；否则宽度跟随中栏宽度。 */
function applySize(): void {
  const dlg = dialogEl.value
  if (!dlg) return
  const midW = alignToContent()
  let saved: { w?: number; h?: number } | null = null
  try { saved = JSON.parse(localStorage.getItem(SIZE_KEY) || 'null') } catch { saved = null }
  if (saved && saved.w && saved.h) {
    const s = clampSize(Number(saved.w), Number(saved.h))
    dlg.style.width = s.w + 'px'
    dlg.style.height = s.h + 'px'
  } else {
    dlg.style.width = midW ? midW + 'px' : ''
    dlg.style.height = ''
  }
}

function onWindowResize(): void { applySize() }

let gripDrag: { x0: number; y0: number; w0: number; h0: number } | null = null
/** 6.3 mountGrip：右下角手柄拖曳改尺寸，松手落 localStorage。 */
function onGripDown(e: PointerEvent): void {
  const dlg = dialogEl.value
  if (!dlg) return
  e.preventDefault()
  gripDrag = { x0: e.clientX, y0: e.clientY, w0: dlg.offsetWidth, h0: dlg.offsetHeight }
  const grip = e.currentTarget as HTMLElement
  try { grip.setPointerCapture(e.pointerId) } catch { /* 不支持指针捕获时忽略 */ }
  const mv = (ev: PointerEvent): void => {
    if (!gripDrag || !dialogEl.value) return
    const s = clampSize(gripDrag.w0 + ev.clientX - gripDrag.x0, gripDrag.h0 + ev.clientY - gripDrag.y0)
    dialogEl.value.style.width = s.w + 'px'
    dialogEl.value.style.height = s.h + 'px'
  }
  const up = (): void => {
    if (dialogEl.value) {
      try { localStorage.setItem(SIZE_KEY, JSON.stringify(clampSize(dialogEl.value.offsetWidth, dialogEl.value.offsetHeight))) } catch { /* 写不进则忽略 */ }
    }
    gripDrag = null
    document.removeEventListener('pointermove', mv, true)
    document.removeEventListener('pointerup', up, true)
  }
  document.addEventListener('pointermove', mv, true)
  document.addEventListener('pointerup', up, true)
}

function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape' && store.panel === 'bible') {
    e.preventDefault()
    e.stopPropagation()
    closePanel()
  }
}

onMounted(() => {
  void loadVersions()
  void loadBooks()
  document.addEventListener('keydown', onKey, true)
  window.addEventListener('resize', onWindowResize)
  void nextTick(applySize)
})
onBeforeUnmount(() => {
  document.removeEventListener('keydown', onKey, true)
  window.removeEventListener('resize', onWindowResize)
})
</script>

<template>
  <div ref="maskEl" class="bmodal on" id="bibleModal" @click.self="closePanel">
    <div ref="dialogEl" class="bdialog" id="bibleDialog">
      <div class="bdhead">
        <span class="bdtitle">圣经</span>
        <span class="bdvertext" id="bdVerText">{{ verName }}</span>
        <span class="bdspacer"></span>
        <button class="bdclose" id="bdClose" title="关闭" @click="closePanel">×</button>
      </div>
      <div class="bdtoolbar">
        <div class="bdver" id="bdVerWrap">
          <select :value="curVer" title="经文库（版本）" @change="switchVer">
            <option v-for="v in (verList.length ? verList : [{ key: '', name: '中文和合本' }])" :key="v.key" :value="v.key">{{ v.name }}</option>
          </select>
        </div>
        <div class="bdfilters" id="bdFilters">
          <button :class="{ on: filter === 'all' }" @click="filter = 'all'">全部</button>
          <button :class="{ on: filter === 'ot' }" @click="filter = 'ot'">旧约</button>
          <button :class="{ on: filter === 'nt' }" @click="filter = 'nt'">新约</button>
        </div>
        <div class="bdsearch">
          <input id="bdQuery" v-model="bq" placeholder="速查：约3:16 / 诗23 / 创1:1-3；也可输书卷名" @keyup.enter="runQuery">
          <button id="bdQueryBtn" @click="runQuery">查询</button>
        </div>
        <div class="bdacts">
          <button id="bdWhole" class="primary" :disabled="!verses.length" @click="addWhole">整章加入</button>
          <button id="bdAdd" :disabled="!picked.length" @click="addPicked">加入节选</button>
          <button id="bdCopy" :disabled="!picked.length" @click="copyPicked">复制</button>
        </div>
      </div>
      <!-- P0-4：速查/多章整段（创1-3）→ 一键按章加入节目单（不写经文库） -->
      <div v-if="rangeRef" class="bdrange" id="bdRangeBar">
        <span>速查到整段：<b id="bdRangeLabel">{{ rangeLabel }}</b>（{{ rangeCount }} 节）</span>
        <button id="bdRangeAdd" class="primary" @click="addRange">
          加入整段（{{ Number(rangeRef.ch2) > Number(rangeRef.ch1) ? Number(rangeRef.ch2) - Number(rangeRef.ch1) + 1 + ' 章' : rangeCount + ' 节' }}）
        </button>
      </div>
      <div class="bdbody">
        <!-- W9b：关键词/引用搜索命中（6.3 速查结果；点一条跳到那节并选中） -->
        <div v-if="hits.length" class="bdpreview" id="bdHits" style="margin-bottom: 8px; max-height: 170px; overflow: auto">
          <div class="bdcolh" style="margin-bottom: 4px">搜索命中 {{ hits.length }} 节 <button class="bdselbtn" @click="hits = []">收起</button></div>
          <div v-for="(h, i) in hits" :key="i" class="bdverseitem" style="cursor: pointer" @click="jumpHit(h)">
            <b>{{ h.book }} {{ h.ch }}:{{ h.v }}</b> {{ cleanVerse(h.t) }}
          </div>
        </div>
        <section class="bdcol bdbooksrow">
          <div class="bdcolh">书卷 <small id="bdBookInfo">共 {{ books.length }} 卷</small></div>
          <div class="bdgrid bdbooks" id="bdBooks">
            <button
              v-for="b in shownBooks"
              :key="b.id"
              class="bdbook"
              :class="{ on: curBook && curBook.id === b.id }"
              :title="`${b.name}（${b.chapters} 章）`"
              :style="{ background: bookColor(b.id) }"
              @click="goBook(b, 1)"
            >{{ b.name }}</button>
          </div>
        </section>
        <div class="bdchaprow">
          <section class="bdcol">
            <div class="bdcolh">章 <small id="bdChapInfo">{{ curBook?.name ?? '' }} · 第 {{ ch }} 章</small></div>
            <div class="bdgrid bdchaps" id="bdChaps">
              <button
                v-for="c in chapters"
                :key="c"
                class="bdchap"
                :class="{ on: c === ch }"
                @click="curBook && goBook(curBook, c)"
              >{{ c }}</button>
            </div>
          </section>
          <section class="bdcol">
            <div class="bdcolh">
              节 <small id="bdVerseInfo">{{ loading ? '读取中…' : `第 ${ch} 章 · 共 ${verses.length} 节` }}</small>
              <button class="bdselbtn" @click="selectAll">全选</button>
              <button class="bdselbtn" @click="selectNone">全不选</button>
              <span class="bdspacer"></span>
              <span class="bdmode">点第一节，再点另一节 = 选连续范围；Ctrl/Shift 可多选</span>
            </div>
            <div class="bdgrid bdversegrid" id="bdVerses">
              <button
                v-for="[v] in verses"
                :key="v"
                class="bdverse"
                :class="{ on: sel.has(v) }"
                @click="pickVerse(v, $event)"
              >{{ v }}</button>
            </div>
          </section>
        </div>
        <!-- 2026-12-25：去掉底部“已选经文”预览框——选中时不再撑大经文框，也不在底下重复显示已选经节 -->
      </div>
      <div class="bdrsz" title="拖我调整大小" @pointerdown="onGripDown" />
    </div>
  </div>
</template>