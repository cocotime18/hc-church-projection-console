// 模板类别判定（与 core `hc-core::template_kind_for` / `hc-model::template_kind_for_item` 同口径）：
//   经文 → 'bible'；诗歌（poem）/ 歌曲文本（首行＝歌名，或带 poemSections / songLike）→ 'song'；
//   普通文本、通知、倒计时和媒体节目 → null（没有模板类别：不继承歌曲/经文模板，也不能跨类型套用）。
import type { PlanItem } from '../ipc/types'

/** 旧数据里导入成 text 的歌曲：带 poemSections，或首行＝歌名且 ≥4 行、平均行长 ≤32。
 *  2026-12-28：歌名被改长（如「一同齐声宣扬」）而首行歌名仍是歌名开头（「一同齐声」）时也算对上，
 *  与 hc-model plan.rs `is_song_text` / core 同口径（只放宽「歌名以首行开头」方向）。 */
export function isSongTextItem(it: PlanItem | undefined | null): boolean {
  if (!it || String(it.type ?? '') !== 'text') return false
  const secs = (it as Record<string, unknown>).poemSections
  if (Array.isArray(secs) && secs.some((s) => !!s && typeof s === 'object' && 'lines' in (s as object))) return true
  const title = String(it.name ?? '').trim()
  if (!title) return false
  const lines = (Array.isArray(it.lines) ? it.lines : [])
    .map((s) => String(s ?? '').split(/\s+/).filter(Boolean).join(' ').trim())
    .filter((s) => !!s)
  if (lines.length < 4) return false
  const first = lines[0].replace(/\n/g, ' ').trim()
  const firstNorm = first.replace(/\s+/g, '')
  const titleNorm = title.replace(/\s+/g, '')
  const firstOk = first === title || (firstNorm.length >= 2 && titleNorm.startsWith(firstNorm))
  if (!firstOk) return false
  const total = lines.reduce((n, s) => n + s.replace(/\n/g, '').length, 0)
  return total / lines.length <= 32
}

export function tplKindOf(it: PlanItem | undefined | null): 'song' | 'bible' | null {
  const ty = String(it?.type ?? '')
  if (ty === 'bible') return 'bible'
  if (ty === 'poem') return 'song'
  if (ty === 'text' && (it?.songLike === true || isSongTextItem(it))) return 'song'
  return null
}