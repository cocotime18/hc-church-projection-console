// W1 静态验收用 mock 数据（形状与 hc-core 的 state / display.snapshot / sessions.list 对齐）。
// W2 接通 IPC 后，本文件仅保留给 `?mock=1` 调试视图使用。
import type { Plan, PlanItem, SessionInfo, StateItem, UiState, UiTemplate } from '../ipc/types'

const enc = (svg: string) => 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(svg)
const escSvg = (s: string) =>
  s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')

/** 页墙缩略图（320×180）：深色渐变底 + 白字（模拟 6.3 缩略图里的文字层）。 */
export function svgThumb(lines: string[], hue: number): string {
  const n = Math.min(lines.length, 3)
  const fs = n >= 3 ? 20 : n === 2 ? 24 : 30
  const rows = lines
    .slice(0, 3)
    .map(
      (l, i) =>
        `<text x="160" y="${92 + (i - (n - 1) / 2) * (fs + 8)}" font-size="${fs}" font-weight="700" fill="#ffffff" text-anchor="middle" font-family="Microsoft YaHei, PingFang SC, sans-serif">${escSvg(l)}</text>`,
    )
    .join('')
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180" viewBox="0 0 320 180">` +
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">` +
    `<stop offset="0" stop-color="hsl(${hue},42%,20%)"/><stop offset="1" stop-color="hsl(${(hue + 36) % 360},46%,9%)"/>` +
    `</linearGradient></defs><rect width="320" height="180" fill="url(#g)"/>` +
    `<circle cx="272" cy="26" r="44" fill="hsla(${hue},60%,62%,.16)"/>${rows}</svg>`
  return enc(svg)
}

/** 舞台预览（960×540）mock 图：与页墙同一套视觉语言，字号更大。 */
export function svgStage(lines: string[], hue: number): string {
  const n = Math.min(lines.length, 3)
  const rows = lines
    .slice(0, 3)
    .map(
      (l, i) =>
        `<text x="480" y="${300 + (i - (n - 1) / 2) * 84}" font-size="${n === 1 ? 86 : 62}" font-weight="700" fill="#ffffff" text-anchor="middle" font-family="Microsoft YaHei, PingFang SC, sans-serif">${escSvg(l)}</text>`,
    )
    .join('')
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="960" height="540" viewBox="0 0 960 540">` +
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">` +
    `<stop offset="0" stop-color="hsl(${hue},42%,20%)"/><stop offset="1" stop-color="hsl(${(hue + 36) % 360},46%,9%)"/>` +
    `</linearGradient></defs><rect width="960" height="540" fill="url(#g)"/>` +
    `<circle cx="800" cy="80" r="130" fill="hsla(${hue},60%,62%,.16)"/>${rows}</svg>`
  return enc(svg)
}

export const mockSessions: SessionInfo[] = [
  { id: 's1797597727833', name: '新手演示场次', at: '2026-12-18 21:13', count: 5, thumb: '' },
  { id: 'pect1797582244693_cxcyp', name: '节庆晚会示例', at: '2026-12-18 21:40', count: 21, thumb: '' },
  { id: 'pect1791709300587_rdywx', name: '1011-PM', at: '2026-12-18 19:30', count: 3, thumb: '' },
  { id: 'pect1797582192475', name: '节庆晚会（示例）', at: '2026-12-19 01:09', count: 19, thumb: '' },
  { id: 'pect1797272991993_1yuzv', name: '主日晚堂日常', at: '2026-12-18 16:27', count: 21, thumb: '' },
  { id: 's1797804057903_0_5359', name: '2026-10-4 主日晚堂(副本)', at: '2026-12-21 12:29', count: 18, thumb: '' },
  { id: 's1797805597729_0_e017', name: '验收单页', at: '2026-12-21 12:05', count: 1, thumb: '' },
  { id: 's1797834103384_682075_a666', name: '验收-加歌加经文-999', at: '2026-12-21 14:56', count: 2, thumb: '' },
  { id: 's1797835923170_0_4531', name: '节庆晚会示例（手做）', at: '2026-12-21 20:43', count: 1, thumb: '' },
]

/** 场次卡片占位字（6.3 phOf：去日期前缀 → 取前 2 字）。 */
export function phOf(name: string): string {
  const s = String(name || '').replace(/^\d{4}[-/.]\d{1,2}[-/.]\d{1,2}\s*/, '').trim()
  return s.slice(0, 2) || '聚会'
}

