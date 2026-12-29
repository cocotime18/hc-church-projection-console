// 全局 UI store（施工图 §6.3）：唯一真源 = core 推送；前端只读渲染、只发命令。
// Tauri 里（W2 起）由 core://push 灌入；浏览器里（无 Tauri）保留 W1 的 mock 静态验收。
import { reactive, watch } from 'vue'
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog'
import { invoke } from '@tauri-apps/api/core'
import type { InboxItem, MaterialsStatus, MediaBgm, MusicEntry, Plan, PlanItem, SessionInfo, SessionsPayload, SettingsData, Snapshot, UiFont, UiMsg, UiState, UiTemplate, VideoMediaState } from '../ipc/types'
import { cmd, onPush } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { sectionsFromText, songNameFromClipText, type ClipSection } from '../lib/lyricClip'
import { tplKindOf } from '../lib/tplKind'
import { onlineMusicTitle, onlineVideoTitle, probeMediaUrl, type MediaKind } from '../lib/records'
import { mockPlan, mockSessions, mockState, mockTemplates } from '../mock/mock'
import { applySkin, normalizeSkinKey, THEME_STORAGE_KEY } from '../styles/skins'
import { prefsSet } from '../lib/shell'
import { normalizeCurrentSession, resolvePlanTitle } from '../lib/planTitle'
import { buildPlanClip, parsePlanClip } from '../lib/planClip'
import { normalizeBibleRefInput, parseClipboardScripture, splitResolvedIntoItems, type ResolvedBible } from '../lib/bibleClip'
import { itemPages } from '../lib/pages'
import { UI_FONT_PREF_KEY, normalizeUiFontPrefs, resolveUiFontPrefs, type UiFontPrefs } from '../lib/uiFontPrefs'
import { isVideoPath } from '../lib/bgSound'

export type PanelId = 'none' | 'set' | 'theme' | 'tpl' | 'font' | 'bible' | 'songbook' | 'bg' | 'notice' | 'kbd' | 'seq' | 'inbox' | 'hp' | 'ocrSong' | 'fav' | 'programbg'
export type ScreenId = 'home' | 'main'
export type MidView = 'pages' | 'lyrics'

/** 右键菜单项（CtxMenu.vue 渲染；点空白或执行后自动关闭）。 */
export interface CtxItem {
  label: string
  disabled?: boolean
  danger?: boolean
  sep?: boolean
  run?: () => void | Promise<void>
}

/** 通用对话框（DialogHost.vue 渲染：改字/改名/确认删除）。 */
export interface AskState {
  mode: 'text' | 'confirm'
  title: string
  value: string
  hint: string
  okText: string
  danger: boolean
  multiline: boolean
  resolve: (v: string | boolean | null) => void
}

export const emptyUi = (): UiState => ({
  name: '',
  revision: 0,
  dirty: false,
  itemCount: 0,
  itemIndex: 0,
  itemName: '',
  itemType: '',
  pageIndex: 0,
  pageCount: 0,
  currentSession: '',
  items: [],
})

export const store = reactive({
  /** true = 浏览器 mock 静态验收；false = Tauri 真 core */
  mock: true,
  connected: false,
  screen: 'main' as ScreenId,
  panel: 'none' as PanelId,
  /** 6.3 原版 17 套皮肤 key（data-theme 同名） */
  skin: 'appleLight',
  /** 系统深浅色切换时 +1（保留给旧引用，皮肤网格下仅作刷新记号） */
  themeTick: 0,
  /** P2-1：界面字体/字重/字号（6.3 uiFontPrefs 同口径；只影响 UI，不动节目/投影字体） */
  uiFont: 'arke',
  uiFontWeight: '400',
  uiFontSize: '100',
  /** P2-2：导入/导出进度条（core TransferProgress 推送 + 命令开始/结束兜底） */
  transferPb: {
    active: false,
    dir: 'export' as 'export' | 'import',
    pct: 0,
    msg: '',
    phase: 'idle' as 'idle' | 'running' | 'done' | 'error',
  },
  midView: 'pages' as MidView,
  ui: mockState as UiState,
  plan: mockPlan as Plan,
  /** 计划快照序号：每吃一份 display.snapshot +1（W3 预览图/缩略图 URL 的缓存失效键） */
  planSeq: 0,
  settings: null as Record<string, unknown> | null,
  /** 2026-12-25：控制台预览视频「智能音量避让」的本地麦克风状态（hc-console-ui micwatch → core://push {kind:'mic'}） */
  mic: { available: null as boolean | null, speaking: false },
  sessions: mockSessions as SessionInfo[],
  currentSession: 's1797804057903_0_5359',
  templates: mockTemplates as UiTemplate[],
  /** 字体库（W5）：FontPanel/设置窗的下拉；首次打开时 fonts.list 拉取 */
  fonts: [] as UiFont[],
  /** 背景抽屉（W5b）：正在改哪一页的背景（-1 = 整项 / 节目级；>=0 = 该页 pageBgs） */
  bgPage: -1,
  /** 背景循环用的已入库背景文件表（bgs.list → items[].file） */
  bgFiles: [] as string[],
  /** 切屏（W5c）：1:4 布局，左边只控投影（display.show 独立投影光标），右边照常编辑 */
  splitMode: false,
  splitLive: { item: 0, page: 0 },
  toast: null as { text: string; level?: string } | null,
  /** 右键菜单（W4）：null=没开 */
  ctx: null as { x: number; y: number; items: CtxItem[] } | null,
  /** 通用对话框（W4）：null=没开 */
  ask: null as AskState | null,
  /** 收件箱（W5d）：inbox.list 拉来的条目 + 未读数（角标 #inboxBadge/#inboxBadgeHome 用） */
  inbox: { items: [] as InboxItem[], unread: 0 },
    /** 诗歌本抽屉「跨歌拼接」模式（W9b：MainView ＋ 拼接 → 选歌拼到当前节目） */
  spliceMode: false,
  /** 抽屉 📌 临时固定（W9b：6.3 drawer.pinned —— 点外面不关闭，只有 × 能关） */
  drawerPinned: false,
  /** 页面剪贴板摘要（6.3 `pageClip` 同口径，内存态）：单页复制/剪切后记录来源节目类型，供粘贴可用性判断 */
  pageClip: null as { itemType: string; count: number } | null,
  /** 页面视图多选（6.3 `pageMulti`）：当前节目被选中的页下标（升序、无重复；Ctrl/Shift+点、Ctrl+A） */
  pageMulti: [] as number[],
  /** T01：素材扫描/缩略图后台状态（唯一真值来自 core MaterialsStatus 推送 + materials.status 轮询兜底） */
  materials: null as MaterialsStatus | null,
  materialsAt: 0,
  /** T01：materials.status 连续失败次数（成功状态写入归零；fresh 判定 >=3 失效解锁按钮） */
  materialsPollFails: 0,
  /** 每次 bridge 从断线恢复为在线 +1（BgDrawer 据此立即补一次 status 轮询 + 刷新列表） */
  materialsReconnectSeq: 0,
  /** 歌谱图片 OCR 校对窗（W9b-2/A3）：null=没开；imagePath=剪贴板落的 PNG；title/text=识别结果（可改） */
  ocrSong: null as { imagePath: string; title: string; text: string } | null,
  /** A5/A2：在线链接对话框（6.3 #hMusicDlg）—— null=没开；kind=music|video */
  linkDlg: null as { kind: MediaKind } | null,
  /** A5：常用本地记录对话框（6.3 #hLocalDlg）—— null=没开 */
  localDlg: null as { kind: MediaKind } | null,
  /** W9d：按《歌名》清单批量加歌的「缺歌」全屏页（6.3 #songListMissing）—— null=没开；found=已加入，missing=歌库没有的 */
  songMissing: null as { found: string[]; missing: string[] } | null,
})

let toastTimer: number | undefined
export function showToast(text: string, level = 'info'): void {
  store.toast = { text, level }
  window.clearTimeout(toastTimer)
  toastTimer = window.setTimeout(() => {
    store.toast = null
  }, 3200)
}

/** T01：唯一写入口——收到 core 推送或 materials.status 轮询结果都走这里 */
export function setMaterialsStatus(st: MaterialsStatus | null): void {
  if (!st || typeof st !== 'object') return
  store.materials = st
  store.materialsAt = Date.now()
  store.materialsPollFails = 0
}

/** T01：materials.status 轮询失败计数（BgDrawer fresh 用；断线/连续失败>=3 自动解锁，重连成功后由 setMaterialsStatus 归零） */
export function noteMaterialsPollFail(): void {
  const n = Number(store.materialsPollFails)
  store.materialsPollFails = (Number.isFinite(n) && n > 0 ? Math.floor(n) : 0) + 1
}

function setConnected(v: boolean): void {
  const was = store.connected
  store.connected = v
  if (!was && v) store.materialsReconnectSeq++
}

function handleMaterialsPush(data: MaterialsStatus | null): void {
  if (data) setMaterialsStatus(data)
}

/** core 推送 → store（只在这里改 ui/plan/sessions/templates）。 */
export function applyPush(m: UiMsg): void {
  switch (m.kind) {
    case 'state':
      if (m.data) {
        const prevItem = store.ui.itemIndex
        const prevSession = store.currentSession
        store.ui = { ...m.data, currentSession: normalizeCurrentSession(m.data.currentSession) }
        if (prevItem !== store.ui.itemIndex || prevSession !== store.currentSession) {
          store.pageMulti = []
          store.ctx = null
        }
        // 能收到 state 就说明和 core 连着（首连的 connected:true 事件可能早于前端订阅，W3 状态角标靠这里兜底）
        setConnected(true)
      }
      break
    case 'sessions': {
      const d = (m.data ?? { list: [] }) as SessionsPayload
      store.sessions = Array.isArray(d.list) ? d.list : []
      // current 为 null/undefined/'' 时也必须清空旧值，避免 mock 旧 id 或上一场残留。
      const prevSession = store.currentSession
      store.currentSession = normalizeCurrentSession(d.current)
      if (prevSession !== store.currentSession) store.pageMulti = []
      break
    }
    case 'templates':
      store.templates = Array.isArray(m.data) ? m.data : []
      break
    case 'snapshot': {
      const d = m.data as Snapshot | null
      if (d) {
        if (d.plan) store.plan = d.plan
        store.settings = d.settings ?? null
        store.planSeq++
      }
      break
    }
    // W9b-2（A1）：节目媒体状态（display-svc 上报 → 媒体播放条）——只改这一小块，不重拉 state/snapshot
    case 'video':
      if (store.ui) store.ui.video = (m.data ?? null) as VideoMediaState | null
      break
    // 2026-12-25：控制台预览视频「智能音量避让」的本地麦克风状态（hc-console-ui micwatch 命令 → core://push）
    case 'mic': {
      const d = (m.data ?? {}) as { available?: boolean; speaking?: boolean }
      store.mic.available = d.available !== false
      store.mic.speaking = !!d.speaking
      break
    }
    case 'materials':
      handleMaterialsPush(m.data)
      break
    case 'transfer': {
      const d = (m.data ?? {}) as { dir?: string; pct?: number; msg?: string }
      if (store.transferPb.active && store.transferPb.phase === 'running') {
        if (d.dir === 'export' || d.dir === 'import') store.transferPb.dir = d.dir
        const pct = Number(d.pct)
        if (Number.isFinite(pct)) store.transferPb.pct = Math.max(0, Math.min(100, Math.round(pct)))
        if (d.msg) store.transferPb.msg = d.msg
      }
      break
    }
    case 'toast':
      showToast(m.data.text, m.data.level ?? 'info')
      break
    case 'recovered':
      showToast('状态服务已重启，未保存改动已从磁盘恢复', 'info')
      break
    case 'connected':
      setConnected(!!m.data)
      break
  }
}

export function setSkin(key: string): void {
  const norm = normalizeSkinKey(key)
  store.skin = norm
  applySkin(norm)
  try {
    localStorage.setItem(THEME_STORAGE_KEY, norm)
    localStorage.setItem('v11.skin', norm)
  } catch {
    /* 无存储时忽略 */
  }
  void prefsSet({ skin: norm })
}

/** P2-1：把界面字体/字重/字号落到根节点（CSS 变量 + data 属性），并按需设置 WebView 缩放。 */
function applyUiFontDom(p: UiFontPrefs): void {
  const r = resolveUiFontPrefs(p)
  if (typeof document !== 'undefined') {
    const root = document.documentElement
    root.style.setProperty('--ui-font', r.family)
    root.style.setProperty('--ui-font-weight', r.weight)
    root.setAttribute('data-ui-font', r.font)
    root.setAttribute('data-ui-weight', r.weight)
    root.setAttribute('data-ui-font-size', r.size)
    if (store.mock) {
      // 浏览器 mock 无 Tauri WebView 缩放 API：用 CSS zoom 做等价预览
      root.style.setProperty('zoom', r.zoom === 1 ? '' : String(r.zoom))
    }
  }
  if (!store.mock && typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
    void import('@tauri-apps/api/webview')
      .then((m) => m.getCurrentWebview().setZoom(r.zoom))
      .catch(() => { /* 旧宿主没权限时退化为不改缩放 */ })
  }
}

/** P2-1：设置界面字体/字重/字号（6.3 同口径，持久化到 localStorage + ui-prefs.json）。 */
export function applyUiFontPrefs(prefs: Partial<UiFontPrefs>, persist = true): UiFontPrefs {
  const next = normalizeUiFontPrefs({ font: store.uiFont, weight: store.uiFontWeight, size: store.uiFontSize, ...prefs })
  store.uiFont = next.font
  store.uiFontWeight = next.weight
  store.uiFontSize = next.size
  applyUiFontDom(next)
  if (persist) {
    try {
      localStorage.setItem(UI_FONT_PREF_KEY, JSON.stringify(next))
    } catch { /* 无存储时忽略 */ }
    void prefsSet({ uiFontPrefs: next })
  }
  return next
}

