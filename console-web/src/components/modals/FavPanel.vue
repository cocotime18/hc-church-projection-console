<script setup lang="ts">
// 收藏对话框（2026-12-28）：比模板面板更大的收藏中转站。
// - 左：收藏列表（缩略图 + 名称 + 类型/详情），支持文件夹分组（新建/改名/删除/排序/折叠）；
//   右键菜单与节目单/单页缩略图同款：上移/下移/复制/改名/删除/移动到文件夹/编辑；双击加入当前场次。
// - 右：大预览（可翻页）+ 添加到当前场次 / 编辑（加载到当前场次并进编辑台，改完保存退出即存盘）。
// - 预览图保存时已抓成文件存在 data/favorites/<id>/，原场次删除后依然能看能加载。
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import { askConfirm, askText, closePanel, openCtx, showToast, store, type CtxItem } from '../../stores/console'
import {
  copyFavorite,
  createFavFolder,
  deleteFavFolder,
  deleteFavorite,
  editFavoriteInDesk,
  FAV_PREVIEW_MAX_PAGES,
  favCurrentPlan,
  favFolderKey,
  favKindLabel,
  favNeighbors,
  groupFavorites,
  listFavData,
  loadFavorite,
  moveFavFolder,
  moveFavorite,
  renameFavFolder,
  renameFavorite,
  setFavoriteFolder,
  type FavEntry,
  type FavFolder,
  type FavGroup,
} from '../../lib/favorites'

const list = ref<FavEntry[]>([])
const folders = ref<FavFolder[]>([])
const selId = ref('')
const page = ref(0)
const loading = ref(true)
const busy = ref(false)
/** 折叠的文件夹（key 为文件夹 id，'' = 未分组） */
const collapsed = ref<Record<string, boolean>>({})

const groups = computed<FavGroup[]>(() => groupFavorites(list.value, folders.value))
const hasFolders = computed(() => folders.value.length > 0)
const cur = computed(() => list.value.find((f) => f.id === selId.value) ?? list.value[0] ?? null)
const previewCount = computed(() => {
  const f = cur.value
  if (!f) return 1
  return Math.max(1, f.previews?.length ?? 0, f.thumbs?.length ?? 0)
})
const pageIdx = computed(() => Math.max(0, Math.min(previewCount.value - 1, page.value)))

function imgSrc(p: string | undefined, f: FavEntry): string {
  if (!p) return ''
  try {
    return `${convertFileSrc(p)}?t=${f.createdAt}`
  } catch {
    return p
  }
}
function thumbOf(f: FavEntry): string {
  return imgSrc(f.thumbs?.[0] || f.previews?.[0] || f.previews?.[1] || '', f)
}
function previewOf(f: FavEntry): string {
  const i = pageIdx.value
  return imgSrc(f.previews?.[i] || f.thumbs?.[i] || f.previews?.[0] || f.thumbs?.[0] || '', f)
}
function whenText(ms: number): string {
  if (!ms) return ''
  const d = new Date(ms)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getMonth() + 1}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}
function select(f: FavEntry): void {
  if (selId.value === f.id) return
  selId.value = f.id
  page.value = 0
}
function isCollapsed(key: string): boolean {
  return !!collapsed.value[key]
}
function toggleFolder(key: string): void {
  collapsed.value = { ...collapsed.value, [key]: !collapsed.value[key] }
}

async function reload(): Promise<void> {
  loading.value = true
  const data = await listFavData()
  list.value = data.favorites
  folders.value = data.folders
  if (!data.favorites.some((f) => f.id === selId.value)) {
    selId.value = data.favorites[0]?.id ?? ''
    page.value = 0
  }
  loading.value = false
}
onMounted(() => { void reload() })

function flip(delta: number): void {
  page.value = Math.max(0, Math.min(previewCount.value - 1, pageIdx.value + delta))
}

