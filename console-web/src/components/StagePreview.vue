<script setup lang="ts">
// 舞台预览（W3，施工图 §6.2.1）：右栏 16:9 预览 + 提词器小窗共用。
// - 静态页：<img> ← hcimg://preview/<item>/<page>?v=<rev>（hc-stage 离屏渲染整页）。
// - 视频页：<video> 直接播视频（背景视频=Bg 槽 / 视频节目=Item 槽，硬件解码，沿用 asset 协议）+ <img class="stage-overlay">
//   透明叠加层（hcimg://overlay/…：压暗/叠加图/块/正文/标题，α=0 底）；视频打不开→回落静态预览图 + toast。
// - 是否视频由 Rust `preview_meta` 判定（与投影同口径：resolve 后文件存在才算视频）。
// - mock（浏览器静态验收）下仍用 SVG 占位。
//
// 2026-12-25 防抖重写（用户：「点击依然会画面抖动」）：
//   旧实现只有一个舞台槽，换页时把「正在播的视频」也一起 opacity:0，等新页叠层 load 再显形，
//   中间露出静态封面/首帧，视频背景一动一静就像画面抖了一下；换不同视频页还要先显示旧页静态封面几百毫秒。
//   现在双槽 A/B 叠放：当前可见槽（activeSlot）**完全不动**直到新页的帧真正就绪——
//     · 静态→静态：同一 <img> 原地换 src，浏览器自己保留旧位图到新图解码完（不白屏不重建）；
//     · 视频→同源同槽视频：正在播的 <video> 不换元素不重播，只原地换叠层；
//     · 换视频/图上视频/视频上图：新帧放另一槽（当前槽下面一层，opus 照常解码出帧），等 video 首帧
//       （requestVideoFrameCallback，回退 400ms）+ 叠层 img load 都完成、且 Rust preview_meta 已落定，
//       一次性把新槽抬到最上层；旧槽暂停保留最后一帧，不再闪静态封面。
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { displayIsOpen, resetCountdown, showToast, store, videoDuckFactor } from '../stores/console'
import { ed, edStartEdit, enterEditDesk, enterQuickEdit, exitEditDesk, num } from '../stores/editDesk'
import { itemPages } from '../lib/pages'
import { editBgSignature } from '../lib/editBg'
import QuickEditCanvas from './QuickEditCanvas.vue'
import { provisionalPreviewMeta, shouldArmVideoFrame, shouldPlayPreviewVideo, shouldUnloadSlotVideo, slotMediaKey, type PreviewMeta } from '../lib/stagePreview'
import { isBgSoundOn, planPageBg } from '../lib/bgSound'
import { svgStage } from '../mock/mock'

const props = withDefaults(defineProps<{ mode?: 'dock' | 'prompter' }>(), { mode: 'dock' })

type Meta = PreviewMeta
type SlotId = 'a' | 'b'
type SlotKind = 'empty' | 'image' | 'video'

interface DesiredFrame {
  kind: 'image' | 'video'
  /** 帧版本 key（item/page/rev/seq/叠层都不同则 key 不同） */
  key: string
  /** 视频身份：同一视频 URL + 同一槽（Bg/Item）→ 正在播的元素可原地续播 */
  identity: string
  /** Rust preview_meta 是否已落定（落定前不翻静态帧，避免先露静态再换视频的双跳） */
  settled: boolean
  imgSrc: string
  videoUrl: string
  vslot: '' | 'item' | 'bg'
  overlaySrc: string
  videoStyle: Record<string, string>
  itemVideo: boolean
  /** 对应的 (item,page) 键，视频打不开时用于记 failedKeys */
  metaKey: string
}

interface StageSlot {
  gen: number
  kind: SlotKind
  key: string
  identity: string
  metaKey: string
  imgKey: string
  imgSrc: string
  imgLoadedKey: string
  vidKey: string
  videoUrl: string
  vslot: '' | 'item' | 'bg'
  itemVideo: boolean
  videoStyle: Record<string, string>
  overlayKey: string
  overlaySrc: string
  overlayLoadedSrc: string
  /** 2026-12-25（fix6 返工）：叠层双缓冲 —— a/b 两层 <img class="stage-overlay"> 交替显示，
   *  同一视频槽换叠层时不让可见层原地换 src（WebView2 会闪空），新叠层在隐藏层 load 完再翻过去。 */
  overlaySrcA: string
  overlaySrcB: string
  overlayLoadedA: string
  overlayLoadedB: string
  overlayShown: 'a' | 'b'
  videoLoadedKey: string
  muted: boolean
}

