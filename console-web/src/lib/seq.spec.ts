// 播放顺序区间合并单测：连续页合并、重复/非连续独立、整段删除移除对应全部位置。
import { describe, expect, it } from 'vitest'
import { groupSeq, removeSeqGroup, seqRangeLabel } from './seq'

const ord = (i: number) => i + 1

describe('lib/seq 播放顺序区间', () => {
  it('连续页码合并成区间，单页独立', () => {
    const g = groupSeq([1, 2, 3, 4, 5, 7, 8])
    expect(g.map((x) => x.positions)).toEqual([[0, 1, 2, 3, 4], [5, 6]])
    expect(g.map((x) => seqRangeLabel(x, ord) + '页')).toEqual(['2-6页', '8-9页'])
  })

  it('非连续页码不合并', () => {
    const g = groupSeq([3, 1, 4, 2])
    expect(g.map((x) => x.start)).toEqual([3, 1, 4, 2])
    expect(g.map((x) => x.positions)).toEqual([[0], [1], [2], [3]])
  })

  it('重复页码保留独立播放顺序，不并入前面区间', () => {
    const g = groupSeq([1, 2, 3, 1, 2, 3])
    expect(g.map((x) => x.positions)).toEqual([[0, 1, 2], [3, 4, 5]])
    expect(g.map((x) => seqRangeLabel(x, ord) + '页')).toEqual(['2-4页', '2-4页'])
    const g2 = groupSeq([2, 3, 2])
    expect(g2.map((x) => x.positions)).toEqual([[0, 1], [2]])
    const g3 = groupSeq([2, 2, 3])
    expect(g3.map((x) => x.positions)).toEqual([[0], [1, 2]])
  })

  it('删除区间移除该区间覆盖的全部位置，其余顺序原样保留', () => {
    const seq = [4, 5, 6, 1, 2, 4, 5]
    const g = groupSeq(seq)
    expect(g.map((x) => x.positions)).toEqual([[0, 1, 2], [3, 4], [5, 6]])
    expect(removeSeqGroup(seq, g[0])).toEqual([1, 2, 4, 5])
    expect(removeSeqGroup(seq, g[1])).toEqual([4, 5, 6, 4, 5])
    expect(removeSeqGroup(seq, g[2])).toEqual([4, 5, 6, 1, 2])
    // 全选所有位置删除（等价于清空）
    const allPos = { start: 0, end: 0, positions: g.flatMap((x) => x.positions) }
    expect(removeSeqGroup(seq, allPos)).toEqual([])
  })
})