// 2026-12-28：编辑台字块样式 / 阴影描边 / 富文本 runs 纯函数单测（lib/editBlockStyle.ts）。
// 锁住从 EditDesk.vue 抽出的样式计算口径：改字 / 改样式 / 描边 / 阴影 / 逐字 runs 的渲染结果不能变。
import { describe, expect, it } from 'vitest'
import {
  applyWholeBlockBold,
  baseOf,
  blockShadowCSS,
  blockStrokeCSS,
  blockStyleOf,
  escHtml,
  fSafeHex,
  hasRuns,
  hasShStruct,
  hexToRgb,
  isBoldOn,
  isLightColor,
  lineAlign,
  lineStyle,
  linesOf,
  nextBold,
  normalizeRuns,
  rgbToHex,
  runStyleStr,
  runsLines,
  runsPlain,
  shadowCSS,
  shadowFromLevel,
  shLayer,
} from './editBlockStyle'
import type { RunOut } from './editBlockStyle'

describe('lib/editBlockStyle 颜色与阴影小工具', () => {
  it('fSafeHex：6 位原样、3 位展开、非法回退 #ffffff', () => {
    expect(fSafeHex('#AbCdEf')).toBe('#AbCdEf')
    expect(fSafeHex('#abc')).toBe('#aabbcc')
    expect(fSafeHex(' #123 ')).toBe('#112233')
    expect(fSafeHex('red')).toBe('#ffffff')
    expect(fSafeHex('')).toBe('#ffffff')
    expect(fSafeHex(undefined)).toBe('#ffffff')
  })

  it('hexToRgb：转 r,g,b 三元组，非法按白色', () => {
    expect(hexToRgb('#ff8000')).toBe('255,128,0')
    expect(hexToRgb('#f80')).toBe('255,136,0')
    expect(hexToRgb('oops')).toBe('255,255,255')
  })

  it('isLightColor：亮色 true、暗色 false，无法解析按亮色', () => {
    expect(isLightColor('#ffffff')).toBe(true)
    expect(isLightColor('#000000')).toBe(false)
    expect(isLightColor('#fff')).toBe(true)
    expect(isLightColor('rgb(255, 255, 255)')).toBe(true)
    expect(isLightColor('rgba(0, 0, 0, 0.5)')).toBe(false)
    expect(isLightColor('red')).toBe(true)
  })

  it('shadowCSS：false → none；畸形串亮字给默认影、暗字 none；正常串原样透传', () => {
    expect(shadowCSS('false', '#ffffff')).toBe('text-shadow:none;')
    expect(shadowCSS('', '#ffffff')).toBe('text-shadow:0 .055em .12em rgba(0,0,0,.62),0 0 .025em rgba(0,0,0,.34);')
    expect(shadowCSS('', '#000000')).toBe('text-shadow:none;')
    expect(shadowCSS('none', '#ffffff')).toBe('text-shadow:0 .055em .12em rgba(0,0,0,.62),0 0 .025em rgba(0,0,0,.34);')
    expect(shadowCSS('px 2 3', '#ffffff')).toBe('text-shadow:0 .055em .12em rgba(0,0,0,.62),0 0 .025em rgba(0,0,0,.34);')
    expect(shadowCSS('0 .1em .2em rgba(0,0,0,.5)', '#000000')).toBe('text-shadow:0 .1em .2em rgba(0,0,0,.5);')
  })

  it('shadowFromLevel：0/负数 → none，100 及以上夹到整档公式', () => {
    expect(shadowFromLevel(0)).toBe('none')
    expect(shadowFromLevel(-5)).toBe('none')
    expect(shadowFromLevel(100)).toBe('0 0.0550em 0.1100em rgba(0,0,0,0.85),0 0 0.0220em rgba(0,0,0,0.50)')
    expect(shadowFromLevel(200)).toBe(shadowFromLevel(100))
  })

  it('hasShStruct：任一结构阴影字段存在即为 true', () => {
    expect(hasShStruct(null)).toBe(false)
    expect(hasShStruct({})).toBe(false)
    expect(hasShStruct({ shX: 0 })).toBe(true)
    expect(hasShStruct({ shY: 0 })).toBe(true)
    expect(hasShStruct({ shB: 0 })).toBe(true)
    expect(hasShStruct({ shA: 0 })).toBe(true)
    expect(hasShStruct({ shadow: '0 .1em .2em #000' })).toBe(false)
  })

  it('shLayer：全零/透明返回空串，否则按 em/rgba 拼层', () => {
    expect(shLayer(0, 0, 0, 1, '#000000')).toBe('')
    expect(shLayer(0, 0.1, 0.2, 0, '#000000')).toBe('')
    expect(shLayer(0, 0.1, 0.2, 1, '#000000')).toBe('0.000em 0.100em 0.200em rgba(0,0,0,1.00)')
  })

  it('blockShadowCSS：null/全零 → none；旧版 shadow 透传；结构阴影优先于旧版；支持第二层', () => {
    expect(blockShadowCSS(null)).toBe('text-shadow:none;')
    expect(blockShadowCSS({ shadow: '0 .1em .2em rgba(0,0,0,.5)' })).toBe('text-shadow:0 .1em .2em rgba(0,0,0,.5);')
    expect(blockShadowCSS({ shadow: 'false' })).toBe('text-shadow:none;')
    expect(blockShadowCSS({ shadow: 'false', shX: 0, shY: 10, shB: 20, shA: 100, shColor: '#000000' })).toBe(
      'text-shadow:0.000em 0.100em 0.200em rgba(0,0,0,1.00);',
    )
    // shA 缺省按 85
    expect(blockShadowCSS({ shX: 0, shY: 6, shB: 12, shColor: '#000000' })).toBe('text-shadow:0.000em 0.060em 0.120em rgba(0,0,0,0.85);')
    // 结构字段全零 → 无影（不再回退旧版 shadow）
    expect(blockShadowCSS({ shadow: '0 .1em .2em rgba(0,0,0,.5)', shX: 0, shY: 0, shB: 0, shA: 85 })).toBe('text-shadow:none;')
    // 两层阴影
    expect(
      blockShadowCSS({
        shX: 0, shY: 6, shB: 12, shA: 85, shColor: '#000000',
        shX2: 0, shY2: 0, shB2: 10, shA2: 70, shColor2: '#ff0000',
      }),
    ).toBe('text-shadow:0.000em 0.060em 0.120em rgba(0,0,0,0.85), 0.000em 0.000em 0.100em rgba(255,0,0,0.70);')
  })

  it('blockStrokeCSS：未开/宽度 0 → 空串；开了按 px + 安全色输出', () => {
    expect(blockStrokeCSS(null)).toBe('')
    expect(blockStrokeCSS({})).toBe('')
    expect(blockStrokeCSS({ stroke: true, strokeW: 0, strokeColor: '#ff0000' })).toBe('')
    expect(blockStrokeCSS({ stroke: false, strokeW: 3, strokeColor: '#ff0000' })).toBe('')
    expect(blockStrokeCSS({ stroke: true, strokeW: 3, strokeColor: '#f00' })).toBe('-webkit-text-stroke:3px #ff0000;')
    expect(blockStrokeCSS({ stroke: true, strokeW: 2 })).toBe('-webkit-text-stroke:2px #ffffff;')
  })
})

