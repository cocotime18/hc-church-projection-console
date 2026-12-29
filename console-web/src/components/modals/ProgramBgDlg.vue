<script setup lang="ts">
// 2026-12-28：节目单（扫码纯展示）背景设置。入口：顶栏「互联」右键 → 设置节目单背景… / 手机端入口弹窗。
// 默认「跟随投影」：手机节目单自动用投影当前页的背景图和底色，投影切页也跟着变；
// 可单独调整压暗/模糊，也可切换成自定义图片 / 纯色底（改 data/program-bg.json，经 core-svc programBg.get/set）。
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import { closePanel, showToast } from '../../stores/console'
import { cmd } from '../../ipc/core'
import { CMD } from '../../ipc/commands'

type BgMode = 'follow' | 'custom' | 'none'
interface BgConfig {
  mode: BgMode
  path: string
  dim: number
  blur: number
  bgColor: string
  version?: number
}
interface RegItem {
  id?: string
  name?: string
  file?: string
  thumb?: string
}
interface BgItem {
  id: string
  name: string
  path: string
  src: string
}

const cfg = reactive<BgConfig>({
  mode: 'follow',
  path: '',
  dim: 0.42,
  blur: 0,
  bgColor: '#0b1220',
})
const allItems = ref<BgItem[]>([])
const loading = ref(true)
const saving = ref(false)
const query = ref('')
const IMG_RE = /\.(png|jpe?g|webp|gif|bmp|avif)$/i

function pickPath(it: RegItem): string {
  const file = String(it.file || '').trim()
  const thumb = String(it.thumb || '').trim()
  if (file && IMG_RE.test(file)) return file
  if (thumb && IMG_RE.test(thumb)) return thumb
  return ''
}

const filteredItems = computed(() => {
  const q = query.value.trim().toLowerCase()
  return q ? allItems.value.filter(x => x.name.toLowerCase().includes(q)) : allItems.value
})
const selectedItem = computed(() => allItems.value.find(x => x.path === cfg.path) || null)
const previewSrc = computed(() => {
  if (cfg.mode !== 'custom' || !cfg.path) return ''
  if (selectedItem.value) return selectedItem.value.src
  try {
    return convertFileSrc(cfg.path.replace(/\\/g, '/'))
  } catch {
    return ''
  }
})
const previewHint = computed(() => {
  if (cfg.mode === 'follow') return '跟随投影当前页背景'
  if (cfg.mode === 'custom') return cfg.path ? (selectedItem.value?.name || '自定义图片') : '纯色底'
  return '纯色底'
})
const phoneBgStyle = computed(() => ({
  backgroundColor: /^#[0-9a-fA-F]{3}([0-9a-fA-F]{3})?$/.test(cfg.bgColor || '') ? cfg.bgColor : '#0b1220',
}))
const phoneLayerStyle = computed(() => {
  const blur = Math.max(0, Math.min(20, Number(cfg.blur) || 0))
  return {
    backgroundImage: previewSrc.value ? `url("${previewSrc.value.replace(/"/g, '%22')}")` : 'none',
    filter: blur > 0 ? `blur(${blur}px)` : 'none',
    transform: blur > 0 ? 'scale(1.05)' : 'none',
  }
})
const shadeStyle = computed(() => {
  const dim = Math.max(0, Math.min(0.92, Number(cfg.dim) || 0))
  return {
    background: `linear-gradient(180deg, rgba(7,11,19,${Math.max(0, dim - 0.10).toFixed(2)}) 0%, rgba(5,8,14,${Math.min(0.96, dim + 0.16).toFixed(2)}) 100%)`,
  }
})

async function load(): Promise<void> {
  loading.value = true
  try {
    const r = await cmd<{ config?: Partial<BgConfig> }>(CMD.programBgGet)
    const c = r?.config || {}
    cfg.mode = c.mode === 'custom' || c.mode === 'none' ? c.mode : 'follow'
    cfg.path = String(c.path || '')
    cfg.dim = Math.max(0, Math.min(0.92, Number(c.dim ?? 0.42)))
    cfg.blur = Math.max(0, Math.min(20, Number(c.blur ?? 0)))
    cfg.bgColor = /^#[0-9a-fA-F]{3}([0-9a-fA-F]{3})?$/.test(String(c.bgColor || '')) ? String(c.bgColor).toLowerCase() : '#0b1220'
    const b = await cmd<{ items?: RegItem[] }>(CMD.bgsList)
    const seen = new Set<string>()
    const list: BgItem[] = []
    for (const it of b?.items || []) {
      const path = pickPath(it)
      if (!path || seen.has(path)) continue
      seen.add(path)
      let src = ''
      try {
        src = convertFileSrc(path.replace(/\\/g, '/'))
      } catch {
        continue
      }
      if (!src) continue
      list.push({
        id: String(it.id || path),
        name: String(it.name || path.split(/[\\/]/).pop() || '背景图'),
        path,
        src,
      })
    }
    allItems.value = list
  } catch (e) {
    showToast('读取节目单背景设置失败：' + String((e as Error)?.message ?? e), 'error')
  } finally {
    loading.value = false
  }
}