export function setUiFontPrefs(patch: Partial<UiFontPrefs>): void {
  applyUiFontPrefs(patch, true)
}

/** 启动时先读 localStorage 立即生效（避免首屏闪）；磁盘 ui-prefs.json 由 main.ts 兜底。 */
export function hydrateUiFontPrefs(): void {
  let saved: Partial<UiFontPrefs> | null = null
  try {
    const raw = localStorage.getItem(UI_FONT_PREF_KEY)
    if (raw) saved = JSON.parse(raw) as Partial<UiFontPrefs>
  } catch { /* 损坏按默认 */ }
  const next = normalizeUiFontPrefs(saved ?? {})
  store.uiFont = next.font
  store.uiFontWeight = next.weight
  store.uiFontSize = next.size
  applyUiFontDom(next)
}

export function openPanel(id: PanelId): void {
  store.spliceMode = false
  store.drawerPinned = false
  store.panel = id
}

export function closePanel(): void {
  store.panel = 'none'
  store.spliceMode = false
  store.drawerPinned = false
}

/** 抽屉蒙层点击（6.3 closeDrawer）：📌 固定时点外面不关，只有 × 能关。 */
export function closeDrawerMask(): void {
  if (!store.drawerPinned) closePanel()
}

/** 顶部「＋ 拼接」（W9b：6.3 beginSplice）：先选一首歌/文本 → 诗歌本抽屉进拼接模式（选歌 → plan.splice）。 */
export function openSplice(): void {
  const t = String(store.ui.itemType || '')
  if (t !== 'poem' && t !== 'text') {
    showToast('先选一首歌或文本，再拼接段落', 'info')
    return
  }
  store.spliceMode = true
  store.panel = 'songbook'
  showToast('点一首歌，把它的段落接到当前节目；点右上角 × 退出', 'info')
}

/** 打开右键菜单（坐标按窗口内像素；越界自动夹回）。 */
export function openCtx(e: MouseEvent | { clientX: number; clientY: number }, items: CtxItem[]): void {
  const x = Math.max(8, Math.min(e.clientX, window.innerWidth - 208))
  const y = Math.max(8, Math.min(e.clientY, window.innerHeight - 40 - items.length * 34))
  store.ctx = { x, y, items }
}

export function closeCtx(): void {
  store.ctx = null
}

/** 文字输入框（改字/改名）：确定返回字符串（可空串），取消返回 null。 */
export function askText(
  title: string,
  value = '',
  opts: { hint?: string; multiline?: boolean; okText?: string } = {},
): Promise<string | null> {
  return new Promise((resolve) => {
    store.ask = {
      mode: 'text',
      title,
      value,
      hint: opts.hint ?? '',
      okText: opts.okText ?? '确定',
      danger: false,
      multiline: !!opts.multiline,
      resolve: (v) => resolve(typeof v === 'string' ? v : null),
    }
  })
}

/** 确认框（删除等不可逆操作）：确定 true，取消 false。 */
export function askConfirm(title: string, hint = '', okText = '确定'): Promise<boolean> {
  return new Promise((resolve) => {
    store.ask = {
      mode: 'confirm',
      title,
      value: '',
      hint,
      okText,
      danger: true,
      multiline: false,
      resolve: (v) => resolve(v === true),
    }
  })
}

/** 跑一条 core 命令（真模式）；失败 toast 并返回 false。mock 模式直接 false（浏览器静态验收不做事）。 */
async function run(name: string, args: Record<string, unknown> = {}): Promise<boolean> {
  if (store.mock) return false
  try {
    await cmd(name, args)
    return true
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
    return false
  }
}

// ---------- W4：导航/编辑命令封装（组件只调这些函数，不直接拼命令名） ----------

/** 保存（Ctrl+S）：写回场次文件；dirty 由随后的 state 推送刷新。 */
export async function saveNow(): Promise<void> {
  if (await run(CMD.saveNow)) showToast('已保存', 'info')
}

export async function undo(): Promise<void> {
  await run(CMD.undo)
}

export async function redo(): Promise<void> {
  await run(CMD.redo)
}

export async function navItemPrev(): Promise<void> {
  await run(CMD.navItemPrev)
}

export async function navItemNext(): Promise<void> {
  await run(CMD.navItemNext)
}

/** 编排数组有效化（6.3 validSeq）：只留 0..pageCount 的整数页下标，顺序与重复页原样保留。 */
export function validSeq(item: PlanItem | undefined | null, pageCount: number): number[] {
  const raw = item?.playSeq
  if (!Array.isArray(raw)) return []
  return raw.map(Number).filter((v) => Number.isInteger(v) && v >= 0 && v < pageCount)
}

export interface SeqPage {
  idx: number
  label: string
  title?: boolean
}

/** 节目每页的标题（6.3 pagesOf 口径）：歌名页 / 视频 / 音频 / 计时带 title（不参与编排）。 */
export function seqPagesOf(item: PlanItem | undefined, pageCount: number): SeqPage[] {
  const kind = String(item?.type ?? 'text')
  const out: SeqPage[] = []
  if (kind === 'poem') {
    for (let i = 0; i < pageCount; i++) {
      if (i === 0) out.push({ idx: 0, label: '歌名', title: true })
      else {
        const sec = item?.sections?.[i - 1]
        out.push({ idx: i, label: String(sec?.label || `第 ${i} 段`) })
      }
    }
  } else if (kind === 'bible') {
    const base = String(item?.ref || item?.name || '经文')
    for (let i = 0; i < pageCount; i++) out.push({ idx: i, label: pageCount > 1 ? `${base} · ${i + 1}` : base })
  } else if (kind === 'video' || kind === 'audio' || kind === 'countdown') {
    if (pageCount > 0) out.push({ idx: 0, label: kind === 'video' ? '视频' : kind === 'audio' ? '音频' : '计时', title: true })
  } else {
    for (let i = 0; i < pageCount; i++) out.push({ idx: i, label: `第 ${i + 1} 页` })
  }
  return out
}

/** 编排游标（6.3 HC.seqCursor）：同一页可多次出现，按位置记 { item, pos }。 */
let seqCursor: { item: number; pos: number } | null = null

/** 手动翻页（6.3 stepPage）：当前项有编排时 core 按 playSeq 走（到头停住），补上 6.3 的编排序号 toast。 */
async function stepPage(delta: 1 | -1): Promise<void> {
  const itemIdx = store.ui.itemIndex
  const pages = store.ui.pageCount || 0
  const seq = validSeq(store.plan.items[itemIdx], pages)
  const from = store.ui.pageIndex
  if (!(await run(delta > 0 ? CMD.navNext : CMD.navPrev))) return
  if (store.mock || !seq.length) return
  await new Promise((r) => setTimeout(r, 80)) // 等 state 推送落定再读新页码
  const to = store.ui.pageIndex
  if (to === from) {
    showToast(delta > 0 ? `已经是编排的最后一页（${seq.length}/${seq.length}）` : `已经是编排的第一页（1/${seq.length}）`)
    return
  }
  let at = -1
  if (seqCursor && seqCursor.item === itemIdx && seq[seqCursor.pos] === from) at = seqCursor.pos
  if (at < 0) at = seq.indexOf(from)
  const pos = at < 0 ? (delta > 0 ? 0 : seq.length - 1) : at + delta
  seqCursor = { item: itemIdx, pos }
  const label = seqPagesOf(store.plan.items[itemIdx], pages).find((p) => p.idx === to)?.label || `第 ${to + 1} 页`
  showToast(`${delta > 0 ? '下一页' : '上一页'}（编排 ${pos + 1}/${seq.length}）：${label}`)
}

export async function navPagePrev(): Promise<void> {
  await stepPage(-1)
}

export async function navPageNext(): Promise<void> {
  await stepPage(1)
}

/** 保存当前节目的播放顺序编排（6.3 seqSave）：seq 空数组 = 清除编排恢复普通翻页。 */
export async function setPlaySeq(index: number, seq: number[]): Promise<boolean> {
  const ok = await run(CMD.itemSetPlaySeq, { index, seq })
  if (ok) seqCursor = null
  return ok
}

/** 给当前节目加一页（歌曲加一段、文本加一行）。 */
export async function pageAdd(): Promise<void> {
  await run(CMD.pageAdd, { item: store.ui.itemIndex })
}

/** 单页编辑权限（6.3 `secEditable`）：只有歌曲（poem）与文本（text）能复制/粘贴/剪切页。 */
export function pageSecEditable(item: PlanItem | undefined | null): boolean {
  const ty = String(item?.type ?? 'text')
  return ty === 'text' || ty === 'poem'
}

/** 6.3 `pageFloor`：歌曲第 0 页是固定歌名页，不参与多选/删除/移动/复制。 */
export function pageFloorOf(item: PlanItem | undefined | null): number {
  return String(item?.type ?? 'text') === 'poem' ? 1 : 0
}

/** 当前节目页数（6.3 pageCountOf 同口径：歌曲=段落数+歌名页；文本优先逐页块数，否则 lines 行数）。 */
export function pageCountOf(item: PlanItem | undefined | null): number {
  if (!item) return 0
  const ty = String(item.type ?? 'text')
  if (ty === 'poem') return (Array.isArray(item.sections) ? item.sections.length : 0) + 1
  const blocks = item.pageTextBlocks
  if (Array.isArray(blocks) && blocks.length) return blocks.length
  return Array.isArray(item.lines) ? item.lines.length : 0
}

/** 页面剪贴板是否能粘到该节目（6.3：目标必须是同类型 poem/text）。 */
export function pageCanPaste(item: PlanItem | undefined | null): boolean {
  return pageSecEditable(item) && store.pageClip?.itemType === String(item?.type ?? 'text')
}

/** 复制单页（6.3 `copyPageCard`，页卡右键 / 页面视图 Ctrl+C）。 */
export async function pageCopy(index: number, page: number): Promise<boolean> {
  const it = store.plan.items[index]
  if (!it || !pageSecEditable(it)) {
    showToast('这一项不能复制页面', 'info')
    return false
  }
  if (String(it.type ?? 'text') === 'poem' && page < 1) {
    showToast('歌名页固定在第一页，不能复制', 'info')
    return false
  }
  if (!(await run(CMD.pageCopy, { item: index, page }))) return false
  store.pageClip = { itemType: String(it.type ?? 'text'), count: 1 }
  showToast(`已复制第 ${page + 1} 页 —— 切到目标节目，在那一页右键「粘贴到这一页后面」或按 Ctrl+V 就粘到它下面`, 'info')
  return true
}

/** 粘贴单页到指定页后面（6.3 `pastePageCard`，页卡右键 / 页面视图 Ctrl+V）。 */
export async function pagePaste(index: number, page: number): Promise<boolean> {
  const it = store.plan.items[index]
  if (!store.pageClip) {
    showToast('先复制页面（页卡右键「复制这一页」或 Ctrl+C）', 'info')
    return false
  }
  if (!it || !pageSecEditable(it)) {
    showToast('这种节目不能粘贴页面', 'info')
    return false
  }
  if (String(it.type ?? 'text') !== store.pageClip.itemType) {
    showToast('这一页来自另一种节目，不能粘到这里', 'info')
    return false
  }
  if (!(await run(CMD.pagePaste, { item: index, page }))) return false
  const n = store.pageClip.count || 1
  store.pageMulti = []
  if (n > 1) showToast(`已粘贴 ${n} 页（从第 ${page + 2} 页起，未保存，点保存后生效）`, 'info')
  else showToast(`已粘贴这一页到第 ${page + 2} 页（未保存，点保存后生效）`, 'info')
  return true
}

/** 剪切单页（6.3 页面视图 Ctrl+X：复制进页面剪贴板后删除该页）。 */
export async function pageCut(index: number, page: number): Promise<boolean> {
  const it = store.plan.items[index]
  if (!it || !pageSecEditable(it)) {
    showToast('这一项不能剪切页面', 'info')
    return false
  }
  if (String(it.type ?? 'text') === 'poem' && page < 1) {
    showToast('歌名页固定在第一页，不能剪切', 'info')
    return false
  }
  if (!(await run(CMD.pageCut, { item: index, page }))) return false
  store.pageClip = { itemType: String(it.type ?? 'text'), count: 1 }
  store.pageMulti = []
  showToast(`已剪切第 ${page + 1} 页 —— 在目标页右键「粘贴到这一页后面」或按 Ctrl+V`, 'info')
  return true
}

/** 页面清洗：去重升序、只留当前节目可编辑范围内的页（6.3 `copyPageCards/deletePageCards` 同口径）。 */
function cleanPageList(it: PlanItem, pages: number[]): number[] {
  const n = pageCountOf(it)
  const floor = pageFloorOf(it)
  return [...new Set(pages.map(Number))].filter((p) => Number.isInteger(p) && p >= floor && p < n).sort((a, b) => a - b)
}