describe('lib/editBlockStyle 逐行文本 / 对齐', () => {
  it('linesOf：按换行拆行，没文字给一个空行', () => {
    expect(linesOf({ text: 'a\nb' })).toEqual(['a', 'b'])
    expect(linesOf({})).toEqual([''])
  })

  it('lineAlign / lineStyle：逐行 aligns 优先，缺失或空串回退块级 align，再回退 center', () => {
    expect(lineAlign({ text: 'a\nb' }, 0)).toBe('center')
    expect(lineAlign({ align: 'left' }, 0)).toBe('left')
    expect(lineAlign({ align: 'center', aligns: ['right', '', 'left'] }, 0)).toBe('right')
    expect(lineAlign({ align: 'center', aligns: ['right', '', 'left'] }, 1)).toBe('center')
    expect(lineAlign({ align: 'center', aligns: ['right', '', 'left'] }, 2)).toBe('left')
    expect(lineAlign({ align: 'center', aligns: ['right'] }, 5)).toBe('center')
    expect(lineStyle({ align: 'center', aligns: ['right'] }, 0)).toEqual({ textAlign: 'right' })
  })
})

describe('lib/editBlockStyle 逐字 runs', () => {
  it('escHtml：只转义 & < >', () => {
    expect(escHtml('a<b>&c"')).toBe('a&lt;b&gt;&amp;c"')
  })

  it('baseOf：字号乘 style.scale 保 2 位、颜色小写、yshbt 粗体不算粗、缺省雅黑', () => {
    expect(baseOf({ fs: 4, color: '#FF0000', colorUse: true, bold: true, font: 'SimHei' }, { scale: 1.5, color: '#ffffff' })).toEqual({
      fs: 6,
      color: '#ff0000',
      bold: true,
      font: 'SimHei',
    })
    expect(baseOf({}, { color: '#AABBCC', font: 'KaiTi' })).toEqual({ fs: 4, color: '#aabbcc', bold: false, font: 'KaiTi' })
    expect(baseOf({}, {})).toEqual({ fs: 4, color: '#fff', bold: false, font: 'Microsoft YaHei' })
    expect(baseOf({ color: '#00ff00', colorUse: false }, { color: '#ffff00' }).color).toBe('#ffff00')
    expect(baseOf({ bold: true, font: 'YSHBT-02' }, {}).bold).toBe(false)
  })

  it('hasRuns：非空数组才算', () => {
    expect(hasRuns({})).toBe(false)
    expect(hasRuns({ runs: [] })).toBe(false)
    expect(hasRuns({ runs: [{ text: 'a' }] })).toBe(true)
  })

  it('runStyleStr：按 fs/color/bold/italic/下划线或删除线/字体拼内联样式；字体名去掉引号尖括号', () => {
    expect(runStyleStr({ text: 'x' })).toBe('')
    expect(runStyleStr({ text: 'x', fs: 5, color: '#ff0000', bold: true, italic: true, underline: true, strike: true, font: "Sim'Hei" })).toBe(
      "font-size:5cqw;color:#ff0000;font-weight:700;font-style:italic;text-decoration:underline;font-family:'SimHei'",
    )
    expect(runStyleStr({ text: 'x', strike: true })).toBe('text-decoration:line-through')
  })

  it('runsLines：无样式段转义纯文本、有样式段包 span、换行拆行、无 runs 给空行', () => {
    expect(runsLines({ runs: [{ text: 'A<B' }] })).toEqual(['A&lt;B'])
    expect(runsLines({ runs: [{ text: 'hi', color: '#ff0000', bold: true }, { text: ' 世界' }] })).toEqual([
      '<span style="color:#ff0000;font-weight:700">hi</span> 世界',
    ])
    expect(runsLines({ runs: [{ text: '第一行\n第二行' }] })).toEqual(['第一行', '第二行'])
    expect(runsLines({ runs: [{ text: 'a\nb', underline: true }] })).toEqual([
      '<span style="text-decoration:underline">a</span>',
      '<span style="text-decoration:underline">b</span>',
    ])
    expect(runsLines({})).toEqual([''])
  })

  it('rgbToHex：rgb/rgba、#rrggbb、#rgb 归一为小写 #rrggbb，其它 null', () => {
    expect(rgbToHex('rgb(255, 128, 0)')).toBe('#ff8000')
    expect(rgbToHex('rgba(0, 0, 0, 0.5)')).toBe('#000000')
    expect(rgbToHex('#ABC')).toBe('#aabbcc')
    expect(rgbToHex('#AbCdEf')).toBe('#abcdef')
    expect(rgbToHex('red')).toBe(null)
  })

  it('runsPlain：任一覆盖字段存在即 true', () => {
    expect(runsPlain([])).toBe(false)
    expect(runsPlain([{ text: 'a' }])).toBe(false)
    expect(runsPlain([{ text: 'a', fs: 5 }])).toBe(true)
    expect(runsPlain([{ text: 'a', color: '#ff0000' }])).toBe(true)
    expect(runsPlain([{ text: 'a', bold: true }])).toBe(true)
    expect(runsPlain([{ text: 'a', italic: true }])).toBe(true)
    expect(runsPlain([{ text: 'a', underline: true }])).toBe(true)
    expect(runsPlain([{ text: 'a', strike: true }])).toBe(true)
    expect(runsPlain([{ text: 'a', font: 'SimHei' }])).toBe(true)
  })

  it('normalizeRuns：去掉末 run 尾随换行（整段空则丢弃）', () => {
    const base = { fs: 4, color: '#ffffff', bold: false, font: 'Microsoft YaHei' }
    expect(normalizeRuns([{ text: 'abc\n\n' }], base)).toEqual([{ text: 'abc' }])
    expect(normalizeRuns([{ text: 'a' }, { text: '\n' }], base)).toEqual([{ text: 'a' }])
    expect(normalizeRuns([{ text: 'a\n' }, { text: 'b\n' }], base)).toEqual([{ text: 'a\n' }, { text: 'b' }])
  })

  it('normalizeRuns：与块级 base 相同的覆盖去掉，不同或额外样式保留', () => {
    const base = { fs: 4, color: '#ffffff', bold: false, font: 'Microsoft YaHei' }
    expect(
      normalizeRuns([{ text: 'a', fs: 4.005, color: '#FFFFFF', font: 'Microsoft YaHei' }], base),
    ).toEqual([{ text: 'a' }])
    expect(
      normalizeRuns([{ text: 'a', fs: 5, color: '#ff0000', bold: true, font: 'SimHei', italic: true, underline: true, strike: true }], base),
    ).toEqual([{ text: 'a', fs: 5, color: '#ff0000', bold: true, font: 'SimHei', italic: true, underline: true, strike: true }])
    // fs 与 base 差 0.01 以内算同档、超过才保留
    expect(normalizeRuns([{ text: 'a', fs: 4.005 }], base)).toEqual([{ text: 'a' }])
    expect(normalizeRuns([{ text: 'a', fs: 4.02 }], base)).toEqual([{ text: 'a', fs: 4.02 }])
  })
})

