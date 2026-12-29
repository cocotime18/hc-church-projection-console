<script setup lang="ts">
// 中栏页面墙（6.3 `#pageGrid .pgcard`：`.pgstage > img.pgimg + .pgdim`，末尾 `.pgadd`）
// W3：缩略图走 hcimg://thumb/<item>/<page>（hc-stage 320×180 静态海报，视频背景=该页海报，不跟预览帧跑）；mock 下 SVG。
// 2026-12-25 对齐 6.3 页面卡多选与右键菜单：
//  - Ctrl/Meta/Shift + 点击 = 加/减选（不改当前页）；普通点击清多选后跳页；
//  - 多选右键：复制选中的 N 页 / 粘贴到这 N 页后面 / 删除选中的 N 页 / 取消多选；
//  - 单页右键：↑上移一位 / ↓下移一位 / ⧉复制这一页 / ⊞粘贴到这一页后面 / ✕删除这一页 / ▣换这一页的背景 / ✎改字 / ＋加一页。
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { computePrefetchList, computeVisibleThumbs } from '../lib/lazyThumb'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { ed, enterEditDesk } from '../stores/editDesk'
import {
  askText,
  gotoNav,
  itemSetText,
  openBg,
  openCtx,
  pageAdd,
  pageCanPaste,
  pageCopy,
  pageCopyMany,
  pageDeleteMany,
  pageFloorOf,
  pageMove,
  pagePaste,
  pageSecEditable,
  store,
  showToast,
  type CtxItem,
} from '../stores/console'
import { itemPages } from '../lib/pages'
import { bgPathKey, isBgSoundOn, normalizeBgSoundMap, planPageBg, setBgSoundInMap } from '../lib/bgSound'
import { pageThumbSignature, thumbUrl } from '../lib/editBg'
import { passedDragThreshold, pageDropTarget } from '../lib/pageDrag'
import { svgThumb } from '../mock/mock'
import { saveFavorite } from '../lib/favorites'

const pages = computed(() => itemPages(store.plan, store.ui))
const cur = computed(() => store.ui.pageIndex)
const itemIndex = computed(() => store.ui.itemIndex)
const curItem = computed(() => store.plan.items[store.ui.itemIndex])

function thumbSrc(i: number): string {
  if (store.mock) {
    const p = pages.value[i]
    return svgThumb(p?.lines ?? [''], p?.hue ?? 210)
  }
  // 逐页内容签名（fix6 返工第二轮）：不再带全局 revision/planSeq —— 以前一保存/一提交整墙缩略图全部换 URL 重拉重渲染。
  // 末尾 `&r=` 是构建版本（vite define）——重编 exe 后 URL 变，不会命中旧构建的缩略图磁盘缓存。
  return thumbUrl(store.ui.itemIndex, i, pageThumbSignature(curItem.value as Record<string, unknown> | undefined, i), store.currentSession)
}

function editableOf(i: number): boolean {
  const it = curItem.value
  const kind = String(it?.type ?? 'text')
  if (kind === 'poem') return i > 0
  return kind === 'text' || kind === 'bible'
}

// 2026-12-25 页面墙缩略图按需加载（用户要求恢复；V1 曾回退）：
// 67 页的节目一次性挂 67 个 <img> → 67 次 hcimg 渲染（渲染线程串行）+ 67 张解码纹理常驻，开墙缩略图陆续才出来且卡顿。
// 策略：只给视口附近页卡挂 <img>（首屏先 ±0 可见页卡，出完再扩 ±200 预载）；滚出 ±300 回收；未出图的卡片显示页序骨架占位。
// 换节目（列宽没变）保留已挂索引、只换 src，不清空不等待；只有首次入场 / 几何签名变化才 reset + 等列宽从瞬态落定。
const VIEW_MARGIN = 200
const VIEW_KEEP = 300
/** 入场/换节目后等中栏列宽落定的「最长期限」：正常情况下列宽连续 2 帧不变就放行（≈2 帧 ~30ms），
 *  只有列宽一直在跳变时才等到这个上限（旧实现是盲等 150ms 才开始量视口，每次开墙白等一截）。 */