async function onLoad(f: FavEntry | null): Promise<void> {
  if (!f || busy.value) return
  if (store.screen !== 'main') {
    showToast('先在控制台打开一个场次，再把收藏添进去', 'info')
    return
  }
  busy.value = true
  const ok = await loadFavorite(f)
  busy.value = false
  if (ok) closePanel()
}

/** 大预览下方「编辑」：加载到当前场次并进编辑台（改完「保存退出」存进当前场次）。 */
async function onEdit(f: FavEntry | null): Promise<void> {
  if (!f || busy.value) return
  if (store.screen !== 'main') {
    showToast('先在控制台打开一个场次，再编辑收藏', 'info')
    return
  }
  busy.value = true
  await editFavoriteInDesk(f, pageIdx.value)
  busy.value = false
}

async function onDelete(f: FavEntry): Promise<void> {
  const ok = await deleteFavorite(f.id)
  if (!ok) return
  showToast(`已删除收藏「${f.name}」`, 'info')
  await reload()
}

async function onDeleteAsk(f: FavEntry): Promise<void> {
  const ok = await askConfirm(`删除收藏「${f.name}」？`, '删除后这条收藏的预览图也会一起删掉，不能恢复。', '删除')
  if (!ok) return
  await onDelete(f)
}

async function onRenameAsk(f: FavEntry): Promise<void> {
  const v = await askText('收藏改名', f.name, { hint: '给这条收藏起个短名字' })
  if (v === null) return
  const nm = v.trim()
  if (!nm) {
    showToast('名字不能为空', 'info')
    return
  }
  if (nm === f.name) return
  if (await renameFavorite(f.id, nm)) {
    showToast('已改名', 'info')
    await reload()
  }
}

async function onMoveFav(f: FavEntry, dir: 'up' | 'down'): Promise<void> {
  if (await moveFavorite(f.id, dir)) await reload()
}

async function onCopy(f: FavEntry): Promise<void> {
  const cp = await copyFavorite(f.id)
  if (!cp) return
  showToast(`已复制为「${cp.name}」`, 'info')
  selId.value = cp.id
  page.value = 0
  await reload()
}

async function onMoveTo(f: FavEntry, folderId: string): Promise<void> {
  if (favFolderKey(f, folders.value) === folderId) return
  if (!(await setFavoriteFolder(f.id, folderId))) return
  const nm = folders.value.find((d) => d.id === folderId)?.name ?? ''
  showToast(folderId ? `已把「${f.name}」移到「${nm}」` : `已把「${f.name}」移出文件夹（未分组）`, 'info')
  await reload()
}

async function onNewFolderFor(f?: FavEntry): Promise<void> {
  const v = await askText(f ? '新建文件夹并移入' : '新建收藏文件夹', '', { hint: '例如：主日 / 晚堂 / 节庆晚会' })
  if (v === null) return
  const nm = v.trim()
  if (!nm) {
    showToast('文件夹名不能为空', 'info')
    return
  }
  const d = await createFavFolder(nm)
  if (!d) return
  if (f) await setFavoriteFolder(f.id, d.id)
  showToast(f ? `已新建文件夹「${d.name}」并把「${f.name}」移进去` : `已新建文件夹「${d.name}」`, 'info')
  await reload()
}

async function onRenameFolder(d: FavFolder): Promise<void> {
  const v = await askText('文件夹改名', d.name)
  if (v === null) return
  const nm = v.trim()
  if (!nm) {
    showToast('文件夹名不能为空', 'info')
    return
  }
  if (nm === d.name) return
  if (await renameFavFolder(d.id, nm)) {
    showToast('已改名', 'info')
    await reload()
  }
}

async function onDeleteFolder(d: FavFolder): Promise<void> {
  const n = list.value.filter((f) => favFolderKey(f, folders.value) === d.id).length
  const ok = await askConfirm(
    `删除文件夹「${d.name}」？`,
    n ? `文件夹里的 ${n} 条收藏会移到「未分组」，不会删除。` : '这个文件夹是空的。',
    '删除文件夹',
  )
  if (!ok) return
  if (await deleteFavFolder(d.id)) await reload()
}

