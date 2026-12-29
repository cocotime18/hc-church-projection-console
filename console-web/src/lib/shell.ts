// W8a：宿主窗口动作 + 界面偏好（Tauri 命令 shell_window / ui_prefs_get / ui_prefs_set；浏览器 mock 下静默 no-op）。
// 偏好落盘在 data/ui-prefs.json（apps/hc-console-ui/src/prefs.rs）：win（主窗位置/大小/最大化）、sideW（左栏宽）、skin。
import { invoke, isTauri } from '@tauri-apps/api/core'
import type { CoverLibItem } from './coverLib'

export type ShellAction = 'minimize' | 'maximize' | 'close'

/** 首页 □ ─ × / 顶栏 □ ─ × 按钮（6.3 .wctl 的 window 控制）。 */
export async function shellWindow(action: ShellAction): Promise<void> {
  if (!isTauri()) return
  try {
    await invoke('shell_window', { action })
  } catch {
    /* ignore */
  }
}

export interface UiPrefs {
  win?: { x: number; y: number; w: number; h: number; maximized?: boolean }
  sideW?: number
  skin?: string
  [k: string]: unknown
}

/** 读取内置场次封面图库（宿主命令 cover_library_list；浏览器 mock 返回空）。 */
export async function coverLibraryList(): Promise<CoverLibItem[]> {
  if (!isTauri()) return []
  try {
    const r = await invoke<{ ok?: boolean; items?: CoverLibItem[] }>('cover_library_list')
    return Array.isArray(r?.items) ? r.items : []
  } catch {
    return []
  }
}

export async function prefsGet(): Promise<UiPrefs> {
  if (!isTauri()) return {}
  try {
    return ((await invoke<UiPrefs>('ui_prefs_get')) || {}) as UiPrefs
  } catch {
    return {}
  }
}

export async function prefsSet(patch: Record<string, unknown>): Promise<void> {
  if (!isTauri()) return
  try {
    await invoke('ui_prefs_set', { patch })
  } catch {
    /* ignore */
  }
}