const SETTLE_HOLD_MS = 150
/** 首屏缩略图迟迟未回（某页渲染慢/失败）时最多等这么久就按 ±200 预载，别让预载一直不启动。 */
const FIRST_SCREEN_MAX_MS = 1200
/** 当前节目剩余页后台预热的并发数/间隔（避免和眼前滚动抢线程）。 */
const PREFETCH_CONCURRENCY = 2
const PREFETCH_GAP_MS = 40
const gridEl = ref<HTMLElement | null>(null)
const visPages = reactive(new Set<number>())
/** i → 已 load 完的 src（换节目后 src 变了就算未加载 → 骨架占位重新出现） */
const loadedSrc = reactive(new Map<number, string>())
let thumbRo: ResizeObserver | null = null
let thumbRaf = 0
let settleRaf = 0
let thumbHoldUntil = 0
let thumbHoldTimer = 0
let thumbExpandTimer = 0
let thumbSig = ''
let firstScreenPending = false
/** 后台预热世代号：切节目/换场次/卸载就 +1，旧的 Image() 回调看到号变了直接作废。 */
let prefetchGen = 0
let prefetchTimers: number[] = []
/** 墙的形状：换节目 / 页数变化 / 换场次才重算；翻当前页（pageIndex）不动它。 */
const wallKey = computed(() => `${store.ui.itemIndex}|${pages.value.length}|${store.currentSession}`)
const thumbSrcs = computed<string[]>(() => {
  const n = pages.value.length
  const out: string[] = new Array(n)
  for (let i = 0; i < n; i++) out[i] = thumbSrc(i)
  return out
})

function thumbVisible(i: number): boolean {
  return visPages.has(i)
}
function thumbLoaded(i: number): boolean {
  return loadedSrc.get(i) === thumbSrcs.value[i]
}
function onThumbLoad(i: number): void {
  const src = thumbSrcs.value[i]
  if (src) loadedSrc.set(i, src)
  expandFirstScreenIfDone()
}
function expandFirstScreenIfDone(): void {
  if (!firstScreenPending) return
  for (const i of visPages) {
    if (loadedSrc.get(i) !== thumbSrcs.value[i]) return
  }
  firstScreenPending = false
  if (thumbExpandTimer) {
    window.clearTimeout(thumbExpandTimer)
    thumbExpandTimer = 0
  }
  scheduleRefresh()
  schedulePrefetchRest(60)
}
function clearThumbTimers(): void {
  if (settleRaf) {
    cancelAnimationFrame(settleRaf)
    settleRaf = 0
  }
  if (thumbHoldTimer) {
    window.clearTimeout(thumbHoldTimer)
    thumbHoldTimer = 0
  }
  if (thumbExpandTimer) {
    window.clearTimeout(thumbExpandTimer)
    thumbExpandTimer = 0
  }
}

/** 取消后台预热（切节目/换场次/卸载时调用）：世代号 +1 让在途 Image 回调作废并清掉排队定时器。 */
function cancelPrefetch(): void {
  prefetchGen += 1
  for (const t of prefetchTimers) window.clearTimeout(t)
  prefetchTimers = []
}

/** 延迟启动一轮当前节目剩余页的后台预热；delayMs 后若世代号没变才真正跑。 */
function schedulePrefetchRest(delayMs: number): void {
  cancelPrefetch()
  const gen = prefetchGen
  const t = window.setTimeout(() => {
    prefetchTimers = prefetchTimers.filter((x) => x !== t)
    if (gen === prefetchGen) startPrefetchRest()
  }, delayMs)
  prefetchTimers.push(t)
}

/** 后台逐张预热当前节目「还没挂到墙上的页」：用游离 new Image() 拉同一个 /thumb URL（进 WebView 缓存 +
 *  hc-ui-thumb 的内存/磁盘缓存），滚过去时直接命中；不往 DOM 挂 <img>（保持「视口附近才挂」的按需挂载）。
 *  限并发 2、每张完成隔 40ms，不和滚动触发的可见页请求抢。 */
