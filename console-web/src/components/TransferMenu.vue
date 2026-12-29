<script setup lang="ts">
// W7c：「转移」菜单 —— 顶栏与首页共用；6.3 的「导入」「导出」「导出PPT」三个键并成一个「转移 ▾」入口。
// P1-8：导入先选目标（接到当前节目单末尾 / 存成新场次卡片）再挑文件；导出保存框按后缀支持 .HC/.pcast/.pect/.json/.7z。
import { onBeforeUnmount, onMounted, watch } from 'vue'
import {
  canAppendImport, closeTransferMenu, exportSessionPectOld, exportSessionPack, exportSessionPcast,
  exportSessionPortable, exportSessionPptx, importSessionPack, transferMenu, transferState, type ImportMode,
} from '../stores/console'

interface XferItem { id: string; label: string; hint: string; run: () => Promise<void>; sep?: boolean }

const items: XferItem[] = [
  { id: 'import', label: '导入', hint: '导入场次包 / 节目单（.HC / .pcast / .pect / .rar / .7z / .json）→ 选目标再挑文件', run: async () => { /* 在 onItem 里展开两项 */ } },
  { id: 'pack', label: '导出', hint: '按后缀导出：.HC / .pcast / .pect / .json（无素材节目单）/ .7z', run: exportSessionPack, sep: true },
  { id: 'compatNew', label: '导出新版工程包', hint: '新版工程包 .pcast（project.json + 素材）', run: exportSessionPcast },
  { id: 'compatOld', label: '导出旧版工程包', hint: '旧版工程包 .pect（index + 素材平铺）', run: exportSessionPectOld },
  { id: 'ppt', label: '导出ppt', hint: '每页一张 16:9 幻灯片（.pptx）', run: exportSessionPptx },
  { id: 'portable', label: '导出便携包', hint: '软件 + 自带场次 + WebView2 安装包（.zip）', run: exportSessionPortable },
]

async function onItem(it: XferItem): Promise<void> {
  if (it.id === 'import') {
    transferState.importPick = true
    return
  }
  closeTransferMenu()
  await it.run()
}

async function pickImportTarget(mode: ImportMode): Promise<void> {
  transferState.importMode = mode
  transferState.importPick = false
  closeTransferMenu()
  await importSessionPack(mode)
}

function appendOK(): boolean {
  return canAppendImport()
}

watch(
  () => transferMenu.on,
  (on) => {
    if (!on) transferState.importPick = false
  },
)

function onDocPointer(e: MouseEvent): void {
  if (!transferMenu.on) return
  const el = e.target as HTMLElement | null
  if (el && el.closest('#transferMenu')) return
  closeTransferMenu()
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape') closeTransferMenu()
}
onMounted(() => {
  document.addEventListener('mousedown', onDocPointer, true)
  document.addEventListener('keydown', onKey)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onDocPointer, true)
  document.removeEventListener('keydown', onKey)
})
</script>

<template>
  <div
    v-if="transferMenu.on"
    id="transferMenu"
    class="transfer-menu"
    :style="{ left: transferMenu.x + 'px', top: transferMenu.y + 'px' }"
    @click.stop @mousedown.stop @contextmenu.prevent
  >
    <!-- P1-8：导入第一步——先选导入目标（追加到当前节目单末尾 / 存成新场次卡片） -->
    <div v-if="transferState.importPick" id="xferImportPick">
      <b style="font-size:12px;padding:2px 6px">导入到哪里？</b>
      <button id="xferImportAppend" type="button" :disabled="!appendOK()" :title="appendOK() ? '把包里的节目追加到当前节目单末尾（不覆盖现有节目）' : '先打开一个有节目的场次，才能追加到末尾'" style="text-align:left" @click.stop="pickImportTarget('append')">
        <b>接到当前节目单末尾</b>
        <span>不新建卡片，整套节目接在现有末尾（默认）</span>
      </button>
      <button id="xferImportNew" type="button" title="导入成一个新的场次卡片（原场次不受影响）" style="text-align:left" @click.stop="pickImportTarget('new')">
        <b>存成新卡片</b>
        <span>另开一张场次，当前这张一个字不动</span>
      </button>
      <button id="xferImportBack" type="button" title="返回转移菜单" style="text-align:left" @click.stop="transferState.importPick = false">
        <span>‹ 返回</span>
      </button>
    </div>
    <template v-else>
      <template v-for="it in items" :key="it.id">
        <div v-if="it.sep" class="xsep"></div>
        <button :id="'xferItem-' + it.id" :data-xfer="it.id" :title="it.hint" @click.stop="onItem(it)">
          <b>{{ it.label }}</b><span>{{ it.hint }}</span>
        </button>
      </template>
    </template>
  </div>
</template>