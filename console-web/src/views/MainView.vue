<script setup lang="ts">
// 主界面（6.3 console.html `.app` 结构原样：header → splitNav → body(aside#side + splitter + section.mid)）+ 右栏 + 面板挂载
// W4：中栏 页面/歌词 切换、上一页/下一页、▶ 每 5 秒自动翻页、＋添加（page.add）、快捷键 Ctrl+S / Ctrl+Z / Ctrl+Shift+Z(Ctrl+Y)、PageUp/PageDown。
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { isAltJumpFocusTarget } from '../lib/altJump'
import { closePanel, displayIsFrozen, displayIsOpen, gotoNav, navPageNext, navPagePrev, openCtx, openHp, openSplice, pageAdd, planCopy, planCopyName, planPaste, planRename, redo, saveNow, askText, showToast, store, toggleDisplayFreeze, toggleProjection, toggleSplit, undo, validSeq } from '../stores/console'
import TopBar from '../components/TopBar.vue'
import SplitNav from '../components/SplitNav.vue'
import ProgList from '../components/ProgList.vue'
import PageWall from '../components/PageWall.vue'
import LyricList from '../components/LyricList.vue'
import SeqBar from '../components/SeqBar.vue'
import OmniBar from '../components/OmniBar.vue'
import RightDock from '../components/RightDock.vue'
import SongBookDrawer from '../components/SongBookDrawer.vue'
import BgDrawer from '../components/BgDrawer.vue'
import SetPanel from '../components/modals/SetPanel.vue'
import ThemePanel from '../components/modals/ThemePanel.vue'
import TplPanel from '../components/modals/TplPanel.vue'
import FavPanel from '../components/modals/FavPanel.vue'
import FontPanel from '../components/modals/FontPanel.vue'
import BibleModal from '../components/modals/BibleModal.vue'
import NoticeDlg from '../components/modals/NoticeDlg.vue'
import KbdDlg from '../components/modals/KbdDlg.vue'
import SeqDlg from '../components/modals/SeqDlg.vue'
import OcrSongDlg from '../components/modals/OcrSongDlg.vue'
import EditDesk from '../components/EditDesk.vue'
import MarqueeText from '../components/MarqueeText.vue'
import { ed } from '../stores/editDesk'
import { prefsGet, prefsSet } from '../lib/shell'
import { cmd, onPush } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { resolvePlanTitle } from '../lib/planTitle'
import { cycleIndex, navKeyAction } from '../lib/navKeys'
import { defaultMidViewFor, effectiveMidView, isLyricLikeItem, stableMidViewTarget, type MidViewMode } from '../lib/midView'
import type { PlanItem } from '../ipc/types'

// T02：标题只跟随当前已加载节目单的 plan.name（归一后显示；空回退「节目单」）。
const planTitle = computed(() => resolvePlanTitle(store.plan?.name))

// T03：中栏视图口径（歌曲/经文=歌词类；普通文本/媒体/倒计时/其它强制页面缩略图）。
// 冷启动 ?view= 先记下，等 plan+ui 首次稳定一致后再归一，不能在空 plan 时把 pages 锁死。
const initialQueryView: MidViewMode | null = (() => {
  if (typeof location === 'undefined') return null
  const v = new URLSearchParams(location.search).get('view')
  return v === 'pages' || v === 'lyrics' ? v : null
})()
let midViewUserPicked = false
// 歌词视图 Ctrl+A 全选：只选歌词文本（不选左栏节目单），Ctrl+C 复制为干净纯文本歌词
let lyricAllSelected = false
let midViewNormalized = false
let midViewLastKey: string | null = null
let midViewLastItem: PlanItem | undefined
/** 只有 plan 与 ui 属于同一稳定快照才产出当前项；分步 push 的中间态为 null，不写默认视图。 */
const stableMidTarget = computed(() => stableMidViewTarget(store.plan, store.ui))
/** 过渡态沿用上一个稳定当前项做显示/分类，避免拿错配组合算出错误默认视图造成闪回。 */
const currentMidItem = computed<PlanItem | undefined>(() => {
  const target = stableMidTarget.value
  return target ? target.item : midViewLastItem
})
const lyricLike = computed(() => isLyricLikeItem(currentMidItem.value))
/** 中栏实际显示视图：非歌词类恒为 pages，按钮选中态和显示内容都跟它绑定。 */
const midViewShown = computed<MidViewMode>(() => effectiveMidView(store.midView, currentMidItem.value))