function emptySlot(): StageSlot {
  return {
    gen: 0,
    kind: 'empty',
    key: '',
    identity: '',
    metaKey: '',
    imgKey: '',
    imgSrc: '',
    imgLoadedKey: '',
    vidKey: '',
    videoUrl: '',
    vslot: '',
    itemVideo: false,
    videoStyle: {},
    overlayKey: '',
    overlaySrc: '',
    overlayLoadedSrc: '',
    overlaySrcA: '',
    overlaySrcB: '',
    overlayLoadedA: '',
    overlayLoadedB: '',
    overlayShown: 'a',
    videoLoadedKey: '',
    muted: true,
  }
}

const slotIds: SlotId[] = ['a', 'b']
const slots = reactive<Record<SlotId, StageSlot>>({ a: emptySlot(), b: emptySlot() })
const activeSlot = ref<SlotId>('a')
const videoEls: Partial<Record<SlotId, HTMLVideoElement | null>> = {}

const item = computed(() => store.ui.itemIndex)
const page = computed(() => store.ui.pageIndex)
const rev = computed(() => store.ui.revision)
const seq = computed(() => store.planSeq)

/** hcimg 自定义协议（Windows：http://hcimg.localhost/<path>）。 */
function hcimg(path: string): string {
  return `http://hcimg.localhost/${path}`
}

/** P1-6：倒计时页预览每秒刷新一次（hc-stage 按 cdStart 实时算剩余秒数；hccimg 端忽略 cd 参数）。 */
const countTick = ref(0)
let countTimer: number | undefined
const isCountdown = computed(() => String(store.plan.items[store.ui.itemIndex]?.type ?? '') === 'countdown')
function syncCountTimer(): void {
  if (isCountdown.value && props.mode === 'dock') {
    if (!countTimer) countTimer = window.setInterval(() => { countTick.value++ }, 400)
  } else if (countTimer) {
    window.clearInterval(countTimer)
    countTimer = undefined
  }
}
watch(isCountdown, () => syncCountTimer(), { immediate: true })
onMounted(() => syncCountTimer())
onBeforeUnmount(() => {
  if (countTimer) window.clearInterval(countTimer)
  countTimer = undefined
})

const previewUrl = computed(() => {
  const extra = isCountdown.value ? `&cd=${countTick.value}` : ''
  return hcimg(`preview/${item.value}/${page.value}?v=${rev.value}&s=${seq.value}&c=${store.currentSession}${extra}`)
})
const overlayUrl = computed(() => hcimg(`overlay/${item.value}/${page.value}?v=${rev.value}&s=${seq.value}&c=${store.currentSession}`))

const quickOn = computed(() => props.mode === 'dock' && ed.on && ed.quick)
const quickBgUrl = computed(
  () => hcimg(`bg/${item.value}/${page.value}?v=${editBgSignature(planItem.value, page.value)}&c=${store.currentSession}`),
)

/** 单击画布上的字块 → 弹右栏小编辑窗口并直接改字（6.3 小窗口口径）；点空白也弹小窗口但不进改字态。 */
function hitQuickBlock(px: number, py: number): number {
  let best = -1
  let bestArea = 1e9
  ed.blocks.forEach((b, i) => {
    if (!b) return
    const t = String(b.type ?? 'text')
    if (t === 'img' || t === 'shape' || ['clock', 'timer', 'songTitle', 'songLyrics', 'verse', 'bibleChapter', 'notice'].includes(t)) return
    const x = num(b.x, 0)
    const y = num(b.y, 0)
    const w = num(b.w, 84)
    const fs = num(b.fs, 4)
    const lh = num(b.lh, 1.25)
    const lines = String(b.text ?? '').split('\n').length || 1
    const hPct = b.h != null && num(b.h, 0) > 0 ? num(b.h, 0) : Math.max(fs * 1.25, lines * fs * lh) * (16 / 9) + 2.5
    if (px >= x - 1.5 && px <= x + w + 1.5 && py >= y - 1.5 && py <= y + hPct) {
      const area = w * hPct
      if (area < bestArea) { bestArea = area; best = i }
    }
  })
  return best
}
/** P1-6：双击舞台上空白（非倒计时）→ 进编辑工作台（6.3 `#stage dblclick`）；点字块则走小编辑。 */
function onStageDblClick(): void {
  if (props.mode !== 'dock') return
  const t = String(store.plan.items[store.ui.itemIndex]?.type ?? '')
  if (t === 'countdown') return
  if (ed.on) return
  enterEditDesk()
}
/** 倒计时节目预览点击 = 重计时；普通节目单击画布 = 弹右栏小编辑窗口（命中字块就直接改字）。 */
async function onStageClick(e: MouseEvent): Promise<void> {
  if (props.mode !== 'dock') return
  if (isCountdown.value) {
    if (await resetCountdown(item.value)) countTick.value++
    return
  }
  if (ed.on) {
    // 小编辑里点画布空白 → 收起小编辑（点字块由 QuickEditCanvas 的 mousedown 处理）
    if (ed.quick) {
      const t = e.target as HTMLElement | null
      if (!t || !t.closest('.fb')) exitEditDesk()
    }
    return
  }
  const st = e.currentTarget as HTMLElement | null
  const r = st?.getBoundingClientRect()
  const px = r && r.width ? ((e.clientX - r.left) / r.width) * 100 : -1
  const py = r && r.height ? ((e.clientY - r.top) / r.height) * 100 : -1
  enterQuickEdit()
  if (!ed.blocks.length) return
  const hit = hitQuickBlock(px, py)
  const firstText = ed.blocks.findIndex((b) => b && b.type !== 'img' && b.type !== 'shape' && !['clock', 'timer', 'songTitle', 'songLyrics', 'verse', 'bibleChapter', 'notice'].includes(String(b.type ?? 'text')))
  const target = hit >= 0 ? hit : firstText
  if (target >= 0) {
    edStartEdit(target)
  } else {
    ed.sel = ed.blocks.length ? 0 : -1
  }
}

