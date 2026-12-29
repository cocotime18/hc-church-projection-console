// 收藏（2026-12-28）：独立于场次持久化的收藏夹。
// - 可收藏：单页 / 整个节目（歌曲多页、经文） / 整个节目单（当前或首页场次）。
// - 保存时把页面预览抓到 data/favorites/<id>/ 里，原场次删除后收藏仍可看、可加载。
// - 加载走 core 的 plan.addItems（追加到当前节目单末尾并选中新项，不改原收藏）。
// - 支持文件夹分组（folders）：新建/改名/删除/排序，收藏可移入/移出文件夹；未分组放在最后。
// - 2026-12-28：右键菜单（上移/下移/复制/改名/删除/移动到文件夹）与大预览「编辑」进编辑台。
import { cmd } from '../ipc/core'
import { CMD } from '../ipc/commands'
import type { Snapshot } from '../ipc/types'
import { applyPush, closePanel, gotoNav, refreshState, showToast, store } from '../stores/console'
import { enterEditDesk } from '../stores/editDesk'

export type FavKind = 'page' | 'item' | 'plan' | 'session'

export interface FavEntry {
  id: string
  name: string
  kind: FavKind
  detail: string
  createdAt: number
  pageCount: number
  itemCount: number
  items: Record<string, unknown>[]
  thumbs: string[]
  previews: string[]
  /** 所属文件夹 id；'' 或缺失 = 未分组 */
  folderId?: string
  source?: { sessionId?: string; sessionName?: string }
}

export interface FavFolder {
  id: string
  name: string
  createdAt?: number
}

export interface FavData {
  favorites: FavEntry[]
  folders: FavFolder[]
}

export interface FavGroup {
  /** 文件夹 id；'' = 未分组 */
  key: string
  name: string
  folder: FavFolder | null
  items: FavEntry[]
}

/** 单个收藏最多抓取预览的页数（像祷告 67 页这种不把收藏存爆）。 */
export const FAV_PREVIEW_MAX_PAGES = 12

export function favKindLabel(f: Pick<FavEntry, 'kind' | 'pageCount' | 'itemCount'>): string {
  if (f.kind === 'page') return '单页'
  if (f.kind === 'item') return f.pageCount > 1 ? '多页' : '单页'
  return f.kind === 'plan' || f.kind === 'session' ? '节目单' : '收藏'
}

/** 收藏的有效分组 key：folderId 指向已存在的文件夹才有效，否则归「未分组」（''）。 */
export function favFolderKey(f: FavEntry, folders: FavFolder[]): string {
  const fid = String(f.folderId ?? '')
  if (!fid) return ''
  return folders.some((d) => d.id === fid) ? fid : ''
}

/** 列表按文件夹分组：文件夹按自身顺序，组内保持收藏列表顺序，未分组永远放最后（folders 为空时只有未分组一组）。 */
export function groupFavorites(favorites: FavEntry[], folders: FavFolder[]): FavGroup[] {
  const out: FavGroup[] = folders.map((d) => ({ key: d.id, name: d.name, folder: d, items: [] as FavEntry[] }))
  const byKey = new Map(out.map((g) => [g.key, g]))
  const rest: FavEntry[] = []
  for (const f of favorites) {
    const key = favFolderKey(f, folders)
    if (key && byKey.has(key)) byKey.get(key)!.items.push(f)
    else rest.push(f)
  }
  out.push({ key: '', name: '未分组', folder: null, items: rest })
  return out
}

/** 同组内相邻项（上移/下移菜单的可用性判断；后端 fav.move 也是同组内交换）。 */
export function favNeighbors(
  favorites: FavEntry[],
  folders: FavFolder[],
  id: string,
): { prevId: string | null; nextId: string | null; key: string } {
  const pos = favorites.findIndex((f) => f.id === id)
  if (pos < 0) return { prevId: null, nextId: null, key: '' }
  const keys = favorites.map((f) => favFolderKey(f, folders))
  const k = keys[pos]
  let prevId: string | null = null
  let nextId: string | null = null
  for (let i = pos - 1; i >= 0; i--) {
    if (keys[i] === k) {
      prevId = favorites[i].id
      break
    }
  }
  for (let i = pos + 1; i < favorites.length; i++) {
    if (keys[i] === k) {
      nextId = favorites[i].id
      break
    }
  }
  return { prevId, nextId, key: k }
}

function previewUrl(item: number, page: number): string {
  const rev = store.ui.revision
  const seq = store.planSeq ?? 0
  const sess = store.currentSession || ''
  return `http://hcimg.localhost/preview/${item}/${page}?v=${rev}&s=${seq}&c=${sess}`
}

