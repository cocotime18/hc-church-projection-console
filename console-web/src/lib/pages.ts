// 由 plan + state 推导「当前项每页的展示文本」（W2 过渡用：页墙/歌词列表/预览先按文本画 SVG；
// W3 起缩略图与预览改走 hcimg:// 真实 hc-stage 渲染）。
import type { Plan, UiState } from '../ipc/types'

export interface PageView {
  lines: string[]
  hue: number
  /** 拼接歌曲的分界页（这一页属于另一首歌的第一段），歌词列表用细红线隔开。 */
  joined?: boolean
}

/** 经文分页口径对齐后端 `bible_chunks`：套了字块模板按容量分页（一页可能含多节），老经文每 4 节一页。
 *  旧实现按「第 i 页 = verses[i]」渲染，导致多节经文一页只显示第 1 节（选 1-4 节看起来只加了 1 节）。 */
const SUP_DIGITS = '⁰¹²³⁴⁵⁶⁷⁸⁹'
function cleanVerseText(t: unknown): string {
  return String(t ?? '').replace(/<[^>]*>/g, '')
}
function supVerseNo(v: unknown): string {
  const n = Number(v)
  if (!Number.isFinite(n) || n <= 0) return ''
  return String(Math.trunc(n)).split('').map((d) => SUP_DIGITS[Number(d)] ?? '').join('')
}
function bibleChunkTexts(it: Record<string, any>, pageCount: number): string[] {
  const verses: any[] = Array.isArray(it?.verses) ? it.verses : []
  if (!verses.length) return Array.from({ length: Math.max(1, pageCount) }, () => '')
  const texts = verses.map((v) => supVerseNo(v?.v ?? v?.ref) + cleanVerseText(v?.t))
  const blocks = Array.isArray(it?.blocks) ? it.blocks : null
  const fixed = it?.layout === 'free' && !!it?.tplLayout && !!blocks && blocks.length > 0
  if (!fixed) {
    const out: string[] = []
    for (let i = 0; i < texts.length; i += 4) out.push(texts.slice(i, i + 4).join(' '))
    return out
  }
  const body = (blocks!.find((b: any) => b && b.role === 'body') ?? blocks![0] ?? {}) as Record<string, unknown>
  const num = (key: string, d: number): number => {
    const raw = body[key]
    const x = typeof raw === 'number' ? raw : Number(String(raw ?? '').trim())
    return Number.isFinite(x) ? x : d
  }
  const fs = num('fs', 4.8)
  const lh = num('lh', 1.2)
  const w = num('w', 95)
  const h = num('h', 80)
  const W = 1920
  const H = 1080
  const fpx = (fs / 100) * W
  const usable = Math.max(60, (W * w) / 100 * 0.96)
  const bh = (H * h) / 100
  const maxRows = Math.max(1, Math.floor(((bh / (fpx * lh)) * 0.98)))
  const width100 = (s: string): number => {
    let sum = 0
    for (const c of s) sum += c === ' ' ? 30 : c.charCodeAt(0) < 128 ? 56 : 100
    return Math.max(1, sum)
  }
  const chunks: string[] = []
  let cur = ''
  let rows = 0
  for (const t of texts) {
    const r = Math.max(1, Math.ceil(((width100(t) * fpx) / 100) / usable))
    if (cur && rows + r > maxRows) {
      chunks.push(cur)
      cur = ''
      rows = 0
    }
    if (cur) cur += ' '
    cur += t
    rows += r
  }
  if (cur) chunks.push(cur)
  if (!chunks.length) chunks.push('')
  return chunks
}

function hueFor(i: number): number {
  return (i * 47 + 150) % 360
}

export function itemPages(plan: Plan | null, ui: UiState): PageView[] {
  if (!plan || !Array.isArray(plan.items)) return []
  const it = plan.items[ui.itemIndex]
  if (!it) return []
  const n = Math.max(0, ui.pageCount || 0)
  const kind = String(it.type ?? 'text')
  const out: PageView[] = []
  const bibleLines = kind === 'bible' ? bibleChunkTexts(it as unknown as Record<string, any>, n) : null
  // 拼接来源：section 带 from（plan.splice 写入的源歌名）；相邻歌词页来源变化处即两首歌的分界
  let prevFrom = ''
  for (let i = 0; i < n; i++) {
    let lines: string[] = []
    let joined = false
    if (kind === 'poem') {
      if (i === 0) {
        lines = [String(it.name ?? '')]
        prevFrom = ''
      } else {
        const sec = it.sections?.[i - 1] as { lines?: unknown[]; from?: unknown } | undefined
        lines = (sec?.lines ?? []).map((s) => String(s))
        const from = typeof sec?.from === 'string' ? sec.from : ''
        // 分界只标在「另一首拼接歌」自己的第一段：本页必须带来源，且来源与上一段不同；
        // 回到本节目原有段落（无 from）不画线，避免在自有段落上方误标。
        joined = i >= 2 && from !== '' && from !== prevFrom
        prevFrom = from
      }
    } else if (kind === 'bible') {
      const chunk = bibleLines?.[i] ?? ''
      lines = chunk ? [chunk] : []
    } else if (kind === 'text') {
      const raw = it.lines?.[i]
      lines = raw != null ? String(raw).split('\n') : []
    } else {
      lines = [String(it.name ?? '')]
    }
    out.push({ lines: lines.length ? lines : [''], hue: hueFor(i), joined })
  }
  return out
}