watch(
  stableMidTarget,
  (target) => {
    if (!target) return // plan/ui 分步 push 过渡态：等两边一致后再归一，不拿错配组合回写
    midViewLastItem = target.item
    if (!midViewNormalized) {
      midViewNormalized = true
      midViewLastKey = target.key
      if (midViewUserPicked) {
        // 数据未就绪前用户已手选：尊重手选（非歌词仍由 effectiveMidView 强制页面）
        store.midView = effectiveMidView(store.midView, target.item)
      } else if (initialQueryView) {
        // 显式 ?view= 优先于节目默认（非歌词项仍强制 pages）
        store.midView = effectiveMidView(initialQueryView, target.item)
      } else {
        store.midView = defaultMidViewFor(target.item)
      }
      return
    }
    if (target.key === midViewLastKey) return // 同节目翻页/改名/改字/快照刷新：保留用户手选视图
    midViewLastKey = target.key
    // 切场次（currentSession 变化）或切节目（itemIndex/类型变化）：按 6.3 selectProgram 重置默认视图
    store.midView = defaultMidViewFor(target.item)
  },
  { immediate: true },
)
// 当前项因模板/类型编辑变成非歌词类时，立即强制页面视图（歌词类不自动覆盖用户手选的页面视图）
watch(lyricLike, (v) => {
  if (!v && currentMidItem.value) store.midView = 'pages'
})

const NON_LYRIC_VIEW_HINT = '当前节目不是歌曲/经文，保持页面视图'
let nonLyricHintTimer: number | undefined
let nonLyricHintLastAt = 0
/** 非歌词点「歌词」的单条轻提示：3 秒节流 + 2 秒自动收起，不叠提示、不长时间遮挡缩略图/按钮。 */
function notifyNonLyricView(): void {
  const now = Date.now()
  if (now - nonLyricHintLastAt < 3000) return
  nonLyricHintLastAt = now
  showToast(NON_LYRIC_VIEW_HINT, 'info')
  if (nonLyricHintTimer) window.clearTimeout(nonLyricHintTimer)
  nonLyricHintTimer = window.setTimeout(() => {
    if (store.toast?.text === NON_LYRIC_VIEW_HINT) store.toast = null
    nonLyricHintTimer = undefined
  }, 2000)
}
function selectMidView(v: MidViewMode): void {
  if (v === 'lyrics' && !lyricLike.value) {
    if (currentMidItem.value) {
      store.midView = 'pages'
      notifyNonLyricView()
    }
    return
  }
  midViewUserPicked = true
  store.midView = v
}

// 6.3 默认停靠（body.docked + --dockW=右栏宽）由 RightDock 的 loadFloat/applyDock 统一管（W9b-2：浮动窗可拖可钉可浮）。

// W8a：左栏宽（6.3 #splitter 拖拽 + localStorage sideW → 这里改存 data/ui-prefs.json）。
function applySideW(w: number): void {
  const side = document.getElementById('side')
  if (side) side.style.width = Math.max(160, Math.min(420, Math.round(w))) + 'px'
}
let sideDrag = false
function onSplitDown(e: MouseEvent): void {
  sideDrag = true
  e.preventDefault()
  document.body.style.cursor = 'col-resize'
}
function onSplitMove(e: MouseEvent): void {
  if (!sideDrag) return
  applySideW(e.clientX)
}
function onSplitUp(): void {
  if (!sideDrag) return
  sideDrag = false
  document.body.style.cursor = ''
  const side = document.getElementById('side')
  if (side) void prefsSet({ sideW: Math.round(side.getBoundingClientRect().width) })
}