const xingfuPages: { lines: string[]; hue: number }[] = [
  { lines: ['主日晚堂', '愿主赐福 · 欢迎参加'], hue: 165 },
  { lines: ['学习读圣经'], hue: 285 },
  { lines: ['主日晚堂', '愿主赐福 · 欢迎参加'], hue: 205 },
  { lines: ['主日晚堂', '愿主赐福'], hue: 200 },
  { lines: ['520 耶稣爱你'], hue: 195 },
  { lines: ['学习读圣经'], hue: 45 },
  { lines: ['主日晚堂'], hue: 40 },
  { lines: ['主日晚堂'], hue: 35 },
  { lines: ['520 耶稣爱你'], hue: 190 },
  { lines: ['主日聚会'], hue: 120 },
  { lines: ['主日聚会', '耶和华是我的牧者'], hue: 210 },
  { lines: ['主日聚会'], hue: 95 },
  { lines: ['示例教会'], hue: 150 },
  { lines: ['主日晚堂'], hue: 205 },
  { lines: ['主日聚会'], hue: 100 },
]

export interface MockPage {
  lines: string[]
  hue: number
}

/** 每项每页的 mock 文本（仅 item 0 有 15 页细稿，其余给占位）。 */
export const mockPages: MockPage[][] = [
  xingfuPages,
  [{ lines: ['祷告'], hue: 220 }],
  [{ lines: ['倒计时'], hue: 15 }],
  [
    { lines: ['敬拜前经文'], hue: 230 },
    { lines: ['诗篇 100:1-5'], hue: 230 },
    { lines: ['普天下当向耶和华欢呼'], hue: 225 },
    { lines: ['我们是他造的，也是属他的'], hue: 220 },
  ],
  [{ lines: ['欢迎新朋友'], hue: 130 }],
  [{ lines: ['奉献'], hue: 35 }],
  [
    { lines: ['家事'], hue: 150 },
    { lines: ['代祷事项'], hue: 145 },
    { lines: ['主日学'], hue: 140 },
    { lines: ['周间聚会'], hue: 135 },
  ],
  [
    { lines: ['圣餐'], hue: 25 },
    { lines: ['圣餐'], hue: 28 },
    { lines: ['圣餐'], hue: 30 },
  ],
  [{ lines: ['圣餐视频'], hue: 20 }],
  [{ lines: ['散会结束'], hue: 260 }],
  [
    { lines: ['普世欢腾'], hue: 205 },
    { lines: ['普世欢腾，救主下降'], hue: 205 },
    { lines: ['大地接祂君王'], hue: 210 },
    { lines: ['惟愿众心预备地方'], hue: 215 },
    { lines: ['诸天万物歌唱'], hue: 220 },
    { lines: ['诸天万物歌唱'], hue: 222 },
    { lines: ['赞美我主，全地欢欣'], hue: 226 },
    { lines: ['赞美我主，全地欢欣'], hue: 230 },
  ],
  [{ lines: ['一同齐声'], hue: 200 }],
  [{ lines: ['齐来崇拜歌'], hue: 195 }],
  [{ lines: ['荣耀歌'], hue: 190 }],
  [{ lines: ['是为了爱'], hue: 185 }],
  [{ lines: ['在至高之处'], hue: 180 }],
  [{ lines: ['到世界各处传扬'], hue: 175 }],
  [{ lines: ['天使歌唱在高天'], hue: 170 }],
]

const itemDefs: { name: string; type: string }[] = [
  { name: '示例教会', type: 'text' },
  { name: '祷告', type: 'text' },
  { name: '倒计时', type: 'countdown' },
  { name: '敬拜前经文', type: 'bible' },
  { name: '欢迎新朋友', type: 'text' },
  { name: '奉献', type: 'text' },
  { name: '家事', type: 'text' },
  { name: '圣餐', type: 'text' },
  { name: '圣餐视频', type: 'video' },
  { name: '散会结束', type: 'text' },
  { name: '普世欢腾', type: 'poem' },
  { name: '一同齐声', type: 'poem' },
  { name: '齐来崇拜歌', type: 'poem' },
  { name: '荣耀歌', type: 'poem' },
  { name: '是为了爱', type: 'poem' },
  { name: '在至高之处', type: 'poem' },
  { name: '到世界各处传扬', type: 'poem' },
  { name: '天使歌唱在高天', type: 'poem' },
]

export const mockItems: StateItem[] = itemDefs.map((d, i) => ({
  name: d.name,
  type: d.type,
  pageCount: mockPages[i].length,
}))

export const mockPlan: Plan = {
  name: '2026-10-4 主日晚堂(副本)',
  items: itemDefs.map<PlanItem>((d, i) => ({
    name: d.name,
    type: d.type,
    lines: mockPages[i].map(p => p.lines.join('\n')),
    tpl: d.type === 'poem' ? '999' : undefined,
  })),
}

export const mockState: UiState = {
  name: '2026-10-4 主日晚堂(副本)',
  revision: 697,
  dirty: false,
  itemCount: mockItems.length,
  itemIndex: 0,
  itemName: '示例教会',
  itemType: 'text',
  pageIndex: 0,
  pageCount: xingfuPages.length,
  currentSession: 's1797804057903_0_5359',
  items: mockItems,
  itemTpl: '999',
  musicList: [],
}

