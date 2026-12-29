// 2026-12-28：编辑台「字块样式 / 阴影描边 / 富文本 runs」纯函数（从 components/EditDesk.vue 原样抽出，行为不变）。
// 目的：把改字/改样式相关计算从 SFC 里拆出来，可按纯函数直接单测（不依赖 DOM / Tauri）。
// 口径照 6.3 renderPreview 的 free 分支 + 02-schedule-templates-p4 的 blockShadowCSS / blockStrokeCSS / shadowCSS。

export interface RunOut {
  text: string
  fs?: number
  color?: string
  bold?: boolean
  font?: string
  italic?: boolean
  underline?: boolean
  strike?: boolean
}

export interface BlockStyleLike {
  color?: string
  font?: string
  lineHeight?: number
  scale?: number
  dim?: number
  shadow?: number
  posX?: number
  posY?: number
}

/** 字块字段结构（与 stores/editDesk 的 EdBlock 同口径；lib 不反向依赖 store）。 */
export interface EditBlockLike {
  [k: string]: unknown
  x?: number
  y?: number
  w?: number
  h?: number
  fs?: number
  color?: string
  bg?: string
  align?: string
  lh?: number
  bold?: boolean
  italic?: boolean
  underline?: boolean
  strike?: boolean
  font?: string
  text?: string
  type?: string
  role?: string
  rotate?: number
  src?: string
  shape?: string
  opacity?: number
  z?: number
}

export interface RunBase {
  fs: number
  color: string
  bold: boolean
  font: string
}

export function num(v: unknown, d: number): number {
  const n = Number(v)
  return v == null || v === '' || Number.isNaN(n) ? d : n
}

/** 加粗开关的统一口径（修“B 点了没反应”）：未写 bold 的旧块按不加粗算，按钮高亮与实际字重必须同源。 */
export function isBoldOn(b: { bold?: boolean } | null | undefined): boolean {
  return b?.bold === true
}
/** 点一下 B 之后的新值：undefined/false → true，true → false（显式写布尔，避免 undefined 语义分叉）。 */
export function nextBold(b: { bold?: boolean } | null | undefined): boolean {
  return !isBoldOn(b)
}

/**
 * 整块 B：改完 b.bold 后同步已有的逐字 runs（否则 runs 里残留的显式 font-weight 会压过块级字重，
 * 表现为小窗点 B 有时变有时不变、只变一部分）。优设标题黑 yshbt 在 blockStyleOf 里沿用 6.3 的
 * 内置 400 口径，整块加粗时用全文字 run bold:true 覆盖，才能真的看到变粗；取消时删除 bold 继承 400。
 */
export function applyWholeBlockBold(b: EditBlockLike, on: boolean): void {
  const runs = Array.isArray(b.runs) && (b.runs as RunOut[]).length ? (b.runs as RunOut[]) : null
  if (runs) {
    for (const r of runs) {
      if (on) r.bold = true
      else delete r.bold
    }
    return
  }
  if (on && /yshbt/i.test(String(b.font || ''))) {
    b.runs = [{ text: String(b.text ?? ''), bold: true }]
  }
}

// ---------- 字块样式（照 6.3 renderPreview 的 free 分支） ----------

