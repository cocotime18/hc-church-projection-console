// 2026-12-28：场次封面图库的纯函数（分类导航 / 过滤），供首页「换封面」大选择框用，便于单测。

export interface CoverLibItem {
  cat: string
  name: string
  path: string
}

/** 分类导航：永远是「全部」在最前，再按图库顺序列出出现的分类（不重复、跳过空分类）。 */
export function coverLibCategories(items: CoverLibItem[]): string[] {
  const seen: string[] = []
  for (const it of items) {
    const cat = String(it.cat || '').trim()
    if (cat && !seen.includes(cat)) seen.push(cat)
  }
  return ['全部', ...seen]
}

/** 按当前分类过滤：`全部` 原样返回（保持顺序），否则只留该分类的图。 */
export function filterCoverLib(items: CoverLibItem[], cat: string): CoverLibItem[] {
  if (!cat || cat === '全部') return items
  return items.filter((x) => String(x.cat || '').trim() === cat)
}

/** 图库数量提示：全部时显示总数，选分类时显示「分类 N 张 / 共 M 张」。 */
export function coverLibCountLabel(total: number, shown: number, cat: string): string {
  if (!cat || cat === '全部') return `图库共 ${total} 张`
  return `${cat} ${shown} 张 / 共 ${total} 张`
}