/** 多页复制（6.3 `copyPageCards`：页面视图多选或 Ctrl+A 后 Ctrl+C / 右键复制选中的 N 页）。 */
export async function pageCopyMany(index: number, pages: number[]): Promise<boolean> {
  const it = store.plan.items[index]
  if (!it || !pageSecEditable(it)) {
    showToast('这一项不能复制页面', 'info')
    return false
  }
  const idxs = cleanPageList(it, pages)
  if (!idxs.length) {
    showToast(String(it.type ?? 'text') === 'poem' ? '歌名页固定在第一页，不能复制' : '没有可复制的页', 'info')
    return false
  }
  if (!(await run(CMD.pageCopyMany, { item: index, pages: idxs }))) return false
  store.pageClip = { itemType: String(it.type ?? 'text'), count: idxs.length }
  if (idxs.length > 1) showToast(`已复制选中的 ${idxs.length} 页 —— 页卡右键「粘贴到这后面」或按 Ctrl+V 就粘到当前页下面`, 'info')
  else showToast(`已复制第 ${idxs[0] + 1} 页 —— 切到目标节目，在那一页右键「粘贴到这一页后面」或按 Ctrl+V 就粘到它下面`, 'info')
  return true
}

/** 多页剪切（6.3 页面视图 Ctrl+X 多选：整页快照进剪贴板后删除；可撤销）。 */
export async function pageCutMany(index: number, pages: number[]): Promise<boolean> {
  const it = store.plan.items[index]
  if (!it || !pageSecEditable(it)) {
    showToast('这一项不能剪切页面', 'info')
    return false
  }
  const idxs = cleanPageList(it, pages)
  if (!idxs.length) {
    showToast('没有可剪切的页', 'info')
    return false
  }
  const n = pageCountOf(it)
  const minKeep = String(it.type ?? 'text') === 'poem' ? 2 : 1
  if (n - idxs.length < minKeep) {
    showToast('至少得留一页，不能再删了', 'info')
    return false
  }
  if (!(await run(CMD.pageCutMany, { item: index, pages: idxs }))) return false
  store.pageClip = { itemType: String(it.type ?? 'text'), count: idxs.length }
  store.pageMulti = []
  showToast(idxs.length > 1 ? `已剪切选中的 ${idxs.length} 页，Ctrl+Z 可恢复` : `已剪切第 ${idxs[0] + 1} 页 —— 在目标页右键「粘贴到这一页后面」或按 Ctrl+V`, 'info')
  return true
}

/** 删除页（6.3 `deletePageCards`：单页 / 多选 Delete、右键删除；不确认，Ctrl+Z 可恢复）。 */
export async function pageDeleteMany(index: number, pages: number[]): Promise<boolean> {
  const it = store.plan.items[index]
  if (!it || !pageSecEditable(it)) {
    showToast('这一项不能删页', 'info')
    return false
  }
  const idxs = cleanPageList(it, pages)
  if (!idxs.length) {
    showToast('没有可删的页', 'info')
    return false
  }
  const n = pageCountOf(it)
  const minKeep = String(it.type ?? 'text') === 'poem' ? 2 : 1
  if (n - idxs.length < minKeep) {
    showToast('至少得留一页，不能再删了', 'info')
    return false
  }
  if (!(await run(CMD.pageDelete, { item: index, pages: idxs }))) return false
  store.pageMulti = []
  showToast(idxs.length > 1 ? `已删除选中的 ${idxs.length} 页，Ctrl+Z 可恢复` : `已删除第 ${idxs[0] + 1} 页，Ctrl+Z 可恢复`, 'info')
  return true
}

/** 页卡上移/下移一位（6.3 `moveSecPage`：页卡右键菜单；可撤销）。drag=true 为页面墙拖动排序（2026-12-27 P0-2）。 */
export async function pageMove(index: number, from: number, to: number, drag = false): Promise<boolean> {
  const it = store.plan.items[index]
  if (!it || !pageSecEditable(it)) {
    showToast('这一项不能移动页面', 'info')
    return false
  }
  if (from === to) return false
  if (!(await run(CMD.pageMove, { item: index, from, to }))) return false
  store.pageMulti = []
  showToast(
    drag
      ? `已把第 ${from + 1} 页移到第 ${to + 1} 页，Ctrl+Z 可撤销`
      : `已${to < from ? '上移' : '下移'}一位（第 ${from + 1} 页 → 第 ${to + 1} 页）`,
    'info',
  )
  return true
}

// ---------- 2026-12-27 P0-3：整份节目单复制 / 粘贴 / 改名（6.3 copyWholePlan / pasteWholePlan / applyPlanName 对位） ----------

export async function clipWriteText(text: string): Promise<boolean> {
  if (store.mock) return false
  try {
    await invoke('clipboard_write_text', { text })
    return true
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
    return false
  }
}

export async function clipReadText(): Promise<string | null> {
  if (store.mock) return null
  try {
    const t = await invoke<string>('clipboard_read_text')
    return typeof t === 'string' ? t : null
  } catch {
    // 剪贴板里没有文字（或读不到）→ 交给调用方按「不是节目单」提示，不重复报错
    return null
  }
}

// ---------- 2026-12-28 P0-5：首页场次复制 / 封面（换封面、去掉封面） ----------
/** 复制场次（6.3 dupSession → hcSession.create({copyOf})）：core 深拷贝源场次 plan 并设为当前。 */
export async function sessionCopy(id: string, name?: string): Promise<boolean> {
  if (store.mock) return false
  const args: Record<string, unknown> = { id }
  if (name) args.name = name
  if (!(await run(CMD.sessionCopy, args))) return false
  await reloadSessions()
  return true
}

// ---------- P1-1：首页拖动排序 / 顶栏「另存为」 ----------
/** 首页卡片拖动后按新顺序保存（core sessions.reorder 写 sessions/index.json）。 */
export async function sessionReorder(ids: string[]): Promise<boolean> {
  if (store.mock) {
    const map = new Map(store.sessions.map((s) => [s.id, s]))
    const next = ids.map((id) => map.get(id)).filter((s): s is SessionInfo => !!s)
    if (next.length === store.sessions.length) store.sessions = next
    showToast('已保存顺序', 'info')
    return true
  }
  if (!(await run(CMD.sessionsReorder, { ids }))) return false
  await reloadSessions()
  showToast('已保存顺序', 'info')
  return true
}

/**
 * P1-1：另存为新场次（6.3 saveAsSession）——把当前内存里正在编辑的 program（含未保存修改）存成一个新场次并切过去；
 * **原场次不调用保存、磁盘文件一个字不动**：先抓当前 plan 快照 → session.new 新建 → plan.replace 写新场次活 plan → session.save 落新场次文件。
 */
export async function saveAsSession(rawName?: string): Promise<boolean> {
  if (store.mock) {
    wip('另存为（mock）')
    return false
  }
  let name = (rawName ?? '').trim()
  if (!name) {
    const base = (store.plan.name || store.ui.name || '场次').trim()
    const got = await askText('另存为新场次（原场次不改动）', `${base} 副本`, { hint: '给新场次起个名字；节目、背景、模板引用一起带过去' })
    if (got === null) return false
    name = String(got).trim()
    if (!name) {
      showToast('新场次名字不能为空', 'info')
      return false
    }
  }
  const snapshot = JSON.parse(JSON.stringify(store.plan)) as Plan
  snapshot.name = name
  try {
    await cmd(CMD.sessionNew, { name })
    await cmd(CMD.planReplace, { plan: snapshot })
    await cmd(CMD.sessionSave)
    try {
      const snap = await cmd<Snapshot>(CMD.snapshot)
      if (snap && typeof snap === 'object') applyPush({ kind: 'snapshot', data: snap })
    } catch {
      /* 后续 core push 会补 */
    }
    await reloadSessions()
    showToast(`已另存为新场次：《${name}》（原场次未改动）`, 'info')
    return true
  } catch (e) {
    showToast('另存为失败：' + String((e as Error)?.message ?? e), 'error')
    return false
  }
}

/** 选封面图 → core 居中裁 16:9、800×450 JPEG 写入 sessions/thumbs/<id>.jpg。 */
export async function sessionSetCover(id: string, path: string): Promise<boolean> {
  if (store.mock) return false
  if (!(await run(CMD.sessionSetCover, { id, path }))) return false
  await reloadSessions()
  return true
}

/** 去掉场次封面（删 thumbs/<id>.*、清 index.thumb/thumbAt）。 */
export async function sessionClearCover(id: string): Promise<boolean> {
  if (store.mock) return false
  if (!(await run(CMD.sessionClearCover, { id }))) return false
  await reloadSessions()
  return true
}

// ---------- 2026-12-28 P0-2 / P0-4：经文引用解析直加 + 剪贴板经文（只加节目，不写经文库） ----------
/** 按引用查 bible.resolve（全角数字/冒号/短横先规整）；非引用返回 null。 */
export async function resolveBibleRef(ref: string): Promise<ResolvedBible | null> {
  if (store.mock) return null
  const norm = normalizeBibleRefInput(ref)
  if (!norm) return null
  try {
    const r = await cmd<ResolvedBible>(CMD.bibleResolve, { ref: norm })
    return r && r.book && Number(r.ch1) >= 1 ? r : null
  } catch {
    return null
  }
}

/** 按 resolve 结果落节目单：`创1-3` 每章一条（ref「创世记 1」…），单章/节选一条；只加节目。 */
export async function addBibleResolved(r: ResolvedBible): Promise<boolean> {
  const items = splitResolvedIntoItems(r)
  if (!items.length) {
    showToast('这个引用没有可加入的经文', 'info')
    return false
  }
  for (const item of items) {
    const ok = await itemAddBible(
      item.ref,
      item.verses.map((v) => ({ ref: v.ref, t: v.t })),
    )
    if (!ok) return false
  }
  const total = items.reduce((n, it) => n + it.verses.length, 0)
  if (items.length > 1) {
    showToast(`已加入：${r.book} ${items[0].ref.split(' ').slice(1).join(' ')} 起共 ${items.length} 章（${total} 节）`, 'info')
  } else {
    showToast(`已加入：${items[0].ref}（${total} 节）`, 'info')
  }
  return true
}

/** 顶栏「圣经」右键 → 从剪贴板加经文：读剪贴板 → 解析引用/纯经文 → 逐条 item.addBible（不写经文库）。 */
export async function addBibleFromClipboard(): Promise<boolean> {
  const text = await clipReadText()
  if (!text || !text.trim()) {
    showToast('剪贴板里没有文字', 'info')
    return false
  }
  const items = await parseClipboardScripture(text, resolveBibleRef)
  if (!items.length) {
    showToast('剪贴板里没有识别到经文', 'info')
    return false
  }
  for (const item of items) {
    const ok = await itemAddBible(
      item.ref,
      item.verses.map((v) => ({ ref: v.ref, t: v.t })),
    )
    if (!ok) return false
  }
  const total = items.reduce((n, it) => n + it.verses.length, 0)
  showToast(items.length > 1 ? `已从剪贴板加入 ${items.length} 条经文（共 ${total} 节）` : `已从剪贴板加入：${items[0].ref}（${total} 节）`, 'info')
  return true
}

/** 复制整个节目单到系统剪贴板（HCPLAN1 文本协议，与 6.3 互通）。 */
export async function planCopy(): Promise<boolean> {
  const items = store.plan?.items ?? []
  if (!items.length) {
    showToast('当前节目单是空的，没有可复制的内容', 'info')
    return false
  }
  const text = buildPlanClip(String(store.plan?.name ?? ''), items)
  if (!(await clipWriteText(text))) {
    if (!store.mock) showToast('复制失败：剪贴板写不进去', 'error')
    return false
  }
  showToast(`已复制整个节目单（${items.length} 项）—— 到别的场次右键节目单标题「粘贴整个节目单」`, 'info')
  return true
}

/** 粘贴整个节目单：读系统剪贴板 HCPLAN1 → 确认 → plan.pasteItems 整体替换当前节目单条目（名字保留，可撤销）。 */
export async function planPaste(): Promise<boolean> {
  const raw = await clipReadText()
  if (raw === null) {
    showToast('剪贴板里没有可粘贴的节目单（先在别的节目单上右键「复制整个节目单」）', 'info')
    return false
  }
  const parsed = parsePlanClip(raw)
  if (!parsed.ok) {
    showToast(
      parsed.reason === 'empty'
        ? '剪贴板里的节目单是空的，没东西可粘'
        : '剪贴板里不是节目单数据（不是 HC投影控制台 复制的节目单）',
      'info',
    )
    return false
  }
  const cur = store.plan?.items?.length ?? 0
  const srcName = parsed.name ? `「${parsed.name}」` : '剪贴板里的节目单'
  const ok = await askConfirm(
    '粘贴整个节目单',
    cur
      ? `用${srcName}的 ${parsed.items.length} 项替换当前节目单的 ${cur} 项？（当前节目单名字保留；Ctrl+Z 可撤销）`
      : `当前节目单为空，粘贴${srcName}的 ${parsed.items.length} 项？（Ctrl+Z 可撤销）`,
    '粘贴',
  )
  if (!ok) return false
  if (!(await run(CMD.planPasteItems, { items: parsed.items }))) return false
  store.pageMulti = []
  showToast(`已粘贴整个节目单（${parsed.items.length} 项），Ctrl+Z 可撤销`, 'info')
  return true
}

/** 节目单改名（6.3 applyPlanName：有当前场次时连场次名一起改）。 */
export async function planRename(name: string): Promise<boolean> {
  const n = String(name ?? '').trim()
  if (!n) {
    showToast('节目单名字不能为空', 'info')
    return false
  }
  if (n === String(store.plan?.name ?? '')) return false
  return run(CMD.planSetName, { name: n })
}

/** 复制节目单名字到系统剪贴板（6.3「复制名字」）。 */
export async function planCopyName(): Promise<boolean> {
  const name = String(store.plan?.name ?? '').trim() || resolvePlanTitle(store.plan?.name)
  if (!(await clipWriteText(name))) {
    if (!store.mock) showToast('复制失败：剪贴板写不进去', 'error')
    return false
  }
  showToast(`已复制节目单名字：${name}`, 'info')
  return true
}

