// 控制台舞台预览的「动态背景」前置判定（与 Rust preview_meta / 投影同口径）：
// - 视频节目（video/audio）的 src；
// - 文本/诗歌页的 pageBgs[page]（为空时回落 item.bg）；
// - 只有本地绝对路径且扩展名不是图片才先按视频起播，避免点击视频页时先闪一帧静态预览图。
export interface PreviewMeta {
  kind: string
  slot?: string
  videoSrc?: string
  hash?: string
  item?: number
  page?: number
}

const IMG_EXT = new Set(['jpg', 'jpeg', 'jfif', 'jpe', 'png', 'webp', 'gif', 'bmp'])

export function isLocalVideoPath(src: string): boolean {
  const s = String(src || '').trim()
  if (!s || /^https?:\/\//i.test(s)) return false
  const abs = /^[A-Za-z]:[\\/]/.test(s) || s.startsWith('/') || s.startsWith('\\\\')
  if (!abs) return false
  const m = /\.([A-Za-z0-9]+)(?:[?#].*)?$/.exec(s)
  return !!m && !IMG_EXT.has(m[1].toLowerCase())
}

/** 内存优化（2026-12-25）：舞台槽内 <img>/<video> 的稳定 key —— 不再拼自增的 slot.gen。
 *  旧实现每次 configureSlot 都 gen+=1 并写进 key → Vue 每次换页都把 <video> 销毁重建：
 *  视频解码器/帧缓冲重新分配，连续切页时 GPU 进程 Private 内存从 ~400MB 涨到 1.3GB、切页掉帧。
 *  复用同一元素只改 src（被配置的永远是当前不可见的后台槽，原地换源不会闪）。 */
export function slotMediaKey(kind: 'image' | 'video'): string {
  return kind === 'video' ? 'stage-video-el' : 'stage-img-el'
}

/** 翻槽后旧的（已不可见的）视频槽是否要卸载 src + load()：立刻释放 WebView2 的视频解码器/帧缓冲；
 *  不卸载的话被 pause 的 <video> 仍占着整段视频的解码资源。 */
export function shouldUnloadSlotVideo(kind: string, hasEl: boolean): boolean {
  return kind === 'video' && hasEl
}

/** rVFC（requestVideoFrameCallback）就绪门闩按「本帧 key」只注册一次：
 *  元素复用后不能再用常量 '1' 当标记，否则第 2 个视频起永远不再注册 rVFC（只能等 400ms 兜底）。 */
export function shouldArmVideoFrame(armedKey: string | undefined, key: string): boolean {
  return armedKey !== key
}

export function provisionalPreviewMeta(
  it: Record<string, unknown> | undefined,
  item: number,
  page: number,
): PreviewMeta | null {
  if (!it) return null
  const typ = String(it.type ?? '')
  const src = typeof it.src === 'string' ? it.src.trim() : ''
  if ((typ === 'video' || typ === 'audio') && isLocalVideoPath(src)) {
    return { kind: 'video', slot: 'item', videoSrc: src, item, page }
  }
  const bgs = Array.isArray(it.pageBgs) ? (it.pageBgs as unknown[]) : []
  const raw = String(bgs[page] ?? it.bg ?? '').trim()
  if (isLocalVideoPath(raw)) {
    return { kind: 'video', slot: 'bg', videoSrc: raw, item, page }
  }
  return null
}

/** 舞台预览视频默认自动起播：只要是视频页、meta 对应的正是当前页且未失败，就挂 <video> 真播（不再按需点按钮）。 */
export function shouldPlayPreviewVideo(
  m: PreviewMeta | null | undefined,
  item: number,
  page: number,
  failed = false,
): boolean {
  return !!m && m.kind === 'video' && !!m.videoSrc && m.item === item && m.page === page && !failed
}