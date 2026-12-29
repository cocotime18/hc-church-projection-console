<script setup lang="ts">
// 主题面板（2026-12-28 对齐 6.3 原版）：皮肤 17 种网格（.themecard > .sw 三色块 + .tn 名称），
// 点一下即时切换并收起；下方保留 P2-1 界面字体/字重/字号（#t3FontSel/#t3WeightSel/#t3SizeSel）。
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { SKINS, type Skin } from '../../styles/skins'
import { closePanel, setSkin, setUiFontPrefs, showToast, store } from '../../stores/console'
import { UI_FONTS, UI_FONT_SIZES, UI_FONT_WEIGHTS, resolveUiFontPrefs } from '../../lib/uiFontPrefs'
import { shouldCloseThemePanelOnMousedown } from '../../lib/themePanel'

const panelStyle = ref<Record<string, string>>({})

/** 6.3 position()：面板右缘贴齐主题入口右缘，夹在窗口左右 8px 内。 */
function positionPanel(): void {
  const trigger = document.getElementById(store.screen === 'home' ? 'hTheme' : 'themeBtn')
  if (!trigger) return
  const r = trigger.getBoundingClientRect()
  const panelW = 420
  const margin = 8
  const left = Math.max(margin, Math.min(r.right - panelW, window.innerWidth - panelW - margin))
  const top = Math.max(margin, r.bottom + 6)
  panelStyle.value = { left: `${Math.round(left)}px`, top: `${Math.round(top)}px` }
}

/** 点面板/入口按钮以外的地方就收起（6.3 同口径）；入口按钮的点击由它自己切换开/关。 */
function onDocDown(e: MouseEvent): void {
  if (shouldCloseThemePanelOnMousedown(e.target as HTMLElement | null)) closePanel()
}

onMounted(() => {
  positionPanel()
  window.addEventListener('resize', positionPanel)
  document.addEventListener('mousedown', onDocDown, true)
})
onBeforeUnmount(() => {
  window.removeEventListener('resize', positionPanel)
  document.removeEventListener('mousedown', onDocDown, true)
})

function chooseSkin(s: Skin): void {
  setSkin(s.key)
  closePanel()
  showToast(`皮肤：${s.name}`)
}

// P2-1：界面字体/字重/字号（6.3 ThemePanel 同款控件与选项值，只影响 UI，不动节目/投影字体）
const fontResolved = computed(() => resolveUiFontPrefs({
  font: store.uiFont,
  weight: store.uiFontWeight,
  size: store.uiFontSize,
}))
const fontGroups = computed(() => {
  const out: { name: string; items: typeof UI_FONTS }[] = []
  for (const f of UI_FONTS) {
    let g = out.find((x) => x.name === f.group)
    if (!g) { g = { name: f.group, items: [] }; out.push(g) }
    g.items.push(f)
  }
  return out
})
function onFontChange(e: Event): void {
  setUiFontPrefs({ font: (e.target as HTMLSelectElement).value })
}
function onWeightChange(e: Event): void {
  setUiFontPrefs({ weight: (e.target as HTMLSelectElement).value })
}
function onSizeChange(e: Event): void {
  setUiFontPrefs({ size: (e.target as HTMLSelectElement).value })
}
</script>

<template>
  <div class="themepanel open" id="themePanel" :style="panelStyle">
    <div class="themes" id="themes">
      <div
        v-for="s in SKINS"
        :key="s.key"
        class="themecard"
        :class="{ on: store.skin === s.key }"
        :data-t="s.key"
        role="button"
        tabindex="0"
        :aria-label="s.name"
        :title="s.name"
        @click="chooseSkin(s)"
        @keydown.enter.prevent="chooseSkin(s)"
      >
        <div class="sw"><i :style="{ background: s.bg }"></i><i :style="{ background: s.card }"></i><i :style="{ background: s.acc }"></i></div>
        <div class="tn">{{ s.name }}</div>
      </div>
    </div>

    <div class="t3sec t3sec-sep"><span>字体与大小</span></div>
    <div class="t3fontbox" id="t3FontBox">
      <div class="t3frow">
        <span class="t3fic">Aa</span>
        <div class="t3flab">
          <b>字体</b>
          <span id="t3FontPreview" :style="{ fontFamily: fontResolved.family, fontWeight: store.uiFontWeight }">{{ fontResolved.preview }}</span>
        </div>
        <select id="t3FontSel" class="t3fsel" aria-label="界面字体" :value="store.uiFont" @change="onFontChange">
          <optgroup v-for="g in fontGroups" :key="g.name" :label="g.name">
            <option v-for="f in g.items" :key="f.key" :value="f.key">{{ f.name }}</option>
          </optgroup>
        </select>
      </div>
      <div class="t3frow">
        <span class="t3fic t3fic-blank"></span>
        <div class="t3flab"><b>字体粗细</b></div>
        <select id="t3WeightSel" class="t3fsel" aria-label="字体粗细" :value="store.uiFontWeight" @change="onWeightChange">
          <option v-for="w in UI_FONT_WEIGHTS" :key="w.key" :value="w.key">{{ w.name }}</option>
        </select>
      </div>
      <div class="t3frow">
        <span class="t3fic t3fic-blank"></span>
        <div class="t3flab"><b>文字大小</b></div>
        <select id="t3SizeSel" class="t3fsel" aria-label="文字大小" :value="store.uiFontSize" @change="onSizeChange">
          <option v-for="s in UI_FONT_SIZES" :key="s.key" :value="s.key">{{ s.name }}</option>
        </select>
      </div>
    </div>
  </div>
</template>