async function captureOne(item: number, page: number): Promise<{ thumb: string; prev: string } | null> {
  try {
    const r = await fetch(previewUrl(item, page), { cache: 'no-store' })
    if (!r.ok) return null
    const blob = await r.blob()
    const bmp = await createImageBitmap(blob)
    const draw = (w: number, h: number, q: number): string => {
      const c = document.createElement('canvas')
      c.width = w
      c.height = h
      const ctx = c.getContext('2d')
      if (!ctx) return ''
      ctx.drawImage(bmp, 0, 0, w, h)
      return c.toDataURL('image/jpeg', q)
    }
    const prev = draw(960, 540, 0.82)
    const thumb = draw(320, 180, 0.78)
    try { bmp.close() } catch { /* ignore */ }
    return thumb && prev ? { thumb, prev } : null
  } catch {
    return null
  }
}

async function capturePages(item: number, pages: number[]): Promise<{ thumbs: string[]; previews: string[] }> {
  const thumbs: string[] = []
  const previews: string[] = []
  for (const p of pages.slice(0, FAV_PREVIEW_MAX_PAGES)) {
    const one = await captureOne(item, p)
    thumbs.push(one?.thumb ?? '')
    previews.push(one?.prev ?? '')
  }
  return { thumbs, previews }
}

export async function listFavData(): Promise<FavData> {
  try {
    const r = await cmd<{ ok?: boolean; favorites?: FavEntry[]; folders?: FavFolder[] }>('fav.list')
    const favorites = Array.isArray(r?.favorites) ? r.favorites : []
    const folders = Array.isArray(r?.folders)
      ? r.folders.filter((d): d is FavFolder => !!d && typeof d.id === 'string' && typeof d.name === 'string')
      : []
    return { favorites, folders }
  } catch {
    return { favorites: [], folders: [] }
  }
}

export async function listFavorites(): Promise<FavEntry[]> {
  return (await listFavData()).favorites
}

export interface SaveFavOpts {
  kind: FavKind
  itemIndex?: number
  page?: number
  sessionId?: string
  /** 首页场次收藏时可传的封面图 dataURL（作为无渲染预览的替代） */
  name?: string
  /** 收藏到指定文件夹（缺省 = 未分组） */
  folderId?: string
}

export async function saveFavorite(opts: SaveFavOpts): Promise<FavEntry | null> {
  if (store.mock) {
    showToast('演示模式不能收藏', 'info')
    return null
  }
  try {
    let thumbs: string[] = []
    let previews: string[] = []
    if (opts.kind === 'page' && opts.itemIndex != null && opts.page != null) {
      const one = await captureOne(opts.itemIndex, opts.page)
      if (one) {
        thumbs = [one.thumb]
        previews = [one.prev]
      }
    } else if (opts.kind === 'item' && opts.itemIndex != null) {
      const pc = store.ui.items?.[opts.itemIndex]?.pageCount ?? store.ui.pageCount ?? 1
      const pages = Array.from({ length: Math.max(1, Math.min(pc, FAV_PREVIEW_MAX_PAGES)) }, (_, i) => i)
      const cap = await capturePages(opts.itemIndex, pages)
      thumbs = cap.thumbs
      previews = cap.previews
    } else if (opts.kind === 'plan') {
      const n = store.ui.itemCount ?? 0
      if (n <= 0) {
        showToast('当前节目单是空的，没有可收藏的内容', 'info')
        return null
      }
      const cap = await capturePages(0, [0])
      thumbs = cap.thumbs
      previews = cap.previews
    }
    const args: Record<string, unknown> = { kind: opts.kind, thumbs, previews }
    if (opts.itemIndex != null) args.item = opts.itemIndex
    if (opts.page != null) args.page = opts.page
    if (opts.sessionId) args.sessionId = opts.sessionId
    if (opts.name) args.name = opts.name
    if (opts.folderId !== undefined) args.folderId = opts.folderId
    args.sessionName = store.ui.name || store.plan?.name || ''
    const r = await cmd<{ ok?: boolean; favorite?: FavEntry }>('fav.save', args)
    const fav = r?.favorite ?? null
    if (fav) showToast(`已收藏「${fav.name}」${fav.detail ? '（' + fav.detail + '）' : ''}`, 'info')
    return fav
  } catch (e) {
    showToast('收藏失败：' + String((e as Error)?.message ?? e), 'error')
    return null
  }
}

export async function deleteFavorite(id: string): Promise<boolean> {
  try {
    await cmd('fav.delete', { id })
    return true
  } catch (e) {
    showToast('删除收藏失败：' + String((e as Error)?.message ?? e), 'error')
    return false
  }
}

