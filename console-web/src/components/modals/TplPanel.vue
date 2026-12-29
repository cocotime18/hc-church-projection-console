<script setup lang="ts">
// 模板库（6.3 `#tplPanel`：tph + tpdefline + tpbody(tplist.tprow* / tpdetail) + tpfoot）
// W5 接真模板：store.templates（tpl.list 推送）+ tpl.save/copy/rename/delete/default/applyAll + item.setTpl。
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { convertFileSrc } from '@tauri-apps/api/core'
import { cmd } from '../../ipc/core'
import { CMD } from '../../ipc/commands'
import type { PlanItem, TplStyle, UiTemplate } from '../../ipc/types'
import { askConfirm, askText, closePanel, loadFonts, refreshTemplates, showToast, store } from '../../stores/console'
import { commitNow, enterEditDesk } from '../../stores/editDesk'
import { tplCanSample, tplSampleFromItem } from '../../lib/tplSample'
import { tplKindOf } from '../../lib/tplKind'

type ItemEx = PlanItem & { style?: TplStyle; titleStyle?: TplStyle }

const tplKind = ref<'song' | 'bible'>('song')
const pickId = ref<number | null>(null)
const nameInput = ref('')
const tplFont = ref('')

const KIND_NAME: Record<string, string> = { song: '歌曲模板', bible: '经文模板' }
const defaults = computed(() => (store.settings as { defaultTpl?: Record<string, string> } | null)?.defaultTpl ?? {})
const list = computed(() =>
  store.templates
    .filter(t => t.kind === tplKind.value)
    .slice()
    .sort((a, b) => Number(!!b.fixed) - Number(!!a.fixed) || (b.at ?? 0) - (a.at ?? 0)),
)
const cur = computed<UiTemplate | null>(() => {
  const base = list.value.find(t => t.id === pickId.value) ?? list.value[0] ?? null
  // 模板保存后 store.templates 会推送新对象；预览必须跟随最新对象，不能只靠 id 缓存旧样式。
  return base ? (store.templates.find(t => t.id === base.id) ?? base) : null
})
const curItem = computed<ItemEx | null>(() => (store.plan.items[store.ui.itemIndex] as ItemEx | undefined) ?? null)
/** 当前项的模板类别：只有经文 / 歌曲（含歌曲文本）有；普通文本、通知、倒计时、媒体为 null（不套模板）。 */
const curKind = computed<'song' | 'bible' | null>(() => tplKindOf(curItem.value as PlanItem | undefined))
/** 第 1 项是海报：6.3 口径——任何模板都不往海报上套 */
const isPoster = computed(() => store.ui.itemIndex === 0 && store.ui.itemType === 'text')

function isUsing(t: UiTemplate): boolean {
  const p = curItem.value
  const k = curKind.value
  if (!p || !k || k !== t.kind) return false
  // tplId 精确匹配；无 tplId 时按「名字 + 同类」匹配（歌曲/经文同名 999 不得互串）
  if (p.tplId) return p.tplId === t.id
  return p.tpl === t.name
}

/** 两套样式是否逐键相等（6.3 sameStyleObj 口径）。 */
function stylesEqual(a: TplStyle | undefined, b: TplStyle | undefined): boolean {
  const keys = new Set([...Object.keys(a ?? {}), ...Object.keys(b ?? {})])
  for (const k of keys) {
    if (JSON.stringify(a?.[k as keyof TplStyle]) !== JSON.stringify(b?.[k as keyof TplStyle])) return false
  }
  return true
}

/** 6.3 tplSameNow：已链接 且 标题/主体样式 + 背景与模板一致（逐页字块比对前端无法复刻，按样式+背景近似）。 */
function sameAs(t: UiTemplate): boolean {
  const p = curItem.value
  if (!p || !isUsing(t)) return false
  const s = stylesOf(t)
  if (!stylesEqual(p.style, s.body)) return false
  if (!stylesEqual(p.titleStyle, s.title)) return false
  return (p.bg || '') === (t.bg || '')
}
const curSame = computed(() => !!cur.value && sameAs(cur.value))

