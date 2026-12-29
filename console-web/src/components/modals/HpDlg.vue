<script setup lang="ts">
// 手机端入口（W5e / 2026-12-28 重做）：全部功能 / PPT到收件箱 / PPT不到收件箱 / 上传 / 只翻页 / 节目单，
// 每条一张二维码 +「复制链接」。
// 数据：core-svc `lan.info`（读 data/lan.json 的 host/port 拼 http://ip:port/<短链>，服务端 302 自动补令牌）；
// 二维码：6.3 vendor/qrcode.js（window.qrcode，index.html 里 script 引入）。
// 2026-12-29：发消息/聊天入口已搬到「收件箱」右侧聊天框，互联这里不再保留。
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { closePanel, openPanel, showToast, store } from '../../stores/console'
import { cmd } from '../../ipc/core'
import { CMD } from '../../ipc/commands'
import type { HpLink, LanInfo } from '../../ipc/types'

const links = ref<HpLink[]>([])
const hint = ref('正在读取本机局域网地址…')
const err = ref('')
const canvases: Record<string, HTMLCanvasElement | null> = {}

/** 6.3 qrCanvas：qrcode(0,'M') 自动版本 → 每模块 4px 画到 canvas；失败画红字。 */
function drawQr(one: HpLink, cv: HTMLCanvasElement): void {
  cv.title = one.url
  try {
    const qr = (window as unknown as { qrcode: (n: number, lvl: string) => { addData(s: string): void; make(): void; getModuleCount(): number; isDark(r: number, c: number): boolean } }).qrcode
    const eng = qr(0, 'M')
    eng.addData(one.url)
    eng.make()
    const n = eng.getModuleCount()
    const scale = 4
    cv.width = n * scale
    cv.height = n * scale
    const ctx = cv.getContext('2d')
    if (!ctx) return
    ctx.fillStyle = '#fff'
    ctx.fillRect(0, 0, cv.width, cv.height)
    ctx.fillStyle = '#000'
    for (let r = 0; r < n; r++) {
      for (let c = 0; c < n; c++) {
        if (eng.isDark(r, c)) ctx.fillRect(c * scale, r * scale, scale, scale)
      }
    }
  } catch {
    cv.width = 132
    cv.height = 132
    const ctx = cv.getContext('2d')
    if (!ctx) return
    ctx.fillStyle = '#fff'
    ctx.fillRect(0, 0, 132, 132)
    ctx.fillStyle = '#c00'
    ctx.font = '12px sans-serif'
    ctx.fillText('二维码生成失败', 18, 70)
  }
}

async function load(): Promise<void> {
  hint.value = '正在读取本机局域网地址…'
  let info: LanInfo | null = null
  try {
    info = await cmd<LanInfo>(CMD.lanInfo)
  } catch (e) {
    info = { ok: false, error: '读取失败：' + String((e as Error)?.message ?? e) }
  }
  if (!info || !info.ok || !info.links || !info.links.length) {
    err.value = info?.error || '没拿到局域网地址：请确认电脑已连 Wi-Fi 或网线，再点“手机”重试'
    links.value = []
    hint.value = '没能自动拿到局域网地址。'
    return
  }
  err.value = ''
  links.value = info.links
  hint.value = '同一个 Wi-Fi 下，用手机扫任意一个码。手机连的是访客网络时打不开，要连同一个网。'
  await nextTick()
  for (const one of links.value) {
    const cv = canvases[one.key]
    if (cv) drawQr(one, cv)
  }
}

async function copy(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    /* 退到 execCommand */
  }
  try {
    const ta = document.createElement('textarea')
    ta.value = text
    ta.style.position = 'fixed'
    ta.style.opacity = '0'
    document.body.appendChild(ta)
    ta.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(ta)
    return ok
  } catch {
    return false
  }
}

async function copyOne(url: string): Promise<void> {
  showToast((await copy(url)) ? '已复制：' + url : '复制失败，请手动抄链接', 'info')
}

async function copyAll(): Promise<void> {
  const first = links.value[0]
  if (!first) { showToast('没有可用链接', 'info'); return }
  showToast((await copy(first.url)) ? '已复制：' + first.url : '复制失败', 'info')
}

function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape' && store.panel === 'hp') {
    e.stopPropagation()
    closePanel()
  }
}

onMounted(() => {
  document.addEventListener('keydown', onKey, true)
  void load()
})
onBeforeUnmount(() => {
  document.removeEventListener('keydown', onKey, true)
})
</script>

<template>
  <div class="hdialog on" id="hpDlg" @click.self="closePanel">
    <div class="hdbox phonebox">
      <div class="phhead">
        <b>互联 · 手机端入口</b>
        <span class="phhint" id="hpHint">{{ hint }}</span>
      </div>
      <div class="phgrid" id="hpGrid">
        <div v-for="one in links" :key="one.key" class="phcard">
          <canvas :ref="(el) => { canvases[one.key] = el as HTMLCanvasElement | null }" :title="one.url"></canvas>
          <div class="phname">{{ one.label }}</div>
          <div class="phdesc">{{ one.hint }}</div>
          <div class="phurl">{{ one.url }}</div>
          <button type="button" class="phcopy" @click="copyOne(one.url)">复制链接</button>
        </div>
        <div v-if="err" class="phbad">{{ err }}</div>
      </div>
      <div class="hdbtns">
        <button id="hpProgBg" type="button" @click="openPanel('programbg')">节目单背景…</button>
        <button id="hpCopyAll" type="button" @click="copyAll">复制全部功能链接</button>
        <button id="hpClose" type="button" @click="closePanel">关闭</button>
      </div>
    </div>
  </div>
</template>