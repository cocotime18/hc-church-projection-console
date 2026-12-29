// 顶栏主题入口（外观）：6.3 老胶囊 .thpill —— 图标随皮肤深浅切换（☀/☾）+ 强调色圆点 + 「外观」+ 下拉箭头。
import { skinOf } from '../styles/skins'

export type ThemeTriggerIcon = 'sun' | 'moon'

export interface ThemeTriggerInfo {
  label: string
  icon: ThemeTriggerIcon
}

export function themeTriggerInfo(skinKey: string): ThemeTriggerInfo {
  return { label: '外观', icon: skinOf(skinKey).dark ? 'moon' : 'sun' }
}