function startPrefetchRest(): void {
  const gen = prefetchGen
  const todo = computePrefetchList(thumbSrcs.value, visPages)
  if (!todo.length) return
  let cursor = 0
  let active = 0
  const pump = (): void => {
    if (gen !== prefetchGen) return
    while (active < PREFETCH_CONCURRENCY && cursor < todo.length) {
      const job = todo[cursor++]
      if (visPages.has(job.i)) continue // 已经滚到眼前、自己挂了 <img>，不用再预热
      active += 1
      const im = new Image()
      const done = (): void => {
        active -= 1
        if (gen !== prefetchGen) return
        const t = window.setTimeout(() => {
          prefetchTimers = prefetchTimers.filter((x) => x !== t)
          pump()
        }, PREFETCH_GAP_MS)
        prefetchTimers.push(t)
      }
      im.onload = done
      im.onerror = done
      im.src = job.src
    }
  }
  pump()
}

function refreshVisibleThumbs(): void {
  const el = gridEl.value
  if (!el) return
  if (performance.now() < thumbHoldUntil) return
  const view = el.getBoundingClientRect()
  if (!(view.height > 0)) return
  const cards = el.querySelectorAll<HTMLElement>('.pgcard')
  const rects: { top: number; bottom: number }[] = []
  for (let i = 0; i < cards.length; i++) {
    const r = cards[i].getBoundingClientRect()
    rects.push({ top: r.top, bottom: r.bottom })
  }
  // 几何尺寸变了（入场列宽瞬态→落定 / 窗口缩放）：整组重算，把瞬态多挂的收回来
  const sig = `${el.clientWidth}x${el.clientHeight}`
  const reset = sig !== thumbSig
  thumbSig = sig
  const next = computeVisibleThumbs(rects, view, visPages, {
    margin: firstScreenPending ? 0 : VIEW_MARGIN,
    keep: VIEW_KEEP,
    reset,
  })
  // 布局瞬态（换列/宽度落定那一两帧，页卡 rect 还没量出来）会算出空集：别趁这一帧把已挂的图全摘掉闪成骨架，
  // 保留现状等下一次 refresh（ResizeObserver / scroll / rAF）再收。
  if (reset && next.size === 0 && cards.length > 0) return
  for (const i of [...visPages]) {
    if (!next.has(i)) {
      visPages.delete(i)
      loadedSrc.delete(i)
    }
  }
  for (const i of next) if (!visPages.has(i)) visPages.add(i)
}

function scheduleRefresh(): void {
  if (thumbRaf) return
  thumbRaf = requestAnimationFrame(() => {
    thumbRaf = 0
    refreshVisibleThumbs()
  })
}

watch(wallKey, () => {
  const el = gridEl.value
  // 列宽没变（切歌常走这条）：保留已挂索引，:src 自动换成新节目的 URL —— 不清空、不等待，避免整墙闪空
  if (el && el.clientWidth > 0 && `${el.clientWidth}x${el.clientHeight}` === thumbSig) {
    scheduleRefresh()
    schedulePrefetchRest(250)
    return
  }
  beginThumbSettle()
})

/** 首次入场 / 几何签名变化 / 切节目：只重新等列宽落定并重算可见集，**不清空已挂的缩略图**。
 *  （以前这里 visPages.clear()+loadedSrc.clear()：入场列宽从瞬态 1266 落定到 652 时整墙被摘空再重挂，肉眼就是闪一下骨架。
 *    现在交给 refreshVisibleThumbs 的 reset 分支做「差量收缩/补齐」——多挂的收回、少挂的补上，已加载的图不闪。
 *    只有首屏还没全出时 firstScreenPending 才限制预载边距。）
 *  宽×高连续 2 帧不变就放行（正常 ~30ms），一直跳变才等到 SETTLE_HOLD_MS 上限。 */
