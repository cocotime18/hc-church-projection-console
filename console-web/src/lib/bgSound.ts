// 背景视频音轨设置（settings.bgSound）的共享纯函数：键口径与 Rust hc-display::media::bg_path_key、6.3 旧版一致。
// 投影端/控制台预览/页面卡右键/素材抽屉/播放控制条都按同一套键读写，避免一处开启、另一处看不到。

/** 6.3 bgPathKey：去 file:/// 前缀并解码 %XX → 反斜杠转 / → 小写。 */
export function bgPathKey(raw: string): string {
  let s = String(raw ?? '').trim()
  if (!s) return ''
  if (/^file:\/\/\//i.test(s)) {
    try {
      s = decodeURI(s.slice(8))
    } catch {
      s = s.slice(8)
    }
  }
  return s.replace(/\\/g, '/').toLowerCase()
}

/** 当前页实际生效的背景路径：pageBgs[page] 非空优先，否则回退 item.bg（与 PageWall / Rust RenderDoc.bg 同口径）。 */
export function planPageBg(it: Record<string, unknown> | undefined, page: number): string {
  if (!it) return ''
  const arr = Array.isArray(it.pageBgs) ? (it.pageBgs as unknown[]) : []
  const pb = typeof arr[page] === 'string' ? String(arr[page]).trim() : ''
  return pb || String(it.bg ?? '').trim()
}

export function isVideoPath(p: string): boolean {
  return /\.(mp4|webm|mov|m4v|mkv|avi)(?:$|[?#])/i.test(String(p ?? ''))
}

/** 整个节目是否含任何可见文字（文本行 / 字块 / 逐页文本 / 诗歌分段 / 经文）。只看内容，不看节目名。 */
export function itemHasVisibleText(it: Record<string, unknown> | undefined): boolean {
  if (!it) return false
  const has = (v: unknown): boolean => typeof v === 'string' && v.trim().length > 0
  if (Array.isArray(it.lines) && it.lines.some(has)) return true
  if (Array.isArray(it.pageTextBlocks)) {
    for (const page of it.pageTextBlocks) {
      if (!Array.isArray(page)) continue
      for (const b of page) {
        if (b && typeof b === 'object') {
          if (has((b as Record<string, unknown>).text)) return true
        } else if (has(b)) return true
      }
    }
  }
  if (Array.isArray(it.blocks)) {
    for (const b of it.blocks) {
      if (!b || typeof b !== 'object') continue
      const bb = b as Record<string, unknown>
      if ((!bb.type || String(bb.type) === 'text') && has(bb.text)) return true
    }
  }
  if (Array.isArray(it.sections)) {
    for (const s of it.sections) {
      if (!s || typeof s !== 'object') continue
      const ls = (s as Record<string, unknown>).lines
      if (Array.isArray(ls) && ls.some(has)) return true
    }
  }
  if (Array.isArray(it.verses)) {
    for (const v of it.verses) {
      if (v && typeof v === 'object') {
        if (has((v as Record<string, unknown>).t)) return true
      } else if (has(v)) return true
    }
  }
  return false
}

/**
 * 日常背景页不显示底部播放条：歌曲/经文/普通文本等内容页，哪怕整项某页暂时没字，也按内容页处理不显示播放条。
 * 只有「空白文本页 + 背景视频」（如现场「1111」那种整项没有任何文字、专门放视频的页）才保留背景视频播放条。
 * 单独视频/音频节目由 MediaBar 的 itemMedia 分支显示，不在这里判断。
 */
export function isBareBackgroundVideoPage(it: Record<string, unknown> | undefined): boolean {
  if (!it) return false
  const type = String(it.type ?? 'text')
  if (type === 'video' || type === 'audio' || type === 'image') return false
  if (!['text', 'poem', 'bible', 'song', ''].includes(type)) return false
  return !itemHasVisibleText(it)
}

export function normalizeBgSoundMap(raw: unknown): Record<string, boolean> {
  const out: Record<string, boolean> = {}
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return out
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (k && v === true) out[k] = true
  }
  return out
}

/** settings.bgSound 是否开启：允许传入解析后的绝对路径与原始 src 两套候选键（与 Rust bg_sound_enabled 一致）。 */
export function isBgSoundOn(settings: unknown, ...paths: string[]): boolean {
  const map = normalizeBgSoundMap(settings && typeof settings === 'object' ? (settings as Record<string, unknown>).bgSound : null)
  for (const p of paths) {
    const k = bgPathKey(p)
    if (k && map[k] === true) return true
  }
  return false
}

/** 生成新的 bgSound 映射（不修改入参）：只写 true 项，关闭则删除键（与 PageWall / BgDrawer 原逻辑一致）。 */
export function setBgSoundInMap(current: unknown, path: string, on: boolean): Record<string, boolean> {
  const next = normalizeBgSoundMap(current)
  const k = bgPathKey(path)
  if (!k) return next
  if (on) next[k] = true
  else delete next[k]
  return next
}