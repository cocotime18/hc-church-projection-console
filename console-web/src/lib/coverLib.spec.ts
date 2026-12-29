import { describe, expect, it } from 'vitest'
import { coverLibCategories, coverLibCountLabel, filterCoverLib, type CoverLibItem } from './coverLib'

const items: CoverLibItem[] = [
  { cat: '幸福', name: '幸福_01', path: '/lib/01_幸福/幸福_01.jpg' },
  { cat: '幸福', name: '幸福_02', path: '/lib/01_幸福/幸福_02.jpg' },
  { cat: '基督教风格', name: '01_哥特', path: '/lib/02_基督教风格/01_哥特.jpg' },
  { cat: '场次分类', name: '早堂_01', path: '/lib/03_场次分类/早堂_01.jpg' },
]

describe('场次封面图库分类/过滤', () => {
  it('分类导航：全部在最前，分类按出现顺序去重', () => {
    expect(coverLibCategories(items)).toEqual(['全部', '幸福', '基督教风格', '场次分类'])
  })

  it('分类导航跳过空分类、不重复', () => {
    const withBlank: CoverLibItem[] = [
      { cat: '', name: 'root', path: '/lib/root.jpg' },
      { cat: 'A', name: 'a1', path: '/lib/a1.jpg' },
      { cat: 'A', name: 'a2', path: '/lib/a2.jpg' },
      { cat: 'B', name: 'b1', path: '/lib/b1.jpg' },
    ]
    expect(coverLibCategories(withBlank)).toEqual(['全部', 'A', 'B'])
  })

  it('「全部」返回整库并保持原顺序（共 45 张时就是 45 张）', () => {
    expect(filterCoverLib(items, '全部')).toBe(items)
    expect(filterCoverLib(items, '')).toBe(items)
  })

  it('选某分类只留该分类的图', () => {
    expect(filterCoverLib(items, '幸福').map((x) => x.name)).toEqual(['幸福_01', '幸福_02'])
    expect(filterCoverLib(items, '场次分类').map((x) => x.name)).toEqual(['早堂_01'])
    expect(filterCoverLib(items, '不存在')).toEqual([])
  })

  it('图库数量提示：全部显示总数，选分类显示分类张数/总数', () => {
    expect(coverLibCountLabel(45, 45, '全部')).toBe('图库共 45 张')
    expect(coverLibCountLabel(45, 45, '')).toBe('图库共 45 张')
    expect(coverLibCountLabel(45, 7, '幸福')).toBe('幸福 7 张 / 共 45 张')
    expect(coverLibCountLabel(45, 20, '基督教风格')).toBe('基督教风格 20 张 / 共 45 张')
  })
})