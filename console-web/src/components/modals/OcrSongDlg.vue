<script setup lang="ts">
// 6.3 同款全屏「歌谱校对」页（照搬 08-library-bible-p4 showSongOcrReview 的页面结构与交互）：
// 顶部「歌谱校对 | 重新识别整页 | 提示 | 计数 | ×」；左栏歌名行 + 15 页一页一行编辑块（歌名/编号/可编辑正文/标记框），
// Enter 换行、连按两下 Enter 拆页、行首退格并到上一页、空行退格删行、Tab 换页、实时分页预览；
// 右栏歌谱原图（Ctrl/Alt+滚轮缩放、中键拖动平移、左键框一段认一段落到左边光标处）；检查错别字只提示不改字。
// 打开即 15 页空白，200ms 后自动识别整页（6.3 boss 口径：打开就自己跑一轮，人工在结果上改）。
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { closePanel, commitOcrSongSections, showToast, store } from '../../stores/console'

const PAGE_SEED = 15
const d = store.ocrSong
interface Row { label: string; text: string }
const rows = ref<Row[]>(Array.from({ length: PAGE_SEED }, () => ({ label: '', text: '' })))
const title = ref(String(d?.title || ''))
const activeKey = ref('')
const autoBusy = ref(false)
const autoBusyRef = ref(false)
const checkBusy = ref(false)
const checkOpen = ref(false)
const checkTitle = ref('')
const checkSub = ref('')
const checkEmpty = ref('')
const checkHits = ref<{ page: number; mine: string; theirs: string; ctx: string }[]>([])
const titleEl = ref<HTMLElement | null>(null)
const pageEls = ref<HTMLElement[]>([])
const pagesBox = ref<HTMLElement | null>(null)

const imagePath = String(d?.imagePath || '')
const imageSrc = imagePath ? convertFileSrc(imagePath.replace(/\\/g, '/')) : ''

const HINT = '打开就已经自动认完一轮，左边就是底稿：直接在左边改字；个别行认错了，在右边框一下补认'
const hintText = ref(HINT)

const shotText = ref('')
const shotOn = ref(false)
let shotTimer: number | undefined
function setShot(text: string, on: boolean, autoHide = 0): void {
  shotText.value = text
  shotOn.value = on
  window.clearTimeout(shotTimer)
  if (on && autoHide) shotTimer = window.setTimeout(() => { shotOn.value = false }, autoHide)
}
function flash(text: string, ms = 2200): void { setShot(text, true, ms) }

function setPageEl(el: unknown, i: number): void {
  if (el) pageEls.value[i] = el as HTMLElement
}
function normText(s: string): string {
  return String(s || '').replace(/\u00a0/g, ' ')
}
function rowLines(text: string): string[] {
  return normText(text).split('\n').map((s) => s.trim()).filter(Boolean)
}
function nonEmptyPages(): { i: number; label: string; lines: string[] }[] {
  const out: { i: number; label: string; lines: string[] }[] = []
  rows.value.forEach((r, i) => {
    const lines = rowLines(r.text)
    if (lines.length) out.push({ i, label: String(r.label || '').trim(), lines })
  })
  return out
}
const countText = computed(() => {
  const secs = nonEmptyPages()
  const n = secs.reduce((a, s) => a + s.lines.length, 0)
  return n ? `${secs.length} 页 · ${n} 行` : '还没有歌词'
})
const previewText = computed(() => {
  const secs = nonEmptyPages()
  if (!secs.length) return '分页预览：还没有歌词'
  const total = secs.reduce((a, s) => a + s.lines.length, 0)
  const pages = Math.max(1, Math.ceil(total / 4))
  return '分页预览：投屏会排成 ' + pages + ' 页 · ' + secs.map((s) => (s.label || '歌词') + s.lines.length + '行').join(' / ')
})