describe('lib/editBlockStyle blockStyleOf（fbStyle 纯函数化）', () => {
  const st = { color: '#ffffff', lineHeight: 1.5, scale: 1 }

  it('普通文字块：位置/字号/颜色/对齐/行高/粗体/字体/竖向居中/层级', () => {
    const out = blockStyleOf(
      { x: 10, y: 20, w: 60, h: 15, fs: 4, color: '#ff0000', align: 'justify', lh: 1.3, bold: true, font: 'SimHei', text: '你好', valign: 'middle', z: 2 },
      st,
    )
    expect(out).toMatchObject({
      left: '10%',
      top: '20%',
      width: '60%',
      height: '15%',
      fontSize: '4cqw',
      color: '#ff0000',
      textAlign: 'justify',
      textAlignLast: 'justify',
      lineHeight: '1.3',
      fontWeight: '700',
      fontFamily: "'SimHei','Microsoft YaHei',sans-serif",
      display: 'flex',
      flexDirection: 'column',
      justifyContent: 'center',
      zIndex: '2',
      textShadow: 'none',
    })
    expect(out.whiteSpace).toBeUndefined()
    expect(out.WebkitTextStroke).toBeUndefined()
  })

  it('缺省值：align=center、行高取 style.lineHeight、颜色取 style.color、无 h 不写高度也不做单行缩放', () => {
    const out = blockStyleOf({ text: 'x' }, st)
    expect(out.left).toBe('0%')
    expect(out.top).toBe('0%')
    expect(out.width).toBe('84%')
    expect(out.height).toBeUndefined()
    expect(out.fontSize).toBe('4cqw')
    expect(out.color).toBe('#ffffff')
    expect(out.textAlign).toBe('center')
    expect(out.lineHeight).toBe('1.5')
    expect(out.fontWeight).toBe('400')
    expect(out.fontFamily).toBe("'Microsoft YaHei','Microsoft YaHei',sans-serif")
    expect(out.whiteSpace).toBeUndefined()
  })

  it('style.scale 放大字号；colorUse=false 时不用块颜色；yshbt 字体粗体按 400', () => {
    expect(blockStyleOf({ text: 'x', fs: 4 }, { ...st, scale: 1.5 }).fontSize).toBe('6cqw')
    expect(blockStyleOf({ text: 'x', color: '#00ff00', colorUse: false }, { ...st, color: '#ffff00' }).color).toBe('#ffff00')
    expect(blockStyleOf({ text: 'x', bold: true, font: 'YSHBT-02' }, st).fontWeight).toBe('400')
    expect(blockStyleOf({ text: 'x' }, {}).lineHeight).toBe('1.36')
    expect(blockStyleOf({ text: 'x' }, {}).color).toBe('#fff')
  })

  it('单行块（h/fs ≤ 3 且无换行）按块宽收字号并 nowrap；放得下不收；多行不收', () => {
    // 4 个汉字、块宽 16%：fitFs = 16*0.98/4 = 3.92 < 4 → 收到 3.92
    const shrunk = blockStyleOf({ text: '一二三四', w: 16, h: 10, fs: 4 }, st)
    expect(shrunk.fontSize).toBe('3.92cqw')
    expect(shrunk.whiteSpace).toBe('nowrap')
    // 放得下就保持原字号
    const keep = blockStyleOf({ text: '中文', w: 30, h: 10, fs: 4 }, st)
    expect(keep.fontSize).toBe('4cqw')
    expect(keep.whiteSpace).toBe('nowrap')
    // 英文/空格按 0.55/0.3 字宽：'a a' = 1.4，块宽 2 → fitFs = 1.96/1.4 = 1.4
    expect(blockStyleOf({ text: 'a a', w: 2, h: 10, fs: 4 }, st).fontSize).toBe('1.4cqw')
    // 块宽够宽时单行保持原字号，但仍 nowrap
    const multi = blockStyleOf({ text: '一二三四五六', w: 100, h: 10, fs: 4 }, st)
    expect(multi.fontSize).toBe('4cqw')
    expect(multi.whiteSpace).toBe('nowrap')
    // 有换行不按单行处理：不收字号、不 nowrap
    const twoLines = blockStyleOf({ text: '一\n二', w: 16, h: 10, fs: 4 }, st)
    expect(twoLines.fontSize).toBe('4cqw')
    expect(twoLines.whiteSpace).toBeUndefined()
  })

  it('形状块：ellipse 圆角 50%、line 圆角 0 且默认高 2%、rect 默认高 12%、透明度默认 .45', () => {
    expect(blockStyleOf({ type: 'shape', shape: 'ellipse', x: 1, y: 2, w: 3, color: '#123456' }, st)).toEqual({
      left: '1%', top: '2%', width: '3%', background: '#123456', borderRadius: '50%', opacity: '0.45', height: '12%',
    })
    expect(blockStyleOf({ type: 'shape', shape: 'line' }, st)).toMatchObject({ borderRadius: '0', height: '2%', background: '#ffffff' })
    expect(blockStyleOf({ type: 'shape', shape: 'rect', h: 30, opacity: 0.8 }, st)).toMatchObject({ borderRadius: '6px', opacity: '0.8', height: '30%' })
  })

  it('图片块：只给位置/尺寸，不加文字样式', () => {
    expect(blockStyleOf({ type: 'img', x: 0, y: 5, w: 100, h: 40, src: 'a.png' }, st)).toEqual({
      left: '0%', top: '5%', width: '100%', height: '40%',
    })
  })

  it('rotate 非经文生效、经文不加 transform', () => {
    expect(blockStyleOf({ text: 'x', rotate: 15 }, st, 'poem').transform).toBe('rotate(15deg)')
    expect(blockStyleOf({ text: 'x', rotate: 15 }, st, 'bible').transform).toBeUndefined()
  })

  it('阴影与描边：结构阴影写进 textShadow，描边写进 WebkitTextStroke', () => {
    const out = blockStyleOf({ text: 'x', shX: 0, shY: 10, shB: 20, shA: 100, shColor: '#000000' }, st)
    expect(out.textShadow).toBe('0.000em 0.100em 0.200em rgba(0,0,0,1.00)')
    const stk = blockStyleOf({ text: 'x', stroke: true, strokeW: 2, strokeColor: '#f00' }, st)
    expect(stk.WebkitTextStroke).toBe('2px #ff0000')
  })

  it('textDecor：italic/underline/strike 生效，下划线优先于删除线；valign 无 h 不启用', () => {
    const a = blockStyleOf({ text: 'x', textDecor: { italic: true, underline: true, strike: true } }, st)
    expect(a.fontStyle).toBe('italic')
    expect(a.textDecoration).toBe('underline')
    const b = blockStyleOf({ text: 'x', strike: true }, st)
    expect(b.textDecoration).toBe('line-through')
    expect(blockStyleOf({ text: 'x', valign: 'middle' }, st).display).toBeUndefined()
  })
})