/** 自动翻页：左键开始/暂停，右键选择每页停留秒数；编排播放到最后一页自动停止。 */
const playing = ref(false)
const pageSecs = ref(5)
const presetSecs = [1, 2, 5, 10, 15, 30]
const playMenu = ref(false)
const menuPos = ref({ x: 0, y: 0 })
let playTimer: number | undefined
function stopPlay(): void {
  playing.value = false
  window.clearInterval(playTimer)
}
function startPlay(): void {
  window.clearInterval(playTimer)
  playTimer = window.setInterval(() => {
    const before = store.ui.pageIndex
    void navPageNext().then(() => {
      const p = store.plan.items[store.ui.itemIndex]
      const seq = validSeq(p, store.ui.pageCount || 0)
      if (seq.length && store.ui.pageIndex === before) stopPlay()
    })
  }, Math.max(1, pageSecs.value) * 1000)
}
function togglePlay(): void {
  playing.value = !playing.value
  if (playing.value) startPlay()
  else stopPlay()
}
function openPlayMenu(e: MouseEvent): void {
  e.preventDefault()
  menuPos.value = { x: e.clientX, y: e.clientY }
  playMenu.value = true
}
function chooseSecs(sec: number): void {
  pageSecs.value = sec
  playMenu.value = false
  if (playing.value) startPlay()
  showToast(`定时翻页：每 ${sec} 秒一页`, 'info')
}

// T04：投影冻结 = 锁住投影当前页（后台翻页/切节目/编辑其它项不影响投影；投影页内容/视频/倒计时照常）。
const projFrozen = computed(() => displayIsFrozen())
const FREEZE_TOAST = '已冻结投影画面，后台编辑不影响前台，点解冻恢复同步'
const FREEZE_TIMER_TOAST = '已冻结投影画面，后台编辑不影响前台，已暂停定时翻页，点解冻恢复同步'
async function onToggleFreeze(): Promise<void> {
  const wasPlaying = playing.value
  const res = await toggleDisplayFreeze()
  if (res === 'need_open') { showToast('请先打开投影，再冻结画面', 'info'); return }
  if (res === 'frozen') {
    if (wasPlaying) { stopPlay(); showToast(FREEZE_TIMER_TOAST, 'info') }
    else showToast(FREEZE_TOAST, 'info')
    return
  }
  if (res === 'unfrozen') { showToast('已解除冻结，投影恢复跟随当前页', 'info'); return }
  if (res === 'failed') showToast('冻结操作失败，请稍后重试', 'info')
}
// 兜底：若冻结由外部状态推送/其它入口触发，本地定时翻页也停下，免得后台偷偷翻页。
watch(projFrozen, (f) => { if (f && playing.value) stopPlay() })

// 6.3 openSeqDialog：`if (playOn) stopPlay('已暂停，先编排顺序')` —— 自动翻页中点「编排」先暂停并提示，
// 否则弹窗编辑期间定时器还在后台翻页。放 watch 里覆盖所有入口（底部编排栏 / 快捷入口）。
watch(
  () => store.panel,
  (p) => {
    if (p === 'seq' && playing.value) {
      stopPlay()
      showToast('已暂停，先编排顺序', 'info')
    }
  },
)
function customSecs(): void {
  const sec = Number(window.prompt('每页停留多少秒？', String(pageSecs.value)))
  if (!Number.isFinite(sec) || sec < 1) return
  chooseSecs(Math.min(30, Math.max(1, Math.round(sec))))
}