/** 节目单：上移/下移/复制/剪切/粘贴到其后/改名/删除（右键菜单调用）。 */
export async function itemMove(from: number, to: number): Promise<void> {
  if (from === to || to < 0) return
  await run(CMD.itemMove, { from, to })
}

export async function itemCopy(index: number): Promise<void> {
  if (await run(CMD.itemCopy, { index })) showToast('已复制这一项', 'info')
}

export async function itemCut(index: number): Promise<void> {
  if (await run(CMD.itemCut, { index })) showToast('已剪切这一项', 'info')
}

export async function itemPasteAfter(index: number): Promise<void> {
  await run(CMD.itemPasteAfter, { index })
}

export async function itemRename(index: number, name: string): Promise<void> {
  if (!name.trim()) return
  await run(CMD.itemRename, { index, name: name.trim() })
}

export async function itemDel(index: number): Promise<void> {
  const it = store.ui.items[index]
  const ok = await askConfirm('删除节目', `确定删除第 ${index + 1} 项「${it?.name ?? ''}」？（可 Ctrl+Z 撤销）`, '删除')
  if (!ok) return
  await run(CMD.itemDel, { index })
}

/** 节目单多选：批量删除（一次性确认，单次撤销栈条目）。 */
export async function itemDelMany(indices: number[]): Promise<void> {
  const idx = [...new Set(indices)].sort((a, b) => a - b)
  if (!idx.length) return
  const names = idx.map((i) => store.ui.items[i]?.name ?? '').join('、')
  const ok = await askConfirm(
    '删除节目',
    `确定删除选中的 ${idx.length} 项？（${names}）（可 Ctrl+Z 撤销）`,
    '删除',
  )
  if (!ok) return
  await run(CMD.itemDelMany, { indices: idx })
}

/** 节目单多选：批量复制到内部剪贴板（可整组粘贴回节目单）。 */
export async function itemCopyMany(indices: number[]): Promise<void> {
  const idx = [...new Set(indices)].sort((a, b) => a - b)
  if (!idx.length) return
  await run(CMD.itemCopyMany, { indices: idx })
}

/** 节目单多选：批量剪切到内部剪贴板。 */
export async function itemCutMany(indices: number[]): Promise<void> {
  const idx = [...new Set(indices)].sort((a, b) => a - b)
  if (!idx.length) return
  await run(CMD.itemCutMany, { indices: idx })
}

/** 添加新项（顶栏「添加新项」）：加一个空白文本项（6.3 同款：新建页 / 点这里改文字）。 */
export async function addBlankItem(): Promise<void> {
  if (await run(CMD.itemAddBlank, {})) showToast('已添加一项，直接在中间改字', 'info')
}

/** 改字（页卡/歌词行）：写某页文字（多行用 \n）。 */
export async function itemSetText(index: number, page: number, text: string): Promise<boolean> {
  return run(CMD.itemSetText, { index, page, text })
}

/** P0-1 歌词区行级操作：addBlank / delete / split / merge / paste（6.3 03-lyrics 对位）。 */
export async function itemSecOp(
  index: number,
  page: number,
  op: 'addBlank' | 'delete' | 'split' | 'merge' | 'paste',
  opts: { text?: string; after?: string } = {},
): Promise<boolean> {
  const args: Record<string, unknown> = { index, page, op }
  if (opts.text !== undefined) args.text = opts.text
  if (opts.after !== undefined) args.after = opts.after
  return run(CMD.itemSecOp, args)
}

/** 6.3 歌曲行右侧小方框：给某页写跳转标记（数字 = Alt+数字直达该页，也可写备注）。 */
export async function pageLabelSet(index: number, page: number, label: string): Promise<boolean> {
  return run(CMD.pageLabelSet, { index, page, label })
}

/** 诗歌本/圣经添加：加诗歌（sections）或经文（verses）。 */
export interface AddSection {
  no?: number
  label?: string
  lines: string[]
}
export async function itemAddSong(name: string, sections: AddSection[], lib?: string): Promise<boolean> {
  const args: Record<string, unknown> = { name, sections }
  if (lib) args.lib = lib
  return run(CMD.itemAddSong, args)
}
export async function itemAddBible(name: string, verses: { ref: string; t: string }[]): Promise<boolean> {
  return run(CMD.itemAddBible, { name, verses })
}

/** 取当前项的默认模板名（settings.defaultTpl[kind]，缺省用项上记的 tpl）—— 6.3 pickTplForItem 同口径。
 *  模板类别与 core 同口径：只有歌曲（诗歌/歌曲文本）和经文有；普通文本/通知/倒计时/媒体返回 null。 */
function pickTpl(): { kind: 'song' | 'bible' | null; tpl: string } {
  const kind = tplKindOf(store.plan.items[store.ui.itemIndex])
  if (!kind) return { kind: null, tpl: '' }
  const dt = (store.settings as { defaultTpl?: Record<string, string> } | null)?.defaultTpl
  const tpl = (dt && dt[kind]) || store.ui.itemTpl || ''
  return { kind, tpl }
}

/** 右栏「套用当前」：按该项类型取默认模板套到当前项（6.3 fTplApply → item.setTpl）。 */
export async function applyTplCurrent(): Promise<void> {
  const { kind, tpl } = pickTpl()
  if (!kind) {
    showToast('当前节目是普通文本/媒体，不套用歌曲或经文模板', 'info')
    return
  }
  if (!tpl) {
    showToast('还没有默认模板', 'info')
    return
  }
  if (await run(CMD.itemSetTpl, { index: store.ui.itemIndex, tpl })) showToast(`已套用模板「${tpl}」`, 'info')
}

/** 右栏「套全部」：把默认模板设为该模板并覆盖套到本场所有同类节目（6.3 fTplAll）。 */
export async function applyTplAll(): Promise<void> {
  const { kind, tpl } = pickTpl()
  if (!kind) {
    showToast('当前节目是普通文本/媒体，不套用歌曲或经文模板', 'info')
    return
  }
  if (!tpl) {
    showToast('还没有默认模板', 'info')
    return
  }
  if (!(await run(CMD.tplDefault, { kind, name: tpl }))) return
  if (await run(CMD.tplApplyAll, { kind })) showToast(`已把模板「${tpl}」套到本场所有同类节目`, 'info')
}

/** 打开/关闭投影（F1）：先查 core 的真实 open 状态（失败退回本地 state），再显式 open/close 并提示。 */
export async function toggleProjection(): Promise<void> {
  let open = displayIsOpen()
  try {
    const st = await cmd<{ open?: boolean }>(CMD.displayStatus)
    if (st && typeof st.open === 'boolean') open = st.open
  } catch {
    /* 状态查询失败按本地判断走 */
  }
  if (open) {
    if (await run(CMD.displayClose)) {
      showToast(store.splitMode ? '投影已关闭；切屏继续，可随时再打开投影' : '投影已关闭')
    }
  } else if (await run(CMD.displayOpen)) {
    showToast('投影已打开')
  }
}

// ---------- W5：面板群（设置窗/字体库/模板库） ----------

/** 拉模板清单（tpl.list → store.templates；首连推送可能早于前端订阅，面板打开时兜底重拉）。 */
export async function refreshTemplates(): Promise<void> {
  if (store.mock) return
  try {
    const t = await cmd<UiTemplate[]>(CMD.templatesList)
    if (Array.isArray(t)) store.templates = t
  } catch {
    /* 桥线程稍后会推 templates */
  }
}

/** 拉字体清单（fonts.list → store.fonts，已拉过不重复）。 */
export async function loadFonts(): Promise<void> {
  if (store.mock || store.fonts.length) return
  try {
    const list = await cmd<UiFont[]>(CMD.fontsList)
    if (Array.isArray(list)) store.fonts = list
  } catch {
    /* 字体库拉不到不影响其它功能 */
  }
}

/** 设置窗「保存为默认」：settings.set {patch:{scale,font}} → 只影响以后新加的节目（6.3 同口径）。 */
export async function saveDefaultText(scale: number, font: string, fontName: string): Promise<boolean> {
  const ok = await run(CMD.settingsSet, { patch: { scale, font } })
  if (ok) showToast(`已保存为默认：新加节目用 ${Math.round(scale * 100)}% · ${fontName}；已有节目不动`, 'info')
  return ok
}

/** 字体库「套用」：把字体换到当前节目正文（style.set {item,target:'body',patch:{font}}，core 合并其余字段）。 */
export async function applyFontToCurrent(family: string, name: string): Promise<void> {
  if (await run(CMD.styleSet, { item: store.ui.itemIndex, target: 'body', patch: { font: family } })) {
    showToast(`当前节目已换成「${name}」`, 'info')
  }
}

/** 字体库「设为默认」：settings.set {patch:{font}}（新加节目用这个字体）。 */
export async function setDefaultFont(family: string, name: string): Promise<void> {
  if (await run(CMD.settingsSet, { patch: { font: family } })) showToast(`已设为默认字体：${name}（新加节目用）`, 'info')
}

// ---------- W5b：背景抽屉 / 通知 / 音乐坞 ----------

/** 只重拉 state（媒体/通知状态变化不触发 core 事件，命令后延时重拉一次）。 */
export async function refreshState(): Promise<void> {
  if (store.mock) return
  try {
    const st = await cmd<UiState>(CMD.state)
    if (st && typeof st === 'object') applyPush({ kind: 'state', data: st })
  } catch {
    /* 忽略 */
  }
}

/** 背景/素材抽屉：page=-1 改整项背景，>=0 改第 page 页的页级背景。 */
export function openBg(page = -1): void {
  store.bgPage = page
  store.panel = 'bg'
}

/** 已入库背景（bgs.list）→ store.bgFiles（◀ ▶ 循环换背景用）。 */
export async function loadBgFiles(): Promise<string[]> {
  if (store.mock) return store.bgFiles
  try {
    const r = await cmd<{ items?: { file?: string }[] }>(CMD.bgsList)
    const files = (r?.items ?? []).map(i => i.file ?? '').filter(Boolean)
    store.bgFiles = files
  } catch {
    /* 忽略 */
  }
  return store.bgFiles
}

function bgBaseName(p: string): string {
  return String(p || '').replace(/\\/g, '/').split('/').pop() ?? ''
}
function curPlanItem(): Plan['items'][number] | undefined {
  return store.plan.items[store.ui.itemIndex]
}

/** 给当前项（或当前页）设背景；空串=恢复用节目背景。 */
/**
 * 改背景（6.3 applyBg + 抽屉「只改这一页 / 改成整个节目」）：
 * - scope='page'（默认）：从页卡/抽屉带 bgPage 进入时只改这一页；
 * - scope='item'：改成整个节目（全部 N 页）——节目级 bg + 每页 pageBg 统一成同一张，保证每页一致；
 *   `file=''` 时清除当前页/整节目背景，恢复用节目背景。
 */
export async function applyBg(file: string, label?: string, scope: 'page' | 'item' = 'page'): Promise<void> {
  const idx = store.ui.itemIndex
  const it = curPlanItem()
  if (!it) return
  const name = label || bgBaseName(file) || '默认'
  const bgPage = store.bgPage
  if (bgPage >= 0 && scope === 'item') {
    const count = Math.max(1, itemPages(store.plan, store.ui).length)
    let ok = await run(CMD.itemSetBg, { index: idx, bg: file })
    for (let p = 0; p < count; p++) {
      ok = (await run(CMD.pageBgSet, { item: idx, page: p, bg: file })) && ok
    }
    if (ok) {
      showToast(
        file
          ? `整个节目（全部 ${count} 页）背景：${name}${isVideoPath(file) ? '（视频背景）' : ''}`
          : `已清除整个节目背景（全部 ${count} 页）`,
        'info',
      )
    }
    return
  }
  if (bgPage >= 0) {
    if (await run(CMD.pageBgSet, { item: idx, page: bgPage, bg: file })) {
      showToast(
        file
          ? `第 ${bgPage + 1} 页背景：${name}${isVideoPath(file) ? '（视频背景）' : ''}`
          : '已恢复用节目背景',
        'info',
      )
    }
    return
  }
  if (await run(CMD.itemSetBg, { index: idx, bg: file })) {
    // 有页级背景时节目级只改画布不动 —— 6.3 兜底：同时写到当前页，点了立刻能看见
    const pb = Array.isArray(it.pageBgs) ? it.pageBgs : []
    if (file && pb.length) await run(CMD.pageBgSet, { item: idx, page: Math.max(0, store.ui.pageIndex), bg: file })
    showToast(
      file ? `背景：${name}${isVideoPath(file) ? '（视频背景）' : ''}` : '已清除背景',
      'info',
    )
  }
}

/** ◀ ▶ 循环换背景（6.3 cycleBg：在已入库背景列表里循环，改整项背景）。 */
export async function cycleBg(dir: 1 | -1): Promise<void> {
  const it = curPlanItem()
  if (!it) return
  if (!store.bgFiles.length) await loadBgFiles()
  const files = store.bgFiles
  if (!files.length) {
    showToast('还没有已入库背景（先导入 .HC / .pect 包）', 'info')
    return
  }
  const cur = bgBaseName(String(it.bg ?? ''))
  let i = files.findIndex(f => bgBaseName(f) === cur)
  i = i < 0 ? (dir > 0 ? 0 : files.length - 1) : (i + dir + files.length) % files.length
  if (await run(CMD.itemSetBg, { index: store.ui.itemIndex, bg: files[i] })) {
    showToast(`背景 ${i + 1}/${files.length}：${bgBaseName(files[i])}`, 'info')
  }
}