/** 字块 → 画布内联样式。itemType 传节目类型（bible 时不做 rotate，6.3 同口径）。 */
export function blockStyleOf(b: EditBlockLike, st: BlockStyleLike, itemType = ''): Record<string, string> {
  const out: Record<string, string> = {}
  const x = num(b.x, 0)
  const y = num(b.y, 0)
  const w = num(b.w, 84)
  out.left = x + '%'
  out.top = y + '%'
  out.width = w + '%'
  if (b.h != null && num(b.h, 0) > 0) out.height = num(b.h, 0) + '%'
  if (b.type === 'shape') {
    const sh = String(b.shape || 'rect')
    out.background = String(b.color || '#ffffff')
    out.borderRadius = sh === 'ellipse' ? '50%' : sh === 'line' ? '0' : '6px'
    out.opacity = String(b.opacity == null ? 0.45 : num(b.opacity, 0.45))
    out.height = (b.h != null && num(b.h, 0) > 0 ? num(b.h, 0) : sh === 'line' ? 2 : 12) + '%'
    return out
  }
  if (b.type === 'img') return out
  const fs0 = num(b.fs, 4) * (st.scale == null ? 1 : st.scale)
  const rawText = String(b.text ?? '')
  // 6.3 pageBlockHTML：单行块（h/fs ≤ 3 且无换行）按块宽收字号 + nowrap，字不超出块宽
  const oneLine = num(b.h, 0) > 0 && num(b.h, 0) / fs0 <= 3 && !rawText.includes('\n')
  let fs = fs0
  if (oneLine) {
    let units = 0
    for (const ch of rawText) units += /[\u3400-\u9fff]/.test(ch) ? 1 : ch === ' ' ? 0.3 : 0.55
    const fitFs = (num(b.w, 84) * 0.98) / Math.max(1, units)
    if (fitFs > 0 && fitFs < fs) fs = +fitFs.toFixed(2)
  }
  out.fontSize = fs + 'cqw'
  const col = b.color && b.colorUse !== false ? String(b.color) : st.color || '#fff'
  out.color = col
  const al = String(b.align || 'center')
  out.textAlign = al
  if (al === 'justify') out.textAlignLast = 'justify'
  out.lineHeight = String(b.lh != null ? num(b.lh, 1.25) : num(st.lineHeight, 1.36))
  const fam = String(b.font || st.font || 'Microsoft YaHei')
  out.fontWeight = isBoldOn(b) ? (/yshbt/i.test(fam) ? '400' : '700') : '400'
  out.fontFamily = `'${fam}','Microsoft YaHei',sans-serif`
  const td = (b.textDecor as { italic?: boolean; underline?: boolean; strike?: boolean } | undefined) ?? {}
  if (b.italic || td.italic) out.fontStyle = 'italic'
  if (b.underline || td.underline) out.textDecoration = 'underline'
  else if (b.strike || td.strike) out.textDecoration = 'line-through'
  if (oneLine) out.whiteSpace = 'nowrap'
  if (b.valign === 'middle' && num(b.h, 0) > 0) {
    out.display = 'flex'
    out.flexDirection = 'column'
    out.justifyContent = 'center'
  }
  if (b.z != null) out.zIndex = String(num(b.z, 0))
  if (b.rotate && String(itemType || '') !== 'bible') out.transform = `rotate(${num(b.rotate, 0)}deg)`
  const shm = /text-shadow\s*:\s*([^;]*)/.exec(blockShadowCSS(b))
  out.textShadow = shm && shm[1] ? shm[1] : 'none'
  const stk = blockStrokeCSS(b)
  if (stk) out.WebkitTextStroke = stk.replace(/^[^:]*:\s*/, '').replace(/;\s*$/, '')
  return out
}

// ---------- 阴影 / 描边 CSS（6.3 02-schedule-templates-p4 blockShadowCSS / blockStrokeCSS / shadowCSS） ----------

