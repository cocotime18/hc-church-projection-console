import { describe, expect, it } from 'vitest'
import { themeTriggerInfo } from './themeTrigger'

describe('顶栏主题入口（外观）', () => {
  it('文字固定「外观」；图标随皮肤深浅切换（浅色太阳 / 深色月亮）', () => {
    expect(themeTriggerInfo('appleLight')).toEqual({ label: '外观', icon: 'sun' })
    expect(themeTriggerInfo('macDark')).toEqual({ label: '外观', icon: 'moon' })
    expect(themeTriggerInfo('win11Contrast')).toEqual({ label: '外观', icon: 'moon' })
  })

  it('未知/旧 t3 key 回落浅色（太阳图标），文字仍是「外观」', () => {
    expect(themeTriggerInfo('')).toEqual({ label: '外观', icon: 'sun' })
    expect(themeTriggerInfo('t3:light:porcelain:ocean:1')).toEqual({ label: '外观', icon: 'sun' })
  })
})