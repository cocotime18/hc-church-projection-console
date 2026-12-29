// console-web 导入边界门禁（依赖报告 P2 · 零依赖版，等价于 ESLint import/no-cycle + no-restricted-imports）
// 规则：
//   1) 禁止文件级循环依赖（import/no-cycle）
//   2) 相对 import 必须能解析到真实文件
//   3) components/** 之间禁止互相 import；唯一白名单：RightDock.vue -> StagePreview.vue
//   4) views/** 不得被 components/** 反向 import
// 用法：node scripts/check-imports.mjs   （或 npm run check:imports）
import { readdirSync, readFileSync, existsSync } from 'node:fs';
import { join, dirname, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'src');
const rel = (p) => relative(root, p).split(sep).join('/');

function walk(dir, out = []) {
  for (const name of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, name.name);
    if (name.isDirectory()) walk(p, out);
    else if (name.name.endsWith('.ts') || name.name.endsWith('.vue')) out.push(p);
  }
  return out;
}

const files = walk(root);
const IMPORT_RE = /(?:import[^;]*?from\s+|import\s*\(\s*|import\s+)['"]([^'"]+)['"]/g;

const graph = new Map();
const unresolved = [];
for (const f of files) {
  const src = readFileSync(f, 'utf8');
  const outs = new Set();
  let m;
  IMPORT_RE.lastIndex = 0;
  while ((m = IMPORT_RE.exec(src))) {
    const spec = m[1];
    if (!spec.startsWith('.')) continue; // 只查相对导入（vue / @tauri-apps 等包名跳过）
    if (spec.endsWith('.css')) continue; // 样式导入不算模块依赖
    const base = resolve(dirname(f), spec);
    const cand = [base, base + '.ts', base + '.vue', join(base, 'index.ts')];
    const hit = cand.find((c) => existsSync(c));
    if (!hit) { unresolved.push(`${rel(f)} -> ${spec}`); continue; }
    outs.add(rel(hit));
  }
  graph.set(rel(f), [...outs]);
}

// 1) 环检测（DFS 三色）
const color = new Map();
const cycles = [];
const stack = [];
function dfs(u) {
  color.set(u, 1);
  stack.push(u);
  for (const v of graph.get(u) || []) {
    if (!graph.has(v)) continue;
    const c = color.get(v) || 0;
    if (c === 1) cycles.push([...stack.slice(stack.indexOf(v)), v].join(' -> '));
    else if (c === 0) dfs(v);
  }
  stack.pop();
  color.set(u, 2);
}
for (const f of graph.keys()) if (!color.get(f)) dfs(f);

// 2) 组件互引白名单
// RightDock 组合「预览 + 播放条」两个子组件（6.3 #float 里 stage 与 music-dock 的层级）
const ALLOW = new Set([
  'components/RightDock.vue -> components/StagePreview.vue',
  'components/RightDock.vue -> components/MediaBar.vue',
  // 2026-12-27 补记（12-25/26 批次新增的子组件组合，无环）：
  //   ProgList 节目单每行标题用 MarqueeText 跑马灯；TopBar 顶栏右侧用 ThemeTrigger 主题触发按钮
  'components/ProgList.vue -> components/MarqueeText.vue',
  'components/TopBar.vue -> components/ThemeTrigger.vue',
  // 2026-12-28 补记：小编辑浮条 / 大编辑画布是右栏和预览的子组件（无环）
  'components/RightDock.vue -> components/QuickEditBar.vue',
  'components/StagePreview.vue -> components/QuickEditCanvas.vue',
]);
const badComp = [];
const badViews = [];
for (const [a, outs] of graph) {
  for (const b of outs) {
    if (a.startsWith('components/') && b.startsWith('components/') && !ALLOW.has(`${a} -> ${b}`)) {
      badComp.push(`${a} -> ${b}`);
    }
    if (a.startsWith('components/') && b.startsWith('views/')) {
      badViews.push(`${a} -> ${b}`);
    }
  }
}

const edges = [...graph.values()].reduce((n, v) => n + v.length, 0);
console.log(`[check-imports] 文件 ${files.length} 个 · 内部边 ${edges} 条 · 环 ${cycles.length} 个 · 组件越界 ${badComp.length} 条 · 组件反向引用 views ${badViews.length} 条`);
let fails = 0;
for (const c of cycles) { console.log(`CYCLE: ${c}`); fails++; }
for (const u of unresolved) { console.log(`UNRESOLVED: ${u}`); fails++; }
for (const b of badComp) { console.log(`COMPONENT->COMPONENT: ${b}（不在白名单）`); fails++; }
for (const b of badViews) { console.log(`COMPONENT->VIEW: ${b}`); fails++; }
if (fails > 0) { console.log(`[check-imports] FAIL (${fails})`); process.exit(1); }
console.log('[check-imports] OK');