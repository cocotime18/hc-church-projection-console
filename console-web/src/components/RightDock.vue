<script setup lang="ts">
// 右栏浮动面板（6.3 `#float`：fbar + fbody/stage + music-dock + prompter-dock）。
// W3：docked 模式（同 6.3 默认：宽 600、top 80、贴右）；预览/提词器改 <StagePreview>（hcimg 真渲染 + 视频页叠加层）；
// 内置音乐列表读 `state.musicList`（6.3 syncMusicDock 同款 DOM：.md-item > .mi + .mt > .md-copy + .md-x）。
// W5b：音乐坞接 media.cmd（点歌播放/暂停/停止/音量/拖动/智能模式，读 state.media.bgm）；fPrev/fBg/fNext → 背景抽屉/循环换背景。
// W9b-2（A13）：右栏浮动窗拖动/缩放/磁吸/停靠 + 📌钉住 —— 照 6.3 `07-panels-p1.js loadFloat/applyDock/clampFloat` 与
// `07-panels-p2.js initFloat`（fs = left/top/width/height/docked，落 localStorage floatRect；钉住落 floatPin）。
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import {
  bgmSmartBadge,
  cycleBg,
  displayIsOpen,
  openBg,
  openCtx,
  openLocalMediaDialog,
  openOnlineLinkDialog,
  pickAndPlayBgm,
  playBgm,
  refreshState,
  removeMusicAt,
  seekBgm,
  setBgmSmart,
  setBgmVolume,
  showToast,
  stopBgm,
  store,
  toggleBgmPlay,
  toggleProjection,
  toggleSplit,
  wip,
  type CtxItem,
} from '../stores/console'
import StagePreview from './StagePreview.vue'
import MediaBar from './MediaBar.vue'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import QuickEditBar from './QuickEditBar.vue'
import { ed, enterEditDesk } from '../stores/editDesk'
// W7b：PPT 演示坞（6.3 `#pptDock` 在 `#float` 内、music-dock 之前 —— 与 6.3 console.html 310/329 行一致）
import { onPptScreen, ppt, pptCloseDock, pptCommand, pptPageText, pptPlayText, pptStatusText, pickPptFile, startPpt } from '../stores/ppt'
// W8b-2：提词器小窗 iframe（LAN /prompter）+ 青年/中老年 + 独立浮窗
import { prom, promDockSrc, promResolveOrigin, promSetAud, promToggleFloat } from '../stores/prompter'
// V1-1：浮窗/钉住状态落盘 data/ui-prefs.json（localStorage 兜底），重启读取并夹回可见范围
import { prefsGet, prefsSet } from '../lib/shell'

// ---------- W9b-2（A13）：浮动窗（6.3 #float：拖动 / 四边+右下角缩放 / 磁吸 / 停靠 / 📌钉住） ----------
const SNAP = 14
const HDR_MIN = 840 // 停靠时中间区（左栏+中栏）最少保留的宽度：1280 宽 → 右栏 440、1366 宽 → 526，1366 以上回到 600；小屏不再把右栏压成 320 导致竖排
const HDR_H = 80 // 三栏顶栏高度，停靠预览从顶栏下沿开始
const DEFAULT_DOCK_W = 600
const SPLIT_DOCK_W = 285 // 切屏时右侧预览栏收窄到 285（6.3 SPLIT_DOCK_W）
interface FloatRect {
  left: number
  top: number
  width: number
  height: number
  docked: boolean
}
const fs = reactive<FloatRect>({ left: 0, top: HDR_H, width: DEFAULT_DOCK_W, height: 0, docked: true })
// 用户拖出来的停靠宽度（跨重启记住，作为以后默认）；切屏时的 285 只是临时显示宽度，不写进这里
let userDockW = DEFAULT_DOCK_W
const floatPinned = ref(false)
// 右栏「收起侧边栏」(Ctrl+B)：收起后中间区占满，右上角保留一个展开按钮
const dockCollapsed = ref(false)
// 2026-12-25 修复：之前写死 true 导致右栏边框/⠿ 手柄所有拖动和缩放全部被 return 掉（拉动无用）。
// 普通主界面必须允许拖边框改宽度、拖 ⠿ 调栏宽/移浮窗（与 6.3 initFloat 一致）。
const forceDocked = ref(false)
const dragCls = ref(false)
const magnetCls = ref(false)
const snapCls = ref(false)
let snapTimer: number | undefined

