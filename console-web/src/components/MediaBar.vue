<script setup lang="ts">
// W9b-2（A1）：视频播放控制条（6.3 `#mediaBar`，固定底部中央）：▶/⏸ · 名称 · 进度 · 时间 · 循环 · 智能音量避让 · 🔊 音量 · ■ 停止。
// 数据：store.ui.video（display-svc `display.videoState` → core `VideoState` 事件 → 桥推 `video`）；
// 节目项上的 loop / volume / smartDuck 落盘照 6.3（p.loop / p.volume / p.smartDuck）→ `item.setMediaOpts`。
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { isBareBackgroundVideoPage, isBgSoundOn, planPageBg, setBgSoundInMap } from '../lib/bgSound'
import { mediaLoopOn } from '../lib/mediaLoop'
import { displayIsOpen, mediaCmd, showToast, store, videoDuckFactor } from '../stores/console'

const seeking = ref(false)
const seekPos = ref(0)
const volVal = ref(80)
// 本地即时反馈：按钮/音量先响应用户操作；core 快照回来后再对齐，避免后台没推快照时整条播放条像“点不动”。
const loopLocal = ref<boolean | null>(null)
const volLocal = ref<number | null>(null)
const duckLocal = ref<boolean | null>(null)
let seekTimer: number | undefined
// A1：6.3 openDuckPanel ——「讲话时音量降到（0–70%）」滑块 + 预设 10/30/50/70
const duckPanelOpen = ref(false)
const duckPct = ref(10)
const duckPos = ref({ left: 8, top: 0 })
const mbDuckEl = ref<HTMLButtonElement | null>(null)

const item = computed(() => store.plan.items[store.ui.itemIndex] as Record<string, unknown> | undefined)
const kind = computed(() => String(store.ui.itemType || ''))
const itemMedia = computed(() => kind.value === 'video' || kind.value === 'audio')
// 2026-12-29：日常内容页（歌曲/经文/文本等）的背景视频不显示底部播放条（用户截图「示例教会」）；
// 只有单独视频/音频节目，以及整项没有任何文字的纯背景视频页（现场「1111」）才显示这条控制栏。
const tick = ref(0)
let pollTimer: number | undefined
if (typeof window !== 'undefined') pollTimer = window.setInterval(() => { tick.value++ }, 150)
const bgVideoEl = computed<HTMLVideoElement | null>(() => {
  void tick.value
  if (typeof document === 'undefined' || itemMedia.value) return null
  const el = document.getElementById('bgEl')
  return el && el.tagName === 'VIDEO' ? (el as HTMLVideoElement) : null
})
const bgBarNeeded = computed(() => !!bgVideoEl.value && isBareBackgroundVideoPage(item.value))
const show = computed(() => itemMedia.value || bgBarNeeded.value)
const isBg = computed(() => !itemMedia.value && bgBarNeeded.value)
const rawBgPath = computed(() => (isBg.value ? planPageBg(item.value, store.ui.pageIndex) : ''))
const bgSoundOn = computed(() => (isBg.value ? isBgSoundOn(store.settings, rawBgPath.value) : false))
const v = computed(() => (itemMedia.value ? (store.ui.video ?? null) : null))
const live = computed(() => itemMedia.value && !!v.value && v.value.has_video !== false && String(v.value.src ?? '') === String(item.value?.src ?? ''))
// 6.3 同款：控制台预览区的视频元素就是进度条/播放/音量/停止的操作对象；
// 投影开着时同时把同一条命令发给投影窗（display-svc），两边保持一致；投影关着也能独立播/拖动。
const previewEl = computed<HTMLVideoElement | null>(() => {
  tick.value
  if (typeof document === 'undefined') return null
  if (kind.value === 'audio') return null
  if (kind.value !== 'video' && !bgVideoEl.value) return null
  const el = document.getElementById('bgEl')
  return el && el.tagName === 'VIDEO' ? (el as HTMLVideoElement) : null
})
// previewEl 返回的是同一个 <video> 元素引用，computed 缓存后不会自己失效；
// dur / cur / paused / muted 必须各自读 tick 才会每 150ms 重算——否则元数据加载完后
// 时间/进度永远停在 0:00 / 0:00，拖进度条因 dur=0 直接复位（看起来"拖动无反应"）。
const dur = computed(() => {
  void tick.value
  const el = previewEl.value
  if (el) return Number.isFinite(el.duration) && el.duration > 0 ? Math.round(el.duration * 1000) : 0
  return live.value ? Number(v.value?.duration_ms ?? 0) : 0
})
const cur = computed(() => {
  void tick.value
  const el = previewEl.value
  if (el) return Math.max(0, Math.round((el.currentTime || 0) * 1000))
  return live.value ? Number(v.value?.position_ms ?? 0) : 0
})
const paused = computed(() => {
  void tick.value
  const el = previewEl.value
  if (el) return el.paused
  return live.value ? !!v.value?.paused : true
})
/** 是否显示静音状态：节目视频看预览元素 muted；背景视频看 settings.bgSound（投影开着时预览恒静音但声音交给投影窗，仍按已开启显示 🔊）。 */
const muted = computed(() => {
  void tick.value
  if (isBg.value) return !bgSoundOn.value
  const el = previewEl.value
  return el ? el.muted : false
})
/** 有可操作的播放对象：预览 <video> 存在（投影关着也能独立播/拖）或投影端正在播（live）。 */
const canCtl = computed(() => {
  void tick.value
  return !!previewEl.value || live.value
})
/** 视频预览默认自动起播；预览 <video> 出来后就地控制它，否则发 toggle 给投影端。 */
const canPlay = computed(() => {
  void tick.value
  return !!previewEl.value || live.value || kind.value === 'video'
})
const loopOn = computed(() => mediaLoopOn(isBg.value, loopLocal.value, item.value?.loop))
const duckOn = computed(() => duckLocal.value ?? !!item.value?.smartDuck)
/** 2026-12-25：控制台预览视频的避让要本地麦克风监听（hc-console-ui `micwatch_set`）：
 *  只在「视频项开了智能音量避让 + 投影没在播（预览自己出声）」时需要；
 *  投影开着时预览静音，避让照 6.3 由投影窗（display 的 MicDetector）负责，这里不抢麦克风。 */
