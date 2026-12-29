// P2-1：界面字体 / 字重 / 字号（从 6.3 ui-pure.js 照搬，值保持一一对应）。
// 仅影响控制台界面（UI）；不改节目单/模板/投影的字体字段。
export interface UiFontDef {
  key: string
  group: string
  name: string
  family: string
}
export interface UiFontWeightDef {
  key: string
  name: string
}
export interface UiFontSizeDef {
  key: string
  name: string
}
export interface UiFontPrefs {
  font: string
  weight: string
  size: string
}
export interface ResolvedUiFontPrefs extends UiFontPrefs {
  group: string
  name: string
  family: string
  preview: string
  zoom: number
}

export const UI_FONT_PREF_KEY = 'hc.ui.fontPrefs'

export const UI_FONTS: UiFontDef[] = [
  { key: 'arke', group: '默认', name: 'Arke 默认（微软雅黑 UI）', family: '"Microsoft YaHei UI","Segoe UI Variable Text","Segoe UI","Microsoft YaHei",sans-serif' },
  { key: 'arkeSegoeVar', group: 'Arke', name: 'Segoe UI Variable（Arke 西文）', family: '"Segoe UI Variable Text","Segoe UI","Microsoft YaHei UI",sans-serif' },
  { key: 'arkeSegoe', group: 'Arke', name: 'Segoe UI（Arke 常用）', family: '"Segoe UI","Microsoft YaHei UI",sans-serif' },
  { key: 'tools3000', group: 'Tools3000', name: '思源黑体 500（Tools3000 默认）', family: '"Noto Sans SC","Source Han Sans SC","SourceHanSansCN","Microsoft YaHei UI",sans-serif' },
  { key: 'tools3000Mono', group: 'Tools3000', name: 'Cascadia Mono（Tools3000 等宽）', family: '"Cascadia Mono","Cascadia Code","Consolas",monospace' },
  { key: 'tools3000Code', group: 'Tools3000', name: 'Cascadia Code（开发等宽）', family: '"Cascadia Code","Cascadia Mono","Consolas",monospace' },
  { key: 'sysYaHei', group: '系统自带', name: '微软雅黑', family: '"Microsoft YaHei","Microsoft YaHei UI",sans-serif' },
  { key: 'sysYaHeiLight', group: '系统自带', name: '微软雅黑 Light', family: '"Microsoft YaHei Light","Microsoft YaHei UI",sans-serif' },
  { key: 'sysDengXian', group: '系统自带', name: '等线 DengXian', family: '"DengXian","Microsoft YaHei UI",sans-serif' },
  { key: 'sysSimSun', group: '系统自带', name: '宋体 SimSun', family: '"SimSun","宋体",serif' },
  { key: 'sysSimHei', group: '系统自带', name: '黑体 SimHei', family: '"SimHei","黑体",sans-serif' },
  { key: 'sysKaiTi', group: '系统自带', name: '楷体 KaiTi', family: '"KaiTi","楷体",serif' },
  { key: 'sysFangSong', group: '系统自带', name: '仿宋 FangSong', family: '"FangSong","仿宋",serif' },
  { key: 'sysArial', group: '系统自带', name: 'Arial', family: 'Arial,"Microsoft YaHei UI",sans-serif' },
  { key: 'sysConsolas', group: '系统自带', name: 'Consolas 等宽', family: 'Consolas,"Cascadia Mono",monospace' },
  { key: 'sysDefault', group: '系统自带', name: '系统默认（system-ui）', family: 'system-ui,"Segoe UI","Microsoft YaHei UI",sans-serif' },
]

export const UI_FONT_WEIGHTS: UiFontWeightDef[] = [
  { key: '300', name: '细体 Light' },
  { key: '400', name: '常规 Regular' },
  { key: '500', name: '中等 Medium' },
  { key: '600', name: '半粗 SemiBold' },
  { key: '700', name: '粗体 Bold' },
]

export const UI_FONT_SIZES: UiFontSizeDef[] = [
  { key: '90', name: '90%' },
  { key: '100', name: '100% 默认' },
  { key: '110', name: '110%' },
  { key: '120', name: '120%' },
  { key: '125', name: '125%' },
]

export const DEFAULT_UI_FONT_PREFS: UiFontPrefs = { font: 'arke', weight: '400', size: '100' }

export function uiFontDef(key: string): UiFontDef {
  return UI_FONTS.find((f) => f.key === key) ?? UI_FONTS[0]
}

export function normalizeUiFontPrefs(prefs: Partial<UiFontPrefs> | null | undefined): UiFontPrefs {
  const p = prefs ?? {}
  const font = UI_FONTS.some((f) => f.key === p.font) ? String(p.font) : DEFAULT_UI_FONT_PREFS.font
  const weight = UI_FONT_WEIGHTS.some((w) => w.key === String(p.weight)) ? String(p.weight) : DEFAULT_UI_FONT_PREFS.weight
  const size = UI_FONT_SIZES.some((s) => s.key === String(p.size)) ? String(p.size) : DEFAULT_UI_FONT_PREFS.size
  return { font, weight, size }
}

export function resolveUiFontPrefs(prefs: Partial<UiFontPrefs> | null | undefined): ResolvedUiFontPrefs {
  const p = normalizeUiFontPrefs(prefs)
  const d = uiFontDef(p.font)
  return {
    ...p,
    group: d.group,
    name: d.name,
    family: d.family,
    preview: 'Arke 文件管理器 Aa 123',
    zoom: Number(p.size) / 100,
  }
}