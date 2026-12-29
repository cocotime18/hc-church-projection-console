// P0-2 全能搜索 Omni 的纯逻辑（6.3 14-tail-p1 initOmni / planSongHits 对位）：节目单内命中、关键词高亮、引用动作文案。
import type { ResolvedBible } from './bibleClip'

export interface PlanHit {
  index: number
  name: string
  snippet: string
  /** 命中在 snippet 里的起始字符（用于高亮定位） */
  hitAt: number
}

export interface HlPart {
  text: string
  hit: boolean
}

/** 宽松取节目文字（诗歌 sections.lines / 文本 lines / 经文 verses.t）。 */
export function planItemText(it: unknown): string {
  const o = it as Record<string, unknown> | undefined
  if (!o) return ''
  const out: string[] = []
  if (Array.isArray(o.sections)) {
    for (const s of o.sections as { lines?: unknown[] }[]) {
      if (Array.isArray(s?.lines)) out.push(s.lines.map((x) => String(x ?? '')).join('\n'))
    }
  }
  if (Array.isArray(o.lines)) out.push(o.lines.map((x) => String(x ?? '')).join('\n'))
  if (Array.isArray(o.verses)) {
    for (const v of o.verses as { t?: unknown }[]) out.push(String(v?.t ?? ''))
  }
  if (Array.isArray(o.blocks)) {
    for (const b of o.blocks as { text?: unknown }[]) if (b?.text) out.push(String(b.text))
  }
  return out.join('\n')
}

export function tokenizeQuery(q: string): string[] {
  return String(q ?? '')
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
}

/** 关键词高亮切分：不区分大小写，多词；无命中返回整段。 */
export function highlightParts(text: string, q: string): HlPart[] {
  const s = String(text ?? '')
  const toks = tokenizeQuery(q)
  if (!s || !toks.length) return s ? [{ text: s, hit: false }] : []
  const lower = s.toLowerCase()
  const hits = new Array<boolean>(s.length).fill(false)
  for (const t of toks) {
    let from = 0
    while (from <= lower.length) {
      const at = lower.indexOf(t, from)
      if (at < 0) break
      for (let k = at; k < at + t.length; k++) hits[k] = true
      from = at + Math.max(1, t.length)
    }
  }
  const out: HlPart[] = []
  let cur = ''
  let curHit = hits[0] ?? false
  for (let i = 0; i < s.length; i++) {
    const h = hits[i]
    if (h !== curHit && cur) {
      out.push({ text: cur, hit: curHit })
      cur = ''
    }
    curHit = h
    cur += s[i]
  }
  if (cur) out.push({ text: cur, hit: curHit })
  return out
}

/** 节目单内按节目名/文字搜：所有词都命中才算；snippet 取首词附近上下文（供高亮）。 */
export function findPlanHits(items: unknown[], q: string, limit = 8): PlanHit[] {
  const toks = tokenizeQuery(q)
  if (!toks.length || !Array.isArray(items)) return []
  const out: PlanHit[] = []
  for (let i = 0; i < items.length && out.length < limit; i++) {
    const it = items[i] as { name?: unknown } | undefined
    const name = String(it?.name ?? '').trim()
    const body = planItemText(it)
    const hay = `${name}\n${body}`.toLowerCase()
    if (!toks.every((t) => hay.includes(t))) continue
    const lowerBody = body.toLowerCase()
    const bodyHits = toks
      .map((t) => lowerBody.indexOf(t))
      .filter((n) => n >= 0)
    const at = bodyHits.length ? Math.min(...bodyHits) : -1
    const hitTok = at >= 0 ? toks.find((t) => lowerBody.indexOf(t) === at) ?? toks[0] : toks[0]
    let snippet = ''
    let hitAt = 0
    if (at >= 0) {
      const start = Math.max(0, at - 18)
      const end = Math.min(body.length, at + hitTok.length + 34)
      snippet = body.slice(start, end).replace(/\s+/g, ' ').trim()
      hitAt = Math.max(0, at - start)
    } else {
      snippet = name
      hitAt = 0
    }
    out.push({ index: i, name: name || `第 ${i + 1} 项`, snippet, hitAt })
  }
  return out
}

/** 6.3 Omni 引用动作文案：单节「加入 约3:16」；整章「加入整章 诗篇 23」；多章「加入整段 创世记 1-3」。 */
export function refActionLabel(r: ResolvedBible): string {
  if (r.whole) {
    if (Number(r.ch2) > Number(r.ch1)) return `加入整段 ${r.book} ${r.ch1}-${r.ch2}`
    return `加入整章 ${r.book} ${r.ch1}`
  }
  if (Number(r.ch2) > Number(r.ch1)) return `加入整段 ${r.book} ${r.ch1}:${r.v1}-${r.ch2}:${r.v2}`
  if (Number(r.v2) > Number(r.v1)) return `加入整段 ${r.book} ${r.ch1}:${r.v1}-${r.v2}`
  return `加入 ${r.book} ${r.ch1}:${r.v1}`
}

/** 引用返回的节数文案（多章按章数+节数）。 */
export function refCountLabel(r: ResolvedBible): string {
  const n = r.entries?.length ?? 0
  if (r.whole && Number(r.ch2) > Number(r.ch1)) return `${Number(r.ch2) - Number(r.ch1) + 1} 章 · ${n} 节`
  return `${n} 节`
}