const metaCache = ref<Record<string, Meta>>({})
const metaSettled = ref<Record<string, boolean>>({})
const failedKeys = ref<Record<string, boolean>>({})
const metaKey = (i: number, p: number): string => `${i}:${p}`

const planItem = computed(() => store.plan.items[store.ui.itemIndex] as Record<string, unknown> | undefined)
/** 视频页预览默认自动起播（不再显示「播放/停止视频预览」按钮；投影窗始终不受影响）。 */
/** 根据当前 plan 同步推断视频源（视频节目=Item 槽；文本/诗歌页的动态背景=Bg 槽）。 */
const provisionalMeta = computed<Meta | null>(() => provisionalPreviewMeta(planItem.value, item.value, page.value))
/** 当前页元信息：优先 Rust 判定；没回来前用 plan 推断的动态背景占位，绝不沿用上一页的 kind/src（旧实现会先闪旧页视频再切静态）。 */
const meta = computed<Meta>(() => {
  const i = item.value
  const p = page.value
  const real = metaCache.value[metaKey(i, p)]
  if (real) return real
  return provisionalMeta.value ?? { kind: 'image', item: i, page: p }
})

/** 控制台预览底栏跑马灯（6.3 `#noticePrev` / syncNoticePreview）：镜像当前通知文案。 */
const noticeText = computed(() => String(store.ui.notice?.text ?? '').replace(/\s+/g, ' ').trim())
const noticePrev = ref<HTMLElement | null>(null)
const noticeTrack = ref<HTMLElement | null>(null)
let noticeAnim: Animation | undefined

function syncNoticePrev(): void {
  if (noticeAnim) {
    noticeAnim.cancel()
    noticeAnim = undefined
  }
  const el = noticePrev.value
  const track = noticeTrack.value
  if (!el || !track || !noticeText.value) return
  requestAnimationFrame(() => {
    if (!noticePrev.value || !noticeTrack.value) return
    const cw = el.clientWidth || window.innerWidth
    const tw = track.scrollWidth || (track.firstElementChild as HTMLElement | null)?.scrollWidth || 0
    const speed = Math.max(cw * 0.12, 90) // px/秒：整整一屏约 8 秒走完（6.3 同款公式）
    const dur = Math.max(6500, ((cw + tw) / speed) * 1000)
    noticeAnim = track.animate(
      [{ transform: `translateX(${cw}px)` }, { transform: `translateX(${-tw}px)` }],
      { duration: dur, iterations: Infinity, easing: 'linear' },
    )
  })
}

watch(noticeText, () => void nextTick(syncNoticePrev), { immediate: true })

// 计划/场次变更后页号对应的内容已变（如插页后整体顺延），清掉旧的 (item,page) 视频判定缓存，
// 避免点击被顺延的页时先按旧缓存播错视频再切回来（闪一下）。
watch(
  [seq, () => store.currentSession],
  () => {
    metaCache.value = {}
    metaSettled.value = {}
    failedKeys.value = {}
  },
  { immediate: true },
)