function fMaxDockW(): number {
  return Math.max(260, window.innerWidth - HDR_MIN)
}
function clampFloat(): void {
  const W = window.innerWidth
  const H = window.innerHeight
  fs.width = Math.max(260, Math.min(fs.width, fs.docked ? Math.max(260, W - HDR_MIN) : W - 40))
  fs.height = Math.max(200, Math.min(fs.height, H - HDR_H))
  fs.left = Math.max(0, Math.min(fs.left, W - fs.width))
  fs.top = Math.max(HDR_H, Math.min(fs.top, H - fs.height))
}
/** 停靠：--dockW + body.docked（6.3 applyDock）；浮窗时 --dockW=0、body 不带 docked。 */
function applyDock(): void {
  if (fs.docked) {
    fs.width = Math.max(260, Math.min(fs.width, window.innerWidth - HDR_MIN))
    fs.top = HDR_H
    fs.height = window.innerHeight - HDR_H
    fs.left = window.innerWidth - fs.width
  } else {
    clampFloat()
  }
  const collapsed = fs.docked && dockCollapsed.value && !store.splitMode
  document.documentElement.style.setProperty('--dockW', fs.docked && !collapsed ? fs.width + 'px' : '0px')
  document.body.classList.toggle('docked', fs.docked)
  document.body.classList.toggle('dock-collapsed', collapsed)
}
function persistFloat(): void {
  const rect = { left: fs.left, top: fs.top, width: fs.width, height: fs.height, docked: fs.docked }
  try { localStorage.setItem('floatRect', JSON.stringify({ ...rect, dockWidth: userDockW })) } catch {}
  void prefsSet({ floatRect: rect, dockWidth: userDockW, floatPin: floatPinned.value })
}
function saveFloat(): void {
  persistFloat()
}
async function loadFloat(): Promise<void> {
  let saved: Record<string, unknown> = {}
  let savedPin: boolean | null = null
  try { saved = JSON.parse(localStorage.getItem('floatRect') || '{}') } catch { saved = {} }
  const pinRaw = localStorage.getItem('floatPin')
  if (pinRaw === '1') savedPin = true
  else if (pinRaw === '0') savedPin = false
  // 磁盘 prefs（data/ui-prefs.json）优先，localStorage 兜底
  try {
    const pre = await prefsGet()
    const pr = pre?.floatRect
    if (pr && typeof pr === 'object') saved = { ...saved, ...(pr as Record<string, unknown>) }
    if (typeof pre?.floatPin === 'boolean') savedPin = pre.floatPin
  } catch { /* 读不到就用 localStorage */ }
  if (saved && typeof saved === 'object') {
    if (Number.isFinite(saved.left)) fs.left = Number(saved.left)
    if (Number.isFinite(saved.top)) fs.top = Number(saved.top)
    if (Number.isFinite(saved.width)) fs.width = Number(saved.width)
    if (Number.isFinite(saved.height)) fs.height = Number(saved.height)
    fs.docked = saved.docked === undefined ? true : !!saved.docked
    if (Number.isFinite(saved.dockWidth)) userDockW = Number(saved.dockWidth)
    else if (fs.docked && Number.isFinite(saved.width)) userDockW = fs.width
  }
  userDockW = Math.max(260, userDockW)
  if (forceDocked.value) {
    fs.docked = true
    fs.width = store.splitMode ? SPLIT_DOCK_W : userDockW
  }
  if (savedPin != null) floatPinned.value = savedPin
  if (localStorage.getItem('fEditOpen') === '1' && !fs.docked) {
    // 上次编辑放大后未正常退出：启动时先按用户停靠宽度收回
    fs.docked = true
    fs.width = userDockW
    fs.height = window.innerHeight - HDR_H
    fs.top = HDR_H
    localStorage.removeItem('fEditOpen')
  }
  if (!Number.isFinite(fs.left) || fs.left === 0) fs.left = Math.max(320, window.innerWidth - fs.width - 16)
  if (fs.docked) {
    // 停靠窗保持满高贴右；宽度用用户拖出来的宽度（只在当前窗口放不下时临时夹紧，不再重置回 600）
    fs.width = Math.max(260, Math.min(userDockW, fMaxDockW()))
    if (store.splitMode) fs.width = Math.min(SPLIT_DOCK_W, fs.width)
    fs.top = HDR_H
    fs.height = window.innerHeight - HDR_H
  } else {
    // 浮窗：保留上次的位置/大小，缺省补一版；随后夹回可见范围
    if (!Number.isFinite(fs.height) || fs.height <= 0) fs.height = Math.round(window.innerHeight * 0.62)
    if (!Number.isFinite(fs.top) || fs.top <= 0) fs.top = Math.max(HDR_H, Math.round((window.innerHeight - fs.height) / 2))
  }
  clampFloat()
  applyDock()
  applyFloatPin()
}
/** 切屏时临时收窄到 285；退出切屏恢复用户拖出来的停靠宽度。只改显示，不覆盖用户偏好。 */
function sizeDockPreview(width: number): void {
  fs.docked = true
  fs.width = width
  fs.top = HDR_H
  fs.height = window.innerHeight - HDR_H
  fs.left = window.innerWidth - fs.width
  applyDock()
}
function applyFloatPin(): void {
  document.body.classList.toggle('float-pin', floatPinned.value)
}
function toggleDockCollapsed(): void {
  if (!fs.docked || store.splitMode) return
  dockCollapsed.value = !dockCollapsed.value
  applyDock()
}
function onSidebarKey(e: KeyboardEvent): void {
  if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return
  if (e.key.toLowerCase() !== 'b') return
  const t = e.target as HTMLElement | null
  if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return
  if (document.body.classList.contains('editdesk')) return
  e.preventDefault()
  toggleDockCollapsed()
}

