<script setup lang="ts">
// 首页：场次列表（6.3 console.html `#home` 结构原样；W2：真 core——打开/新建/改名/删除/搜索接通）
// W9b：批量管理（6.3 setManage/syncSelBar/togglePick/delPicked：管理/全选/反选/删除所选/退出管理）+ ⚙/◐ 面板（挂 SetPanel/ThemePanel）
import { computed, reactive, ref, watch } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { askConfirm, gotoNav, openCtx, openHp, openInbox, openPanel, openSession, openTransferMenu, sessionClearCover, sessionCopy, sessionReorder, sessionSetCover, showToast, store } from '../stores/console'
import { saveFavorite } from '../lib/favorites'
import { phOf } from '../mock/mock'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { coverLibraryList, shellWindow } from '../lib/shell'
import { coverLibCategories, coverLibCountLabel, filterCoverLib, type CoverLibItem } from '../lib/coverLib'
import { homeCardTitle, normalizeCurrentSession } from '../lib/planTitle'
import SetPanel from '../components/modals/SetPanel.vue'
import ThemePanel from '../components/modals/ThemePanel.vue'
import ThemeTrigger from '../components/ThemeTrigger.vue'

/** 2026-12-28：首页「互联」右键 → 手机端入口 / 设置节目单背景。 */
function onHomePhoneCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [
    { label: '📱 打开手机端入口', run: () => openHp() },
    { label: '🖼 设置节目单背景…', run: () => openPanel('programbg') },
  ])
}

const q = ref('')
/** T02：当前已加载场次卡片标题跟随归一 plan.name（快照就绪后生效），其余卡片保持 meta 展示。 */
function cardTitle(x: { id: string; name: string }): string {
  const activeId = normalizeCurrentSession(store.ui.currentSession)
  const active = !!activeId && x.id === activeId && store.planSeq > 0
  return homeCardTitle(x.name, active, store.plan?.name)
}
const list = computed(() => {
  const kw = q.value.trim().toLowerCase()
  if (!kw) return store.sessions
  return store.sessions.filter((s) => String(s.name || '').toLowerCase().includes(kw))
})

// ---------- 首页全局搜索（6.3 runHomeGlobalSearch：场次名 / 节目·歌曲名 / 内容（歌词·经文），跨全部场次） ----------
interface GHit {
  kind: string
  sessionId: string
  sessionName: string
  itemIndex: number
  itemName: string
  pageIndex: number
  text: string
  itemType?: string
}
const ghits = ref<GHit[]>([])
const gtotal = ref(0)
const gsearching = ref(false)
const gq = ref('') // 已提交搜索的词（防抖后），高亮用
let gseq = 0
let gtimer: number | undefined

watch(q, (nv) => {
  const qRaw = nv.trim()
  window.clearTimeout(gtimer)
  gq.value = qRaw
  if (!qRaw) {
    gseq++
    ghits.value = []
    gtotal.value = 0
    gsearching.value = false
    return
  }
  gsearching.value = true
  const seq = ++gseq
  gtimer = window.setTimeout(() => void runGlobal(qRaw, seq), 120)
})

async function runGlobal(qRaw: string, seq: number): Promise<void> {
  if (store.mock) {
    const kw = qRaw.toLowerCase()
    if (seq === gseq) {
      ghits.value = store.sessions
        .filter((s) => String(s.name || '').toLowerCase().includes(kw))
        .map((s) => ({ kind: 'session', sessionId: s.id, sessionName: s.name, itemIndex: 0, itemName: '', pageIndex: 0, text: s.at || '' }))
      gtotal.value = ghits.value.length
      gsearching.value = false
    }
    return
  }
  try {
    const r = await cmd<{ total?: number; hits?: GHit[] }>(CMD.searchGlobal, { q: qRaw })
    if (seq !== gseq) return
    ghits.value = Array.isArray(r?.hits) ? r!.hits! : []
    gtotal.value = Number(r?.total) || 0
  } catch (e) {
    if (seq === gseq) {
      ghits.value = []
      gtotal.value = 0
      showToast('搜索失败：' + String((e as Error)?.message ?? e), 'error')
    }
  } finally {
    if (seq === gseq) gsearching.value = false
  }
}