watch(
  () => [item.value, page.value, rev.value, seq.value, store.mock] as const,
  async () => {
    if (store.mock) return
    const i = item.value
    const p = page.value
    const k = metaKey(i, p)
    // 页面/计划变化时允许重试之前失败过的视频
    if (failedKeys.value[k]) {
      const nf = { ...failedKeys.value }
      delete nf[k]
      failedKeys.value = nf
    }
    try {
      const m = await invoke<Meta>('preview_meta', { item: i, page: p })
      if (m && typeof m === 'object') {
        // 按请求的 (item,page) 落缓存；快速连翻时各页互不覆盖，当前页计算属性只读自己的 key。
        metaCache.value = { ...metaCache.value, [k]: { ...m, item: m.item ?? i, page: m.page ?? p } }
      }
    } catch {
      // 保留 plan 推断的动态视频占位（若存在）或回退静态预览图
    } finally {
      metaSettled.value = { ...metaSettled.value, [k]: true }
    }
  },
  { immediate: true },
)

const mockImg = computed(() => {
  const p = itemPages(store.plan, store.ui)[page.value] ?? { lines: [''], hue: 210 }
  return svgStage(p.lines, p.hue)
})

/** 当前应该显示的帧（唯一事实来源）。prompter 小窗恒静态图省一份解码；mock 用 SVG。 */
const NO_VIDEO_STYLE: Record<string, string> = {}
const desired = computed<DesiredFrame | null>(() => {
  const i = item.value
  const p = page.value
  const mk = metaKey(i, p)
  if (store.mock) {
    const src = mockImg.value
    return {
      kind: 'image', key: `mock|${src}`, identity: `mock|${src}`, settled: true,
      imgSrc: src, videoUrl: '', vslot: '', overlaySrc: '', videoStyle: NO_VIDEO_STYLE, itemVideo: false, metaKey: mk,
    }
  }
  if (props.mode === 'prompter') {
    const src = previewUrl.value
    return {
      kind: 'image', key: `img|${src}`, identity: `img|${src}`, settled: true,
      imgSrc: src, videoUrl: '', vslot: '', overlaySrc: '', videoStyle: NO_VIDEO_STYLE, itemVideo: false, metaKey: mk,
    }
  }
  const settled = !!metaSettled.value[mk] || !!metaCache.value[mk]
  const m = meta.value
  const videoOk = shouldPlayPreviewVideo(m, i, p, !!failedKeys.value[mk])
  if (videoOk) {
    const raw = m.videoSrc as string
    const vu = /^https?:\/\//i.test(raw) ? raw : convertFileSrc(raw)
    const vslot: 'item' | 'bg' = m.slot === 'item' ? 'item' : 'bg'
    const identity = `${vu}|${vslot}`
    const overlaySrc = overlayUrl.value
    return {
      kind: 'video',
      key: `vid|${i}:${p}|${rev.value}|${seq.value}|${identity}|${overlaySrc}`,
      identity,
      settled,
      imgSrc: '',
      videoUrl: vu,
      vslot,
      overlaySrc,
      videoStyle: {
        objectFit: m.slot === 'item' ? 'contain' : 'cover',
        background: m.slot === 'item' ? '#000' : 'transparent',
      },
      itemVideo: vslot === 'item',
      metaKey: mk,
    }
  }
  const src = previewUrl.value
  return {
    kind: 'image',
    key: `img|${src}`,
    identity: `img|${src}`,
    settled,
    imgSrc: src,
    videoUrl: '',
    vslot: '',
    overlaySrc: '',
    videoStyle: NO_VIDEO_STYLE,
    itemVideo: false,
    metaKey: mk,
  }
})

function setVideoEl(sid: SlotId, el: HTMLVideoElement | null): void {
  if (el) videoEls[sid] = el
  else delete videoEls[sid]
}