export const mockTemplates: UiTemplate[] = [
  { id: 1797330002875, name: '999', kind: 'song', bg: 'D:/date/imports/1792917497934/1796647557305.mp4', at: 1797330002875, use: '主日' },
  { id: 1797330002874, name: '1', kind: 'song', at: 1797330000000, fixed: true },
  { id: 1797330002873, name: '2', kind: 'song', at: 1797330000001 },
  { id: 1797337665299, name: '999', kind: 'bible', bg: 'bible-bg.jpg', at: 1797337665299 },
  { id: 1797337665200, name: '固定经文', kind: 'bible', at: 1797337000000, fixed: true },
]

export interface MockSong {
  name: string
  sections: number
  tag?: string
}

export const mockSongs: MockSong[] = [
  { name: 'Happy Day', sections: 16, tag: '诗歌本' },
  { name: '普世欢腾', sections: 8, tag: '诗歌本' },
  { name: '一同齐声', sections: 6, tag: '诗歌本' },
  { name: '齐来崇拜歌', sections: 6, tag: '诗歌本' },
  { name: '荣耀歌', sections: 5, tag: '诗歌本' },
  { name: '是为了爱', sections: 7, tag: '诗歌本' },
  { name: '在至高之处', sections: 6, tag: '诗歌本' },
  { name: '到世界各处传扬', sections: 6, tag: '诗歌本' },
  { name: '天使歌唱在高天', sections: 6, tag: '诗歌本' },
]

export interface MockFont {
  name: string
  family: string
  meta: string
}

export const mockFonts: MockFont[] = [
  { name: '优设标题黑', family: 'yshbt', meta: '内置 · content/fonts/builtin/优设标题黑.ttf · 1.3 MB' },
  { name: '江西拙楷', family: 'jiangXiZhuoKai', meta: '内置 · content/fonts/builtin/江西拙楷.ttf · 9.5 MB' },
  { name: '思源黑体', family: 'syhtnormal', meta: '内置 · content/fonts/builtin/SourceHanSansCN-Normal.otf · 8.0 MB' },
  { name: '阿里巴巴普惠体', family: 'alipuhuiti', meta: '内置 · content/fonts/builtin/Alibaba-PuHuiTi-Regular.otf · 6.6 MB' },
  { name: '问藏书房', family: 'wenZhangShuFang', meta: '内置 · content/fonts/builtin/问藏书房.ttf · 2.7 MB' },
  { name: '微软雅黑', family: 'Microsoft YaHei', meta: '系统字体 · 新加节目默认字体' },
  { name: '楷体', family: 'KaiTi', meta: '系统字体' },
]

export const mockBibleBooks: { name: string; short: string; nt?: boolean }[] = [
  { name: '创世记', short: '创' },
  { name: '出埃及记', short: '出' },
  { name: '利未记', short: '利' },
  { name: '民数记', short: '民' },
  { name: '申命记', short: '申' },
  { name: '约书亚记', short: '书' },
  { name: '士师记', short: '士' },
  { name: '路得记', short: '得' },
  { name: '撒母耳记上', short: '撒上' },
  { name: '撒母耳记下', short: '撒下' },
  { name: '列王纪上', short: '王上' },
  { name: '列王纪下', short: '王下' },
  { name: '马太福音', short: '太', nt: true },
  { name: '马可福音', short: '可', nt: true },
  { name: '路加福音', short: '路', nt: true },
  { name: '约翰福音', short: '约', nt: true },
  { name: '使徒行传', short: '徒', nt: true },
  { name: '罗马书', short: '罗', nt: true },
  { name: '启示录', short: '启', nt: true },
]

export const mockBibleVerses: { n: number; t: string }[] = [
  { n: 1, t: '起初，　神创造天地。' },
  { n: 2, t: '地是空虚混沌，渊面黑暗；　神的灵运行在水面上。' },
  { n: 3, t: '　神说：「要有光」，就有了光。' },
  { n: 4, t: '　神看光是好的，就把光暗分开了。' },
  { n: 5, t: '　神称光为「昼」，称暗为「夜」。有晚上，有早晨，这是头一日。' },
  { n: 6, t: '　神说：「诸水之间要有空气，将水分为上下。」' },
  { n: 7, t: '　神就造出空气，将空气以下的水、空气以上的水分开了。事就这样成了。' },
  { n: 8, t: '　神称空气为「天」。有晚上，有早晨，是第二日。' },
  { n: 9, t: '　神说：「天下的水要聚在一处，使旱地露出来。」事就这样成了。' },
  { n: 10, t: '　神称旱地为「地」，称水的聚处为「海」。　神看着是好的。' },
]