async function onMoveFolder(d: FavFolder, dir: 'up' | 'down'): Promise<void> {
  if (await moveFavFolder(d.id, dir)) await reload()
}

/** 收藏条目右键菜单：与节目单/单页缩略图同款（上移/下移/复制/改名/删除/移动/编辑）。 */
function favMenu(e: MouseEvent, f: FavEntry): void {
  e.preventDefault()
  e.stopPropagation()
  select(f)
  const nb = favNeighbors(list.value, folders.value, f.id)
  const curFolder = favFolderKey(f, folders.value)
  const items: CtxItem[] = [
    { label: '↑ 上移一位', disabled: !nb.prevId, run: () => onMoveFav(f, 'up') },
    { label: '↓ 下移一位', disabled: !nb.nextId, run: () => onMoveFav(f, 'down') },
    { label: '⧉ 复制一条', run: () => onCopy(f) },
    { sep: true, label: '' },
    { label: '＋ 添加到当前场次（双击）', disabled: store.screen !== 'main', run: () => onLoad(f) },
    { label: '✎ 编辑（进编辑台）', disabled: store.screen !== 'main', run: () => onEdit(f) },
    { sep: true, label: '' },
  ]
  if (folders.value.length) {
    for (const d of folders.value) {
      items.push({ label: `📁 移到「${d.name}」`, disabled: curFolder === d.id, run: () => onMoveTo(f, d.id) })
    }
    items.push({ label: '📁 移出文件夹（未分组）', disabled: !curFolder, run: () => onMoveTo(f, '') })
  }
  items.push({ label: '📁 新建文件夹并移入…', run: () => onNewFolderFor(f) })
  items.push({ sep: true, label: '' })
  items.push({ label: '✎ 改名…', run: () => onRenameAsk(f) })
  items.push({ label: '✕ 删除收藏…', danger: true, run: () => onDeleteAsk(f) })
  openCtx(e, items)
}

/** 文件夹组头右键：上移/下移/重命名/新建/删除（里面的收藏回未分组）。 */
function folderMenu(e: MouseEvent, g: FavGroup): void {
  e.preventDefault()
  e.stopPropagation()
  const d = g.folder
  if (!d) {
    openCtx(e, [{ label: '📁 新建文件夹分组…', run: () => onNewFolderFor() }])
    return
  }
  const idx = folders.value.findIndex((x) => x.id === d.id)
  openCtx(e, [
    { label: '↑ 上移一位', disabled: idx <= 0, run: () => onMoveFolder(d, 'up') },
    { label: '↓ 下移一位', disabled: idx < 0 || idx >= folders.value.length - 1, run: () => onMoveFolder(d, 'down') },
    { sep: true, label: '' },
    { label: '✎ 重命名文件夹…', run: () => onRenameFolder(d) },
    { label: '📁 新建文件夹分组…', run: () => onNewFolderFor() },
    { sep: true, label: '' },
    { label: '✕ 删除文件夹（收藏移到未分组）…', danger: true, run: () => onDeleteFolder(d) },
  ])
}

/** 列表空白处右键：新建文件夹。 */
function onListCtx(e: MouseEvent): void {
  const el = e.target as HTMLElement | null
  if (el && el.closest('.favrow, .favgroup-h')) return
  e.preventDefault()
  openCtx(e, [{ label: '📁 新建文件夹分组…', run: () => onNewFolderFor() }])
}

async function onSavePlan(): Promise<void> {
  if (busy.value) return
  busy.value = true
  await favCurrentPlan()
  busy.value = false
  await reload()
}