function configureSlot(sid: SlotId, slot: StageSlot, d: DesiredFrame): void {
  slot.gen += 1
  slot.kind = d.kind
  slot.key = d.key
  slot.identity = d.identity
  slot.metaKey = d.metaKey
  slot.imgKey = ''
  slot.imgSrc = ''
  slot.imgLoadedKey = ''
  slot.vidKey = ''
  slot.videoUrl = ''
  slot.vslot = ''
  slot.itemVideo = d.itemVideo
  slot.videoStyle = d.videoStyle
  slot.overlayKey = ''
  slot.overlaySrc = ''
  slot.overlayLoadedSrc = ''
  slot.overlaySrcA = ''
  slot.overlaySrcB = ''
  slot.overlayLoadedA = ''
  slot.overlayLoadedB = ''
  slot.overlayShown = 'a'
  slot.videoLoadedKey = ''
  slot.muted = true
  if (d.kind === 'image') {
    // 2026-12-25 内存优化：元素 key 用稳定值（不含 gen）→ 复用同一个 <img> 只换 src，不再每页销毁重建
    slot.imgKey = slotMediaKey('image')
    slot.imgSrc = d.imgSrc
  } else {
    slot.vidKey = slotMediaKey('video')
    slot.videoUrl = d.videoUrl
    slot.vslot = d.vslot
    slot.overlayKey = `ov|${slot.gen}`
    slot.overlaySrc = d.overlaySrc
    slot.overlaySrcA = d.overlaySrc
    // 复用同一个 <video>：若上一轮翻槽后释放过 src（dataset.released），回到同一 URL 时 Vue 认为 src prop 没变
    // 不会再写回属性 → 这里显式补上（换源会触发浏览器 load 算法）。
    const el = videoEls[sid]
    if (el) {
      delete el.dataset.released
      delete el.dataset.rvfc
      delete el.dataset.bgVolSet
      delete el.dataset.userPaused
      delete el.dataset.bgLoopOff
      if (el.getAttribute('src') !== d.videoUrl) el.setAttribute('src', d.videoUrl)
    }
  }
}

/** 同一视频槽换叠层（同源视频续播，不能重建 <video>）：不直接改可见 <img> 的 src（WebView2 会闪空），
 *  把新叠层放到隐藏层去加载，onSlotOverlayLoad 确认加载完才翻层；旧层留在下面直到被下一次覆盖。 */
function swapOverlay(slot: StageSlot, src: string): void {
  slot.overlaySrc = src
  const shown = slot.overlayShown
  const shownSrc = shown === 'a' ? slot.overlaySrcA : slot.overlaySrcB
  if (shownSrc === src) {
    slot.overlayLoadedSrc = src
    return
  }
  const other: 'a' | 'b' = shown === 'a' ? 'b' : 'a'
  const otherSrc = other === 'a' ? slot.overlaySrcA : slot.overlaySrcB
  const otherLoaded = other === 'a' ? slot.overlayLoadedA : slot.overlayLoadedB
  if (otherSrc === src && otherLoaded === src) {
    slot.overlayShown = other
    slot.overlayLoadedSrc = src
    return
  }
  if (other === 'a') slot.overlaySrcA = src
  else slot.overlaySrcB = src
  // 等 onSlotOverlayLoad 回调确认加载完再翻层
}

function pendingReady(p: StageSlot, d: DesiredFrame): boolean {
  if (p.kind !== d.kind || p.key !== d.key) return false
  if (d.kind === 'image') return p.imgLoadedKey === p.key
  return p.videoLoadedKey === p.key && p.overlayLoadedSrc === p.overlaySrc
}

let syncingStage = false
function syncStage(): void {
  if (syncingStage) return
  syncingStage = true
  try {
    const d = desired.value
    if (!d) return
    // preview_meta 没落定前先保持当前可见槽不动（避免暂定静态→视频二次切换）
    if (!d.settled) return
    const actId = activeSlot.value
    const act = slots[actId]
    // 1) 正在播的视频与原目标同源同槽：不重建不重播，叠层走双缓冲（隐藏在下面一层加载完再翻层）
    if (d.kind === 'video' && act.kind === 'video' && act.identity === d.identity) {
      if (act.overlaySrc !== d.overlaySrc) swapOverlay(act, d.overlaySrc)
      act.key = d.key
      act.metaKey = d.metaKey
      return
    }
    // 2) 静态→静态：同一张图（src 没变）只同步 key。
    //    2026-12-25（fix6 返工）：src 变了**不再原地换同一个 <img> 的 src**（WebView2 会闪空），
    //    统一走下面 3) 双槽：新图先在非 active 槽加载/解码完（imgLoadedKey 落定）再翻槽，旧的可见帧全程不动。
    if (d.kind === 'image' && act.kind === 'image' && act.imgSrc === d.imgSrc) {
      act.key = d.key
      act.metaKey = d.metaKey
      return
    }
    // 3) 需换槽：新帧放非 active 槽（当前可见槽下面一层）就绪后一次性抬起
    const otherId: SlotId = actId === 'a' ? 'b' : 'a'
    const p = slots[otherId]
    // 2026-12-25 内存优化：目标槽的视频元素若在翻走后已被卸载释放（dataset.released），
    // 即便状态字段看起来一致（回到之前看过的同一页）也必须重新 configure 恢复 src 重新加载。
    const otherEl = videoEls[otherId]
    const wasReleased = d.kind === 'video' && !!otherEl && otherEl.dataset.released === '1'
    const needConfig =
      wasReleased ||
      p.key !== d.key ||
      p.kind !== d.kind ||
      (d.kind === 'video'
        ? p.identity !== d.identity || p.overlaySrc !== d.overlaySrc || p.videoUrl !== d.videoUrl
        : p.imgSrc !== d.imgSrc)
    if (needConfig) configureSlot(otherId, p, d)
    if (!pendingReady(p, d)) return
    flipTo(otherId, d)
  } finally {
    syncingStage = false
  }
}

