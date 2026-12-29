// A2/A5（W9c）：常用本地媒体记录 / 在线链接记录 —— 6.3 11-media-ppt-links-p1/p2 的本地记录与在线链接逻辑移植。
// 落盘：data/local-media.json（{version,music:[{id,name,path,at}],video:[…]}）、data/online-links.json（{version,music:[{id,name,url,at}],video:[…]}）。
// 读写走 Tauri 命令（apps/hc-console-ui/src/records.rs）：media_records_load / media_records_save / path_exists / open_ext_url。
import { invoke, isTauri } from '@tauri-apps/api/core'

export type MediaKind = 'music' | 'video'
export interface LocalRec { id: string; name: string; path: string; at: number }
export interface OnlineRec { id: string; name: string; url: string; at: number }
export interface RecFile<T> { version: number; music: T[]; video: T[] }

export const LOCAL_MEDIA_LIMIT = 10
export const ONLINE_LINK_LIMIT = 10
const LOCAL_SHOW_FRONT_KEY = 'localShowFront'

// ---------- 本地媒体记录（6.3 11-media-ppt-links-p1.js） ----------
const normalizeLocalPath = (raw: unknown): string => String(raw ?? '').trim()
const localPathKey = (raw: unknown): string => normalizeLocalPath(raw).replace(/\\/g, '/').toLowerCase()

export function localNameFromPath(filePath: string, fallbackName?: string, kind: MediaKind = 'music'): string {
  let name = String(fallbackName || '').trim().replace(/\.[^.]+$/, '')
  if (!name) {
    const parts = String(filePath || '').split(/[\\/]/)
    name = (parts[parts.length - 1] || '').replace(/\.[^.]+$/, '')
  }
  return (name || (kind === 'video' ? '本地视频' : '本地音乐')).slice(0, 60)
}

export function getLocalShowFront(): boolean {
  try {
    return localStorage.getItem(LOCAL_SHOW_FRONT_KEY) !== '0'
  } catch {
    return true
  }
}
export function setLocalShowFront(on: boolean): void {
  try {
    localStorage.setItem(LOCAL_SHOW_FRONT_KEY, on ? '1' : '0')
  } catch {
    /* 无存储时忽略 */
  }
}

async function loadRaw<T>(kind: 'local' | 'online'): Promise<RecFile<T>> {
  if (isTauri()) {
    try {
      const v = await invoke<RecFile<T>>('media_records_load', { kind })
      if (v && typeof v === 'object') {
        return { version: Number(v.version) || 1, music: Array.isArray(v.music) ? v.music : [], video: Array.isArray(v.video) ? v.video : [] }
      }
    } catch {
      /* 读不到 → 空 */
    }
  }
  return { version: 1, music: [], video: [] }
}

async function writeRaw<T>(kind: 'local' | 'online', data: RecFile<T>): Promise<boolean> {
  if (!isTauri()) return true
  try {
    await invoke('media_records_save', { kind, value: data })
    return true
  } catch {
    return false
  }
}

export async function loadLocalMedia(): Promise<RecFile<LocalRec>> {
  const raw = await loadRaw<LocalRec>('local')
  const clean = (list: LocalRec[], kind: MediaKind): LocalRec[] => {
    const seen = new Set<string>()
    return (Array.isArray(list) ? list : [])
      .map((x, i) => {
        const p = normalizeLocalPath(x && x.path)
        if (!p) return null
        const key = localPathKey(p)
        if (seen.has(key)) return null
        seen.add(key)
        return {
          id: String((x && x.id) || 'l' + Date.now().toString(36) + i),
          name: String((x && x.name) || '').trim().slice(0, 60) || localNameFromPath(p, '', kind),
          path: p,
          at: Number((x && x.at) || 0) || Date.now(),
        }
      })
      .filter((x): x is LocalRec => !!x)
      .sort((a, b) => b.at - a.at)
      .slice(0, LOCAL_MEDIA_LIMIT)
  }
  return { version: 1, music: clean(raw.music, 'music'), video: clean(raw.video, 'video') }
}

export async function localRecordCount(kind: MediaKind): Promise<number> {
  const d = await loadLocalMedia()
  return (d[kind] || []).length
}

export async function saveLocalRecord(kind: MediaKind, rawPath: string, name?: string): Promise<{ ok: boolean; reason?: string; updated?: boolean }> {
  const p = normalizeLocalPath(rawPath)
  if (!p) return { ok: false, reason: 'bad' }
  const data = await loadLocalMedia()
  const list = data[kind] || (data[kind] = [])
  const key = localPathKey(p)
  const found = list.find((x) => localPathKey(x.path) === key)
  if (found) {
    if (name) found.name = String(name).trim().slice(0, 60)
    found.at = Date.now()
    list.splice(list.indexOf(found), 1)
    list.unshift(found)
    await writeRaw('local', data)
    return { ok: true, updated: true }
  }
  if (list.length >= LOCAL_MEDIA_LIMIT) return { ok: false, reason: 'full' }
  const rec: LocalRec = {
    id: 'l' + Date.now().toString(36) + Math.random().toString(36).slice(2, 6),
    name: String(name || '').trim().slice(0, 60) || localNameFromPath(p, '', kind),
    path: p,
    at: Date.now(),
  }
  list.unshift(rec)
  if (!(await writeRaw('local', data))) {
    const idx = list.indexOf(rec)
    if (idx >= 0) list.splice(idx, 1)
    return { ok: false, reason: 'write' }
  }
  return { ok: true }
}