/** 通知：发送（core 记 NoticeState，投影 30 秒后自动消失）/ 清除。 */
export async function sendNotice(text: string): Promise<void> {
  // 6.3 setNotice：先把连续空白归并成一个空格再去首尾空白
  const t = String(text ?? '').replace(/\s+/g, ' ').trim()
  if (!t) {
    await clearNotice()
    return
  }
  if (await run(CMD.noticeSet, { text: t })) {
    showToast('通知已发送到投影（30 秒后自动消失）', 'info')
    void refreshState()
  }
}
export async function clearNotice(): Promise<void> {
  if (await run(CMD.noticeClear)) {
    showToast('通知已清除', 'info')
    void refreshState()
  }
}

/** 媒体命令（音乐坞）：target 默认 bgm；成功后延时重拉 state（media-svc 150ms 后才补报 MediaState）。 */
export async function mediaCmd(action: string, args: Record<string, unknown> = {}, target = 'bgm'): Promise<boolean> {
  const ok = await run(CMD.mediaCmd, { target, action, args })
  if (ok) window.setTimeout(() => void refreshState(), 450)
  return ok
}

// 2026-12-25：settings.duckLevel 变化时同步给 media-svc（内置音乐「智能音量避让」降到同一百分比）。
// 启动时快照里的 duckLevel 也会触发一次，把 media-svc 默认 70% 对齐到用户设置的 10%。
watch(
  () => Number(store.settings?.duckLevel),
  (n, prev) => {
    if (store.mock || !Number.isFinite(n) || n === prev) return
    const p = Math.max(0, Math.min(70, Math.round(n)))
    void cmd(CMD.mediaCmd, { target: 'bgm', action: 'duck', args: { level: p } }).catch(() => {})
  },
)

/** 点内置音乐一行：播这首当背景音乐（media.cmd target=bgm action=play args{path}）。 */
export async function playBgm(m: MusicEntry): Promise<void> {
  if (!m?.src) return
  if (await mediaCmd('play', { path: m.src })) showToast(`▶ 背景音乐：${m.title || bgBaseName(m.src)}`, 'info')
}

/** 顶栏「播放音乐」/ 音乐坞播放键：在播→暂停；没播→继续当前曲；没曲→播节目单第一首（6.3 tMusic 同款）。 */
export async function toggleBgmPlay(): Promise<void> {
  const bgm = store.ui.media?.bgm
  const list = (store.ui.musicList ?? []).filter(m => m && m.src)
  if (bgm?.playing) {
    await mediaCmd('pause')
    return
  }
  if (bgm?.path) {
    await mediaCmd('play', {})
    return
  }
  if (list.length) {
    await playBgm(list[0])
    return
  }
  showToast('节目单里还没有音乐（点「音乐 → ＋ 添加」）', 'info')
}

export async function stopBgm(): Promise<void> {
  await mediaCmd('stop')
}

/** 音量（0–100 → 0..1）。 */
export async function setBgmVolume(v: number): Promise<void> {
  await mediaCmd('volume', { value: Math.max(0, Math.min(1, v / 100)) })
}

/** 拖动进度（0–1000 → 毫秒）。 */
export async function seekBgm(permille: number): Promise<void> {
  const d = store.ui.media?.bgm?.duration_ms ?? 0
  if (d > 0) await mediaCmd('seek', { ms: Math.round((d * permille) / 1000) })
}

export type BgmSmartMode = 'none' | 'duck' | 'pause'

function duckPctOf(raw: unknown): number {
  const n = Number(raw)
  return Number.isFinite(n) && raw !== '' && raw != null ? Math.max(0, Math.min(70, Math.round(n))) : 10
}

/**
 * 2026-12-25（fix6 返工）：点「智能暂停 / 智能音量避让」后的提示文案 —— 照 6.3 `11-media-ppt-links-p2.js` 450–467。
 * 之前只发 media.cmd 不提示，0 首歌时按钮只亮蓝/灰、状态「待播放」，看着像废按钮。返回空串 = 不提示。
 */
export function bgmSmartToastText(next: BgmSmartMode, prev: BgmSmartMode, duckLevel?: unknown): string {
  if (next === 'pause') return '智能暂停已开启：话筒讲话时歌曲直接停止播放'
  if (next === 'duck') return `智能音量避让已开启：话筒讲话时歌曲音量降到 ${duckPctOf(duckLevel)}%`
  if (next === 'none') {
    if (prev === 'pause') return '智能暂停已关闭'
    if (prev === 'duck') return '智能音量避让已关闭'
  }
  return ''
}

export interface BgmSmartBadge {
  text: string
  cls: string
  /** #mdMicState 的 title 提示（鼠标悬停说明当前为什么是这个状态） */
  tip: string
}

/**
 * 智能暂停 / 智能音量避让的状态徽标（对齐 6.3 `updateMusicSmartUI`，并按用户要求把「待播放」说明白）：
 * 未开启 / 麦克风不可用 / 准备监听 / 待播放（开始播放音乐后自动监听） / 监听中 / 话筒讲话·已暂停 / 讲话中·音量 N%
 */
export function bgmSmartBadge(bgm: MediaBgm | null | undefined, fallbackDuck?: unknown): BgmSmartBadge {
  const mode = String(bgm?.smart_mode ?? 'none')
  if (mode !== 'pause' && mode !== 'duck') {
    return { text: '未开启', cls: '', tip: '开「智能暂停」或「智能音量避让」后，话筒讲话时歌曲自动暂停 / 压低音量' }
  }
  const mic = String(bgm?.mic ?? 'off')
  const playing = !!bgm?.playing
  if (mic === 'unavailable') {
    return { text: '麦克风不可用', cls: 'error', tip: '没有检测到可用的麦克风：接好麦克风后重新点一次开启' }
  }
  if (mic === 'off') {
    if (playing) return { text: '准备监听', cls: 'on', tip: '歌曲在播放，正在启动麦克风监听' }
    return {
      text: '待播放（开始播放音乐后自动监听）',
      cls: 'on',
      tip: '已开启：开始播放内置音乐后会自动开麦监听，话筒讲话时立即生效',
    }
  }
  if (mode === 'pause') {
    if (bgm?.holding) {
      if (bgm?.speaking) {
        return { text: '话筒讲话 · 已暂停', cls: 'speaking', tip: '话筒正在讲话：歌曲已停止播放；需要恢复时点播放' }
      }
      return { text: '已暂停 · 点播放恢复', cls: 'speaking', tip: '检测到讲话后歌曲已停止播放；需要继续时点播放' }
    }
    return { text: '监听中', cls: 'on', tip: '正在监听话筒：讲话时歌曲直接停止播放' }
  }
  if (bgm?.speaking) {
    if (playing) {
      const pct = duckPctOf(bgm?.duck_level != null ? bgm.duck_level : fallbackDuck)
      return { text: `讲话中 · 音量 ${pct}%`, cls: 'speaking', tip: `话筒正在讲话：歌曲音量已降到 ${pct}%，停话后自动恢复` }
    }
    return { text: '讲话中', cls: 'speaking', tip: '话筒正在讲话' }
  }
  return { text: '监听中', cls: 'on', tip: '正在监听话筒：讲话时歌曲音量自动降低，停话后恢复' }
}

/** 智能暂停 / 智能音量避让（smart mode：none|duck|pause）。prevMode 只用于「关闭」时区分是哪一项被关。 */
export async function setBgmSmart(mode: BgmSmartMode, prevMode: BgmSmartMode = 'none'): Promise<void> {
  const ok = await mediaCmd('smart', { mode })
  if (!ok) return
  const text = bgmSmartToastText(mode, prevMode, store.settings?.duckLevel)
  if (text) showToast(text, 'info')
}

/** 切屏（投影控制）相关提示占位：SplitNav 归 W8/W5。 */
export function wip(name: string): void {
  showToast(`${name}在后续里程碑接通`, 'info')
}

