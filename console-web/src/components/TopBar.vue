<script setup lang="ts">
// 主界面顶栏（6.3 console.html `.app > header` 原样；tool 的 SVG 图标照抄，
// viewBox 按各自图形包围盒归一成同一 19.2 光学方框，图标视觉大小/居中一致）
// W4：保存(S) / 添加新项 / 诗歌本 / 圣经 / 模板库 / 打开投影 接通真命令；其余工具按钮属 W5/W7。
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { addBibleFromClipboard, addBlankItem, backHome, clipTextAddSong, closePanel, displayIsOpen, ocrClipboardSong, openBg, openCtx, openHp, openInbox, openLocalMediaDialog, openOnlineLinkDialog, openPanel, openTransferMenu, pickAndAddVideo, pickAndPlayBgm, saveAsSession, saveNow, store, toggleBgmPlay, toggleProjection } from '../stores/console'
import { ppt, togglePptToolbar } from '../stores/ppt'
import { shellWindow } from '../lib/shell'
import { localRecordCount } from '../lib/records'
import ThemeTrigger from './ThemeTrigger.vue'
import { favCurrentPlan, saveFavorite } from '../lib/favorites'

/** 2026-12-28：互联按钮右键 → 手机端入口 / 设置节目单背景（默认跟投影，可单独调压暗/模糊/自定义）。 */
function onPhoneCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [
    { label: '📱 打开手机端入口', run: () => openHp() },
    { label: '🖼 设置节目单背景…', run: () => openPanel('programbg') },
  ])
}

/** 2026-12-28：收藏按钮右键：收藏整个节目单 / 收藏当前整个节目（多页） */
function onFavCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [
    { label: '★ 收藏整个节目单', run: () => void favCurrentPlan() },
    { label: '★ 收藏当前整个节目', run: () => void saveFavorite({ kind: 'item', itemIndex: store.ui.itemIndex }) },
    { label: '★ 收藏当前这一页', run: () => void saveFavorite({ kind: 'page', itemIndex: store.ui.itemIndex, page: store.ui.pageIndex }) },
  ])
}

/** W9b-2（A3）：诗歌本右键（6.3 openSongClipMenu）→ 歌谱图片 OCR 加歌 / 复制歌词加歌（不打开诗歌本抽屉）。 */
function onSongCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [
    { label: '▤ 歌谱图片 OCR 加歌', run: () => ocrClipboardSong() },
    { label: '≡ 复制歌词加歌', run: () => clipTextAddSong() },
  ])
}

/** W9c（A2）：tVideo 左键（6.3）：有常用本地视频记录 → 弹本地记录对话框；没有 → 直接选本地视频。 */
async function onTVideo(): Promise<void> {
  if ((await localRecordCount('video')) > 0) openLocalMediaDialog('video')
  else await pickAndAddVideo()
}
/** W9c（A2）：tVideo 右键 → 6.3 openVideoAddMenu（添加本地视频… / 添加在线视频…）。 */
function onVideoCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [
    { label: '▣ 添加本地视频…', run: () => openLocalMediaDialog('video') },
    { label: '🌐 添加在线视频…', run: () => openOnlineLinkDialog('video') },
  ])
}
/** P1-4：tMusic 左键（6.3 tMusic 同款）——已有声音（在播/有曲）→ 切换暂停/继续；
 * 空态有本地记录 → 弹记录框；否则直接选本地音乐文件播放。 */
async function onTMusic(): Promise<void> {
  const bgm = store.ui.media?.bgm
  if (bgm && (bgm.playing || bgm.path || bgm.title)) {
    await toggleBgmPlay()
    return
  }
  if ((await localRecordCount('music')) > 0) openLocalMediaDialog('music')
  else await pickAndPlayBgm()
}
/** W9c（A5）：tMusic 右键 → 6.3 openMusicAddMenu（添加本地音乐… / 添加在线音乐…）。 */
function onMusicCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [
    { label: '🌐 添加在线音乐…', run: () => openOnlineLinkDialog('music') },
  ])
}

/** P0-4：tBible 右键（6.3 09-bible-window-p3 addBibleFromClipboard）→ 从剪贴板加经文（只加节目，不写经文库）。 */
function onBibleCtx(e: MouseEvent): void {
  e.preventDefault()
  openCtx(e, [{ label: '▤ 从剪贴板加经文…', run: async () => { await addBibleFromClipboard() } }])
}