const localMic = computed(() => duckOn.value && kind.value === 'video' && !live.value)
const itemVol = computed(() => {
  const raw = item.value?.volume
  const n = Number(raw)
  return raw != null && Number.isFinite(n) ? n : 80
})
/** 背景视频音量读预览元素实际值（默认 1.0=100%；开启声音/切换页面后跟元素对齐）。 */
const bgVol = computed(() => {
  void tick.value
  const el = isBg.value ? previewEl.value : null
  return el ? Math.round(Math.max(0, Math.min(1, el.volume || 0)) * 100) : 100
})
const volShown = computed(() => volLocal.value ?? (isBg.value ? bgVol.value : itemVol.value))
// 用稳定字符串 key：只有真的换项/换页/换视频源才清本地即时值；
// core 快照替换 store.plan 对象时不能把音量条打回 100。
const mediaResetKey = computed(() =>
  [store.ui.itemIndex, store.ui.itemType, store.ui.pageIndex, rawBgPath.value, String(item.value?.src ?? '')].join('|'),
)
watch(mediaResetKey, () => {
  loopLocal.value = null
  volLocal.value = null
  duckLocal.value = null
})
/** A1：持久化的避让音量（settings.duckLevel）。投影关着/未开播时 state.video 里没有 duck_vol，
 *  以前只认 duck_vol 兜底 10% —— 面板改完 30% 再打开又跳回 10%，看着像「点了没反应/没记住」。 */
const savedDuck = ref<number | null>(null)
onMounted(() => {
  if (store.mock) return
  void cmd<Record<string, unknown>>(CMD.settingsGet, {})
    .then((s) => {
      const n = Number(s?.duckLevel)
      if (Number.isFinite(n)) savedDuck.value = Math.max(0, Math.min(70, Math.round(n)))
    })
    .catch(() => {})
})
/** A1：运行时避让音量百分比（display `state.video.duck_vol`，没有就用持久化的 settings.duckLevel，再默认 10） */
const duckCur = computed(() => {
  const raw = v.value?.duck_vol
  const n = Number(raw)
  if (raw != null && Number.isFinite(n)) return Math.max(0, Math.min(70, Math.round(n)))
  return savedDuck.value ?? 10
})

function fmtClock(ms: number): string {
  const s = Math.max(0, Math.floor((Number(ms) || 0) / 1000))
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}
const nameText = computed(() => {
  const n = String(item.value?.name ?? '').trim()
  return n || (kind.value === 'audio' ? '音频' : isBg.value ? '背景视频' : '视频')
})
const seekVal = computed(() => {
  if (seeking.value) return seekPos.value
  return dur.value > 0 ? Math.round((cur.value / dur.value) * 1000) : 0
})
const timeText = computed(() => {
  const c = seeking.value ? (seekPos.value / 1000) * dur.value : cur.value
  return `${fmtClock(c)} / ${fmtClock(dur.value)}`
})
/** 6.3 syncVideoDuckUI 的状态文案：未开启 / 麦克风不可用 / 准备监听 / 待播放 / 讲话中 · 音量 10% / 监听中
 *  2026-12-25：投影没在播时，控制台预览自己出声 → 状态改由本地麦克风（store.mic，micwatch_set）驱动，
 *  不再恒「待播放」（以前预览听得到声、避让却永远不动，看着像无用功能）。 */