function flipTo(otherId: SlotId, d: DesiredFrame): void {
  const oldId: SlotId = activeSlot.value
  const old = slots[oldId]
  const oldEl = videoEls[oldId]
  if (old.kind === 'video' && oldEl) {
    oldEl.pause()
    oldEl.muted = true
    old.muted = true
    // 2026-12-25 内存优化：旧槽翻到下面（不可见）后立即卸载 src 并 load()，让 WebView2 释放该视频的解码器/帧缓冲；
    // 不释放的话被暂停的 <video> 继续占着整段视频的解码资源，连续切页 GPU 进程内存越积越大。
    if (shouldUnloadSlotVideo(old.kind, true)) {
      oldEl.dataset.released = '1'
      oldEl.removeAttribute('src')
      oldEl.load()
    }
  }
  const nextEl = videoEls[otherId]
  if (d.kind === 'video' && nextEl) {
    nextEl.muted = true
    void nextEl.play().catch(() => {})
  }
  activeSlot.value = otherId
  slots[otherId].key = d.key
  void nextTick(() => applyVideoAudio())
}

function onSlotImgLoad(sid: SlotId, e: Event): void {
  const s = slots[sid]
  const el = e.currentTarget as HTMLImageElement | null
  if (!el || el.dataset.key !== s.key) return
  s.imgLoadedKey = s.key
  syncStage()
}

function markVideoFrame(sid: SlotId, key: string): void {
  const s = slots[sid]
  if (s.kind !== 'video' || s.key !== key) return
  s.videoLoadedKey = key
  const el = videoEls[sid]
  if (el && sid !== activeSlot.value) {
    el.muted = true
    void el.play().catch(() => {})
  }
  syncStage()
}

function onSlotVideoReady(sid: SlotId, e: Event): void {
  const s = slots[sid]
  const el = e.currentTarget as HTMLVideoElement | null
  if (!el || el.dataset.released === '1' || el.dataset.key !== s.key) return
  const key = s.key
  if (s.videoLoadedKey === key) return
  // 用户点过停止/暂停后，seek 回 0 会再次触发 canplay；此时绝不能自动续播（2026-12-28 实测：停完 50ms 又自己播）。
  if (el.paused && el.dataset.userPaused !== '1') void el.play().catch(() => {})
  // 等首帧真正出画再翻槽（pending 槽就在当前槽下面一层正常解码，rVFC 会触发）；不支持时直接算就绪
  const v = el as HTMLVideoElement & { requestVideoFrameCallback?: (cb: () => void) => number }
  if (typeof v.requestVideoFrameCallback === 'function') {
    // 2026-12-25 内存优化：<video> 复用后不能用常量 '1' 当门闩（第 2 个视频起就不会再注册 rVFC）→ 按 frame key 注册
    if (!shouldArmVideoFrame(el.dataset.rvfc, key)) return
    el.dataset.rvfc = key
    v.requestVideoFrameCallback(() => markVideoFrame(sid, key))
    // 兜底：个别机器 rVFC 不回调也不能卡住不翻页
    window.setTimeout(() => markVideoFrame(sid, key), 400)
  } else {
    markVideoFrame(sid, key)
  }
}

function onSlotOverlayLoad(sid: SlotId, e: Event): void {
  const s = slots[sid]
  if (s.kind !== 'video') return
  const el = e.currentTarget as HTMLImageElement | null
  const layer: 'a' | 'b' = el?.dataset?.ov === 'b' ? 'b' : 'a'
  const src = layer === 'a' ? s.overlaySrcA : s.overlaySrcB
  if (layer === 'a') s.overlayLoadedA = src
  else s.overlayLoadedB = src
  if (!src) return
  if (s.overlayShown === layer) {
    // 当前显示层加载完成（新配置的槽 / 当前层重载）：记到 overlayLoadedSrc，pendingReady 靠它决定能否翻槽
    s.overlayLoadedSrc = src
    syncStage()
    return
  }
  if (src === s.overlaySrc) {
    // 隐藏层加载完成的正是目标叠层 → 翻层（旧层仍在下面，画面不闪空）
    s.overlayShown = layer
    s.overlayLoadedSrc = src
    syncStage()
  }
}

