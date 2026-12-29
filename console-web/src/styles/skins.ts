// 17 套经典皮肤（与 6.3 `renderer/console/12-skin-playback-p1.js` THEMES 完全一致：顺序、key、名字、配色不改）。
// 配色本身写在 console.css 的 [data-theme="…"] 块里；1.1 不再生成「外观与材质」三维组合，
// 保持 6.3 原版皮肤语义：theme key 即 data-theme，未知/旧 t3 key 一律回退苹果灰。

export interface Skin {
  key: string
  name: string
  bg: string
  card: string
  acc: string
  dark: boolean
}

export const DEFAULT_SKIN = 'appleLight'
export const THEME_STORAGE_KEY = 'theme'

export const SKINS: Skin[] = [
  { key: 'appleLight', name: '苹果灰', bg: '#f5f5f7', card: '#ffffff', acc: '#007aff', dark: false },
  { key: 'paper', name: '宣纸', bg: '#faf7f2', card: '#fffdf9', acc: '#a8571f', dark: false },
  { key: 'mist', name: '雾蓝', bg: '#eef1f6', card: '#fbfcfe', acc: '#3b82f6', dark: false },
  { key: 'snow', name: '雪原', bg: '#f4f7fa', card: '#ffffff', acc: '#2563eb', dark: false },
  { key: 'graphite', name: '石墨', bg: '#e9eaed', card: '#f7f7f8', acc: '#636366', dark: false },
  { key: 'champagne', name: '香槟', bg: '#f7f3ea', card: '#fffdf7', acc: '#c2a25c', dark: false },
  { key: 'seafoam', name: '海盐', bg: '#eaf5f3', card: '#f9fffd', acc: '#2aa889', dark: false },
  { key: 'macSonoma', name: '苹果·Sonoma', bg: '#f5f0e8', card: '#fffdf8', acc: '#c26b00', dark: false },
  { key: 'macVentura', name: '苹果·Ventura', bg: '#eef0f8', card: '#fbfbff', acc: '#5e5ce6', dark: false },
  { key: 'macTahoe', name: '苹果·Tahoe', bg: '#eaf3fb', card: '#f8fcff', acc: '#0a84ff', dark: false },
  { key: 'macDark', name: '苹果深色', bg: '#1e1e1e', card: '#2c2c2e', acc: '#0a84ff', dark: true },
  { key: 'macRose', name: '苹果玫瑰', bg: '#fbf1f2', card: '#fffafa', acc: '#d92b50', dark: false },
  { key: 'win11Light', name: 'Win11 浅色', bg: '#f3f3f3', card: '#ffffff', acc: '#0067c0', dark: false },
  { key: 'win11Blue', name: 'Win11 蓝', bg: '#eaf3fb', card: '#ffffff', acc: '#0078d4', dark: false },
  { key: 'win11Warm', name: 'Win11 暖灰', bg: '#f4f1ed', card: '#fffdfb', acc: '#b85c1d', dark: false },
  { key: 'win11Mica', name: 'Win11 Mica', bg: '#eef2f6', card: '#f8fbfe', acc: '#0078d4', dark: false },
  { key: 'win11Contrast', name: 'Win11 高对比', bg: '#000000', card: '#141414', acc: '#0078d4', dark: true },
]

const THEME_VAR_NAMES = [
  '--bg', '--main-bg', '--side-bg', '--top-bg', '--card', '--card2', '--line', '--line-soft',
  '--ink', '--ink2', '--muted', '--acc', '--acc-bg', '--hover', '--acc-ink',
]

export function skinOf(key: string | null | undefined): Skin {
  return SKINS.find((s) => s.key === key) ?? SKINS[0]
}

export function normalizeSkinKey(key: string | null | undefined): string {
  return SKINS.some((s) => s.key === key) ? (key as string) : DEFAULT_SKIN
}

/** 把皮肤落到根节点：data-theme + color-scheme，清掉旧 t3 属性与内联主题变量（与 6.3 applyKey 一致）。 */
export function applySkin(key: string, root: HTMLElement | null = typeof document !== 'undefined' ? document.documentElement : null): Skin {
  const skin = skinOf(normalizeSkinKey(key))
  if (!root) return skin
  root.setAttribute('data-theme', skin.key)
  root.removeAttribute('data-mode')
  root.removeAttribute('data-material')
  root.removeAttribute('data-accent')
  root.removeAttribute('data-auto-fallback')
  for (const name of THEME_VAR_NAMES) root.style.removeProperty(name)
  root.style.colorScheme = skin.dark ? 'dark' : 'light'
  return skin
}