<script setup lang="ts">
// 中栏底部全能搜索（6.3 `#omni` / initDockPanels 对位）：
// P0-2：① 节目单内已有节目按名/歌词/经文定位；② 经文引用（约3:16 / 诗23 / 创1:1-3 / 创1-3 全角可）直接智能加入，
// 多章「加入整段」按章加入（与 6.3 addBibleChaptersToPlan 一致）；③ 歌曲/经文关键词命中有高亮上下文。
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { addBibleResolved, gotoNav, itemAddBible, itemAddSong, resolveBibleRef, showToast, store, type AddSection } from '../stores/console'
import { cleanVerse } from '../lib/verseText'
import type { ResolvedBible } from '../lib/bibleClip'
import { findPlanHits, highlightParts, refActionLabel, refCountLabel, type PlanHit } from '../lib/omni'

interface SongHit { name: string; lib?: string; my?: boolean; sl?: boolean; sections?: { label?: string; lines?: string[] }[] }
interface VerseHit { book?: string; ref?: string; ch: number; v: number; t: string }

const q = ref('')
const has = ref(false)
const loading = ref(false)
const songs = ref<SongHit[]>([])
const verses = ref<VerseHit[]>([])
const planHits = ref<PlanHit[]>([])
const resolved = ref<ResolvedBible | null>(null)
const input = ref<HTMLInputElement | null>(null)
let timer: number | undefined
let seq = 0

function close(): void { has.value = false }

function sourceOf(s: SongHit): string {
  if (s.my) return s.lib || '默认歌库'
  if (s.sl) return '大歌库'
  return '内置歌库'
}

function resetHits(): void {
  songs.value = []
  verses.value = []
  planHits.value = []
  resolved.value = null
}

async function runSearch(): Promise<void> {
  const raw = q.value.trim()
  if (!raw) { has.value = false; resetHits(); return }
  if (store.mock) return
  const my = ++seq
  loading.value = true
  has.value = true
  planHits.value = findPlanHits(store.plan?.items ?? [], raw)
  try {
    const [s, b, rf] = await Promise.all([
      cmd<SongHit[]>(CMD.songsSearch, { q: raw }).catch(() => []),
      cmd<VerseHit[]>(CMD.bibleSearch, { kw: raw, limit: 30 }).catch(() => []),
      resolveBibleRef(raw),
    ])
    if (my !== seq) return
    songs.value = (Array.isArray(s) ? s : []).slice(0, 30)
    verses.value = (Array.isArray(b) ? b : []).slice(0, 30)
    resolved.value = rf
  } finally {
    if (my === seq) loading.value = false
  }
}

function onInput(): void {
  window.clearTimeout(timer)
  timer = window.setTimeout(() => void runSearch(), 200)
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape') { close(); return }
  if (e.key === 'Enter') {
    e.preventDefault()
    if (resolved.value) void addRef()
    else if (planHits.value.length) jumpTo(planHits.value[0])
  }
}
function onClear(): void {
  q.value = ''
  window.clearTimeout(timer)
  close()
  resetHits()
  input.value?.focus()
}

function jumpTo(h: PlanHit): void {
  void gotoNav(h.index, 0)
  close()
}

async function addRef(): Promise<void> {
  const r = resolved.value
  if (!r) return
  const ok = await addBibleResolved(r)
  if (ok) onClear()
}

async function addSong(s: SongHit): Promise<void> {
  const sections: AddSection[] = (s.sections ?? []).map((sec, i) => ({
    no: i + 1,
    label: sec.label ?? '',
    lines: (sec.lines ?? []).map(String),
  }))
  if (!sections.length) { showToast(`《${s.name}》没有分段歌词`, 'info'); return }
  // P0-3：我的歌库歌曲带来源歌库（中栏改词只回写我的歌库）；内置/大歌库带只读出处标记
  const lib = s.my ? sourceOf(s) : s.sl ? '大歌库' : '内置歌库'
  if (await itemAddSong(s.name, sections, lib)) showToast(`已加入歌曲：${s.name}`, 'info')
}

function verseRef(v: VerseHit): string {
  return v.ref || `${v.book ?? ''} ${v.ch}:${v.v}`.trim()
}
async function addVerse(v: VerseHit): Promise<void> {
  const ref = verseRef(v)
  if (await itemAddBible(ref, [{ ref, t: v.t }])) showToast(`已加入经文：${ref}`, 'info')
}

function firstPreviewText(r: ResolvedBible): string {
  const t = cleanVerse(String(r.entries?.[0]?.t ?? ''))
  return t.length > 42 ? t.slice(0, 42) + '…' : t
}