function beginThumbSettle(): void {
  clearThumbTimers()
  cancelPrefetch()
  thumbSig = ''            // 强制下一次 refresh 走 reset：按落定后的几何尺寸重算可见集
  firstScreenPending = true
  const holdUntilTs = performance.now() + SETTLE_HOLD_MS
  thumbHoldUntil = holdUntilTs
  let released = false
  const release = (): void => {
    if (released) return
    released = true
    clearThumbTimers()
    thumbHoldUntil = 0
    scheduleRefresh()
    thumbExpandTimer = window.setTimeout(() => {
      thumbExpandTimer = 0
      if (firstScreenPending) {
        firstScreenPending = false
        scheduleRefresh()
        schedulePrefetchRest(250)
      }
    }, FIRST_SCREEN_MAX_MS)
  }
  let lastSig = ''
  const probe = (): void => {
    settleRaf = 0
    if (released) return
    const el = gridEl.value
    const sig = el ? `${el.clientWidth}x${el.clientHeight}` : ''
    if (el && el.clientWidth > 0 && sig === lastSig) {
      release()
      return
    }
    lastSig = sig
    if (performance.now() >= holdUntilTs) {
      release()
      return
    }
    settleRaf = requestAnimationFrame(probe)
  }
  settleRaf = requestAnimationFrame(probe)
  // 窗口隐藏时 rAF 暂停 → 同兜底时限的定时器保证一定放行
  thumbHoldTimer = window.setTimeout(release, SETTLE_HOLD_MS + 10)
  void nextTick(() => scheduleRefresh())
}

onMounted(() => {
  if (typeof ResizeObserver !== 'undefined' && gridEl.value) {
    thumbRo = new ResizeObserver(() => scheduleRefresh())
    thumbRo.observe(gridEl.value)
  }
  // 从首页进主界面时 PageWall 是新建挂载（watch(wallKey) 不触发），这里同样走首次入场：等列宽落定 + 首屏可见优先
  beginThumbSettle()
  void loadBgSound()
})

onBeforeUnmount(() => {
  cancelCardDrag()
  cancelPrefetch()
  thumbRo?.disconnect()
  thumbRo = null
  if (thumbRaf) {
    cancelAnimationFrame(thumbRaf)
    thumbRaf = 0
  }
  clearThumbTimers()
})

/** 多选集合（只保留当前节目真实存在的页，升序去重）。 */
const multiSorted = computed<number[]>(() => {
  const n = pages.value.length
  return [...new Set(store.pageMulti)].filter((p) => Number.isInteger(p) && p >= 0 && p < n).sort((a, b) => a - b)
})
function isMulti(i: number): boolean {
  return store.pageMulti.includes(i)
}
function setMulti(list: number[]): void {
  const n = pages.value.length
  store.pageMulti = [...new Set(list)].filter((p) => Number.isInteger(p) && p >= 0 && p < n).sort((a, b) => a - b)
}

// 2026-12-27 P0-2（对齐 6.3 installPageGridDrag）：按住页卡拖到另一张页卡上松手 = 把该页移到目标页位置。
//  4px 阈值起拖（普通点击 / Ctrl 多选点击不误判）；歌名页（< floor）不可拖、也不能落在它前面；
//  拖完那一下 click 吞掉（不触发跳页）；只改页序，可 Ctrl+Z 撤销。
interface PageDragState {
  pointerId: number
  from: number
  sx: number
  sy: number
  moved: boolean
  el: HTMLElement
  over: HTMLElement | null
}
let drag = null as PageDragState | null
let suppressClickUntil = 0

function canDragCard(i: number): boolean {
  const it = curItem.value
  if (!pageSecEditable(it)) return false
  const floor = pageFloorOf(it)
  return i >= floor && pages.value.length > floor + 1
}

function onCardPointerDown(e: PointerEvent, i: number): void {
  if (e.button !== 0 || drag || !canDragCard(i)) return
  drag = {
    pointerId: e.pointerId,
    from: i,
    sx: e.clientX,
    sy: e.clientY,
    moved: false,
    el: e.currentTarget as HTMLElement,
    over: null,
  }
  window.addEventListener('pointermove', onDragMove, true)
  window.addEventListener('pointerup', onDragEnd, true)
  window.addEventListener('pointercancel', onDragCancel, true)
  window.addEventListener('blur', onDragCancel)
}

