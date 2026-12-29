// P0-4：圣经引用规整 + 剪贴板经文解析（6.3 09-bible-window-p2 addBibleChaptersToPlan / p3 addBibleFromClipboard 对位）。
// 纯解析逻辑独立成文件，单测覆盖；真正落节目单由 console.ts 的 addBibleFromClipboard 调 item.addBible。

export interface ResolvedBible {
  book: string
  ch1: number
  v1: number
  ch2: number
  v2: number
  whole?: boolean
  entries?: { ch: number; v: number; t?: string }[]
}

export interface BibleVerseIn {
  ref: string
  v: number
  t: string
}

export interface BibleClipItem {
  ref: string
  verses: BibleVerseIn[]
}

/** 全角/中文标点/全角数字 → 圣经 resolve 能认的 ASCII 引用（全角：１２３－：）。 */
export function normalizeBibleRefInput(raw: string): string {
  return String(raw ?? '')
    .replace(/[\uFF10-\uFF19]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
    .replace(/[：]/g, ':')
    .replace(/[－−—–~～]/g, '-')
    .replace(/\s+/g, '')
    .trim()
}

/** 把 bible.resolve 结果格式化成 6.3 bibleRefText 口径：整章=「书 章」；单节=「书 章:节」；多节=「书 章:a-b」；跨章=「书 章:a-章:b」。 */
export function refTextFromResolved(r: ResolvedBible): string {
  const { book, ch1, ch2, v1, v2 } = r
  if (r.whole) return ch2 > ch1 ? `${book} ${ch1}-${ch2}` : `${book} ${ch1}`
  if (ch1 === ch2) return v2 > v1 ? `${book} ${ch1}:${v1}-${v2}` : `${book} ${ch1}:${v1}`
  return `${book} ${ch1}:${v1}-${ch2}:${v2}`
}

/** 一章的显示名（整章只有节号用「书 章」，否则「书 章:a-b」）。 */
export function chapterItemRef(book: string, ch: number, vFirst: number, vLast: number, whole: boolean): string {
  if (whole || (vFirst === 1 && vLast > 1)) return `${book} ${ch}`
  return vLast > vFirst ? `${book} ${ch}:${vFirst}-${vLast}` : `${book} ${ch}:${vFirst}`
}

export function cleanVerseText(t: string): string {
  return String(t ?? '').replace(/<[^>]*>/g, '')
}

/**
 * 把 resolve 结果按章拆成节目项：`创1-3`（整章跨章）→ 3 条，每条 ref「创世记 1」…；
 * 单章 / 同章节选 → 1 条；跨章节选 → 每章 1 条（保留各章节选范围）。
 */
export function splitResolvedIntoItems(r: ResolvedBible): BibleClipItem[] {
  const ents = (r.entries ?? []).filter((e) => e.ch >= 1 && e.v >= 1)
  if (!ents.length) return []
  const chapters = Array.from(new Set(ents.map((e) => e.ch))).sort((a, b) => a - b)
  if (chapters.length === 1) {
    const c = chapters[0]
    const vs = ents
      .filter((e) => e.ch === c)
      .sort((a, b) => a.v - b.v)
      .map((e) => ({ ref: `${r.book} ${c}:${e.v}`, v: e.v, t: cleanVerseText(e.t ?? '') }))
    return [{ ref: chapterItemRef(r.book, c, vs[0].v, vs[vs.length - 1].v, !!r.whole), verses: vs }]
  }
  return chapters.map((c) => {
    const vs = ents
      .filter((e) => e.ch === c)
      .sort((a, b) => a.v - b.v)
      .map((e) => ({ ref: `${r.book} ${c}:${e.v}`, v: e.v, t: cleanVerseText(e.t ?? '') }))
    const whole = !!r.whole
    return { ref: chapterItemRef(r.book, c, vs[0].v, vs[vs.length - 1].v, whole), verses: vs }
  })
}

/** 从一行里抠引用：整行就是引用，或「约3:16 神爱世人」「（创1:1）」「创世记 1-3 和合本」。 */
export function extractRefCandidate(line: string): { ref: string; rest: string } | null {
  let s = String(line ?? '')
    .replace(/\r/g, '')
    .replace(/[\uFF10-\uFF19]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
    .replace(/[：]/g, ':')
    .replace(/[－−—–~～]/g, '-')
    .trim()
    .replace(/^[（(【\[「]+/, '')
    .replace(/[）)】\]」]+$/, '')
    .replace(/^[•·\-–—*]+\s*/, '')
  if (!s) return null
  // 去掉常见尾注版本名（放在后段也算正文之外）
  const stripped = s.replace(/\s*(和合本|中文和合本|CUV|NIV|KJV|ESV)\s*$/i, '').trim()
  s = stripped
  // 中文书卷名 1-8 字（约/诗/创/约翰福音/帖撒罗尼迦前书）；英文缩写 1-6；后面跟 章[:节][-...]
  const m = s.match(/^([\u4e00-\u9fff]{1,8}|[0-9A-Za-z]{1,6})\s*(\d+(?:\s*[:：]\s*\d+)?(?:\s*[-—–－~～至到]\s*\d+(?:\s*[:：]\s*\d+)?)?)/)
  if (!m) return null
  const ref = normalizeBibleRefInput(m[1] + m[2])
  const rest = s.slice(m[0].length).replace(/^[\s,，、:：]+/, '').trim()
  return { ref, rest }
}

/**
 * 解析剪贴板经文。`resolve(ref)` 返回 bible.resolve 结果或 null（不是引用）。
 * 支持两种：
 *  1) 带引用行（`约3:16` / `(创1:1-3)` / `约翰福音 3:16 神爱世人`）→ 按引用解析后按章拆条；
 *  2) 纯经文（`1. 神爱世人…` / 每行一节）→ 归到一条「剪贴板经文」。
 * 全角数字/冒号/短横由 normalizeBibleRefInput 统一。
 */
export async function parseClipboardScripture(
  raw: string,
  resolve: (ref: string) => Promise<ResolvedBible | null>,
): Promise<BibleClipItem[]> {
  const lines = String(raw ?? '')
    .replace(/\r/g, '')
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean)
  if (!lines.length) return []
  const blocks: { ref: string | null; lines: string[] }[] = []
  for (const line of lines) {
    const cand = extractRefCandidate(line)
    let resolved: ResolvedBible | null = null
    if (cand) {
      resolved = await resolve(cand.ref)
    }
    if (cand && resolved) {
      blocks.push({ ref: cand.ref, lines: cand.rest ? [cand.rest] : [] })
      ;(blocks[blocks.length - 1] as { ref: string | null; lines: string[]; _resolved?: ResolvedBible })._resolved = resolved
    } else if (blocks.length && blocks[blocks.length - 1].ref) {
      // 引用行之后跟正文（如「约3:16」下一行是经文）→ 先归属到上一个引用块（保留块结构）
      blocks[blocks.length - 1].lines.push(line)
    } else if (blocks.length && blocks[blocks.length - 1].ref === null) {
      // 连续纯经文行（1. 神爱世人 / 2. …）归同一条「剪贴板经文」
      blocks[blocks.length - 1].lines.push(line)
    } else {
      blocks.push({ ref: null, lines: [line] })
    }
  }
  const out: BibleClipItem[] = []
  for (const b of blocks) {
    const r = (b as { _resolved?: ResolvedBible })._resolved
    if (b.ref && r) {
      const items = splitResolvedIntoItems(r)
      if (items.length) {
        // 引用行后面跟着正文（如「约3:16 神爱世人」）→ 用正文覆盖/补第一节文字；否则用 resolve 的经文
        out.push(...items)
        continue
      }
    }
    // 纯经文块（没引用/引用解析失败）：按编号或按行成节
    const verses: BibleVerseIn[] = []
    for (const ln of b.lines) {
      const m = ln.match(/^(\d+)\s*[.、:：)）]\s*(.+)$/)
      if (m) {
        verses.push({ ref: `剪贴板经文 ${m[1]}`, v: Number(m[1]), t: cleanVerseText(m[2]) })
      } else {
        verses.push({ ref: `剪贴板经文 ${verses.length + 1}`, v: verses.length + 1, t: cleanVerseText(ln) })
      }
    }
    if (verses.length) out.push({ ref: '剪贴板经文', verses })
  }
  return out
}