// 模板取样（6.3 `saveCurTpl` 同口径）：把当前页「屏幕上真正生效」的样式存成模板。
// 旧版逐页导入 / 逐字编辑过的节目，屏幕上看的是字块自己的 fs/lh/x/y/color/align/font，
// item.style 是被块盖住的假值——只读 style 存出来的模板套到别的歌/新歌上「一点不变」。
import type { PlanItem, TplStyle, UiTemplate } from '../ipc/types'

type Block = Record<string, unknown>

const DEF_STYLE: TplStyle = {
  scale: 1,
  color: '#ffffff',
  shadow: 85,
  bgColor: '#000000',
  bgAlpha: 0,
  font: 'Microsoft YaHei',
  posY: 12,
  posX: 0,
  align: 'center',
  lineHeight: 1.36,
  dim: 0,
  titleOn: true,
}

function num(v: unknown, d: number): number {
  const n = Number(v)
  return v == null || v === '' || Number.isNaN(n) ? d : n
}

function textBlocks(arr: unknown): Block[] {
  if (!Array.isArray(arr)) return []
  return arr.filter(
    (b): b is Block => !!b && typeof b === 'object' && (!(b as Block).type || (b as Block).type === 'text'),
  )
}

function cleanFont(v: unknown): string {
  return String(v ?? '').replace(/["']/g, '').trim()
}

/** 当前页有没有可取样文字块（pageTextBlocks[pageIdx] 或自由排版 blocks）。
 *  没有时不能「更新模板」：继续回落 style 空壳会把模板清成默认值（fs/bold/位置全丢）。 */
export function tplCanSample(p: PlanItem | undefined, pageIdx: number): boolean {
  if (!p) return false
  const pages = Array.isArray(p.pageTextBlocks) ? (p.pageTextBlocks as unknown[]) : null
  const sampBlocks = pages && Array.isArray(pages[pageIdx]) ? textBlocks(pages[pageIdx]) : []
  if (sampBlocks.length) return true
  if (Array.isArray(p.blocks) && (p.blocks as unknown[]).length > 0) return true
  // 经文稿件没有字块：标题/正文样式就存在 item.titleStyle / item.style 里（是真实生效值，不是空壳）
  return String(p.type ?? '') === 'bible'
}

/** 把当前页的标题/主体样式 + 背景拼成一份模板（`base` 是被更新/新建的模板底子）。 */
export function tplSampleFromItem(base: UiTemplate, p: PlanItem | undefined, pageIdx: number): UiTemplate {
  const out: UiTemplate = { ...base, langs: { ...(base.langs ?? {}) }, at: Date.now() }
  // 没取样的字段沿用模板原值（shadow/scale/bgColor…），不能回落 item.titleStyle/style 空壳，
  // 也不能用 DEF_STYLE 把模板原有样式盖掉。
  const baseZh = out.langs?.zh ?? Object.values(out.langs ?? {})[0]
  const one: { title: TplStyle; body: TplStyle } = {
    title: { ...DEF_STYLE, ...(baseZh?.title ?? {}) },
    body: { ...DEF_STYLE, ...(baseZh?.body ?? {}) },
  }
  if (!p) {
    out.langs = { ...(out.langs ?? {}), zh: one }
    return out
  }

  const pages = Array.isArray(p.pageTextBlocks) ? (p.pageTextBlocks as unknown[]) : null
  const sampBlocks = pages && Array.isArray(pages[pageIdx]) ? textBlocks(pages[pageIdx]) : []
  const nameTxt = String(p.name ?? '').trim()
  const isT = (b: Block): boolean => b.role === 'title' || (!!nameTxt && String(b.text ?? '').trim() === nameTxt)

  if (sampBlocks.length) {
    const takeFrom = (dst: TplStyle, b: Block | null | undefined): void => {
      if (!b) return
      dst.lineHeight = num(b.lh, DEF_STYLE.lineHeight ?? 1.36)
      dst.posY = num(b.y, 0)
      dst.posX = num(b.x, 0)
      if (b.color) dst.color = String(b.color)
      if (b.align) dst.align = String(b.align)
    }
    // 一首歌的「歌名页」和「歌词页」是两页两套数：固定第 1 页当歌名、第 2 页当歌词取样，
    // 否则在歌词页点「更新模板」会把歌名页的字号/位置丢掉。
    const groups = (pages ?? []).filter(Array.isArray) as Block[][]
    const flatBlocks = Array.isArray(p.blocks) ? (p.blocks as Block[]) : []
    let titleBlk: Block | null = null
    let bodyBlk: Block | null = null
    if (groups.length > 1) {
      // 歌曲模板按“歌名页 + 歌词页”取样，不能只取当前页：
      // 在歌词页更新模板时，标题字号/位置也必须保留歌名页的实际样式。
      const titlePage = groups.find((g) =>
        g.some((b) => b && b.role === 'title' || (!!nameTxt && String(b.text ?? '').trim() === nameTxt)),
      )
      const bodyPage = groups.find((g) => g !== titlePage && g.some((b) => b && b.role !== 'title'))
      // 正文：当前页停在歌词页就用「当前这一页」的正文块（“用当前页更新模板”），
      // 当前停在歌名页才退到第一张歌词页。
      const curBodyBlk = sampBlocks.find((b) => !isT(b)) ?? null
      titleBlk =
        titlePage?.find((b) => b && b.role === 'title') ??
        titlePage?.find((b) => !!nameTxt && String(b.text ?? '').trim() === nameTxt) ??
        flatBlocks.find((b) => b && b.role === 'title') ??
        null
      bodyBlk =
        curBodyBlk ??
        bodyPage?.find((b) => b && b.role !== 'title') ??
        flatBlocks.find((b) => b && b.role === 'body') ??
        null
    } else {
      bodyBlk = sampBlocks.find((b) => !isT(b)) ?? sampBlocks[0] ?? null
      titleBlk = sampBlocks.find(isT) ?? flatBlocks.find((b) => b && b.role === 'title') ?? null
    }
    takeFrom(one.body, bodyBlk)
    if (titleBlk) takeFrom(one.title, titleBlk)
    // 6.3 tplPaintFonts / core one_font 同口径：一套模板只用一种字体（取正文块字体），
    // 标题、正文块统一成它；模板里 title.font 也存同一个值，避免模板预览和实际套用不一致。
    const bf = cleanFont(bodyBlk?.font) || cleanFont(titleBlk?.font)
    if (bf) {
      one.body.font = bf
      one.title.font = bf
    }
    if (bodyBlk && typeof bodyBlk.bold === 'boolean') one.body.bold = bodyBlk.bold
    if (titleBlk && typeof titleBlk.bold === 'boolean') one.title.bold = titleBlk.bold
    else if (typeof one.body.bold === 'boolean') one.title.bold = one.body.bold
    if (bodyBlk && Number(bodyBlk.fs) > 0) one.body.fs = Number(bodyBlk.fs)
    if (titleBlk && Number(titleBlk.fs) > 0) one.title.fs = Number(titleBlk.fs)
    if (!titleBlk && one.body.fs && pageIdx === 0) one.title.fs = one.title.fs || one.body.fs
  } else if (Array.isArray(p.blocks) && (p.blocks as unknown[]).length) {
    // 经文 / 自由排版这类没有分页字块数组的节目：真正生效的是 p.blocks 里的 title / body 块
    const take = (dst: TplStyle, b: Block | null | undefined): void => {
      if (!b) return
      dst.lineHeight = num(b.lh, DEF_STYLE.lineHeight ?? 1.36)
      dst.posY = num(b.y, 0)
      dst.posX = num(b.x, 0)
      if (b.color) dst.color = String(b.color)
      if (b.align) dst.align = String(b.align)
      if (Number(b.fs) > 0) dst.fs = Number(b.fs)
      if (typeof b.bold === 'boolean') dst.bold = b.bold
      const f = cleanFont(b.font)
      if (f) dst.font = f
    }
    const blocks = p.blocks as Block[]
    const tb = blocks.find((b) => b && b.role === 'title')
    const bb = blocks.find((b) => b && b.role === 'body') ?? blocks.find((b) => b && b.type !== 'img' && b.type !== 'shape' && b.role !== 'title')
    take(one.title, tb)
    take(one.body, bb)
    if (tb && tb.font) {
      one.title.font = cleanFont(tb.font)
      one.body.font = one.body.font || one.title.font
    }
  } else if (String(p.type ?? '') === 'bible') {
    // 经文稿件（verses + style/titleStyle，没有字块）：style/titleStyle 就是屏幕上真正生效的样式。
    // 只有经文允许回落到 item.style/titleStyle；歌曲/文本没字块时回落只会拿到默认空壳。
    const takeStyle = (dst: TplStyle, src: TplStyle | undefined): void => {
      if (!src) return
      const d = dst as Record<string, unknown>
      const s = src as Record<string, unknown>
      for (const k of ['fs', 'scale', 'posX', 'posY', 'lineHeight', 'shadow', 'dim', 'bgAlpha']) {
        const v = s[k]
        if (typeof v === 'number' && Number.isFinite(v)) d[k] = v
      }
      for (const k of ['color', 'align', 'bgColor']) {
        const v = s[k]
        if (typeof v === 'string' && v) d[k] = v
      }
      for (const k of ['bold', 'titleOn']) {
        const v = s[k]
        if (typeof v === 'boolean') d[k] = v
      }
      const f = cleanFont(s.font)
      if (f) dst.font = f
    }
    const ts = p.titleStyle as TplStyle | undefined
    const bs = p.style as TplStyle | undefined
    takeStyle(one.title, ts)
    takeStyle(one.body, bs)
    const bf = cleanFont(bs?.font) || cleanFont(ts?.font)
    if (bf) {
      one.body.font = bf
      one.title.font = bf
    }
  }

  out.langs = { ...(out.langs ?? {}), zh: one }
  // 另一语言没有样式时复制一份（6.3 同口径）
  const en = out.langs.en
  if (!en || (!en.body && !en.title)) out.langs.en = JSON.parse(JSON.stringify(one))
  if (p.bg) out.bg = String(p.bg)

  // 旧版整页式模板（6.3 `t.face.blocks`）：自由排版或 `_freeBlocks` 时把整页字块一起存进去，
  // 文字只留占位（role 回填时再填），字体统一成模板那一种；没有自由排版来源就删掉旧 face，
  // 与 6.3 `saveCurTpl` 完全同口径，避免拿普通排版页更新时残留上一版 face。
  const faceSrc =
    p.layout === 'free' && Array.isArray(p.blocks) && (p.blocks as unknown[]).length
      ? (p.blocks as Block[])
      : Array.isArray(p._freeBlocks) && (p._freeBlocks as unknown[]).length
        ? (p._freeBlocks as Block[])
        : null
  if (faceSrc) {
    const faceFont = cleanFont(one.body.font) || cleanFont(one.title.font) || 'Microsoft YaHei'
    out.face = {
      blocks: faceSrc.map((b) => {
        const c = JSON.parse(JSON.stringify(b ?? {})) as Block
        delete c.richByPage
        if (!c.type || c.type === 'text') {
          c.text = ''
          c.font = faceFont
        }
        return c
      }),
    }
  } else {
    delete out.face
  }
  return out
}