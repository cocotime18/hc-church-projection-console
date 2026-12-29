// 2026-12-27 P0-3：整份节目单剪贴板协议单测（HCPLAN1 与 6.3 copyWholePlan/pasteWholePlan 互通）。
import { describe, expect, it } from 'vitest'
import { buildPlanClip, HC_PLAN_CLIP_TAG, parsePlanClip } from './planClip'

describe('lib/planClip', () => {
  it('buildPlanClip：HCPLAN1 前缀 + {name,count,at,items}，items 深拷贝', () => {
    const items = [{ type: 'poem', name: '祝福', sections: [{ label: '副歌', lines: ['a'] }] }]
    const text = buildPlanClip('主日', items, 1700000000000)
    expect(text.startsWith(HC_PLAN_CLIP_TAG)).toBe(true)
    const payload = JSON.parse(text.slice(HC_PLAN_CLIP_TAG.length))
    expect(payload.name).toBe('主日')
    expect(payload.count).toBe(1)
    expect(payload.at).toBe(1700000000000)
    expect(payload.items).toEqual(items)
    // 之后再改原数组，已生成的文本不变
    items[0].name = '改坏了'
    expect(JSON.parse(text.slice(HC_PLAN_CLIP_TAG.length)).items[0].name).toBe('祝福')
  })

  it('parsePlanClip：正常往返', () => {
    const items = [
      { type: 'poem', name: '祝福' },
      { type: 'bible', name: '创世记 1:1', verses: [{ ref: '创 1:1', t: '起初' }] },
    ]
    const r = parsePlanClip(buildPlanClip('主日', items, 1))
    expect(r.ok).toBe(true)
    if (r.ok) {
      expect(r.name).toBe('主日')
      expect(r.items).toEqual(items)
      expect(r.items).not.toBe(items)
    }
  })

  it('parsePlanClip：非 HCPLAN1 → not-plan（不误吃普通文本/其他剪贴板）', () => {
    expect(parsePlanClip('随便一段文字')).toEqual({ ok: false, reason: 'not-plan' })
    expect(parsePlanClip('HCITEM1:{"type":"poem"}')).toEqual({ ok: false, reason: 'not-plan' })
    expect(parsePlanClip('')).toEqual({ ok: false, reason: 'not-plan' })
  })

  it('parsePlanClip：坏 JSON / 空列表 / 非对象项 → 拒收', () => {
    expect(parsePlanClip(HC_PLAN_CLIP_TAG + '{oops')).toEqual({ ok: false, reason: 'bad-json' })
    expect(parsePlanClip(HC_PLAN_CLIP_TAG + '{"name":"x","items":[]}')).toEqual({ ok: false, reason: 'empty' })
    expect(parsePlanClip(HC_PLAN_CLIP_TAG + '{"name":"x"}')).toEqual({ ok: false, reason: 'empty' })
    expect(parsePlanClip(HC_PLAN_CLIP_TAG + '{"items":["abc"]}')).toEqual({ ok: false, reason: 'bad-json' })
    expect(parsePlanClip(HC_PLAN_CLIP_TAG + '{"items":[[1,2]]}')).toEqual({ ok: false, reason: 'bad-json' })
  })

  it('parsePlanClip：6.3 同一份文本能被读出来（兼容字段 count/at 多余不报错）', () => {
    const text = 'HCPLAN1:' + JSON.stringify({ name: '6.3场次', count: 1, at: 123, items: [{ type: 'text', name: '页', lines: ['一'] }], extra: true })
    const r = parsePlanClip(text)
    expect(r.ok).toBe(true)
    if (r.ok) expect(r.items[0]).toEqual({ type: 'text', name: '页', lines: ['一'] })
  })
})