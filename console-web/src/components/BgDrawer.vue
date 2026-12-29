<script setup lang="ts">
// 背景/素材抽屉（6.3 `openDrawer('bg')` → `buildBgDrawer`：`.drawer.open.bgmode` + `#drawerQuery select` + `.libbar` + `.bggrid > .bgcell`）
// W5b 接真数据：`bgs.list`（已入库背景）+ `materials.load / materials.scan / materials.layout`（素材库）。
// T01：
// - 默认显示「素材库」tab，全量计数 + 分段加载（每批 60，滚动到底/点按钮继续加载，不再写死只列 60 张）；
// - 抽屉可拖右缘改宽、拖右下角改宽高（localStorage v11.drawerW.bg / v11.drawerH.bg），📌 只负责点外不关+toast（6.3 口径，不锁尺寸）；
// - 扫描/缩略图后台状态唯一真值 = core `MaterialsStatus` 推送 + 2.5s `materials.status` 轮询兜底（不碰 core 锁）；
// - 缩略图可视优先懒加载：IntersectionObserver(200px 预取) → `materials.ensureThumbs({ids})` 高优先队列；「全部补齐/重建」走低优先；
// - 缩略图 URL = convertFileSrc(绝对 cover) + `?v=thumbAt`，失败显示占位；素材卡片仍绝不在列表里实例化 video。
// W9b-2（A10）：分组 chips / 右键（声音开关+改分组）/ 左上 × 移出素材库 / 拖拽排序（双写 materials.reorder + settings.materialOrder）。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import type { MaterialsStatus } from '../ipc/types'
import { applyBg, askConfirm, closeDrawerMask, closePanel, noteMaterialsPollFail, setMaterialsStatus, showToast, store } from '../stores/console'
import { MaterialsLifecycle, isMaterialsFresh, needsThumb, phaseOf, scanButtonBusy, thumbVersion, uniqIds } from '../lib/materials'
import { materialRootsForLocalRoot, normalizeDirPath } from '../lib/mediaRoots'
import { itemPages } from '../lib/pages'
import { bgPathKey, normalizeBgSoundMap, setBgSoundInMap } from '../lib/bgSound'
import {
  clampDrawerHeight,
  clampDrawerWidth,
  defaultBgHeight,
  defaultBgWidth,
  readStoredNum,
  readStoredNumOrNull,
  resetBgDrawerSize,
  resolveStoredBgHeight,
  widthFromRightEdge,
} from '../lib/drawerResize'

interface RegItem {
  id: string
  name: string
  file: string
  thumb?: string
  bytes?: number
}
interface LibItem {
  id: string
  name: string
  path: string
  cover?: string
  thumbAt?: number
  thumbSrc?: string
  thumbFailAt?: number
  kind?: string
  seconds?: number
  size?: number
  group?: string
  width?: number
  height?: number
  duplicate?: boolean
}
interface LibStats {
  scanned?: number
  accepted?: number
  kept?: number
  duplicates?: number
  pathDuplicates?: number
  contentDuplicates?: number
  removed?: number
  rejected?: Record<string, number>
}

const DEF_GROUPS = ['常用', '风景', '舞台灯效', '节日']
const W_KEY = 'v11.drawerW.bg'
const H_KEY = 'v11.drawerH.bg'

/** T01：默认进素材库 tab（6.3 口径；已入库背景/自定义目录书签仍可切回） */
const tab = ref<'reg' | 'lib' | 'dir'>('lib')
/** P1-7：从页卡进入背景抽屉时的作用域——默认只改这一页，可选改成整个节目（全部 N 页）。 */
const scopeAll = ref(false)
const pageCount = computed(() => Math.max(1, itemPages(store.plan, store.ui).length))
const q = ref('')
/** 仅代表 materials.scan 启动 RPC 在途（真正扫描中状态看 store.materials.phase） */
const starting = ref(false)
const regItems = ref<RegItem[]>([])
const libItems = ref<LibItem[]>([])
const libGroups = ref<string[]>([])
const libStats = ref<LibStats | null>(null)
const libCols = ref(0)
const libGroup = ref('all')
const listEl = ref<HTMLElement | null>(null)
/** settings.json 里和素材库有关的两位：bgSound（视频出声开关，键=bgPathKey）+ materialOrder（拖拽排序） */
const bgSound = ref<Record<string, boolean>>({})
const materialOrder = ref<string[]>([])
/** 加载失败的缩略图 id（显示占位；重建后 thumbAt 变会自动清掉重试） */
const errIds = ref<Set<string>>(new Set())
const errThumbAt = new Map<string, number>()

type ItemEx = { bg?: string; pageBgs?: string[] }
const curItem = computed<ItemEx | null>(() => (store.plan.items[store.ui.itemIndex] as ItemEx | undefined) ?? null)
const curBg = computed(() => {
  const it = curItem.value
  if (!it) return ''
  if (store.bgPage >= 0) return (it.pageBgs ?? [])[store.bgPage] ?? ''
  return String(it.bg ?? '')
})
const curBase = computed(() => String(curBg.value).replace(/\\/g, '/').split('/').pop() ?? '')
const title = computed(() =>
  store.bgPage >= 0
    ? (scopeAll.value
        ? `整个节目的背景（全部 ${pageCount.value} 页，每页一致）`
        : `第 ${store.bgPage + 1} 页的背景（只改这一页）`)
    : '背景 / 素材',
)

// ---------------- 抽屉宽 / 高（6.3：图钉只管点外不关，不锁尺寸） ----------------
function viewportH(): number {
  return typeof window !== 'undefined' ? window.innerHeight : 800
}
function initW(): number {
  const iw = typeof window !== 'undefined' ? window.innerWidth : 1280
  return readStoredNum((k) => localStorage.getItem(k), W_KEY, defaultBgWidth(iw), (n) => clampDrawerWidth(n, iw))
}
function initHState(): { height: number; heightFull: boolean } {
  const raw = readStoredNumOrNull((k) => localStorage.getItem(k), H_KEY)
  return resolveStoredBgHeight(raw, viewportH())
}
const hInit = initHState()
const drawerW = ref(initW())
const drawerH = ref(hInit.height)
/** true = 默认全高（未拖过高度/已双击复位）：不写死内联 height，沿用 CSS height:100% */
const heightFull = ref(hInit.heightFull)
const drawerStyle = computed(() => ({
  width: `${drawerW.value}px`,
  ...(heightFull.value ? {} : { height: `${drawerH.value}px` }),
}))