function onDragMove(e: PointerEvent): void {
  if (!drag || e.pointerId !== drag.pointerId) return
  if (!drag.moved) {
    if (!passedDragThreshold(e.clientX - drag.sx, e.clientY - drag.sy)) return
    drag.moved = true
    drag.el.classList.add('sec-dragging')
  }
  e.preventDefault()
  const hit = document.elementFromPoint(e.clientX, e.clientY) as HTMLElement | null
  const over = hit && typeof hit.closest === 'function' ? hit.closest<HTMLElement>('.pgcard') : null
  const next = over && over !== drag.el ? over : null
  if (drag.over && drag.over !== next) drag.over.classList.remove('sec-over')
  drag.over = next
  if (next) next.classList.add('sec-over')
}

function removeDragListeners(): void {
  window.removeEventListener('pointermove', onDragMove, true)
  window.removeEventListener('pointerup', onDragEnd, true)
  window.removeEventListener('pointercancel', onDragCancel, true)
  window.removeEventListener('blur', onDragCancel)
}

function finishDrag(commit: boolean): void {
  const d = drag
  drag = null
  removeDragListeners()
  if (!d) return
  d.el.classList.remove('sec-dragging')
  if (d.over) d.over.classList.remove('sec-over')
  if (!d.moved) return
  suppressClickUntil = performance.now() + 350
  if (!commit || !d.over) return
  const floor = pageFloorOf(curItem.value)
  const to = Number(d.over.dataset.pi)
  const target = pageDropTarget(d.from, to, floor, pages.value.length)
  if (target === null) return
  void pageMove(itemIndex.value, d.from, target, true)
}

function onDragEnd(e: PointerEvent): void {
  if (!drag || e.pointerId !== drag.pointerId) return
  if (drag.moved) onDragMove(e) // 松手那一下没有新 move 时，也按松手坐标重算落点
  finishDrag(true)
}
function onDragCancel(): void {
  finishDrag(false)
}
function cancelCardDrag(): void {
  finishDrag(false)
}

/** 6.3 页卡点击：Ctrl/Meta/Shift 点 = 加/减选（不改当前页）；普通单击 = 只切到该页，不进编辑工作台。 */
async function onCardClick(e: MouseEvent, i: number): Promise<void> {
  if (performance.now() < suppressClickUntil) {
    // 拖动排序松手后的那一下 click：吞掉，不跳页不改变多选
    e.preventDefault()
    e.stopPropagation()
    return
  }
  if (e.ctrlKey || e.metaKey || e.shiftKey) {
    e.preventDefault()
    e.stopPropagation()
    const set = new Set(store.pageMulti)
    if (set.has(i)) set.delete(i)
    else set.add(i)
    setMulti([...set])
    if (store.pageMulti.length) showToast(`已选中 ${store.pageMulti.length} 页：Ctrl+C 复制 / Delete 删除 / 右键更多`, 'info')
    return
  }
  if (store.pageMulti.length) setMulti([])
  // 2026-12-28 用户改回：单击只切到该页，双击才进编辑工作台
  if (cur.value !== i) {
    await gotoNav(itemIndex.value, i)
  }
}

/** 双击页卡：切到该页并进入编辑工作台（单击不再自动进编辑）。 */
function onCardDblClick(e: MouseEvent, i: number): void {
  if (performance.now() < suppressClickUntil || e.ctrlKey || e.metaKey || e.shiftKey) return
  if (store.pageMulti.length) setMulti([])
  if (cur.value !== i) void gotoNav(itemIndex.value, i)
  if (!ed.on) enterEditDesk()
}

// ---------- P1-5：空白处拖框框选多页（6.3 installPageMarquee） ----------
const marquee = ref<{ x: number; y: number; w: number; h: number } | null>(null)
let marqDrag: { sx: number; sy: number; additive: boolean; moved: boolean } | null = null

