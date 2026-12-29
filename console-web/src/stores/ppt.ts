// W7b PPT 演示坞（6.3 11-media-ppt-links-p1.js 231–398 口径）：用本机 WPS 演示 / PowerPoint 原生放映，控制翻页。
// 宿主 = Tauri 命令 ppt_displays / ppt_start / ppt_cmd（apps/hc-console-ui/src/ppt.rs → tools/ppt_server.ps1）。
import { reactive } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { refreshInbox, showToast } from './console'
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import { PptStageGuard } from '../lib/pptStageGuard'

/** PPT 放映期间让投影舞台窗口退到 PPT 下方并停舞台媒体；编辑页面/切换场次只更新后台快照，互不影响。 */
const stageGuard = new PptStageGuard()

async function applyStageHold(playing: boolean): Promise<void> {
  const effect = stageGuard.syncPlaying(playing)
  if (!effect) return
  const fallback = effect === 'hold' ? false : true
  try {
    await cmd(CMD.displayCmd, { action: effect === 'hold' ? 'ppt-hold' : 'ppt-resume' })
  } catch {
    // core/显示进程忙时回滚本地状态，由 900ms 轮询下一拍重试
    stageGuard.rollback(fallback)
  }
}

export interface PptDisplay {
  index: number
  label?: string
  primary?: boolean
  width?: number
  height?: number
}

const PPT_LAST_KEY = 'pptLastFile'

/** 当前「临时放映（不保存）」对应的收件箱条目 id；结束/停播后清条目并删本地副本。 */
let tempInboxId: string | null = null

/** 临时放映结束：通知 core 删本地副本并移除收件条目，再刷新收件箱（失败不阻断放映）。 */
async function endTempInbox(): Promise<void> {
  const id = tempInboxId
  tempInboxId = null
  if (!id) return
  try {
    await cmd(CMD.inboxTempEnd, { id })
  } catch {
    /* 清理失败静默，不影响放映 */
  }
  void refreshInbox(true)
}

export const ppt = reactive({
  dockOn: false,
  path: '',
  name: '',
  provider: '',
  playing: false,
  busy: false,
  error: '',
  runState: 0,
  total: 0,
  pos: 0,
  displays: [] as PptDisplay[],
  screen: '',
})

function loadPptLast(): void {
  try {
    const s = JSON.parse(localStorage.getItem(PPT_LAST_KEY) || 'null') as { path?: string; name?: string } | null
    if (s && s.path) {
      ppt.path = String(s.path)
      ppt.name = String(s.name || String(s.path).split(/[\\/]/).pop() || 'PPT')
    }
  } catch {
    /* ignore */
  }
}
function savePptLast(): void {
  try {
    localStorage.setItem(PPT_LAST_KEY, JSON.stringify({ path: ppt.path, name: ppt.name }))
  } catch {
    /* ignore */
  }
}
loadPptLast()

export function pptOpenDock(): void {
  ppt.dockOn = true
  void loadPptDisplays()
  ensurePptPoll()
}
export function pptCloseDock(): void {
  ppt.dockOn = false
}

async function loadPptDisplays(): Promise<void> {
  try {
    const list = await invoke<PptDisplay[]>('ppt_displays')
    if (!Array.isArray(list) || !list.length) return
    ppt.displays = list
    if (ppt.screen !== '' && list.some((d) => String(d.index) === ppt.screen)) return
    const ext = list.find((d) => !d.primary)
    ppt.screen = String(ext ? ext.index : list[0].index)
  } catch {
    /* ignore */
  }
}

/** 6.3 syncPptUI：把宿主回的 state/start 数据灌进响应式状态。 */
export function syncPptUI(st?: Record<string, unknown> | null): void {
  const s = st || {}
  if (s.name) ppt.name = String(s.name)
  if (s.provider) ppt.provider = String(s.provider)
  if (s.total != null) ppt.total = Number(s.total) || 0
  if (s.position != null) ppt.pos = Number(s.position) || 0
  if (s.state != null) ppt.runState = Number(s.state) || 0
  if (s.playing != null) ppt.playing = !!s.playing
}
export function pptPageText(): string {
  if (ppt.playing && ppt.total) return (ppt.pos || 1) + ' / ' + ppt.total
  return ppt.total ? '共 ' + ppt.total + ' 页' : '—'
}
export function pptStatusText(): string {
  if (ppt.busy) return '处理中…'
  if (ppt.playing) return '放映中'
  if (ppt.error) return '打开失败'
  if (ppt.total && (ppt.pos === 0 || ppt.runState >= 4)) return '已结束'
  if (ppt.path) return '待播放'
  return '未导入'
}
export function pptPlayText(): string {
  return ppt.playing ? '重新开始' : '从头播放'
}
export function onPptScreen(): void {
  const cur = ppt.displays.find((d) => String(d.index) === String(ppt.screen))
  showToast('下一场放映会使用：' + (cur?.label || ppt.screen), 'info')
}

