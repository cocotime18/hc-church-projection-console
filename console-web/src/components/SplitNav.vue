<script setup lang="ts">
// 切屏左栏（6.3 `#splitNav` / buildSplitNav）：只读投影导航；点节目/页码只切投影（display.show 独立光标），右边编辑不动。
import { computed } from 'vue'
import { displayIsOpen, splitShow, store, toggleSplit } from '../stores/console'
import { resolvePlanTitle } from '../lib/planTitle'

interface SnPage {
  idx: number
  label: string
  lines: string[]
}

/** 任意 item 的页文本（同 lib/pages.ts 规则，但按 splitLive.item 取；页数用 state.items[i].pageCount）。 */
function pagesFor(planItem: unknown, count: number): SnPage[] {
  const it = (planItem ?? {}) as {
    type?: string
    name?: string
    sections?: { label?: string; lines?: string[] }[]
    verses?: { t?: string }[]
    lines?: (string | null)[]
  }
  const kind = String(it.type ?? 'text')
  const out: SnPage[] = []
  for (let i = 0; i < count; i++) {
    let label = ''
    let lines: string[] = []
    if (kind === 'poem') {
      if (i === 0) lines = [String(it.name ?? '')]
      else {
        const sec = it.sections?.[i - 1]
        label = String(sec?.label ?? '')
        lines = (sec?.lines ?? []).map((s) => String(s))
      }
    } else if (kind === 'bible') {
      lines = [String(it.verses?.[i]?.t ?? '')]
    } else if (kind === 'text') {
      const raw = it.lines?.[i]
      lines = raw != null ? String(raw).split('\n') : []
    } else {
      lines = [String(it.name ?? '')]
    }
    out.push({ idx: i, label: label === `第 ${i + 1} 页` ? '' : label, lines: lines.filter(Boolean) })
  }
  return out
}

const liveCount = computed(() => store.ui.items[store.splitLive.item]?.pageCount ?? 0)
const livePages = computed(() => pagesFor(store.plan.items[store.splitLive.item], liveCount.value))
const planName = computed(() => resolvePlanTitle(store.plan?.name))
</script>

<template>
  <div id="splitNav" :aria-hidden="store.splitMode ? 'false' : 'true'">
    <div class="snTop">
      <div class="snTitle"><b>投影控制</b><span id="snPlan">{{ planName }}</span></div>
      <button id="snExit" title="恢复实时投影，并回到完整控制台" @click="toggleSplit">{{ displayIsOpen() ? '切回直播' : '退出切屏' }}</button>
    </div>
    <div class="snHint" id="snHint">{{ displayIsOpen()
      ? '左边只负责投影，不影响右边编辑；右边是完整的编辑界面，改完再切回直播。'
      : '投影未开也能用：左边先选节目/页码，打开投影后会自动同步；右边照常编辑。' }}</div>
    <div class="snBody">
      <div class="snProgs" id="snProgs">
        <template v-if="store.ui.items.length">
          <div v-for="(it, i) in store.ui.items" :key="i" class="snProg" :class="{ on: i === store.splitLive.item }" @click="splitShow(i, 0)">
            <span class="n">{{ i + 1 }}.</span>
            <span class="nm">{{ it.name || '未命名' }}</span>
            <span class="snCnt">{{ it.pageCount }}</span>
          </div>
        </template>
        <div v-else class="snEmpty">节目单还是空的。</div>
      </div>
      <div class="snPages" id="snPages">
        <template v-if="livePages.length">
          <div v-for="pg in livePages" :key="pg.idx" class="snPage" :class="{ on: pg.idx === store.splitLive.page }" @click="splitShow(store.splitLive.item, pg.idx)">
            <span class="snNo">{{ pg.idx + 1 }}</span>
            <div class="snTxt">
              <b v-if="pg.label">{{ pg.label }}</b>
              <div v-if="pg.lines.length"><template v-for="(ln, k) in pg.lines" :key="k">{{ ln }}<br v-if="k < pg.lines.length - 1"></template></div>
              <div v-else><span style="opacity: .55">空白页</span></div>
            </div>
          </div>
        </template>
        <div v-else class="snEmpty">这个节目还没有页。</div>
      </div>
    </div>
  </div>
</template>