// 拖动 / 缩放（6.3 initFloat 的 startDrag / startSize / mousemove / mouseup）
let dragMode: '' | 'move' | 'size' = ''
let dragDir = ''
let sx = 0
let sy = 0
let ox = 0
let oy = 0
let ow = 0
let oh = 0
function startDrag(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  if (t && t.closest('button')) return
  if (t && t.closest('.grip')) return
  if (forceDocked.value) return
  // 钉住时不让从停靠列拖出来，因为一拖就会改高度；浮窗只挪位置，不改大小
  if (floatPinned.value && fs.docked) return
  if (fs.docked) {
    // 从满高右列里拖出来：先收成一张浮窗卡片，否则满高时纵向动不了
    fs.docked = false
    fs.height = Math.min(fs.height, Math.round(window.innerHeight * 0.62))
    fs.top = Math.max(0, Math.min(fs.top, window.innerHeight - fs.height))
    applyDock()
  }
  dragMode = 'move'
  sx = e.clientX
  sy = e.clientY
  ox = fs.left
  oy = fs.top
  dragCls.value = true
  e.preventDefault()
}
/** 右栏 ⠿ 手柄：停靠时左右拖 = 调右栏宽度（真正“拉边框”）；浮窗时 = 移动浮窗。 */
function startGripResize(e: MouseEvent): void {
  if (!fs.docked) {
    startDrag(e)
    return
  }
  if (floatPinned.value || forceDocked.value) return
  dragMode = 'size'
  dragDir = 'l'
  sx = e.clientX
  sy = e.clientY
  ow = fs.width
  oh = fs.height
  ox = fs.left
  oy = fs.top
  dragCls.value = true
  e.preventDefault()
  e.stopPropagation()
}
function startSize(e: MouseEvent, d: string): void {
  if (floatPinned.value || forceDocked.value) return
  dragMode = 'size'
  dragDir = d
  sx = e.clientX
  sy = e.clientY
  ow = fs.width
  oh = fs.height
  ox = fs.left
  oy = fs.top
  // 停靠右列时拖左右边只改列宽；拖上下边会自动脱开成浮窗
  if (fs.docked && /t|b/.test(d)) {
    fs.docked = false
    fs.top = 0
    fs.height = Math.min(fs.height, Math.round(window.innerHeight * 0.82))
    applyDock()
    ow = fs.width
    oh = fs.height
    ox = fs.left
    oy = fs.top
    sx = e.clientX
    sy = e.clientY
  }
  dragCls.value = true
  e.preventDefault()
  e.stopPropagation()
}
function onFloatMove(e: MouseEvent): void {
  if (!dragMode) return
  if (dragMode === 'move') {
    fs.left = ox + (e.clientX - sx)
    fs.top = oy + (e.clientY - sy)
  } else {
    const dx = e.clientX - sx
    const dy = e.clientY - sy
    let w = ow
    let h = oh
    let left = ox
    let top = oy
    if (dragDir.includes('l')) {
      w = ow - dx
      left = ox + dx
    }
    if (dragDir.includes('r')) w = ow + dx
    if (dragDir.includes('t')) {
      h = oh - dy
      top = oy + dy
    }
    if (dragDir.includes('b')) h = oh + dy
    fs.width = w
    fs.height = h
    if (fs.docked) {
      fs.left = window.innerWidth - w
      fs.top = HDR_H
      fs.height = window.innerHeight - HDR_H
    } else {
      fs.left = left
      fs.top = top
    }
    if (fs.docked) document.documentElement.style.setProperty('--dockW', fs.width + 'px')
  }
  clampFloat()
  if (fs.docked) userDockW = fs.width
  // 磁吸：靠近哪条边就贴哪条边
  const W = window.innerWidth
  const H = window.innerHeight
  let snap = false
  if (fs.left < SNAP) {
    fs.left = 0
    snap = true
  }
  if (W - (fs.left + fs.width) < SNAP) {
    fs.left = W - fs.width
    snap = true
  }
  if (fs.top < HDR_H + SNAP) {
    fs.top = HDR_H
    snap = true
  }
  if (H - (fs.top + fs.height) < SNAP) {
    fs.top = H - fs.height
    snap = true
  }
  magnetCls.value = snap
  if (snap) {
    snapCls.value = true
    window.clearTimeout(snapTimer)
    snapTimer = window.setTimeout(() => (snapCls.value = false), 130)
  }
}
function onFloatUp(): void {
  if (!dragMode) return
  const wasMove = dragMode === 'move'
  dragMode = ''
  dragDir = ''
  dragCls.value = false
  magnetCls.value = false
  if (forceDocked.value) {
    fs.docked = true
    fs.width = store.splitMode ? SPLIT_DOCK_W : userDockW
    applyDock()
    saveFloat()
    return
  }
  if (wasMove) {
    const W = window.innerWidth
    const nearRight = W - (fs.left + fs.width) <= 6
    fs.docked = floatPinned.value ? false : nearRight
    if (fs.docked) {
      fs.left = W - fs.width
      userDockW = fs.width
    }
    applyDock()
  }
  saveFloat()
}
function onResize(): void {
  if (fs.docked) {
    fs.width = store.splitMode ? SPLIT_DOCK_W : Math.max(260, Math.min(userDockW, fMaxDockW()))
  }
  clampFloat()
  if (fs.docked) fs.left = window.innerWidth - fs.width
  applyDock()
  saveFloat()
}
watch(
  () => store.splitMode,
  (on) => sizeDockPreview(on ? SPLIT_DOCK_W : Math.max(260, Math.min(userDockW, fMaxDockW()))),
)
watch(
  () => store.ui.itemIndex,
  () => {
    if (forceDocked.value) sizeDockPreview(store.splitMode ? SPLIT_DOCK_W : userDockW)
  },
)

