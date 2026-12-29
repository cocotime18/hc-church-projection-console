// 收藏（2026-12-28）：前端单测 —— 类型标签、加载走 plan.addItems、保存走 fav.save、列表/删除容错。
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => ({ ok: true, result: null })), isTauri: () => false, convertFileSrc: (p: string) => p }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(), save: vi.fn() }))
vi.mock('../stores/editDesk', () => ({ enterEditDesk: vi.fn() }))

const g = globalThis as Record<string, unknown>
if (!g.window) {
  g.window = {
    setTimeout: (fn: (...a: unknown[]) => void, ms: number) => setTimeout(fn, ms) as unknown as number,
    clearTimeout: (id: number) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
    addEventListener: () => {},
    removeEventListener: () => {},
    innerWidth: 1480,
    innerHeight: 960,
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
  }
}

import { invoke } from '@tauri-apps/api/core'
import { store } from '../stores/console'
import { enterEditDesk } from '../stores/editDesk'
import {
  copyFavorite,
  createFavFolder,
  deleteFavFolder,
  deleteFavorite,
  editFavoriteInDesk,
  favKindLabel,
  favNeighbors,
  groupFavorites,
  listFavData,
  listFavorites,
  loadFavorite,
  moveFavFolder,
  moveFavorite,
  renameFavFolder,
  renameFavorite,
  saveFavorite,
  setFavoriteFolder,
  type FavEntry,
  type FavFolder,
} from './favorites'

const invokeSpy = vi.mocked(invoke)
const enterEditDeskSpy = vi.mocked(enterEditDesk)

function fav(over: Partial<FavEntry> = {}): FavEntry {
  return {
    id: 'f1',
    name: '普世欢腾',
    kind: 'item',
    detail: '整个节目 · 9 页',
    createdAt: 1,
    pageCount: 9,
    itemCount: 1,
    items: [{ type: 'text', name: '普世欢腾', lines: ['a'], pageTextBlocks: [[{ type: 'text', text: 'a' }]] }],
    thumbs: [],
    previews: [],
    ...over,
  }
}