async function save(): Promise<void> {
  if (saving.value) return
  saving.value = true
  try {
    const r = await cmd<{ config?: BgConfig }>(CMD.programBgSet, {
      config: {
        mode: cfg.mode,
        path: cfg.mode === 'custom' ? cfg.path : '',
        dim: Math.max(0, Math.min(0.92, Number(cfg.dim) || 0)),
        blur: Math.max(0, Math.min(20, Number(cfg.blur) || 0)),
        bgColor: cfg.bgColor,
      },
    })
    if (r?.config) {
      cfg.version = r.config.version
      cfg.path = r.config.path || cfg.path
    }
    showToast('节目单背景已保存，扫码手机上的节目单会自动更新', 'info')
    closePanel()
  } catch (e) {
    showToast('保存失败：' + String((e as Error)?.message ?? e), 'error')
  } finally {
    saving.value = false
  }
}

function pickBg(it: BgItem): void {
  cfg.mode = 'custom'
  cfg.path = it.path
}
function clearBg(): void {
  cfg.path = ''
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape') {
    e.stopPropagation()
    closePanel()
  }
}

onMounted(() => {
  document.addEventListener('keydown', onKey, true)
  void load()
})
onBeforeUnmount(() => document.removeEventListener('keydown', onKey, true))
</script>