onMounted(() => {
  void loadFloat()
  applyFloatPin()
  window.addEventListener('resize', onResize)
  window.addEventListener('mousemove', onFloatMove)
  window.addEventListener('mouseup', onFloatUp)
  document.addEventListener('keydown', onSidebarKey)
  void promResolveOrigin()
  if (isTauri()) {
    void invoke<{ open?: boolean; single?: boolean }>('prompter_screen_status')
      .then((st) => applySecondState(st))
      .catch(() => {})
    void listen('prompter://state', (e) => applySecondState(e.payload as { open?: boolean; single?: boolean })).then((un) => {
      offPrompterState = un
    })
  }
})
onBeforeUnmount(() => {
  window.removeEventListener('resize', onResize)
  window.removeEventListener('mousemove', onFloatMove)
  window.removeEventListener('mouseup', onFloatUp)
  document.removeEventListener('keydown', onSidebarKey)
  window.clearTimeout(snapTimer)
  if (bgmPoll !== undefined) window.clearInterval(bgmPoll)
  window.clearTimeout(seekClearTimer)
  window.clearTimeout(volSendTimer)
  window.clearTimeout(volClearTimer)
  document.body.classList.remove('float-pin')
  offPrompterState?.()
})

const floatStyle = computed(() => ({
  left: fs.left + 'px',
  top: fs.top + 'px',
  width: fs.width + 'px',
  height: fs.height + 'px',
}))