function stylesOf(t: UiTemplate | null): { title: TplStyle; body: TplStyle } {
  const l = t?.langs?.zh ?? (t?.langs ? Object.values(t.langs)[0] : undefined) ?? {}
  return { title: l.title ?? {}, body: l.body ?? {} }
}
const st = computed(() => stylesOf(cur.value))

/** 同场同类节目数：只数真正属于这一类模板的项（经文=经文项；歌曲=诗歌 + 歌曲文本），
 *  普通文本/通知/倒计时/媒体不归任何模板类别，第 1 项海报也不算；新增歌曲实时计入。 */
const sameKindCount = computed(() => {
  const k = curKind.value
  if (!k) return 0
  return store.plan.items.filter((it) => tplKindOf(it) === k).length
})

function hasEn(t: UiTemplate): boolean {
  const zh = t.langs?.zh
  const en = t.langs?.en
  return !!en?.body && !!zh?.body && JSON.stringify(en.body) !== JSON.stringify(zh.body)
}

function baseName(p: string): string {
  return p.replace(/\\/g, '/').split('/').pop() ?? p
}

const bgCss = computed(() => {
  const b = st.value.body
  const a = Number(b.bgAlpha ?? 0)
  return `background:${a > 0 ? rgba(b.bgColor ?? '#000000', a / 100) : '#1a2130'}`
})

/** 模板背景地址：绝对路径走 asset 协议（图片/视频都能显示）；相对名（如 bible-bg.jpg）试内嵌 assets。 */
const bgErr = ref(false)
watch(
  () => cur.value?.id,
  () => {
    bgErr.value = false
  },
)
const bgSrc = computed(() => {
  const raw = String(cur.value?.bg ?? '').trim()
  if (!raw) return ''
  if (/^https?:\/\//i.test(raw)) return raw
  try {
    if (/^[A-Za-z]:[\\/]/.test(raw) || raw.startsWith('\\\\')) return convertFileSrc(raw.replace(/\\/g, '/'))
  } catch {
    /* 非 Tauri 环境（mock/浏览器）直接忽略 */
  }
  if (raw.startsWith('/')) return raw
  return `./assets/${encodeURIComponent(raw)}`
})
const bgIsVideo = computed(() => /\.(mp4|webm|mov|m4v|mkv)(\?|$)/i.test(String(cur.value?.bg ?? '')))
const bgVideo = computed(() => (bgIsVideo.value ? bgSrc.value : ''))
const bgImg = computed(() => (!bgIsVideo.value && !bgErr.value ? bgSrc.value : ''))

/** 预览字号：模板写了绝对字号（fs，单位 cqw＝舞台宽 1%）就按 cqw 出，跟真舞台同比例；否则按 scale 兜底。 */
function fontCss(sty: TplStyle, fallbackPx: number): string {
  const fs = Number(sty.fs)
  if (fs > 0) return `${fs}cqw`
  return `${(fallbackPx * Number(sty.scale ?? 1)).toFixed(1)}px`
}

function rgba(hex: string, alpha: number): string {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex.trim())
  if (!m) return hex
  const n = parseInt(m[1], 16)
  return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${alpha.toFixed(2)})`
}

const titleSample = computed(() => (cur.value?.kind === 'bible' ? '第 1 节' : '歌名 · 第一行'))
const bodySample = computed(() => '主体第一行\n主体第二行')

const livePreview = computed(() => !!cur.value && isUsing(cur.value) && !isPoster.value && !store.mock && store.planSeq > 0)
const liveUrl = computed(
  () => `http://hcimg.localhost/preview/${store.ui.itemIndex}/${store.ui.pageIndex}?v=${store.ui.revision}&s=${store.planSeq}&c=${store.currentSession}`,
)

