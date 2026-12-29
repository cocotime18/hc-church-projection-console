<script setup lang="ts">
// 设置窗（6.3 `#setPanel` 原样 markup；W5 接 settings.get / settings.set）：
// 默认字号/默认字体只用于「以后新加的节目」，已有节目按各自模板/样式不动（6.3 同口径）。
import { computed, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { cmd } from '../../ipc/core'
import { CMD } from '../../ipc/commands'
import type { SettingsData } from '../../ipc/types'
import {
  localRootFromRoots,
  materialRootsForLocalRoot,
  mergeMediaRoots,
  normalizeDirPath,
  type MaterialRoot,
} from '../../lib/mediaRoots'
import { closePanel, loadFonts, openPanel, saveDefaultText, showToast, store } from '../../stores/console'

const scale = ref(100)
const font = ref('Microsoft YaHei')
/** 位置：贴在 ⚙ 下方（6.3 showSetPanel：left=clamp(⚙.left-240, 8, innerWidth-320)，top=⚙.bottom+6） */
const pos = ref<{ left: string; top: string }>({ left: 'calc(100vw - 330px)', top: '56px' })

/** 下拉选项：fonts.list 真实清单；当前值不在清单里时临时补一条（6.3 setFontSelectValue 同款） */
const opts = computed(() => {
  const list = store.fonts.map(f => ({ v: f.family, t: f.name }))
  if (!list.length) return [{ v: 'Microsoft YaHei', t: '微软雅黑' }]
  if (!list.some(o => o.v === font.value)) list.unshift({ v: font.value, t: font.value + '（原字体）' })
  return list
})

function fill(s: SettingsData): void {
  if (typeof s.scale === 'number' && s.scale > 0) scale.value = Math.round(s.scale * 100)
  if (typeof s.font === 'string' && s.font) font.value = s.font
}

onMounted(async () => {
  const b = document.getElementById('setBtn')?.getBoundingClientRect()
  if (b) {
    const left = Math.max(8, Math.min(b.left - 240, window.innerWidth - 320))
    pos.value = { left: `${left}px`, top: `${b.bottom + 6}px` }
  }
  void loadFonts()
  void updRefresh()
  void loadRoots()
  if (store.settings) fill(store.settings as SettingsData)
  if (!store.mock) {
    try {
      fill(await cmd<SettingsData>(CMD.settingsGet))
    } catch {
      /* 用 snapshot 的 settings 兜底 */
    }
  }
})

async function save(): Promise<void> {
  const name = opts.value.find(o => o.v === font.value)?.t ?? font.value
  if (await saveDefaultText(scale.value / 100, font.value, name)) closePanel()
}

// ---------- 本地资源存放路径（hc.paths.json → legacyMediaRoot）----------
// 对应兼容投影软件「本地资源存放路径 D:/date」：素材库扫描 <路径>/video、<路径>/image；
// 已有节目里的 D:/date/... 旧路径映射由各服务启动时读取配置，重启软件后全部生效。
const localRoot = ref('D:/date')
const mediaRoots = ref<MaterialRoot[]>([])
const rootsBusy = ref(false)
const derivedRoots = computed(() => materialRootsForLocalRoot(localRoot.value, mediaRoots.value))
const videoRoot = computed(() => derivedRoots.value.find(r => r.key === 'app')?.path || '')
const imageRoot = computed(() => derivedRoots.value.find(r => r.key === 'img')?.path || '')

async function loadRoots(): Promise<void> {
  if (store.mock) return
  let rootsRaw: unknown
  try {
    const m = await cmd<{ roots?: unknown }>(CMD.materialsLoad)
    rootsRaw = m?.roots
    mediaRoots.value = mergeMediaRoots(rootsRaw)
  } catch {
    /* 还没扫描过 materials.json：用本地资源路径兜底 */
  }
  try {
    const r = await invoke<{ path?: string }>('local_root_get')
    if (r?.path) localRoot.value = normalizeDirPath(r.path)
    else localRoot.value = localRootFromRoots(rootsRaw)
  } catch {
    localRoot.value = localRootFromRoots(rootsRaw)
  }
}

async function applyLocalRoot(picked: string): Promise<void> {
  if (rootsBusy.value) return
  const nextRoot = normalizeDirPath(picked)
  if (!nextRoot) {
    showToast('本地资源存放路径不能为空', 'error')
    return
  }
  rootsBusy.value = true
  try {
    if (store.mock) {
      localRoot.value = nextRoot
      showToast(`本地资源存放路径已更新为 ${nextRoot}（预览模式，不改本机配置）`, 'info')
      return
    }
    const saved = await invoke<{ ok?: boolean; path?: string }>('local_root_set', { path: nextRoot })
    if (!saved || saved.ok === false) throw new Error('保存 hc.paths.json 失败')
    const curRoot = normalizeDirPath(saved.path || nextRoot)
    localRoot.value = curRoot
    let curRootsRaw: unknown
    try {
      const m = await cmd<{ roots?: unknown }>(CMD.materialsLoad)
      curRootsRaw = m?.roots
    } catch {
      /* 忽略，按默认 label 生成 */
    }
    const nextRoots = materialRootsForLocalRoot(curRoot, curRootsRaw)
    mediaRoots.value = mergeMediaRoots(nextRoots)
    try {
      const r = await cmd<{ ok?: boolean; roots?: unknown }>(CMD.materialsSetRoots, { roots: nextRoots })
      mediaRoots.value = mergeMediaRoots(r?.roots ?? nextRoots)
    } catch (e) {
      showToast('资源路径已保存，但更新素材库文件夹失败：' + String((e as Error)?.message ?? e), 'error')
      return
    }
    try {
      const scan = await cmd<{ busy?: boolean; started?: boolean }>(CMD.materialsScan, {})
      if (scan?.busy) showToast('当前有扫描任务，稍后会自动按新文件夹扫描', 'info')
    } catch {
      showToast('素材文件夹已保存；请到背景/素材抽屉点「重新扫描」', 'info')
    }
    showToast(`本地资源存放路径已保存为 ${curRoot}；素材库正在按新目录重扫，重启软件后全部生效`, 'info')
  } catch (e) {
    showToast('保存本地资源存放路径失败：' + String((e as Error)?.message ?? e), 'error')
    await loadRoots()
  } finally {
    rootsBusy.value = false
  }
}

async function pickLocalRoot(): Promise<void> {
  if (rootsBusy.value) return
  let picked: string | string[] | null = null
  try {
    picked = await openDialog({
      directory: true,
      multiple: false,
      title: '选择本地资源存放文件夹（类似 D:/date）',
      defaultPath: localRoot.value || undefined,
    })
  } catch (e) {
    showToast('无法打开文件夹选择框：' + String((e as Error)?.message ?? e), 'error')
    return
  }
  if (!picked || Array.isArray(picked)) return
  await applyLocalRoot(picked)
}

// ---------- A11（W9c）：版本更新 / 回滚 —— 6.3 13-settings-search-boot.js 的 UPD 状态机 ----------
// 后端：apps/hc-console-ui/src/update.rs（update_state / update_check / update_download / update_stage / update_apply / update_rollback）
const updVer = ref('v1.1.0')
const updMsg = ref('正式打包版才会执行替换；开发模式只做检测、下载与校验演练。')
const updCheckText = ref('检查更新')
const UPD: { manifest: unknown; fileUrl: string; file: string; mode: 'idle' | 'ready' } = { manifest: null, fileUrl: '', file: '', mode: 'idle' }
function updSay(m: string): void {
  updMsg.value = m
}
async function updRefresh(): Promise<void> {
  try {
    const s = await invoke<{ current?: string }>('update_state')
    if (s && s.current) updVer.value = 'v' + s.current
  } catch {
    /* ignore */
  }
}
async function updCheck(): Promise<void> {
  if (UPD.mode === 'ready') {
    updSay('正在执行替换并重启…')
    const r = await invoke<{ ok?: boolean; message?: string; code?: string }>('update_apply')
    if (r && r.ok) {
      updSay('替换脚本已启动，程序会退出并重启')
      // 替换脚本会等本进程退出再挪目录：放行返回后主动关窗退出（Tauri 宿主退出后会由脚本重启新版本）
      window.setTimeout(() => {
        void invoke('shell_window', { action: 'close' }).catch(() => {})
      }, 600)
      return
    }
    updSay('未执行替换：' + ((r && (r.message || r.code)) || '未知原因'))
    UPD.mode = 'idle'
    updCheckText.value = '检查更新'
    return
  }
  if (UPD.file) {
    updSay('正在解包并校验安装包…')
    const st = await invoke<{ ok?: boolean; message?: string }>('update_stage', { file: UPD.file, manifest: UPD.manifest })
    if (!st || !st.ok) {
      updSay('解包失败：' + ((st && st.message) || '未知'))
      return
    }
    UPD.mode = 'ready'
    updCheckText.value = '立即安装并重启'
    updSay('已通过校验并解包。点“立即安装并重启”即可。')
    return
  }
  updSay('正在检查更新服务器…')
  const r = await invoke<{ ok?: boolean; message?: string; code?: string; current?: string; latest?: string; available?: boolean; manifest?: unknown; fileUrl?: string }>('update_check')
  if (!r || !r.ok) {
    const code = r && r.code ? ` [${r.code}]` : ''
    updSay('检查失败：' + ((r && r.message) || '未配置更新服务器') + code)
    return
  }
  UPD.manifest = r.manifest
  UPD.fileUrl = r.fileUrl || ''
  if (!r.available) {
    updSay('已是最新版本 v' + r.current)
    return
  }
  updSay('发现 v' + r.latest + '，正在下载并校验…')
  const d = await invoke<{ ok?: boolean; message?: string; file?: string }>('update_download', { manifest: r.manifest, fileUrl: r.fileUrl })
  if (!d || !d.ok) {
    updSay('下载失败：' + ((d && d.message) || '未知'))
    return
  }
  UPD.file = d.file || ''
  updSay('下载完成，SHA-256 与清单一致；正在解包…')
  const st = await invoke<{ ok?: boolean; message?: string }>('update_stage', { file: UPD.file, manifest: r.manifest })
  if (!st || !st.ok) {
    updSay('解包失败：' + ((st && st.message) || '未知'))
    return
  }
  UPD.mode = 'ready'
  updCheckText.value = '立即安装并重启'
  updSay('v' + r.latest + ' 已下载、签名与 SHA-256 校验通过，并已解包。可点“立即安装并重启”。')
}
async function updRollback(): Promise<void> {
  const r = await invoke<{ ok?: boolean; message?: string; code?: string; backup?: string }>('update_rollback')
  if (r && r.ok) {
    updSay('回滚脚本已启动：' + (r.backup || ''))
    // 回滚脚本同样等本进程退出后再替换目录并重启旧版本
    window.setTimeout(() => {
      void invoke('shell_window', { action: 'close' }).catch(() => {})
    }, 600)
    return
  }
  updSay('无法回滚：' + ((r && (r.message || r.code)) || '没有备份'))
}
</script>

<template>
  <div class="setpanel open" id="setPanel" :style="pos">
    <div class="tph2">软件设置 · 默认文字</div>
    <div class="row">
      <label>默认字号</label>
      <input id="setScale" v-model.number="scale" type="range" min="70" max="160"><span class="val2" id="setScaleV">{{ scale }}%</span>
    </div>
    <div class="row">
      <label>默认字体</label>
      <select id="setFont" v-model="font">
        <option v-for="o in opts" :key="o.v" :value="o.v">{{ o.t }}</option>
      </select>
      <button id="setFontLib" title="打开字体库：预览并套用到当前节目" style="padding:2px 6px;font-size:12px;white-space:nowrap" @click="openPanel('font')">字体库…</button>
    </div>
    <div class="sethint">这里的字号/字体只用于「新加节目」。已有节目按各自的模板或单独改过的样式保留，不会被这里覆盖。</div>
    <div class="setsec">
      <div class="setlocal-warn">推荐预留1G以上的空间，用来专门存放视频，图片，音频，请不要存放在C盘，可能会导致权限不够，无法读取或写入；设置修改后，不要轻易改动，可能会导致数据丢失！</div>
      <div class="setlocal-row">
        <span class="setlocal-label">本地资源存放路径：</span>
        <span class="setlocal-path" id="setLocalRootPath" :title="localRoot">{{ localRoot }}</span>
        <button type="button" class="setlocal-btn" id="setLocalRootBtn" :disabled="rootsBusy" @click="pickLocalRoot">设置</button>
      </div>
      <div class="sethint setlocal-hint">素材库会扫描 <b>{{ videoRoot }}</b> 和 <b>{{ imageRoot }}</b>。改之前请先把旧 D:/date 里的内容复制到新路径（保持 video / image / imports 子目录结构）；这里只改设置，不搬文件、不删文件，重启软件后全部生效。</div>
    </div>
    <div class="row" style="margin-top:8px">
      <label>版本更新</label>
      <span class="val2" id="updVer">{{ updVer }}</span>
      <button id="updCheck" style="padding:2px 8px;font-size:12px" @click="updCheck">{{ updCheckText }}</button>
      <button id="updRollback" style="padding:2px 8px;font-size:12px" title="恢复到上一个版本的备份" @click="updRollback">回滚</button>
    </div>
    <div class="sethint" id="updMsg">{{ updMsg }}</div>
    <div class="setbtns"><button id="setSave" @click="save">保存为默认</button><button id="setClose" @click="closePanel">关闭</button></div>
  </div>
</template>