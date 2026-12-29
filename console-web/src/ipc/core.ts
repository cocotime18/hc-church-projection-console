// 前端 ↔ core 通道（施工图 §6.1 D5）：
//   下行：invoke('core_cmd', { cmd, args }) → Rust 宿主 bridge 转发到 core，回 {ok,result,error}。
//   上行：listen('core://push') → UiMsg（Rust 宿主把 core 事件/快照转换后 emit）。
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { Resp, UiMsg } from './types'

export async function cmd<T = unknown>(name: string, args: Record<string, unknown> = {}): Promise<T> {
  const r = await invoke<Resp<T>>('core_cmd', { cmd: name, args })
  if (!r.ok) {
    throw Object.assign(new Error(r.error?.message ?? '命令失败'), { code: r.error?.code ?? 'E' })
  }
  return r.result as T
}

export async function onPush(handler: (m: UiMsg) => void): Promise<() => void> {
  return listen<UiMsg>('core://push', (e) => handler(e.payload))
}