const metaLine = computed(() => {
  const c = cur.value
  if (!c) return ''
  const t = st.value.title
  const b = st.value.body
  const bg = c.bg ? baseName(c.bg) : '不设'
  return (
    `标题 ${Math.round(Number(t.scale ?? 1) * 100)}% · ${t.font ?? '—'} · ${t.color ?? '—'}` +
    `　主体 ${Math.round(Number(b.scale ?? 1) * 100)}% · ${b.font ?? '—'} · ${b.color ?? '—'}` +
    `　行距 ${Number(b.lineHeight ?? 1.2).toFixed(2)}　字号 ${t.fs ?? '—'}/${b.fs ?? '—'}　位置 ${Number(t.posY ?? 0)}%　背景 ${bg}`
  )
})

const fontOpts = computed(() => {
  const list = store.fonts.map(f => ({ v: f.family, t: f.name }))
  if (!list.length) return [{ v: 'Microsoft YaHei', t: '微软雅黑' }, { v: 'syhtnormal', t: '思源黑体（内置）' }]
  return list
})

/** 字号显示：写了绝对字号（cqw）就显示 cqw，否则显示缩放百分比。 */
function fsLabel(s: TplStyle | undefined): string {
  const fs = Number(s?.fs)
  if (fs > 0) return `${fs} cqw`
  return `${Math.round(Number(s?.scale ?? 1) * 100)}%`
}

/** 模板列表行第二行摘要：字体/字号/背景，填满左边列表栏。 */
function rowSub(t: UiTemplate): string {
  const l = t.langs?.zh ?? Object.values(t.langs ?? {})[0] ?? {}
  const ty = l.title ?? {}
  const bd = l.body ?? {}
  const bg = t.bg ? baseName(t.bg) : '不设背景'
  return `标题 ${fontLabel(String(ty.font ?? 'Microsoft YaHei'))} ${fsLabel(ty)} · 主体 ${fontLabel(String(bd.font ?? 'Microsoft YaHei'))} ${fsLabel(bd)} · ${bg}`
}

const ctxMenu = ref<{ x: number; y: number; t: UiTemplate } | null>(null)
function openCtx(e: MouseEvent, t: UiTemplate): void {
  pickId.value = t.id ?? null
  ctxMenu.value = { x: Math.min(e.clientX, window.innerWidth - 190), y: Math.min(e.clientY, window.innerHeight - 230), t }
}
function closeCtx(): void {
  ctxMenu.value = null
}
function onDocDown(e: MouseEvent): void {
  const el = e.target as HTMLElement | null
  if (ctxMenu.value && !(el && el.closest('.tplctx'))) closeCtx()
}
onUnmounted(() => document.removeEventListener('mousedown', onDocDown, true))

/** 右键「编辑」：把该模板套到当前歌曲/经文（未套时），关掉模板面板直接进编辑台。 */
async function ctxEdit(): Promise<void> {
  const t = ctxMenu.value?.t
  closeCtx()
  if (!t) return
  pickId.value = t.id ?? null
  const k = curKind.value
  if (!k) {
    showToast('先在左边节目单选中一首歌/经文，再右键模板「编辑」', 'error')
    return
  }
  if (k !== t.kind) {
    showToast(`「${t.name}」是${KIND_NAME[t.kind] ?? t.kind}，当前项不匹配；先在左边选同类节目再编辑`, 'error')
    return
  }
  if (!store.mock && !sameAs(t)) {
    try {
      await cmd(CMD.itemSetTpl, { index: store.ui.itemIndex, tpl: t.name })
    } catch (e) {
      showToast(String((e as Error)?.message ?? e), 'error')
      return
    }
  }
  closePanel()
  enterEditDesk()
}

/** 右键「保存模板」：用当前页的样式/字块覆盖右键选中的这套模板。 */
async function ctxSaveTpl(): Promise<void> {
  const t = ctxMenu.value?.t
  closeCtx()
  if (!t) return
  pickId.value = t.id ?? null
  await saveCurTpl('update')
}
function ctxPickAnd(fn: () => void | Promise<void>): void {
  const t = ctxMenu.value?.t
  closeCtx()
  if (!t) return
  pickId.value = t.id ?? null
  void fn()
}