// ---------------- DOM 同步 + 光标 ----------------
async function syncDom(focusIdx?: number): Promise<void> {
  await nextTick()
  if (titleEl.value && titleEl.value.innerText !== title.value) titleEl.value.textContent = title.value
  rows.value.forEach((r, i) => {
    const el = pageEls.value[i]
    if (el && normText(el.innerText) !== normText(r.text)) el.textContent = r.text
  })
  if (focusIdx != null && focusIdx >= 0) focusEnd(pageEls.value[focusIdx])
}
function focusEnd(el?: HTMLElement | null): void {
  if (!el) return
  el.focus()
  try {
    const r = document.createRange()
    r.selectNodeContents(el)
    r.collapse(false)
    const s = window.getSelection()
    s?.removeAllRanges()
    s?.addRange(r)
  } catch { /* ignore */ }
}
function caretAtStart(el: HTMLElement): boolean {
  try {
    const sel = window.getSelection()
    if (!sel || !sel.rangeCount || !sel.isCollapsed || !el.contains(sel.anchorNode)) return false
    const r = document.createRange()
    r.selectNodeContents(el)
    r.setEnd(sel.anchorNode!, sel.anchorOffset)
    return r.toString().length === 0
  } catch { return false }
}
function wholeSelected(el: HTMLElement): boolean {
  const strip = (s: string): string => String(s || '').replace(/[\u200b\u00a0\s]/g, '')
  const all = strip(el.innerText)
  const sel = window.getSelection()
  const picked = sel && sel.rangeCount && !sel.isCollapsed ? strip(String(sel)) : ''
  return !!all && picked === all
}
function selectedAllOrEmpty(el: HTMLElement): boolean {
  const strip = (s: string): string => String(s || '').replace(/[\u200b\u00a0\s]/g, '')
  if (!strip(el.innerText)) return true
  return wholeSelected(el)
}

// ---------------- 左栏：一页一行编辑块 ----------------
function onTitleFocus(): void { activeKey.value = 'title'; lastFocusKind = 'title' }
function onTitleInput(): void { title.value = normText(titleEl.value?.innerText || '') }
function onTitleKey(e: KeyboardEvent): void {
  if (e.key === 'Enter') {
    e.preventDefault()
    focusEnd(pageEls.value[0])
  }
}
function onPageFocus(i: number): void {
  activeKey.value = 'page:' + i
  lastFocusKind = 'page'
  lastFocusPage = i
}
function captureRowText(i: number, el: HTMLElement): void {
  rows.value[i].text = normText(el.innerText || '')
}
function addPage(text = '', label = '', atIndex?: number): number {
  const row: Row = { label, text }
  const at = atIndex == null || atIndex >= rows.value.length ? rows.value.length : Math.max(0, atIndex)
  rows.value.splice(at, 0, row)
  return at
}
function removePage(i: number): void {
  if (i < 0 || i >= rows.value.length) return
  rows.value.splice(i, 1)
  if (!rows.value.length) rows.value.push({ label: '', text: '' })
  const next = Math.min(i, rows.value.length - 1)
  activeKey.value = 'page:' + next
  void syncDom(next)
}
function splitPage(i: number, el: HTMLElement): void {
  let before = ''
  let after = ''
  try {
    const sel = window.getSelection()
    if (sel && sel.rangeCount && el.contains(sel.anchorNode)) {
      const r = document.createRange()
      r.selectNodeContents(el); r.setEnd(sel.anchorNode!, sel.anchorOffset)
      before = r.toString()
      const r2 = document.createRange()
      r2.selectNodeContents(el); r2.setStart(sel.anchorNode!, sel.anchorOffset)
      after = r2.toString()
    } else before = normText(el.innerText || '')
  } catch { before = normText(el.innerText || '') }
  rows.value[i].text = before
  const at = addPage(after, String(rows.value[i].label || ''), i + 1)
  void syncDom(at)
}
function mergeIntoPrev(i: number): boolean {
  if (i <= 0) return false
  const prevTex = rows.value[i - 1].text
  const curTex = rows.value[i].text
  rows.value[i - 1].text = prevTex ? prevTex.replace(/\s+$/, '') + (curTex ? '\n' + curTex : '') : curTex
  rows.value.splice(i, 1)
  activeKey.value = 'page:' + (i - 1)
  void syncDom(i - 1)
  return true
}
function onPageInput(i: number, e: Event): void {
  const el = e.target as HTMLElement
  captureRowText(i, el)
  if (!String(el.innerText || '').replace(/[\u200b\u00a0\s]/g, '')) {
    removePage(i)
  }
}
function onPageKey(e: KeyboardEvent, i: number): void {
  const el = e.target as HTMLElement
  if (e.isComposing) return
  if (e.key === 'Tab') {
    e.preventDefault()
    const to = i + (e.shiftKey ? -1 : 1)
    if (to >= 0 && to < rows.value.length) focusEnd(pageEls.value[to])
    else if (!e.shiftKey) {
      addPage('', '')
      void syncDom(rows.value.length - 1)
    }
    return
  }
  if (e.key === 'Enter' && !e.shiftKey) {
    e.preventDefault(); e.stopPropagation()
    const now = Date.now()
    if (now - lastEnterAt < 500 && lastEnterPage === i) {
      lastEnterAt = 0; lastEnterPage = -1
      splitPage(i, el)
      return
    }
    lastEnterAt = now; lastEnterPage = i
    try { document.execCommand('insertLineBreak') } catch { /* ignore */ }
    captureRowText(i, el)
    return
  }
  if (e.key === 'Backspace' && caretAtStart(el)) {
    if (selectedAllOrEmpty(el)) {
      e.preventDefault(); e.stopPropagation()
      removePage(i)
      return
    }
    if (mergeIntoPrev(i)) { e.preventDefault(); e.stopPropagation() }
    return
  }
  if (e.key === 'Backspace' || e.key === 'Delete') {
    if (selectedAllOrEmpty(el)) {
      e.preventDefault(); e.stopPropagation()
      removePage(i)
    }
  }
}
function addPageBtn(): void {
  addPage('', '')
  void syncDom(rows.value.length - 1)
}
function clearAll(): void {
  rows.value = Array.from({ length: PAGE_SEED }, () => ({ label: '', text: '' }))
  checkOpen.value = false
  void syncDom(0)
}
async function copyAll(): Promise<void> {
  const t = nonEmptyPages().map((p) => p.lines.join('\n')).join('\n').trim()
  if (!t) { flash('左边还没有歌词'); return }
  try {
    await invoke('clipboard_write_text', { text: t })
    flash('已复制 ' + t.split('\n').filter((s) => s.trim()).length + ' 行到剪贴板')
  } catch {
    flash('写剪贴板失败')
  }
}