let dragMode: 'w' | 'both' | null = null
function onResizeMove(ev: MouseEvent): void {
  if (!dragMode) return
  const iw = window.innerWidth
  const ih = window.innerHeight
  drawerW.value = widthFromRightEdge(ev.clientX, iw)
  if (dragMode === 'both') {
    heightFull.value = false
    drawerH.value = clampDrawerHeight(ev.clientY, ih)
  }
}
function onResizeUp(): void {
  if (!dragMode) return
  dragMode = null
  window.removeEventListener('mousemove', onResizeMove)
  window.removeEventListener('mouseup', onResizeUp)
  document.body.style.userSelect = ''
  document.body.style.cursor = ''
  try {
    localStorage.setItem(W_KEY, String(drawerW.value))
    localStorage.setItem(H_KEY, String(drawerH.value))
  } catch {
    /* 无存储时忽略 */
  }
}
function startResize(mode: 'w' | 'both'): void {
  dragMode = mode
  document.body.style.userSelect = 'none'
  document.body.style.cursor = mode === 'both' ? 'nwse-resize' : 'col-resize'
  window.addEventListener('mousemove', onResizeMove)
  window.addEventListener('mouseup', onResizeUp)
}
function onResizeWStart(e: MouseEvent): void {
  if (e.button !== 0) return
  startResize('w')
}
function onResizeBothStart(e: MouseEvent): void {
  if (e.button !== 0) return
  startResize('both')
}
/** 双击 #dresize / #dresizeBr：宽高与 localStorage 一并恢复默认尺寸 */
function resetSize(): void {
  const d = resetBgDrawerSize(window.innerWidth, window.innerHeight)
  drawerW.value = d.width
  drawerH.value = d.height
  heightFull.value = d.heightFull
  try {
    localStorage.setItem(W_KEY, String(d.width))
    localStorage.setItem(H_KEY, String(d.height))
  } catch {
    /* 无存储时忽略 */
  }
}
function clampAll(): void {
  const iw = window.innerWidth
  const ih = viewportH()
  drawerW.value = clampDrawerWidth(drawerW.value, iw)
  if (heightFull.value) drawerH.value = defaultBgHeight(ih)
  else drawerH.value = clampDrawerHeight(drawerH.value, ih)
}

function togglePin(): void {
  store.drawerPinned = !store.drawerPinned
  showToast(store.drawerPinned ? '抽屉已临时固定；点图钉取消' : '已取消固定', 'info')
}

function latestBgSound(): Record<string, boolean> {
  const v = store.settings && typeof store.settings === 'object' ? (store.settings as Record<string, unknown>).bgSound : null
  return v && typeof v === 'object' ? normalizeBgSoundMap(v) : bgSound.value
}
function sndOnFor(p?: string): boolean {
  const k = bgPathKey(p ?? '')
  return !!(k && latestBgSound()[k] === true)
}
watch(
  () => (store.settings && typeof store.settings === 'object' ? (store.settings as Record<string, unknown>).bgSound : null),
  (v) => {
    if (v && typeof v === 'object') bgSound.value = normalizeBgSoundMap(v)
  },
  { deep: true },
)

/** 6.3 render()：先按 settings.materialOrder 排（重扫素材库后仍保序），没列到的排后面。 */
const libSorted = computed(() => {
  const items = libItems.value
  const order = materialOrder.value
  if (!order.length) return items
  const pos = new Map(order.map((id, i) => [String(id), i]))
  return [...items].sort((a, b) => {
    const pa = pos.has(String(a.id)) ? (pos.get(String(a.id)) as number) : 1e9
    const pb = pos.has(String(b.id)) ? (pos.get(String(b.id)) as number) : 1e9
    return pa - pb
  })
})

const kw = computed(() => q.value.trim().toLowerCase())
const regShown = computed(() => (kw.value ? regItems.value.filter(i => (i.name || '').toLowerCase().includes(kw.value)) : regItems.value))
const libShown = computed(() =>
  libSorted.value.filter(
    i => (libGroup.value === 'all' || (i.group || '') === libGroup.value) && (!kw.value || (i.name || '').toLowerCase().includes(kw.value)),
  ),
)
// 6.3 口径：素材库/注册表一次性全量列出（不再分批「加载更多」）
const regPage = computed(() => regShown.value)
const libPage = computed(() => libShown.value)