export function fSafeHex(c: unknown): string {
  const s = String(c || '').trim()
  if (/^#[0-9a-fA-F]{6}$/.test(s)) return s
  if (/^#[0-9a-fA-F]{3}$/.test(s)) return '#' + s[1] + s[1] + s[2] + s[2] + s[3] + s[3]
  return '#ffffff'
}
export function hexToRgb(hex: string): string {
  const s = fSafeHex(hex).slice(1)
  return parseInt(s.slice(0, 2), 16) + ',' + parseInt(s.slice(2, 4), 16) + ',' + parseInt(s.slice(4, 6), 16)
}
export function isLightColor(c: unknown): boolean {
  const s = String(c || '').trim()
  let r = 255
  let g = 255
  let b = 255
  if (/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(s)) {
    let h = s.slice(1)
    if (h.length === 3) h = h.split('').map((x) => x + x).join('')
    r = parseInt(h.slice(0, 2), 16)
    g = parseInt(h.slice(2, 4), 16)
    b = parseInt(h.slice(4, 6), 16)
  } else {
    const m = s.match(/rgba?\(([^)]+)\)/i)
    if (!m) return true
    const p = m[1].split(',').map((x) => parseFloat(x))
    r = p[0] || 0
    g = p[1] || 0
    b = p[2] || 0
  }
  return 0.299 * r + 0.587 * g + 0.114 * b > 150
}
/** 旧版 shadow 字符串 → text-shadow CSS（6.3 shadowCSS：畸形串给柔和默认影，亮字配黑影）。 */
export function shadowCSS(raw: unknown, color: unknown): string {
  const t = String(raw == null ? '' : raw).trim()
  if (t === 'false') return 'text-shadow:none;'
  const segs = t.split(',').map((s) => s.trim()).filter(Boolean)
  const broken = !t || t === 'none' || segs.some((s) => /^(px|em|rem|%|pt)\b/i.test(s))
  if (broken) {
    return isLightColor(color)
      ? 'text-shadow:0 .055em .12em rgba(0,0,0,.62),0 0 .025em rgba(0,0,0,.34);'
      : 'text-shadow:none;'
  }
  return 'text-shadow:' + t + ';'
}
export function shadowFromLevel(v: unknown): string {
  const a = Math.max(0, Math.min(1, Number(v || 0) / 100))
  if (!a) return 'none'
  return (
    '0 ' + (0.055 * a).toFixed(4) + 'em ' + (0.11 * a).toFixed(4) + 'em rgba(0,0,0,' + (0.85 * a).toFixed(2) + ')' +
    ',0 0 ' + (0.022 * a).toFixed(4) + 'em rgba(0,0,0,' + (0.5 * a).toFixed(2) + ')'
  )
}
export function hasShStruct(b: EditBlockLike | null | undefined): boolean {
  return !!b && (b.shX != null || b.shY != null || b.shB != null || b.shA != null)
}
export function shLayer(x: number, y: number, bl: number, a: number, color: unknown): string {
  if (!a || (!x && !y && !bl)) return ''
  return x.toFixed(3) + 'em ' + y.toFixed(3) + 'em ' + bl.toFixed(3) + 'em rgba(' + hexToRgb(String(color || '#000000')) + ',' + a.toFixed(2) + ')'
}
export function blockShadowCSS(b: EditBlockLike | null): string {
  if (!b) return 'text-shadow:none;'
  const layers: string[] = []
  if (!hasShStruct(b)) {
    const s = shadowCSS(b.shadow, b.color)
    if (s && s !== 'text-shadow:none;') layers.push(s.replace(/^text-shadow:/, '').replace(/;$/, ''))
  } else {
    const l1 = shLayer(num(b.shX, 0) / 100, num(b.shY, 0) / 100, Math.max(0, num(b.shB, 0)) / 100, Math.max(0, Math.min(100, b.shA == null ? 85 : num(b.shA, 85))) / 100, b.shColor)
    if (l1) layers.push(l1)
  }
  // 第二层阴影（旧版两层阴影）
  if (b.shX2 != null || b.shY2 != null || b.shB2 != null || b.shA2 != null) {
    const l2 = shLayer(num(b.shX2, 0) / 100, num(b.shY2, 0) / 100, Math.max(0, num(b.shB2, 0)) / 100, Math.max(0, Math.min(100, b.shA2 == null ? 70 : num(b.shA2, 70))) / 100, b.shColor2)
    if (l2) layers.push(l2)
  }
  return layers.length ? 'text-shadow:' + layers.join(', ') + ';' : 'text-shadow:none;'
}
export function blockStrokeCSS(b: EditBlockLike | null): string {
  if (!b || !b.stroke) return ''
  const w = Math.max(0, num(b.strokeW, 0))
  if (!w) return ''
  return '-webkit-text-stroke:' + w + 'px ' + fSafeHex(b.strokeColor || '#ffffff') + ';'
}

// ---------- 逐行文本 / 对齐 ----------

export function linesOf(b: EditBlockLike): string[] {
  return String(b.text ?? '').split('\n')
}
export function lineAlign(b: EditBlockLike, i: number): string {
  const arr = Array.isArray(b.aligns) ? (b.aligns as string[]) : null
  const al = String(b.align || 'center')
  return arr ? arr[i] || al : al
}
export function lineStyle(b: EditBlockLike, i: number): Record<string, string> {
  return { textAlign: lineAlign(b, i) }
}

// ---------- W6c-2 逐字富文本 runs（hc-model TextRun：{text, fs?, color?, bold?, font?} + italic/underline/strike；hc-stage 已按 runs 画） ----------

export function escHtml(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
}
/** 块级底色/字号/粗体/字体（逐字覆盖的比对基线；与 blockStyleOf 的口径一致）。 */
export function baseOf(b: EditBlockLike, st: BlockStyleLike): RunBase {
  return {
    fs: Number((num(b.fs, 4) * (st.scale == null ? 1 : st.scale)).toFixed(2)),
    color: String(b.color && b.colorUse !== false ? b.color : st.color || '#fff').toLowerCase(),
    bold: isBoldOn(b) ? !/yshbt/i.test(String(b.font || st.font || '')) : false,
    font: String(b.font || st.font || 'Microsoft YaHei'),
  }
}
export function hasRuns(b: EditBlockLike): boolean {
  return Array.isArray(b.runs) && (b.runs as unknown[]).length > 0
}
export function runStyleStr(r: RunOut): string {
  const out: string[] = []
  if (r.fs != null) out.push('font-size:' + r.fs + 'cqw')
  if (r.color) out.push('color:' + r.color)
  if (r.bold === true) out.push('font-weight:700')
  else if (r.bold === false) out.push('font-weight:400')
  if (r.italic) out.push('font-style:italic')
  if (r.underline) out.push('text-decoration:underline')
  else if (r.strike) out.push('text-decoration:line-through')
  if (r.font) out.push("font-family:'" + String(r.font).replace(/['"<>]/g, '') + "'")
  return out.join(';')
}
/** runs → 每行 html（.fbl 里用 v-html 渲染；无样式段直接转义文本，有样式段包 span）。 */
export function runsLines(b: EditBlockLike): string[] {
  const runs = Array.isArray(b.runs) ? (b.runs as RunOut[]) : []
  const lines: string[] = ['']
  runs.forEach((r) => {
    const ss = runStyleStr(r)
    String(r.text ?? '').split('\n').forEach((c, k) => {
      if (k > 0) lines.push('')
      if (!c) return
      lines[lines.length - 1] += ss ? '<span style="' + ss + '">' + escHtml(c) + '</span>' : escHtml(c)
    })
  })
  return lines
}
export function rgbToHex(v: string): string | null {
  const m = /^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i.exec(String(v || '').trim())
  if (m) return '#' + [m[1], m[2], m[3]].map((x) => (+x).toString(16).padStart(2, '0')).join('')
  const s = String(v || '').trim()
  if (/^#[0-9a-f]{6}$/i.test(s)) return s.toLowerCase()
  if (/^#[0-9a-f]{3}$/i.test(s)) return ('#' + s[1] + s[1] + s[2] + s[2] + s[3] + s[3]).toLowerCase()
  return null
}
export function runsPlain(runs: RunOut[]): boolean {
  return runs.some((r) => r.fs != null || r.color || r.bold !== undefined || r.italic || r.underline || r.strike || r.font)
}
/** 提交前规整 runs：去掉末 run 尾随换行；与块级 base 相同的覆盖去掉（fs 同一精度、color 同色、字体同名、bold 与块级一致）。 */
export function normalizeRuns(runsOut: RunOut[], base: RunBase): RunOut[] {
  // 去掉末 run 尾随换行（与 plainFromEl 的 trim 对齐；避免反复编辑把上一次的尾部 \n 再累积成 \n\n）
  while (runsOut.length && /\n$/.test(runsOut[runsOut.length - 1].text)) {
    runsOut[runsOut.length - 1].text = runsOut[runsOut.length - 1].text.replace(/\n+$/, '')
    if (!runsOut[runsOut.length - 1].text) runsOut.pop()
  }
  return runsOut.map((r) => {
    const o: RunOut = { text: r.text }
    if (r.fs != null && Math.abs(r.fs - base.fs) > 0.01) o.fs = r.fs
    if (r.color && r.color.toLowerCase() !== base.color) o.color = r.color
    if (r.bold !== undefined && r.bold !== base.bold) o.bold = r.bold
    if (r.font && r.font !== base.font) o.font = r.font
    if (r.italic) o.italic = true
    if (r.underline) o.underline = true
    if (r.strike) o.strike = true
    return o
  })
}