/** 收件箱角标（6.3 #inboxBadge：有未读才显示，>99 显示 99+）。 */
const inboxBadge = (): string => (store.inbox.unread > 0 ? (store.inbox.unread > 99 ? '99+' : String(store.inbox.unread)) : '')
const inboxShow = (): string => (store.inbox.unread > 0 ? 'inline-block' : 'none')

/** ⚙ 设置 / ◐ 皮肤 / ? 键盘说明：再点一次收起（面板互斥，openPanel 直接替换） */
function togglePanel(id: 'set' | 'theme' | 'kbd'): void {
  if (store.panel === id) closePanel()
  else openPanel(id)
}

/** P1-1：顶栏「保存 ▾」菜单：保存 / 另存为…（另存为新场次，原场次不改动）。 */
const saveMenuOpen = ref(false)
function onSaveBtnClick(): void {
  saveMenuOpen.value = !saveMenuOpen.value
}
async function onSaveMenuSave(): Promise<void> {
  saveMenuOpen.value = false
  await saveNow()
}
async function onSaveMenuSaveAs(): Promise<void> {
  saveMenuOpen.value = false
  await saveAsSession()
}
function closeSaveMenuOnDoc(ev: MouseEvent): void {
  if (!saveMenuOpen.value) return
  const t = ev.target as HTMLElement | null
  if (t && t.closest && t.closest('.savewrap')) return
  saveMenuOpen.value = false
}
onMounted(() => document.addEventListener('mousedown', closeSaveMenuOnDoc))
onBeforeUnmount(() => document.removeEventListener('mousedown', closeSaveMenuOnDoc))
</script>