// ---------------- 整页自动识别（打开 200ms 后自动跑一轮） ----------------
function resultLines(res: { lines?: string[]; pages?: string[][] }): string[] {
  if (Array.isArray(res?.lines) && res.lines.length) return res.lines.map((s) => String(s || '').trim()).filter(Boolean)
  if (Array.isArray(res?.pages)) return res.pages.flatMap((p) => (p || []).map((s) => String(s || '').trim())).filter(Boolean)
  return []
}
async function autoRecognize(): Promise<void> {
  if (!imagePath) { flash('这次没有带图，认不了'); return }
  if (autoBusy.value) return
  autoBusy.value = true
  autoBusyRef.value = true
  setShot('正在识别整页歌谱…', true)
  try {
    const res = await invoke<{ title?: string; lines?: string[]; pages?: string[][] }>('ocr_song_image', { path: imagePath })
    const lines = resultLines(res)
    if (!lines.length) throw new Error('整页没认出歌词')
    if (!title.value.trim() && res?.title) title.value = String(res.title).trim()
    rows.value = lines.map((l) => ({ label: '', text: l }))
    const need = Math.max(3, PAGE_SEED - lines.length)
    for (let i = 0; i < need; i++) rows.value.push({ label: '', text: '' })
    await syncDom(lines.length)
    flash('逐行认完：' + lines.length + ' 行（一行一页）；没认出的行在右边框一下补认')
  } catch (e) {
    flash('识别失败：' + String((e as Error)?.message ?? e).slice(0, 60), 3200)
  } finally {
    autoBusy.value = false
    autoBusyRef.value = false
  }
}

// ---------------- 右栏：缩放 / 平移 / 框选补认 ----------------
const imgBox = ref<HTMLElement | null>(null)
const imgWrap = ref<HTMLElement | null>(null)
const imgEl = ref<HTMLImageElement | null>(null)
const zoom = ref(100)
const imgStyle = computed(() => ({ width: zoom.value + '%', maxWidth: 'none' }))
const marqStyle = ref<Record<string, string>>({ display: 'none' })
let drag: { x: number; y: number; R: { w: number; h: number; ox: number; oy: number } } | null = null
let pan: { x: number; y: number; l: number; t: number } | null = null

