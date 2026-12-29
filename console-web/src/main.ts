import { createApp } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import App from './App.vue'
import './styles/v11.css'
import { emptyUi, initBridge, setSkin, showToast, store, hydrateUiFontPrefs, applyUiFontPrefs, type MidView, type PanelId, type ScreenId } from './stores/console'
import { UI_FONT_PREF_KEY } from './lib/uiFontPrefs'
import { THEME_STORAGE_KEY } from './styles/skins'
import { prefsGet } from './lib/shell'

// Tauri 里（真 core）：启动进首页，数据全部由 core://push 灌入。
// 浏览器里（无 Tauri）：W1 静态验收 mock 模式；可用 ?screen=&panel=&view=&skin= 选屏截图。
const tauri = isTauri()
if (tauri) {
  store.mock = false
  store.screen = 'home'
  store.ui = emptyUi()
  store.plan = { name: '', items: [] }
  store.sessions = []
  store.currentSession = ''
  store.templates = []
  void initBridge()
}

// P2-1：界面字体/字重/字号先读 localStorage 立即生效；无 localStorage 时由磁盘 ui-prefs.json 兜底。
hydrateUiFontPrefs()
const hasUiFontLocal = (() => {
  try { return !!localStorage.getItem(UI_FONT_PREF_KEY) } catch { return false }
})()
if (!hasUiFontLocal) {
  void prefsGet().then((p) => {
    const fp = (p as { uiFontPrefs?: { font?: string; weight?: string; size?: string } }).uiFontPrefs
    if (fp) applyUiFontPrefs(fp, false)
  })
}

const q = new URLSearchParams(location.search)
const scr = q.get('screen')
if (scr === 'home' || scr === 'main') store.screen = scr as ScreenId
const pnl = q.get('panel')
if (pnl === 'set' || pnl === 'theme' || pnl === 'tpl' || pnl === 'font' || pnl === 'bible' || pnl === 'songbook' || pnl === 'bg' || pnl === 'notice' || pnl === 'kbd') {
  store.panel = pnl as PanelId
}
const view = q.get('view')
if (view === 'pages' || view === 'lyrics') store.midView = view as MidView
// 皮肤（6.3 原版 17 套语义）：URL ?skin= 优先 → localStorage theme（旧版 v11.skin 仅在 theme 缺失时迁移）
// → 磁盘 ui-prefs.json 兜底 → 默认苹果灰。旧 t3 组合 key 一律回退苹果灰并清洗回 theme。
const skinUrl = q.get('skin')
const skinLocal = (() => {
  try {
    return localStorage.getItem(THEME_STORAGE_KEY) ?? localStorage.getItem('v11.skin')
  } catch {
    return null
  }
})()
setSkin(skinUrl || skinLocal || store.skin)
if (!skinUrl && !skinLocal) {
  // 磁盘 ui-prefs.json 兜底（重装/清浏览器缓存后仍恢复上次的皮肤）
  void prefsGet().then((p) => {
    if (p.skin) setSkin(String(p.skin))
  })
}

const app = createApp(App)
// 界面运行错误上报到 toast（没有 DevTools 时也能看见哪个面板挂了）
app.config.errorHandler = (err, _inst, info) => {
  showToast(`界面错误：${String((err as Error)?.message ?? err)} @${info}`, 'error')
}
window.addEventListener('error', (e) => showToast(`脚本错误：${e.message}`, 'error'))
app.mount('#app')