// ---------- W8b：提词器第二屏（hc-prompter-svc 原生窗口；prompter_screen_toggle/status + prompter://state） ----------
const secondOn = ref(false)
const secondTip = ref('把提词器投到 HDMI 有线第二显示器（全屏）；再点关闭（Esc 也可关）')
function applySecondState(st: { open?: boolean; single?: boolean } | null | undefined): void {
  if (!st) return
  secondOn.value = !!st.open
  secondTip.value = st.single
    ? '只有 1 块屏幕：提词窗先窗口化；接上 HDMI 第二屏后自动全屏'
    : '把提词器投到 HDMI 有线第二显示器（全屏）；再点关闭（Esc 也可关）'
}
async function toggleSecond(): Promise<void> {
  if (!isTauri()) {
    wip('第二屏提词（桌面版）')
    return
  }
  try {
    const r = await invoke<{ open?: boolean; single?: boolean; display?: { label?: string } }>('prompter_screen_toggle')
    if (!r) return
    applySecondState(r)
    if (r.open) {
      if (r.single) showToast('只有 1 块屏幕：提词窗先窗口化，接上 HDMI 第二屏后自动全屏')
      else showToast('提词器已上第二屏' + (r.display?.label ? '：' + r.display.label : '') + '（Esc 关闭）')
    } else showToast('已关闭第二屏提词')
  } catch (e) {
    showToast('第二屏提词没打开：' + String((e as Error)?.message ?? e))
  }
}
let offPrompterState: (() => void) | undefined
/** W8b-2：提词器小窗 iframe 地址（prom.origin 是 reactive → 拿到端口后 computed 自动更新）。 */
const dockSrc = computed(() => (prom.origin ? promDockSrc() : 'about:blank'))

const music = computed(() => (store.ui.musicList ?? []).filter(Boolean))

// ---------- W5b：音乐坞（state.media.bgm + media.cmd） ----------
const bgm = computed(() => store.ui.media?.bgm ?? null)
const bgmPlaying = computed(() => !!bgm.value?.playing)
const smartMode = computed(() => bgm.value?.smart_mode ?? 'none')
// 2026-12-25：智能暂停/智能音量避让的状态文案（对齐 6.3 updateMusicSmartUI；纯函数 bgmSmartBadge 带单测）：
// 未开启 / 麦克风不可用 / 准备监听 / 待播放（开始播放音乐后自动监听） / 监听中 / 话筒讲话·已暂停 / 讲话中·音量 N%
const smartUi = computed(() => bgmSmartBadge(bgm.value, store.settings?.duckLevel))
const volPct = computed(() => Math.round((bgm.value?.volume ?? 0.8) * 100))
const seekVal = computed(() => {
  const b = bgm.value
  if (!b?.duration_ms) return 0
  return Math.max(0, Math.min(1000, Math.round(((b.position_ms ?? 0) / b.duration_ms) * 1000)))
})
const timeText = computed(() => `${fmtMs(bgm.value?.position_ms ?? 0)} / ${fmtMs(bgm.value?.duration_ms ?? 0)}`)
function fmtMs(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000))
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}
// 播放中轮询：media-svc 每 500ms 上报的 MediaState 在 core 只存不广播（不发事件）→ 桥不推 state，
// 音乐坞的进度/时间/按钮状态会一直停在点击那一刻（0:00 / 旧 playing），看起来「点不动/没反应」。
// 2026-12-25：智能暂停把音乐暂停后 playing=false，旧逻辑就停止轮询 → 停话后后端自动恢复播放，界面永远停在旧状态；
// 智能模式开着时也持续轮询（麦克风状态/挂起标记/讲话避让音量都在 state.media.bgm 里）。
const pollOn = computed(() => bgmPlaying.value || smartMode.value !== 'none')
let bgmPoll: number | undefined
watch(
  pollOn,
  (on) => {
    if (bgmPoll !== undefined) { window.clearInterval(bgmPoll); bgmPoll = undefined }
    if (on) bgmPoll = window.setInterval(() => void refreshState(), 400)
  },
  { immediate: true },
)
// 拖动中的本地值：回写旧状态别去抢用户手里的滑块，松手后等服务端对齐再放手
const seekDrag = ref<number | null>(null)
const volDrag = ref<number | null>(null)
let seekClearTimer: number | undefined
let volSendTimer: number | undefined
let volClearTimer: number | undefined
const seekShown = computed(() => seekDrag.value ?? seekVal.value)
const volShown = computed(() => volDrag.value ?? volPct.value)
const volBeforeMute = ref(80)
function normPath(p?: string | null): string {
  return String(p || '').replace(/\\/g, '/').toLowerCase()
}
function isPlaying(m: { title?: string; src?: string }): boolean {
  const b = bgm.value
  if (!b?.playing) return false
  if (b.path && m.src && normPath(b.path) === normPath(m.src)) return true
  return !!b.title && !!m.title && b.title === m.title
}
function toggleSmart(mode: 'duck' | 'pause'): void {
  // 传当前模式给 setBgmSmart：关闭时好区分提示「智能暂停已关闭」还是「智能音量避让已关闭」（同 6.3 toast）
  void setBgmSmart(smartMode.value === mode ? 'none' : mode, smartMode.value as 'none' | 'duck' | 'pause')
}
function onSeekInput(e: Event): void {
  seekDrag.value = Number((e.target as HTMLInputElement).value) || 0
}
function onSeek(e: Event): void {
  const p = Number((e.target as HTMLInputElement).value) || 0
  seekDrag.value = p
  window.clearTimeout(seekClearTimer)
  seekClearTimer = window.setTimeout(() => { seekDrag.value = null }, 1200)
  void seekBgm(p)
}
function onVolInput(e: Event): void {
  const v = Number((e.target as HTMLInputElement).value) || 0
  volDrag.value = v
  window.clearTimeout(volSendTimer)
  volSendTimer = window.setTimeout(() => { void setBgmVolume(v) }, 80)
  window.clearTimeout(volClearTimer)
  volClearTimer = window.setTimeout(() => { volDrag.value = null }, 700)
}
function onVol(e: Event): void {
  const v = Number((e.target as HTMLInputElement).value) || 0
  window.clearTimeout(volSendTimer)
  volDrag.value = v
  void setBgmVolume(v)
  window.clearTimeout(volClearTimer)
  volClearTimer = window.setTimeout(() => { volDrag.value = null }, 800)
}
/** 音乐坞的 🔊 改成真按钮：点一下静音（记住原音量），再点恢复。 */
function onBgmMute(): void {
  const cur = volDrag.value ?? volPct.value
  window.clearTimeout(volSendTimer)
  window.clearTimeout(volClearTimer)
  if (cur > 0) {
    volBeforeMute.value = cur
    volDrag.value = 0
    void setBgmVolume(0)
  } else {
    const back = volBeforeMute.value || 80
    volDrag.value = back
    void setBgmVolume(back)
  }
  volClearTimer = window.setTimeout(() => { volDrag.value = null }, 800)
}
/**
 * 曲目右键菜单（6.3 openMusicMenu）：▶ 播放 / ✕ 从音乐列表删除。
 */
