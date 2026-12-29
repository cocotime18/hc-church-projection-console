// T03：中栏「页面 / 歌词」视图口径（与 6.3 `lyricLikeItem` / `defaultMidViewFor` 对齐，另处理分步 push 的原子判定）。
// 说明：这里**不复用 tplKindOf 的 songLike 分支**。v1.1 的 `songLike` 由 core `annotate_song_text`
// 在旧文本歌曲识别时落盘，且只写 true、不随后续改字清除；若直接信任 `songLike===true`，会把被误标/
// 遗留标记的短公告文本判成歌曲。6.3 的 `lyricLikeItem` 只认 poem / bible / `isSongText(text)`，本模块同口径。
import type { Plan, PlanItem, UiState } from '../ipc/types'
import { isSongTextItem } from './tplKind'

export type MidViewMode = 'pages' | 'lyrics'

type PlanView = Pick<Plan, 'name' | 'items'>
type UiView = Pick<UiState, 'name' | 'itemCount' | 'itemIndex' | 'itemName' | 'itemType' | 'currentSession' | 'items'>

export interface StableMidViewTarget {
  /** 用于检测“切场次 / 切节目 / 换类型”的稳定键（不含会因改名/翻页/编辑变化的字段）。 */
  key: string
  item: PlanItem
  index: number
  session: string
}

/** 6.3 `lyricLikeItem`：歌曲（poem、歌曲文本）与经文（bible）属于歌词类；普通文本/媒体/倒计时/其它不属于。 */
export function isLyricLikeItem(it: PlanItem | null | undefined): boolean {
  if (!it) return false
  const ty = String(it.type ?? '')
  if (ty === 'poem' || ty === 'bible') return true
  if (ty !== 'text') return false
  // 与 6.3 一致：带 poemSections 或 首行=歌名/≥4行/平均行长≤32 的文本才按歌曲处理；
  // 不单独信任可能误标/残留的 songLike。
  return isSongTextItem(it)
}

/** 6.3 `defaultMidViewFor`：歌词类默认歌词视图，其它默认页面视图。 */
export function defaultMidViewFor(it: PlanItem | null | undefined): MidViewMode {
  return isLyricLikeItem(it) ? 'lyrics' : 'pages'
}

/** 有效视图：非歌词类无论请求/残留什么 midView 都强制 pages；歌词类尊重请求值。 */
export function effectiveMidView(requested: MidViewMode, it: PlanItem | null | undefined): MidViewMode {
  return isLyricLikeItem(it) ? requested : 'pages'
}

/**
 * 仅当 `store.plan` 与 `store.ui` 属于同一份稳定快照时才返回当前项与归一键。
 * state 与 snapshot 分步 push 期间，可能短暂出现：
 *   - 新 ui（新 currentSession/itemIndex/itemName/itemType/items）配旧 plan；
 *   - 新 plan 配旧 ui；
 *   - 新 itemIndex 配旧 plan 的 items。
 * 任一不一致都返回 null，调用方不得拿错配组合计算默认视图并回写 store.midView。
 */
export function stableMidViewTarget(
  plan: PlanView | null | undefined,
  ui: UiView | null | undefined,
): StableMidViewTarget | null {
  if (!plan || !ui) return null
  const items = Array.isArray(plan.items) ? plan.items : []
  const uiItems = Array.isArray(ui.items) ? ui.items : []
  if (!items.length || uiItems.length !== items.length) return null
  const itemCount = Number(ui.itemCount)
  if (!Number.isFinite(itemCount) || itemCount !== items.length) return null
  // state.name 与 snapshot.plan.name 同源（plan.name）；名称不同说明两边不是同一场/同一时刻。
  if (String(plan.name ?? '') !== String(ui.name ?? '')) return null
  const idx = Number(ui.itemIndex)
  if (!Number.isInteger(idx) || idx < 0 || idx >= items.length) return null
  for (let i = 0; i < items.length; i++) {
    const it = items[i]
    const st = uiItems[i]
    if (!it || !st) return null
    if (String(it.name ?? '') !== String(st.name ?? '')) return null
    if (String(it.type ?? '') !== String(st.type ?? '')) return null
  }
  const item = items[idx]
  if (!item) return null
  if (String(item.name ?? '') !== String(ui.itemName ?? '')) return null
  if (String(item.type ?? '') !== String(ui.itemType ?? '')) return null
  const session = String(ui.currentSession ?? '').trim()
  const itemType = String(item.type ?? '')
  return {
    key: `${session}\u0001${idx}\u0001${itemType}`,
    item,
    index: idx,
    session,
  }
}