describe('加粗开关心智（修“B 经常点了没反应”）', () => {
  const st = { color: '#ffffff', font: 'Microsoft YaHei' }
  it('isBoldOn：只有 bold===true 才算开；undefined/false 都是关（按钮高亮和实际字重同源）', () => {
    expect(isBoldOn({ bold: true })).toBe(true)
    expect(isBoldOn({ bold: false })).toBe(false)
    expect(isBoldOn({})).toBe(false)
    expect(isBoldOn(null)).toBe(false)
    expect(blockStyleOf({ text: 'x' }, st).fontWeight).toBe('400')
    expect(blockStyleOf({ text: 'x', bold: true }, st).fontWeight).toBe('700')
  })
  it('nextBold：undefined/false → true，true → false；点一下必变，不会卡住', () => {
    expect(nextBold(undefined)).toBe(true)
    expect(nextBold({ bold: false })).toBe(true)
    expect(nextBold({ bold: true })).toBe(false)
  })
  it('逐字 runs 支持 bold:false 覆盖粗体块（选区取消加粗能真正掉）；与块级同值则规整掉', () => {
    expect(runStyleStr({ text: 'x', bold: false })).toContain('font-weight:400')
    expect(runStyleStr({ text: 'x', bold: true })).toContain('font-weight:700')
    const base = { fs: 4.2, color: '#ffffff', bold: true, font: 'Microsoft YaHei' }
    const out = normalizeRuns([{ text: '正常', bold: false }, { text: '粗', bold: true }], base)
    expect(out[0].bold).toBe(false)
    expect(out[1].bold).toBeUndefined()
    expect(runsPlain(out)).toBe(true)
    expect(runsLines({ text: 'x', runs: out })[0]).toContain('font-weight:400')
  })
  it('applyWholeBlockBold：yshbt 整块加粗生成 bold:true 全文 run（压过字体内置 400），取消时删 run.bold', () => {
    const b: Record<string, unknown> = { text: '主日晚堂', font: 'yshbt', bold: true, fs: 11.88, color: '#f57018' }
    applyWholeBlockBold(b, true)
    expect(Array.isArray(b.runs)).toBe(true)
    expect(b.runs).toEqual([{ text: '主日晚堂', bold: true }])
    expect(runsLines(b as never)[0]).toContain('font-weight:700')
    applyWholeBlockBold(b, false)
    expect((b.runs as RunOut[])[0].bold).toBeUndefined()
  })
  it('applyWholeBlockBold：已有逐字 runs 时整块 B 覆盖全部 run 的 bold，保留字号/颜色等逐字样式', () => {
    const b: Record<string, unknown> = {
      text: '阿门',
      font: 'Microsoft YaHei',
      bold: false,
      runs: [{ text: '阿', bold: true, color: '#ff0000', fs: 6 }, { text: '门', bold: false, font: 'KaiTi' }],
    }
    applyWholeBlockBold(b, true)
    expect((b.runs as RunOut[]).every((r) => r.bold === true)).toBe(true)
    expect((b.runs as RunOut[])[0].color).toBe('#ff0000')
    expect((b.runs as RunOut[])[1].font).toBe('KaiTi')
    applyWholeBlockBold(b, false)
    expect((b.runs as RunOut[]).every((r) => r.bold === undefined)).toBe(true)
  })
})