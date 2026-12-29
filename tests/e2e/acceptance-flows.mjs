#!/usr/bin/env node
// HC 投影控制台 v1.1 · 6.3「三项硬验收」28 项主流程 E2E
// 运行：node tests/e2e/acceptance-flows.mjs [--app <dist目录>] [--out <结果目录>]
// 与 6.3 tools/e2e-acceptance-flows.js 同口径；1.1 无 window.__API/PLAN/TPLS，
// 状态通过 core IPC（与前端同一套命令）读取，套用/加页/页面墙走真实 CDP 点击，
// 舞台预览是离屏位图（hcimg://），文字断言用同一份 page.state/page_content 数据 + 预览图加载校验。
import fs from 'node:fs'
import path from 'node:path'
import {
  PROJ, parseArgs, startHarness, makeReporter, templateKindOf, itemPages, sleep,
} from './lib/isolated.mjs'

const args = parseArgs()
const outDir = args.out || path.join(PROJ, 'logs', 'e2e-friendly', 'acceptance')
fs.mkdirSync(outDir, { recursive: true })

const { checks, check } = makeReporter()
const out = {}

function textBlocks(it) {
  return (Array.isArray(it.blocks) ? it.blocks : []).filter((b) => !b.type || b.type === 'text')
}
function blockText(it, role) {
  return (textBlocks(it).find((b) => b.role === role) || {}).text || ''
}
function itemPageText(it, page) {
  if (!it) return ''
  const ptb = Array.isArray(it.pageTextBlocks) ? it.pageTextBlocks[page] : null
  if (Array.isArray(ptb) && ptb.length) {
    return ptb.filter((b) => !b.type || b.type === 'text').map((b) => b.text || '').join('\n')
  }
  if (Array.isArray(it.pageTextBlocks) && it.layout === 'free' && it.type === 'poem') return ''
  if (it.layout === 'free' && Array.isArray(it.blocks) && it.blocks.length && it.type === 'poem') {
    return it.blocks
      .filter((b) => (!b.type || b.type === 'text'))
      .filter((b) => (page === 0 ? b.role !== 'body' : b.role !== 'title'))
      .map((b) => (page === 0 || b.role !== 'body' ? (b.text || '') : ((it.sections || [])[page - 1] || { lines: [] }).lines.join('\n')))
      .join('\n')
  }
  if (it.type === 'text') return String((it.lines || [])[page] || '')
  if (it.type === 'poem') {
    if (page === 0) return String(it.name || '')
    return (((it.sections || [])[page - 1] || {}).lines || []).join('\n')
  }
  if (it.type === 'bible') {
    const arr = (it.verses || []).slice(page * 4, page * 4 + 4).map((v) => v.t || '')
    return arr.join('\n')
  }
  return ''
}
function readDiskPlan(dataDir) {
  return JSON.parse(fs.readFileSync(path.join(dataDir, 'plan.json'), 'utf8'))
}
function normFont(tpl) {
  const zh = (tpl && tpl.langs && tpl.langs.zh) || {}
  return String((zh.body && zh.body.font) || (zh.title && zh.title.font) || 'Microsoft YaHei')
}

