<script setup lang="ts">
// 顶栏主题入口：6.3 老胶囊 .thpill（图标 + 圆点 + 「外观」 + 箭头；打开皮肤网格面板）
import { computed } from 'vue'
import { store } from '../stores/console'
import { themeTriggerInfo } from '../lib/themeTrigger'

const info = computed(() => themeTriggerInfo(store.skin))
</script>

<template>
  <button
    type="button"
    class="thpill"
    :class="{ open: store.panel === 'theme' }"
    title="外观"
    aria-label="外观"
    aria-haspopup="dialog"
    :aria-expanded="store.panel === 'theme'"
  >
    <span class="thp-ic" :data-icon="info.icon" aria-hidden="true">
      <svg v-if="info.icon === 'sun'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
        <circle cx="12" cy="12" r="3.9" />
        <path d="M12 2.6v2.1M12 19.3v2.1M2.6 12h2.1M19.3 12h2.1M5.4 5.4l1.5 1.5M17.1 17.1l1.5 1.5M18.6 5.4l-1.5 1.5M6.9 17.1l-1.5 1.5" />
      </svg>
      <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round">
        <path d="M20.2 14.6A8.2 8.2 0 0 1 9.4 3.8a8.6 8.6 0 1 0 10.8 10.8z" />
      </svg>
    </span>
    <span class="thp-dot" aria-hidden="true"></span>
    <span class="thp-txt">{{ info.label }}</span>
    <span class="thp-chev" aria-hidden="true">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M6 9l6 6 6-6" />
      </svg>
    </span>
  </button>
</template>