export async function deleteLocalRecord(kind: MediaKind, id: string): Promise<LocalRec | null> {
  const data = await loadLocalMedia()
  const list = data[kind] || []
  const idx = list.findIndex((x) => x.id === id)
  if (idx < 0) return null
  const rec = list[idx]
  list.splice(idx, 1)
  await writeRaw('local', data)
  return rec
}

export async function saveLocalRecordName(kind: MediaKind, id: string, name: string): Promise<void> {
  const data = await loadLocalMedia()
  const rec = (data[kind] || []).find((x) => x.id === id)
  if (!rec) return
  rec.name = String(name || '').trim().slice(0, 60) || localNameFromPath(rec.path, '', kind)
  await writeRaw('local', data)
}

export async function localFileExists(path: string): Promise<boolean> {
  const p = normalizeLocalPath(path)
  if (!p) return false
  if (!isTauri()) return false
  try {
    return await invoke<boolean>('path_exists', { path: p })
  } catch {
    return false
  }
}

// ---------- 在线链接记录（6.3 11-media-ppt-links-p1/p2.js） ----------
export function normalizeOnlineLinkUrl(raw: unknown): string {
  try {
    const u = new URL(String(raw ?? '').trim())
    if (!/^https?:$/i.test(u.protocol)) return ''
    return u.href
  } catch {
    return ''
  }
}