function onMusicCtx(e: MouseEvent, i: number): void {
  const m = music.value[i]
  if (!m) return
  openCtx(e, [
    { label: `▶ 播放 ${m.title || '这首音乐'}`, run: () => playBgm(m) },
    { label: '✕ 从音乐列表删除', danger: true, run: () => removeMusicAt(i) },
  ])
}

/**
 * 「＋ 添加」（W9c 对齐 6.3 openMusicAddMenu）：
 * ① 添加本地音乐… → 6.3 #hLocalDlg（常用本地记录）；② 添加在线音乐… → 6.3 #hMusicDlg（在线链接 + 常用链接记录）；
 * 分隔线下保留本机音乐库（media.localList → music）前 12 首，点一首直接播背景音乐。
 */
async function addMusic(e: MouseEvent): Promise<void> {
  if (store.mock) return
  const items: CtxItem[] = [
    { label: '♫ 添加本地音乐…', run: () => openLocalMediaDialog('music') },
    { label: '🌐 添加在线音乐…', run: () => openOnlineLinkDialog('music') },
  ]
  try {
    const r = await cmd<{ music?: { id?: string; name?: string; path?: string }[] }>(CMD.mediaLocalList)
    const list = (r?.music ?? []).filter(m => m && m.path).slice(0, 12)
    items.push({ sep: true, label: '' })
    if (list.length) {
      for (const m of list) items.push({ label: `▶ ${m.name || '音乐'}`, run: () => playBgm({ title: m.name || '', src: m.path }) })
    } else {
      items.push({ label: '（本机音乐库 data/local-media.json 为空）', disabled: true, run: () => {} })
    }
  } catch (err) {
    showToast('本机音乐库读取失败：' + String((err as Error)?.message ?? err), 'error')
  }
  openCtx(e, items)
}
</script>