const hint = computed(() => {
  const p = curItem.value
  if (isPoster.value) return '当前页是海报，不套模板 —— 先在左边选一首歌/经文'
  if (!p) return '点左边看模板，右边按钮管套用与默认'
  const k = curKind.value
  if (!k) return `当前：${p.name ?? ''}（普通文本 / 媒体：不继承也不套用歌曲或经文模板）`
  return `当前：${p.name ?? ''}（${KIND_NAME[k]?.replace('模板', '') ?? ''}${p.tpl ? ' · 已套「' + p.tpl + '」' : ' · 未套模板'}）　· 改模板：先「套用当前」→ 编辑台调好 →「用当前页更新此模板」→「套全部」`
})

/** 切节目/切模板列表：pickId 失效时按当前项实际用的模板重选高亮（6.3 同口径）。 */
watch(
  [list, () => store.ui.itemIndex, () => store.ui.revision],
  () => {
    if (!list.value.some(t => t.id === pickId.value)) {
      const hit = list.value.find(t => isUsing(t))
      pickId.value = (hit ?? list.value[0])?.id ?? null
    }
    if (cur.value) {
      nameInput.value = cur.value.name
      tplFont.value = st.value.body.font ?? 'Microsoft YaHei'
    }
  },
  { immediate: true },
)

onMounted(() => {
  document.addEventListener('mousedown', onDocDown, true)
  void loadFonts()
  void refreshTemplates()
  // 当前项若是经文，默认先看经文模板那一页（否则歌曲页里找不到它用的模板）
  if (store.ui.itemType === 'bible') tplKind.value = 'bible'
  const hit = list.value.find(t => isUsing(t))
  if (hit) pickId.value = hit.id ?? null
})

watch(tplKind, () => {
  const hit = list.value.find(t => isUsing(t))
  pickId.value = (hit ?? list.value[0])?.id ?? null
})

/** 点一行：选中预览；当前项同类（经文↔经文；歌曲↔歌曲）就顺手套上（6.3 同款）。
 *  普通文本/通知/计时/媒体没有模板类别：只预览，不套用。 */
async function pickRow(t: UiTemplate): Promise<void> {
  pickId.value = t.id ?? null
  const p = curItem.value
  const k = curKind.value
  if (!p) return
  if (!k) {
    showToast(`当前节目「${p.name ?? ''}」是普通文本/媒体，不套用歌曲或经文模板`, 'info')
    return
  }
  if (k === t.kind) {
    await applyToCurrent()
  } else {
    showToast(`这是「${KIND_NAME[t.kind] ?? t.kind}」模板；当前这一项是「${KIND_NAME[k] ?? k}」——先在左边选一${t.kind === 'song' ? '首歌' : '段经文'}再点，或直接点「套全部」`, 'info')
  }
}

async function call(name: string, args: Record<string, unknown>, okText: string): Promise<boolean> {
  if (store.mock) return false
  try {
    await cmd(name, args)
    showToast(okText, 'info')
    return true
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
    return false
  }
}

async function applyToCurrent(): Promise<void> {
  const c = cur.value
  if (!c || curSame.value) return
  const k = curKind.value
  if (!k) {
    showToast(`当前节目「${curItem.value?.name ?? ''}」是普通文本/媒体，不套用歌曲或经文模板`, 'error')
    return
  }
  if (k !== c.kind) {
    showToast(`「${c.name}」是${KIND_NAME[c.kind] ?? c.kind}，不能套到当前节目（${KIND_NAME[k] ?? k}）`, 'error')
    return
  }
  await commitNow()
  await call(CMD.itemSetTpl, { index: store.ui.itemIndex, tpl: c.name }, `已套用模板「${c.name}」`)
}

async function applyAll(): Promise<void> {
  const c = cur.value
  if (!c) return
  if (store.mock) return
  try {
    await cmd(CMD.tplDefault, { kind: c.kind, name: c.name })
    await cmd(CMD.tplApplyAll, { kind: c.kind })
    showToast(`已把模板「${c.name}」套到本场 ${sameKindCount.value} ${c.kind === 'song' ? '首' : '个'}同类节目`, 'info')
  } catch (e) {
    showToast(String((e as Error)?.message ?? e), 'error')
  }
}