function onWallPointerDown(e: PointerEvent): void {
  if (e.button !== 0) return
  if ((e.target as HTMLElement | null)?.closest('.pgcard, .pgadd')) return
  const additive = e.ctrlKey || e.metaKey || e.shiftKey
  marqDrag = { sx: e.clientX, sy: e.clientY, additive, moved: false }
  marquee.value = null
  window.addEventListener('pointermove', onWallPointerMove)
  window.addEventListener('pointerup', onWallPointerUp)
}
function onWallPointerMove(e: PointerEvent): void {
  if (!marqDrag) return
  const dx = e.clientX - marqDrag.sx
  const dy = e.clientY - marqDrag.sy
  if (!marqDrag.moved && Math.abs(dx) < 4 && Math.abs(dy) < 4) return
  marqDrag.moved = true
  marquee.value = {
    x: Math.min(marqDrag.sx, e.clientX),
    y: Math.min(marqDrag.sy, e.clientY),
    w: Math.abs(dx),
    h: Math.abs(dy),
  }
}
function onWallPointerUp(e: PointerEvent): void {
  window.removeEventListener('pointermove', onWallPointerMove)
  window.removeEventListener('pointerup', onWallPointerUp)
  const m = marqDrag
  const rect = marquee.value
  marqDrag = null
  marquee.value = null
  if (!m || !m.moved || !rect) return
  const el = gridEl.value
  if (!el) return
  const hits: number[] = []
  el.querySelectorAll<HTMLElement>('.pgcard').forEach((card, i) => {
    const r = card.getBoundingClientRect()
    const overlap = !(r.right < rect.x || r.left > rect.x + rect.w || r.bottom < rect.y || r.top > rect.y + rect.h)
    if (overlap) hits.push(i)
  })
  suppressClickUntil = performance.now() + 160
  if (!hits.length) {
    if (!m.additive) setMulti([])
    return
  }
  const base = m.additive ? new Set(store.pageMulti) : new Set<number>()
  for (const h of hits) base.add(h)
  setMulti([...base].sort((a, b) => a - b))
  showToast(`框选了 ${store.pageMulti.length} 页：Ctrl+C 复制 / Delete 删除 / 右键更多`, 'info')
  void e
}