<template>
  <header data-tauri-drag-region="deep">
    <button id="backHome" title="回场次列表" @click="backHome">←</button>
    <img class="logo" src="/assets/logo.png" alt="">
    <span class="brand">投屏控制台</span>
    <span class="plan" id="planName" style="display:none">—</span>
    <span id="saveState">{{ store.ui.dirty ? '未保存' : '已保存' }}</span>
    <span class="savewrap" style="position:relative;display:inline-flex">
      <button id="saveBtn" :class="{ 'save-dirty': store.ui.dirty }" title="保存到本机（Ctrl+S）；点 ▾ 可另存为新场次" @click="onSaveBtnClick">保存(S) <span class="sav-caret">▾</span></button>
      <div v-if="saveMenuOpen" class="savemenu" id="saveMenu" style="position:absolute;top:100%;left:0;margin-top:4px;z-index:300;background:var(--card,#fff);border:1px solid var(--line,#ddd);border-radius:8px;box-shadow:0 6px 20px rgba(0,0,0,.18);padding:4px;min-width:150px;display:flex;flex-direction:column;gap:2px">
        <button type="button" class="savemenuitem" id="saveItem-save" data-save="save" style="text-align:left;padding:6px 10px;border:0;background:transparent;border-radius:5px;cursor:pointer" @click="onSaveMenuSave">保存</button>
        <button type="button" class="savemenuitem" id="saveAsBtn" data-save="saveAs" style="text-align:left;padding:6px 10px;border:0;background:transparent;border-radius:5px;cursor:pointer" @click="onSaveMenuSaveAs">另存为…</button>
      </div>
    </span>
    <button id="transferBtn" title="转移 ▾：导入 / 导出 / 新版工程包 .pcast / 旧版工程包 .pect / PPT / 便携包" @click="openTransferMenu($event)">转移 ▾</button>
    <span style="width:1px;height:18px;background:var(--line);margin:0 4px"></span>
    <button class="tool" id="tAdd" title="加一个空白文本项（新建页），加完直接在中间改字" @click="addBlankItem"><i><svg class="solid" viewBox="0.5 0.5 23 23"><rect x="2.8" y="4" width="18.4" height="16" rx="2.4" fill="currentColor" /><rect x="5.2" y="7" width="7.8" height="1.7" rx=".85" fill="#fff" /><rect x="5.2" y="10.3" width="13.6" height="1.7" rx=".85" fill="#fff" /><circle cx="6" cy="15.6" r="1" fill="#fff" /><rect x="8.2" y="14.9" width="10.6" height="1.4" rx=".7" fill="#fff" /></svg></i><span>添加新项</span></button>
    <button class="tool" id="tSong" title="打开诗歌本；右键从剪贴板加歌" @click="openPanel('songbook')" @contextmenu="onSongCtx"><i><svg class="solid" viewBox="0.687 -0.162 22.625 22.625"><path d="M3.4 6.4c2.7-1.4 5.4-1.4 8.1 0v13.8c-2.7-1.5-5.4-1.5-8.1 0z" fill="currentColor" /><path d="M20.6 6.4c-2.7-1.4-5.4-1.4-8.1 0v13.8c2.7-1.5 5.4-1.5 8.1 0z" fill="currentColor" /><path d="M12 6.4v13.8" stroke="#fff" stroke-width="1.3" /><circle cx="17.1" cy="3.6" r="1.5" fill="currentColor" /><path d="M17.1 3.6v4.5" stroke="currentColor" stroke-width=".8" /></svg></i><span>诗歌本</span></button>
    <button class="tool" id="tBible" title="打开圣经；右键从剪贴板加经文" @click="openPanel('bible')" @contextmenu="onBibleCtx"><i><svg class="solid" viewBox="1 1.738 22 22"><path d="M3.2 6.6c2.8-1.5 5.6-1.5 8.4 0v13.4c-2.8-1.6-5.6-1.6-8.4 0z" fill="currentColor" /><path d="M20.8 6.6c-2.8-1.5-5.6-1.5-8.4 0v13.4c2.8-1.6 5.6-1.6 8.4 0z" fill="currentColor" /><path d="M12 6.6v13.4" stroke="#fff" stroke-width="1.4" /></svg></i><span>圣经</span></button>
    <button class="tool" id="tBg" title="背景/素材：给当前页（或整项）换背景" @click="openBg(-1)"><i><svg class="solid" viewBox="0.25 0.25 23.5 23.5"><rect x="2.6" y="4" width="18.8" height="16" rx="3" fill="currentColor" /><circle cx="7.4" cy="8.2" r="2" fill="#fff" /><path d="M4.4 18.2l4.8-6.1 3.7 4.1 3.2-3.5 4.7 5.5z" fill="#fff" /></svg></i><span>背景/素材</span></button>
    <button class="tool" id="tTpl" @click="openPanel('tpl')"><i><svg class="solid" viewBox="0.25 0.25 23.5 23.5"><rect x="2.6" y="4" width="18.8" height="16" rx="3" fill="currentColor" /><path d="M6.2 8.2h11.6M6.2 12h11.6M6.2 15.8h11.6" stroke="#fff" stroke-width="1.25" /><path d="M9.4 6.2v11.6M14.6 6.2v11.6" stroke="#fff" stroke-width="1.25" /></svg></i><span>模板库</span></button>
    <button class="tool" id="tVideo" title="选本地视频 → 加为视频节目并切到它；有常用记录先弹记录框；右键：添加本地视频… / 添加在线视频…" @click="onTVideo" @contextmenu="onVideoCtx">
      <i><svg class="solid" viewBox="0.075 0.375 23.25 23.25"><rect x="2.4" y="5.4" width="12.8" height="13.2" rx="2" fill="currentColor" /><path d="M15.2 9.3L21 6.5v11l-5.8-2.8z" fill="currentColor" /></svg></i><span>播放视频</span>
    </button>
    <button class="tool" id="tMusic" title="播放本地音乐；已有声音时点一下暂停/继续；空态有本地记录弹记录框、否则选文件；右键：添加在线音乐…" @click="onTMusic" @contextmenu="onMusicCtx">
      <i><svg class="solid" viewBox="0.75 0.75 22.5 22.5"><circle cx="12" cy="12" r="9" fill="currentColor" /><path d="M10 15V8.6l5.5-1.4v7" fill="none" stroke="#fff" stroke-width="1.4" /><circle cx="8.6" cy="15.4" r="2.1" fill="#fff" /></svg></i><span>播放音乐</span>
    </button>
    <button class="tool" id="tPPT" :class="{ on: ppt.playing }" title="导入并播放 PPT；调用本机 WPS / PowerPoint 原生放映，保留动画和切换效果" @click="togglePptToolbar">
      <i><svg class="solid" viewBox="0 0 24 24"><rect x="2.4" y="4.6" width="19.2" height="14.8" rx="2.4" fill="currentColor" /><rect x="4.7" y="7.2" width="9.8" height="1.6" rx=".8" fill="#fff" /><rect x="4.7" y="10.4" width="12.5" height="1.6" rx=".8" fill="#fff" /><path d="M11.2 13.5l4.6 2.6-4.6 2.6z" fill="#fff" /></svg></i><span>播放PPT</span>
    </button>
    <button class="tool" id="tInbox" title="收件箱：手机投过来的文字 / 视频 / 音乐 / PPT" @click="openInbox"><i><svg class="solid" viewBox="0.25 0.25 23.5 23.5"><rect x="2.6" y="5.2" width="18.8" height="13.6" rx="2.4" fill="currentColor" /><path d="M4.4 7.6l7.6 5.4 7.6-5.4" fill="none" stroke="#fff" stroke-width="1.4" /></svg></i><span>收件箱</span><em class="ibx-badge" id="inboxBadge" :style="{ display: inboxShow() }">{{ inboxBadge() }}</em></button>
    <button class="tool" id="tPhone" title="互联：同一 Wi-Fi 扫码即可翻页 / 上传 / 看投屏；右键设置节目单背景" @click="openHp" @contextmenu="onPhoneCtx"><i><svg class="solid" viewBox="1.25 2.807 21.5 21.5"><path d="M3.4 9.1a13.2 13.2 0 0 1 17.2 0" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" /><path d="M6.5 12.8a8.6 8.6 0 0 1 11 0" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" /><path d="M9.4 16.4a4.1 4.1 0 0 1 5.2 0" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" /><circle cx="12" cy="19.6" r="1.6" fill="currentColor" /></svg></i><span>互联</span></button>
    <button class="tool" id="tNotice" title="发一条通知到投影画面" @click="openPanel('notice')">
      <i><svg class="solid" viewBox="0.738 0.59 22.621 22.621"><path d="M3 9.2v5.6h3.2l5.8 4.2V4.8L6.2 9.2H3z" fill="currentColor" /><path d="M15.8 8.4a5.2 5.2 0 0 1 0 7.2" fill="none" stroke="currentColor" stroke-width="1.2" /><path d="M18.5 5.8a8.7 8.7 0 0 1 0 12.4" fill="none" stroke="currentColor" stroke-width="1.2" /></svg></i><span>通知</span>
    </button>
    <button class="tool" id="tFav" title="收藏：单页 / 多页 / 经文 / 整个节目单；右键可直接收藏当前整单" @click="openPanel('fav')" @contextmenu="onFavCtx">
      <i><svg class="solid" viewBox="0.625 0.225 22.75 22.75"><path d="M12 2.9l2.8 5.7 6.3.9-4.6 4.5 1.1 6.3L12 17.3l-5.6 3 1.1-6.3L2.9 9.5l6.3-.9z" fill="currentColor" /></svg></i><span>收藏</span>
    </button>
    <span class="sp"></span>
    <button id="projBtn" :class="{ 'proj-on': displayIsOpen() }" @click="toggleProjection">{{ displayIsOpen() ? '关闭投影 Esc' : '打开投影 F1' }}</button>
    <button id="fStyle" class="hutil" title="打开样式面板" style="display:none">样式</button>
    <button id="fTpl" class="hutil" title="模板：标题 + 主体，歌曲 / 经文 两套" style="display:none">模板</button>
    <button id="setBtn" title="软件设置（默认字号/字体）" style="padding:2px 8px;font-size:13px" @click="togglePanel('set')">⚙</button>
    <ThemeTrigger id="themeBtn" @click="togglePanel('theme')" />
    <button id="kbdHelp" title="快捷键说明" style="padding:2px 9px;font-size:13px;line-height:18px" @click="togglePanel('kbd')">?</button>
    <span style="width:6px"></span>
    <span class="dot" id="linkDot" title="未投屏"></span>
    <div class="wctl">
      <button id="wMin" title="最小化" @click="shellWindow('minimize')"><svg class="wico" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/></svg></button>
      <button id="wMax" title="最大化 / 还原" @click="shellWindow('maximize')"><svg class="wico" viewBox="0 0 24 24" aria-hidden="true"><rect x="4.5" y="8.5" width="11" height="11" rx="1.4"/><path d="M8.5 8.5V6.6A2.1 2.1 0 0 1 10.6 4.5h6.8A2.1 2.1 0 0 1 19.5 6.6v6.8a2.1 2.1 0 0 1-2.1 2.1h-1.9"/></svg></button>
      <button id="wClose" class="wclose" title="关闭窗口" @click="shellWindow('close')"><svg class="wico" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg></button>
    </div>
  </header>
</template>