async function setDefault(): Promise<void> {
  const c = cur.value
  if (!c) return
  await call(CMD.tplDefault, { kind: c.kind, name: c.name }, `已设为${c.kind === 'song' ? '歌曲' : '经文'}默认模板：${c.name}`)
}

async function renameTpl(): Promise<void> {
  const c = cur.value
  if (!c) return
  const to = await askText('模板改名', c.name)
  if (!to || !to.trim() || to.trim() === c.name) return
  if (await call(CMD.tplRename, { from: c.name, to: to.trim() }, `已改名：${c.name} → ${to.trim()}`)) pickId.value = c.id ?? null
}

async function copyTpl(): Promise<void> {
  const c = cur.value
  if (!c) return
  const to = await askText('复制模板', `${c.name} 副本`)
  if (!to || !to.trim()) return
  await call(CMD.tplCopy, { from: c.name, to: to.trim() }, `已复制为「${to.trim()}」`)
}

async function delTpl(): Promise<void> {
  const c = cur.value
  if (!c) return
  if (!(await askConfirm(`删除模板「${c.name}」？`, '删除后本场已用它的节目不受影响（样式已写进节目）；可撤销。'))) return
  await call(CMD.tplDelete, { name: c.name }, `已删除模板「${c.name}」`)
}

/** 把模板 langs 里标题/主体的 font 全部替换成 fam，返回新模板对象。 */
function withFont(t: UiTemplate, fam: string): UiTemplate {
  const langs: Record<string, { title?: TplStyle; body?: TplStyle }> = {}
  for (const [k, v] of Object.entries(t.langs ?? {})) {
    langs[k] = { title: { ...(v.title ?? {}), font: fam }, body: { ...(v.body ?? {}), font: fam } }
  }
  if (!Object.keys(langs).length) langs.zh = { title: { font: fam }, body: { font: fam } }
  return { ...t, langs, at: Date.now() }
}

function fontLabel(fam: string): string {
  return fontOpts.value.find(o => o.v === fam)?.t ?? fam
}

async function saveTplFont(applyAllAfter: boolean): Promise<void> {
  const c = cur.value
  if (!c) return
  const fam = tplFont.value
  if (applyAllAfter) {
    if (store.mock) return
    try {
      await cmd(CMD.tplSave, { template: withFont(c, fam) })
      await cmd(CMD.tplDefault, { kind: c.kind, name: c.name })
      await cmd(CMD.tplApplyAll, { kind: c.kind })
      showToast(`模板「${c.name}」字体 = ${fontLabel(fam)}，并套到本场同类节目`, 'info')
    } catch (e) {
      showToast(String((e as Error)?.message ?? e), 'error')
    }
    return
  }
  await call(CMD.tplSave, { template: withFont(c, fam) }, `模板「${c.name}」字体 = ${fontLabel(fam)}`)
}

/** 以当前页的标题/主体样式+背景拼一份模板对象（tpl.save 的 template 形状）。
 *  旧版逐页导入 / 编辑过的节目屏幕上看的是字块（pageTextBlocks / blocks），取样必须以字块为准。 */
function tplFromItem(base: UiTemplate): UiTemplate {
  return tplSampleFromItem(base, curItem.value ?? undefined, store.ui.pageIndex)
}