const duckInfo = computed((): { text: string; cls: string } => {
  if (!duckOn.value) return { text: '未开启', cls: 'mbt' }
  const ds = String(v.value?.duck_state || '')
  if (!live.value) {
    if (!localMic.value) return { text: '待播放', cls: 'mbt' }
    if (store.mic.available === false) return { text: '麦克风不可用', cls: 'mbt error' }
    if (paused.value) return { text: '准备监听', cls: 'mbt' }
    if (store.mic.speaking) return { text: `讲话中 · 音量 ${duckCur.value}%`, cls: 'mbt speaking' }
    return { text: '监听中', cls: 'mbt on' }
  }
  if (ds === 'nomac') return { text: '麦克风不可用', cls: 'mbt error' }
  if (paused.value) return { text: '准备监听', cls: 'mbt' }
  if (ds === 'speaking') return { text: `讲话中 · 音量 ${duckCur.value}%`, cls: 'mbt speaking' }
  return { text: '监听中', cls: 'mbt on' }
})
/** 把当前音量（0–100 基准）× 避让系数写到预览 <video> 上（投影开着时预览静音，不用管）。 */
function applyPreviewVolume(basePct: number): void {
  const el = previewEl.value
  if (!el) return
  el.volume = Math.max(0, Math.min(1, (basePct / 100) * videoDuckFactor()))
}
watch(
  () => [localMic.value, store.mock] as const,
  ([on, mock]) => {
    if (mock) return
    void invoke('micwatch_set', { on }).catch(() => {})
    if (!on) store.mic.speaking = false
  },
  { immediate: true },
)
// 避让状态一变（开始/停止讲话、可用性、开关、设定值）立刻重设预览音量：讲话中降到 duckLevel%，停话恢复
watch(
  () => [store.mic.speaking, store.mic.available, duckOn.value, duckCur.value, live.value] as const,
  () => {
    if (live.value) return
    applyPreviewVolume(volShown.value)
  },
)

async function videoCmd(action: string, value?: number): Promise<void> {
  try {
    await cmd(CMD.videoCmd, value === undefined ? { action } : { action, value })
  } catch (e) {
    showToast('媒体控制失败：' + String((e as Error)?.message ?? e), 'error')
  }
}
async function persistOpts(patch: { loop?: boolean; volume?: number; smartDuck?: boolean }): Promise<void> {
  try {
    await cmd(CMD.itemSetMediaOpts, { index: store.ui.itemIndex, ...patch })
  } catch (e) {
    showToast('保存播放设置失败：' + String((e as Error)?.message ?? e), 'error')
  }
}

function onPlay(): void {
  const el = previewEl.value
  if (el) {
    if (el.paused) {
      delete el.dataset.userPaused
      void el.play().catch(() => {})
      void videoCmd('play')
    } else {
      el.dataset.userPaused = '1'
      el.pause()
      void videoCmd('pause')
    }
    return
  }
  void videoCmd('toggle')
}
function onSeekInput(e: Event): void {
  seeking.value = true
  seekPos.value = Number((e.target as HTMLInputElement).value) || 0
  // 拖完停手 500ms 自动生效（6.3 靠 range 的 change；Vue 里 input 抖一下也兜底一次）
  window.clearTimeout(seekTimer)
  seekTimer = window.setTimeout(() => {
    if (seeking.value) commitSeek()
  }, 500)
}
function commitSeek(): void {
  if (!seeking.value) return
  window.clearTimeout(seekTimer)
  const v0 = seekPos.value
  const d = dur.value
  seeking.value = false
  if (d > 0) {
    const ms = Math.round((v0 / 1000) * d)
    const el = previewEl.value
    if (el) { try { el.currentTime = ms / 1000 } catch { /* ignore */ } }
    void videoCmd('seek', ms)
  }
}
function onSeekChange(e: Event): void {
  seekPos.value = Number((e.target as HTMLInputElement).value) || 0
  commitSeek()
}
function onVolInput(e: Event): void {
  volVal.value = Number((e.target as HTMLInputElement).value) || 0
  volLocal.value = volVal.value
  applyPreviewVolume(volVal.value)
  void videoCmd('volume', volVal.value)
}
function onVolChange(e: Event): void {
  volVal.value = Number((e.target as HTMLInputElement).value) || 0
  volLocal.value = volVal.value
  applyPreviewVolume(volVal.value)
  if (isBg.value) {
    // 背景视频音量不写进 text 项的 volume 字段（避免把空白页改脏）；同步给投影端当前播放器。
    void videoCmd('volume', volVal.value)
    return
  }
  void persistOpts({ volume: volVal.value })
}
/** 🔊 点一下静音 / 再点恢复：
 *  - 节目视频：直接切预览 <video> muted（投影开着时按钮禁用，声音由投影窗播放）；
 *  - 背景视频：切 settings.bgSound（与页面卡右键同一开关、长期记住）；投影开着时预览保持静音，由投影窗立即出声。 */