function onKey(e: KeyboardEvent): void {
  if (store.ask || store.ctx) return
  if (e.key === 'Escape') {
    e.preventDefault()
    e.stopPropagation()
    closePanel()
  } else if (e.key === 'ArrowRight' && previewCount.value > 1) {
    e.preventDefault()
    flip(1)
  } else if (e.key === 'ArrowLeft' && previewCount.value > 1) {
    e.preventDefault()
    flip(-1)
  }
}
onMounted(() => window.addEventListener('keydown', onKey, true))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey, true))
</script>

<template>
  <div class="favgmask" id="favMask" @click.self="closePanel">
    <div class="favdlg" id="favPanel" role="dialog" aria-label="收藏">
      <div class="favhd">
        <span class="favstar">★</span>
        <b>收藏</b>
        <span class="favsub">双击加载到当前场次；右键可上移/下移/复制/改名/删除/移到文件夹/编辑；右键文件夹可改名/排序</span>
        <span class="favcount">{{ list.length }} 条<template v-if="folders.length"> · {{ folders.length }} 个文件夹</template></span>
        <button id="favNewFolderBtn" class="favbtn" title="新建收藏文件夹分组（也可在收藏上右键新建并移入）" :disabled="busy" @click="onNewFolderFor()">＋ 新建文件夹</button>
        <button id="favSavePlanBtn" class="favbtn" title="把当前整个节目单收藏起来（原场次删了也还在）" :disabled="busy || store.screen !== 'main'" @click="onSavePlan">＋ 收藏当前整单</button>
        <button id="favCloseBtn" class="favclose" title="关闭（Esc）" @click="closePanel">×</button>
      </div>

      <div class="favbody">
        <div class="favlist" id="favList" @contextmenu="onListCtx">
          <div v-if="loading" class="favempty">正在读取收藏…</div>
          <div v-else-if="!list.length && !folders.length" class="favempty">
            <div class="favempty-star">★</div>
            <b>还没有收藏</b>
            <span>在节目上右键「收藏整个节目」，在页面/歌词段上右键「收藏这一页」，或点右上角「收藏当前整单」。收藏后可右键整理/分组，双击直接加入当前场次。</span>
          </div>
          <template v-else>
            <template v-for="g in groups" :key="g.key || '__ungrouped__'">
              <div
                v-if="g.folder || hasFolders"
                class="favgroup-h"
                :class="{ on: !!cur && g.items.some((x) => x.id === cur?.id) }"
                :data-gid="g.key"
                :title="g.folder ? '点击折叠/展开；右键：文件夹上移/下移/改名/删除' : '未分组收藏；右键：新建文件夹分组'"
                @click="toggleFolder(g.key)"
                @contextmenu="folderMenu($event, g)"
              >
                <span class="favg-arrow">{{ isCollapsed(g.key) ? '▸' : '▾' }}</span>
                <span class="favg-ico">📁</span>
                <span class="favg-nm">{{ g.name }}</span>
                <span class="favg-n">{{ g.items.length }}</span>
              </div>
              <div v-if="!isCollapsed(g.key)" class="favgroup-b">
                <div v-if="!g.items.length" class="favgroup-empty">{{ g.folder ? '空文件夹：右键收藏可「移到」这里' : '没有未分组的收藏' }}</div>
                <div
                  v-for="f in g.items"
                  :key="f.id"
                  class="favrow"
                  :class="{ on: cur?.id === f.id }"
                  :data-fid="f.id"
                  :title="`${f.name}　${f.detail || ''}　（双击加入当前场次；右键：整理/改名/分组/编辑）`"
                  @click="select(f)"
                  @dblclick="onLoad(f)"
                  @contextmenu="favMenu($event, f)"
                >
                  <div class="favthumb">
                    <img v-if="thumbOf(f)" :src="thumbOf(f)" alt="" draggable="false" @error="($event.target as HTMLImageElement).style.display = 'none'">
                    <span v-else class="favthumb-ph">★</span>
                  </div>
                  <div class="favrow-tx">
                    <div class="favrow-top">
                      <span class="nm">{{ f.name }}</span>
                      <span class="favchips">
                        <span class="tag kind">{{ favKindLabel(f) }}</span>
                        <span v-if="f.kind === 'item' && f.pageCount > 1" class="tag">{{ f.pageCount }} 页</span>
                        <span v-if="f.itemCount > 1" class="tag">{{ f.itemCount }} 项</span>
                      </span>
                    </div>
                    <div class="favrow-sub">{{ f.detail || '' }}<template v-if="whenText(f.createdAt)"> · {{ whenText(f.createdAt) }}</template></div>
                  </div>
                  <button class="favdel" title="删除这条收藏" @click.stop="onDelete(f)" @dblclick.stop>✕</button>
                </div>
              </div>
            </template>
          </template>
        </div>

        <div class="favdetail" id="favDetail">
          <template v-if="cur">
            <div
              class="favbig"
              id="favBig"
              title="双击：添加到当前场次；右键：收藏右键菜单"
              @dblclick="onLoad(cur)"
              @contextmenu="favMenu($event, cur)"
            >
              <img v-if="previewOf(cur)" :src="previewOf(cur)" alt="" draggable="false">
              <div v-else class="favbig-ph">
                <div class="favbig-star">★</div>
                <b>{{ cur.name }}</b>
                <span>{{ cur.detail || '整个节目单' }}</span>
                <span v-if="cur.itemCount > 1">共 {{ cur.itemCount }} 项，加载后会全部添加到当前场次末尾</span>
              </div>
              <button v-if="previewCount > 1" class="favnav prev" title="上一页" :disabled="pageIdx <= 0" @click.stop="flip(-1)" @dblclick.stop>‹</button>
              <button v-if="previewCount > 1" class="favnav next" title="下一页" :disabled="pageIdx >= previewCount - 1" @click.stop="flip(1)" @dblclick.stop>›</button>
              <span v-if="previewCount > 1" class="favpageno" id="favPageNo">{{ pageIdx + 1 }} / {{ previewCount }}</span>
            </div>
            <div class="favmeta" id="favMeta" @contextmenu="favMenu($event, cur)">
              <div class="favmeta-name">
                <b id="favSelName">{{ cur.name }}</b>
                <span class="tag kind">{{ favKindLabel(cur) }}</span>
                <span class="favmeta-detail">{{ cur.detail }}</span>
              </div>
              <div class="favmeta-sub">
                收藏于 {{ whenText(cur.createdAt) }}
                <template v-if="cur.source?.sessionName"> · 来自场次：{{ cur.source.sessionName }}</template>
                <template v-if="cur.kind === 'item' && cur.pageCount > FAV_PREVIEW_MAX_PAGES"> · 预览只存前 {{ FAV_PREVIEW_MAX_PAGES }} 页，加载仍包含全部 {{ cur.pageCount }} 页</template>
                <template v-if="cur.kind === 'item'"> · 加载为 1 个节目（{{ cur.pageCount }} 页）</template>
                <template v-else-if="cur.kind === 'page'"> · 加载为 1 个单页节目</template>
                <template v-else> · 加载为 {{ cur.itemCount }} 个节目项</template>
              </div>
            </div>
            <div class="favacts">
              <button id="favLoadBtn" class="pri favload" :disabled="busy" title="把这条收藏追加到当前节目单末尾，并切到新增页（不改原收藏）" @click="onLoad(cur)">＋ 添加到当前场次</button>
              <button id="favEditBtn" class="favbtn" :disabled="busy || store.screen !== 'main'" title="把这条收藏加载到当前场次并打开编辑台；改完点「保存退出」存进当前场次" @click="onEdit(cur)">✎ 编辑</button>
              <button id="favDelBtn" class="favbtn danger" :disabled="busy" @click="onDeleteAsk(cur)">删除收藏</button>
              <span class="sp"></span>
              <button class="favbtn" @click="closePanel">关闭</button>
            </div>
          </template>
          <div v-else class="favempty" style="height: 100%">
            <div class="favempty-star">★</div>
            <b>左边选一条收藏查看</b>
            <span>这里会显示那一页的大预览，可直接添加到当前场次的新页面，或点「编辑」进编辑台改完保存。</span>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.favgmask {
  position: fixed;
  inset: 0;
  z-index: 400;
  background: rgba(12, 16, 24, 0.46);
  display: flex;
  align-items: center;
  justify-content: center;
}
.favdlg {
  width: min(1320px, 94vw);
  height: min(860px, 90vh);
  background: var(--card, #fff);
  color: var(--ink, #111);
  border: 1px solid var(--line, #e2e2e8);
  border-radius: 14px;
  box-shadow: 0 24px 70px rgba(0, 0, 0, 0.28);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.favhd {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 12px 16px;
  border-bottom: 1px solid var(--line, #e5e5ea);
  flex: 0 0 auto;
}
.favstar { color: #f5a623; font-size: 18px; }
.favhd b { font-size: 16px; }
.favsub { font-size: 12px; color: var(--muted, #777); min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1 1 auto; }
.favcount { font-size: 12px; color: var(--muted, #777); white-space: nowrap; }
.favclose {
  border: 0;
  background: transparent;
  font-size: 22px;
  line-height: 1;
  cursor: pointer;
  padding: 2px 8px;
  border-radius: 6px;
  color: var(--ink, #111);
}
.favclose:hover { background: rgba(0, 0, 0, 0.07); }
.favbtn {
  border: 1px solid var(--line, #d5d5dc);
  background: var(--card, #fff);
  color: var(--ink, #111);
  border-radius: 8px;
  padding: 6px 12px;
  font-size: 13px;
  cursor: pointer;
  white-space: nowrap;
}
.favbtn:hover { border-color: var(--acc, #007aff); color: var(--acc, #007aff); }
.favbtn:disabled { opacity: 0.5; cursor: default; }
.favbtn.danger { color: #c0392b; border-color: #e4b4ae; }
.favbtn.danger:hover { background: #fff2f0; border-color: #c0392b; color: #c0392b; }
.favbody { flex: 1 1 auto; min-height: 0; display: flex; }
.favlist {
  width: 390px;
  flex: 0 0 auto;
  border-right: 1px solid var(--line, #e5e5ea);
  overflow-y: auto;
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  background: var(--bg2, #f7f7f9);
}
.favgroup-h {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 8px;
  border-radius: 8px;
  cursor: pointer;
  user-select: none;
  color: var(--ink, #222);
  font-size: 13px;
  flex: 0 0 auto;
}
.favgroup-h:hover { background: rgba(0, 0, 0, 0.05); }
.favgroup-h.on .favg-nm { color: var(--acc, #007aff); }
.favg-arrow { width: 12px; font-size: 12px; color: var(--muted, #777); flex: 0 0 auto; }
.favg-ico { font-size: 13px; flex: 0 0 auto; }
.favg-nm { font-weight: 700; flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.favg-n { font-size: 11px; color: var(--muted, #777); flex: 0 0 auto; }
.favgroup-b { display: flex; flex-direction: column; gap: 8px; flex: 0 0 auto; }
.favgroup-empty { font-size: 12px; color: var(--muted, #777); padding: 6px 10px; }
.favempty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 36px 22px;
  text-align: center;
  font-size: 13px;
  color: var(--muted, #777);
}
.favempty b { color: var(--ink, #222); font-size: 15px; }
.favempty-star, .favbig-star { font-size: 34px; color: #e2e2e8; line-height: 1; }
.favrow {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px;
  border-radius: 10px;
  border: 1px solid var(--line, #e5e5ea);
  background: var(--card, #fff);
  cursor: pointer;
  transition: border-color 0.12s, background 0.12s;
}
.favrow:hover { border-color: #b7c8e6; }
.favrow.on { border-color: var(--acc, #007aff); background: var(--acc-bg, #eef5ff); box-shadow: 0 0 0 1px var(--acc, #007aff) inset; }
.favthumb {
  width: 112px;
  height: 63px;
  flex: 0 0 auto;
  border-radius: 6px;
  overflow: hidden;
  background: #1c1f26;
  display: flex;
  align-items: center;
  justify-content: center;
}
.favthumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
.favthumb-ph { color: #7f8796; font-size: 22px; }
.favrow-tx { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 4px; }
.favrow-top { display: flex; align-items: center; gap: 6px; min-width: 0; }
.favrow-top .nm { font-weight: 600; font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1 1 auto; }
.favchips { display: inline-flex; gap: 4px; flex: 0 0 auto; }
.tag {
  font-size: 11px;
  line-height: 16px;
  padding: 0 5px;
  border-radius: 4px;
  border: 1px solid var(--line, #d5d5dc);
  color: var(--muted, #666);
  white-space: nowrap;
}
.tag.kind { color: var(--acc, #007aff); border-color: #b9d5fb; background: rgba(0, 122, 255, 0.06); }
.favrow-sub { font-size: 11px; color: var(--muted, #777); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.favdel {
  border: 0;
  background: transparent;
  color: #aaa;
  font-size: 12px;
  cursor: pointer;
  padding: 4px 5px;
  border-radius: 5px;
  flex: 0 0 auto;
}
.favdel:hover { color: #c0392b; background: #fff0ee; }
.favdetail { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; padding: 14px 16px 12px; gap: 10px; }
.favbig {
  position: relative;
  flex: 1 1 auto;
  min-height: 0;
  border-radius: 10px;
  overflow: hidden;
  background: #12151b;
  display: flex;
  align-items: center;
  justify-content: center;
}
.favbig > img { width: 100%; height: 100%; object-fit: contain; display: block; background: #12151b; }
.favbig-ph { display: flex; flex-direction: column; align-items: center; gap: 6px; color: #cfd6e4; font-size: 13px; text-align: center; padding: 20px; }
.favbig-ph b { color: #fff; font-size: 20px; }
.favnav {
  position: absolute;
  top: 50%;
  transform: translateY(-50%);
  width: 36px;
  height: 54px;
  border: 0;
  border-radius: 8px;
  background: rgba(0, 0, 0, 0.45);
  color: #fff;
  font-size: 26px;
  line-height: 1;
  cursor: pointer;
}
.favnav:hover:not(:disabled) { background: rgba(0, 0, 0, 0.68); }
.favnav:disabled { opacity: 0.25; cursor: default; }
.favnav.prev { left: 10px; }
.favnav.next { right: 10px; }
.favpageno {
  position: absolute;
  right: 12px;
  bottom: 10px;
  font-size: 12px;
  padding: 2px 8px;
  border-radius: 10px;
  background: rgba(0, 0, 0, 0.55);
  color: #fff;
}
.favmeta { flex: 0 0 auto; display: flex; flex-direction: column; gap: 4px; }
.favmeta-name { display: flex; align-items: center; gap: 8px; min-width: 0; }
.favmeta-name b { font-size: 15px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.favmeta-detail { font-size: 12px; color: var(--muted, #777); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.favmeta-sub { font-size: 12px; color: var(--muted, #777); }
.favacts { flex: 0 0 auto; display: flex; align-items: center; gap: 8px; }
.favacts .sp { flex: 1 1 auto; }
.favload {
  background: var(--acc, #007aff);
  border-color: var(--acc, #007aff);
  color: #fff;
  font-weight: 600;
  padding: 8px 18px;
  font-size: 14px;
}
.favload:hover:not(:disabled) { filter: brightness(1.06); color: #fff; }
.favload:disabled { opacity: 0.55; }
@media (max-width: 900px) {
  .favlist { width: 300px; }
  .favsub { display: none; }
}
</style>