async function saveCurTpl(mode: 'new' | 'update'): Promise<void> {
  // 大编辑台里刚改的字块是防抖提交：先落盘再取样，否则保存/更新到的可能还是上一版
  await commitNow()
  if (!curItem.value) {
    showToast('先在左边选一个节目', 'info')
    return
  }
  // 模板只有歌曲/经文两类：普通文本、通知、倒计时、媒体不能拿来取样当模板，也不能被更新
  const k = curKind.value
  if (!k) {
    showToast('当前节目是普通文本/媒体，不是歌曲/经文，不能用来新建或更新模板', 'error')
    return
  }
  // 当前页没有字块就拒绝保存：否则会拿默认空壳覆盖模板（fs/bold/位置全丢）
  if (!tplCanSample(curItem.value ?? undefined, store.ui.pageIndex)) {
    showToast('当前页没有文字块，无法取样模板；请在有文字的页面再操作', 'error')
    return
  }
  if (mode === 'new') {
    const raw = nameInput.value.trim()
    if (!raw) {
      showToast('先在下面填新模板名字', 'info')
      return
    }
    // 新建不覆盖同名模板：自动加后缀（6.3 同口径）
    let nm = raw
    let n = 2
    while ((store.templates ?? []).some((t) => t.kind === k && t.name === nm)) nm = `${raw} ${n++}`
    const tpl: UiTemplate = tplFromItem({ id: 0, name: nm, kind: k, custom: true, at: Date.now() })
    await call(CMD.tplSave, { template: tpl }, `已存为新模板「${nm}」`)
    return
  }
  const c = cur.value
  if (!c) return
  // 只能更新同类模板；同名不同类（歌曲 999 / 经文 999）不得互写
  if (c.kind !== k) {
    showToast(`当前节目是${KIND_NAME[k] ?? k}，不能更新「${KIND_NAME[c.kind] ?? c.kind}」${c.name}`, 'error')
    return
  }
  await call(CMD.tplSave, { template: tplFromItem(c) }, `已用当前页更新模板「${c.name}」`)
}
</script>

