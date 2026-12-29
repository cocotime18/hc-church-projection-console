// 2026-12-27 P0-3：整份节目单复制粘贴（6.3 copyWholePlan / pasteWholePlan 同协议：`HCPLAN1:` + JSON {name,count,at,items}）。
export const HC_PLAN_CLIP_TAG = 'HCPLAN1:'

export interface PlanClipPayload {
  name: string
  count: number
  at: number
  items: Record<string, unknown>[]
}

export type PlanClipParse =
  | { ok: true; name: string; items: Record<string, unknown>[] }
  | { ok: false; reason: 'not-plan' | 'bad-json' | 'empty' }

function deepClone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T
}

/** 打包成系统剪贴板文本；items 深拷贝，之后再改当前节目单不影响已复制的文本。 */
export function buildPlanClip(name: string, items: unknown[], at: number = Date.now()): string {
  const arr = (Array.isArray(items) ? deepClone(items) : []) as Record<string, unknown>[]
  const payload: PlanClipPayload = { name: String(name ?? ''), count: arr.length, at, items: arr }
  return HC_PLAN_CLIP_TAG + JSON.stringify(payload)
}

/** 解析系统剪贴板文本 → 节目项数组；非 HCPLAN1 / 坏 JSON / 空列表 / 非对象项分别给出原因。 */
export function parsePlanClip(text: string): PlanClipParse {
  const raw = String(text ?? '')
  if (!raw.startsWith(HC_PLAN_CLIP_TAG)) return { ok: false, reason: 'not-plan' }
  let payload: unknown
  try {
    payload = JSON.parse(raw.slice(HC_PLAN_CLIP_TAG.length))
  } catch {
    return { ok: false, reason: 'bad-json' }
  }
  const obj = payload as { name?: unknown; items?: unknown } | null
  const items = obj && Array.isArray(obj.items) ? obj.items : null
  if (!items || !items.length) return { ok: false, reason: 'empty' }
  if (!items.every((it) => !!it && typeof it === 'object' && !Array.isArray(it))) return { ok: false, reason: 'bad-json' }
  return { ok: true, name: typeof obj?.name === 'string' ? obj.name : '', items: deepClone(items) as Record<string, unknown>[] }
}