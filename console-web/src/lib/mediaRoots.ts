// 素材文件夹（data/materials.json → roots）的纯前端合并/规范化逻辑。
// 默认与旧版一致：视频 D:/date/video、图片 D:/date/image；用户可在设置里换成任意本机文件夹。

export interface MaterialRoot {
  key: string
  label: string
  path: string
}

export const DEFAULT_MEDIA_ROOTS: MaterialRoot[] = [
  { key: 'app', label: '本机素材总库', path: 'D:/date/video' },
  { key: 'img', label: '素材总库（图片）', path: 'D:/date/image' },
]

const DEFAULT_LABEL: Record<string, string> = {
  app: '本机素材总库',
  img: '素材总库（图片）',
}

/** 统一成正斜杠，并去掉多余结尾斜杠（Windows 盘根 C:/ 保留）。 */
export function normalizeDirPath(raw: unknown): string {
  const s = typeof raw === 'string' ? raw.trim().replace(/\\/g, '/') : ''
  if (!s) return ''
  const trimmed = s.replace(/\/+$/, '')
  if (!trimmed) return '/'
  if (trimmed.length === 2 && trimmed.endsWith(':')) return trimmed + '/'
  return trimmed
}

export function defaultMediaRoots(): MaterialRoot[] {
  return DEFAULT_MEDIA_ROOTS.map((r) => ({ ...r }))
}

export function findMediaRoot(roots: MaterialRoot[], key: string): MaterialRoot | undefined {
  return roots.find((r) => r.key === key)
}

function joinUnder(base: string, sub: string): string {
  return base.endsWith('/') ? `${base}${sub}` : `${base}/${sub}`
}

/** 本地资源存放路径（如 D:/date）→ 视频/图片两个扫描根（<root>/video、<root>/image）。 */
export function materialRootsForLocalRoot(localRoot: string, current?: unknown): MaterialRoot[] {
  const base = normalizeDirPath(localRoot)
  if (!base) return defaultMediaRoots()
  const curList = Array.isArray(current) ? current : []
  const labelOf = (key: string, fallback: string): string => {
    for (const it of curList) {
      if (!it || typeof it !== 'object') continue
      const r = it as Record<string, unknown>
      if (String(r.key ?? '') === key && typeof r.label === 'string' && r.label.trim()) return r.label.trim()
    }
    return fallback
  }
  return [
    { key: 'app', label: labelOf('app', '本机素材总库'), path: joinUnder(base, 'video') },
    { key: 'img', label: labelOf('img', '素材总库（图片）'), path: joinUnder(base, 'image') },
  ]
}

/** 从现有素材根反推本地资源存放路径（materials.json 缺失时兜底显示）。 */
export function localRootFromRoots(raw: unknown): string {
  const roots = mergeMediaRoots(raw)
  const app = findMediaRoot(roots, 'app')?.path || ''
  const m = /^(.*)\/video\/?$/i.exec(app)
  if (m && m[1]) return normalizeDirPath(m[1])
  return app ? normalizeDirPath(app) : 'D:/date'
}

/**
 * 把后端 roots（可能是旧格式/带对象/空）合并成完整的两项清单，并按 patch 覆盖 path。
 * - 保留原有 key/label 顺序；
 * - 缺 app / img 时补齐默认项；
 * - patch 里的空路径忽略，不覆盖现有值。
 */
export function mergeMediaRoots(raw: unknown, patch: Record<string, string> = {}): MaterialRoot[] {
  const out: MaterialRoot[] = []
  const seen = new Set<string>()
  const pushRoot = (key: string, label: unknown, path: unknown): void => {
    const k = key.trim()
    if (!k || seen.has(k)) return
    const p = normalizeDirPath(patch[k]) || normalizeDirPath(path)
    if (!p) return
    const l = typeof label === 'string' && label.trim() ? label.trim() : DEFAULT_LABEL[k] || k
    seen.add(k)
    out.push({ key: k, label: l, path: p })
  }

  if (Array.isArray(raw)) {
    for (const item of raw) {
      if (typeof item === 'string') continue
      if (!item || typeof item !== 'object') continue
      const r = item as Record<string, unknown>
      pushRoot(String(r.key ?? ''), r.label, r.path)
    }
  }

  for (const def of DEFAULT_MEDIA_ROOTS) {
    if (!seen.has(def.key)) pushRoot(def.key, def.label, normalizeDirPath(patch[def.key]) || def.path)
  }

  for (const [k, v] of Object.entries(patch)) {
    if (!seen.has(k)) pushRoot(k, DEFAULT_LABEL[k] || k, v)
  }
  return out
}