async function onMute(): Promise<void> {
  const el = previewEl.value
  if (!el) return
  if (isBg.value) {
    const p = rawBgPath.value
    if (!p) {
      showToast('当前页没有可开启声音的背景视频', 'info')
      return
    }
    const want = !bgSoundOn.value
    let cur: unknown = store.settings && typeof store.settings === 'object' ? (store.settings as Record<string, unknown>).bgSound : null
    if (!cur || typeof cur !== 'object') {
      try {
        const s = await cmd<Record<string, unknown>>(CMD.settingsGet, {})
        cur = s?.bgSound
      } catch { /* ignore */ }
    }
    const next = setBgSoundInMap(cur, p, want)
    try {
      await cmd(CMD.settingsSet, { patch: { bgSound: next } })
      volLocal.value = null
      // 立即反馈（不等快照）：投影关着时直接开/关预览声音；投影开着时保持静音，声音由投影窗输出。
      if (!displayIsOpen()) {
        el.muted = !want
        if (want) {
          el.volume = 1
          void el.play().catch(() => {})
        }
      }
      showToast(want ? (displayIsOpen() ? '背景视频声音已开启（由投影窗出声）' : '背景视频声音已开启') : '背景视频已静音', 'info')
    } catch (e) {
      showToast('保存声音设置失败：' + String((e as Error)?.message ?? e), 'error')
    }
    return
  }
  const nv = !el.muted
  el.muted = nv
  if (nv) el.dataset.userMuted = '1'
  else delete el.dataset.userMuted
}
function onLoop(): void {
  const nv = !loopOn.value
  loopLocal.value = nv
  const el = previewEl.value
  if (el) {
    el.loop = nv
    if (isBg.value) {
      if (nv) delete el.dataset.bgLoopOff
      else el.dataset.bgLoopOff = '1'
    }
  }
  // 背景视频（空白视频页如「1111」）也支持循环按钮：预览与投影端同步切换，切页/换项后恢复默认循环；
  // 只有单独视频/音频节目才把 loop 写回项数据（背景页是 text 项，不写 loop 字段避免把空白页改脏）。
  void videoCmd('loop', nv ? 1 : 0)
  if (!isBg.value) void persistOpts({ loop: nv })
}
function onDuck(): void {
  if (isBg.value) return
  const nv = !duckOn.value
  duckLocal.value = nv
  void videoCmd('smart', nv ? 1 : 0)
  void persistOpts({ smartDuck: nv })
  openDuckPanel()
}
// ---------- A1：6.3 openDuckPanel（讲话时音量降到 0–70%，写 settings.duckLevel + video.cmd duckvol） ----------
let duckTimer: number | undefined
function applyDuckPct(pct: number, persist = true): void {
  const p = Math.max(0, Math.min(70, Math.round(Number(pct) || 0)))
  duckPct.value = p
  savedDuck.value = p
  void videoCmd('duckvol', p)
  // 2026-12-25：内置背景音乐的避让音量也按同一设置走（以前只发 video.cmd，media-svc 永远停在默认 70%）
  void mediaCmd('duck', { level: p })
  if (persist) void cmd(CMD.settingsSet, { patch: { duckLevel: p } }).catch(() => {})
}
function onDuckRange(e: Event): void {
  // 拖动中只更新显示 + 防抖发命令；不要每个 input 都写一遍 settings.json（拖一次会写几十遍）
  const p = Math.max(0, Math.min(70, Math.round(Number((e.target as HTMLInputElement).value) || 0)))
  duckPct.value = p
  window.clearTimeout(duckTimer)
  duckTimer = window.setTimeout(() => applyDuckPct(p, false), 120)
}
function onDuckRangeChange(e: Event): void {
  window.clearTimeout(duckTimer)
  applyDuckPct(Number((e.target as HTMLInputElement).value) || 0)
}
function onDuckPreset(p: number): void {
  applyDuckPct(p)
}
function onDocClick(ev: MouseEvent): void {
  const t = ev.target as HTMLElement | null
  if (t && t.closest && (t.closest('#duckPanel') || t.closest('#mbDuck'))) return
  closeDuckPanel()
}
function closeDuckPanel(): void {
  duckPanelOpen.value = false
  document.removeEventListener('click', onDocClick, true)
}
function openDuckPanel(): void {
  duckPct.value = duckCur.value
  const b = mbDuckEl.value?.getBoundingClientRect()
  if (b) duckPos.value = { left: Math.max(8, Math.min(b.left, window.innerWidth - 240)), top: b.bottom + 6 }
  duckPanelOpen.value = true
  window.setTimeout(() => document.addEventListener('click', onDocClick, true), 0)
}
function onStop(): void {
  const el = previewEl.value
  if (el) {
    el.dataset.userPaused = '1'
    el.pause()
    try { el.currentTime = 0 } catch { /* ignore */ }
  }
  void videoCmd('stop')
}
onBeforeUnmount(() => {
  window.clearTimeout(seekTimer)
  window.clearTimeout(duckTimer)
  if (pollTimer !== undefined) window.clearInterval(pollTimer)
  document.removeEventListener('click', onDocClick, true)
  if (!store.mock && localMic.value) void invoke('micwatch_set', { on: false }).catch(() => {})
})
</script>

