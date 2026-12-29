// 播放顺序编排的区间合并工具：底部编排栏（SeqBar）与编排弹窗（SeqDlg）共用。
// 口径：按播放顺序扫描；后一页正好是前一页 +1 才并入同一区间；重复页或非连续页各自独立，
// 区间删除会移除该区间覆盖的全部位置（positions），保存仍提交完整 playSeq 数组。

export interface SeqGroup {
  start: number
  end: number
  positions: number[]
}

export function groupSeq(seq: number[]): SeqGroup[] {
  const out: SeqGroup[] = []
  seq.forEach((idx, pos) => {
    const last = out[out.length - 1]
    if (last && idx === last.end + 1) {
      last.end = idx
      last.positions.push(pos)
    } else {
      out.push({ start: idx, end: idx, positions: [pos] })
    }
  })
  return out
}

/** 区间文字（不含“页”字）：单页返回 “3”，连续区间返回 “1-5”。 */
export function seqRangeLabel(g: SeqGroup, ordOf: (idx: number) => number): string {
  return g.start === g.end ? `${ordOf(g.start)}` : `${ordOf(g.start)}-${ordOf(g.end)}`
}

/** 移除区间覆盖的全部位置，返回剩下的完整 playSeq 数组。 */
export function removeSeqGroup(seq: number[], g: SeqGroup): number[] {
  const rm = new Set(g.positions)
  return seq.filter((_, pos) => !rm.has(pos))
}