function onSlotVideoError(sid: SlotId, e: Event): void {
  const s = slots[sid]
  const el = e.currentTarget as HTMLVideoElement | null
  // 翻槽后主动卸载旧 src（el.load()）触发的 error 不算失败
  if (!el || el.dataset.released === '1' || el.dataset.key !== s.key) return
  const mk = s.metaKey
  if (!failedKeys.value[mk]) {
    failedKeys.value = { ...failedKeys.value, [mk]: true }
    showToast('视频预览打不开，已回落静态预览图', 'error')
  }
  syncStage()
}

watch(desired, () => syncStage(), { immediate: true })

/** 6.3 口径 + 2026-12-28：节目视频页在控制台预览里直接播，投影关着时预览出声、开着时静音（声音交给投影窗）；
 *  背景视频按 settings.bgSound 开关出声（默认静音，可在播放控制条 🔊 / 页面卡右键开关；投影开着时预览静音，由投影窗出声）。 */
const itemObj = computed(() => store.plan.items[store.ui.itemIndex] as Record<string, unknown> | undefined)
const itemVol = computed(() => {
  const raw = itemObj.value?.volume
  const n = Number(raw)
  return raw != null && Number.isFinite(n) ? n : 80
})
const itemLoop = computed(() => !!itemObj.value?.loop)
const activeState = computed(() => slots[activeSlot.value])
/** 舞台预览角标：只有单独的「视频节目」挂视频 logo；背景视频等背景素材不挂（用户 2026-12-28 明确）。 */
const videoBadge = computed<{ text: string; title: string } | null>(() => {
  if (props.mode !== 'dock' || quickOn.value) return null
  const s = activeState.value
  if (!s || s.kind !== 'video' || s.vslot !== 'item') return null
  return { text: '视频', title: '视频节目画面（下方控制栏可播放/调音量）' }
})
const isItemVideo = computed(() => activeState.value.kind === 'video' && activeState.value.vslot === 'item')
const rawBgPath = computed(() => planPageBg(itemObj.value, page.value))
/** 当前页背景视频是否开启声音：raw 路径（pageBgs/item.bg）与 Rust preview_meta 解析后的路径都按同一 bgPathKey 查。 */
const bgSoundOn = computed(() => {
  const cands = [rawBgPath.value]
  if (meta.value?.slot === 'bg' && meta.value?.videoSrc) cands.push(String(meta.value.videoSrc))
  return isBgSoundOn(store.settings, ...cands)
})

function applyVideoAudio(): void {
  const sid = activeSlot.value
  const s = slots[sid]
  const el = videoEls[sid]
  if (!el || s.kind !== 'video') return
  if (!isItemVideo.value) {
    // 背景视频：默认静音；settings.bgSound 开启且投影关着时预览才出声（投影开着时声音交给投影窗）。
    // 不再无条件 muted=true —— 这是 2026-12-28 用户反馈「背景视频没声音」的控制台侧根因。
    const muted = displayIsOpen() || !bgSoundOn.value
    // 音量只在视频装载/换源时重置为 100%，之后保留控制条拖出来的值（避免快照到来把音量打回 1）。
    if (el.dataset.bgVolSet !== '1') {
      el.volume = 1
      el.dataset.bgVolSet = '1'
    }
    el.muted = muted
    // 背景视频默认循环；播放控制条的「循环」按钮可临时关掉（dataset.bgLoopOff 随换源清空恢复默认）
    el.loop = el.dataset.bgLoopOff !== '1'
    s.muted = muted
    return
  }
  el.volume = Math.max(0, Math.min(1, (itemVol.value / 100) * videoDuckFactor()))
  // 投影开着时预览恒静音（声音交给投影窗）；投影关着时可以点 🔊 手动静音（dataset.userMuted，随 <video> 重建自然清空）。
  const muted = displayIsOpen() || el.dataset.userMuted === '1'
  el.muted = muted
  s.muted = muted
  el.loop = itemLoop.value
}
// 注意：这里必须 watch 一个稳定字符串 key（不是每次返回新数组的 getter），
// 否则 core 每次快照更新都会误触发 applyVideoAudio → 把背景视频音量打回 100%。
const videoAudioKey = computed(() =>
  [
    activeSlot.value,
    activeState.value.kind,
    activeState.value.vidKey,
    activeState.value.vslot,
    isItemVideo.value ? 1 : 0,
    itemVol.value,
    itemLoop.value ? 1 : 0,
    rawBgPath.value,
    bgSoundOn.value ? 1 : 0,
    displayIsOpen() ? 1 : 0,
    // 2026-12-25：控制台预览视频的「智能音量避让」（本地麦克风讲话中 / 开关 / 设定值）也要触发重设音量
    itemObj.value?.smartDuck ? 1 : 0,
    store.mic.speaking ? 1 : 0,
    store.mic.available === false ? 0 : store.mic.available === true ? 1 : 2,
    Number(store.settings?.duckLevel) || 0,
  ].join('|'),
)
watch(
  videoAudioKey,
  async () => { await nextTick(); applyVideoAudio() },
  { immediate: true },
)
</script>