<template>
  <div class="float" :class="{ docked: fs.docked, dragging: dragCls, magnet: magnetCls, 'snap-anim': snapCls, collapsed: dockCollapsed }" id="float" :style="floatStyle">
    <div class="fbar" id="fbar" @mousedown="startDrag">
      <span class="grip" title="左右拖动调整右栏宽度" @mousedown.stop.prevent="startGripResize">⠿</span>
      <button id="fProj" class="fproj" :class="{ 'proj-on': displayIsOpen() }" title="打开/关闭投影（F1）" @click="toggleProjection">{{ displayIsOpen() ? '关闭投影' : '打开投影 F1' }}</button>
      <button id="splitBtn" :class="{ on: store.splitMode }" title="1:4 切屏：左边 1/5 只读投影导航，右边 4/5 完整编辑" @click="toggleSplit">{{ store.splitMode ? (displayIsOpen() ? '切回直播' : '退出切屏') : '切屏' }}</button>
      <span class="sp"></span>
      <button id="fEdit" title="打开编辑工作台：左边页面缩略图，上面编辑按钮和样式滑杆" @click="enterEditDesk">编辑</button>
      <button id="fPrev" title="上一个背景" @click="cycleBg(-1)">◀</button>
      <button id="fBg" @click="openBg(-1)">背景</button>
      <button id="fNext" title="下一个背景" @click="cycleBg(1)">▶</button>
      <button id="fCollapse" class="fside" title="收起侧边栏 (Ctrl+B)" aria-label="收起侧边栏" @click.stop="toggleDockCollapsed"><svg class="side-ico" viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M9 4v16"/><path d="m16 10-2 2 2 2"/></svg></button>
    </div>
    <QuickEditBar v-if="ed.on && ed.quick" />
    <div class="fbody">
      <StagePreview />
    </div>
    <!-- 6.3 #mediaBar：挂在 .float 内、fbody 之后（console.html 283），由 .float .media-bar 浅色/静态规则贴在预览画面下方 -->
    <MediaBar />
    <!-- W7b：PPT 演示坞（6.3 #pptDock 同构，位于 #float 内、music-dock 之前） -->
    <div class="ppt-dock" id="pptDock" :class="{ on: ppt.dockOn }">
      <div class="pd-head">
        <b>PPT 演示</b><span id="pdProv">{{ ppt.provider }}</span><span id="pdStatus" style="margin-left: auto">{{ pptStatusText() }}</span>
        <button id="pdClose" title="收起 PPT 面板" @click="pptCloseDock">收起</button>
      </div>
      <div class="pd-row">
        <button id="pdPick" class="pd-main" :disabled="ppt.busy" @click="pickPptFile">导入 PPT</button>
        <b id="pdName" :title="ppt.path">{{ ppt.name || '未选择文件' }}</b>
        <span id="pdPage" class="pd-page">{{ pptPageText() }}</span>
      </div>
      <div class="pd-row">
        <label for="pdScreen">放映屏幕</label>
        <select id="pdScreen" v-model="ppt.screen" title="选择 PPT 在哪块屏幕放映" @change="onPptScreen">
          <option v-for="d in ppt.displays" :key="d.index" :value="String(d.index)">{{ (d.label || ('屏幕 ' + (d.index + 1))) + (d.primary ? '（主屏）' : '（投影/副屏）') }}</option>
        </select>
        <button id="pdPrev" title="上一页（动画会回退）" :disabled="ppt.busy || !ppt.playing" @click="pptCommand('prev')">上一页</button>
        <button id="pdPlay" class="pd-main" :disabled="ppt.busy || !ppt.path" @click="startPpt">{{ pptPlayText() }}</button>
        <button id="pdNext" title="下一页 / 下一步动画" :disabled="ppt.busy || !ppt.playing" @click="pptCommand('next')">下一页</button>
        <button id="pdEnd" title="结束放映，回到控制台" :disabled="ppt.busy || !ppt.playing" @click="pptCommand('end')">结束</button>
      </div>
      <div v-if="ppt.playing" class="pd-hint" id="pdIndependentHint">PPT 播放中：投影窗已让位，可照常编辑页面 / 切换场次，互不影响</div>
    </div>
    <div class="music-dock on" id="musicDock">
      <div class="md-head">
        <b>音乐</b><span id="mdCount">{{ music.length }} 首</span>
        <button id="mdSmartPause" class="md-smart" :class="{ on: smartMode === 'pause' }" title="麦克风听到讲话时直接停止播放歌曲，需要恢复时点播放" @click="toggleSmart('pause')">智能暂停</button>
        <button id="mdSmartDuck" class="md-smart" :class="{ on: smartMode === 'duck' }" title="麦克风听到讲话时歌曲音量自动降到 10%，停话后渐强恢复" @click="toggleSmart('duck')">智能音量避让</button>
        <span id="mdMicState" class="md-micstate" :class="smartUi.cls" :title="smartUi.tip">{{ smartUi.text }}</span>
        <button id="mdAdd" class="md-add" title="添加本地或在线音乐" @click="addMusic">＋ 添加</button>
      </div>
      <div class="md-list" id="mdList">
        <template v-if="music.length">
          <div v-for="(m, i) in music" :key="i" class="md-item" :class="{ on: isPlaying(m) }" :data-mi="i" @click="playBgm(m)" @contextmenu.prevent.stop="onMusicCtx($event, i)">
            <span class="mi">{{ isPlaying(m) ? '♪' : '·' }}</span>
            <span class="mt"><span class="md-copy">{{ m.title || ('音乐 ' + (i + 1)) }}</span></span>
            <span class="md-x" :data-mi="i" title="从音乐列表删除" @click.stop="removeMusicAt(i)">×</span>
          </div>
        </template>
        <div v-else class="md-empty">还没有音乐，点右上「＋ 添加」或「选本地」</div>
      </div>
      <div class="bgm-bar" id="bgmBar" style="display:flex">
        <div class="bgm-ctrl">
          <span class="bgm-ico">♪</span>
          <input id="bgmSeek" type="range" min="0" max="1000" :value="seekShown" step="1" title="拖动跳转" @input="onSeekInput" @change="onSeek">
          <span class="mbt" id="bgmTime">{{ timeText }}</span>
          <button id="bgmToggle" @click="toggleBgmPlay">{{ bgmPlaying ? '暂停' : '播放' }}</button>
          <button id="bgmChange" @click="pickAndPlayBgm">选本地</button>
          <button id="bgmStop" @click="stopBgm">停止</button>
          <button id="bgmMute" class="bgm-mute" :title="volShown <= 0 ? '取消静音' : '静音'" @click="onBgmMute">{{ volShown <= 0 ? '🔇' : '🔊' }}</button>
          <input id="bgmVol" type="range" min="0" max="100" :value="volShown" step="1" title="音乐音量" @input="onVolInput" @change="onVol">
        </div>
      </div>
    </div>
    <div class="prompter-dock" id="prompterDock">
      <div class="ph">
        <b>提词器小窗</b><span id="prompterMiniState">跟随前台 · 实时</span>
        <div class="pth">
          <button type="button" data-aud="youth" :class="{ on: prom.aud === 'youth' }" @click="promSetAud('youth')">青年</button>
          <button type="button" data-aud="elder" :class="{ on: prom.aud === 'elder' }" @click="promSetAud('elder')">中老年</button>
        </div>
        <button type="button" id="prompterSecondScreen" :class="{ on: secondOn }" :title="secondTip" @click="toggleSecond">{{ secondOn ? '关闭第二屏' : '第二屏' }}</button>
        <button type="button" id="prompterDetach" :class="{ on: prom.floatOn }" title="独立提词浮窗" @click="promToggleFloat">独立</button>
      </div>
      <div class="prompter-mini">
        <!-- W8b-2：6.3 同构 —— iframe 载 LAN 提词页（`/prompter?audience=…&mini=1`），本机回环免 token -->
        <iframe id="prompterMini" title="提词器预览" :src="dockSrc" loading="eager"></iframe>
      </div>
    </div>
    <div class="fresize" id="fresize" @mousedown="startSize($event, 'br')"></div>
    <div class="fedge l" data-dir="l" title="拖左边框改宽度" @mousedown="startSize($event, 'l')"></div>
    <div class="fedge r" data-dir="r" title="拖右边框改宽度" @mousedown="startSize($event, 'r')"></div>
    <div class="fedge t" data-dir="t" title="拖上边框改高度" @mousedown="startSize($event, 't')"></div>
    <div class="fedge b" data-dir="b" title="拖下边框改高度" @mousedown="startSize($event, 'b')"></div>
  </div>
  <button v-if="dockCollapsed && fs.docked" id="dockReopen" type="button" class="dock-reopen" title="展开侧边栏 (Ctrl+B)" aria-label="展开侧边栏" @click.stop="toggleDockCollapsed"><svg class="side-ico" viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M9 4v16"/><path d="m14 10 2 2-2 2"/></svg></button>
</template>