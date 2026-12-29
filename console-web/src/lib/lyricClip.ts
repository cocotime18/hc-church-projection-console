// W9b-2（A3）：顶栏「诗歌本」右键加歌的歌词解析（照 6.3 `08-library-bible-p1/p2/p5.js` 精简）：
// songNameFromClipText（首行《歌名》或 2–20 字不带标点的短句当歌名）/ sectionsFromText（空行分块 → 去署名行 → 每块 ≤4 行均分页）。
// 6.3 的宽度自适应重排（lyReflowSection/lyMergePage）未移植，v1.1 用「每页最多 4 行」均分近似。

/** 6.3 SL_CREDIT：作词/作曲/编曲…… 这类署名行不进歌词。 */
const SL_CREDIT =
  /^(作词|作曲|编曲|词曲|演唱|歌手|混音|和声|制作|监制|出品|发行|统筹|录音|吉他|键盘|鼓手|贝斯|弦乐|合唱|专辑|填词|谱曲|词|曲|作詞|編曲|詞曲|演唱|歌手|混音|和聲|製作|監製|發行|統籌|錄音|吉他|鍵盤|鼓手|貝斯|弦樂|合唱|專輯|填詞|譜曲|詞|曲)\s*[:：]/

const LYRIC_PUNCT_RE =
  /[\s\u3000\u0001，。！？、；：,.!?;:"“”‘’（）()《》〈〉【】〔〕…—–\-·~!@#$%^&*+=|\\/<>[\]{}]/g

/** 6.3 lyricNorm：去标点/空白、繁简常用字归一、小写（判断「这行是不是短歌名」用）。 */
export function lyricNorm(s: string): string {
  return String(s ?? '')
    .replace(/\u00a0/g, ' ')
    .replace(/祢/g, '你')
    .replace(/祂/g, '他')
    .replace(/妳/g, '你')
    .replace(/穌/g, '稣')
    .replace(/處/g, '处')
    .replace(/著/g, '着')
    .replace(/裡/g, '里')
    .replace(/裏/g, '里')
    .replace(LYRIC_PUNCT_RE, '')
    .toLowerCase()
}

/** 一页歌词（core `Section` 口径：no 1..9 或 null / label 空串 / lines）。 */
export interface ClipSection {
  label: string
  no: number | null
  lines: string[]
}

/** 6.3 lySplitPages：≤4 行一页；更多就均分（页数 = ceil(n/4)）。 */
function splitPages(lines: string[]): string[][] {
  const n = lines.length
  if (n <= 4) return n ? [lines] : []
  const pages = Math.ceil(n / 4)
  const base = Math.floor(n / pages)
  const rem = n % pages
  const out: string[][] = []
  let at = 0
  for (let p = 0; p < pages; p++) {
    const take = base + (p < rem ? 1 : 0)
    out.push(lines.slice(at, at + take))
    at += take
  }
  return out
}

/** 6.3 songNameFromClipText：首行带书名号，或第一行是 2–20 字不带歌词标点的短句（且下面还有歌词）→ 当歌名。 */
export function songNameFromClipText(text: string): string {
  const lines = String(text || '')
    .replace(/\r/g, '')
    .split('\n')
    .map((s) => s.trim())
    .filter(Boolean)
  const first = lines[0] || ''
  const m = first.match(/^[《〈](.{1,40})[》〉]$/)
  if (m) return m[1].trim()
  if (lines.length >= 2) {
    const cand = first
      .replace(/^(歌名|歌曲|曲名|诗歌)\s*[:：]\s*/, '')
      .replace(/[《》〈〉]/g, '')
      .trim()
    if (cand.length >= 2 && cand.length <= 20 && !/[，。！？；,.!?;：:、]/.test(cand) && lyricNorm(cand).length >= 2) return cand
  }
  return ''
}

/** 6.3 sectionsFromText（精简）：空行分块 → 每块去署名行/首块去《歌名》行 → 每块按 ≤4 行均分页。 */
export function sectionsFromText(text: string): ClipSection[] {
  const t = String(text || '')
    .replace(/\r\n/g, '\n')
    .replace(/\u3000/g, ' ')
    .trim()
  if (!t) return []
  const blocks: { label: string; lines: string[] }[] = []
  t.split(/\n\s*\n+/).forEach((block, bi) => {
    const keep: string[] = []
    block
      .split('\n')
      .map((x) => x.trim())
      .filter(Boolean)
      .forEach((ln) => {
        if (SL_CREDIT.test(ln)) return
        if (bi === 0 && /^[《〈].{1,40}[》〉]$/.test(ln)) return
        keep.push(ln)
      })
    if (keep.length) blocks.push({ label: '', lines: keep })
  })
  if (!blocks.length) {
    const lines = t
      .split('\n')
      .map((x) => x.trim())
      .filter(Boolean)
    if (lines.length) blocks.push({ label: '', lines })
  }
  const out: ClipSection[] = []
  for (const b of blocks) {
    for (const pg of splitPages(b.lines)) out.push({ label: b.label, no: out.length < 9 ? out.length + 1 : null, lines: pg })
  }
  return out
}