// ---------- P1-7：自定义多目录书签（6.3 bgExtraDirs 目录下拉） ----------
interface DirEntry {
  name: string
  path: string
  kind: string
}
const BG_EXTRA_KEY = 'bgExtraDirs'
const extraDirs = ref<string[]>([])
const baseDirs = ref<{ label: string; path: string }[]>([])
/** 自定义书签：过滤掉与内置「视频目录/图片目录」重复的路径，避免下拉出现重复 option。 */
const customDirs = computed(() => {
  const base = new Set(baseDirs.value.map((d) => d.path))
  return extraDirs.value.filter((p) => !base.has(p))
})
const dirItems = ref<DirEntry[]>([])
const dirCurrent = ref('')
const dirLoading = ref(false)
function loadExtraDirs(): void {
  try {
    const raw = JSON.parse(localStorage.getItem(BG_EXTRA_KEY) || '[]')
    extraDirs.value = Array.isArray(raw) ? raw.map(String).filter(Boolean).slice(0, 20) : []
  } catch {
    extraDirs.value = []
  }
}
function saveExtraDirs(): void {
  try {
    localStorage.setItem(BG_EXTRA_KEY, JSON.stringify(extraDirs.value.slice(0, 20)))
  } catch { /* 无存储时忽略 */ }
}
function dirBaseName(p: string): string {
  const s = String(p || '').replace(/[\\/]+$/, '')
  return s.split(/[\\/]/).pop() || s
}
async function loadBaseDirs(): Promise<void> {
  if (store.mock) return
  try {
    const r = await invoke<{ path?: string }>('local_root_get')
    const root = normalizeDirPath(String(r?.path || '')).replace(/[\\/]+$/, '')
    if (!root) return
    baseDirs.value = [
      { label: '视频目录', path: `${root}/video` },
      { label: '图片目录', path: `${root}/image` },
    ]
  } catch { /* 读不到就不列基础目录 */ }
}
async function listDir(path: string): Promise<void> {
  const p = String(path || '').trim()
  if (!p) return
  dirLoading.value = true
  try {
    const r = await invoke<{ ok?: boolean; items?: DirEntry[] }>('bg_dir_list', { path: p })
    const items = Array.isArray(r?.items) ? r!.items! : []
    await allowAssetDirs(items.map(x => x.path))
    dirItems.value = items
    dirCurrent.value = p
    tab.value = 'dir'
  } catch (e) {
    showToast('读取文件夹失败：' + String((e as Error)?.message ?? e), 'error')
  }
  dirLoading.value = false
}
async function addBookmarkDir(): Promise<void> {
  let picked: string | string[] | null = null
  try {
    picked = await openDialog({ directory: true, multiple: false, title: '添加文件夹书签（背景/视频素材目录）' })
  } catch (e) {
    showToast('无法打开文件夹选择框：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  if (!picked || Array.isArray(picked)) return
  const dir = String(picked)
  if (!extraDirs.value.includes(dir)) {
    extraDirs.value = [dir, ...extraDirs.value].slice(0, 20)
    saveExtraDirs()
    showToast(`已添加文件夹书签：${dirBaseName(dir)}`, 'info')
  }
  await listDir(dir)
}
const dirShown = computed(() =>
  kw.value ? dirItems.value.filter((i) => (i.name || '').toLowerCase().includes(kw.value)) : dirItems.value,
)
const dirPage = computed(() => dirShown.value)
const shownTotal = computed(() => (tab.value === 'lib' ? libShown.value.length : tab.value === 'dir' ? dirShown.value.length : regShown.value.length))
const moreCount = computed(() => 0)
function loadMore(): void { /* 6.3：一次性全量加载，不再分页 */ }
function onListScroll(): void { /* 6.3：一次性全量加载，不再滚动分页 */ }
watch([tab, libGroup, kw], () => {
  nextTick(() => primeVisibleThumbs())
})

/** 6.3 reload()：只列「有素材」的分组（全部 + 有库存的分组），按当前 libGroup 计数。 */
const libChipGroups = computed(() => {
  const gs = ['all'].concat(libGroups.value.filter(g => g && g !== 'all' && libItems.value.some(i => (i.group || '') === g)))
  return gs.map(g => ({
    key: g,
    label: g === 'all' ? '全部' : g,
    count: libItems.value.filter(i => g === 'all' || (i.group || '') === g).length,
  }))
})
const libMenuGroups = computed(() => (libGroups.value.length ? libGroups.value : DEF_GROUPS))

const gridStyle = computed(() =>
  tab.value === 'lib' && libCols.value ? { gridTemplateColumns: `repeat(${libCols.value},minmax(0,1fr))` } : {},
)

function isAbsPath(p?: string): boolean {
  return /^(?:[A-Za-z]:[\\/]|\/)/.test(String(p ?? ''))
}
function fileUrl(p?: string): string {
  if (!p) return ''
  try {
    return convertFileSrc(String(p).replace(/\\/g, '/'))
  } catch {
    return ''
  }
}
/** T01 定案：绝对 cover + `?v=thumbAt`（thumbAt 变 → URL + img key 都换，WebView2 必重新加载） */
function thumbUrl(it: LibItem): string {
  const base = fileUrl(it.cover)
  if (!base) return ''
  const v = thumbVersion(it)
  return v ? `${base}?v=${v}` : base
}
const allowedDirs = new Set<string>()
function parentDirOf(p?: string): string {
  const s = String(p ?? '').replace(/\\/g, '/')
  const at = s.lastIndexOf('/')
  return at > 0 ? s.slice(0, at) : ''
}
/** 2026-12-28：素材库/注册表/目录里的绝对封面或图片路径可能不在当前 dataRoot（搬家后旧 materials.json 仍指旧 data/thumbs），
 * Tauri asset 协议会 403 → 缩略图全空。加载前把涉及的目录逐个动态加入 asset 白名单。 */
async function allowAssetDirs(paths: (string | undefined)[]): Promise<void> {
  if (store.mock) return
  const dirs = new Set<string>()
  for (const p of paths) {
    const d = parentDirOf(p)
    if (d && !allowedDirs.has(d)) dirs.add(d)
  }
  for (const d of dirs) {
    allowedDirs.add(d)
    try { await invoke('asset_allow_dir', { dir: d }) } catch { /* 命令不存在时旧逻辑继续 */ }
  }
}
function showCover(it: LibItem): boolean {
  return !!it.cover && isAbsPath(it.cover) && !errIds.value.has(String(it.id))
}

// ---------------- 扫描 / 缩略图后台状态（唯一真值 = store.materials；2.5s 轮询兜底） ----------------
const lifecycle = new MaterialsLifecycle()
const mStatus = computed(() => store.materials)
/** fresh 新鲜度时钟：每秒推进一次，保证 8s 过期后即使没有任何新事件也能自动解锁按钮 */
const freshClock = ref(Date.now())
const materialsFresh = computed(() =>
  isMaterialsFresh({
    connected: store.connected,
    pollFails: store.materialsPollFails,
    at: store.materialsAt,
    now: freshClock.value,
  }),
)
const scanBusy = computed(() => scanButtonBusy(mStatus.value, starting.value, materialsFresh.value))
const thumbsBusy = computed(() => materialsFresh.value && phaseOf(mStatus.value) === 'thumbs')

const scanLabel = computed(() => {
  if (starting.value && phaseOf(mStatus.value) === 'idle') return '正在启动扫描…'
  if (!materialsFresh.value) return '重新扫描'
  const s = mStatus.value
  const p = phaseOf(s)
  if (p === 'scan') return `正在扫描… ${s?.scanned ?? 0}`
  if (p === 'commit') return '正在写入索引…'
  if (p === 'thumbs') return '缩略图补全中…'
  return '重新扫描'
})
const thumbFixLabel = computed(() => {
  if (!materialsFresh.value) return '全部补齐/重建缩略图'
  const s = mStatus.value
  if (phaseOf(s) === 'thumbs') return `缩略图 ${s?.thumbDone ?? 0}/${s?.thumbTotal ?? 0}`
  return '全部补齐/重建缩略图'
})
/** 6.3 libStat 文案：扫描 N 个 · 保留 M 条 · 去重 D · 已移除 R [· 排除 E] */
function statText(items: LibItem[], st: LibStats | null): string {
  if (!st || !st.scanned) return `素材库 ${items.length} 条`
  const rej = Object.values(st.rejected ?? {}).reduce((n, k) => n + (Number(k) || 0), 0)
  return (
    `扫描 ${st.scanned} 个 · 保留 ${items.length} 条 · 去重 ${st.duplicates ?? 0}` +
    ` · 已移除 ${st.removed ?? 0}` +
    (rej ? ` · 排除 ${rej}` : '')
  )
}
const libStat = computed(() => {
  const s = mStatus.value
  const p = phaseOf(s)
  if (p === 'scan') {
    const h = s && s.hashTotal > 0 ? ` · 已哈希 ${s.hashed}/${s.hashTotal}` : ''
    return `正在扫描… 已发现 ${s?.scanned ?? 0} · 已接受 ${s?.accepted ?? 0}${h}`
  }
  if (p === 'commit') return `正在写入索引…（保留 ${s?.kept ?? s?.accepted ?? libItems.value.length} 条）`
  if (p === 'thumbs') {
    const f = s && s.thumbFailed ? ` · 失败 ${s.thumbFailed}` : ''
    return `缩略图补全中… ${s?.thumbDone ?? 0}/${s?.thumbTotal ?? 0}${f}`
  }
  const base = statText(libItems.value, libStats.value)
  if (s?.lastError) return `${base} · 最近错误：${s.lastError}`
  return base
})

async function loadReg(): Promise<void> {
  try {
    const r = await cmd<{ items?: RegItem[] }>(CMD.bgsList)
    const items = r?.items ?? []
    await allowAssetDirs(items.map(x => x.thumb))
    regItems.value = items
    store.bgFiles = regItems.value.map(i => i.file).filter(Boolean)
  } catch (e) {
    showToast('背景注册表读取失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

async function loadLib(): Promise<void> {
  try {
    const r = await cmd<{ items?: LibItem[]; cols?: number; groups?: string[]; stats?: LibStats | null }>(CMD.materialsLoad)
    const items = r?.items ?? []
    // 先放行所有封面所在目录，再渲染图片，避免第一波 img 请求 403 被误记为坏图
    await allowAssetDirs(items.flatMap((it) => [it.cover, it.path]))
    libItems.value = items
    errIds.value = new Set()
    errThumbAt.clear()
    libCols.value = Number(r?.cols ?? 0) || 0
    libGroups.value = Array.isArray(r?.groups) ? (r!.groups as unknown[]).map(String) : []
    libStats.value = r?.stats ?? null
    // 6.3：当前分组失效（没素材了/被改走）→ 回落「全部」
    if (libGroup.value !== 'all' && !libItems.value.some(i => (i.group || '') === libGroup.value)) libGroup.value = 'all'
    await nextTick()
    primeVisibleThumbs()
    autoBackfillAll()
  } catch (e) {
    showToast('素材库读取失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

async function loadSettings(): Promise<void> {
  try {
    const s = await cmd<{ bgSound?: Record<string, boolean>; materialOrder?: unknown[] }>(CMD.settingsGet)
    bgSound.value = s?.bgSound && typeof s.bgSound === 'object' ? s.bgSound : {}
    materialOrder.value = Array.isArray(s?.materialOrder) ? s!.materialOrder!.map(String) : []
  } catch {
    /* 读不到就用空表，不影响出列表 */
  }
}

// ---------------- 轮询兜底 + 状态机 ----------------
let pollTimer: number | undefined
let freshTimer: number | undefined
let pollInFlight = false
let finalizingJob = -1
let lastThumbsReload = 0

function withTimeout<T>(p: Promise<T>, ms: number, msg: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let done = false
    const t = window.setTimeout(() => {
      if (done) return
      done = true
      reject(new Error(msg))
    }, ms)
    p.then(
      (v) => {
        if (done) return
        done = true
        window.clearTimeout(t)
        resolve(v)
      },
      (e) => {
        if (done) return
        done = true
        window.clearTimeout(t)
        reject(e)
      },
    )
  })
}

async function refreshStatus(): Promise<MaterialsStatus | null> {
  if (store.mock) return null
  if (pollInFlight) return null
  pollInFlight = true
  try {
    const r = await withTimeout(cmd<{ ok?: boolean; status?: MaterialsStatus }>(CMD.materialsStatus, {}), 5000, 'materials.status 超时')
    const st = r?.status
    if (st) setMaterialsStatus(st) // 新鲜状态：同时把 materialsAt 更新为 now、materialsPollFails 归零
    return st ?? null
  } catch {
    noteMaterialsPollFail()
    // 不清空 store.materials：保留最后一份 status；fresh 会因断线/连续失败>=3/超过 8s 自动失效并解锁按钮，重连后 watch 立即补查
    return null
  } finally {
    pollInFlight = false
  }
}

async function finalizeOnce(st: MaterialsStatus): Promise<void> {
  const job = Number(st.job ?? 0) || 0
  if (finalizingJob === job) return
  finalizingJob = job
  requestedIds.clear()
  deferredIds.clear()
  await loadLib()
  await loadReg()
  if (st.lastError) {
    showToast(`素材任务失败：${st.lastError}`, 'error')
  } else if (st.lastResult) {
    showToast(`扫描完成：保留 ${st.lastResult.kept ?? libItems.value.length} 条`, 'info')
  }
  await nextTick()
  primeVisibleThumbs()
}

async function handleIncomingStatus(st: MaterialsStatus): Promise<void> {
  const step = lifecycle.onStatus(st)
  const p = phaseOf(st)
  if (p !== 'idle') starting.value = false // 后端已进入 active，启动瞬间结束
  if (step.finalize) {
    await finalizeOnce(st)
  } else if (step.reloadLib) {
    // thumbs 进行中：最多 4s 重读一次 materials.load，让正在生成的封面逐步显示
    const now = Date.now()
    if (now - lastThumbsReload >= 4000) {
      lastThumbsReload = now
      await loadLib()
    }
  } else if (p === 'idle' && deferredIds.size) {
    // 扫描中 deferred 的可视 id：回 idle 后重新排队
    for (const id of deferredIds) requestedIds.delete(id)
    deferredIds.clear()
    await nextTick()
    primeVisibleThumbs()
  }
  if (p === 'idle') autoBackfillAll()
}

watch(
  () => store.materials,
  (st) => {
    if (st) void handleIncomingStatus(st)
  },
  { immediate: true },
)

// ---------------- 可视优先懒加载补缩略图 ----------------
const requestedIds = new Set<string>()
const deferredIds = new Set<string>()
let pendingEnsure = new Set<string>()
let ensureTimer: number | undefined
let ensureInFlight = false

function queueVisibleThumb(id: string, force = false): void {
  const sid = String(id || '')
  if (!sid) return
  if (!force && requestedIds.has(sid)) return
  const it = libItems.value.find((x) => String(x.id) === sid)
  if (!it) return
  if (!force && !needsThumb(it, errIds.value)) return
  requestedIds.add(sid)
  pendingEnsure.add(sid)
  window.clearTimeout(ensureTimer)
  ensureTimer = window.setTimeout(() => {
    void flushEnsure()
  }, 150)
}

async function flushEnsure(): Promise<void> {
  if (!pendingEnsure.size || store.mock) return
  if (ensureInFlight) {
    window.clearTimeout(ensureTimer)
    ensureTimer = window.setTimeout(() => void flushEnsure(), 200)
    return
  }
  const ids = uniqIds([...pendingEnsure])
  pendingEnsure = new Set<string>()
  if (!ids.length) return
  ensureInFlight = true
  try {
    const r = await withTimeout(
      cmd<{ ok?: boolean; queued?: number; deferred?: boolean; status?: MaterialsStatus }>(CMD.materialsEnsureThumbs, { ids, force: false }),
      5000,
      'materials.ensureThumbs 超时',
    )
    if (r?.status) setMaterialsStatus(r.status)
    if (r?.deferred) {
      // 正在扫描/提交：记下来，等 idle 后重新触发（见 handleIncomingStatus）
      for (const id of ids) deferredIds.add(id)
    } else if ((r?.queued ?? 0) === 0) {
      // 后端判定无需补图（已有可用封面/24h 冷却内失败）：本次会话不再重复请求
    }
  } catch {
    // 请求失败不卡界面；下次重连/重开抽屉/滚动会再触发
    for (const id of ids) requestedIds.delete(id)
  } finally {
    ensureInFlight = false
    if (pendingEnsure.size) {
      window.clearTimeout(ensureTimer)
      ensureTimer = window.setTimeout(() => void flushEnsure(), 120)
    }
  }
}

/** 首屏 + 下一屏预取（最多 36 个），其余交给 IntersectionObserver 进入 200px 范围再请求 */
function primeVisibleThumbs(): void {
  if (tab.value !== 'lib' || store.mock) return
  // 6.3 一次性加载：不再只补首屏 36 张，整库缺图的一次性全部排队
  for (const it of libShown.value) {
    if (needsThumb(it, errIds.value)) queueVisibleThumb(String(it.id))
  }
}

/** 打开素材库时把整库缺封面的条目一次性排进补图队列（不再等滚到可视区才逐张生成，避免大片 ▣ 空占位） */
let autoBackfillDone = false
function autoBackfillAll(): void {
  if (autoBackfillDone || tab.value !== 'lib' || store.mock) return
  if (!materialsFresh.value || phaseOf(mStatus.value) !== 'idle') return
  const ids = libItems.value
    .filter((it) => needsThumb(it, errIds.value) && !requestedIds.has(String(it.id)))
    .map((it) => String(it.id))
  if (!ids.length) { autoBackfillDone = true; return }
  autoBackfillDone = true
  for (const id of ids) {
    requestedIds.add(id)
    pendingEnsure.add(id)
  }
  window.clearTimeout(ensureTimer)
  ensureTimer = window.setTimeout(() => void flushEnsure(), 250)
}

const cardEls = new Map<string, Element>()
let io: IntersectionObserver | null = null
function setCardEl(el: Element | null, id: string): void {
  const old = cardEls.get(id)
  if (old && old !== el) {
    io?.unobserve(old)
    cardEls.delete(id)
  }
  if (el) {
    cardEls.set(id, el)
    if (io) io.observe(el)
  }
}
function setupObserver(): void {
  if (io || typeof IntersectionObserver === 'undefined') return
  const root = listEl.value
  if (!root) return
  io = new IntersectionObserver(
    (entries) => {
      const order = new Map(libPage.value.map((it, i) => [String(it.id), i]))
      const vis: string[] = []
      for (const en of entries) {
        if (!en.isIntersecting) continue
        const id = (en.target as HTMLElement).dataset.id || ''
        if (id) vis.push(id)
      }
      vis.sort((a, b) => (order.get(a) ?? 1e9) - (order.get(b) ?? 1e9))
      for (const id of vis) queueVisibleThumb(id)
    },
    { root, rootMargin: '200px 0px', threshold: 0.01 },
  )
  for (const el of cardEls.values()) io.observe(el)
}

onMounted(() => {
  freshClock.value = Date.now()
  freshTimer = window.setInterval(() => {
    freshClock.value = Date.now()
  }, 1000)
  clampAll()
  void loadReg()
  void loadLib()
  void loadSettings()
  loadExtraDirs()
  void loadBaseDirs()
  void refreshStatus()
  pollTimer = window.setInterval(() => {
    void refreshStatus()
  }, 2500)
  window.addEventListener('resize', clampAll)
  document.addEventListener('pointerdown', onDocDown, true)
  window.addEventListener('keydown', onEsc)
  nextTick(() => {
    setupObserver()
    primeVisibleThumbs()
  })
})
onBeforeUnmount(() => {
  if (pollTimer) window.clearInterval(pollTimer)
  if (freshTimer) window.clearInterval(freshTimer)
  window.clearTimeout(ensureTimer)
  io?.disconnect()
  io = null
  cardEls.clear()
  window.removeEventListener('resize', clampAll)
  window.removeEventListener('mousemove', onResizeMove)
  window.removeEventListener('mouseup', onResizeUp)
  document.removeEventListener('pointerdown', onDocDown, true)
  window.removeEventListener('keydown', onEsc)
})

// bridge 断线重连：立即补查状态 + 刷新列表（断线/连续失败/超 8s 由 fresh 自动解锁；重连后拿到新状态恢复，phase=idle 收敛并解除旧 active）
watch(
  () => store.materialsReconnectSeq,
  () => {
    freshClock.value = Date.now()
    void refreshStatus()
    void loadLib()
  },
)

async function pickLocalRoot(): Promise<void> {
  let picked: string | string[] | null = null
  try {
    picked = await openDialog({ directory: true, multiple: false, title: '选择本地资源存放文件夹（类似 D:/date）' })
  } catch (e) {
    showToast('无法打开文件夹选择框：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  if (!picked || Array.isArray(picked)) return
  if (store.mock) {
    showToast('预览模式不改本地资源存放路径', 'info')
    return
  }
  try {
    const saved = await invoke<{ ok?: boolean; path?: string }>('local_root_set', { path: String(picked) })
    if (!saved || saved.ok === false) throw new Error('保存 hc.paths.json 失败')
    const curRoot = normalizeDirPath(saved.path || String(picked))
    const cur = await cmd<{ roots?: unknown }>(CMD.materialsLoad).catch(() => ({ roots: undefined }))
    const next = materialRootsForLocalRoot(curRoot, cur?.roots)
    await cmd(CMD.materialsSetRoots, { roots: next })
    tab.value = 'lib'
    showToast(`本地资源存放路径已保存为 ${curRoot}；正在重新扫描素材库，重启软件后全部生效`, 'info')
    if (scanBusy.value) {
      showToast('资源路径已保存；当前有扫描任务，稍后请点「重新扫描」', 'info')
      return
    }
    await rescan()
  } catch (e) {
    showToast('更改本地资源存放路径失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

function onDirSelChange(ev: Event): void {
  const el = ev.target as HTMLSelectElement | null
  if (!el) return
  const v = el.value
  if (v === '__pick__') {
    el.value = tab.value === 'dir' ? dirCurrent.value : tab.value
    void pickLocalRoot()
    return
  }
  if (v === '__add_dir__') {
    el.value = tab.value === 'dir' ? dirCurrent.value : tab.value
    void addBookmarkDir()
    return
  }
  if (v === 'reg' || v === 'lib') {
    tab.value = v
    return
  }
  // 自定义目录书签 / 基础目录：列出该文件夹里的图片/视频（不移动不改文件）
  void listDir(v)
}

async function rescan(): Promise<void> {
  if (scanBusy.value) return
  starting.value = true
  try {
    const r = await withTimeout(
      cmd<{ ok?: boolean; started?: boolean; busy?: boolean; job?: number; status?: MaterialsStatus }>(CMD.materialsScan, {}),
      6000,
      '启动扫描超时',
    )
    if (r?.status) {
      setMaterialsStatus(r.status)
    } else if (r?.started && r?.job) {
      // 乐观进入 scan 态（防 push 丢包瞬间按钮假解锁）；下一拍 poll/push 用后端真值覆盖
      const prev = store.materials
      const now = Date.now()
      setMaterialsStatus({
        ...(prev ?? {
          phase: 'idle',
          job: 0,
          scanned: 0,
          accepted: 0,
          kept: 0,
          duplicates: 0,
          removed: 0,
          hashed: 0,
          hashTotal: 0,
          thumbTotal: 0,
          thumbDone: 0,
          thumbFailed: 0,
          queuedHi: 0,
          queuedLo: 0,
          startedAt: 0,
          updatedAt: 0,
          finishedAt: 0,
          lastError: null,
          lastResult: null,
          recent: [],
        }),
        phase: 'scan',
        job: Number(r.job),
        startedAt: now,
        updatedAt: now,
        finishedAt: 0,
        scanned: 0,
        accepted: 0,
        hashed: 0,
        hashTotal: 0,
        lastError: null,
        lastResult: null,
      })
    }
    await refreshStatus()
  } catch (e) {
    showToast('素材库扫描失败：' + String((e as Error)?.message ?? e), 'error')
    await refreshStatus()
  } finally {
    starting.value = false
  }
}

async function fixAllThumbs(): Promise<void> {
  if (scanBusy.value || store.mock) return
  try {
    const r = await withTimeout(
      cmd<{ ok?: boolean; queued?: number; deferred?: boolean; status?: MaterialsStatus }>(CMD.materialsEnsureThumbs, {
        scope: 'all',
        force: true,
      }),
      6000,
      '启动缩略图补齐超时',
    )
    if (r?.status) setMaterialsStatus(r.status)
    errIds.value = new Set()
    errThumbAt.clear()
    requestedIds.clear()
    if (r?.deferred) {
      showToast('正在扫描，扫描结束后会自动补齐缩略图', 'info')
    } else {
      showToast('已开始后台补齐/重建缩略图（低优先级，投影播放时自动避让）', 'info')
    }
    await refreshStatus()
  } catch (e) {
    showToast('启动缩略图补齐失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

async function onCols(e: Event): Promise<void> {
  const n = Number((e.target as HTMLSelectElement).value) || 0
  libCols.value = n
  try {
    await cmd(CMD.materialsLayout, { cols: n })
    showToast(`素材库排版：${n ? n + ' 列' : '自动'}`, 'info')
  } catch {
    /* 排版写盘失败不影响预览 */
  }
}

function pick(file: string, name: string): void {
  void applyBg(file, name, store.bgPage >= 0 && scopeAll.value ? 'item' : 'page')
}

/** 缩略图加载失败：记录 id → 显示 ▣ 占位（不弹窗）；后端重建后 thumbAt 变会自动重试 */
function onImgErr(it: LibItem): void {
  const id = String(it.id)
  errThumbAt.set(id, Number(it.thumbAt ?? 0) || 0)
  const next = new Set(errIds.value)
  next.add(id)
  errIds.value = next
}
function onImgLoad(it: LibItem): void {
  const id = String(it.id)
  if (!errIds.value.has(id)) return
  const next = new Set(errIds.value)
  next.delete(id)
  errIds.value = next
  errThumbAt.delete(id)
}
function onRegImgErr(e: Event): void {
  const el = e.target as HTMLElement
  el.style.display = 'none'
}

// ---------- W9b-2（A10）：素材卡片右键菜单（6.3 openLibGroupMenu：声音开关 + 改分组）.libgmenu ----------
const libMenu = ref<{ x: number; y: number; it: LibItem } | null>(null)
function openLibMenu(e: MouseEvent, it: LibItem): void {
  e.preventDefault()
  e.stopPropagation()
  const x = Math.max(8, Math.min(e.clientX || 20, window.innerWidth - 250))
  const y = Math.max(8, Math.min(e.clientY || 20, window.innerHeight - 280))
  libMenu.value = { x, y, it }
}
function closeLibMenu(): void {
  libMenu.value = null
}
function onDocDown(e: MouseEvent): void {
  if (!libMenu.value) return
  const t = e.target as HTMLElement | null
  if (t && t.closest && t.closest('.libgmenu')) return
  closeLibMenu()
}
function onEsc(e: KeyboardEvent): void {
  if (e.key === 'Escape' && libMenu.value) closeLibMenu()
}

async function saveBgSound(path: string, on: boolean): Promise<boolean> {
  const k = bgPathKey(path)
  if (!k) return false
  const next = setBgSoundInMap(latestBgSound(), path, on)
  try {
    await cmd(CMD.settingsSet, { patch: { bgSound: next } })
    bgSound.value = next
    return true
  } catch (e) {
    showToast('保存声音设置失败：' + String((e as Error)?.message ?? e), 'error')
    return false
  }
}

async function onLibMenuSound(): Promise<void> {
  const m = libMenu.value
  if (!m) return
  const want = !sndOnFor(m.it.path)
  closeLibMenu()
  if (await saveBgSound(m.it.path, want)) {
    showToast(`「${m.it.name || '素材'}」声音：${want ? '已开启，播放时出声' : '已关闭，静音'}`, 'info')
  }
}

async function onLibMenuGroup(group: string): Promise<void> {
  const m = libMenu.value
  if (!m) return
  closeLibMenu()
  if (!group || group === (m.it.group || '')) return
  try {
    await cmd(CMD.materialsSetGroup, { id: m.it.id, group })
    await loadLib()
    showToast(`已移到「${group}」：${m.it.name || '素材'}`, 'info')
  } catch (e) {
    showToast('改分组失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

/** 6.3 libdel：从素材库移除（不删本机文件）→ askConfirm → materials.remove → reload。 */
async function removeLib(it: LibItem): Promise<void> {
  const ok = await askConfirm(`从素材库移除「${it.name || '这个素材'}」？`, '只会移出素材库，不会删除本机文件。', '移除')
  if (!ok) return
  try {
    await cmd(CMD.materialsRemove, { id: it.id })
    await loadLib()
    showToast(`已从素材库移除：${it.name || '素材'}（文件没删）`, 'info')
  } catch (e) {
    showToast('移除失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

// ---------- W9b-2（A10）：拖拽排序（6.3 ondragstart/ondragover/ondrop → materials.reorder + settings.materialOrder）----------
let libDragId = ''
let libJustDragged = false
const dragOverId = ref('')
function onDragStart(e: DragEvent, it: LibItem): void {
  libDragId = String(it.id)
  libJustDragged = false
  try {
    e.dataTransfer?.setData('text/plain', libDragId)
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move'
  } catch {
    /* ignore */
  }
}
function onDragOver(e: DragEvent, it: LibItem): void {
  e.preventDefault()
  dragOverId.value = String(it.id)
}
function onDragLeave(): void {
  dragOverId.value = ''
}
async function onDrop(e: DragEvent, it: LibItem): Promise<void> {
  e.preventDefault()
  e.stopPropagation()
  dragOverId.value = ''
  const from = libDragId
  if (!from || from === String(it.id)) return
  const arr = [...libSorted.value]
  const at = arr.findIndex(x => String(x.id) === from)
  if (at < 0) return
  const moved = arr.splice(at, 1)[0]
  const to = arr.findIndex(x => String(x.id) === String(it.id))
  arr.splice(to < 0 ? arr.length : to, 0, moved)
  libItems.value = arr
  libJustDragged = true
  const ids = arr.map(x => String(x.id))
  materialOrder.value = ids
  try {
    await cmd(CMD.materialsReorder, { ids })
    try {
      await cmd(CMD.settingsSet, { patch: { materialOrder: ids } })
    } catch {
      /* settings 写失败不影响本机 materials.json 里的顺序 */
    }
    showToast('素材顺序已保存', 'info')
  } catch (err) {
    showToast('排序保存失败：' + String((err as Error)?.message ?? err), 'error')
    void loadLib()
  }
  window.setTimeout(() => {
    libJustDragged = false
  }, 30)
}

function onLibClick(it: LibItem): void {
  if (libJustDragged) return
  pick(it.path, it.name)
}
</script>

<template>
  <div class="drawer-mask on bgmode" id="drawerMask" @click="closeDrawerMask"></div>
  <div class="drawer open bgmode" :class="{ pinned: store.drawerPinned }" id="drawer" :style="drawerStyle">
    <div class="dresize" id="dresize" title="拖动调整抽屉宽度（双击恢复默认）" @mousedown.prevent="onResizeWStart" @dblclick.prevent.stop="resetSize"></div>
    <div class="dresize-br" id="dresizeBr" title="拖动调整抽屉宽度和高度（双击恢复默认）" @mousedown.prevent.stop="onResizeBothStart" @dblclick.prevent.stop="resetSize"></div>
    <div class="dh">
      <span id="drawerTitle">{{ title }}</span>
      <button id="drawerPin" class="d-pin" :class="{ on: store.drawerPinned }" title="临时固定抽屉：点外面不关闭（本次有效）" @click.stop="togglePin"><svg class="pin-svg" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M16 9V4h1a1 1 0 0 0 0-2H7a1 1 0 0 0 0 2h1v5c0 1.66-1.34 3-3 3v2h5.97v7l1 1 1-1v-7H19v-2c-1.66 0-3-1.34-3-3z"/></svg></button>
      <button id="drawerClose" @click="closePanel">×</button>
    </div>
    <div class="dq" id="drawerQuery">
      <select id="bgDirSel" :value="tab === 'dir' ? dirCurrent : tab" style="flex:0 0 auto;max-width:260px" @change="onDirSelChange">
        <option value="reg">已入库背景（{{ regItems.length }}）</option>
        <option value="lib">素材库（本机短视频 · 全部 {{ libItems.length }}）</option>
        <optgroup label="自定义目录书签">
          <option v-for="d in baseDirs" :key="'base-' + d.path" :value="d.path">{{ d.label }}（{{ d.path }}）</option>
          <option v-for="p in customDirs" :key="'extra-' + p" :value="p">{{ dirBaseName(p) }}（{{ p }}）</option>
        </optgroup>
        <option value="__add_dir__">＋ 添加文件夹…</option>
        <option value="__pick__">设置本地资源存放路径…</option>
      </select>
      <input v-model="q" type="text" placeholder="搜背景名称（如 十字 / 光）" style="flex:1;min-width:120px">
      <button
        v-if="store.bgPage >= 0 || curBg"
        type="button"
        title="清除当前（页）背景，恢复用节目背景"
        style="flex:0 0 auto;font-family:inherit;font-size:12px;padding:4px 8px;border:1px solid var(--line);border-radius:6px;background:var(--card);color:var(--ink2);cursor:pointer"
        @click="pick('', '')"
      >恢复用节目背景</button>
      <div v-if="store.bgPage >= 0" id="bgScopeBar" style="flex:1 0 100%;display:flex;gap:6px;align-items:center;flex-wrap:wrap">
        <span style="font-size:12px;color:var(--muted)">替换范围：</span>
        <button
          id="bgScopePage"
          type="button"
          :class="{ on: !scopeAll }"
          :style="{ fontFamily: 'inherit', fontSize: '12px', padding: '3px 9px', borderRadius: '999px', cursor: 'pointer', border: '1px solid ' + (!scopeAll ? 'var(--acc,#2f6fed)' : 'var(--line)'), background: !scopeAll ? 'rgba(47,111,237,.14)' : 'var(--card)', color: 'var(--ink2)' }"
          @click="scopeAll = false"
        >只改这一页（第 {{ store.bgPage + 1 }} 页）</button>
        <button
          id="bgScopeAll"
          type="button"
          :class="{ on: scopeAll }"
          :style="{ fontFamily: 'inherit', fontSize: '12px', padding: '3px 9px', borderRadius: '999px', cursor: 'pointer', border: '1px solid ' + (scopeAll ? 'var(--acc,#2f6fed)' : 'var(--line)'), background: scopeAll ? 'rgba(47,111,237,.14)' : 'var(--card)', color: 'var(--ink2)' }"
          @click="scopeAll = true"
        >改成整个节目（全部 {{ pageCount }} 页）</button>
      </div>
      <div v-if="tab === 'lib'" class="dchips" style="flex:1 0 100%;flex-wrap:wrap;row-gap:4px">
        <button v-for="g in libChipGroups" :key="g.key" type="button" :data-g="g.key" :class="{ on: libGroup === g.key }" @click="libGroup = g.key">
          {{ g.label }} <em>{{ g.count }}</em>
        </button>
      </div>
    </div>
    <div ref="listEl" class="dl" id="drawerList" style="padding:0;overflow:auto" @scroll.passive="onListScroll">
      <div class="libbar" :class="{ on: tab === 'lib' }">
        <button id="libScan" type="button" :disabled="scanBusy" @click="rescan">{{ scanLabel }}</button>
        <button id="libThumbFix" type="button" :disabled="scanBusy" @click="fixAllThumbs">{{ thumbFixLabel }}</button>
        <label>
          排版
          <select id="libCols" :value="String(libCols)" @change="onCols">
            <option value="0">自动</option>
            <option value="3">3 列</option>
            <option value="4">4 列</option>
            <option value="5">5 列</option>
            <option value="6">6 列</option>
            <option value="7">7 列</option>
          </select>
        </label>
        <span class="libstat">{{ libStat }}</span>
        <span class="libhint">点一下只改背景，不动文字</span>
      </div>
      <div class="bggrid" :style="gridStyle">
        <template v-if="tab === 'reg'">
          <div
            v-for="it in regPage"
            :key="it.id"
            class="bgcell"
            :class="{ on: it.file === curBg || (curBase && it.name === curBase) }"
            :title="it.file"
            @click="pick(it.file, it.name)"
          >
            <img v-if="it.thumb" :src="fileUrl(it.thumb)" loading="lazy" alt="" draggable="false" @error="onRegImgErr">
            <div v-else class="thumb-ph" title="没有缩略图；点一下仍可设为背景">▣</div>
          </div>
        </template>
        <template v-else-if="tab === 'lib'">
          <div
            v-for="it in libPage"
            :key="it.id"
            :ref="(el: any) => setCardEl(el as Element | null, String(it.id))"
            class="bgcell"
            :class="{ on: it.path === curBg, dragover: dragOverId === String(it.id) }"
            :data-id="it.id"
            draggable="true"
            :title="`${it.path}  ·  ${it.width ?? '?'}×${it.height ?? '?'}  ·  ${it.seconds ?? '?'} 秒` + (it.size ? `  ·  ${(it.size / 1048576).toFixed(1)} MB` : '') + (it.group ? `  ·  ${it.group}` : '') + (sndOnFor(it.path) ? '  ·  有声' : '')"
            @click="onLibClick(it)"
            @contextmenu="openLibMenu($event, it)"
            @dragstart="onDragStart($event, it)"
            @dragover="onDragOver($event, it)"
            @dragleave="onDragLeave"
            @drop="onDrop($event, it)"
          >
            <img
              v-if="showCover(it)"
              :key="it.id + ':' + thumbVersion(it)"
              :src="thumbUrl(it)"
              loading="lazy"
              alt=""
              draggable="false"
              @load="onImgLoad(it)"
              @error="onImgErr(it)"
            >
            <div v-else class="thumb-ph" title="没有缩略图；点一下仍可设为背景">▣</div>
            <button type="button" class="libdel" title="从素材库移除（不会删除本机文件）" @click.stop="removeLib(it)">×</button>
            <i v-if="sndOnFor(it.path)" class="bgsnd" title="这个视频已开启声音（右键可关）">🔊</i>
          </div>
        </template>
        <template v-else-if="tab === 'dir'">
          <div
            v-for="it in dirPage"
            :key="it.path"
            class="bgcell"
            :class="{ on: it.path === curBg }"
            :title="it.path"
            @click="pick(it.path, it.name)"
          >
            <img v-if="it.kind === 'image'" :src="fileUrl(it.path)" loading="lazy" alt="" draggable="false" @error="onRegImgErr">
            <div v-else class="thumb-ph" :title="'视频：' + it.name" style="font-size:22px">🎬</div>
          </div>
        </template>
      </div>
      <div v-if="tab === 'reg' && !regShown.length" class="dhint" style="padding:8px 12px">注册表里还没有背景（或没搜到）：先「导入」.HC / .pect 包</div>
      <div v-if="tab === 'lib' && !libShown.length" class="dhint" style="padding:8px 12px">素材库里没有匹配的（或还没扫描：点「重新扫描」）</div>
      <div v-if="tab === 'dir' && dirLoading" class="dhint" style="padding:8px 12px">正在读取文件夹…</div>
      <div v-else-if="tab === 'dir' && !dirShown.length" class="dhint" style="padding:8px 12px">这个文件夹里没有可作背景的图片/视频（或还没选文件夹：下拉选「＋ 添加文件夹…」）</div>
      <div v-if="shownTotal > 0" class="libtotal">共 {{ shownTotal }} 张</div>
    </div>
  </div>
  <!-- W9b-2（A10）：素材卡片右键菜单（6.3 .libgmenu：声音开关 + 分组列表 + 提示） -->
  <div v-if="libMenu" class="libgmenu" :style="{ left: libMenu.x + 'px', top: libMenu.y + 'px' }" @click.stop>
    <div class="lgm-title">{{ libMenu.it.name || libMenu.it.path }}</div>
    <button type="button" :class="{ cur: sndOnFor(libMenu.it.path) }" @click="onLibMenuSound">
      <span class="lgm-dot"></span><span>{{ sndOnFor(libMenu.it.path) ? '🔊 声音：已开（点击静音）' : '🔇 声音：关（点击开启）' }}</span>
    </button>
    <button v-for="g in libMenuGroups" :key="g" type="button" :data-g="g" :class="{ cur: libMenu.it.group === g }" @click="onLibMenuGroup(g)">
      <span class="lgm-dot"></span><span>{{ g }}</span>
    </button>
    <div class="lgm-hint">右键卡片随时改分组 / 开关视频声音</div>
  </div>
</template>