/** 编辑态判断：编辑台打开 / 弹窗抽屉打开 / 焦点在输入框或可编辑区时，Alt+1~9 不跳段（防误跳）。 */
function editingNow(): boolean {
  if (ed.on) return true
  if (store.panel && store.panel !== 'none') return true
  const t = document.activeElement as HTMLElement | null
  // 歌曲行右侧编号框（.songno）与歌词行 .tx：在里面按 Alt+数字就是要跳页，不算“正在输入”。
  if (isAltJumpFocusTarget(t ? {
    tagName: t.tagName,
    className: typeof t.className === 'string' ? t.className : '',
    isContentEditable: t.isContentEditable,
    inLyricList: !!t.closest('#secList'),
  } : null)) return false
  return !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)
}
/** Alt+1~9：按段落编号 no 跳到对应段（保留 6.3 能力；编辑中直接忽略）。 */
async function jumpSectionNo(no: number): Promise<void> {
  if (store.mock || editingNow()) return
  try {
    await cmd(CMD.navGotoNo, { no })
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}
let offPush: (() => void) | undefined

// 2026-12-27 P0-3：左栏节目单标题右键菜单 + 双击改名（6.3 #planSub 标题菜单：复制整个节目单/粘贴整个节目单/重命名/复制名字）。
function onPlanCtx(e: MouseEvent): void {
  const n = store.plan?.items?.length ?? 0
  openCtx(e, [
    { label: `⧉ 复制整个节目单（${n} 项）`, disabled: n === 0, run: () => void planCopy() },
    { label: '▣ 粘贴整个节目单（替换当前）', run: () => void planPaste() },
    { sep: true, label: '' },
    { label: '✎ 重命名节目单…', run: () => void renamePlan() },
    { label: '⧉ 复制节目单名字', run: () => void planCopyName() },
  ])
}
async function renamePlan(): Promise<void> {
  const v = await askText('重命名节目单', String(store.plan?.name ?? ''), { hint: '改的是当前节目单名字（有场次时场次名一起改）' })
  if (v === null) return
  await planRename(v)
}

/** 快捷键（6.3：Ctrl+S 保存 / Ctrl+Z 撤销 / Ctrl+Shift+Z 或 Ctrl+Y 重做）；输入框里不截导航键。 */
function onKey(e: KeyboardEvent): void {
  const t = e.target as HTMLElement | null
  const typing = !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)
  const mod = e.ctrlKey || e.metaKey
  const k = e.key.toLowerCase()
  // F1（6.3：开/关投影）：不随输入框 typing 拦截，全局生效。
  if (e.key === 'F1') {
    e.preventDefault()
    void toggleProjection()
    return
  }
  if (mod && k === 's') {
    e.preventDefault()
    void saveNow()
    return
  }
  // Alt+1~9 跳段（全局热键没注册上时的窗口内回退）；编辑台/弹窗打开时不触发。
  // 放在 typing 判定之前：焦点在歌曲行右侧编号框里时也允许 Alt+数字直达该标记页。
  if (e.altKey && !mod && /^[1-9]$/.test(e.key) && !editingNow()) {
    e.preventDefault()
    void jumpSectionNo(Number(e.key))
    return
  }
  if (typing) return
  // 2026-12-27 P0-1（对齐 6.3 全局键盘）：←→ 换节目（首尾循环）；↑↓ / 空格 换段（页）。
  // 带 Ctrl/Alt/Meta 的方向键与空格不拦（输入法切词 / 字块微调不误切）；编辑台/弹窗打开时不抢导航键。
  if (!editingNow()) {
    const nav = navKeyAction(e.key, e)
    if (nav) {
      e.preventDefault()
      if (nav === 'nextItem' || nav === 'prevItem') {
        const n = store.plan?.items?.length ?? 0
        if (n > 0) void gotoNav(cycleIndex(store.ui.itemIndex, nav === 'nextItem' ? 1 : -1, n), 0)
      } else if (nav === 'nextPage') {
        if (store.ui.pageCount > 1 && store.ui.pageIndex < store.ui.pageCount - 1) void navPageNext()
      } else if (store.ui.pageIndex > 0) {
        void navPagePrev()
      }
      return
    }
  }
  // 歌词/经文歌词页 Ctrl+A：全选歌词文本，而不是左栏节目单
  if (mod && k === 'a' && e.shiftKey === false && midViewShown.value === 'lyrics' && !ed.on && (!store.panel || store.panel === 'none')) {
    const list = document.getElementById('secList')
    const txs = list ? Array.from(list.querySelectorAll<HTMLElement>('.tx')) : []
    if (txs.length) {
      e.preventDefault()
      const sel = window.getSelection()
      if (sel) {
        const range = document.createRange()
        range.setStart(txs[0], 0)
        const last = txs[txs.length - 1]
        range.setEnd(last, last.childNodes.length)
        sel.removeAllRanges()
        sel.addRange(range)
        lyricAllSelected = true
      }
      return
    }
  }
  if (mod && k === 'z') {
    e.preventDefault()
    if (e.shiftKey) void redo()
    else void undo()
    return
  }
  if (mod && k === 'y') {
    e.preventDefault()
    void redo()
    return
  }
  if (e.key === 'PageDown') {
    e.preventDefault()
    void navPageNext()
  } else if (e.key === 'PageUp') {
    e.preventDefault()
    void navPagePrev()
  } else if (e.key === 'Escape') {
    if (playMenu.value) playMenu.value = false // 先收起「定时翻页秒数」菜单，不连带关投影/退切屏
    else if (store.splitMode) toggleSplit() // 6.3：Esc 退出切屏
    else if (store.panel === 'kbd') closePanel()
    else if (displayIsOpen()) void toggleProjection() // 6.3：Esc 关投影
  }
}