let pptPollTimer: number | undefined
function ensurePptPoll(): void {
  if (pptPollTimer) return
  pptPollTimer = window.setInterval(async () => {
    // PPT 放映中/舞台仍处于让位状态时，即使收起面板也继续轮询，保证放映结束能恢复投影
    if (!ppt.dockOn && !ppt.playing && !stageGuard.active) return
    if (!ppt.path || ppt.busy) return
    try {
      const r = await invoke<Record<string, unknown>>('ppt_cmd', { cmd: 'state' })
      if (r && r.ok) {
        const was = ppt.playing
        syncPptUI(r)
        if (ppt.playing !== was || stageGuard.active !== ppt.playing) void applyStageHold(ppt.playing)
        // 放映由「在播」变「已停」（WPS 被手动关掉 / 自然播完）：收尾临时放映的收件条目与副本
        if (was && !ppt.playing && tempInboxId) void endTempInbox()
      }
    } catch {
      /* 宿主没起时静默 */
    }
  }, 900)
}

/** 选 PPT 文件（原生打开框）→ 记录 → 直接开始放映（6.3 pptPick onchange 同口径）。 */
export async function pickPptFile(): Promise<void> {
  let picked: string | string[] | null
  try {
    picked = await openDialog({
      title: '选择 PPT 文件',
      multiple: false,
      directory: false,
      filters: [
        { name: 'PPT 演示文稿', extensions: ['ppt', 'pptx', 'pps', 'ppsx'] },
        { name: '全部文件', extensions: ['*'] },
      ],
    })
  } catch (e) {
    showToast('打开文件框失败：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  const fp = Array.isArray(picked) ? picked[0] : picked
  if (!fp) return
  ppt.path = String(fp)
  ppt.name = String(fp).split(/[\\/]/).pop() || 'PPT'
  ppt.error = ''
  ppt.total = 0
  ppt.pos = 0
  ppt.playing = false
  ppt.provider = ''
  ppt.runState = 0
  savePptLast()
  await startPpt()
}

export async function startPpt(): Promise<void> {
  if (!ppt.path) {
    await pickPptFile()
    return
  }
  if (ppt.busy) return
  await loadPptDisplays()
  ensurePptPoll()
  const wasPlaying = ppt.playing
  ppt.busy = true
  ppt.error = ''
  ppt.runState = 0
  // 先让投影舞台退位（压到 PPT/WPS 后面并停舞台媒体），再起原生放映，避免投影窗盖住 PPT 或抢声音
  await applyStageHold(true)
  try {
    const displayIndex = ppt.screen === '' ? 0 : Number(ppt.screen)
    const r = await invoke<Record<string, unknown>>('ppt_start', { path: ppt.path, displayIndex })
    if (!r || !r.ok) throw new Error(String(r?.error || 'PPT 打不开'))
    ppt.provider = String(r.provider || '')
    ppt.total = Number(r.total) || 0
    ppt.pos = Number(r.position) || 1
    ppt.playing = !!r.playing
    savePptLast()
    if (!ppt.playing) await applyStageHold(false)
    else showToast('已开始放映：' + (ppt.name || 'PPT') + '（播放中可照常编辑页面/切换场次）', 'info')
  } catch (e) {
    if (!wasPlaying) await applyStageHold(false)
    ppt.error = String((e as Error)?.message ?? e)
    showToast('PPT 打不开：' + ppt.error)
  } finally {
    ppt.busy = false
  }
}

export async function pptCommand(action: 'prev' | 'next' | 'end'): Promise<void> {
  if (ppt.busy) return
  ppt.busy = true
  try {
    const r = await invoke<Record<string, unknown>>('ppt_cmd', { cmd: action })
    if (!r || !r.ok) throw new Error(String(r?.error || 'PPT 操作失败'))
    syncPptUI(r)
    if (!ppt.playing && stageGuard.active) void applyStageHold(false)
    if (action === 'end') void endTempInbox()
  } catch (e) {
    showToast(String((e as Error)?.message ?? e))
  } finally {
    ppt.busy = false
  }
}

/** 顶栏「播放PPT」：开坞；没文件→选文件（选完直接放映）；有文件没在放→开始放映（6.3 tPPT.onclick 同口径）。 */
export async function togglePptToolbar(): Promise<void> {
  pptOpenDock()
  if (!ppt.path) {
    await pickPptFile()
    return
  }
  if (!ppt.playing) await startPpt()
}

/** 收件箱 ppt「直接放映」：把文件路径塞进来开坞放映。inboxId 为临时放映条目（结束后清副本+收件条目）；已保存项不传。 */
export async function playPptFile(fp: string, inboxId?: string): Promise<void> {
  if (!fp) {
    showToast('这条 PPT 没有文件', 'info')
    return
  }
  tempInboxId = inboxId ?? null
  pptOpenDock()
  ppt.path = String(fp)
  ppt.name = String(fp).split(/[\\/]/).pop() || 'PPT'
  ppt.error = ''
  ppt.total = 0
  ppt.pos = 0
  ppt.playing = false
  ppt.provider = ''
  ppt.runState = 0
  savePptLast()
  await startPpt()
}