<template>
  <div class="media-bar" :class="{ on: show }" id="mediaBar">
    <button id="mbPlay" title="播放 / 暂停" :disabled="!canPlay" @click="onPlay">{{ paused ? '▶' : '⏸' }}</button>
    <b id="mbName" :title="isBg ? rawBgPath : undefined">{{ nameText }}</b>
    <input id="mbSeek" type="range" min="0" max="1000" :value="seekVal" step="1" title="拖动跳转" :disabled="!canCtl" @input="onSeekInput" @change="onSeekChange">
    <span class="mbt" id="mbTime">{{ timeText }}</span>
    <button id="mbLoop" :class="{ on: loopOn }" title="循环播放" @click="onLoop">循环</button>
    <button
      id="mbMute"
      class="mb-ico"
      :disabled="!previewEl || (!isBg && displayIsOpen())"
      :title="isBg ? (bgSoundOn ? '关闭背景视频声音' : (displayIsOpen() ? '开启背景视频声音（投影开着时由投影窗出声）' : '开启背景视频声音')) : (displayIsOpen() ? '投影开着时声音由投影窗播放；关掉投影可在此静音预览' : (muted ? '取消静音' : '静音'))"
      @click="onMute"
    >{{ muted ? '🔇' : '🔊' }}</button>
    <input id="mbVol" type="range" min="0" max="100" :value="volShown" step="1" title="音量" :disabled="!canCtl" @input="onVolInput" @change="onVolChange">
    <button id="mbStop" title="停止并回到开头" :disabled="!canCtl" @click="onStop">■</button>
    <!-- 2026-12-28：智能音量避让与播放控件同一行（紧凑布局，样式见 v11.css 的 .float .media-bar 覆盖） -->
    <div class="mb-duckrow" :style="{ display: kind === 'video' ? '' : 'none' }">
      <button id="mbDuck" ref="mbDuckEl" :class="{ on: duckOn }" title="用麦克风检测讲话：当前视频音量自动降到 10%，停话后自动渐强恢复；右键调避让音量" @click="onDuck" @contextmenu.prevent.stop="openDuckPanel">智能音量避让</button>
      <span :class="duckInfo.cls" id="mbDuckState" :title="duckInfo.text">{{ duckInfo.text }}</span>
    </div>
  </div>
  <!-- A1：6.3 #duckPanel（讲话时音量降到 0–70%；点 mbDuck 或右键弹出） -->
  <div v-if="duckPanelOpen" id="duckPanel" class="duckpanel open" :style="{ left: duckPos.left + 'px', top: duckPos.top + 'px' }" @click.stop>
    <div class="dk-t">讲话时音量降到（0–70%）</div>
    <div class="dk-row">
      <input id="duckRange" type="range" min="0" max="70" step="1" :value="duckPct" @input="onDuckRange" @change="onDuckRangeChange">
      <b class="dk-v" id="duckVal">{{ duckPct }}%</b>
    </div>
    <div class="dk-presets">
      <button v-for="p in [10, 30, 50, 70]" :key="p" type="button" :data-p="p" :class="{ on: p === duckPct }" @click="onDuckPreset(p)">{{ p }}%</button>
    </div>
  </div>
</template>