<template>
  <div class="stage" :class="{ 'prompter-stage': mode === 'prompter', 'qe-on': quickOn }" :id="mode === 'dock' ? 'stage' : undefined" @click="onStageClick" @dblclick="onStageDblClick">
    <template v-if="quickOn">
      <img class="stage-img qe-bg" :src="quickBgUrl" alt="" draggable="false">
      <QuickEditCanvas />
    </template>
    <template v-else>
    <div
      v-for="sid in slotIds"
      :key="sid"
      class="stage-slot"
      :class="{ on: activeSlot === sid }"
    >
      <img
        v-if="slots[sid].kind === 'image'"
        :id="mode === 'dock' && activeSlot === sid ? 'bgImg' : undefined"
        class="stage-img"
        :key="slots[sid].imgKey"
        :data-key="slots[sid].key"
        :src="slots[sid].imgSrc"
        alt=""
        style="display:block"
        @load="onSlotImgLoad(sid, $event)"
        @error="onSlotImgLoad(sid, $event)"
      >
      <template v-else-if="slots[sid].kind === 'video'">
        <video
          :id="mode === 'dock' && activeSlot === sid ? 'bgEl' : undefined"
          :ref="(el: any) => setVideoEl(sid, el as HTMLVideoElement | null)"
          class="bg-video"
          :key="slots[sid].vidKey"
          :data-key="slots[sid].key"
          :src="slots[sid].videoUrl"
          :style="slots[sid].videoStyle"
          :muted="slots[sid].muted"
          :loop="slots[sid].itemVideo ? itemLoop : true"
          playsinline
          preload="auto"
          @loadeddata="onSlotVideoReady(sid, $event)"
          @canplay="onSlotVideoReady(sid, $event)"
          @error="onSlotVideoError(sid, $event)"
        ></video>
        <img
          v-if="slots[sid].overlaySrcA"
          class="stage-overlay ov-layer"
          :class="{ 'ov-on': slots[sid].overlayShown === 'a' }"
          :key="slots[sid].overlayKey + ':a'"
          data-ov="a"
          :src="slots[sid].overlaySrcA"
          alt=""
          @load="onSlotOverlayLoad(sid, $event)"
          @error="onSlotOverlayLoad(sid, $event)"
        >
        <img
          v-if="slots[sid].overlaySrcB"
          class="stage-overlay ov-layer"
          :class="{ 'ov-on': slots[sid].overlayShown === 'b' }"
          :key="slots[sid].overlayKey + ':b'"
          data-ov="b"
          :src="slots[sid].overlaySrcB"
          alt=""
          @load="onSlotOverlayLoad(sid, $event)"
          @error="onSlotOverlayLoad(sid, $event)"
        >
      </template>
    </div>
    <template v-if="mode === 'dock'">
      <div class="mask" id="maskEl" style="opacity:0"></div>
      <div class="ovl" id="ovlEl"></div>
      <div class="layer" id="layer"></div>
      <div id="fed"></div>
      <div class="notice-prev" id="noticePrev" ref="noticePrev" :class="{ on: !!noticeText }">
        <div v-if="noticeText" class="np-track" ref="noticeTrack"><span>{{ noticeText }}</span></div>
      </div>
      <div class="meta" id="meta"></div>
      <div class="pageno" id="pageno"></div>
      <div v-if="videoBadge" class="stage-vid" :title="videoBadge.title">
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <rect x="2.2" y="5" width="19.6" height="14" rx="3" fill="currentColor" />
          <path d="M9.8 8.9v6.2l5.4-3.1z" fill="#fff" />
        </svg>
        <span>{{ videoBadge.text }}</span>
      </div>
    </template>
    </template>
  </div>
</template>