export function isDirectOnlineLink(kind: MediaKind, raw: unknown): boolean {
  const url = String(raw ?? '').trim()
  return kind === 'video'
    ? /\.(mp4|webm|mov|m4v|ogv|ogg)(?:[?#]|$)/i.test(url)
    : /\.(mp3|m4a|aac|wav|ogg|flac|opus)(?:[?#]|$)/i.test(url)
}

export function defaultOnlineLinkName(raw: unknown, kind: MediaKind): string {
  const isVideo = kind === 'video'
  try {
    const u = new URL(String(raw ?? '').trim())
    const host = u.hostname.replace(/^www\./i, '').toLowerCase()
    if (host === 'mp.weixin.qq.com' || host === 'weixin.qq.com') {
      if (/appmsgalbum/i.test(u.pathname + u.search)) return isVideo ? '微信视频专辑' : '微信音乐专辑'
      return isVideo ? '微信视频链接' : '微信音乐链接'
    }
    if (host.includes('music.163.com')) return '网易云音乐'
    if (host.includes('y.qq.com') || host === 'qq.com') return 'QQ音乐'
    if (host.includes('bilibili.com') || host === 'b23.tv') return '哔哩哔哩视频'
    if (host.includes('douyin.com') || host === 'v.douyin.com') return '抖音视频'
    if (host.includes('youtube.com') || host === 'youtu.be') return 'YouTube'
    if (host.includes('v.qq.com')) return '腾讯视频'
    if (host.includes('youku.com')) return '优酷视频'
    let last = u.pathname.split('/').filter(Boolean).pop() || ''
    last = decodeURIComponent(last).replace(/\.(mp3|m4a|aac|wav|ogg|flac|opus|mp4|webm|mov|m4v|ogv)$/i, '')
    if (last && !/^(index|play|getvoice|download|music|video|watch)$/i.test(last) && last.length <= 40) return last
    return isVideo ? '在线视频' : '在线音乐'
  } catch {
    return isVideo ? '在线视频' : '在线音乐'
  }
}

export async function loadOnlineLinks(): Promise<RecFile<OnlineRec>> {
  const raw = await loadRaw<OnlineRec>('online')
  const clean = (list: OnlineRec[], kind: MediaKind): OnlineRec[] => {
    const seen = new Set<string>()
    return (Array.isArray(list) ? list : [])
      .map((x, i) => {
        const url = normalizeOnlineLinkUrl(x && x.url)
        if (!url) return null
        const key = url.toLowerCase()
        if (seen.has(key)) return null
        seen.add(key)
        return {
          id: String((x && x.id) || 'r' + Date.now().toString(36) + i),
          name: String((x && x.name) || '').trim().slice(0, 40) || defaultOnlineLinkName(url, kind),
          url,
          at: Number((x && x.at) || 0) || Date.now(),
        }
      })
      .filter((x): x is OnlineRec => !!x)
      .sort((a, b) => b.at - a.at)
      .slice(0, ONLINE_LINK_LIMIT)
  }
  return { version: 1, music: clean(raw.music, 'music'), video: clean(raw.video, 'video') }
}

export async function saveOnlineLink(kind: MediaKind, raw: string, name: string): Promise<{ ok: boolean; reason?: string; record?: OnlineRec; updated?: boolean }> {
  const url = normalizeOnlineLinkUrl(raw)
  if (!url) return { ok: false, reason: 'bad' }
  const data = await loadOnlineLinks()
  const list = data[kind] || (data[kind] = [])
  const norm = url.toLowerCase()
  const found = list.find((x) => x.url.toLowerCase() === norm)
  if (found) {
    if (name) found.name = String(name).trim().slice(0, 40)
    found.at = Date.now()
    list.splice(list.indexOf(found), 1)
    list.unshift(found)
    await writeRaw('online', data)
    return { ok: true, record: found, updated: true }
  }
  if (list.length >= ONLINE_LINK_LIMIT) return { ok: false, reason: 'full' }
  const record: OnlineRec = {
    id: 'r' + Date.now().toString(36) + Math.random().toString(36).slice(2, 6),
    name: String(name || '').trim().slice(0, 40) || defaultOnlineLinkName(url, kind),
    url,
    at: Date.now(),
  }
  list.unshift(record)
  if (!(await writeRaw('online', data))) {
    const idx = list.indexOf(record)
    if (idx >= 0) list.splice(idx, 1)
    return { ok: false, reason: 'write' }
  }
  return { ok: true, record }
}

export async function deleteOnlineRecord(kind: MediaKind, id: string): Promise<OnlineRec | null> {
  const data = await loadOnlineLinks()
  const list = data[kind] || []
  const idx = list.findIndex((x) => x.id === id)
  if (idx < 0) return null
  const rec = list[idx]
  list.splice(idx, 1)
  await writeRaw('online', data)
  return rec
}

export async function saveOnlineRecordName(kind: MediaKind, id: string, name: string): Promise<void> {
  const data = await loadOnlineLinks()
  const rec = (data[kind] || []).find((x) => x.id === id)
  if (!rec) return
  rec.name = String(name || '').trim().slice(0, 40) || defaultOnlineLinkName(rec.url, kind)
  await writeRaw('online', data)
}

/** 6.3 onlineMusicTitle：从链接猜名字（路径最后一段去扩展名；index/play 等泛词 → 在线音乐）。 */
export function onlineMusicTitle(raw: string): string {
  try {
    const u = new URL(raw)
    let last = u.pathname.split('/').filter(Boolean).pop() || ''
    last = decodeURIComponent(last).replace(/\.(mp3|m4a|aac|wav|ogg|flac|opus)$/i, '')
    if (!last || /^(index|play|getvoice|download|music)$/i.test(last)) return '在线音乐'
    return last.slice(0, 80)
  } catch {
    return '在线音乐'
  }
}

export function onlineVideoTitle(raw: string): string {
  try {
    const u = new URL(raw)
    let last = u.pathname.split('/').filter(Boolean).pop() || ''
    last = decodeURIComponent(last).replace(/\.(mp4|webm|mov|m4v|ogv|ogg)$/i, '')
    if (!last || /^(index|play|video|watch|download)$/i.test(last)) return '在线视频'
    return last.slice(0, 80)
  } catch {
    return '在线视频'
  }
}

export interface MediaProbe { ok: boolean; status?: number; contentType?: string; error?: string }

/** 在线直链探活（宿主 curl.exe 发 Range 请求）：不可达 / 404 / 返回网页 → ok:false + error。 */
export async function probeMediaUrl(raw: string): Promise<MediaProbe> {
  const u = normalizeOnlineLinkUrl(raw)
  if (!u) return { ok: false, error: '链接格式不对，只支持 http/https' }
  if (!isTauri()) return { ok: true }
  try {
    const r = await invoke<MediaProbe>('probe_media_url', { url: u })
    if (r && typeof r.ok === 'boolean') return r
    return { ok: false, error: '探活无响应' }
  } catch (e) {
    return { ok: false, error: String((e as Error)?.message ?? e) }
  }
}

/** 非直链网页交给系统浏览器（6.3 openInAppBrowserWindow 的替代）。 */
export async function openExtUrl(raw: string): Promise<boolean> {
  const u = normalizeOnlineLinkUrl(raw)
  if (!u) return false
  if (!isTauri()) return false
  try {
    await invoke('open_ext_url', { url: u })
    return true
  } catch {
    return false
  }
}

/** 2026-12-27 P0-4：非直链网页的站内网页窗（6.3 openInAppBrowserWindow 对位；仅 http/https）。 */
export async function openWebPlayer(raw: string): Promise<boolean> {
  const u = normalizeOnlineLinkUrl(raw)
  if (!u) return false
  if (!isTauri()) return false
  try {
    await invoke('open_web_player', { url: u })
    return true
  } catch {
    return false
  }
}