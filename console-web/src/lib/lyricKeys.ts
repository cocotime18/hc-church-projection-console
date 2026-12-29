// P0-1 歌词区行级键位（6.3 03-lyrics-p4.js 对位）：纯函数，单测覆盖。
// 组件只负责把 DOM 选区/文字喂进来，按返回的动作调用 item.secOp / 聚焦处理。

export type LyricKind = 'poem' | 'text' | 'bible' | string

export interface LyricKeyInput {
  key: string
  ctrlKey?: boolean
  metaKey?: boolean
  shiftKey?: boolean
  altKey?: boolean
  page: number
  kind: LyricKind
  /** 当前行去掉末尾一个换行后的正文 */
  text: string
  /** 选区起止（以字符计，当前行正文为准） */
  selStart: number
  selEnd: number
  /** 上一次按 Enter 的时间（ms），没有传 0 */
  lastEnterAt?: number
  now?: number
}

export type LyricKeyAction =
  | 'blur'
  | 'newline'
  | 'split'
  | 'mergePrev'
  | 'deleteSection'
  | 'prevRow'
  | 'nextRow'

/** contenteditable 的 innerText 规整：去 \r、去末尾一个换行（6.3 flush/commit 同口径）。 */
export function normalizeEditText(raw: string): string {
  return String(raw ?? '').replace(/\r/g, '').replace(/\n$/, '')
}

/** 选区文字切成 before/after（用于光标处拆页）。 */
export function splitAtSelection(text: string, selStart: number, selEnd: number): { before: string; after: string } {
  const s = Math.max(0, Math.min(text.length, Math.floor(selStart)))
  const e = Math.max(s, Math.min(text.length, Math.floor(selEnd)))
  return { before: text.slice(0, s), after: text.slice(e) }
}

/** 仅光标（非选区）时按 caret 位置切成 before/after。 */
export function splitAtCaret(text: string, caret: number): { before: string; after: string } {
  const n = Math.max(0, Math.min(text.length, Math.floor(caret)))
  return { before: text.slice(0, n), after: text.slice(n) }
}

/** 整行都选中了（或整行为空）= 按 Backspace/Delete 删除这一段（6.3 deleteSecRow 条件）。 */
export function isWholeSelection(text: string, selStart: number, selEnd: number): boolean {
  if (text.trim() === '') return true
  if (selEnd <= selStart) return false
  return selStart <= 0 && selEnd >= text.length
}

/** 连按两次 Enter（500ms 内）：第一次 Enter 留下的那个尾随换行先收掉，再在光标处拆成两页。
 *  不管光标后面还有没有文字都收掉一个（6.3：第一下 Enter 插的换行不应留在上一页尾）；
 *  如果光标本来就在既有换行之后，只收掉本次新插的那个，既有换行保留。 */
export function doubleEnterSplit(before: string, after: string): { before: string; after: string } {
  const b = before.endsWith('\n') ? before.slice(0, -1) : before
  return { before: b, after }
}

/** 决定一次 keydown 该做什么；null = 交给浏览器默认行为。 */
export function resolveLyricKey(inp: LyricKeyInput): LyricKeyAction | null {
  const mod = !!(inp.ctrlKey || inp.metaKey)
  if (inp.key === 'Escape') return 'blur'
  if (inp.key === 'Tab' && !mod && !inp.altKey) return inp.shiftKey ? 'prevRow' : 'nextRow'
  if (inp.key === 'Enter') {
    if (mod) return 'blur'
    if (inp.shiftKey) return null
    const last = inp.lastEnterAt ?? 0
    const now = inp.now ?? Date.now()
    if (last > 0 && now - last <= 500) return 'split'
    return 'newline'
  }
  if ((inp.key === 'Backspace' || inp.key === 'Delete') && !mod && !inp.altKey) {
    if (isWholeSelection(inp.text, inp.selStart, inp.selEnd)) return 'deleteSection'
    if (inp.key === 'Backspace' && inp.selStart === 0 && inp.selEnd === 0) {
      if (inp.kind === 'poem' && inp.page >= 2) return 'mergePrev'
      if (inp.kind === 'text' && inp.page >= 1) return 'mergePrev'
    }
  }
  return null
}