<template>
  <div class="tplpanel open" id="tplPanel" style="left: calc(50vw - 588px); top: 64px">
    <div class="tph">
      <span class="tplDrag" title="按住这里拖动模板面板">⠿</span>
      <b>模板</b>
      <div class="tptabs" id="tplTabs">
        <button data-k="song" :class="{ on: tplKind === 'song' }" @click="tplKind = 'song'">歌曲模板</button>
        <button data-k="bible" :class="{ on: tplKind === 'bible' }" @click="tplKind = 'bible'">经文模板</button>
      </div>
      <span class="sp"></span>
      <span id="tplPanelClose" @click="closePanel">×</span>
    </div>
    <div class="tpdefline" id="tplDefLine">固定模板：歌曲 {{ defaults.song || '未设' }} · 经文 {{ defaults.bible || '未设' }}　— 歌曲、经文各一套，打开场次自动套；选中文字可逐字改字号</div>
    <div class="tpbody">
      <div class="tplist" id="tplList">
        <div v-if="!list.length" class="tpe show">这一类还没有模板。把节目调好，点下面「用当前页更新此模板 / 以当前页新建模板」。</div>
        <div
          v-for="t in list"
          :key="t.id ?? t.name"
          class="tprow"
          :class="{ on: cur?.id === t.id || cur?.name === t.name }"
          :title="`${t.name}${t.bg ? '　背景：' + baseName(t.bg) : ''}　（左键＝直接套到当前节目；右键＝编辑 / 保存模板）`"
          @click="pickRow(t)"
          @contextmenu.prevent.stop="openCtx($event, t)"
        >
          <div class="tprow-top">
            <span class="nm">{{ t.name }}</span>
            <span v-if="isUsing(t)" class="curtag">当前</span>
            <span v-if="t.custom" class="custom">自定义</span>
            <span class="lg">{{ hasEn(t) ? '中英' : '中文' }}</span>
            <span v-if="t.bg" class="bgm">◨</span>
            <span v-if="defaults[t.kind] === t.name" class="st">★</span>
          </div>
          <div class="tprow-sub">{{ rowSub(t) }}</div>
        </div>
        <div v-if="list.length" class="tplist-foot">
          <span>本类共 {{ list.length }} 套模板</span>
          <span>默认：{{ defaults[tplKind] || '未设' }}</span>
          <span>右键模板可编辑 / 保存</span>
        </div>
      </div>
      <div class="tpdetail" id="tplDetail">
        <template v-if="cur">
          <div v-if="isPoster" class="tpdposter">当前页是第 1 项「{{ curItem?.name }}」（海报），不套模板 —— 在左边节目单点一首歌/经文，再点「套用当前」</div>
          <div v-if="livePreview" class="tpdprev tpl-live">
            <div class="tplshot"><img :src="liveUrl" alt="" style="width:100%;height:100%;object-fit:cover;display:block" draggable="false"></div>
          </div>
          <div v-else class="tpdprev tpl-top" :style="bgCss">
            <video v-if="bgVideo" class="tplbg" :src="bgVideo" muted loop autoplay playsinline></video>
            <img v-else-if="bgImg" class="tplbg" :src="bgImg" alt="" draggable="false" @error="bgErr = true">
            <div
              class="tptext"
              :style="{
                '--ptop': `${Math.max(0, Math.min(80, Number(st.body.posY ?? st.title.posY) || 0))}%`,
                left: `${Math.max(0, Math.min(30, Number(st.body.posX) || 0))}%`,
                right: `${Math.max(0, Math.min(30, Number(st.body.posX) || 0))}%`,
                alignItems: st.body.align === 'left' ? 'flex-start' : st.body.align === 'right' ? 'flex-end' : 'center',
                textAlign: st.body.align === 'left' ? 'left' : st.body.align === 'right' ? 'right' : 'center',
              }"
            >
              <div
                class="pt"
                :style="{
                  fontFamily: `'${st.title.font ?? 'Microsoft YaHei'}','Microsoft YaHei'`,
                  color: st.title.color ?? '#ffffff',
                  fontSize: fontCss(st.title, 20),
                  fontWeight: st.title.bold === false ? 400 : 600,
                  lineHeight: st.title.lineHeight ?? 1.2,
                  textShadow: `0 2px 6px rgba(0,0,0,${Number(st.title.shadow ?? 0) / 100})`,
                }"
              >{{ titleSample }}</div>
              <div
                class="pb"
                :style="{
                  fontFamily: `'${st.body.font ?? 'Microsoft YaHei'}','Microsoft YaHei'`,
                  color: st.body.color ?? '#ffffff',
                  fontSize: fontCss(st.body, 18),
                  fontWeight: st.body.bold === true ? 600 : 400,
                  lineHeight: st.body.lineHeight ?? 1.2,
                  background: Number(st.body.bgAlpha ?? 0) > 0 ? rgba(st.body.bgColor ?? '#000000', Number(st.body.bgAlpha ?? 0) / 100) : 'transparent',
                  textShadow: `0 2px 6px rgba(0,0,0,${Number(st.body.shadow ?? 0) / 100})`,
                }"
              >{{ bodySample }}</div>
            </div>
          </div>
          <div class="tpdname">
            <span class="nm" :title="cur.name">{{ cur.name }}</span>
            <span v-if="curSame" class="curtag" title="当前节目已经是这套模板，样式、背景、逐页字块都一致">当前已使用</span>
            <span v-if="defaults[cur.kind] === cur.name" class="tag" style="color: #f5c542; border-color: #6b5a22">默认</span>
            <span class="tag">{{ KIND_NAME[cur.kind] ?? cur.kind }}</span>
          </div>
          <div class="tpdmeta" :title="metaLine">{{ metaLine }}</div>
                    <div class="tpdfoot">
            <span>背景：{{ cur.bg ? baseName(cur.bg) + (bgIsVideo ? '（视频）' : '（图片）') : '不设背景' }}</span>
            <span>类型：{{ KIND_NAME[cur.kind] ?? cur.kind }}</span>
            <span>语言：{{ hasEn(cur) ? '中文 + 英文' : '中文' }}</span>
            <span>来源：{{ cur.fixed ? '固定模板' : cur.custom ? '自定义模板' : '内置模板' }}</span>
          </div>
          <div class="tpfont" style="display: flex; gap: 6px; align-items: center; padding: 6px 10px; border-top: 1px solid #262f3f">
            <span style="opacity: 0.75">模板字体</span>
            <select id="tplFont" v-model="tplFont" style="flex: 1; min-width: 0" @change="saveTplFont(false)">
              <option v-for="o in fontOpts" :key="o.v" :value="o.v">{{ o.t }}</option>
            </select>
            <button data-act="fontall" title="把这个字体套到本场所有同类节目（歌/经文）" @click="saveTplFont(true)">改字体并套全部</button>
          </div>
          <div class="tpacts">
            <button
              class="pri"
              data-act="apply"
              :disabled="isPoster || curSame || !curKind"
              :title="isPoster ? '第 1 项是海报，海报不套模板' : !curKind ? '普通文本 / 通知 / 计时 / 媒体没有模板类别，不套用歌曲或经文模板' : curSame ? '当前节目已经是这套模板：样式、背景、逐页字块都一致，再套画面也不会变' : '把标题+主体+背景套到当前节目'"
              @click="applyToCurrent"
            >{{ isPoster ? '套用当前（海报不套）' : !curKind ? '当前节目不套模板' : curSame ? '已是当前模板' : '套用当前' }}</button>
            <button data-act="all" :title="`只把这一套套到本场 ${sameKindCount} ${cur.kind === 'song' ? '首' : '个'}同类节目（第 1 项海报不套）；不改歌库`" @click="applyAll">
              套全部（本场 {{ sameKindCount }} {{ cur.kind === 'song' ? '首' : '个' }}）
            </button>
            <button data-act="def" title="设为这一类默认模板" @click="setDefault">设默认</button>
            <template v-if="!cur.fixed">
              <button data-act="rename" @click="renameTpl">改名</button>
              <button data-act="copy" @click="copyTpl">复制</button>
            </template>
            <button data-act="del" class="warn" @click="delTpl">删除</button>
          </div>
        </template>
        <div v-else class="tpdmeta" style="padding: 12px; line-height: 1.8">左边还没有模板。<br>调好当前节目后点「用当前页更新此模板」。</div>
      </div>
    </div>
    <div class="tpfoot">
      <input id="tplName" v-model="nameInput" type="text" placeholder="新模板名字；更新时用左侧选中的模板">
      <button id="tplNew" title="把当前页的排版、字号、背景另存成一套新模板，不改动现有模板" @click="saveCurTpl('new')">以当前页新建模板</button>
      <button id="tplSave" class="pri" title="用当前页覆盖左侧选中的模板" @click="saveCurTpl('update')">用当前页更新此模板</button>
      <span class="hint" id="tplHint" :title="hint">{{ hint }}</span>
    </div>

    <!-- 模板右键菜单（Arke 风格：中性灰底圆角菜单，无「用途」） -->
    <div
      v-if="ctxMenu"
      class="tplctx open"
      :style="{ left: ctxMenu.x + 'px', top: ctxMenu.y + 'px' }"
      @contextmenu.prevent
    >
      <div class="tplctx-h">{{ ctxMenu.t.name }} · {{ KIND_NAME[ctxMenu.t.kind] ?? ctxMenu.t.kind }}</div>
      <button data-ctx="edit" @click="ctxEdit">编辑<span>进入编辑台</span></button>
      <button data-ctx="save" @click="ctxSaveTpl">保存模板<span>用当前页保存</span></button>
      <div class="tplctx-sep"></div>
      <button data-ctx="apply" :disabled="!curKind || curKind !== ctxMenu.t.kind" @click="ctxPickAnd(applyToCurrent)">套用当前</button>
      <button data-ctx="default" @click="ctxPickAnd(setDefault)">设为默认</button>
      <button data-ctx="copy" @click="ctxPickAnd(copyTpl)">复制模板</button>
      <button v-if="!ctxMenu.t.fixed" data-ctx="rename" @click="ctxPickAnd(renameTpl)">改名</button>
      <button v-if="!ctxMenu.t.fixed" data-ctx="del" class="warn" @click="ctxPickAnd(delTpl)">删除模板</button>
    </div>
  </div>
</template>