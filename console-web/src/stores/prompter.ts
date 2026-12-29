// W8b-2：提词器小窗 iframe + 独立浮窗（6.3 14-tail-p3.js 248–370 口径）。
// - 小窗 #prompterMini：iframe 载 `http://127.0.0.1:<lan port>/prompter?audience=<youth|elder>&mini=1&v=…`（本机回环免 token）；
// - 青年/中老年：localStorage prompterDailyAudience + core `prompter.setAudience`（写 data/prompter-state.json 的 audience，LAN 提词页读它）；
// - 独立浮窗 #prompterFloat：iframe 载 `/prompter?mode=independent&controls=1&float=1&audience=…`（audience 取 localStorage prompterIndepAudience）。
import { reactive } from 'vue'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { cmd } from '../ipc/core'
import { showToast } from './console'

export type PromAud = 'youth' | 'elder'

function lsGet(k: string): string {
  try {
    return localStorage.getItem(k) || ''
  } catch {
    return ''
  }
}
function lsSet(k: string, v: string): void {
  try {
    localStorage.setItem(k, v)
  } catch {
    /* ignore */
  }
}
const normAud = (v: string): PromAud => (v === 'elder' ? 'elder' : 'youth')

export const prom = reactive({
  origin: '',
  token: '', // data/lan-token.json 的 prompter 角色令牌（LAN /api/* 有令牌文件时匿名 401）
  aud: normAud(lsGet('prompterDailyAudience')),
  indepAud: normAud(lsGet('prompterIndepAudience')),
  dockV: 0, // 换受众 → +1 让 iframe 重载（6.3 srcOf 带 v=Date.now()）
  floatOn: false,
  pinned: false,
})

async function promResolveToken(): Promise<string> {
  if (prom.token) return prom.token
  if (!isTauri()) return ''
  try {
    const roles = await invoke<Record<string, string>>('lan_tokens')
    prom.token = String((roles && roles.prompter) || '')
  } catch {
    /* ignore */
  }
  return prom.token
}

/** LAN origin：`http://127.0.0.1:<port>`（先 localStorage prompterOrigin，再 core lan.info）+ 角色令牌。 */
export async function promResolveOrigin(): Promise<string> {
  if (prom.origin) return prom.origin
  const saved = lsGet('prompterOrigin')
  if (saved.startsWith('http://127.0.0.1:')) {
    prom.origin = saved
    void promResolveToken()
    return saved
  }
  if (!isTauri()) return ''
  try {
    const info = await cmd<{ ok?: boolean; port?: number }>('lan.info')
    if (info && info.ok && info.port) {
      prom.origin = `http://127.0.0.1:${info.port}`
      lsSet('prompterOrigin', prom.origin)
      await promResolveToken()
    }
  } catch {
    /* ignore */
  }
  return prom.origin
}

/** 提词器小窗 iframe 地址（还没拿到 origin → about:blank）。 */
export function promDockSrc(): string {
  return prom.origin
    ? `${prom.origin}/prompter?token=${encodeURIComponent(prom.token)}&audience=${prom.aud}&mini=1&v=${prom.dockV}`
    : 'about:blank'
}

/** 独立浮窗 iframe 地址。 */
export function promFloatSrc(): string {
  return prom.origin
    ? `${prom.origin}/prompter?token=${encodeURIComponent(prom.token)}&mode=independent&controls=1&float=1&audience=${prom.indepAud}`
    : ''
}

/** 青年/中老年：本地记一份 + 通知 core 写 prompter-state.json + 小窗 iframe 重载。 */
export function promSetAud(aud: string): void {
  prom.aud = normAud(aud)
  lsSet('prompterDailyAudience', prom.aud)
  prom.dockV++
  if (isTauri()) void cmd('prompter.setAudience', { audience: prom.aud }).catch(() => {})
}

/** 「独立」按钮（6.3 #prompterDetach）：显示/隐藏独立提词浮窗。 */
export async function promToggleFloat(): Promise<void> {
  if (prom.floatOn) {
    prom.floatOn = false
    return
  }
  prom.indepAud = normAud(lsGet('prompterIndepAudience'))
  const origin = await promResolveOrigin()
  if (!origin) {
    showToast('提词服务地址还没准备好（lan.info 拿不到端口）', 'error')
    return
  }
  await promResolveToken()
  prom.floatOn = true
}