/** 导航：切项/切页（点节目单、点页墙缩略卡）。真模式走 nav.goto，UI 由 core://push 的 state/snapshot 跟随。 */
export async function gotoNav(item: number, page?: number): Promise<void> {
  if (store.mock) {
    const st = store.ui.items?.[item]
    store.ui.itemIndex = item
    if (st) {
      store.ui.itemName = st.name
      store.ui.itemType = st.type
      store.ui.pageCount = Number(st.pageCount ?? 1) || 1
    }
    if (page !== undefined) store.ui.pageIndex = page
    else store.ui.pageIndex = 0
    return
  }
  const args: Record<string, unknown> = { item }
  if (page !== undefined) args.page = page
  try {
    await cmd(CMD.navGoto, args)
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}

/** 切屏（W5c）：投影是否开着（state.display.open）。 */
export function displayIsOpen(): boolean {
  return !!(store.ui.display && store.ui.display.open)
}

/**
 * 2026-12-25：控制台预览视频的「智能音量避让」音量系数（1 = 不避让；0..0.7 = 讲话中降到该比例）。
 * - 投影开着：预览恒静音，避让归投影窗自己的 MicDetector 管（与 6.3 一致）→ 返回 1；
 * - 投影关着：预览自己出声，按「项目开了 smartDuck + hc-console-ui 本地麦克风（store.mic.speaking）+ settings.duckLevel」算。
 */
export function videoDuckFactor(): number {
  const it = store.plan.items[store.ui.itemIndex] as Record<string, unknown> | undefined
  if (!it?.smartDuck) return 1
  if (displayIsOpen()) return 1
  if (store.mic.available === false || !store.mic.speaking) return 1
  const raw = Number(store.settings?.duckLevel)
  const pct = Number.isFinite(raw) ? Math.max(0, Math.min(70, Math.round(raw))) : 10
  return pct / 100
}

/** T04：投影当前页是否已冻结/锁定（真源 = core state.display.frozen）。 */
export function displayIsFrozen(): boolean {
  return store.ui.display?.frozen === true
}

export type DisplayFreezeResult = 'need_open' | 'frozen' | 'unfrozen' | 'failed'

/** T04：冻结/解冻投影当前页——只锁 core 投影输出光标，不暂停内容/不影响后台编辑。 */
export async function toggleDisplayFreeze(): Promise<DisplayFreezeResult> {
  if (store.mock) return 'failed'
  let open = displayIsOpen()
  let cur = displayIsFrozen()
  try {
    const st = await cmd<{ open?: boolean; frozen?: boolean }>(CMD.displayStatus)
    if (st && typeof st === 'object') {
      if (typeof st.open === 'boolean') open = st.open
      if (typeof st.frozen === 'boolean') cur = st.frozen
    }
  } catch {
    /* 状态查询失败退回本地 state */
  }
  if (!open) return 'need_open'
  const want = !cur
  try {
    const r = await cmd<{ frozen?: boolean }>(CMD.displayFreeze, { frozen: want })
    const next = typeof r?.frozen === 'boolean' ? r.frozen : want
    if (store.ui.display) store.ui.display.frozen = next
    return next ? 'frozen' : 'unfrozen'
  } catch {
    return 'failed'
  }
}

/** 切屏开关（6.3 toggleSplit/exitSplit）：左边 1:4 投影导航，右边完整编辑界面照常。 */
export function toggleSplit(): void {
  const on = !store.splitMode
  store.splitMode = on
  document.body.classList.toggle('split', on)
  // W9b-2：右栏宽/停靠由 RightDock 的 watch(splitMode) → sizeDockPreview(285|600) 统一管（含 --dockW 与 floatRect 落盘）
  if (on) {
    store.splitLive = { item: store.ui.itemIndex, page: store.ui.pageIndex }
    showToast(displayIsOpen()
      ? '已切屏：左边只控投影，右边独立编辑；改完点「切回直播」恢复原界面'
      : '已切屏：投影没开也能用，右边照常编辑；打开投影后左边选中页会自动同步')
    return
  }
  // 退出切屏：清掉独立投影光标（display.show 不带 item）→ 投影回到跟随编辑光标
  if (!store.mock) void run(CMD.displayShow, {})
  showToast('已切回直播：投影跟随当前编辑页')
}

/** 切屏左栏点节目/页码：只切投影（display.show 独立光标），不动右边编辑光标（6.3 pushProjection）。 */
export async function splitShow(item: number, page: number): Promise<void> {
  store.splitLive.item = item
  store.splitLive.page = page
  if (!displayIsOpen() || store.mock) return
  if (!(await run(CMD.displayShow, { item, page }))) return
}

/** 打开场次（首页卡片 / 继续）：core 返回后先应用新快照再切主界面，避免旧场标题闪现。 */
export async function openSession(id: string): Promise<void> {
  if (store.mock) {
    store.currentSession = id
    store.screen = 'main'
    return
  }
  await cmd(CMD.sessionOpen, { id })
  try {
    const snap = await cmd<Snapshot>(CMD.snapshot)
    if (snap && typeof snap === 'object') applyPush({ kind: 'snapshot', data: snap })
  } catch {
    // 拿不到新快照时，绝不把上一场的旧名带进主界面；先回退占位，等后续 push 修正
    store.plan = { ...store.plan, name: '' }
  }
  store.screen = 'main'
}

/** 回首页（← 按钮）：刷新场次列表。 */
export async function backHome(): Promise<void> {
  store.screen = 'home'
  if (!store.mock) {
    try {
      const s = await cmd<SessionsPayload>(CMD.sessionsList)
      applyPush({ kind: 'sessions', data: s })
    } catch {
      /* 桥线程连接后会推 sessions，可忽略 */
    }
  }
}

// ---------- W7：导出 / 导入（tauri-plugin-dialog 原生文件框 + core session.exportPect / exportPptx / importPect / importPC） ----------

export async function reloadSessions(): Promise<void> {
  if (store.mock) return
  try {
    const s = await cmd<SessionsPayload>(CMD.sessionsList)
    applyPush({ kind: 'sessions', data: s })
  } catch {
    /* 变更后 core 也会推 sessions */
  }
}
function baseNameOf(fp: string): string {
  const parts = String(fp || '').split(/[\\/]/)
  return parts[parts.length - 1] || String(fp || '')
}
function mbText(bytes: number): string {
  const n = Number(bytes) || 0
  return n >= 10485760 ? (n / 1048576).toFixed(0) + 'MB' : (n / 1048576).toFixed(1) + 'MB'
}

// P2-2：导入/导出进度条（首尾兜底 + core TransferProgress 中途推送）
let transferJobSeq = 0
let transferHideTimer: ReturnType<typeof setTimeout> | null = null
function beginTransfer(dir: 'export' | 'import', msg: string): number {
  const job = ++transferJobSeq
  if (transferHideTimer) { clearTimeout(transferHideTimer); transferHideTimer = null }
  store.transferPb.active = true
  store.transferPb.dir = dir
  store.transferPb.pct = 2
  store.transferPb.msg = msg
  store.transferPb.phase = 'running'
  return job
}
function finishTransfer(job: number, ok: boolean, errMsg = ''): void {
  if (job !== transferJobSeq) return
  const pb = store.transferPb
  if (ok) {
    pb.pct = 100
    pb.phase = 'done'
    pb.msg = pb.dir === 'import' ? '导入完成' : '导出完成'
  } else {
    pb.phase = 'error'
    pb.msg = errMsg || (pb.dir === 'import' ? '导入失败' : '导出失败')
  }
  pb.active = true
  if (transferHideTimer) clearTimeout(transferHideTimer)
  const seq = transferJobSeq
  transferHideTimer = setTimeout(() => {
    if (seq !== transferJobSeq) return
    store.transferPb.active = false
    store.transferPb.phase = 'idle'
    transferHideTimer = null
  }, ok ? 1400 : 3200)
}

/**
 * 导出场次包（P1-8：保存框支持 .HC / .pcast / .pect / .json 无素材节目单 / .7z）：
 * 按用户保存的扩展名分发：.HC/.7z → 7z 容器（含 6.3 `pc-console-pect` index，6.3 可直接读回）；
 * .pcast → 新版工程包；.pect → 旧版工程包；.json → 6.3 同形状 `{app,kind:'plan',name,plan}`（无素材）。
 */
export async function exportSessionPack(): Promise<void> {
  if (store.mock) { wip('导出场次包（mock）'); return }
  const base = store.plan.name || store.ui.name || '场次'
  let dest: string | null
  try {
    dest = await saveDialog({
      title: '导出场次包 / 节目单（按后缀选格式）',
      defaultPath: `${base}.HC`,
      filters: [
        { name: 'HC 场次包 (.HC · 6.3 可直接读回)', extensions: ['HC', 'hc'] },
        { name: '新版工程包 (.pcast)', extensions: ['pcast'] },
        { name: '旧版工程包 (.pect)', extensions: ['pect'] },
        { name: '节目单 JSON（无素材）(.json)', extensions: ['json'] },
        { name: '7-Zip 场次包 (.7z)', extensions: ['7z'] },
      ],
    })
  } catch (e) {
    showToast('打开保存框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  if (!dest) return
  let ext = (dest.match(/\.([A-Za-z0-9]+)$/)?.[1] || '').toLowerCase()
  if (!ext) {
    dest += '.HC'
    ext = 'hc'
  }
  let command: string = CMD.sessionExportHc
  let label = '场次包'
  if (ext === 'json') { command = CMD.sessionExportJson; label = '节目单 JSON' }
  else if (ext === 'pcast') { command = CMD.sessionExportPcast; label = '新版工程包' }
  else if (ext === 'pect') { command = CMD.sessionExportPectOld; label = '旧版工程包' }
  else if (ext === 'hc' || ext === '7z') { command = CMD.sessionExportHc; label = ext === 'hc' ? 'HC 场次包' : '7-Zip 场次包' }
  else {
    showToast(`不支持的导出格式 .${ext}（可用：.HC / .pcast / .pect / .json / .7z）`, 'error')
    return
  }
  const job = beginTransfer('export', `正在导出${label}…`)
  try {
    const r = await cmd<{ ok?: boolean; path?: string; bytes?: number; media?: number; missing?: number }>(command, { path: dest })
    finishTransfer(job, true)
    let msg = `已导出${label}：${baseNameOf(r?.path || dest)}（${mbText(r?.bytes ?? 0)}）`
    if (r?.media) msg += `，含素材 ${r.media} 个`
    if (r?.missing) msg += `，缺 ${r?.missing} 个素材`
    showToast(msg, r?.missing ? 'warn' : 'info')
  } catch (e) {
    const em = String((e as Error)?.message ?? e)
    finishTransfer(job, false, '导出失败：' + em)
    showToast('导出失败：' + em, 'error')
  }
}

/** 导出 PPT（.pptx，每页一张 16:9 幻灯片）：原生保存框 → core session.exportPptx {path}。 */
export async function exportSessionPptx(): Promise<void> {
  if (store.mock) { wip('导出PPT（mock）'); return }
  const def = `${store.plan.name || store.ui.name || '场次'}.pptx`
  let dest: string | null
  try {
    dest = await saveDialog({ title: '导出 PPT', defaultPath: def, filters: [{ name: 'PowerPoint 演示文稿', extensions: ['pptx'] }] })
  } catch (e) {
    showToast('打开保存框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  if (!dest) return
  const job = beginTransfer('export', '正在导出 PPT…')
  try {
    const r = await cmd<{ ok?: boolean; path?: string; bytes?: number }>(CMD.sessionExportPptx, { path: dest })
    finishTransfer(job, true)
    showToast(`已导出 PPT：${baseNameOf(r?.path || dest)}（${mbText(r?.bytes ?? 0)}）`, 'info')
  } catch (e) {
    const em = String((e as Error)?.message ?? e)
    finishTransfer(job, false, '导出 PPT 失败：' + em)
    showToast('导出 PPT 失败：' + em, 'error')
  }
}

// ---------- W7c：「转移」菜单（顶栏 + 首页共用：导出与导入合并成一个入口） ----------
// 项：导入 / 导出 / 导出新版工程包 / 导出旧版工程包 / 导出ppt / 导出便携包

export const transferMenu = reactive({ on: false, x: 0, y: 0 })

/** 点「转移 ▾」：按按钮位置弹出（右边缘超出窗口时往左收）。 */
export function openTransferMenu(e?: MouseEvent): void {
  const el = (e?.currentTarget as HTMLElement | null) ?? null
  const r = el?.getBoundingClientRect()
  let x = r ? Math.round(r.left) : 80
  const y = r ? Math.round(r.bottom + 6) : 80
  if (typeof window !== 'undefined') x = Math.min(x, Math.max(8, window.innerWidth - 360))
  transferMenu.x = x
  transferMenu.y = y
  transferMenu.on = true
}
export function closeTransferMenu(): void {
  transferMenu.on = false
}

async function exportWithDialog(o: {
  title: string
  defName: string
  filterName: string
  exts: string[]
  command: string
  okPrefix: string
}): Promise<void> {
  if (store.mock) { wip(o.title + '（mock）'); return }
  let dest: string | null
  try {
    dest = await saveDialog({ title: o.title, defaultPath: o.defName, filters: [{ name: o.filterName, extensions: o.exts }] })
  } catch (e) {
    showToast('打开保存框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  if (!dest) return
  const job = beginTransfer('export', `正在导出 ${o.defName}…`)
  try {
    const r = await cmd<{ ok?: boolean; path?: string; bytes?: number; media?: number; missing?: number; webview2?: boolean }>(o.command, { path: dest })
    finishTransfer(job, true)
    let msg = `${o.okPrefix}：${baseNameOf(r?.path || dest)}（${mbText(r?.bytes ?? 0)}）`
    if (r?.media) msg += `，含素材 ${r.media} 个`
    if (r?.missing) msg += `，缺 ${r.missing} 个素材`
    if (r?.webview2 === false) msg += '（未带 WebView2 安装包）'
    showToast(msg, r?.missing ? 'warn' : 'info')
  } catch (e) {
    const em = String((e as Error)?.message ?? e)
    finishTransfer(job, false, `${o.okPrefix}失败：` + em)
    showToast(`${o.okPrefix}失败：` + em, 'error')
  }
}

/** 导出新版工程包：.pcast（project.json + media/<kind>/<hash> + sidecar）。 */
export async function exportSessionPcast(): Promise<void> {
  await exportWithDialog({
    title: '导出新版工程包（.pcast）',
    defName: `${store.plan.name || store.ui.name || '场次'}.pcast`,
    filterName: '新版工程包 (.pcast)',
    exts: ['pcast'],
    command: CMD.sessionExportPcast,
    okPrefix: '已导出新版工程包',
  })
}

/** 导出旧版工程包：.pect（index + media/NNNN_原名 平铺）。 */
export async function exportSessionPectOld(): Promise<void> {
  await exportWithDialog({
    title: '导出旧版工程包（.pect）',
    defName: `${store.plan.name || store.ui.name || '场次'}.pect`,
    filterName: '旧版场次包 (.pect)',
    exts: ['pect'],
    command: CMD.sessionExportPectOld,
    okPrefix: '已导出旧版工程包',
  })
}

/** 导出便携包：软件 8 exe + content + assets + 自带场次（素材改相对路径）+ WebView2 安装包（zip）。 */
export async function exportSessionPortable(): Promise<void> {
  await exportWithDialog({
    title: '导出便携包（软件 + 自带场次 + WebView2 安装包 .zip）',
    defName: `HC投影控制台便携包-v1.1.zip`,
    filterName: '便携包 (.zip)',
    exts: ['zip'],
    command: CMD.sessionExportPortable,
    okPrefix: '已导出便携包',
  })
}

/** P1-8：「转移」导入目标（6.3 importMenu 两按钮）：append=接到当前节目单末尾，new=存成新场次卡片。 */
export type ImportMode = 'append' | 'new'
export const transferState = reactive<{ importMode: ImportMode; importPick: boolean }>({ importMode: 'new', importPick: false })
export const IMPORT_EXTS = ['HC', 'hc', 'pcast', 'pect', 'rar', '7z', 'json']

/** 导入目标是否可追加：当前有场次且有正在编辑的节目单内容（6.3 appendOK 同口径）。 */
export function canAppendImport(): boolean {
  return !!normalizeCurrentSession(store.ui.currentSession) && (store.plan?.items?.length ?? 0) > 0
}

/** 按路径导入（打开框选择 / 拖放共用）：按后缀选 session.importPC(.json) 或 importPect(.HC/.pcast/.pect/.rar/.7z)。 */
export async function importSessionFilePath(fp: string, mode: ImportMode = 'new'): Promise<boolean> {
  if (store.mock) { wip('导入场次包（mock）'); return false }
  const isJson = /\.json$/i.test(fp)
  const append = mode === 'append' && canAppendImport()
  const args: Record<string, unknown> = { path: fp }
  if (append) args.append = true
  const job = beginTransfer('import', `正在导入 ${baseNameOf(fp)}…`)
  try {
    const r = await cmd<{ ok?: boolean; id?: string; name?: string; merged?: boolean; appended?: number; total?: number; files?: number; extracted?: number }>(
      isJson ? CMD.sessionImportPC : CMD.sessionImportPect,
      args,
    )
    finishTransfer(job, true)
    if (r?.merged) {
      showToast(`已追加 ${r.appended ?? 0} 项到当前节目单末尾（共 ${r.total ?? 0} 项）` + (r?.extracted ? `，解出 ${r.extracted} 个素材` : ''), 'info')
      try {
        const snap = await cmd<Snapshot>(CMD.snapshot)
        if (snap && typeof snap === 'object') applyPush({ kind: 'snapshot', data: snap })
      } catch { /* push 会补 */ }
    } else {
      showToast(`已导入场次：${r?.name || baseNameOf(fp)}` + (r?.extracted ? `（解出 ${r.extracted} 个素材）` : ''), 'info')
    }
    await reloadSessions()
    return true
  } catch (e) {
    const em = String((e as Error)?.message ?? e)
    finishTransfer(job, false, '导入失败：' + em)
    showToast('导入失败：' + em, 'error')
    return false
  }
}

/** 导入场次包（.pect/.pcast/.HC/.rar/.7z）或节目单 JSON（.json）：打开框 → 导入（按 mode 追加/新建）。 */
export async function importSessionPack(mode: ImportMode = 'new'): Promise<void> {
  if (store.mock) { wip('导入场次包（mock）'); return }
  let picked: string | string[] | null
  try {
    picked = await openDialog({
      title: mode === 'append' ? '导入：接到当前节目单末尾' : '导入：存成新场次卡片',
      multiple: false,
      directory: false,
      filters: [
        { name: '场次包 / 节目单', extensions: IMPORT_EXTS },
        { name: '全部文件', extensions: ['*'] },
      ],
    })
  } catch (e) {
    showToast('打开文件框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  const fp = Array.isArray(picked) ? picked[0] : picked
  if (!fp) return
  await importSessionFilePath(String(fp), mode)
}

/**
 * P1-8：窗口拖放导入（App.vue 全局 drop 调用）——文件系统路径可用则直接用；
 * 否则（WebView2 HTML5 File 无 path）读字节 → write_temp_import 落临时文件 → 同一导入链路。
 * 使用 transferState.importMode（导入菜单里最近一次选择，默认 new）。
 */
export async function importSessionDroppedFile(file: File, mode?: ImportMode): Promise<boolean> {
  const name = String(file?.name || '')
  const ext = (name.match(/\.([A-Za-z0-9]+)$/)?.[1] || '').toLowerCase()
  if (!IMPORT_EXTS.map((e) => e.toLowerCase()).includes(ext)) {
    showToast(`不支持拖入 .${ext || '未知'} 文件（支持 .HC/.pcast/.pect/.rar/.7z/.json）`, 'info')
    return false
  }
  if (store.mock) { wip('拖放导入（mock）'); return false }
  const useMode = mode ?? transferState.importMode
  let fp = String((file as unknown as { path?: string }).path || '')
  if (!fp) {
    try {
      const buf = new Uint8Array(await file.arrayBuffer())
      const r = await invoke<{ ok?: boolean; path?: string }>('write_temp_import', { data: Array.from(buf), name })
      fp = String(r?.path || '')
    } catch (e) {
      showToast('拖入文件读取失败：' + String((e as Error)?.message ?? e), 'error')
      return false
    }
  }
  if (!fp) {
    showToast('拿不到拖入文件路径，请用「转移 → 导入」选择文件', 'error')
    return false
  }
  return importSessionFilePath(fp, useMode)
}

/** P1-6：倒计时节目点击预览 → 从原秒数重新计时（core 记运行态 cdStart，预览/投影同一份 doc 同步倒计）。 */
export async function resetCountdown(item: number): Promise<boolean> {
  if (store.mock) { showToast('已重新计时', 'info'); return true }
  const it = store.plan.items[item]
  const secs = Number((it as unknown as { secs?: unknown })?.secs ?? 0) || 0
  const ok = await run(CMD.itemCdReset, { item, startMs: Date.now() })
  if (ok) showToast(`已从 ${Math.round(secs)} 秒重新开始计时`, 'info')
  return ok
}

// ---------- W5d：收件箱（6.3 14-tail-p3.js initInbox：3s 轮询 + 新投递提示音 + 两处角标） ----------

let inboxLastUnread = -1
let inboxTimer: number | undefined

/** 新投递提示音（6.3 beep：880Hz 正弦 0.18s；无声卡/被策略拦时静默）。 */
function inboxBeep(): void {
  try {
    const AC = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
    if (!AC) return
    const ctx = new AC()
    const osc = ctx.createOscillator()
    const gain = ctx.createGain()
    osc.type = 'sine'
    osc.frequency.value = 880
    gain.gain.value = 0.08
    osc.connect(gain)
    gain.connect(ctx.destination)
    osc.start()
    osc.stop(ctx.currentTime + 0.18)
    window.setTimeout(() => { try { ctx.close() } catch { /* ignore */ } }, 400)
  } catch { /* ignore */ }
}

/** 拉收件箱（inbox.list）：更新 store.inbox；silent=false 且未读数变多 → 提示音（6.3 refresh）。 */
export async function refreshInbox(silent = true): Promise<void> {
  if (store.mock) return
  try {
    const d = await cmd<{ items?: InboxItem[]; unread?: number }>(CMD.inboxList)
    if (!d) return
    const unread = Number(d.unread ?? 0)
    if (inboxLastUnread >= 0 && unread > inboxLastUnread && !silent) inboxBeep()
    inboxLastUnread = unread
    store.inbox = { items: Array.isArray(d.items) ? d.items : [], unread }
  } catch {
    /* 收件箱拉不到不影响其它功能 */
  }
}

/** 启动轮询（6.3：首次 2s 后静默拉一次，之后每 3s 拉一次，未读变多会响）。 */
export function startInboxPolling(): void {
  if (store.mock || inboxTimer) return
  window.setTimeout(() => void refreshInbox(true), 2000)
  inboxTimer = window.setInterval(() => void refreshInbox(false), 3000)
}

/** 打开收件箱（顶栏「收件箱」/首页「收件箱」）。 */
export function openInbox(): void {
  store.panel = 'inbox'
  void refreshInbox(true)
}

/** 打开手机入口（首页「手机」→ HpDlg：6 条角色短链 + 二维码，6.3 15-phone.js）。 */
export function openHp(): void {
  store.panel = 'hp'
}

/** 收下 / 忽略（inbox.accept / inbox.dismiss）：成功后可带 note 提示（PPT 之类不进节目单）。 */
export async function inboxAct(id: string, what: 'accept' | 'dismiss'): Promise<void> {
  if (store.mock) return
  try {
    const r = await cmd<{ ok?: boolean; note?: string; error?: string }>(
      what === 'accept' ? CMD.inboxAccept : CMD.inboxDismiss,
      { id },
    )
    if (r && r.ok === false && r.error) showToast(r.error, 'info')
    if (r && r.note) showToast(r.note, 'info')
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
  await refreshInbox(true)
}

/** 收件箱右键「删除」：删条目，同时删掉电脑上接收的文件（core-svc inbox.delete）。 */
export async function inboxDelete(id: string): Promise<void> {
  if (store.mock) return
  try {
    const r = await cmd<{ ok?: boolean; deleted?: string[]; error?: string }>(CMD.inboxDelete, { id })
    const n = Array.isArray(r?.deleted) ? r!.deleted!.length : 0
    showToast(n > 0 ? `已删除，同时删除电脑上的接收文件（${n} 个）` : '已从收件箱删除', 'info')
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
  await refreshInbox(true)
}

/** 清空收件箱：清空所有条目，同时删除电脑上所有对应的接收文件（core-svc inbox.clear）。 */
export async function inboxClear(): Promise<void> {
  if (store.mock) return
  try {
    const r = await cmd<{ ok?: boolean; removed?: number; deleted?: string[]; error?: string }>(CMD.inboxClear, {})
    const removed = Number(r?.removed ?? 0)
    const n = Array.isArray(r?.deleted) ? r!.deleted!.length : 0
    showToast(removed > 0 ? `已清空收件箱（${removed} 条），删除电脑上的接收文件 ${n} 个` : '收件箱已经是空的', 'info')
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
  await refreshInbox(true)
}

// ---------- W9b：6.3 对等补齐（P0）：添加视频/音乐、用途 tags、字体包 ----------

/** 添加视频节目（6.3 addVideoItem → item.addVideo：名字 + 文件路径；core 追加到末尾并切过去）。 */
export async function addVideoItem(path: string, name?: string): Promise<boolean> {
  const nm = name || baseNameOf(path)
  const ok = await run(CMD.itemAddVideo, { name: nm, src: path })
  if (ok) showToast(`已添加视频：${nm}`, 'info')
  return ok
}

/** 顶栏「播放视频」：原生打开框选本地视频 → item.addVideo（6.3 tVideo 左键）。 */
export async function pickAndAddVideo(): Promise<void> {
  if (store.mock) return
  let picked: string | string[] | null
  try {
    picked = await openDialog({ multiple: false, title: '选择视频', filters: [{ name: '视频', extensions: ['mp4', 'webm', 'mov', 'm4v', 'mkv'] }] })
  } catch (e) {
    showToast('打开文件框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  const fp = Array.isArray(picked) ? picked[0] : picked
  if (fp) await addVideoItem(fp)
}

/** 音乐坞「选本地」：原生打开框选一个音频 → 直接作为背景音乐播放（6.3 chooseMusic）。 */
export async function pickAndPlayBgm(): Promise<void> {
  if (store.mock) return
  let picked: string | string[] | null
  try {
    picked = await openDialog({ multiple: false, title: '选择音乐', filters: [{ name: '音频', extensions: ['mp3', 'm4a', 'aac', 'wav', 'flac', 'ogg'] }] })
  } catch (e) {
    showToast('打开文件框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  const fp = Array.isArray(picked) ? picked[0] : picked
  if (!fp) return
  if (await mediaCmd('play', { path: fp })) showToast(`▶ 背景音乐：${baseNameOf(fp)}`, 'info')
}

/** 从内置音乐列表删掉第 index 首（W9b：plan.musicDel → core 删后重排 order；正在播这首则一并停）。 */
export async function removeMusicAt(index: number): Promise<void> {
  const m = (store.ui.musicList ?? [])[index]
  if (!m) return
  const bgm = store.ui.media?.bgm
  const sameSrc = (a?: string | null, b?: string | null): boolean =>
    !!a && !!b && a.replace(/\\/g, '/').toLowerCase() === b.replace(/\\/g, '/').toLowerCase()
  const playingThis = !!bgm?.playing && (sameSrc(bgm.path, m.src) || (!!bgm.title && bgm.title === m.title))
  if (!(await run(CMD.planMusicDel, { index }))) return
  if (playingThis) await mediaCmd('stop')
  await refreshState()
  showToast(`已从音乐列表删除：${m.title || '音乐'}`, 'info')
}

// ---------- W9c（A5/A2）：在线链接对话框（#hMusicDlg）/ 常用本地记录对话框（#hLocalDlg）/ 添加在线·本地音乐/视频 ----------

/** 打开「添加在线音乐 / 添加在线视频」对话框（6.3 openLinkDialog）。 */
export function openOnlineLinkDialog(kind: MediaKind): void {
  store.linkDlg = { kind: kind === 'video' ? 'video' : 'music' }
}
export function closeOnlineLinkDialog(): void {
  store.linkDlg = null
}
/** 打开「添加本地音乐 / 添加本地视频」对话框（6.3 openLocalMediaDialog）。 */
export function openLocalMediaDialog(kind: MediaKind): void {
  store.localDlg = { kind: kind === 'video' ? 'video' : 'music' }
}
export function closeLocalMediaDialog(): void {
  store.localDlg = null
}

/** 6.3 addOnlineMusic：先探活 → 已在列表 → 播那首；否则 plan.musicAdd {title,src,online:true} → 播。 */
export async function addOnlineMusic(raw: string, title: string): Promise<boolean> {
  const src = String(raw || '').trim()
  if (!/^https?:\/\//i.test(src)) {
    showToast('只支持 http/https 音乐链接', 'info')
    return false
  }
  const list = store.ui.musicList ?? []
  const norm = (s: unknown): string => String(s ?? '').trim().toLowerCase()
  const dup = list.findIndex((m) => norm(m.src) === norm(src))
  const t = String(title || '').trim() || onlineMusicTitle(src)
  if (dup < 0) {
    const pr = await probeMediaUrl(src)
    if (!pr.ok) {
      showToast(`在线音乐无法播放：${pr.error || '链接不可达'}，未添加`, 'error')
      return false
    }
  }
  if (dup >= 0) {
    await playBgm(list[dup])
    showToast('这首已经在音乐列表里：' + (list[dup].title || t), 'info')
    return true
  }
  if (await run(CMD.planMusicAdd, { title: t, src, online: true })) {
    await refreshState()
    const ok = await mediaCmd('play', { path: src })
    if (!ok) {
      showToast(`已加入音乐列表，但播放失败：${t}`, 'error')
      return false
    }
    showToast('已添加在线音乐：' + t, 'info')
    return true
  }
  return false
}

/** 6.3 addOnlineVideo：先探活 → item.addVideo {name, src, online:true}（插到节目单并切过去）。 */
export async function addOnlineVideo(raw: string, title: string): Promise<boolean> {
  const src = String(raw || '').trim()
  if (!/^https?:\/\//i.test(src)) {
    showToast('只支持 http/https 视频链接', 'info')
    return false
  }
  const name = String(title || '').trim() || onlineVideoTitle(src)
  const pr = await probeMediaUrl(src)
  if (!pr.ok) {
    showToast(`在线视频无法播放：${pr.error || '链接不可达'}，未添加`, 'error')
    return false
  }
  if (await run(CMD.itemAddVideo, { name, src, online: true })) {
    showToast('已添加在线视频：' + name, 'info')
    return true
  }
  return false
}

/** 6.3 addLocalMusic：已在列表 → 播/提示；否则 plan.musicAdd → 播放（noShow 只加入不播）。 */
export async function addLocalMusic(path: string, name: string, noShow = false): Promise<void> {
  const src = String(path || '')
  if (!src) {
    showToast('读不到这个音乐文件的路径', 'info')
    return
  }
  const list = store.ui.musicList ?? []
  const norm = (s: unknown): string => String(s ?? '').replace(/\\/g, '/').toLowerCase()
  const dup = list.findIndex((m) => norm(m.src) === norm(src))
  const title = String(name || baseNameOf(src)).replace(/\.[^.]+$/, '')
  if (dup >= 0) {
    if (!noShow) await playBgm(list[dup])
    showToast('这首已经在音乐列表里：' + (list[dup].title || title), 'info')
    return
  }
  if (await run(CMD.planMusicAdd, { title, src })) {
    await refreshState()
    if (noShow) {
      showToast('已加入音乐列表（未播放）：' + title, 'info')
      return
    }
    await mediaCmd('play', { path: src })
    showToast('已添加到音乐列表：' + title, 'info')
  }
}

/** 字体库「下载整套字体包」：原生保存框 → fonts.savePack {dest}（zip，含 _fonts_meta.json）。 */
export async function exportFontPack(): Promise<void> {
  await exportWithDialog({
    title: '下载整套字体包',
    defName: 'HC投影控制台-字体包.zip',
    filterName: '字体包 (.zip)',
    exts: ['zip'],
    command: CMD.fontsSavePack,
    okPrefix: '已导出字体包',
  })
}

// ---------- W9b-2（A3）：顶栏「诗歌本」右键 → 剪贴板加歌（6.3 openSongClipMenu / addSongFromClipboard / commitClipSong） ----------
/** 落歌：歌库已有同名 → 用歌库版；否则存「我的歌库」并插到当前节目后面（core-svc ocr.addSong 一条搞定）。 */
async function addClipSong(name: string, sections: ClipSection[]): Promise<boolean> {
  if (!sections.length) {
    showToast('没有分出一段歌词', 'info')
    return false
  }
  try {
    const r = await cmd<{ usedExisting?: boolean }>(CMD.ocrAddSong, { name, sections })
    showToast(r?.usedExisting ? `歌库已有「${name}」，按歌库添加` : `已加进节目单，同时存进「我的歌库」：${name}`, 'info')
    return true
  } catch (e) {
    showToast('加歌失败：' + String((e as Error)?.message ?? e).slice(0, 90), 'error')
    return false
  }
}

/** 剪贴板纯文字歌词：去「第一行=歌名」→ sectionsFromText → ocr.addSong（6.3 commitClipSong(isOcr=false)）。 */
export async function commitClipSong(name: string, text: string): Promise<boolean> {
  const clean = String(text || '').replace(/\r/g, '').trim()
  if (!clean) {
    showToast('剪贴板里没有歌词', 'info')
    return false
  }
  const title = String(name || '').trim() || '剪贴板歌曲'
  let body = clean
  const lines = body.split('\n')
  const first = lines.find((s) => s.trim())
  if (first && (first.trim() === title || first.trim() === '《' + title + '》')) {
    lines.splice(lines.indexOf(first), 1)
    body = lines.join('\n')
  }
  return addClipSong(title, sectionsFromText(body))
}

// ---------- W9d（A3）：6.3「《歌名》清单批量加」（08-library-bible-p2.js parseSongNamesFromText / looksLikeSongNameList / addSongsByNameList / #songListMissing） ----------
/** 歌名清洗（6.3 songNameCleanup）：去调号（G升A / 升B / 1=G / G调）、结尾「副歌」「chorus」、括号备注。 */
export function songNameCleanup(raw: string): string {
  let s = String(raw ?? '').replace(/[\s\u3000]+/g, ' ').trim()
  s = s.replace(/[1-7]\s*=\s*[A-Ga-g][#b]?/g, '')
  s = s.replace(/[A-Ga-g]\s*[升降]\s*[A-Ga-g][#b]?\s*调?/g, '')
  s = s.replace(/[升降]\s*[A-Ga-g][#b]?\s*调?/g, '')
  s = s.replace(/[A-Ga-g][#b]?\s*调/g, '')
  s = s.replace(/([\u4e00-\u9fff）)】」』》])\s*[A-G][#b]?\s*$/g, '$1')
  s = s.replace(/[\s·\-—~～]*(副歌部分|副歌段|副歌|chorus)\s*$/gi, '')
  s = s.replace(/[\s·\-—~～]*(升调|降调|转调|升key|降key)\s*$/gi, '')
  s = s.replace(/[（(][^）)]*[）)]\s*$/g, '')
  return s.replace(/\s+/g, ' ').trim()
}
/** 把文本里《》《》的歌名按顺序提出来（一个书名号塞两首《A➕B》拆开；去重）。 */
export function parseSongNamesFromText(text: string): string[] {
  const out: string[] = []
  const seen = new Set<string>()
  const push = (raw: string): void => {
    const nm = songNameCleanup(raw)
    if (!nm || nm.length < 2) return
    const key = nm.replace(/\s+/g, '')
    if (seen.has(key)) return
    seen.add(key)
    out.push(nm)
  }
  const re = /[《〈]([^》〉]{1,80})[》〉]/g
  let m: RegExpExecArray | null
  while ((m = re.exec(String(text || '')))) {
    const inner = String(m[1] || '').replace(/[\s\u3000]+/g, ' ').trim()
    const parts = inner.split(/[➕＋+﹢]/).map((x) => x.trim()).filter(Boolean)
    if (parts.length > 1) {
      parts.forEach(push)
      continue
    }
    push(inner)
  }
  return out
}
/** 是「歌单」还是「一首歌的歌词」：≥2 个书名号按歌单；只有 1 个时整段很短（≤120 字、≤6 行、无歌词行）才算歌单。 */
export function looksLikeSongNameList(text: string, names?: string[]): boolean {
  const t = String(text || '').replace(/\r/g, '').trim()
  const list = names || parseSongNamesFromText(t)
  if (list.length >= 2) return true
  if (list.length === 1) {
    const lines = t.split('\n').map((x) => x.trim()).filter(Boolean)
    if (lines.length > 1 && !/^[《〈].+[》〉]\s*$/.test(lines[0] || '')) return false
    if (lines.length > 1 && lines.slice(1).some((l) => !/^[《〈].+[》〉]\s*$/.test(l) && l.length > 14)) return false
    return t.length <= 120 && lines.length <= 6
  }
  return false
}
/** 6.3 songSearchProbes：全名搜不到就缩短成前 7/6/5/4/3 字逐级探。 */
export function songSearchProbes(name: string): string[] {
  const base = songNameCleanup(name)
  const out: string[] = []
  if (base) out.push(base)
  ;[7, 6, 5, 4, 3].forEach((n) => {
    if (base.length > n) {
      const p = base.slice(0, n)
      if (out.indexOf(p) < 0) out.push(p)
    }
  })
  return out
}
function songNameNorm(s: string): string {
  return String(s || '').replace(/\s+/g, '').replace(/[《》〈〉()（）\[\]【】"'“”‘’·、，。！？；：,.!?;:/\\|~～—\-_=+*&^%$#@`]/g, '')
}
/** 歌单里的一首：歌库（含大歌库）按歌名搜 → 名字对得上/够像且带分段歌词才算找到，否则进「缺歌」。 */
async function findBySongName(nm: string): Promise<{ name: string; sections: AddSection[] } | null> {
  const want = songNameNorm(nm)
  if (!want) return null
  try {
    const list = await cmd<{ name: string; sections?: { no?: number; label?: string; lines?: string[] }[] }[]>(CMD.songsSearch, { q: nm, byName: true, withLyric: false, hant: true })
    const arr = Array.isArray(list) ? list : []
    const withSec = (s: { sections?: unknown[] }): boolean => Array.isArray(s.sections) && s.sections.length > 0
    const exact = arr.find((s) => songNameNorm(s.name) === want && withSec(s))
    const cand = exact || arr.find((s) => withSec(s) && (songNameNorm(s.name).includes(want) || want.includes(songNameNorm(s.name)) || songNameNorm(s.name).slice(0, 2) === want.slice(0, 2)))
    if (!cand) return null
    const sections = (cand.sections || []).map((sec, i) => ({ no: Number(sec.no ?? i + 1), label: String(sec.label ?? ''), lines: (sec.lines ?? []).map((l) => String(l)) }))
    return sections.length ? { name: cand.name, sections } : null
  } catch {
    return null
  }
}
/** 按歌单加歌（6.3 addSongsByNameList）：歌库有的直接加场次；没有的进「缺歌」全屏页逐首模糊搜、点一下就加。 */
export async function addSongsByNameList(names: string[]): Promise<void> {
  const found: string[] = []
  const missing: string[] = []
  for (const nm of names) {
    const hit = await findBySongName(nm)
    if (hit && (await itemAddSong(hit.name, hit.sections))) {
      found.push(hit.name)
      continue
    }
    missing.push(nm)
  }
  const msg: string[] = []
  if (found.length) msg.push('已加 ' + found.length + ' 首：' + found.join('、'))
  if (missing.length) msg.push('歌库没有：' + missing.join('、'))
  showToast(msg.join('；') || '歌单里没有歌名', found.length ? 'info' : 'warn')
  if (missing.length) store.songMissing = { found, missing }
}
/** 缺歌页：对每个缺的歌名跑模糊搜索命中（给 SongMissingDlg 用）。 */
export async function searchSongsForMissing(nm: string): Promise<{ name: string; sections?: { no?: number; label?: string; lines?: string[] }[]; sl?: boolean }[]> {
  const seen = new Set<string>()
  const out: { name: string; sections?: { no?: number; label?: string; lines?: string[] }[]; sl?: boolean }[] = []
  for (const probe of songSearchProbes(nm)) {
    try {
      const list = await cmd<{ name: string; sections?: { no?: number; label?: string; lines?: string[] }[]; sl?: boolean }[]>(CMD.songsSearch, { q: probe, byName: true, withLyric: false, hant: true })
      for (const s of Array.isArray(list) ? list : []) {
        if (!s?.name || seen.has(s.name)) continue
        seen.add(s.name)
        out.push(s)
      }
    } catch {
      /* 探一个失败继续 */
    }
    if (out.length >= 12) break
  }
  return out.slice(0, 30)
}

/** 「复制歌词加歌」：读剪贴板文字（navigator.clipboard.readText；首行不是歌名就弹框问名字）。 */
export async function clipTextAddSong(): Promise<void> {
  let text = ''
  // V1-5②：桌面版走宿主 clipboard_read_text（WebView2 的 navigator.clipboard.readText 在没有
  // 可信用户激活时会挂起不返回 → 「≡ 复制歌词加歌」点了没反应）；宿主读不到再退回浏览器读法。
  try {
    if (store.mock) text = (await navigator.clipboard.readText()) || ''
    else text = (await invoke<string>('clipboard_read_text')) || ''
  } catch {
    try {
      text = (await navigator.clipboard.readText()) || ''
    } catch {
      showToast('读不到剪贴板文字（系统没给剪贴板权限）', 'error')
      return
    }
  }
  if (!text.trim()) {
    showToast('剪贴板里没有歌词文字', 'info')
    return
  }
  // W9d：像「《歌名》清单」→ 按歌单批量加（6.3：复制一段话（歌单）也能加歌）
  const names = parseSongNamesFromText(text)
  if (looksLikeSongNameList(text, names)) {
    await addSongsByNameList(names)
    return
  }
  const title = songNameFromClipText(text)
  if (title) {
    await commitClipSong(title, text)
    return
  }
  const v = await askText('歌曲名', '剪贴板歌曲', { hint: '剪贴板第一行不是歌名，这里给它起个名字' })
  if (v === null) return
  await commitClipSong(v, text)
}

/** 「歌谱图片 OCR 加歌」：读剪贴板位图（Tauri 命令 clipboard_read_image）→ hc-ocr-cli 识别 → 打开校对窗（store.ocrSong）。
 *  W9d：校对窗里可在图上拖框「手动框选一段认一段」补认（OcrSongDlg → Tauri ocr_song_crop）。 */
export async function ocrClipboardSong(): Promise<void> {
  if (store.mock) {
    showToast('歌谱图片 OCR 加歌（桌面版）', 'info')
    return
  }
  let img: { path?: string } | null = null
  try {
    img = await invoke<{ path?: string }>('clipboard_read_image')
  } catch (e) {
    showToast(String((e as Error)?.message ?? e).slice(0, 120), 'error')
    return
  }
  if (!img?.path) return
  // 6.3 口径：点「歌谱图片 OCR 加歌」立即打开全屏校对页（先 15 页空白，页面自己 200ms 后自动识别整页）
  store.ocrSong = { imagePath: img.path, title: '', text: '' }
  store.panel = 'ocrSong'
}

/** OCR 校对窗「添加到节目单」：按空行分段（sectionsFromText）→ ocr.addSong → 关窗（6.3 commitClipSong(isOcr=true)）。 */
export async function commitOcrSong(name: string, text: string): Promise<boolean> {
  const title = String(name || '').trim() || '歌谱歌曲'
  const body = String(text || '').replace(/\r/g, '').trim()
  if (!body) {
    showToast('校对窗里还没有歌词', 'info')
    return false
  }
  return addClipSong(title, sectionsFromText(body))
}

/**
 * P1-3：OCR 校对窗「按歌加入」（逐页校对完整版）——pages 每项是一页的歌词（行间 \n）；
 * 每个非空页 = 一段（分页与校对左栏一致，空页不生成空段）；标题空取「歌谱歌曲」。
 */
export async function commitOcrSongPages(name: string, pages: string[]): Promise<boolean> {
  const title = String(name || '').trim() || '歌谱歌曲'
  const sections: ClipSection[] = []
  for (const raw of pages || []) {
    const lines = String(raw || '')
      .replace(/\r/g, '')
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean)
    if (lines.length) sections.push({ label: '', no: sections.length + 1, lines })
  }
  if (!sections.length) {
    showToast('校对窗里还没有歌词', 'info')
    return false
  }
  return addClipSong(title, sections)
}

/**
 * 6.3 OCR 校对页「按这些歌词加歌」：每行带 label（副歌/主歌2，可空）→ ocr.addSong（歌库已有同名用歌库版）。
 */
export async function commitOcrSongSections(name: string, sections: { label?: string; lines?: string[] }[]): Promise<boolean> {
  const title = String(name || '').trim() || '歌谱歌曲'
  const out: ClipSection[] = []
  for (const s of sections || []) {
    const lines = (s.lines || []).map((x) => String(x || '').trim()).filter(Boolean)
    if (!lines.length) continue
    const label = String(s.label || '').trim()
    out.push({ label, no: out.length < 9 ? out.length + 1 : null, lines })
  }
  if (!out.length) {
    showToast('左边还没有歌词：点「一键逐行识别」，或在右边框一段', 'info')
    return false
  }
  return addClipSong(title, out)
}

/** Tauri 启动：订阅 core://push，并主动首拉一次（桥线程连上后也会主动推，双保险）。 */
export async function initBridge(): Promise<void> {
  await onPush((m) => applyPush(m))
  try {
    applyPush({ kind: 'sessions', data: await cmd<SessionsPayload>(CMD.sessionsList) })
  } catch {
    /* 尚未连上：连接成功后桥线程会推 */
  }
  try {
    const st = await cmd<UiState>(CMD.state)
    if (st && typeof st === 'object') applyPush({ kind: 'state', data: st })
  } catch {
    /* 同上 */
  }
  try {
    const snap = await cmd<Snapshot>(CMD.snapshot)
    if (snap && typeof snap === 'object') applyPush({ kind: 'snapshot', data: snap })
  } catch {
    /* 同上 */
  }
  void refreshTemplates()
  startInboxPolling()
}