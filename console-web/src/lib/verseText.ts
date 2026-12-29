/** 经文搜索结果摘要：去掉节号与经文里的高亮标签（<b>…</b> 等）及常见 HTML 实体，压成单行。 */
export function cleanVerse(t: string): string {
  return String(t ?? '')
    .replace(/<[^>]*>/g, '')
    .replace(/&nbsp;/gi, ' ')
    .replace(/&lt;/gi, '<')
    .replace(/&gt;/gi, '>')
    .replace(/&quot;/gi, '"')
    .replace(/&#39;/gi, "'")
    .replace(/&amp;/gi, '&')
    .replace(/^\s*\(?\d+\)?\s*/, '')
    .replace(/\s+/g, ' ')
    .trim()
}