const gterms = computed(() => gq.value.split(/\s+/).filter(Boolean))
const sessHits = computed(() => ghits.value.filter((h) => h.kind === 'session'))
const itemHits = computed(() => ghits.value.slice(0, 240).filter((h) => h.kind === 'item'))
const contentHits = computed(() => ghits.value.slice(0, 240).filter((h) => h.kind === 'content'))
const hCountText = computed(() => {
  if (!q.value.trim()) return `${list.value.length} 场`
  if (gsearching.value) return '正在搜索…'
  return gtotal.value ? `找到 ${gtotal.value} 条结果 · ${sessHits.value.length} 场` : `没有找到「${gq.value}」`
})

/** 6.3 HSEARCH_TYPE_LABEL */
function typeLabel(t?: string): string {
  return t === 'poem' ? '歌曲' : t === 'bible' ? '经文' : t === 'video' ? '视频' : t === 'audio' ? '音频' : '节目'
}
/** 6.3 hMark：把命中词切成 <mark> 段（Vue 模板里渲染，不走 v-html） */
function markParts(text: string, terms: string[]): { t: string; m: boolean }[] {
  const s = String(text ?? '')
  if (!s || !terms.length) return [{ t: s, m: false }]
  const rx = terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).filter(Boolean).join('|')
  if (!rx) return [{ t: s, m: false }]
  const re = new RegExp('(' + rx + ')', 'gi')
  const out: { t: string; m: boolean }[] = []
  let last = 0
  for (const m of s.matchAll(re)) {
    if (m.index > last) out.push({ t: s.slice(last, m.index), m: false })
    out.push({ t: m[0], m: true })
    last = m.index + m[0].length
  }
  if (last < s.length) out.push({ t: s.slice(last), m: false })
  return out
}
/** 场次命中行的小字：at · N 项（项数从当前场次列表里取） */
function sessMeta(h: GHit): string {
  const s = store.sessions.find((x) => x.id === h.sessionId)
  const at = h.text || s?.at || ''
  return `${at}${at ? ' · ' : ''}${s?.count ?? 0} 项`
}
/** 6.3 #hResults 行点击：打开场次 → 跳到对应项/页 */
async function onHitClick(h: GHit): Promise<void> {
  try {
    await openSession(h.sessionId)
    if (h.kind !== 'session') await gotoNav(h.itemIndex, h.kind === 'content' ? h.pageIndex : undefined)
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}

// 6.3 #hDlg 通用对话框：新建场次 / 改名 / 删除确认
const dlg = reactive({ open: false, mode: '' as '' | 'new' | 'rename' | 'del', title: '', value: '', target: '', danger: false })

function openNew(): void {
  dlg.mode = 'new'
  dlg.title = '新建场次'
  dlg.value = ''
  dlg.target = ''
  dlg.danger = false
  dlg.open = true
}
function openRename(x: { id: string; name: string }): void {
  dlg.mode = 'rename'
  dlg.title = '编辑场次：改名字 / 换封面'
  dlg.value = x.name
  dlg.target = x.id
  dlg.danger = false
  dlg.open = true
  loadCoverLib()
}

// P0-5：场次封面（6.3 01-core-p3 hEditDlg）：换封面（选图 → core 居中裁 16:9 存 thumbs/<id>.jpg）/ 去掉封面 / 复制场次。
const brokenCovers = ref<Set<string>>(new Set())
function coverSrc(x: { id: string; thumbFile?: string; thumbAt?: number }): string | null {
  if (store.mock || !x.thumbFile || brokenCovers.value.has(x.id)) return null
  return `${convertFileSrc(x.thumbFile)}?v=${encodeURIComponent(String(x.thumbAt ?? 0))}`
}
function onCoverError(id: string): void {
  const s = new Set(brokenCovers.value)
  s.add(id)
  brokenCovers.value = s
}
const dlgCover = computed(() => store.sessions.find((x) => x.id === dlg.target))
const dlgCoverSrc = computed(() => {
  const x = dlgCover.value
  return x ? coverSrc({ id: x.id, thumbFile: x.thumbFile, thumbAt: x.thumbAt }) : null
})

// 2026-12-28：编辑场次大窗内置「封面图库」列表（一排 10 张、可视 5 排=45 张全部同屏）；点缩略图直接套用，仍可「使用本地图片」自选
const coverPickedPath = ref('')
const coverLib = ref<CoverLibItem[]>([])
const coverLibLoading = ref(false)
const coverLibCat = ref('全部')
const coverLibCats = computed(() => coverLibCategories(coverLib.value))
const coverLibShown = computed(() => filterCoverLib(coverLib.value, coverLibCat.value))
const coverLibCount = computed(() => coverLibCountLabel(coverLib.value.length, coverLibShown.value.length, coverLibCat.value))
function coverLibUrl(path: string): string {
  return convertFileSrc(path)
}
function loadCoverLib(): void {
  coverLibCat.value = '全部'
  coverPickedPath.value = ''
  if (store.mock) {
    coverLib.value = []
    coverLibLoading.value = false
    return
  }
  coverLibLoading.value = true
  coverLibraryList()
    .then((list) => {
      coverLib.value = list
    })
    .catch(() => {
      coverLib.value = []
    })
    .finally(() => {
      coverLibLoading.value = false
    })
}

async function applyCoverPath(path: string): Promise<boolean> {
  if (!dlg.target || !path) return false
  if (await sessionSetCover(dlg.target, path)) {
    const s = new Set(brokenCovers.value)
    s.delete(dlg.target)
    brokenCovers.value = s
    coverPickedPath.value = path
    showToast('已更换封面（居中裁 16:9，800×450）', 'info')
    return true
  }
  return false
}

async function pickLocalCover(): Promise<void> {
  if (!dlg.target || store.mock) return
  try {
    const pickedFile = await openDialog({
      multiple: false,
      title: '选择场次封面图片',
      filters: [{ name: '图片', extensions: ['jpg', 'jpeg', 'png', 'webp', 'bmp'] }],
    })
    const path = Array.isArray(pickedFile) ? pickedFile[0] : pickedFile
    if (!path) return
    await applyCoverPath(String(path))
  } catch (e) {
    showToast('换封面失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

async function clearCover(): Promise<void> {
  if (!dlg.target || store.mock) return
  if (await sessionClearCover(dlg.target)) {
    coverPickedPath.value = ''
    showToast('已去掉封面', 'info')
  }
}
function openDel(x: { id: string; name: string }): void {
  dlg.mode = 'del'
  dlg.title = '删除场次'
  dlg.value = x.name
  dlg.target = x.id
  dlg.danger = true
  dlg.open = true
}

async function dlgOk(): Promise<void> {
  const mode = dlg.mode
  const v = dlg.value.trim()
  dlg.open = false
  try {
    if (store.mock) {
      if (mode === 'new' && v) store.sessions.push({ id: 'mock-' + Date.now(), name: v, at: '', count: 0 })
      else if (mode === 'rename' && v) {
        const s = store.sessions.find((x) => x.id === dlg.target)
        if (s) s.name = v
      } else if (mode === 'del') store.sessions = store.sessions.filter((x) => x.id !== dlg.target)
      return
    }
    if (mode === 'new') {
      await cmd(CMD.sessionNew, { name: v || '新场次' })
    } else if (mode === 'rename') {
      if (v) await cmd(CMD.sessionRename, { id: dlg.target, name: v })
    } else if (mode === 'del') {
      await cmd(CMD.sessionDelMany, { ids: [dlg.target] })
    }
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}

async function onOpen(id: string): Promise<void> {
  try {
    await openSession(id)
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}

async function onCopy(x: { id: string; name: string }): Promise<void> {
  if (store.mock) {
    store.sessions.unshift({ id: 'mock-copy-' + Date.now(), name: `${x.name} 副本`, at: '', count: 0 })
    showToast(`已复制场次：《${x.name}》副本`, 'info')
    return
  }
  try {
    if (await sessionCopy(x.id)) showToast(`已复制场次：《${x.name}》副本（节目/背景/模板引用独立）`, 'info')
  } catch (e) {
    showToast('复制失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

/** 收件箱角标（6.3 #inboxBadgeHome：有未读才显示，>99 显示 99+）。 */
const inboxBadge = (): string => (store.inbox.unread > 0 ? (store.inbox.unread > 99 ? '99+' : String(store.inbox.unread)) : '')
const inboxShow = (): string => (store.inbox.unread > 0 ? 'inline-block' : 'none')

// ---------- W9b：批量管理（6.3 setManage / syncSelBar / togglePick / delPicked） ----------
const manage = ref(false)
const picked = ref<Set<string>>(new Set())
const allChecked = computed(() => list.value.length > 0 && list.value.every((x) => picked.value.has(x.id)))
const pickCount = computed(() => list.value.filter((x) => picked.value.has(x.id)).length)

function toggleManage(): void {
  manage.value = !manage.value
  if (!manage.value) picked.value = new Set()
}
function togglePick(x: { id: string }): void {
  const s = new Set(picked.value)
  if (s.has(x.id)) s.delete(x.id)
  else s.add(x.id)
  picked.value = s
}
function onCardClick(x: { id: string }): void {
  if (manage.value) {
    togglePick(x)
    return
  }
  void onOpen(x.id)
}
/** 2026-12-28：首页场次卡右键 → 把整个节目单收藏起来（原场次删了收藏还在）。 */
function onCardCtx(e: MouseEvent, x: { id: string; name: string; count?: number }): void {
  e.preventDefault()
  e.stopPropagation()
  openCtx(e, [
    {
      label: `★ 收藏整个节目单（${x.count || 0} 项）`,
      run: () => void saveFavorite({ kind: 'session', sessionId: x.id, name: x.name }),
    },
  ])
}
// ---------- P1-1：首页卡片拖动排序（6.3 Home draggable → 写 sessions/index.json，提示「已保存顺序」） ----------
const dragId = ref<string | null>(null)
const dragOverId = ref<string | null>(null)
function canDragCards(): boolean {
  return !manage.value && !q.value.trim() && !store.mock
}
function onCardDragStart(e: DragEvent, x: { id: string }): void {
  if (!canDragCards()) {
    e.preventDefault()
    return
  }
  dragId.value = x.id
  dragOverId.value = null
  try {
    e.dataTransfer!.effectAllowed = 'move'
    e.dataTransfer!.setData('text/plain', x.id)
  } catch { /* ignore */ }
}
function onCardDragOver(e: DragEvent, x: { id: string }): void {
  if (!dragId.value) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'move'
  dragOverId.value = dragId.value === x.id ? null : x.id
}
function onCardDrop(e: DragEvent, x: { id: string }): void {
  const fromId = dragId.value
  dragId.value = null
  dragOverId.value = null
  if (!fromId || fromId === x.id) return
  e.preventDefault()
  const from = store.sessions.findIndex((s) => s.id === fromId)
  const to = store.sessions.findIndex((s) => s.id === x.id)
  if (from < 0 || to < 0 || from === to) return
  const arr = [...store.sessions]
  const [moved] = arr.splice(from, 1)
  arr.splice(to, 0, moved)
  store.sessions = arr
  void sessionReorder(arr.map((s) => s.id))
}
function onCardDragEnd(): void {
  dragId.value = null
  dragOverId.value = null
}

function onAllChk(e: Event): void {
  const on = (e.target as HTMLInputElement).checked
  const s = new Set(picked.value)
  for (const x of list.value) {
    if (on) s.add(x.id)
    else s.delete(x.id)
  }
  picked.value = s
}
function invertPick(): void {
  const s = new Set(picked.value)
  for (const x of list.value) {
    if (s.has(x.id)) s.delete(x.id)
    else s.add(x.id)
  }
  picked.value = s
}
async function delPicked(): Promise<void> {
  const ids = list.value.filter((x) => picked.value.has(x.id)).map((x) => x.id)
  if (!ids.length) return
  const hasCur = !!store.currentSession && ids.includes(store.currentSession)
  const ok = await askConfirm(
    `删除所选 ${ids.length} 场？`,
    (hasCur ? '（里面包含当前打开的这一场，删完会回到场次列表）\n' : '') + '只删这些场次的文件，删了找不回来',
    '删除',
  )
  if (!ok) return
  try {
    await cmd(CMD.sessionDelMany, { ids })
    picked.value = new Set()
    showToast(`已删除 ${ids.length} 场`, 'info')
  } catch (e) {
    showToast('删除失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

/** ⚙ 设置 / ◐ 皮肤（首页顶栏两个按钮；6.3 面板是全局 DOM，这里在首页挂 SetPanel/ThemePanel） */
function toggleHomePanel(id: 'set' | 'theme'): void {
  store.panel = store.panel === id ? 'none' : id
}
</script>

<template>
  <div class="home on" :class="{ manage, searching: !!q.trim() }" id="home">
    <header data-tauri-drag-region="deep">
      <img class="logo" src="/assets/logo.png" alt="">
      <span class="brand">投屏控制台</span>
      <span class="sp"></span>
      <div class="hq"><i>⌕</i><input id="hqSearch" v-model="q" placeholder="搜场次 / 节目 / 内容…" title="全局搜索：场次名、节目名、歌曲名和正文内容"></div>
      <button id="hTransfer" title="转移 ▾：导入 / 导出 / 新版工程包 .pcast / 旧版工程包 .pect / PPT / 便携包" @click="openTransferMenu($event)">转移 ▾</button>
      <button id="hNew" class="pri" title="新建场次" @click="openNew">＋ 新建场次</button>
      <button id="hManage" :class="{ on: manage }" :style="manage ? { background: 'var(--acc-bg)', borderColor: 'var(--acc)', color: 'var(--acc-ink)' } : undefined" title="批量管理：勾几张一起删" @click="toggleManage">{{ manage ? '退出管理' : '管理' }}</button>
      <button id="tInboxHome" title="收件箱：手机投过来的文字 / 视频 / 音乐 / PPT" @click="openInbox">收件箱<em class="ibx-badge" id="inboxBadgeHome" :style="{ display: inboxShow() }">{{ inboxBadge() }}</em></button>
      <button id="hPhone" title="互联：同一 Wi-Fi 扫码即可翻页 / 上传 / 看投屏；右键设置节目单背景" @click="openHp" @contextmenu="onHomePhoneCtx">互联</button>
      <button id="hSet" title="软件设置（默认字号/字体）" style="padding:2px 8px;font-size:13px" @click="toggleHomePanel('set')">⚙</button>
      <ThemeTrigger id="hTheme" @click="toggleHomePanel('theme')" />
      <div class="wctl">
        <button id="hwMin" title="最小化" @click="shellWindow('minimize')"><svg class="wico" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/></svg></button>
        <button id="hwMax" title="最大化 / 还原" @click="shellWindow('maximize')"><svg class="wico" viewBox="0 0 24 24" aria-hidden="true"><rect x="4.5" y="8.5" width="11" height="11" rx="1.4"/><path d="M8.5 8.5V6.6A2.1 2.1 0 0 1 10.6 4.5h6.8A2.1 2.1 0 0 1 19.5 6.6v6.8a2.1 2.1 0 0 1-2.1 2.1h-1.9"/></svg></button>
        <button id="hwClose" class="wclose" title="关闭窗口" @click="shellWindow('close')"><svg class="wico" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg></button>
      </div>
    </header>
    <div class="hbody">
      <div class="hbar">
        <b id="hCount">{{ hCountText }}</b>
        <label class="hselall" id="hSelAllTop" :class="{ off: !list.length }" :title="allChecked ? '取消全选' : '全选当前列表里的场次'"><input type="checkbox" id="hSelAllChk" :checked="allChecked" :disabled="!list.length" @change="onAllChk"><span>全选</span></label>
      </div>
      <div class="hgrid" id="hGrid" v-show="!q.trim()">
        <div
          v-for="x in list"
          :key="x.id"
          class="hcard"
          :class="{ on: x.id === store.currentSession, pick: picked.has(x.id), dragging: dragId === x.id, dragover: dragOverId === x.id }"
          :data-id="x.id"
          :draggable="canDragCards()"
          @dragstart="onCardDragStart($event, x)"
          @dragover="onCardDragOver($event, x)"
          @dragleave="dragOverId === x.id ? (dragOverId = null) : null"
          @drop="onCardDrop($event, x)"
          @dragend="onCardDragEnd"
          @click="onCardClick(x)"
          @contextmenu.prevent.stop="onCardCtx($event, x)"
          @dblclick.stop="manage ? null : openRename(x)"
        >
          <div class="hcover">
            <img v-if="coverSrc(x)" class="hcover-img" :src="coverSrc(x)!" :alt="x.name" draggable="false" @error="onCoverError(x.id)">
            <span v-else class="ph">{{ phOf(x.name) }}</span>
          </div>
          <span class="hchk">✓</span>
          <div class="hmeta"><b>{{ cardTitle(x) }}</b><span>{{ x.at }} · {{ x.count || 0 }} 项</span></div>
          <div class="hact">
            <button data-a="copy" title="复制这一场" @click.stop="onCopy(x)">⧉</button>
            <button data-a="ren" title="编辑场次：改名字 / 换封面" @click.stop="openRename(x)">✎</button>
            <button data-a="del" class="del" title="删除" @click.stop="openDel(x)">✕</button>
          </div>
        </div>
      </div>
      <div class="hresults" :class="{ on: !!q.trim() }" id="hResults">
        <template v-if="q.trim()">
          <div v-if="gsearching" class="hres-empty">正在搜索…</div>
          <template v-else-if="ghits.length">
            <template v-if="sessHits.length">
              <div class="hres-sec"><span>场次名匹配</span><b>{{ sessHits.length }}</b></div>
              <div v-for="h in sessHits" :key="'s' + h.sessionId" class="hres-row" data-kind="sess" @click="onHitClick(h)">
                <div class="hres-cover"><span>{{ phOf(h.sessionName) }}</span></div>
                <div class="hres-main">
                  <div class="hres-name"><template v-for="(p, pi) in markParts(h.sessionName || '未命名', gterms)" :key="pi"><mark v-if="p.m">{{ p.t }}</mark><template v-else>{{ p.t }}</template></template></div>
                  <div class="hres-meta">{{ sessMeta(h) }}</div>
                </div>
                <span class="hres-go">打开 ›</span>
              </div>
            </template>
            <template v-if="itemHits.length">
              <div class="hres-sec"><span>节目 / 歌曲名匹配</span><b>{{ itemHits.length }}</b></div>
              <div v-for="(h, hi) in itemHits" :key="'i' + hi" class="hres-row" data-kind="item" @click="onHitClick(h)">
                <span class="hres-badge">{{ typeLabel(h.itemType) }}</span>
                <div class="hres-main">
                  <div class="hres-name"><template v-for="(p, pi) in markParts(h.itemName || '未命名', gterms)" :key="pi"><mark v-if="p.m">{{ p.t }}</mark><template v-else>{{ p.t }}</template></template></div>
                  <div class="hres-meta">{{ h.sessionName || '未命名' }} · 第 {{ h.itemIndex + 1 }} 项</div>
                </div>
                <span class="hres-go">打开 ›</span>
              </div>
            </template>
            <template v-if="contentHits.length">
              <div class="hres-sec"><span>内容匹配</span><b>{{ contentHits.length }}</b></div>
              <div v-for="(h, hi) in contentHits" :key="'c' + hi" class="hres-row" data-kind="content" @click="onHitClick(h)">
                <span class="hres-badge">内容</span>
                <div class="hres-main">
                  <div class="hres-snip"><template v-for="(p, pi) in markParts(h.text, gterms)" :key="pi"><mark v-if="p.m">{{ p.t }}</mark><template v-else>{{ p.t }}</template></template></div>
                  <div class="hres-meta">《{{ h.itemName || '未命名' }}》 · {{ h.sessionName || '未命名' }} · 第 {{ h.pageIndex + 1 }} 页</div>
                </div>
                <span class="hres-go">跳转 ›</span>
              </div>
            </template>
          </template>
          <div v-else class="hres-empty">没有找到「{{ gq }}」。<br>可以搜索场次名、节目名、歌曲名，或者歌词 / 经文正文。</div>
        </template>
      </div>
      <div class="hselbar" id="hSelBar">
        <b id="hSelInfo">已选 {{ pickCount }} 场</b>
        <span class="sp"></span>
        <button id="hSelInv" @click="invertPick">反选</button>
        <button id="hSelDel" class="danger" :disabled="!pickCount" @click="delPicked">删除所选</button>
        <button id="hSelExit" @click="toggleManage">退出管理</button>
      </div>
    </div>
  </div>

  <!-- 首页的 ⚙ 设置 / ◐ 皮肤 面板（6.3 面板是全局 DOM，首页也能开） -->
  <SetPanel v-if="store.panel === 'set'" />
  <ThemePanel v-if="store.panel === 'theme'" />

  <div class="hdialog" :class="{ on: dlg.open }" id="hDlg">
    <div class="hdbox" id="hDlgBox" :class="{ 'hd-edit': dlg.mode === 'rename' }">
      <!-- 2026-12-28：编辑场次 = 5 倍大窗：左封面/改名，下方「选择下面的封面图片」图库列表（一排10张·可视5排，45张全部同屏） -->
      <template v-if="dlg.mode === 'rename'">
        <div class="hde-head">
          <b>{{ dlg.title }}</b>
          <button type="button" class="hde-close" id="hdeClose" title="关闭" @click="dlg.open = false">✕</button>
        </div>
        <div class="hde-top">
          <div class="hdcover-prev hde-prev" id="hdCover">
            <img v-if="dlgCoverSrc" :src="dlgCoverSrc" alt="封面预览" draggable="false">
            <span v-else>{{ phOf(dlg.value || dlgCover?.name || '场次') }}</span>
          </div>
          <div class="hde-fields">
            <label class="hde-label" for="hdeName">场次名称</label>
            <input id="hdeName" v-model="dlg.value" maxlength="40" placeholder="例如：2026-12-07 主日崇拜" @keyup.enter="dlgOk">
            <div class="hde-acts">
              <button type="button" id="hdCoverClear" :disabled="!dlgCover?.thumb" @click="clearCover">去掉封面</button>
              <small>点下方图库里的图片即可换封面（自动居中裁 16:9，800×450）；当前封面立即显示在左侧预览，重开仍在。</small>
            </div>
          </div>
        </div>
        <div class="hde-lib" id="hdCoverLib">
          <div class="hde-lib-head">
            <b>选择下面的封面图片</b>
            <span class="cpick-cats">
              <button v-for="c in coverLibCats" :key="c" type="button" class="cpick-cat" :class="{ on: coverLibCat === c }" @click="coverLibCat = c">{{ c }}</button>
            </span>
            <span class="sp"></span>
            <span class="hde-lib-count" id="hdCoverCount">{{ coverLibCount }}</span>
            <button type="button" id="hdCoverLocal" class="cpick-local" @click="pickLocalCover">使用本地图片</button>
          </div>
          <div class="hde-lib-body" id="hdCoverBody">
            <div v-if="coverLibLoading" class="cpick-empty">正在读取封面图库…</div>
            <div v-else-if="!coverLibShown.length" class="cpick-empty">封面图库里还没有图片；可以点右上角「使用本地图片」自己选一张。</div>
            <div v-else class="hde-grid" id="hdCoverGrid">
              <button v-for="(it, i) in coverLibShown" :key="it.path + i" type="button" class="hde-item" :class="{ on: coverPickedPath === it.path }" :title="it.name" @click="applyCoverPath(it.path)">
                <img :src="coverLibUrl(it.path)" :alt="it.name" loading="lazy" draggable="false">
                <span>{{ it.name }}</span>
                <em v-if="coverPickedPath === it.path" class="hde-check">✓</em>
              </button>
            </div>
          </div>
        </div>
        <div class="hde-foot">
          <span class="hde-foot-tip">一排 10 张 · 可视 5 排，可在列表内滚动查看全部 {{ coverLib.length }} 张</span>
          <span class="sp"></span>
          <div class="hdbtns">
            <button type="button" @click="dlg.open = false">取消</button>
            <button type="button" class="primary" @click="dlgOk">确定</button>
          </div>
        </div>
      </template>
      <template v-else>
        <b>{{ dlg.title }}</b>
        <input v-model="dlg.value" maxlength="40" placeholder="例如：2026-12-07 主日崇拜" @keyup.enter="dlgOk">
        <div class="hdbtns">
          <button @click="dlg.open = false">取消</button>
          <button :class="{ danger: dlg.danger }" @click="dlgOk">确定</button>
        </div>
      </template>
    </div>
  </div>
</template>