function clampZoom(z: number): number { return Math.max(30, Math.min(400, Math.round(z))) }
function onWheel(e: WheelEvent): void {
  if (!e.ctrlKey && !e.altKey) return
  e.preventDefault()
  zoom.value = clampZoom(zoom.value + (e.deltaY < 0 ? 12 : -12))
}
const geo = (): { w: number; h: number; ox: number; oy: number } => {
  const ir = imgEl.value?.getBoundingClientRect()
  const wr = imgWrap.value?.getBoundingClientRect()
  if (!ir || !wr) return { w: 0, h: 0, ox: 0, oy: 0 }
  return { w: ir.width, h: ir.height, ox: ir.left - wr.left, oy: ir.top - wr.top }
}
function point(e: MouseEvent): { x: number; y: number; R: ReturnType<typeof geo> } {
  const R = geo()
  const ir = imgEl.value!.getBoundingClientRect()
  return { x: Math.max(0, Math.min(R.w, e.clientX - ir.left)), y: Math.max(0, Math.min(R.h, e.clientY - ir.top)), R }
}
function drawMarquee(a: { x: number; y: number; R: ReturnType<typeof geo> }, b: { x: number; y: number }): { x: number; y: number; w: number; h: number; R: ReturnType<typeof geo> } {
  const R = a.R
  const x = Math.min(a.x, b.x), y = Math.min(a.y, b.y)
  const w = Math.abs(a.x - b.x), h = Math.abs(a.y - b.y)
  marqStyle.value = w > 2 && h > 2
    ? { display: 'block', left: (x + R.ox) + 'px', top: (y + R.oy) + 'px', width: w + 'px', height: h + 'px' }
    : { display: 'none' }
  return { x, y, w, h, R }
}
function hideMarquee(): void { marqStyle.value = { display: 'none' } }
const onMove = (e: MouseEvent): void => { if (drag) drawMarquee(drag, point(e)) }
const onUp = (e: MouseEvent): void => {
  if (!drag) return
  const s = drag
  drag = null
  const box = drawMarquee(s, point(e))
  hideMarquee()
  if (box.w < 8 || box.h < 8) return
  void runSegment(box)
}
function onBoxDown(e: MouseEvent): void {
  if (e.button === 1) {
    e.preventDefault()
    pan = { x: e.clientX, y: e.clientY, l: imgBox.value?.scrollLeft ?? 0, t: imgBox.value?.scrollTop ?? 0 }
    return
  }
  if (e.button !== 0 || !imgWrap.value || !imgEl.value || autoBusy.value) return
  if (!(e.target as HTMLElement).closest('#ocrvImgWrap')) return
  e.preventDefault()
  const p = point(e)
  drag = { x: p.x, y: p.y, R: p.R }
  drawMarquee(drag, drag)
}
function onWinMove(e: MouseEvent): void {
  if (pan && imgBox.value) {
    imgBox.value.scrollLeft = pan.l - (e.clientX - pan.x)
    imgBox.value.scrollTop = pan.t - (e.clientY - pan.y)
    return
  }
  onMove(e)
}
function onWinUp(e: MouseEvent): void {
  if (pan) { pan = null; return }
  onUp(e)
}
function cleanSegment(raw: string): string {
  return String(raw || '')
    .replace(/\r/g, '')
    .split('\n')
    .map((s) => s.replace(/[，,。.、；;：:！!？?]/g, ' ').replace(/([\u4e00-\u9fff])\s+(?=[\u4e00-\u9fff])/g, '$1').replace(/\s+/g, ' ').trim())
    .filter(Boolean)
    .join('\n')
}
let lastFocusKind: 'title' | 'page' = 'page'
let lastFocusPage = 0
let lastEnterAt = 0
let lastEnterPage = -1
function insertAt(el: HTMLElement, text: string): void {
  el.focus()
  let r: Range | null = null
  try {
    const sel = window.getSelection()
    if (sel && sel.rangeCount && el.contains(sel.anchorNode)) r = sel.getRangeAt(0)
  } catch { /* ignore */ }
  if (!r) {
    r = document.createRange()
    r.selectNodeContents(el)
    r.collapse(false)
  }
  if (!r.collapsed) r.deleteContents()
  const parts = text.split('\n')
  parts.forEach((p, i) => {
    if (i) {
      const br = document.createElement('br')
      r!.insertNode(br)
      r!.setStartAfter(br); r!.collapse(true)
    }
    if (p) {
      const tn = document.createTextNode(p)
      r!.insertNode(tn)
      r!.setStartAfter(tn); r!.collapse(true)
    }
  })
  try {
    const sel = window.getSelection()
    sel?.removeAllRanges()
    sel?.addRange(r)
  } catch { /* ignore */ }
}
function dropText(clean: string): string {
  if (lastFocusKind === 'title' && titleEl.value) {
    const one = clean.replace(/\s*\n\s*/g, ' ').trim()
    const cur = String(titleEl.value.innerText || '').trim()
    titleEl.value.textContent = cur ? cur + ' ' + one : one
    title.value = normText(titleEl.value.textContent || '')
    return '歌名'
  }
  let pi = lastFocusPage
  if (pi < 0 || pi >= rows.value.length) pi = 0
  if (pi < 0) return ''
  let el = pageEls.value[pi]
  if (!el) return ''
  // 没点过任何页时落到第一个空页（6.3 口径）
  if (activeKey.value !== 'page:' + pi) {
    const empty = rows.value.findIndex((r) => !rowLines(r.text).length)
    if (empty >= 0) { pi = empty; el = pageEls.value[pi]; activeKey.value = 'page:' + pi }
  }
  if (!el) return ''
  insertAt(el, clean)
  captureRowText(pi, el)
  activeKey.value = 'page:' + pi
  return '第 ' + (pi + 1) + ' 页'
}
async function runSegment(box: { x: number; y: number; w: number; h: number; R: ReturnType<typeof geo> }): Promise<void> {
  const im = imgEl.value
  if (!im || !imagePath) return
  const natW = im.naturalWidth, natH = im.naturalHeight
  const R = box.R || geo()
  if (!natW || !natH || !R.w) return
  const k = natW / R.w
  const padX = Math.max(3, Math.round(natW * 0.008))
  const padY = Math.max(3, Math.round(natH * 0.008))
  const sx = Math.max(0, Math.floor(box.x * k) - padX)
  const sy = Math.max(0, Math.floor(box.y * k) - padY)
  const sw = Math.min(natW - sx, Math.ceil(box.w * k) + padX * 2)
  const sh = Math.min(natH - sy, Math.ceil(box.h * k) + padY * 2)
  if (sw < 8 || sh < 8) return
  setShot('识别中…', true)
  try {
    const res = await invoke<{ lines?: string[]; pages?: string[][] }>('ocr_song_crop', {
      imagePath,
      x: sx, y: sy, w: sw, h: sh,
    })
    const flat = cleanSegment(resultLines(res).join('\n'))
    if (!flat) { flash('这一段没认到字，框松一点再试', 2600); return }
    const where = dropText(flat)
    flash(where ? '已认到左边' + where : '已认到左边', 1800)
  } catch (e) {
    flash('识别失败：' + String((e as Error)?.message ?? e).slice(0, 40), 2600)
  }
}