// ---------- P1-5：本页视频声音开关（settings.bgSound，6.3 bgPathKey 同口径；与播放控制条 🔊 共用） ----------
const bgSound = ref<Record<string, boolean>>({})
function pageBgOf(i: number): string {
  return planPageBg(curItem.value as Record<string, unknown> | undefined, i)
}
function isVideoPath(p: string): boolean {
  return /\.(mp4|webm|mov|m4v|mkv|avi)(?:$|[?#])/i.test(String(p || ''))
}
function pageVideoAt(i: number): boolean {
  // 只有单独的「视频节目」页卡挂视频 logo；背景视频/背景素材页不挂（用户 2026-12-28 明确）
  return String(curItem.value?.type ?? '') === 'video'
}
async function loadBgSound(): Promise<void> {
  if (store.mock) return
  try {
    const s = await cmd<{ bgSound?: Record<string, boolean> }>(CMD.settingsGet)
    bgSound.value = normalizeBgSoundMap(s?.bgSound)
  } catch { /* ignore */ }
}
// 播放控制条 / 素材抽屉改了 bgSound 后 core 推新快照 → 页面卡右键菜单立即同步最新开关，避免旧的本地表把新值覆盖掉。
watch(
  () => (store.settings && typeof store.settings === 'object' ? (store.settings as Record<string, unknown>).bgSound : null),
  (v) => {
    if (v && typeof v === 'object') bgSound.value = normalizeBgSoundMap(v)
  },
  { deep: true },
)
function latestBgSound(): Record<string, boolean> {
  const v = store.settings && typeof store.settings === 'object' ? (store.settings as Record<string, unknown>).bgSound : null
  return v && typeof v === 'object' ? normalizeBgSoundMap(v) : bgSound.value
}
function pageSoundOn(i: number): boolean {
  return isBgSoundOn({ bgSound: latestBgSound() }, pageBgOf(i))
}
async function togglePageSound(i: number): Promise<void> {
  const p = pageBgOf(i)
  const k = bgPathKey(p)
  if (!k) {
    showToast('这一页还没有背景视频（先换背景再开声音）', 'info')
    return
  }
  const want = !pageSoundOn(i)
  const next = setBgSoundInMap(latestBgSound(), p, want)
  try {
    await cmd(CMD.settingsSet, { patch: { bgSound: next } })
    bgSound.value = next
    showToast(`第 ${i + 1} 页视频声音：${want ? '已开启，播放时出声' : '已静音'}`, 'info')
  } catch (e) {
    showToast('保存声音设置失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

async function editText(i: number): Promise<void> {
  if (!editableOf(i)) {
    showToast('这一页不可改字（歌名页用节目单改名，媒体页无文字）', 'info')
    return
  }
  const curText = (pages.value[i]?.lines ?? []).join('\n')
  const v = await askText(`改字 · 第 ${i + 1} 页`, curText, { multiline: true, hint: '要改这一页的文字（每行一句）' })
  if (v !== null && v !== curText) await itemSetText(itemIndex.value, i, v)
}

function openMultiMenu(e: MouseEvent, idxs: number[]): void {
  const it = curItem.value
  const canPaste = pageCanPaste(it)
  const last = idxs[idxs.length - 1]
  const items: CtxItem[] = [
    { label: `⧉ 复制选中的 ${idxs.length} 页`, run: () => void pageCopyMany(itemIndex.value, idxs) },
    {
      label: `⊞ 粘贴到这 ${idxs.length} 页后面（第 ${last + 1} 页后）`,
      disabled: !canPaste,
      run: () => void pagePaste(itemIndex.value, last),
    },
    { sep: true, label: '' },
    { label: `✕ 删除选中的 ${idxs.length} 页`, danger: true, run: () => void pageDeleteMany(itemIndex.value, idxs) },
    { label: '✕ 取消多选', run: () => setMulti([]) },
  ]
  openCtx(e, items)
}

function onCtx(e: MouseEvent, i: number): void {
  const it = curItem.value
  const kind = String(it?.type ?? 'text')
  const n = pages.value.length
  // 右键落在多选集合外：清掉旧多选，只对当前这张卡操作（6.3 openPageCardMenu 同口径）
  if (store.pageMulti.length && !store.pageMulti.includes(i)) setMulti([])
  const idxs = multiSorted.value
  if (idxs.length > 1 && idxs.includes(i)) {
    openMultiMenu(e, idxs)
    return
  }
  if (!pageSecEditable(it)) {
    // 经文 / 媒体等不可拆页的节目保持旧菜单（改字 / 加一页 / 本页视频声音）
    openCtx(e, [
      { label: `✎ 改字（第 ${i + 1} 页）…`, run: () => editText(i) },
      { label: `★ 收藏这一页（第 ${i + 1} 页）`, run: () => void saveFavorite({ kind: 'page', itemIndex: itemIndex.value, page: i }) },
      { label: '＋ 加一页', run: () => pageAdd() },
      {
        label: pageSoundOn(i) ? '🔊 本页视频声音：开（点击静音）' : '🔇 本页视频声音：关（点击开启）',
        disabled: !pageBgOf(i),
        run: () => void togglePageSound(i),
      },
    ])
    return
  }
  const floor = pageFloorOf(it)
  const poemTitle = kind === 'poem' && i < floor
  const minKeep = kind === 'poem' ? 2 : 1
  const canDel = !poemTitle && n > minKeep
  const canPaste = pageCanPaste(it)
  const items: CtxItem[] = [
    { label: '↑ 上移一位', disabled: i <= floor, run: () => void pageMove(itemIndex.value, i, i - 1) },
    { label: '↓ 下移一位', disabled: i >= n - 1, run: () => void pageMove(itemIndex.value, i, i + 1) },
    { label: '⧉ 复制这一页', disabled: poemTitle, run: () => void pageCopy(itemIndex.value, i) },
    { label: `★ 收藏这一页（第 ${i + 1} 页）`, run: () => void saveFavorite({ kind: 'page', itemIndex: itemIndex.value, page: i }) },
    { label: '⊞ 粘贴到这一页后面', disabled: !canPaste, run: () => void pagePaste(itemIndex.value, i) },
    { label: '✕ 删除这一页', disabled: !canDel, danger: canDel, run: () => void pageDeleteMany(itemIndex.value, [i]) },
    { sep: true, label: '' },
    { label: '▣ 换这一页的背景', run: () => openBg(i) },
    {
      label: pageSoundOn(i) ? '🔊 本页视频声音：开（点击静音）' : '🔇 本页视频声音：关（点击开启）',
      disabled: !pageBgOf(i),
      run: () => void togglePageSound(i),
    },
    { label: `✎ 改字（第 ${i + 1} 页）…`, disabled: !editableOf(i), run: () => editText(i) },
    { label: '＋ 加一页', run: () => pageAdd() },
  ]
  openCtx(e, items)
}
</script>

<template>
  <div class="pgrid pagegrid" id="pageGrid" ref="gridEl" @scroll.passive="scheduleRefresh" @pointerdown.self="onWallPointerDown">
    <div
      v-for="(pg, i) in pages"
      :key="i"
      class="pgcard"
      :class="{ on: i === cur, msel: isMulti(i), 'sec-draggable': canDragCard(i) }"
      :data-pi="i"
      @pointerdown="onCardPointerDown($event, i)"
      @click="onCardClick($event, i)"
      @dblclick="onCardDblClick($event, i)"
      @contextmenu.prevent.stop="onCtx($event, i)"
    >
      <div class="pgstage">
        <img
          v-if="thumbVisible(i)"
          class="pgimg"
          :class="{ loaded: thumbLoaded(i) }"
          :src="thumbSrcs[i]"
          decoding="async"
          alt=""
          draggable="false"
          @load="onThumbLoad(i)"
          @error="onThumbLoad(i)"
        >
        <div v-if="!thumbLoaded(i)" class="pgph" aria-hidden="true"><span>{{ i + 1 }}</span></div>
        <div class="pgdim" style="opacity:0"></div>
        <div v-if="pageVideoAt(i)" class="pgvid" title="视频节目">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <rect x="2.2" y="5" width="19.6" height="14" rx="3" fill="currentColor" />
            <path d="M9.8 8.9v6.2l5.4-3.1z" fill="#fff" />
          </svg>
          <span>视频</span>
        </div>
      </div>
    </div>
    <div class="pgadd" title="加一页：歌曲加一段、文本加一行" @click="pageAdd"><span>＋</span> 添加</div>
    <div
      v-if="marquee"
      class="pg-marquee"
      :style="{ left: marquee.x + 'px', top: marquee.y + 'px', width: marquee.w + 'px', height: marquee.h + 'px' }"
    ></div>
  </div>
</template>

<style scoped>
/* 缩略图出来时淡入一下（160ms），不硬闪；系统开了“减少动态效果”就直接显示 */
.pgimg {
  opacity: 0;
  transition: opacity 0.16s ease-out;
}
.pgimg.loaded {
  opacity: 1;
}
@media (prefers-reduced-motion: reduce) {
  .pgimg {
    transition: none;
  }
}
/* 缩略图未出图时的页序骨架占位（不要空黑块）：浅灰底 + 页码 */
.pgph {
  position: absolute;
  inset: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(128, 128, 128, 0.14);
  color: var(--muted, #8a8f98);
  font-size: 13px;
  font-variant-numeric: tabular-nums;
  pointer-events: none;
  user-select: none;
}
.pg-marquee {
  position: fixed;
  z-index: 9999;
  border: 1.5px dashed var(--acc, #2f6fed);
  background: rgba(47, 111, 237, 0.14);
  border-radius: 3px;
  pointer-events: none;
  box-sizing: border-box;
}
/* 视频页 logo 角标：盖在缩略图左上角，不拦截点击/拖动 */
.pgvid {
  position: absolute;
  left: 5px;
  top: 5px;
  z-index: 4;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 18px;
  padding: 0 6px 0 4px;
  border-radius: 999px;
  background: rgba(20, 28, 38, 0.72);
  color: #fff;
  font-size: 10px;
  line-height: 1;
  font-weight: 600;
  pointer-events: none;
  user-select: none;
}
.pgvid svg {
  width: 12px;
  height: 12px;
  display: block;
  color: #4f8ef7;
}
</style>