function onDocDown(e: PointerEvent): void {
  const el = e.target as HTMLElement | null
  if (el && el.closest('#omni')) return
  close()
}
onMounted(() => document.addEventListener('pointerdown', onDocDown, true))
onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', onDocDown, true)
  window.clearTimeout(timer)
})
</script>

<template>
  <div class="omni" id="omni" :class="{ has }">
    <div class="omni-bar">
      <span class="omni-ico">⌕</span>
      <input
        id="omniQ"
        ref="input"
        v-model="q"
        type="text"
        placeholder="搜节目 / 歌曲 / 经文，或直接输入引用（约3:16、创1-3）…"
        autocomplete="off"
        spellcheck="false"
        @input="onInput"
        @keydown="onKey"
      >
      <button id="omniClear" type="button" title="清空搜索" :hidden="!q" @click="onClear">×</button>
    </div>
    <div class="omni-pop" id="omniPop">
      <!-- P0-2：经文引用智能加入（Enter 直接加；多章整段按章加入） -->
      <div v-if="resolved" class="omni-group">
        <div class="omni-group-h"><b>经文引用</b><span>{{ refCountLabel(resolved) }} · Enter 直接加入</span></div>
        <button id="omniRefAdd" type="button" class="omni-item omni-ref" @click="addRef">
          <span class="oi-ic">经</span>
          <span class="oi-main">
            <b>{{ refActionLabel(resolved) }}</b>
            <em v-if="firstPreviewText(resolved)">{{ firstPreviewText(resolved) }}</em>
          </span>
          <span class="oi-plus">＋</span>
        </button>
      </div>
      <!-- P0-2：本场节目单内命中，点击定位 -->
      <div v-if="planHits.length" class="omni-group" id="omniPlanGroup">
        <div class="omni-group-h"><b>本场节目单</b><span>{{ planHits.length }} 项 · 点击定位</span></div>
        <button v-for="h in planHits" :key="'p' + h.index" type="button" class="omni-item" @click="jumpTo(h)">
          <span class="oi-ic">≡</span>
          <span class="oi-main">
            <b><template v-for="(p, k) in highlightParts(h.name, q)" :key="k"><mark v-if="p.hit" class="omni-hl">{{ p.text }}</mark><template v-else>{{ p.text }}</template></template></b>
            <em><template v-for="(p, k) in highlightParts(h.snippet, q)" :key="k"><mark v-if="p.hit" class="omni-hl">{{ p.text }}</mark><template v-else>{{ p.text }}</template></template></em>
          </span>
          <span class="oi-go">定位</span>
        </button>
      </div>
      <div class="omni-group">
        <div class="omni-group-h"><b>歌曲</b><span>{{ loading ? '…' : `${songs.length} 首` }}</span></div>
        <template v-if="songs.length">
          <button v-for="(s, i) in songs" :key="'s' + i" type="button" class="omni-item" @click="addSong(s)">
            <span class="oi-ic">♪</span>
            <span class="oi-main">
              <b><template v-for="(p, k) in highlightParts(s.name, q)" :key="k"><mark v-if="p.hit" class="omni-hl">{{ p.text }}</mark><template v-else>{{ p.text }}</template></template></b>
              <em>{{ (s.sections ?? []).length }} 段 · {{ sourceOf(s) }}<template v-if="s.sections?.[0]?.lines?.[0]"> · <template v-for="(p, k) in highlightParts(s.sections[0].lines[0], q)" :key="k"><mark v-if="p.hit" class="omni-hl">{{ p.text }}</mark><template v-else>{{ p.text }}</template></template></template></em>
            </span>
            <span class="oi-plus">＋</span>
          </button>
        </template>
        <div v-else class="omni-empty-row">{{ loading ? '搜索中…' : '没有匹配的歌曲' }}</div>
      </div>
      <div class="omni-group">
        <div class="omni-group-h"><b>经文</b><span>{{ loading ? '…' : `${verses.length} 节` }}</span></div>
        <template v-if="verses.length">
          <button v-for="(v, i) in verses" :key="'v' + i" type="button" class="omni-item" @click="addVerse(v)">
            <span class="oi-ic">经</span>
            <span class="oi-main">
              <b>{{ verseRef(v) }}</b>
              <em><template v-for="(p, k) in highlightParts(cleanVerse(v.t), q)" :key="k"><mark v-if="p.hit" class="omni-hl">{{ p.text }}</mark><template v-else>{{ p.text }}</template></template></em>
            </span>
            <span class="oi-plus">＋</span>
          </button>
        </template>
        <div v-else class="omni-empty-row">{{ loading ? '搜索中…' : '没有匹配的经文' }}</div>
      </div>
    </div>
  </div>
</template>