<template>
  <div class="hdialog on" id="programBgDlg" @click.self="closePanel">
    <div class="hdbox pbgbox">
      <div class="pbghead">
        <b>节目单背景</b>
        <span>扫码打开的「节目单」纯展示页 · 默认跟投影，可单独微调</span>
      </div>

      <div class="pbgmain">
        <!-- 手机节目单小预览 -->
        <div class="pbgPreviewCol">
          <div class="pbgPhone" :style="phoneBgStyle">
            <div class="pbgPhoneBg" :class="{ follow: cfg.mode === 'follow' && !previewSrc }" :style="phoneLayerStyle"></div>
            <div class="pbgPhoneShade" :style="shadeStyle"></div>
            <div class="pbgPhoneContent">
              <div class="pbgEyebrow">PROGRAM · 聚会节目单</div>
              <div class="pbgTitle">主日聚会</div>
              <div class="pbgMeta">共 6 项 · 当前第 2 项</div>
              <div class="pbgCard current">
                <span class="no">2</span>
                <div class="body"><div class="top"><b>奇异恩典</b><em class="song">歌曲</em><i>正在</i></div><small>奇异恩典，何等甘甜</small></div>
              </div>
              <div class="pbgCard">
                <span class="no">3</span>
                <div class="body"><div class="top"><b>约翰福音 3:16</b><em class="bible">经文</em></div><small>神爱世人，甚至将他的独生子赐给他们</small></div>
              </div>
              <div class="pbgCard">
                <span class="no">4</span>
                <div class="body"><div class="top"><b>欢迎新朋友</b><em class="text">文字</em></div></div>
              </div>
            </div>
          </div>
          <div class="pbgPreviewHint">{{ previewHint }}</div>
        </div>

        <!-- 设置区 -->
        <div class="pbgSetCol">
          <div class="pbgRow">
            <div class="pbgLabel">背景来源</div>
            <div class="pbgModes">
              <button id="pbgModeFollow" type="button" :class="{ on: cfg.mode === 'follow' }" @click="cfg.mode = 'follow'">跟随投影</button>
              <button id="pbgModeCustom" type="button" :class="{ on: cfg.mode === 'custom' }" @click="cfg.mode = 'custom'">自定义图片</button>
              <button id="pbgModeNone" type="button" :class="{ on: cfg.mode === 'none' }" @click="cfg.mode = 'none'">纯色底</button>
            </div>
            <p class="pbgTip">
              <template v-if="cfg.mode === 'follow'">跟着投影当前页的背景图和底色走，投影切页时节目单也会自动换；下面的压暗/模糊只影响节目单。</template>
              <template v-else-if="cfg.mode === 'custom'">节目单单独用一张图当背景，不影响投影；下面压暗/模糊可随时微调。</template>
              <template v-else>不用背景图，只用一个底色，最清爽。</template>
            </p>
          </div>

          <div v-if="cfg.mode === 'custom'" class="pbgRow">
            <div class="pbgLabelRow">
              <span class="pbgLabel">选背景图（来自背景/素材库）</span>
              <button id="pbgClearImg" type="button" class="pbgMini" :class="{ on: !cfg.path }" @click="clearBg">不用图片</button>
            </div>
            <input v-model="query" class="pbgSearch" type="search" placeholder="搜索背景图名称…">
            <div class="pbgGrid">
              <button
                v-for="it in filteredItems"
                :key="it.id"
                type="button"
                class="pbgThumb"
                :class="{ on: cfg.path === it.path }"
                :title="it.name"
                @click="pickBg(it)"
              >
                <img :src="it.src" alt="" loading="lazy" draggable="false">
              </button>
              <div v-if="loading" class="pbgEmpty">正在读取背景库…</div>
              <div v-else-if="!filteredItems.length" class="pbgEmpty">没有找到可用的背景图片</div>
            </div>
          </div>

          <div class="pbgRow pbgTwo">
            <label class="pbgField">
              <span>底色</span>
              <span class="pbgColorWrap">
                <input v-model="cfg.bgColor" type="color">
                <input v-model="cfg.bgColor" type="text" maxlength="7" spellcheck="false">
              </span>
            </label>
            <div class="pbgField">
              <span>压暗 <b>{{ Math.round((Number(cfg.dim) || 0) * 100) }}%</b></span>
              <input id="pbgDim" v-model.number="cfg.dim" type="range" min="0" max="0.92" step="0.01">
            </div>
            <div class="pbgField">
              <span>模糊 <b>{{ Math.round(Number(cfg.blur) || 0) }}px</b></span>
              <input id="pbgBlur" v-model.number="cfg.blur" type="range" min="0" max="16" step="1">
            </div>
          </div>
        </div>
      </div>

      <div class="pbgFoot">
        <span>保存后，扫码手机上的节目单会在几秒内自动更新。</span>
        <div class="pbgBtns">
          <button id="pbgCancel" type="button" @click="closePanel">取消</button>
          <button id="pbgSave" type="button" class="gold" :disabled="saving" @click="save">{{ saving ? '保存中…' : '保存设置' }}</button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.pbgbox {
  width: min(820px, 94vw);
  max-height: 90vh;
  display: flex;
  flex-direction: column;
  padding: 18px 20px 14px;
}
.pbghead {
  display: flex;
  align-items: baseline;
  gap: 12px;
  margin-bottom: 12px;
}
.pbghead b { font-size: 16px; }
.pbghead span { font-size: 12px; color: var(--muted, #7b8494); }
.pbgmain {
  display: flex;
  gap: 18px;
  min-height: 0;
  overflow: auto;
}
.pbgPreviewCol {
  flex: none;
  width: 218px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
}
.pbgPhone {
  position: relative;
  width: 212px;
  height: 420px;
  border-radius: 26px;
  overflow: hidden;
  border: 1px solid rgba(255, 255, 255, 0.14);
  box-shadow: 0 14px 34px rgba(0, 0, 0, 0.32);
  isolation: isolate;
}
.pbgPhoneBg {
  position: absolute;
  inset: 0;
  background-size: cover;
  background-position: center;
  z-index: 0;
}
.pbgPhoneBg.follow {
  background:
    radial-gradient(120% 140% at 0% 0%, rgba(232, 185, 106, 0.24), transparent 55%),
    linear-gradient(150deg, #1d2638 0%, #121824 65%, #0d121b 100%);
}
.pbgPhoneShade { position: absolute; inset: 0; z-index: 1; }
.pbgPhoneContent {
  position: relative;
  z-index: 2;
  width: 100%;
  box-sizing: border-box;
  padding: 20px 12px 12px;
  color: #fff;
}
.pbgEyebrow {
  font-size: 7px;
  letter-spacing: 0.2em;
  color: #e8b96a;
}
.pbgTitle {
  font-family: "Noto Serif SC", "Songti SC", serif;
  font-size: 20px;
  margin: 5px 0 4px;
  color: #fff8e9;
}
.pbgMeta { font-size: 8px; color: #d7c9ae; margin-bottom: 9px; }
.pbgCard {
  display: grid;
  grid-template-columns: 20px minmax(0, 1fr);
  gap: 7px;
  align-items: start;
  width: 100%;
  box-sizing: border-box;
  padding: 7px;
  border-radius: 9px;
  margin-bottom: 6px;
  background: rgba(18, 24, 36, 0.68);
  border: 1px solid rgba(255, 255, 255, 0.08);
}
.pbgCard.current {
  border-color: rgba(232, 185, 106, 0.5);
  background: linear-gradient(140deg, rgba(232, 185, 106, 0.18), rgba(18, 24, 36, 0.7));
}
.pbgCard .no {
  flex: none;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: rgba(232, 185, 106, 0.16);
  color: #e8c489;
  font-size: 9px;
  display: flex;
  align-items: center;
  justify-content: center;
  font-weight: 700;
}
.pbgCard.current .no { background: #e8b96a; color: #22180a; }
.pbgCard .body { display: block; width: 100%; min-width: 0; overflow: hidden; }
.pbgCard .top { display: flex; align-items: center; flex-wrap: nowrap; gap: 4px; min-width: 0; }
.pbgCard b { flex: 1 1 auto; min-width: 0; font-size: 10px; color: #f2f4f9; line-height: 1.3; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pbgCard small {
  display: block;
  max-width: 100%;
  font-size: 8px;
  color: #a4aec0;
  margin-top: 2px;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.pbgCard em {
  flex: none;
  font-style: normal;
  font-size: 7px;
  padding: 1px 4px;
  border-radius: 4px;
  color: #f5cd86;
  background: rgba(232, 185, 106, 0.14);
  white-space: nowrap;
}
.pbgCard em.bible { color: #8be6bb; background: rgba(98, 214, 164, 0.12); }
.pbgCard em.text { color: #d3c2ff; background: rgba(165, 138, 255, 0.12); }
.pbgCard i {
  flex: none;
  font-style: normal;
  font-size: 7px;
  padding: 1px 4px;
  border-radius: 999px;
  background: #e8b96a;
  color: #2a1e0a;
  font-weight: 700;
  white-space: nowrap;
}
.pbgPreviewHint {
  font-size: 11px;
  color: var(--muted, #7b8494);
  max-width: 210px;
  text-align: center;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.pbgSetCol {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.pbgRow { display: flex; flex-direction: column; gap: 7px; }
.pbgLabel { font-size: 12px; font-weight: 600; color: var(--ink, #222); }
.pbgLabelRow { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
.pbgModes { display: flex; gap: 6px; }
.pbgModes button {
  flex: 1;
  padding: 8px 6px;
  font-size: 12px;
  border-radius: 8px;
  border: 1px solid var(--line, #d8dde5);
  background: var(--card, #fff);
  color: var(--ink, #222);
  cursor: pointer;
}
.pbgModes button.on {
  border-color: #3d7bfa;
  background: rgba(61, 123, 250, 0.1);
  color: #255fd8;
  font-weight: 600;
}
.pbgTip {
  margin: 0;
  font-size: 11.5px;
  line-height: 1.6;
  color: var(--muted, #7b8494);
}
.pbgMini {
  padding: 3px 8px;
  font-size: 11px;
  border-radius: 6px;
  border: 1px solid var(--line, #d8dde5);
  background: transparent;
  color: var(--muted, #7b8494);
  cursor: pointer;
}
.pbgMini.on { border-color: #3d7bfa; color: #255fd8; background: rgba(61, 123, 250, 0.08); }
.pbgSearch {
  width: 100%;
  box-sizing: border-box;
  padding: 6px 9px;
  font-size: 12px;
  border-radius: 7px;
  border: 1px solid var(--line, #d8dde5);
  background: var(--card, #fff);
  color: var(--ink, #222);
}
.pbgGrid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(64px, 1fr));
  gap: 7px;
  max-height: 168px;
  overflow: auto;
  padding: 2px;
}
.pbgThumb {
  position: relative;
  aspect-ratio: 16 / 10;
  border-radius: 8px;
  overflow: hidden;
  border: 2px solid transparent;
  padding: 0;
  background: #10151f;
  cursor: pointer;
}
.pbgThumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
.pbgThumb.on { border-color: #3d7bfa; box-shadow: 0 0 0 2px rgba(61, 123, 250, 0.24); }
.pbgEmpty {
  grid-column: 1 / -1;
  padding: 18px 8px;
  text-align: center;
  font-size: 12px;
  color: var(--muted, #7b8494);
}
.pbgTwo { gap: 12px; }
.pbgField { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--ink, #222); }
.pbgField b { color: #255fd8; font-weight: 600; }
.pbgColorWrap { display: flex; gap: 6px; align-items: center; }
.pbgColorWrap input[type="color"] {
  width: 34px;
  height: 28px;
  padding: 0;
  border: 1px solid var(--line, #d8dde5);
  border-radius: 6px;
  background: transparent;
  cursor: pointer;
}
.pbgColorWrap input[type="text"] {
  width: 78px;
  padding: 5px 7px;
  font-size: 12px;
  border: 1px solid var(--line, #d8dde5);
  border-radius: 6px;
  background: var(--card, #fff);
  color: var(--ink, #222);
}
.pbgFoot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 12px;
  padding-top: 10px;
  border-top: 1px solid var(--line, #e3e7ee);
  font-size: 11.5px;
  color: var(--muted, #7b8494);
}
.pbgBtns { display: flex; gap: 8px; flex: none; }
.pbgBtns button { padding: 6px 16px; border-radius: 8px; }
</style>