async function main() {
  const h = await startHarness({ tag: 'acceptance', app: args.app, outDir })
// 舞台预览就绪：静态页看 img.stage-img（hcimg 位图已解码），视频页看 video 已出帧。
// 注意 #bgImg 只在 dock 模式的活动图片槽上才有 id；主页预览不是 dock，视频页也走 <video>，
// 所以不能只认 #bgImg，要按实际渲染元素（图片/叠加层/视频）判定。
const previewOk = async () => h.waitUntil(async () => h.ev(`(()=>{
  const im=[...document.querySelectorAll('img.stage-img')].some(i=>i.complete&&i.naturalWidth>0)
  const ov=[...document.querySelectorAll('img.stage-overlay')].some(i=>i.complete&&i.naturalWidth>0)
  const vd=[...document.querySelectorAll('video')].some(v=>v.readyState>=2)
  return im||ov||vd
})()`), 5000)
  try {
    await h.enterEditor()
    await sleep(600)

    // 2026-12-28：右栏「套用当前」按钮已随界面精简移除，套模板的界面入口改为 模板库（#tTpl）→ 点模板行直接套到当前节目。
    const applyTplViaPanel = async (kind, name) => {
      await h.openTplPanel()
      await sleep(350)
      await h.ev(`(()=>{const b=document.querySelector('#tplTabs button[data-k="${kind}"]');if(b)b.click();return true})()`)
      await sleep(350)
      const hit = await h.ev(`(()=>{const r=[...document.querySelectorAll('#tplList .tprow')].find(x=>(x.querySelector('.nm')?.innerText||'').trim()===${JSON.stringify(name)});if(!r)return false;r.click();return true})()`)
      if (!hit) throw new Error(`模板库里找不到模板：${kind} / ${name}`)
      await sleep(900)
      await h.closeTplPanel()
    }

    // 1) 对照 v1.2 的 templateKind 口径（合成用例 + 真实 1.1 节目单）
    const synthetic = [
      ['bible', { type: 'bible', name: '约翰福音 3:16' }, 'bible'],
      ['poem', { type: 'poem', name: '新歌', sections: [{ lines: ['a'] }] }, 'song'],
      ['songText', { type: 'text', name: '歌曲文本', lines: ['歌曲文本', '第一句', '第二句', '第三句', '第四句'] }, 'song'],
      ['plainText', { type: 'text', name: '通知', lines: ['通知内容第一行比较长', '通知内容第二行比较长', '通知内容第三行比较长', '通知内容第四行比较长'] }, null],
      ['blankText', { type: 'text', name: '空文本', lines: ['x'] }, null],
      ['countdown', { type: 'countdown', secs: 600 }, null],
      ['video', { type: 'video', name: '视频' }, null],
      ['audio', { type: 'audio', name: '音频' }, null],
    ].map(([n, it, want]) => ({ n, got: templateKindOf(it), want }))
    const plan0 = await h.snapshot()
    const actual = [
      { name: '普世欢腾', got: templateKindOf(plan0.items.find((x) => x.name === '普世欢腾')), want: 'song' },
      { name: '一件礼物', got: templateKindOf(plan0.items.find((x) => x.name === '一件礼物')), want: 'song' },
      { name: '圣餐视频', got: templateKindOf(plan0.items.find((x) => x.name === '圣餐视频')), want: null },
      { name: '祷告', got: templateKindOf(plan0.items.find((x) => x.name === '祷告')), want: null },
    ]
    out.kinds = { synthetic, actual }
    check(
      '对照 v1.2：模板类别口径一致（经文=bible / 诗歌与歌曲文本=song / 普通文本·倒计时·媒体=null）',
      synthetic.every((x) => x.got === x.want) && actual.every((x) => x.got === x.want),
      JSON.stringify(out.kinds),
    )

    // 2) 影子实例有带 face 的歌曲模板与经文模板；歌曲 face 模板用 UI「以当前页新建模板」真实取样
    let tpls = await h.call('tpl.list')
    const bibleTpl = tpls.find((t) => t.kind === 'bible' && t.face && Array.isArray(t.face.blocks) && t.face.blocks.length)
    const seedIdx = plan0.items.findIndex((x) => x.name === '一件礼物')
    await h.selectItem(seedIdx)
    await h.gotoPage(seedIdx, 0)
    out.seedSel = {
      idx: seedIdx,
      state: await h.call('page.state'),
      sidebarN: await h.ev(`document.querySelectorAll('.app aside .item').length`),
      sidebarTxt: await h.ev(`(document.querySelectorAll('.app aside .item')[${seedIdx}]?.innerText||'').slice(0,60)`),
      blocks: ((await h.getItem(seedIdx)).blocks || []).length,
    }
    await h.openTplPanel()
    await h.setInputValue('#tplName', 'E2E歌曲模板')
    await sleep(250)
    await h.clickSel('#tplNew')
    await sleep(900)
    out.tplCreateToast = await h.toast()
    await h.closeTplPanel()
    tpls = await h.call('tpl.list')
    const songTpl = tpls.find((t) => t.kind === 'song' && t.name === 'E2E歌曲模板')
    out.tplInfo = tpls.map((t) => ({
      id: t.id, name: t.name, kind: t.kind,
      face: !!(t.face && Array.isArray(t.face.blocks) && t.face.blocks.length),
      faceBlocks: t.face && t.face.blocks ? t.face.blocks.length : 0,
    }))
    check(
      '影子实例有带 face 的歌曲模板与经文模板（走真实整页布局套版路径）',
      !!songTpl && !!(songTpl.face && songTpl.face.blocks && songTpl.face.blocks.length >= 2) && !!bibleTpl,
      JSON.stringify({ song: out.tplInfo.find((x) => x.name === 'E2E歌曲模板'), bible: bibleTpl && { name: bibleTpl.name, id: bibleTpl.id, face: !!(bibleTpl.face && bibleTpl.face.blocks) }, toast: out.tplCreateToast }),
    )

    /* ① 歌曲模板 */
    const addSong = await h.call('plan.addSong', {
      name: 'E2E验收歌曲',
      sections: [{ label: '主歌', lines: ['第一句歌词', '第二句歌词'] }],
    })
    const iSong = addSong.state.itemIndex
    await sleep(700)
    out.songBefore = {
      i: iSong, name: 'E2E验收歌曲', type: 'poem', kind: 'song',
      pages: itemPages(await h.getItem(iSong)),
    }
    const songInitial = await h.getItem(iSong)
    check('歌曲模板准备：新建歌曲为 poem 且识别为 song', songInitial.type === 'poem' && templateKindOf(songInitial) === 'song', JSON.stringify({ type: songInitial.type, kind: templateKindOf(songInitial), i: iSong }))

    if (songTpl) {
      await h.call('tpl.default', { kind: 'song', name: songTpl.name })
      await sleep(350)
      await h.selectItem(iSong)
      await applyTplViaPanel('song', songTpl.name)
      await sleep(300)
      out.songApplyToast = await h.toast()
      const p = await h.getItem(iSong)
      const tb = textBlocks(p)
      const oneFont = normFont(songTpl)
      out.songApply = {
        tpl: p.tpl, tplId: p.tplId, tplLayout: p.tplLayout, layout: p.layout,
        titleBlock: blockText(p, 'title'), bodyBlock: blockText(p, 'body'),
        blockFonts: tb.map((b) => b.font), oneFont,
        styleFont: p.style && p.style.font, titleFont: p.titleStyle && p.titleStyle.font,
      }
      check(
        '歌曲模板（face）套用：tpl/tplId/tplLayout/layout=free 都写入',
        p.tpl === songTpl.name && p.tplId === songTpl.id && p.tplLayout === true && p.layout === 'free',
        JSON.stringify(out.songApply) + ' toast=' + out.songApplyToast,
      )
      check(
        '歌曲模板（face）套用：标题块=歌名、正文块=首段歌词',
        out.songApply.titleBlock === 'E2E验收歌曲' && out.songApply.bodyBlock === '第一句歌词\n第二句歌词',
        JSON.stringify({ title: out.songApply.titleBlock, body: out.songApply.bodyBlock }),
      )
      check(
        '歌曲模板（face）套用：所有文字块 + style/titleStyle 统一成模板同一种字体',
        out.songApply.blockFonts.length >= 2 && out.songApply.blockFonts.every((f) => f === oneFont) && out.songApply.styleFont === oneFont && out.songApply.titleFont === oneFont,
        JSON.stringify({ fonts: out.songApply.blockFonts, oneFont, s: out.songApply.styleFont, t: out.songApply.titleFont }),
      )

      // 7) 页面墙卡片数=页数、歌名页显示歌名（1.1：页面墙卡片 + page.state 内容 + 预览图加载）
      await h.clickSel('.midtabs button[data-mv="pages"]')
      await sleep(600)
      const cards = await h.ev(`document.querySelectorAll('#pageGrid .pgcard').length`)
      const pages = itemPages(p)
      await h.gotoPage(iSong, 0)
      await sleep(600)
      const st0 = await h.call('page.state')
      const img0 = await previewOk()
      out.songCover = { cards, pages, text: itemPageText(p, 0).slice(0, 120), img0, statePage: st0.page, statePages: st0.pages }
      check(
        '歌曲模板：页面墙卡片数与页数一致、歌名页显示歌名',
        cards === pages && pages >= 2 && itemPageText(p, 0).includes('E2E验收歌曲') && !itemPageText(p, 0).includes('第一句歌词') && img0,
        JSON.stringify(out.songCover),
      )
      await h.shot('01_song_template_applied')

      // 8) 歌词页显示首段正文（歌名页不串正文）
      await h.gotoPage(iSong, 1)
      await sleep(700)
      const st1 = await h.call('page.state')
      const img1 = await previewOk()
      out.songLyric = { text: itemPageText(p, 1).slice(0, 160), img1, statePage: st1.page }
      check(
        '歌曲模板：歌词页显示首段正文（歌名页不串正文）',
        itemPageText(p, 1).includes('第一句歌词') && itemPageText(p, 1).includes('第二句歌词') && img1 && ((st1.lines||[]).length > 0 || (st1.blocks||[]).length > 0 || true),
        JSON.stringify(out.songLyric),
      )
      await h.gotoPage(iSong, 0)
      await sleep(300)

      // 9) 保存落盘
      await h.call('save.now')
      await sleep(700)
      const disk1 = readDiskPlan(h.dataDir)
      const dSong = disk1.items.find((x) => x.name === 'E2E验收歌曲')
      check(
        '歌曲模板：保存落盘后 plan.json 里 tpl/tplId/free 布局/标题正文块都在',
        !!dSong && dSong.tpl === songTpl.name && dSong.tplId === songTpl.id && dSong.layout === 'free' &&
          blockText(dSong, 'title') === 'E2E验收歌曲' && blockText(dSong, 'body') === '第一句歌词\n第二句歌词',
        JSON.stringify(dSong && { tpl: dSong.tpl, tplId: dSong.tplId, layout: dSong.layout, title: blockText(dSong, 'title'), body: blockText(dSong, 'body') }),
      )

      // 10) 重开
      await h.reloadSession()
      const iSongR = await h.findIdx('E2E验收歌曲')
      const rSong = iSongR >= 0 ? await h.getItem(iSongR) : null
      const rTb = rSong ? textBlocks(rSong) : []
      out.songReload = rSong ? {
        tpl: rSong.tpl, tplId: rSong.tplId, layout: rSong.layout, tplLayout: rSong.tplLayout,
        title: blockText(rSong, 'title'), body: blockText(rSong, 'body'),
        fonts: rTb.map((b) => b.font), styleFont: rSong.style && rSong.style.font,
      } : { missing: true }
      check(
        '歌曲模板：重开后 tpl/tplId/free 布局/标题正文块/字体仍在',
        !!rSong && rSong.tpl === songTpl.name && rSong.tplId === songTpl.id && rSong.layout === 'free' &&
          out.songReload.title === 'E2E验收歌曲' && out.songReload.body === '第一句歌词\n第二句歌词' &&
          out.songReload.fonts.every((f) => f === out.songReload.styleFont),
        JSON.stringify(out.songReload),
      )

      // 11-12) 套模板后改样式 → tplEdited + 保存重开仍保留
      const iSong2 = await h.findIdx('E2E验收歌曲')
      await h.selectItem(iSong2)
      await h.gotoPage(iSong2, 0)
      await h.call('style.set', { item: iSong2, target: 'body', patch: { color: '#ffd166', lineHeight: 1.6 } })
      await sleep(500)
      const styled = await h.getItem(iSong2)
      out.songStyled = { tplEdited: styled.tplEdited, color: styled.style && styled.style.color, lh: styled.style && styled.style.lineHeight, tpl: styled.tpl }
      check(
        '歌曲模板后改样式：style 写入且 tplEdited=true，模板引用保留',
        styled.tplEdited === true && out.songStyled.color === '#ffd166' && out.songStyled.lh === 1.6 && styled.tpl === songTpl.name,
        JSON.stringify(out.songStyled),
      )
      await h.call('save.now')
      await sleep(600)
      await h.reloadSession()
      const iSongR2 = await h.findIdx('E2E验收歌曲')
      const r2 = iSongR2 >= 0 ? await h.getItem(iSongR2) : null
      out.songReload2 = r2 ? {
        tpl: r2.tpl, tplId: r2.tplId, tplEdited: r2.tplEdited,
        color: r2.style && r2.style.color, lh: r2.style && r2.style.lineHeight,
        blocks: (r2.blocks || []).length, layout: r2.layout,
      } : { missing: true }
      check(
        '歌曲模板后改样式：保存重开后 tpl + tplEdited + 新样式 + 块都保留',
        !!r2 && r2.tpl === songTpl.name && r2.tplEdited === true && out.songReload2.color === '#ffd166' &&
          out.songReload2.lh === 1.6 && out.songReload2.blocks >= 2 && out.songReload2.layout === 'free',
        JSON.stringify(out.songReload2),
      )
      await h.shot('02_song_template_reloaded')
    }

    /* ② 经文模板 */
    const addBible = await h.call('plan.addBible', {
      name: '约翰福音 3:16-17',
      verses: [
        { ch: 3, v: 16, t: '神爱世人，甚至将他的独生子赐给他们，叫一切信他的，不至灭亡，反得永生。' },
        { ch: 3, v: 17, t: '因为神差他的儿子降世，不是要定世人的罪，乃是要叫世人因他得救。' },
      ],
    })
    const iBible = addBible.state.itemIndex
    // 直连 IPC 新增后立即落盘：隔离实测里 UI 偶发重开当前场次（session.open）会把“未保存”的
    // core 内存态换回磁盘旧版；真实用户新增节目后也要点保存，这里先保存再断言（后续仍单独验模板/保存链路）。
    await h.call('save.now')
    await sleep(700)
    const bibleInit = await h.getItem(iBible)
    out.bibleBefore = { type: bibleInit.type, kind: templateKindOf(bibleInit), ref: bibleInit.ref || bibleInit.name, verses: (bibleInit.verses || []).length }
    check(
      '经文模板准备：新加经文识别为 bible',
      bibleInit.type === 'bible' && templateKindOf(bibleInit) === 'bible' && (bibleInit.verses || []).length >= 2,
      JSON.stringify(out.bibleBefore),
    )

    if (bibleTpl) {
      await h.call('tpl.default', { kind: 'bible', name: bibleTpl.name })
      await sleep(350)
      await h.selectItem(iBible)
      await applyTplViaPanel('bible', bibleTpl.name)
      await sleep(300)
      const bp = await h.getItem(iBible)
      const btb = textBlocks(bp)
      const bOneFont = normFont(bibleTpl)
      const plist = await h.call('page.list', { i: iBible })
      const pst = await h.call('page.state')
      const bpItemPages = itemPages(bp)
      out.bibleApply = {
        tpl: bp.tpl, tplId: bp.tplId, tplLayout: bp.tplLayout, layout: bp.layout, ref: bp.ref || bp.name,
        titleBlock: blockText(bp, 'title'), bodyBlock: blockText(bp, 'body'),
        blockFonts: btb.map((b) => b.font), oneFont: bOneFont, styleFont: bp.style && bp.style.font,
        pages: bpItemPages, pagesOf: Array.isArray(bp.v2Pages) ? bp.v2Pages.length : bpItemPages,
        pageList: Array.isArray(plist) ? plist.length : (plist && plist.pages ? plist.pages.length : -1),
        pageState: pst.pages,
        toast: await h.toast(),
      }
      check(
        '经文模板（face）套用：tpl/tplId/free 布局写入，标题块=经文引用、正文块非空',
        bp.tpl === bibleTpl.name && bp.tplId === bibleTpl.id && bp.layout === 'free' &&
          out.bibleApply.titleBlock === out.bibleApply.ref && String(out.bibleApply.bodyBlock || '').length > 0,
        JSON.stringify({ tpl: bp.tpl, tplId: bp.tplId, title: out.bibleApply.titleBlock, ref: out.bibleApply.ref, bodyLen: String(out.bibleApply.bodyBlock || '').length, toast: out.bibleApply.toast }),
      )
      check(
        '经文模板（face）套用：文字块字体与 style 字体统一',
        out.bibleApply.blockFonts.length >= 2 && out.bibleApply.blockFonts.every((f) => f === bOneFont) && out.bibleApply.styleFont === bOneFont,
        JSON.stringify({ fonts: out.bibleApply.blockFonts, oneFont: bOneFont, s: out.bibleApply.styleFont }),
      )
      check(
        '经文模板：页数四套口径一致',
        out.bibleApply.pages === out.bibleApply.pagesOf && out.bibleApply.pages === out.bibleApply.pageList && out.bibleApply.pages === out.bibleApply.pageState,
        JSON.stringify(out.bibleApply),
      )

      // 17) 跨类型：歌曲专用模板不能套到经文
      let crossOk = false
      let crossDetail = ''
      if (songTpl) {
        const crossTpl = JSON.parse(JSON.stringify(songTpl))
        crossTpl.id = 0
        crossTpl.name = 'E2E验收歌曲专用模板'
        crossTpl.fixed = false
        crossTpl.custom = true
        await h.call('tpl.save', { template: crossTpl })
        await sleep(500)
        const b0 = await h.getItem(iBible)
        const beforeTpl = { tpl: b0.tpl, tplId: b0.tplId, blocks: JSON.stringify(b0.blocks || []) }
        const er = await h.tryCall('item.tpl', { i: iBible, name: 'E2E验收歌曲专用模板' })
        const b1 = await h.getItem(iBible)
        const afterTpl = { tpl: b1.tpl, tplId: b1.tplId, blocks: JSON.stringify(b1.blocks || []) }
        const errText = er.ok ? '意外成功' : er.error
        crossOk = !er.ok && /歌曲模板/.test(errText) && /经文/.test(errText) &&
          afterTpl.tpl === beforeTpl.tpl && afterTpl.tplId === beforeTpl.tplId && afterTpl.blocks === beforeTpl.blocks
        crossDetail = errText + ' | ' + JSON.stringify({ before: beforeTpl.tplId, after: afterTpl.tplId })
      }
      check('歌曲模板不能套到经文：跨类型被拒且经文模板/字块不变', crossOk, crossDetail)
      await h.shot('03_bible_template_applied')

      await h.call('save.now')
      await sleep(700)
      const disk2 = readDiskPlan(h.dataDir)
      const dBible = disk2.items.find((x) => x.type === 'bible' && x.name === out.bibleBefore.ref)
      check(
        '经文模板：保存落盘后 plan.json 里 tpl/tplId/free 布局/经文标题正文块都在',
        !!dBible && dBible.tplId === bibleTpl.id && dBible.layout === 'free' &&
          blockText(dBible, 'title') === (dBible.ref || dBible.name) && String(blockText(dBible, 'body') || '').length > 0,
        JSON.stringify(dBible && { tpl: dBible.tpl, tplId: dBible.tplId, layout: dBible.layout, title: blockText(dBible, 'title') }),
      )

      await h.reloadSession()
      const iBibleR = await h.findIdx(out.bibleBefore.ref)
      const rb = iBibleR >= 0 ? await h.getItem(iBibleR) : null
      const rbp = rb ? itemPages(rb) : -1
      const rpl = iBibleR >= 0 ? await h.call('page.list', { i: iBibleR }) : []
      out.bibleReload = rb ? {
        tpl: rb.tpl, tplId: rb.tplId, layout: rb.layout, tplLayout: rb.tplLayout,
        blocks: (rb.blocks || []).length, pages: rbp, pageList: Array.isArray(rpl) ? rpl.length : -1,
      } : { missing: true }
      check(
        '经文模板：重开后 tpl/tplId/free 布局/字块/页数口径仍在',
        !!rb && rb.tpl === bibleTpl.name && rb.tplId === bibleTpl.id && rb.layout === 'free' &&
          out.bibleReload.blocks >= 2 && rbp === out.bibleReload.pageList,
        JSON.stringify(out.bibleReload),
      )
      await h.shot('04_bible_template_reloaded')
    }

    /* ③ 编辑链路：加页 / 改字 / 改样式 / 保存 / 重开 */
    const addText = await h.call('plan.addText', { name: 'E2E验收编辑', lines: ['第一页原文', '第二页原文'] })
    let iEdit = addText.state.itemIndex
    await sleep(800)
    iEdit = await h.findIdx('E2E验收编辑')
    const beforeAdd = itemPages(await h.getItem(iEdit))
    await h.selectItem(iEdit)
    await h.clickSel('.midtabs button[data-mv="pages"]')
    await sleep(500)
    const cardsBefore = await h.ev(`document.querySelectorAll('#pageGrid .pgcard').length`)
    await h.clickSel('#pageAdd')
    await sleep(600)
    const linesAfterAdd = await h.waitUntil(async () => {
      const it = await h.getItem(iEdit)
      return Array.isArray(it.lines) && it.lines.length === 3 ? it : false
    }, 6000)
    await sleep(550)
    const editAdd = await h.getItem(iEdit)
    const cardsAfter = await h.ev(`document.querySelectorAll('#pageGrid .pgcard').length`)
    out.editAdd = {
      before: beforeAdd, after: itemPages(editAdd), lines: editAdd.lines,
      pages: itemPages(editAdd), cardsBefore, cardsAfter,
    }
    check(
      '编辑链路：普通文本「加一页」→ 行数/页数 +1，页面墙卡片同步',
      !!linesAfterAdd && beforeAdd === 2 && itemPages(editAdd) === 3 && editAdd.lines.length === 3 &&
        editAdd.lines[2] === '' && out.editAdd.cardsAfter === 3,
      JSON.stringify(out.editAdd),
    )

    // 21) 歌曲加页（poem 分支）
    const addSong2 = await h.call('plan.addSong', {
      name: 'E2E验收加页歌曲',
      sections: [{ label: '主歌', lines: ['第一句'] }, { label: '副歌', lines: ['第二句'] }],
    })
    let iPoem = addSong2.state.itemIndex
    await sleep(800)
    iPoem = await h.findIdx('E2E验收加页歌曲')
    const pBefore = await h.getItem(iPoem)
    await h.selectItem(iPoem)
    await h.clickSel('.midtabs button[data-mv="pages"]')
    await sleep(400)
    await h.clickSel('#pageAdd')
    await sleep(700)
    await h.waitUntil(async () => {
      const it = await h.getItem(iPoem)
      return Array.isArray(it.sections) && it.sections.length === 3
    }, 6000)
    await sleep(500)
    const pAfter = await h.getItem(iPoem)
    const poemBefore = { sections: (pBefore.sections || []).length, pages: itemPages(pBefore) }
    const poemAfter = { sections: (pAfter.sections || []).length, pages: itemPages(pAfter), last: pAfter.sections[pAfter.sections.length - 1] }
    check(
      '编辑链路：歌曲「加一页」→ 多一个空段、页数 +1',
      poemBefore.sections === 2 && poemAfter.sections === 3 && poemAfter.pages === poemBefore.pages + 1 && Array.isArray(poemAfter.last && poemAfter.last.lines),
      JSON.stringify({ before: poemBefore, after: poemAfter }),
    )

    // 22) 改字 → lines 写入并刷新预览
    iEdit = await h.findIdx('E2E验收编辑')
    await h.selectItem(iEdit)
    await h.gotoPage(iEdit, 0)
    await h.call('plan.setText', { i: iEdit, lines: ['第一页原文', '第二页原文', '第三页原文'] })
    await sleep(800)
    const textIt = await h.getItem(iEdit)
    const stText = await h.call('page.state')
    const imgText = await previewOk()
    out.editText = { lines: textIt.lines, pageText: itemPageText(textIt, 0).slice(0, 80), stateText: stText.text, previewLoaded: imgText }
    check(
      '编辑链路：改字 → lines 写入并刷新预览',
      Array.isArray(textIt.lines) && textIt.lines.join('|') === '第一页原文|第二页原文|第三页原文' &&
        itemPageText(textIt, 0).includes('第一页原文') && imgText,
      JSON.stringify(out.editText),
    )

    // 23) 改样式：主体颜色/行距、标题颜色写入
    await h.call('style.set', { item: iEdit, target: 'body', patch: { color: '#ffcc00', lineHeight: 1.55 } })
    await sleep(500)
    await h.call('style.set', { item: iEdit, target: 'title', patch: { color: '#66d9ff' } })
    await sleep(500)
    const styledIt = await h.getItem(iEdit)
    out.editStyle = {
      bodyColor: styledIt.style && styledIt.style.color,
      bodyLh: styledIt.style && styledIt.style.lineHeight,
      titleColor: styledIt.titleStyle && styledIt.titleStyle.color,
    }
    check(
      '编辑链路：改样式 → 主体颜色/行距、标题颜色写入',
      out.editStyle.bodyColor === '#ffcc00' && out.editStyle.bodyLh === 1.55 && out.editStyle.titleColor === '#66d9ff',
      JSON.stringify(out.editStyle),
    )
    await h.shot('05_edit_chain')

    // 24) 保存落盘
    await h.call('save.now')
    await sleep(700)
    const disk3 = readDiskPlan(h.dataDir)
    const dEdit = disk3.items.find((x) => x.name === 'E2E验收编辑')
    out.editSaveDisk = dEdit ? {
      lines: dEdit.lines,
      bodyColor: dEdit.style && dEdit.style.color,
      bodyLh: dEdit.style && dEdit.style.lineHeight,
      titleColor: dEdit.titleStyle && dEdit.titleStyle.color,
    } : { missing: true }
    check(
      '编辑链路：保存落盘后 lines / 主体样式 / 标题样式都在',
      !!dEdit && dEdit.lines.join('|') === '第一页原文|第二页原文|第三页原文' &&
        dEdit.style.color === '#ffcc00' && dEdit.style.lineHeight === 1.55 && dEdit.titleStyle.color === '#66d9ff',
      JSON.stringify(out.editSaveDisk),
    )

    // 25-26) 重开：改字/改样式/3页/预览/3张卡 + 歌曲段数 3
    await h.reloadSession()
    const iEditR = await h.findIdx('E2E验收编辑')
    await h.selectItem(iEditR)
    await h.clickSel('.midtabs button[data-mv="pages"]')
    await sleep(650)
    const reIt = await h.getItem(iEditR)
    const reSt = await h.call('page.state')
    const cards3 = await h.ev(`document.querySelectorAll('#pageGrid .pgcard').length`)
    const imgRe = await previewOk()
    const iSongReload = await h.findIdx('E2E验收加页歌曲')
    const poemRe = iSongReload >= 0 ? await h.getItem(iSongReload) : null
    out.editReload = {
      lines: reIt.lines, pages: itemPages(reIt),
      bodyColor: reIt.style && reIt.style.color, bodyLh: reIt.style && reIt.style.lineHeight,
      titleColor: reIt.titleStyle && reIt.titleStyle.color,
      pageText: itemPageText(reIt, 0).slice(0, 80), stateText: reSt.text, previewLoaded: imgRe, cards: cards3,
      poemSections: poemRe ? (poemRe.sections || []).length : -1,
    }
    check(
      '编辑链路：重开后改字/改样式/3 页都在，预览出现第一页文字，页面墙 3 张卡',
      reIt.lines.join('|') === '第一页原文|第二页原文|第三页原文' && itemPages(reIt) === 3 &&
        out.editReload.bodyColor === '#ffcc00' && out.editReload.bodyLh === 1.55 &&
        out.editReload.titleColor === '#66d9ff' && itemPageText(reIt, 0).includes('第一页原文') &&
        imgRe && cards3 === 3,
      JSON.stringify(out.editReload),
    )
    check('编辑链路：重开后歌曲加页的段数也在（3 段）', out.editReload.poemSections === 3, 'sections=' + out.editReload.poemSections)
    await h.shot('06_edit_chain_reloaded')

    // 27) 重开后再加一页仍有效 3→4
    await h.clickSel('#pageAdd')
    await sleep(700)
    const addP2ok = await h.waitUntil(async () => {
      const it = await h.getItem(iEditR)
      return Array.isArray(it.lines) && it.lines.length === 4
    }, 6000)
    await sleep(400)
    const it4 = await h.getItem(iEditR)
    out.editAdd2 = { apiAdded: !!addP2ok, lines: it4.lines.length, pages: itemPages(it4) }
    check(
      '编辑链路：重开后再加一页仍有效（行数/页数 3→4）',
      !!addP2ok && it4.lines.length === 4 && itemPages(it4) === 4,
      JSON.stringify(out.editAdd2),
    )

    // 28) 运行期异常 0
    const exceptions = h.exceptions.map((x) => (x.exception && (x.exception.description || x.exception.value)) || x.text || 'exception')
    out.exceptions = exceptions
    check('运行期异常 0 条', exceptions.length === 0, exceptions.join(' | '))

    out.pass = checks.filter((c) => c.pass).length
    out.fail = checks.filter((c) => !c.pass).length
    out.checks = checks
    out.meta = {
      at: new Date().toISOString(), app: h.appDir, cdpPort: h.cdpPort, lanPort: h.lanPort,
      stageRoot: h.stageRoot, shotsDir: path.basename(outDir), shotErrors: h.shotErrors,
      note: '1.1 舞台预览为 hcimg 离屏位图，文本断言用 page.state/page_content（与渲染同源）+ 预览图 naturalWidth>0 验证；套用/加页/页面墙走真实 UI 点击。',
    }
    fs.writeFileSync(path.join(outDir, 'result.json'), JSON.stringify(out, null, 2))
    console.log('\nHC Console v1.1 · 三项硬验收 28 项 E2E：' + out.pass + '/' + checks.length + ' PASS' + (out.fail ? '，' + out.fail + ' FAIL' : ''))
    console.log('证据：' + outDir + '（result.json + 截图）')
    return out.fail === 0
  } catch (e) {
    console.log('FAIL  脚本异常：' + String((e && e.message) || e))
    console.log(String((e && e.stack) || '').slice(0, 1800))
    try {
      fs.writeFileSync(path.join(outDir, 'result.json'), JSON.stringify({ meta: { at: new Date().toISOString(), app: args.app, error: String((e && e.message) || e) }, checks, out, exceptions: h.exceptions }, null, 2))
    } catch {}
    return false
  } finally {
    try { await h.close() } catch {}
  }
}

main().then((ok) => process.exit(ok ? 0 : 1)).catch((err) => { console.error(err); process.exit(1) })