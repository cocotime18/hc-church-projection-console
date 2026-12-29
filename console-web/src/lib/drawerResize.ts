// T01：抽屉宽高夹取（纯函数，供背景/诗歌本抽屉拖拽与单测共用）

export const DRAWER_MIN_W = 300
export const DRAWER_MIN_H = 320

export function clampNum(v: number, lo: number, hi: number): number {
  const n = Number.isFinite(v) ? v : lo
  return Math.max(lo, Math.min(hi, Math.round(n)))
}

/** 背景抽屉默认宽：clamp(480px, 48vw, 880px)，同时不超过屏宽-16 */
export function defaultBgWidth(innerW: number): number {
  const w = clampNum(innerW * 0.48, 480, 880)
  return Math.min(w, Math.max(DRAWER_MIN_W, Math.floor(innerW) - 16))
}

/** 抽屉宽度上限（对齐过审方案）：MIN_W=300，MAX_W=min(floor(innerWidth*0.94), innerWidth-80) */
export function maxDrawerWidth(innerW: number): number {
  const iw = Number.isFinite(innerW) ? Math.floor(innerW) : 0
  return Math.max(DRAWER_MIN_W, Math.min(Math.floor(iw * 0.94), iw - 80))
}

/** 拖拽宽：min 300，max min(floor(innerWidth*0.94), innerWidth-80)（保证右缘留出蒙层/边缘） */
export function clampDrawerWidth(v: number, innerW: number): number {
  return clampNum(v, DRAWER_MIN_W, maxDrawerWidth(innerW))
}

/** 抽屉高度上限（对齐过审方案）：MIN_H=320，MAX_H=innerHeight-8（底部留 8px 间距） */
export function maxDrawerHeight(innerH: number): number {
  const ih = Number.isFinite(innerH) ? Math.floor(innerH) : 0
  return Math.max(DRAWER_MIN_H, ih - 8)
}

/** 拖拽/持久化自定义高度夹取：min 320，max innerHeight-8 */
export function clampDrawerHeight(v: number, innerH: number): number {
  return clampNum(v, DRAWER_MIN_H, maxDrawerHeight(innerH))
}

/** 背景抽屉默认全高（未拖过高度时保持 CSS 全高；重置时落 defaultValue=innerHeight） */
export function defaultBgHeight(innerH: number): number {
  const ih = Number.isFinite(innerH) ? Math.floor(innerH) : 0
  return Math.max(DRAWER_MIN_H, ih)
}

/** 诗歌本抽屉默认宽：与 CSS `min(960px, 84vw)` 对齐的宽抽屉（420 会把右侧歌词列挤没） */
export function defaultSongWidth(innerW: number): number {
  const iw = Number.isFinite(innerW) ? Math.floor(innerW) : 0
  const want = Math.min(960, Math.floor(iw * 0.84))
  return clampDrawerWidth(Math.max(DRAWER_MIN_W, want), iw)
}

/** 旧版默认宽 420（会把歌词列隐藏）→ 新默认 960 的一次性迁移判据 */
export const OLD_SONG_DEFAULT_W = 420

export function migrateSongWidth(stored: number | null, innerW: number): number {
  const def = defaultSongWidth(innerW)
  if (stored == null || !Number.isFinite(stored)) return def
  // 老版本未拖拽时默认 420，会触发歌词列隐藏；读回时按未设置迁移到新宽抽屉。
  if (stored <= OLD_SONG_DEFAULT_W + 20) return def
  return clampDrawerWidth(stored, innerW)
}

/** 双击把手恢复背景抽屉默认尺寸（width/height/localStorage 用同一份默认值） */
export function resetBgDrawerSize(innerW: number, innerH: number): { width: number; height: number; heightFull: boolean } {
  return { width: defaultBgWidth(innerW), height: defaultBgHeight(innerH), heightFull: true }
}

/** 双击把手恢复诗歌本抽屉默认宽 */
export function resetSongDrawerWidth(innerW: number): number {
  return defaultSongWidth(innerW)
}

/** 从 localStorage 读数字（坏值/缺省返回 null，用于区分“未存”与“存了默认全高”） */
export function readStoredNumOrNull(get: (k: string) => string | null, key: string): number | null {
  try {
    const raw = get(key)
    if (raw == null || raw === '') return null
    const n = Number(raw)
    return Number.isFinite(n) ? n : null
  } catch {
    return null
  }
}

/**
 * 解析持久化的背景高度：
 * - 未存/坏值 → 默认全高（CSS height:100%）
 * - 等于当前视口高（默认值写入 localStorage 的复位哨兵）→ 默认全高
 * - 其它值 → 按自定义高度夹到 320..innerHeight-8
 */
export function resolveStoredBgHeight(raw: number | null, innerH: number): { height: number; heightFull: boolean } {
  const full = defaultBgHeight(innerH)
  if (raw == null || !Number.isFinite(raw)) return { height: full, heightFull: true }
  if (Math.round(raw) === full) return { height: full, heightFull: true }
  return { height: clampDrawerHeight(raw, innerH), heightFull: false }
}

/** 左缘拖拽（右侧抽屉）：宽度 = 窗口宽 - clientX */
export function widthFromLeftEdge(clientX: number, innerW: number): number {
  return clampDrawerWidth(innerW - clientX, innerW)
}

/** 右缘拖拽（背景左抽屉）：宽度 = clientX - 抽屉 left(默认 0) */
export function widthFromRightEdge(clientX: number, innerW: number, left = 0): number {
  return clampDrawerWidth(clientX - left, innerW)
}

/** 从 localStorage 读数字（坏值/缺省回退 fallback） */
export function readStoredNum(get: (k: string) => string | null, key: string, fallback: number, clamp: (n: number) => number): number {
  try {
    const raw = get(key)
    if (raw == null || raw === '') return clamp(fallback)
    const n = Number(raw)
    if (!Number.isFinite(n)) return clamp(fallback)
    return clamp(n)
  } catch {
    return clamp(fallback)
  }
}