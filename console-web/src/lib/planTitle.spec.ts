// T02：planTitle 纯函数单测（标题归一 / 当前场次 id 归一 / 首页当前卡片标题）。
import { describe, expect, it } from 'vitest'
import { PLAN_TITLE_FALLBACK, homeCardTitle, normalizeCurrentSession, resolvePlanTitle } from './planTitle'

describe('lib/planTitle', () => {
  it('resolvePlanTitle：普通名原样、首尾空白 trim、空/纯空白/非字符串回退「节目单」', () => {
    expect(PLAN_TITLE_FALLBACK).toBe('节目单')
    expect(resolvePlanTitle('主日崇拜')).toBe('主日崇拜')
    expect(resolvePlanTitle('  主日崇拜  ')).toBe('主日崇拜')
    expect(resolvePlanTitle('')).toBe('节目单')
    expect(resolvePlanTitle('   ')).toBe('节目单')
    expect(resolvePlanTitle('\t\n')).toBe('节目单')
    expect(resolvePlanTitle(null)).toBe('节目单')
    expect(resolvePlanTitle(undefined)).toBe('节目单')
    expect(resolvePlanTitle(123)).toBe('节目单')
    expect(resolvePlanTitle({ name: 'B' })).toBe('节目单')
  })

  it('resolvePlanTitle：超长名称完整返回（不截断、只 trim 首尾）', () => {
    const long = '长'.repeat(80)
    expect(resolvePlanTitle(`  ${long}  `)).toBe(long)
    expect(resolvePlanTitle(long).length).toBe(80)
  })

  it('四场景标题口径输入：B / X / 空回退 / undo 恢复 A（接口不读取 sessions meta）', () => {
    // (a) plan.replace 为不同名节目单 B
    expect(resolvePlanTitle('B')).toBe('B')
    // (b) plan.newService 名 X（空白回退）
    expect(resolvePlanTitle('X')).toBe('X')
    expect(resolvePlanTitle('  ')).toBe('节目单')
    // (c) 删除当前场次后 plan.name 为空 -> 节目单（不可能从本函数拿到剩余场次 C）
    expect(resolvePlanTitle('')).toBe('节目单')
    // (d) undo 恢复被替换前的 plan.name A
    expect(resolvePlanTitle('A')).toBe('A')
  })

  it('normalizeCurrentSession：null/空/空白/非字符串归一为空串，有效 id 去首尾空白', () => {
    expect(normalizeCurrentSession(null)).toBe('')
    expect(normalizeCurrentSession(undefined)).toBe('')
    expect(normalizeCurrentSession('')).toBe('')
    expect(normalizeCurrentSession('   ')).toBe('')
    expect(normalizeCurrentSession(123)).toBe('')
    expect(normalizeCurrentSession({ id: 's1' })).toBe('')
    expect(normalizeCurrentSession('  s1  ')).toBe('s1')
  })

  it('homeCardTitle：当前卡片跟随归一 plan.name，非当前卡片保持 meta 口径', () => {
    expect(homeCardTitle('旧元数据B', true, 'A')).toBe('A')
    expect(homeCardTitle('旧元数据B', true, '  A  ')).toBe('A')
    expect(homeCardTitle('旧元数据B', true, '')).toBe('节目单')
    expect(homeCardTitle('旧元数据B', true, '   ')).toBe('节目单')
    expect(homeCardTitle('场次C', false, 'A')).toBe('场次C')
    expect(homeCardTitle('', false, 'A')).toBe('未命名')
    expect(homeCardTitle(null, false, 'A')).toBe('未命名')
  })
})