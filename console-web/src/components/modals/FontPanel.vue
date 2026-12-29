<script setup lang="ts">
// 字体库（6.3 console.css `.fontpanel` 类结构；W5 接 fonts.list 真清单）：
// 「套用」= style.set 把正文字体换到当前节目；「设为默认」= settings.set {font}（以后新加节目用）。
import { computed, onMounted } from 'vue'
import type { UiFont } from '../../ipc/types'
import { applyFontToCurrent, closePanel, exportFontPack, loadFonts, setDefaultFont, store } from '../../stores/console'

const fonts = computed(() => store.fonts)
/** P1-9：系统字体（Windows 自带/常见，file 为空 / system 标记）与内置字体分组展示（6.3 同款两组）。 */
const sysFonts = computed(() => fonts.value.filter((f) => f.system === true || !f.size))
const builtinFonts = computed(() => fonts.value.filter((f) => !(f.system === true || !f.size)))
const defFont = computed(() => (store.settings as { font?: string } | null)?.font ?? '')

onMounted(() => {
  void loadFonts()
})

function meta(f: UiFont): string {
  if (f.system === true || !f.size) return '系统字体 · 直接调用 Windows 已装字族'
  return `内置 · ${f.file || f.family} · ${(f.size / 1048576).toFixed(1)} MB`
}
</script>

<template>
  <div class="fontpanel open" id="fontPanel" style="left: calc(100vw - 470px); top: 56px">
    <div class="tph2"><b>字体库</b><span>系统字体 + 内置字体；「套用」把字体换到当前节目</span></div>
    <div v-if="!fonts.length" class="fonthint">正在读取字体清单…</div>
    <div class="fontlist">
      <template v-if="sysFonts.length">
        <div class="fontgroup-h" data-group="system">系统字体 · {{ sysFonts.length }} 款</div>
        <div v-for="f in sysFonts" :key="'sys-' + f.family" class="fontrow" :data-system="f.family">
          <span class="fsample" :style="{ fontFamily: `'${f.family}','Microsoft YaHei'` }">字体Aa</span>
          <span class="fmeta">
            <b>{{ f.name }}</b>
            <small>{{ meta(f) }}<template v-if="defFont === f.family"> · 默认字体</template></small>
          </span>
          <span class="fontacts">
            <button @click="applyFontToCurrent(f.family, f.name)">套用</button>
            <button class="pri" @click="setDefaultFont(f.family, f.name)">设为默认</button>
          </span>
        </div>
      </template>
      <template v-if="builtinFonts.length">
        <div class="fontgroup-h" data-group="builtin">内置字体 · {{ builtinFonts.length }} 款</div>
        <div v-for="f in builtinFonts" :key="'builtin-' + f.family" class="fontrow" :data-builtin="f.family">
          <span class="fsample" :style="{ fontFamily: `'${f.family}','Microsoft YaHei'` }">字体Aa</span>
          <span class="fmeta">
            <b>{{ f.name }}</b>
            <small>{{ meta(f) }}<template v-if="defFont === f.family"> · 默认字体</template></small>
          </span>
          <span class="fontacts">
            <button @click="applyFontToCurrent(f.family, f.name)">套用</button>
            <button class="pri" @click="setDefaultFont(f.family, f.name)">设为默认</button>
          </span>
        </div>
      </template>
    </div>
    <div class="fontbtns"><button id="fontPack" @click="exportFontPack">下载整套字体包</button><button id="fontClose" @click="closePanel">关闭</button></div>
  </div>
</template>

<style scoped>
.fontgroup-h {
  font-size: 11px;
  font-weight: 600;
  color: var(--muted, #8a8f98);
  padding: 6px 10px 2px;
  letter-spacing: 0.02em;
}
</style>