/** 文档级 mousedown（捕获）：? 快捷键说明窗 / 定时翻页秒数菜单，点别处都收起（6.3：document click 不在窗内就关）。 */
function onDocDown(e: MouseEvent): void {
  const t = e.target as HTMLElement | null
  lyricAllSelected = false
  // 定时翻页右键菜单：以前只能选一个秒数才关，点外面/按 Esc 都不收，菜单会一直悬在屏幕上
  if (playMenu.value && !(t && (t.closest('.play-menu') || t.closest('#playBtn')))) playMenu.value = false
  if (store.panel !== 'kbd') return
  if (t && (t.closest('#kbdDlg') || t.closest('#kbdHelp'))) return
  closePanel()
}

/** 歌词页 Ctrl+A 后的复制：把整份歌词按行拼成纯文本（去掉行号/光标/字体大小工具栏，不复制节目单）。 */
function onCopy(e: ClipboardEvent): void {
  if (!lyricAllSelected || midViewShown.value !== 'lyrics' || ed.on || (store.panel && store.panel !== 'none')) return
  const list = document.getElementById('secList')
  if (!list) return
  const text = Array.from(list.querySelectorAll<HTMLElement>('.tx'))
    .map((el) => String(el.innerText ?? '').replace(/\u200b/g, '').replace(/[ \t]+$/gm, ''))
    .join('\n')
  if (!text) return
  e.preventDefault()
  e.clipboardData?.setData('text/plain', text)
  lyricAllSelected = false
}

onMounted(() => {
  // W8a：恢复上次左栏宽 + 绑定 #splitter 拖拽（160..420，松手写 ui-prefs.json）
  void prefsGet().then((p) => {
    const w = Number(p.sideW)
    if (Number.isFinite(w) && w >= 160) applySideW(w)
  })
  document.getElementById('splitter')?.addEventListener('mousedown', onSplitDown)
  window.addEventListener('mousemove', onSplitMove)
  window.addEventListener('mouseup', onSplitUp)
  window.addEventListener('keydown', onKey)
  document.addEventListener('mousedown', onDocDown, true)
  document.addEventListener('copy', onCopy)
  // 宿主全局热键 Alt+1~9 → core://push {kind:'hotkey'}；编辑台/输入框/弹窗里忽略
  void onPush((m) => {
    if (m.kind === 'hotkey' && m.data) void jumpSectionNo(Number(m.data.no))
  }).then((off) => { offPush = off }).catch(() => { /* 浏览器 mock 无 Tauri 事件 */ })
})
onBeforeUnmount(() => {
  offPush?.()
  offPush = undefined
  if (nonLyricHintTimer) {
    window.clearTimeout(nonLyricHintTimer)
    nonLyricHintTimer = undefined
  }
  document.getElementById('splitter')?.removeEventListener('mousedown', onSplitDown)
  window.removeEventListener('mousemove', onSplitMove)
  window.removeEventListener('mouseup', onSplitUp)
  window.clearInterval(playTimer)
  window.removeEventListener('keydown', onKey)
  document.removeEventListener('mousedown', onDocDown, true)
  document.removeEventListener('copy', onCopy)
  document.body.classList.remove('docked')
  document.documentElement.style.removeProperty('--dockW')
})
</script>