async function runFav<T>(name: string, args: Record<string, unknown>, failLabel: string): Promise<T | null> {
  try {
    return await cmd<T>(name, args)
  } catch (e) {
    showToast(`${failLabel}：` + String((e as Error)?.message ?? e), 'error')
    return null
  }
}

export async function renameFavorite(id: string, name: string): Promise<boolean> {
  const r = await runFav<{ favorite?: FavEntry }>('fav.rename', { id, name }, '收藏改名失败')
  return !!r?.favorite
}

export async function moveFavorite(id: string, dir: 'up' | 'down'): Promise<boolean> {
  const r = await runFav<{ moved?: boolean }>('fav.move', { id, dir }, '移动收藏失败')
  return !!r
}

export async function setFavoriteFolder(id: string, folderId: string): Promise<boolean> {
  const r = await runFav<{ ok?: boolean }>('fav.setFolder', { id, folderId }, '移动收藏失败')
  return !!r
}

export async function copyFavorite(id: string): Promise<FavEntry | null> {
  const r = await runFav<{ favorite?: FavEntry }>('fav.copy', { id }, '复制收藏失败')
  return r?.favorite ?? null
}

export async function createFavFolder(name: string): Promise<FavFolder | null> {
  const r = await runFav<{ folder?: FavFolder }>('fav.folder.create', { name }, '新建文件夹失败')
  return r?.folder ?? null
}

export async function renameFavFolder(id: string, name: string): Promise<boolean> {
  const r = await runFav<{ folder?: FavFolder }>('fav.folder.rename', { id, name }, '文件夹改名失败')
  return !!r?.folder
}

export async function deleteFavFolder(id: string): Promise<boolean> {
  const r = await runFav<{ moved?: number }>('fav.folder.delete', { id }, '删除文件夹失败')
  if (r) showToast(r.moved ? `已删除文件夹，里面 ${r.moved} 条收藏移回未分组` : '已删除文件夹', 'info')
  return !!r
}

export async function moveFavFolder(id: string, dir: 'up' | 'down'): Promise<boolean> {
  const r = await runFav<{ moved?: boolean }>('fav.folder.move', { id, dir }, '移动文件夹失败')
  return !!r
}

/** 把收藏加载到当前场次末尾并选中它（复制粘贴中转站）。 */
export async function loadFavorite(f: FavEntry): Promise<boolean> {
  try {
    const items = Array.isArray(f.items) ? f.items : []
    if (!items.length) {
      showToast('这条收藏里没有可添加的内容', 'info')
      return false
    }
    await cmd(CMD.planAddItems, { items })
    showToast(
      items.length > 1
        ? `已把收藏「${f.name}」的 ${items.length} 项添加到当前场次`
        : `已把收藏「${f.name}」加载到当前场次`,
      'info',
    )
    return true
  } catch (e) {
    showToast('加载收藏失败：' + String((e as Error)?.message ?? e), 'error')
    return false
  }
}

/**
 * 收藏「编辑」：把这条收藏加载到当前场次末尾 → 切到预览所在页 → 关闭收藏面板 → 进入编辑台。
 * 后续在编辑台改完点「保存退出」，改动写回当前场次（不写回收藏本身）。
 */
export async function editFavoriteInDesk(f: FavEntry, page = 0): Promise<boolean> {
  if (store.mock) {
    showToast('演示模式不能编辑收藏', 'info')
    return false
  }
  if (store.screen !== 'main') {
    showToast('先在首页打开一个场次，再编辑收藏', 'info')
    return false
  }
  const items = Array.isArray(f.items) ? f.items : []
  if (!items.length) {
    showToast('这条收藏里没有可编辑的内容', 'info')
    return false
  }
  try {
    const start = Number(store.ui.itemCount ?? store.plan?.items?.length ?? 0)
    await cmd(CMD.planAddItems, { items })
    const multiItem = items.length > 1
    const target = multiItem ? 0 : Math.max(0, Math.floor(Number(page) || 0))
    await gotoNav(start, target)
    // 桥线程的 state/snapshot 推送是 50ms 合并的：进编辑台前主动同步一次，避免编辑到旧项/旧页
    await refreshState()
    try {
      const snap = await cmd<Snapshot>(CMD.snapshot)
      if (snap && typeof snap === 'object') applyPush({ kind: 'snapshot', data: snap })
    } catch {
      /* 拿不到快照时等后续 push 兜底 */
    }
    closePanel()
    enterEditDesk()
    return true
  } catch (e) {
    showToast('进入编辑失败：' + String((e as Error)?.message ?? e), 'error')
    return false
  }
}

/** 右键快捷：收藏当前节目单（整个场次）。 */
export async function favCurrentPlan(): Promise<void> {
  await saveFavorite({ kind: 'plan' })
}