// ---------------- 检查错别字（只提示不改字） ----------------
function normCmp(s: string): string {
  return String(s || '').replace(/[\s，。；：！？、,.;:!?"'“”‘’()（）]/g, '').toLowerCase()
}
async function checkTypos(): Promise<void> {
  if (!imagePath) { flash('这次没有带图，没法跟歌谱对'); return }
  if (checkBusy.value || autoBusy.value) return
  checkBusy.value = true
  checkOpen.value = true
  checkHits.value = []
  checkEmpty.value = ''
  setShot('正在跟歌谱逐字核对（重新认一遍原图）…', true)
  try {
    const draft: { page: number; line: string }[] = []
    rows.value.forEach((r, pi) => {
      rowLines(r.text).forEach((ln) => { if (ln.length >= 4) draft.push({ page: pi, line: ln }) })
    })
    if (!draft.length) {
      checkTitle.value = '左边还没有歌词'
      checkEmpty.value = '先在左边认一遍或打上歌词，再来核对。'
      setShot('左边还没有歌词，先认一遍再来核对', true)
      return
    }
    const res = await invoke<{ lines?: string[]; pages?: string[][] }>('ocr_song_image', { path: imagePath })
    const fresh = new Set(resultLines(res).map(normCmp).filter(Boolean))
    const hits: { page: number; mine: string; theirs: string; ctx: string }[] = []
    for (const dl of draft) {
      const k = normCmp(dl.line)
      if (!k || fresh.has(k)) continue
      hits.push({ page: dl.page, mine: dl.line, theirs: '', ctx: '原图重新识别没有找到完全一致的这一行' })
    }
    checkHits.value = hits
    if (!hits.length) {
      checkTitle.value = '核对完了'
      checkSub.value = '以你为准 · 只提示不改字'
      checkEmpty.value = `左边跟歌谱对得上，没发现可疑的字。（比对了 ${draft.length} 行）`
      flash('核对完：没发现对不上的字（比对 ' + draft.length + ' 行）', 2600)
    } else {
      checkTitle.value = `发现 ${hits.length} 处对不上`
      checkSub.value = '以你为准 · 只提示不改字'
      flash('核对完：' + hits.length + ' 处对不上，点清单里那条会跳到那一页', 2600)
    }
  } catch (e) {
    checkTitle.value = '核对没跑成'
    checkSub.value = ''
    checkEmpty.value = '核对没跑成：' + String((e as Error)?.message ?? e).slice(0, 60)
    flash('核对失败：' + String((e as Error)?.message ?? e).slice(0, 46), 2600)
  } finally {
    checkBusy.value = false
  }
}
function focusHit(h: { page: number }): void {
  activeKey.value = 'page:' + h.page
  focusEnd(pageEls.value[h.page])
}

// ---------------- 关闭 / 提交 ----------------
function close(): void { closePanel() }
async function applySong(): Promise<void> {
  const secs = nonEmptyPages().map((p) => ({ label: p.label, lines: p.lines }))
  if (!secs.length) { flash('左边还没有歌词：点「重新识别整页」，或在右边框一段', 2600); return }
  const name = String(titleEl.value?.innerText || title.value || '').trim() || String(d?.title || '').trim() || '歌谱歌曲'
  closePanel()
  await commitOcrSongSections(name, secs)
}
function onKey(e: KeyboardEvent): void {
  if (e.key === 'Escape') { e.preventDefault(); close() }
}
onMounted(() => {
  window.addEventListener('keydown', onKey)
  window.addEventListener('mousemove', onWinMove)
  window.addEventListener('mouseup', onWinUp)
  void syncDom(0)
  // 6.3：打开 60ms 后先聚焦第一页行尾，200ms 后自动逐行识别整页
  window.setTimeout(() => { focusEnd(pageEls.value[0]) }, 60)
  window.setTimeout(() => { if (!autoBusyRef.value) void autoRecognize() }, 200)
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKey)
  window.removeEventListener('mousemove', onWinMove)
  window.removeEventListener('mouseup', onWinUp)
  window.clearTimeout(shotTimer)
})
</script>

<template>
  <div class="ocrv" id="songOcrReviewDlg">
    <div class="ocrv-top">
      <b class="ocrv-title">歌谱校对</b>
      <button id="ocrvAuto" class="ocrv-big" :class="{ on: autoBusy }" type="button" :disabled="autoBusy" title="整页再认一遍（会覆盖左栏）" @click="autoRecognize">重新识别整页</button>
      <span id="ocrvHint" class="ocrv-hint">{{ hintText }}</span>
      <span style="flex:1"></span>
      <span id="ocrvCount" class="ocrv-cnt">{{ countText }}</span>
      <button id="ocrvClose" class="ocrv-x" type="button" title="关闭（Esc）" @click="close">×</button>
    </div>
    <div class="ocrv-body">
      <div class="ocrv-left">
        <div class="ocrv-lbar">
          <b>歌词</b>
          <span class="ocrv-ltip">一页一行，跟节目单的歌曲页一样：Enter 换行 · 连按两下 Enter 拆页 · 行首退格并到上一页</span>
          <span style="flex:1"></span>
          <button id="ocrvAddPage" type="button" title="在末尾再加一页空白" @click="addPageBtn">加一页</button>
          <button id="ocrvCopyAll" type="button" title="把左边全部歌词复制到系统剪贴板" @click="copyAll">复制全部</button>
          <button id="ocrvClear" type="button" title="清空所有页，重新框选" @click="clearAll">清空</button>
        </div>
        <div ref="pagesBox" class="ocrv-pages" id="ocrvPages">
          <div class="sec" :class="{ on: activeKey === 'title' }">
            <span class="idx"></span>
            <span class="lb">歌名</span>
            <div ref="titleEl" class="tx title-tx" contenteditable="true" spellcheck="false" @focus="onTitleFocus" @input="onTitleInput" @keydown="onTitleKey"></div>
          </div>
          <div v-for="(r, i) in rows" :key="i" class="sec" :class="{ on: activeKey === 'page:' + i }" :data-page="i">
            <span class="idx">{{ i + 1 }}</span>
            <div
              :ref="(el) => setPageEl(el, i)"
              class="tx"
              contenteditable="true"
              spellcheck="false"
              @focus="onPageFocus(i)"
              @input="onPageInput(i, $event)"
              @keydown="onPageKey($event, i)"
            ></div>
            <input
              v-model="r.label"
              class="no-in songno"
              :class="{ has: !!r.label }"
              type="text"
              maxlength="20"
              title="标记（可留空）：填 副歌 / 主歌2 之类，加歌时按这个分段"
            >
          </div>
        </div>
        <div id="ocrvCheck" class="ocrv-chk" :class="{ on: checkOpen }">
          <div class="ocrv-chk-h">
            <b>{{ checkTitle }}</b>
            <span class="sub">{{ checkSub }}</span>
            <span class="sp"></span>
            <button type="button" @click="checkOpen = false">收起</button>
          </div>
          <div v-if="checkEmpty" class="ocrv-chk-empty"><span class="ok">{{ checkEmpty }}</span></div>
          <button v-for="(h, k) in checkHits" :key="k" class="ocrv-hit" type="button" @click="focusHit(h)">
            <span style="width:26px"></span>
            <span class="pg">第{{ h.page + 1 }}页</span>
            <span class="cmp">你「<span class="mine">{{ h.mine }}</span>」 · 谱「<span class="theirs">{{ h.theirs || '未匹配' }}</span>」</span>
            <span class="ctx">{{ h.ctx }}</span>
          </button>
        </div>
        <div id="songOcrPreview" class="ocrv-prev">{{ previewText }}</div>
        <div class="ocrv-lfoot">
          <span style="font-size:11.5px;color:var(--muted)">逗号句号顿号分号自动换成空格，汉字中间的空格自动去掉</span>
          <span style="flex:1"></span>
          <button id="ocrvCheckBtn" type="button" :disabled="checkBusy || autoBusy" title="拿左边的歌词当底稿，把歌谱再认一遍，只告诉你「哪几个字对不上」，不会自动改" @click="checkTypos">检查错别字</button>
          <button id="songOcrCancel" type="button" @click="close">取消</button>
          <button id="songOcrApply" class="primary" type="button" @click="applySong">按这些歌词加歌</button>
        </div>
      </div>
      <div class="ocrv-right">
        <div class="ocrv-rbar">
          <b>歌谱</b>
          <span style="color:var(--muted);font-size:11.5px">按住左键框一小段 · 中键拖动平移 · Ctrl+滚轮缩放</span>
          <span style="flex:1"></span>
          <button id="ocrvZoomOut" type="button" style="width:26px;height:26px;padding:0;border:1px solid var(--line);border-radius:6px;background:var(--card);color:var(--ink2);cursor:pointer;font-family:inherit" @click="zoom = clampZoom(zoom - 20)">－</button>
          <span id="ocrvZoomVal" style="font-size:11.5px;color:var(--muted);width:42px;text-align:center">{{ zoom }}%</span>
          <button id="ocrvZoomIn" type="button" style="width:26px;height:26px;padding:0;border:1px solid var(--line);border-radius:6px;background:var(--card);color:var(--ink2);cursor:pointer;font-family:inherit" @click="zoom = clampZoom(zoom + 20)">＋</button>
        </div>
        <div ref="imgBox" class="ocrv-img" id="ocrvImgBox" @wheel="onWheel" @mousedown="onBoxDown">
          <div v-if="imageSrc" ref="imgWrap" class="ocrv-imgwrap pick" id="ocrvImgWrap">
            <img ref="imgEl" id="ocrvImg" :src="imageSrc" :style="imgStyle" alt="歌谱" draggable="false">
            <div class="ocrv-marquee" :style="marqStyle"></div>
            <div class="ocrv-shot" :class="{ on: shotOn }">{{ shotText }}</div>
          </div>
          <span v-else style="color:var(--muted);font-size:12.5px">这次没有带图，只能手打或整页识别</span>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ocrv{position:fixed;inset:0;z-index:120;display:flex;flex-direction:column;background:#eef1f6}
.ocrv-top{flex:0 0 auto;display:flex;align-items:center;gap:10px;padding:9px 16px;
  background:var(--card);border-bottom:1px solid var(--line)}
.ocrv-top .ocrv-title{font-size:15px;color:var(--ink);flex:0 0 auto}
.ocrv-top button.ocrv-big{flex:0 0 auto;height:38px;padding:0 16px;border-radius:9px;font-size:14px;
  font-weight:600;border:1px solid #2f6fed;background:#2f6fed;color:#fff;cursor:pointer;font-family:inherit;
  box-shadow:0 2px 8px rgba(47,111,237,.26)}
.ocrv-top button.ocrv-big:hover{background:#2560d8;border-color:#2560d8}
.ocrv-top button.ocrv-big.on{background:#0f9d58;border-color:#0f9d58;box-shadow:0 2px 8px rgba(15,157,88,.26)}
.ocrv-hint{font-size:12px;color:var(--muted);min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ocrv-cnt{font-size:12px;color:var(--muted);flex:0 0 auto}
.ocrv-top button.ocrv-x{flex:0 0 auto;width:28px;height:28px;padding:0;border-radius:7px;font-size:15px;line-height:1}
.ocrv-body{flex:1;min-height:0;display:flex}
.ocrv-left{flex:1 1 50%;min-width:0;display:flex;flex-direction:column;background:var(--card);
  border-right:1px solid var(--line)}
.ocrv-lbar{flex:0 0 auto;display:flex;align-items:center;gap:8px;padding:9px 14px 8px}
.ocrv-lbar .lb{font-size:12px;color:var(--ink2);flex:0 0 auto}
.ocrv-lbar button{flex:0 0 auto;height:30px;padding:0 11px;border:1px solid var(--line);border-radius:7px;
  background:var(--card);color:var(--ink2);cursor:pointer;font-size:12.5px;font-family:inherit}
.ocrv-lbar button:hover{border-color:var(--acc);color:var(--acc)}
.ocrv-top button{flex:0 0 auto;border:1px solid var(--line);background:var(--card2);color:var(--ink2);
  border-radius:6px;padding:6px 13px;font-size:12.5px;cursor:pointer;font-family:inherit}
.ocrv-top button:hover{background:var(--hover);color:var(--ink)}
.ocrv-top button:disabled{opacity:.6;cursor:default}
.ocrv-lbar b{font-size:13px;color:var(--ink);flex:0 0 auto}
.ocrv-ltip{font-size:11.5px;color:var(--muted);min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ocrv-pages{flex:1;min-height:0;overflow:auto;background:var(--card);border-top:1px solid var(--line-soft);
  border-bottom:1px solid var(--line-soft);contain:paint}
.ocrv-pages .sec[data-page] .tx{min-height:26px}
.ocrv-pages .sec.on{background:var(--acc-bg);border-left-color:var(--acc)}
.ocrv-pages .sec.on .tx{color:var(--ink)}
.ocrv-lfoot{flex:0 0 auto;display:flex;align-items:center;gap:10px;padding:9px 14px;
  background:var(--card);border-top:1px solid var(--line)}
.ocrv-lfoot button{border:1px solid var(--line);background:var(--card2);color:var(--ink2);
  border-radius:6px;padding:7px 16px;font-size:12.5px;cursor:pointer;font-family:inherit}
.ocrv-lfoot button:hover{background:var(--hover);color:var(--ink)}
.ocrv-lfoot button.primary{background:var(--acc);border-color:var(--acc);color:#fff;font-weight:600}
.ocrv-prev{flex:0 0 auto;padding:6px 14px 9px;font-size:11.5px;line-height:1.55;color:var(--ink2);
  border-top:1px solid var(--line-soft)}
.ocrv-chk{display:none;flex:0 0 auto;max-height:38%;overflow:auto;padding:0 0 4px;
  border-top:1px solid var(--line);background:var(--card)}
.ocrv-chk.on{display:block}
.ocrv-chk-h{position:sticky;top:0;z-index:1;display:flex;align-items:center;gap:8px;
  padding:7px 14px 6px;background:var(--card);font-size:12px;color:var(--ink);
  border-bottom:1px solid var(--line-soft)}
.ocrv-chk-h b{font-size:12.5px}
.ocrv-chk-h .sub{color:var(--muted);font-size:11.5px}
.ocrv-chk-h .sp{flex:1}
.ocrv-chk-h button{border:1px solid var(--line);background:var(--card2);color:var(--ink2);
  border-radius:5px;padding:3px 9px;font-size:11.5px;cursor:pointer;font-family:inherit}
.ocrv-chk-h button:hover{background:var(--hover);color:var(--ink)}
.ocrv-hit{display:flex;align-items:center;gap:9px;width:100%;text-align:left;
  padding:6px 14px;border:0;border-bottom:1px solid var(--line-soft);background:transparent;
  color:var(--ink2);font-size:12px;cursor:pointer;font-family:inherit}
.ocrv-hit:hover{background:var(--hover)}
.ocrv-hit .pg{flex:0 0 auto;color:var(--muted);font-size:11.5px;min-width:44px}
.ocrv-hit .cmp{flex:0 0 auto;white-space:nowrap}
.ocrv-hit .cmp .mine{color:#c0392b;font-weight:700}
.ocrv-hit .cmp .theirs{color:#1e7a3c;font-weight:700}
.ocrv-hit .ctx{flex:1 1 auto;min-width:0;color:var(--muted);font-size:11.5px;
  overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ocrv-chk-empty{padding:9px 14px;font-size:12px;color:var(--ink2)}
.ocrv-chk-empty .ok{color:#1e7a3c;font-weight:600}
.ocrv-right{flex:1 1 50%;min-width:0;display:flex;flex-direction:column;background:var(--card2)}
.ocrv-rbar{flex:0 0 auto;display:flex;align-items:center;gap:8px;padding:8px 14px;font-size:12px;
  color:var(--ink2);border-bottom:1px solid var(--line-soft)}
.ocrv-rbar b{font-size:12.5px;flex:0 0 auto;margin-right:2px}
.ocrv-img{flex:1;min-height:0;overflow:auto;padding:14px;text-align:center}
.ocrv-imgwrap{position:relative;display:inline-block;max-width:100%;line-height:0;text-align:left}
.ocrv-imgwrap img{border-radius:8px;box-shadow:0 4px 18px rgba(12,20,36,.13);display:block}
.ocrv-imgwrap.pick{cursor:crosshair}
.ocrv-imgwrap.pick img{user-select:none;-webkit-user-drag:none}
.ocrv-marquee{position:absolute;display:none;z-index:3;pointer-events:none;border:1.5px solid #2f6fed;
  background:rgba(47,111,237,.15);border-radius:2px}
.ocrv-shot{position:absolute;left:50%;top:12px;transform:translateX(-50%);z-index:4;display:none;
  padding:5px 12px;border-radius:20px;background:rgba(17,24,39,.86);color:#fff;font-size:12px;white-space:nowrap}
.ocrv-shot.on{display:block}
</style>