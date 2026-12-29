<script setup lang="ts">
// 快捷键说明（6.3 `#kbdDlg`：`.kbddlg.open`；点 ? 再点一次 / 点别处 / Esc 收起，由 TopBar/MainView 管开关）。
</script>

<template>
  <div class="kbddlg open" id="kbdDlg">
    <div><span>换节目</span><span><b class="kbd">←</b> <b class="kbd">→</b></span></div>
    <div><span>换段落</span><span><b class="kbd">↑</b> <b class="kbd">↓</b> / <b class="kbd">空格</b></span></div>
    <div><span>跳到编号段</span><span><b class="kbd">Alt</b>+<b class="kbd">1~9</b></span></div>
    <div><span>开/关投影</span><span><b class="kbd">F1</b> · 关：<b class="kbd">Esc</b></span></div>
    <div><span>保存</span><span><b class="kbd">Ctrl</b>+<b class="kbd">S</b></span></div>
    <div><span>编辑时换段</span><span><b class="kbd">Tab</b> / <b class="kbd">Enter</b></span></div>
  </div>
</template>