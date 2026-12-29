// 2026-12-25（fix6 返工）：编辑台底图版本签名 editBgSignature 单测。
// 目的：锁住「改字 / 改样式 / 提交字块不再让 /bg 换 URL；只有真正换背景或换页才换」。
import { describe, expect, it } from 'vitest'
import { editBgSignature, pageThumbSignature, thumbUrl, THUMB_BUILD_REV } from './editBg'

function baseItem(): Record<string, unknown> {
  return {
    name: '齐来崇拜歌',
    type: 'text',
    bg: 'D:/date/video/bg1.mp4',
    bgThumb: 'D:/date/video/bg1.jpg',
    bgColor: '#000000',
    pageBgs: ['', '', 'D:/date/img/p3.jpg'],
    pageBgColors: ['', '#112233', ''],
    pageBgThumbs: ['', '', 'D:/date/img/p3.jpg'],
    style: { dim: 20, color: '#ffffff', font: 'Microsoft YaHei' },
    pageTextBlocks: [[{ x: 10, y: 20, w: 80, fs: 4, text: '原文字' }]],
    lines: [['原文字']],
    sections: [{ label: '第一节', lines: ['原文字'] }],
  }
}

describe('lib/editBg editBgSignature：底图版本只跟背景字段走', () => {
  it('改字 / 改样式 / 加撤销历史等非背景字段变化 → 签名不变（不重载 /bg）', () => {
    const a = baseItem()
    const sig0 = editBgSignature(a, 0)
    a.pageTextBlocks = [[{ x: 12, y: 30, w: 70, fs: 5.2, text: '改过的字' }]]
    a.lines = [['改过的字']]
    a.sections = [{ label: '第一节', lines: ['改过的字'] }]
    a.style = { dim: 20, color: '#ff0000', font: 'SimHei', lh: 1.6, bold: true }
    a.name = '改了个名字'
    expect(editBgSignature(a, 0)).toBe(sig0)
    // 再改块宽高（拖缩放手柄）也一样
    a.pageTextBlocks = [[{ x: 40, y: 55, w: 30, h: 20, fs: 6, text: '缩放后' }]]
    expect(editBgSignature(a, 0)).toBe(sig0)
  })

  it('换背景（bg / pageBgs[本页] / 压暗 style.dim）→ 签名变化', () => {
    const sig0 = editBgSignature(baseItem(), 0)
    const x1 = baseItem()
    x1.bg = 'D:/date/video/bg2.mp4'
    expect(editBgSignature(x1, 0)).not.toBe(sig0)
    const x2 = baseItem()
    x2.pageBgs = ['D:/date/img/p1.jpg', '', 'D:/date/img/p3.jpg']
    expect(editBgSignature(x2, 0)).not.toBe(sig0)
    const x3 = baseItem()
    x3.style = { dim: 60 }
    expect(editBgSignature(x3, 0)).not.toBe(sig0)
    const x4 = baseItem()
    x4.pageBgColors = ['#ffffff', '#112233', '']
    expect(editBgSignature(x4, 0)).not.toBe(sig0)
    const x5 = baseItem()
    x5.bgThumb = 'D:/date/video/bg9.jpg'
    expect(editBgSignature(x5, 0)).not.toBe(sig0)
  })

  it('别的页的背景字段变了不影响本页签名；换页由 URL 的 page 段体现', () => {
    const item = baseItem()
    const sig0 = editBgSignature(item, 0)
    item.pageBgs = ['', 'D:/date/img/other.jpg', 'D:/date/img/p3.jpg']
    expect(editBgSignature(item, 0)).toBe(sig0)
    // 第 3 页有自己的 pageBgs → 与第 1 页签名不同
    expect(editBgSignature(item, 2)).not.toBe(sig0)
    // 空 item / 缺字段不抛错
    expect(editBgSignature(null, 0)).toBe('0')
    expect(editBgSignature(undefined, 3)).toBe('0')
    expect(typeof editBgSignature({ type: 'text' }, 0)).toBe('string')
  })

  it('视频节目：换片源 src 要换签名；非视频节目不看 src', () => {
    const v = { type: 'video', src: 'D:/date/video/a.mp4', bgThumb: 't.jpg' }
    const v2 = { ...v, src: 'D:/date/video/b.mp4' }
    expect(editBgSignature(v, 0)).not.toBe(editBgSignature(v2, 0))
    const t = { type: 'text', src: 'D:/x.mp3', bgThumb: 't.jpg' }
    const t2 = { ...t, src: 'D:/y.mp3' }
    expect(editBgSignature(t, 0)).toBe(editBgSignature(t2, 0))
  })

  it('输出是稳定的短 base36 串（同输入同输出、无中文/空格）', () => {
    const sig = editBgSignature(baseItem(), 0)
    expect(sig).toBe(editBgSignature(baseItem(), 0))
    expect(sig).toMatch(/^[0-9a-z]+$/)
    expect(sig.length).toBeLessThanOrEqual(7)
  })
})
describe('lib/editBg pageThumbSignature：缩略图逐页版本（改一页只换这一页的 URL）', () => {
  function textItem(): Record<string, unknown> {
    return {
      name: '倒计时',
      type: 'text',
      bg: 'D:/bg/base.jpg',
      bgThumb: 'D:/bg/base_t.jpg',
      bgColor: '#222222',
      lines: ['第一页', '第二页', '第三页'],
      pageTextBlocks: [[{ text: '第一页' }], [{ text: '第二页' }], [{ text: '第三页' }]],
      pageImages: [[], [{ src: 'a.png' }], []],
      pageBgs: ['', 'D:/bg/p2.jpg', ''],
      pageBgColors: ['#222222', '', ''],
      pageBgThumbs: ['', 'D:/bg/p2_t.jpg', ''],
      pageColors: ['', '', '#ff0000'],
      style: { dim: 0, color: '#ffffff' },
      titleStyle: { color: '#ffffff' },
    }
  }
  it('只改第 3 页的字/图 → 第 3 页签名变，第 1/2 页签名不变', () => {
    const a = textItem()
    const s0 = [0, 1, 2].map((p) => pageThumbSignature(a, p))
    const b = textItem()
    b.pageTextBlocks = [[{ text: '第一页' }], [{ text: '第二页' }], [{ text: '第三页（改过）' }]]
    b.lines = ['第一页', '第二页', '第三页（改过）']
    b.pageImages = [[], [{ src: 'a.png' }], [{ src: 'new.png' }]]
    const s1 = [0, 1, 2].map((p) => pageThumbSignature(b, p))
    expect(s1[0]).toBe(s0[0])
    expect(s1[1]).toBe(s0[1])
    expect(s1[2]).not.toBe(s0[2])
  })
  it('按页存的背景字段只影响本页；整条节目的 style/name 变化影响每一页', () => {
    const s0 = [0, 1, 2].map((p) => pageThumbSignature(textItem(), p))
    const x = textItem()
    x.pageBgs = ['', 'D:/bg/p2.jpg', 'D:/bg/p3.jpg']
    x.pageColors = ['', '', '#00ff00']  
    x.pageBgThumbs = ['', 'D:/bg/p2_t.jpg', 'D:/bg/p3_t.jpg']
    expect(pageThumbSignature(x, 0)).toBe(s0[0])
    expect(pageThumbSignature(x, 1)).toBe(s0[1])
    expect(pageThumbSignature(x, 2)).not.toBe(s0[2])
    const y = textItem()
    y.style = { dim: 30, color: '#ff0000' }
    expect(pageThumbSignature(y, 0)).not.toBe(s0[0])
    expect(pageThumbSignature(y, 1)).not.toBe(s0[1])
  })
  it('删页/复制页导致内容顺延到别的页 → 该页签名跟着变（不会留旧缩略图）', () => {
    const a = textItem()
    const s0 = [0, 1, 2].map((p) => pageThumbSignature(a, p))
    const cut = textItem()
    // 删掉第 2 页：原第 3 页顺延到下标 1
    cut.pageTextBlocks = [[{ text: '第一页' }], [{ text: '第三页' }]]
    cut.lines = ['第一页', '第三页', '']
    cut.pageImages = [[], []]
    cut.pageBgs = ['', '']
    cut.pageBgColors = ['#222222', '']
    cut.pageBgThumbs = ['', '']
    cut.pageColors = ['', '#ff0000']
    expect(pageThumbSignature(cut, 0)).toBe(s0[0])
    expect(pageThumbSignature(cut, 1)).not.toBe(s0[1])
  })
  it('poem：sections 第 k 节 = 第 k 页（第 0 页封面）；v2Pages 也按页切片', () => {
    const poem: Record<string, unknown> = {
      name: '这一生最美的祝福',
      type: 'poem',
      lines: ['在无数的黑夜里', '我用星星画出你', '副歌一', '副歌二'],
      sections: [{ label: '', lines: ['在无数的黑夜里', '我用星星画出你'] }, { label: '副歌', lines: ['副歌一', '副歌二'] }],
      pageTextBlocks: [[{ text: '这一生最美的祝福' }], [{ text: '在无数的黑夜里' }], [{ text: '副歌一' }]],
      v2Pages: [{ role: 'cover' }, { role: 'body' }, { role: 'body' }],
      style: { fs: 6 },
    }
    const s0 = [0, 1, 2].map((p) => pageThumbSignature(poem, p))
    const q = JSON.parse(JSON.stringify(poem))
    q.sections[1].lines = ['副歌一（改）', '副歌二']
    q.pageTextBlocks[2] = [{ text: '副歌一（改）' }]
    expect(pageThumbSignature(q, 0)).toBe(s0[0])
    expect(pageThumbSignature(q, 1)).toBe(s0[1])
    expect(pageThumbSignature(q, 2)).not.toBe(s0[2])
    // 封面页计入节数：加一节 → 封面签名变
    const r = JSON.parse(JSON.stringify(poem))
    r.sections.push({ label: '桥段', lines: ['桥段'] })
    expect(pageThumbSignature(r, 0)).not.toBe(s0[0])
  })
  it('bible：分页由节选/模板推出 → 整条计入（任何改动都换签名）', () => {
    const b: Record<string, unknown> = { name: '创世记 1:1-4', type: 'bible', ref: '创 1:1', verses: ['1 起初', '2 地是'] }
    const s0 = pageThumbSignature(b, 0)
    expect(pageThumbSignature({ ...b, verses: ['1 起初', '2 地是', '3 神说'] }, 0)).not.toBe(s0)
    expect(pageThumbSignature({ ...b, ref: '创 1:2' }, 1)).not.toBe(s0)
  })
  it('空值/缺字段安全，输出是稳定短 base36 串', () => {
    expect(pageThumbSignature(null, 0)).toBe('0')
    expect(pageThumbSignature(undefined, 2)).toBe('0')
    const s = pageThumbSignature(textItem(), 0)
    expect(s).toBe(pageThumbSignature(textItem(), 0))
    expect(s).toMatch(/^[0-9a-z]+$/)
    expect(s.length).toBeLessThanOrEqual(7)
    expect(typeof pageThumbSignature({ type: 'text' } as Record<string, unknown>, 5)).toBe('string')
  })
})

describe('lib/editBg thumbUrl：缩略图 URL 带内容签名 + 会话 + 构建版本', () => {
  it('拼出 /thumb/<item>/<page>?v=…&c=…&r=<构建 rev>', () => {
    const u = thumbUrl(3, 7, 'abc123', 'sess1')
    expect(u).toBe(`http://hcimg.localhost/thumb/3/7?v=abc123&c=sess1&r=${THUMB_BUILD_REV}`)
    expect(u).toContain('&r=')
    expect(THUMB_BUILD_REV.length).toBeGreaterThan(0)
  })
  it('同输入稳定；内容签名变 → URL 变（不会读旧图）', () => {
    expect(thumbUrl(0, 0, 'v1', 's')).toBe(thumbUrl(0, 0, 'v1', 's'))
    expect(thumbUrl(0, 0, 'v1', 's')).not.toBe(thumbUrl(0, 0, 'v2', 's'))
  })
})