describe('收藏前端', () => {
  beforeEach(() => {
    invokeSpy.mockReset()
    enterEditDeskSpy.mockReset()
    store.mock = false
    store.toast = null
    store.screen = 'main'
    store.ui.currentSession = 's1'
    store.ui.name = '测试场次'
    store.ui.itemIndex = 2
    store.ui.pageIndex = 3
    store.ui.itemCount = 5
    store.ui.revision = 7
    store.planSeq = 2
    store.plan = { name: '测试场次', items: [] }
  })

  it('favKindLabel：单页 / 多页 / 节目单 标签清楚', () => {
    expect(favKindLabel({ kind: 'page', pageCount: 1, itemCount: 1 })).toBe('单页')
    expect(favKindLabel({ kind: 'item', pageCount: 1, itemCount: 1 })).toBe('单页')
    expect(favKindLabel({ kind: 'item', pageCount: 9, itemCount: 1 })).toBe('多页')
    expect(favKindLabel({ kind: 'plan', pageCount: 1, itemCount: 20 })).toBe('节目单')
    expect(favKindLabel({ kind: 'session', pageCount: 1, itemCount: 3 })).toBe('节目单')
  })

  it('loadFavorite：把收藏 items 交给 plan.addItems 追加，不改 items 内容', async () => {
    const f = fav()
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true } })
    const ok = await loadFavorite(f)
    expect(ok).toBe(true)
    expect(invokeSpy).toHaveBeenCalledTimes(1)
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', { cmd: 'plan.addItems', args: { items: f.items } })
    expect(store.toast?.text).toContain('已把收藏「普世欢腾」加载到当前场次')
  })

  it('loadFavorite：多页整单收藏提示 N 项；空收藏不发命令', async () => {
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true } })
    await loadFavorite(fav({ kind: 'plan', name: '主日', itemCount: 12, items: [{ type: 'text' }, { type: 'text' }] }))
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', { cmd: 'plan.addItems', args: { items: [{ type: 'text' }, { type: 'text' }] } })
    expect(store.toast?.text).toContain('2 项')
    invokeSpy.mockClear()
    await loadFavorite(fav({ items: [] }))
    expect(invokeSpy).not.toHaveBeenCalled()
  })

  it('loadFavorite：core 报错时不抛异常、提示加载失败', async () => {
    invokeSpy.mockResolvedValueOnce({ ok: false, error: { message: '节目单数据不合法' } })
    const ok = await loadFavorite(fav())
    expect(ok).toBe(false)
    expect(store.toast?.text).toContain('加载收藏失败')
  })

  it('saveFavorite：会话级收藏透传 sessionId / name，并提示收藏成功', async () => {
    const created = fav({ id: 'f2', kind: 'session', name: '晚堂', detail: '整个节目单 · 20 项', itemCount: 20 })
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true, favorite: created } })
    const r = await saveFavorite({ kind: 'session', sessionId: 'sess-9', name: '晚堂' })
    expect(r?.id).toBe('f2')
    expect(invokeSpy).toHaveBeenCalledWith('core_cmd', {
      cmd: 'fav.save',
      args: { kind: 'session', thumbs: [], previews: [], sessionId: 'sess-9', name: '晚堂', sessionName: '测试场次' },
    })
    expect(store.toast?.text).toContain('已收藏「晚堂」')
  })

  it('listFavorites / deleteFavorite：读回数组、删除走 fav.delete；异常返回空数组', async () => {
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true, favorites: [fav()] } })
    expect(await listFavorites()).toHaveLength(1)
    invokeSpy.mockResolvedValueOnce({ ok: false, error: { message: 'x' } })
    expect(await listFavorites()).toEqual([])
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true } })
    expect(await deleteFavorite('f1')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.delete', args: { id: 'f1' } })
  })

  it('listFavData：同时返回 favorites 与 folders，缺 folders 时给空数组（老数据兼容）', async () => {
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true, favorites: [fav()], folders: [{ id: 'd1', name: '主日' }] } })
    const d = await listFavData()
    expect(d.favorites).toHaveLength(1)
    expect(d.folders).toEqual([{ id: 'd1', name: '主日' }])
    invokeSpy.mockResolvedValueOnce({ ok: true, result: { ok: true, favorites: [fav()] } })
    expect((await listFavData()).folders).toEqual([])
  })

  it('groupFavorites：按文件夹顺序分组、组内保持列表顺序、未分组/无效 folderId 归最后一组', () => {
    const folders: FavFolder[] = [{ id: 'd1', name: '主日' }, { id: 'd2', name: '晚堂' }]
    const favs = [
      fav({ id: 'a' }),
      fav({ id: 'b', folderId: 'd2' }),
      fav({ id: 'c', folderId: 'd1' }),
      fav({ id: 'd', folderId: 'ghost' }),
      fav({ id: 'e', folderId: 'd1' }),
    ]
    const gs = groupFavorites(favs, folders)
    expect(gs.map((g) => g.key)).toEqual(['d1', 'd2', ''])
    expect(gs[0].items.map((f) => f.id)).toEqual(['c', 'e'])
    expect(gs[1].items.map((f) => f.id)).toEqual(['b'])
    expect(gs[2].items.map((f) => f.id)).toEqual(['a', 'd'])
    // 没有文件夹时：只有未分组一组
    expect(groupFavorites(favs, []).map((g) => g.key)).toEqual([''])
  })

  it('favNeighbors：只找同组内的上下邻居（跨组不算），到边返回 null', () => {
    const folders: FavFolder[] = [{ id: 'd1', name: '主日' }, { id: 'd2', name: '晚堂' }]
    const favs = [
      fav({ id: 'a' }),
      fav({ id: 'b', folderId: 'd2' }),
      fav({ id: 'c', folderId: 'd1' }),
      fav({ id: 'd', folderId: 'ghost' }),
      fav({ id: 'e', folderId: 'd1' }),
    ]
    expect(favNeighbors(favs, folders, 'c')).toEqual({ prevId: null, nextId: 'e', key: 'd1' })
    expect(favNeighbors(favs, folders, 'e')).toEqual({ prevId: 'c', nextId: null, key: 'd1' })
    expect(favNeighbors(favs, folders, 'b')).toEqual({ prevId: null, nextId: null, key: 'd2' })
    expect(favNeighbors(favs, folders, 'a')).toEqual({ prevId: null, nextId: 'd', key: '' })
    expect(favNeighbors(favs, folders, 'd')).toEqual({ prevId: 'a', nextId: null, key: '' })
  })

  it('收藏/文件夹新命令：命令名与参数正确（改名/上移/移入文件夹/复制/文件夹新建改名上移删除）', async () => {
    invokeSpy.mockResolvedValue({ ok: true, result: { ok: true, folder: { id: 'd1', name: '主日' }, favorite: fav(), moved: true, movedCount: 1 } })
    expect(await createFavFolder('主日')).toEqual({ id: 'd1', name: '主日' })
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.folder.create', args: { name: '主日' } })
    expect(await renameFavFolder('d1', '主日早堂')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.folder.rename', args: { id: 'd1', name: '主日早堂' } })
    expect(await moveFavFolder('d1', 'up')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.folder.move', args: { id: 'd1', dir: 'up' } })
    expect(await deleteFavFolder('d1')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.folder.delete', args: { id: 'd1' } })
    expect(await setFavoriteFolder('f1', 'd1')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.setFolder', args: { id: 'f1', folderId: 'd1' } })
    expect(await setFavoriteFolder('f1', '')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.setFolder', args: { id: 'f1', folderId: '' } })
    expect(await moveFavorite('f1', 'down')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.move', args: { id: 'f1', dir: 'down' } })
    expect(await renameFavorite('f1', '新名')).toBe(true)
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.rename', args: { id: 'f1', name: '新名' } })
    expect((await copyFavorite('f1'))?.id).toBe('f1')
    expect(invokeSpy).toHaveBeenLastCalledWith('core_cmd', { cmd: 'fav.copy', args: { id: 'f1' } })
  })

  it('editFavoriteInDesk：加载到当前场次 → 切到新项对应页 → 同步 state/snapshot → 关面板 → 进编辑台', async () => {
    store.panel = 'fav'
    const f = fav({ kind: 'item', pageCount: 3 })
    const state = {
      ...store.ui,
      itemIndex: 5,
      itemCount: 6,
      pageIndex: 2,
      pageCount: 3,
      itemType: 'text',
      itemName: '普世欢腾',
      dirty: true,
    }
    const snap = { plan: { name: '测试场次', items: Array.from({ length: 6 }, () => ({ type: 'text', name: 'x', lines: ['x'] })) }, settings: null }
    invokeSpy.mockImplementation(async (_c: string, payload: unknown) => {
      const name = (payload as { cmd: string }).cmd
      if (name === 'state') return { ok: true, result: state }
      if (name === 'display.snapshot') return { ok: true, result: snap }
      return { ok: true, result: { ok: true } }
    })
    const ok = await editFavoriteInDesk(f, 2)
    expect(ok).toBe(true)
    const calls = invokeSpy.mock.calls.map((c) => c[1] as { cmd: string; args?: Record<string, unknown> })
    expect(calls[0]).toMatchObject({ cmd: 'plan.addItems', args: { items: f.items } })
    expect(calls[1]).toEqual({ cmd: 'nav.goto', args: { item: 5, page: 2 } })
    expect(calls.some((c) => c.cmd === 'state')).toBe(true)
    expect(calls.some((c) => c.cmd === 'display.snapshot')).toBe(true)
    expect(store.ui.itemIndex).toBe(5)
    expect(store.ui.pageIndex).toBe(2)
    expect(store.plan.items).toHaveLength(6)
    expect(store.panel).toBe('none')
    expect(enterEditDeskSpy).toHaveBeenCalledTimes(1)
  })

  it('editFavoriteInDesk：多节目整单收藏从第 1 项第 0 页进编辑台；不在主界面时不发命令', async () => {
    const f = fav({ kind: 'plan', itemCount: 2, items: [{ type: 'text', name: 'a' }, { type: 'text', name: 'b' }] })
    invokeSpy.mockImplementation(async (_c: string, payload: unknown) => {
      const name = (payload as { cmd: string }).cmd
      if (name === 'state') return { ok: true, result: { ...store.ui, itemIndex: 5, itemCount: 7, pageIndex: 0 } }
      if (name === 'display.snapshot') return { ok: true, result: { plan: store.plan, settings: null } }
      return { ok: true, result: { ok: true } }
    })
    expect(await editFavoriteInDesk(f, 4)).toBe(true)
    const calls = invokeSpy.mock.calls.map((c) => c[1] as { cmd: string; args?: Record<string, unknown> })
    expect(calls.find((c) => c.cmd === 'nav.goto')).toEqual({ cmd: 'nav.goto', args: { item: 5, page: 0 } })
    invokeSpy.mockClear()
    enterEditDeskSpy.mockClear()
    store.screen = 'home'
    expect(await editFavoriteInDesk(f, 0)).toBe(false)
    expect(invokeSpy).not.toHaveBeenCalled()
    expect(enterEditDeskSpy).not.toHaveBeenCalled()
  })
})