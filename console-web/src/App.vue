<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import { IMPORT_EXTS, importSessionDroppedFile, showToast, store } from './stores/console'
import HomeView from './views/HomeView.vue'
import MainView from './views/MainView.vue'
import CtxMenu from './components/CtxMenu.vue'
import TransferMenu from './components/TransferMenu.vue'
import DialogHost from './components/DialogHost.vue'
import InboxModal from './components/modals/InboxModal.vue'
import HpDlg from './components/modals/HpDlg.vue'
import ProgramBgDlg from './components/modals/ProgramBgDlg.vue'
import PrompterFloat from './components/PrompterFloat.vue'
import LinkDlg from './components/modals/LinkDlg.vue'
import LocalMediaDlg from './components/modals/LocalMediaDlg.vue'
import SongMissingDlg from './components/modals/SongMissingDlg.vue'

// ---------- P1-8：窗口拖放导入（.HC/.pcast/.pect/.rar/.7z/.json） ----------
function hasFiles(e: DragEvent): boolean {
  const dt = e.dataTransfer
  if (!dt) return false
  if (dt.types && Array.from(dt.types).includes('Files')) return true
  return !!(dt.files && dt.files.length)
}
function onWinDragOver(e: DragEvent): void {
  if (!hasFiles(e)) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy'
}
async function onWinDrop(e: DragEvent): Promise<void> {
  const files = e.dataTransfer?.files
  if (!files || !files.length) return
  e.preventDefault()
  const list = Array.from(files)
  const okExt = new Set(IMPORT_EXTS.map((x) => x.toLowerCase()))
  let handled = 0
  for (const f of list) {
    const ext = (String(f?.name || '').match(/\.([A-Za-z0-9]+)$/)?.[1] || '').toLowerCase()
    if (!okExt.has(ext)) continue
    handled++
    await importSessionDroppedFile(f)
  }
  if (!handled) showToast('拖入的文件不是场次包 / 节目单（支持 .HC/.pcast/.pect/.rar/.7z/.json）', 'info')
}
onMounted(() => {
  window.addEventListener('dragover', onWinDragOver)
  window.addEventListener('drop', onWinDrop)
})
onBeforeUnmount(() => {
  window.removeEventListener('dragover', onWinDragOver)
  window.removeEventListener('drop', onWinDrop)
})
</script>

<template>
  <HomeView v-if="store.screen === 'home'" />
  <MainView v-else />
  <div class="toast" :class="{ show: !!store.toast }" id="toast">{{ store.toast?.text ?? '' }}</div>
  <!-- P2-2：导入/导出进度条（照搬 6.3 #pkbar 同款位置/结构/样式；完成/失败有明确状态） -->
  <div
    v-if="store.transferPb.active"
    id="pkbar"
    class="pkbar on"
    :class="['pkbar-' + store.transferPb.phase, 'pkbar-' + store.transferPb.dir]"
    :data-phase="store.transferPb.phase"
    role="status"
    aria-live="polite"
  >
    <div class="pkh">
      <b>{{ store.transferPb.dir === 'import' ? '正在导入场次包' : '正在导出场次包' }}</b>
      <span id="pkMsg">{{ store.transferPb.msg }}</span>
      <em id="pkPct">{{ store.transferPb.pct }}%</em>
    </div>
    <div class="pktr"><i id="pkFill" :style="{ width: store.transferPb.pct + '%' }"></i></div>
    <div class="pktip">包越大越慢，期间别关窗口；完成会自动消失。</div>
  </div>
  <!-- W3：右下角状态角标（位置/风格同 6.3 #hcHealth：小字、不挡鼠标；在线=已连上 core） -->
  <div
    v-if="!store.mock && store.screen === 'main'"
    id="hcHealth"
    class="hc-health"
    :class="{ off: !store.connected }"
    :title="store.connected ? '已连接 core（v1.1）' : 'core 未连接，正在重连…'"
  >{{ store.connected ? '● 在线' : '○ 离线' }} · v1.1.0</div>
  <!-- W4：全局右键菜单 + 通用对话框（改字/改名/确认） -->
  <CtxMenu />
  <!-- W7c：「转移」菜单（顶栏「转移 ▾」/ 首页「转移 ▾」共用：导入 + 导出 + 新版工程包/旧版 + PPT + 便携包） -->
  <TransferMenu />
  <DialogHost />
  <!-- W5d：收件箱（首页 / 主界面都能开，6.3 #inboxModal 是顶层元素） -->
  <InboxModal v-if="store.panel === 'inbox'" />
  <!-- W5e：手机端入口（6 个角色短链 + 二维码，6.3 #hpDlg） -->
  <HpDlg v-if="store.panel === 'hp'" />
  <!-- 2026-12-28：互联右键 / 手机端入口 → 节目单背景设置（默认跟投影当前背景，可单独调） -->
  <ProgramBgDlg v-if="store.panel === 'programbg'" />
  <!-- W8b-2：独立提词浮窗（6.3 #prompterFloat；右栏「独立」按钮开关） -->
  <PrompterFloat />
  <!-- W9c（A5/A2）：添加在线音乐/视频（6.3 #hMusicDlg）与常用本地记录（6.3 #hLocalDlg）对话框 -->
  <LinkDlg />
  <LocalMediaDlg />
  <!-- W9d（A3）：按《歌名》清单批量加歌的缺歌全屏页（6.3 #songListMissing） -->
  <SongMissingDlg v-if="store.songMissing" />
</template>