<template>
  <div class="app">
    <TopBar />
    <SplitNav />
    <div class="body">
      <aside id="side">
        <div class="h">
          <span class="hsearch" aria-hidden="true"><svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="10.5" cy="10.5" r="6.5"></circle><path d="M15.5 15.5l5 5"></path></svg></span>
          <MarqueeText id="planSub" :key="planTitle" :text="planTitle" :title="planTitle + '（右键：复制/粘贴整个节目单、重命名；双击改名）'" @contextmenu.prevent.stop="onPlanCtx" @dblclick="renamePlan" /><span id="sideCount">{{ store.ui.itemCount }} 项</span>
        </div>
        <ProgList />
      </aside>
      <div class="splitter" id="splitter"></div>
      <section class="mid" :class="{ showpages: midViewShown === 'pages' }">
        <div class="title">
          <b id="midTitle">{{ store.ui.itemName || '—' }}</b><span id="midSub">{{ store.ui.pageCount }} 页</span>
          <div class="midtabs">
            <button data-mv="pages" :class="{ on: midViewShown === 'pages' }" title="页面视图" aria-label="页面视图" @click="selectMidView('pages')">页面</button>
            <button data-mv="lyrics" :class="{ on: midViewShown === 'lyrics' }" :title="lyricLike ? '歌词视图' : '当前节目不是歌曲/经文，保持页面视图'" :aria-disabled="!lyricLike" aria-label="歌词视图" @click="selectMidView('lyrics')">歌词</button>
          </div>
          <button id="pageAdd" title="给当前节目加一页（歌曲加一段、文本加一行）" @click="pageAdd">＋ 添加</button>
          <button id="pageSplice" class="p2btn" title="从歌库选一首歌，把它的段落拼到当前节目（跨歌拼接）" @click="openSplice">＋ 拼接</button>
          <div class="playctl">
            <button id="playBtn" :class="{ on: playing }" :title="`定时自动翻页：每 ${pageSecs} 秒一页。左键开始 / 暂停；右键选择每页停留秒数`" @click="togglePlay" @contextmenu.prevent.stop="openPlayMenu">▶</button>
            <div v-if="playMenu" class="play-menu" :style="{ left: menuPos.x + 'px', top: menuPos.y + 'px' }" @contextmenu.prevent.stop>
              <button v-for="sec in presetSecs" :key="sec" :class="{ on: pageSecs === sec }" @click="chooseSecs(sec)">{{ sec }} 秒</button>
              <div v-if="!presetSecs.includes(pageSecs)" class="play-cur" title="当前每页停留秒数（自定义值）">当前 · 每 {{ pageSecs }} 秒</div>
              <button class="custom" @click="customSecs">自定义…</button>
            </div>
          </div>
          <button id="freezeBtn" class="p2btn" :class="{ 'freeze-on': projFrozen, frozen: projFrozen }" :title="projFrozen ? '投影画面已冻结：后台翻页、切节目、编辑其它内容不影响投影；点此解冻恢复跟随' : '冻结投影当前页：后台翻页/编辑不影响投影（需先打开投影）'" :aria-pressed="projFrozen" @click="onToggleFreeze">{{ projFrozen ? '解冻' : '冻结' }}</button>
        </div>
        <div class="pgrid" id="progGrid"></div>
        <PageWall />
        <LyricList />
        <SeqBar />
        <OmniBar />
      </section>
    </div>
  </div>

  <RightDock />
  <SongBookDrawer v-if="store.panel === 'songbook'" />
  <BgDrawer v-if="store.panel === 'bg'" />
  <SetPanel v-if="store.panel === 'set'" />
  <ThemePanel v-if="store.panel === 'theme'" />
  <TplPanel v-if="store.panel === 'tpl'" />
  <FavPanel v-if="store.panel === 'fav'" />
  <FontPanel v-if="store.panel === 'font'" />
  <BibleModal v-if="store.panel === 'bible'" />
  <NoticeDlg v-if="store.panel === 'notice'" />
  <KbdDlg v-if="store.panel === 'kbd'" />
  <SeqDlg v-if="store.panel === 'seq'" />
  <!-- W9b-2（A3）：歌谱图片 OCR 校对窗（顶栏「诗歌本」右键 → 歌谱图片 OCR 加歌） -->
  <OcrSongDlg v-if="store.panel === 'ocrSong'" />
  <!-- W6a：逐字编辑工作台（6.3 #editDesk，全屏固定层 top:80） -->
  <EditDesk v-if="ed.on && !ed.quick" />
</template>