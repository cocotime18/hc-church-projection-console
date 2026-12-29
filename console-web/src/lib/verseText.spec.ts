import { describe, expect, it } from 'vitest'
import { cleanVerse } from './verseText'

describe('经文搜索摘要 cleanVerse', () => {
  it('去掉 <b> 等高亮标签，不把标签原样显示到 OmniBar', () => {
    expect(cleanVerse('他为<b>亚伯兰</b>祝福，说：')).toBe('他为亚伯兰祝福，说：')
    expect(cleanVerse('“愿至高的 神、天地的<em>主</em>赐福给<b>亚伯兰</b>！')).toBe('“愿至高的 神、天地的主赐福给亚伯兰！')
  })
  it('去掉节号前缀、解码常见实体并压缩空白', () => {
    expect(cleanVerse('  (12) 你们&nbsp;要&nbsp;谦卑 &amp; 顺服 ')).toBe('你们 要 谦卑 & 顺服')
    expect(cleanVerse('1 &lt;主&gt;说 &quot;好&quot; &#39;x&#39;')).toBe('<主>说 "好" \'x\'')
  })
})