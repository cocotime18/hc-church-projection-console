<script setup lang="ts">
// 歌词列表底部、搜索栏上方的固定栏（仅歌曲节目显示）：
// 没有编排时只留「编排」按钮，上一页/下一页不显示；有编排时显示区间标签，上一页/下一页固定在栏尾。
// 连续顺序页码合并成「1-5页」区间；非连续或重复页码按原顺序独立显示。
// 点区间文字 / 编排按钮打开编排弹窗；点 × 移除该区间覆盖的全部位置，保存时提交完整 playSeq 数组。
import { computed } from 'vue'
import { navPageNext, navPagePrev, openPanel, seqPagesOf, setPlaySeq, showToast, store, validSeq } from '../stores/console'
import { groupSeq, removeSeqGroup, seqRangeLabel, type SeqGroup } from '../lib/seq'
import { tplKindOf } from '../lib/tplKind'

const itemIdx = computed(() => store.ui.itemIndex)
const item = computed(() => store.plan.items[itemIdx.value])

/** 仅歌曲显示（对齐 6.3 isSeqSongItem 口径）：poem、识别成歌曲的 text（含歌名改长如「一同齐声宣扬」）、
 *  带 poemSections / songLike、拼接来源 pageFroms 或标过段号 lineLabels 的文本歌曲项都显示底部「编排」。 */
const isSong = computed(() => {
  const it = item.value as Record<string, unknown> | undefined
  if (!it) return false
  if (tplKindOf(item.value) === 'song') return true
  if (String(it.type ?? '') !== 'text') return false
  const ps = it.poemSections
  if (Array.isArray(ps) && ps.length > 0) return true
  if (Array.isArray(it.pageFroms) && it.pageFroms.some((x) => String(x ?? '').trim())) return true
  if (Array.isArray(it.lineLabels) && it.lineLabels.some((x) => String(x ?? '').trim())) return true
  return false
})

const seq = computed(() => validSeq(item.value, store.ui.pageCount || 0))
// 只列真正参与编排的正文页（与 SeqDlg 上方段号 / 区间文字口径一致）
const pages = computed(() => seqPagesOf(item.value, store.ui.pageCount || 0).filter((p) => !p.title))
const groups = computed(() => groupSeq(seq.value))
const hasSeq = computed(() => seq.value.length > 0)

/** 页下标 → 段号（1 起，与编排弹窗上方段号按钮一致）。 */
function ordOf(idx: number): number {
  return pages.value.findIndex((p) => p.idx === idx) + 1 || idx + 1
}
function labelOf(g: SeqGroup): string {
  return seqRangeLabel(g, ordOf) + '页'
}

/** 打开编排弹窗：当前节目没有可编排的正文页时提示，不弹窗（与 6.3 openSeqDialog 口径一致）。 */
function openSeq(): void {
  if (!item.value) { showToast('先选中一个节目'); return }
  if (!pages.value.length) { showToast('这个节目没有可编排的页'); return }
  openPanel('seq')
}

async function removeGroup(g: SeqGroup): Promise<void> {
  const label = labelOf(g)
  const next = removeSeqGroup(seq.value, g)
  if (!(await setPlaySeq(itemIdx.value, next))) return
  showToast(next.length ? `已移出 ${label}` : '已清除编排，恢复普通顺序翻页', 'info')
}
</script>

<template>
  <div class="seq-bar" id="seqBar" :hidden="!isSong">
    <button
      type="button"
      id="playSeq"
      class="seq-edit"
      :class="{ has: hasSeq }"
      :title="hasSeq ? `当前节目已编排 ${seq.length} 页，点此修改；播放会按编排一次走到底` : '手动编排当前节目的播放顺序，点播放后按编排一次走到底'"
      @click="openSeq"
    >{{ hasSeq ? `编排 ${seq.length}` : '编排' }}</button>
    <span id="seqBarLab" class="seq-bar-lab" :hidden="!hasSeq">播放顺序</span>
    <template v-if="hasSeq">
      <span
        v-for="(g, gi) in groups"
        :key="gi + ':' + g.start + ':' + g.end"
        class="seq-range"
        :title="g.start === g.end ? `第 ${ordOf(g.start)} 页` : `第 ${ordOf(g.start)} 到 ${ordOf(g.end)} 页`"
      >
        <button type="button" class="seq-range-main" title="点击修改播放顺序" @click="openSeq">{{ labelOf(g) }}</button>
        <button type="button" class="rm" title="移出这一段" @click="removeGroup(g)">×</button>
      </span>
    </template>
    <span id="seqNav" class="navpair seq-nav" :hidden="!hasSeq">
      <button id="pagePrev" title="上一页" aria-label="上一页" @click="navPagePrev">上一页</button>
      <button id="pageNext" title="下一页" aria-label="下一页" @click="navPageNext">下一页</button>
    </span>
  </div>
</template>