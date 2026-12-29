#!/usr/bin/env node
// HC 投影控制台 v1.1 · 6.3「数据一致性」30 项 E2E
// 运行：node tests/e2e/plan-consistency.js（或 .mjs） [--app <dist目录>] [--out <结果目录>]
// 与 6.3 tools/e2e-plan-consistency.js 同口径：启动清理 → 模板严格 song/bible →
// 普通文本各入口被拒 → 经文模板/跨类型 → 删页/提词器同步 → 加页 → 脏数据 save.now 清理 → 重开仍在。
// 1.1 无 window.__API/PLAN/TPLS：状态走 core IPC（与前端同一套 hc-core-svc 命令），
// 提示/模板面板拦截走真实 CDP 点击；tpl.save 的「普通文本被拒」由模板面板入口验证（1.1 前端在此拦截）。
import fs from 'node:fs'
import path from 'node:path'
import {
  PROJ, parseArgs, startHarness, makeReporter, templateKindOf, itemPages, sleep,
} from './lib/isolated.mjs'

const args = parseArgs()
const outDir = args.out || path.join(PROJ, 'logs', 'e2e-friendly', 'plan-consistency')
fs.mkdirSync(outDir, { recursive: true })
const { checks, check } = makeReporter()
const out = {}

const readDisk = (h) => JSON.parse(fs.readFileSync(path.join(h.dataDir, 'plan.json'), 'utf8'))
const readPrompter = (h) => {
  const f = path.join(h.dataDir, 'prompter-state.json')
  return fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, 'utf8')) : null
}
const tplCount = async (h) => (await h.call('tpl.list')).length
// 直连 IPC 改完就保存（save.now = save_now + session_save）：避免 UI 在 PlanChanged 后偶发重开
// 当前场次（session.open）把尚未保存的 core 内存态换回磁盘旧版——真实用户改完也要保存。
const commit = async (h) => { await h.call('save.now'); await sleep(250) }
const badResidues = (items) => items.filter((it) => templateKindOf(it) === null &&
  (('tpl' in it) || ('tplId' in it) || ('tplLayout' in it) || ('tplAt' in it) || ('tplCustom' in it) || ('tplEdited' in it)))

async function main() {
  const h = await startHarness({ tag: 'plan-consistency', app: args.app, outDir })
  try {
    await sleep(600)

    /* 1) 启动即同步：真实节目单里普通文本/媒体模板残留被清掉；歌曲/经文原有模板保留 */
    let plan = await h.snapshot()
    const boot = {
      total: plan.items.length,
      hasPageState: !!(await h.call('page.state')),
      songs: plan.items.filter((it) => templateKindOf(it) === 'song').length,
      bibles: plan.items.filter((it) => templateKindOf(it) === 'bible').length,
      bad: badResidues(plan.items).map((x) => x.name),
      songWithTpl: plan.items.filter((it) => templateKindOf(it) === 'song' && (it.tpl || it.tplId)).length,
      tplCount: (await h.call('tpl.list')).length,
    }
    out.boot = boot
    check(
      '启动完成且节目单/派生接口已加载（1.1 对应 planSync/planPure）',
      boot.total > 0 && boot.hasPageState && boot.tplCount > 0,
      JSON.stringify(boot),
    )
    check('启动即清掉普通文本/媒体上的模板残留（0 条误挂）', boot.bad.length === 0, 'bad=' + boot.bad.join(','))
    check('歌曲/经文原有模板引用仍保留', boot.songs > 0 && boot.songWithTpl > 0, `songs=${boot.songs} withTpl=${boot.songWithTpl} bibles=${boot.bibles}`)

    await h.enterEditor()
    await sleep(500)

    /* 2) 造测试数据：歌曲文本页（仍算 song）、歌曲模板保存、第二首歌套模板换背景 */
    const addSongText = await h.call('plan.addText', {
      name: 'E2E测试歌',
      lines: ['E2E测试歌', '第一句歌词', '第二句歌词', '第三句歌词', '第四句歌词'],
    })
    const iSong = addSongText.state.itemIndex
    await commit(h)
    await sleep(600)
    const songTextItem = await h.getItem(iSong)
    check('歌曲文本页（首行=歌名+四句短歌词）识别为 song', templateKindOf(songTextItem) === 'song', String(templateKindOf(songTextItem)))

    // 模板背景：先给当前歌设 bg，再按 1.1 模板对象口径保存（等价 6.3 tpl.save 取样）
    await h.call('item.setBg', { index: iSong, bg: 'D:/e2e/newbg.jpg' })
    await commit(h)
    await sleep(300)
    let tpls0 = await h.call('tpl.list')
    const baseSongTpl = tpls0.find((t) => t.kind === 'song')
    if (!baseSongTpl) throw new Error('模板库没有歌曲模板，无法构造 1.1 tpl.save 对象')
    const newSongTpl = JSON.parse(JSON.stringify(baseSongTpl))
    newSongTpl.id = 0
    newSongTpl.name = 'E2E歌曲模板'
    newSongTpl.kind = 'song'
    newSongTpl.bg = 'D:/e2e/newbg.jpg'
    newSongTpl.fixed = false
    newSongTpl.custom = true
    newSongTpl.at = Date.now()
    delete newSongTpl.face
    await h.call('tpl.save', { template: newSongTpl })
    await sleep(600)
    tpls0 = await h.call('tpl.list')
    const tplSongSaved = tpls0.find((t) => t.kind === 'song' && t.name === 'E2E歌曲模板')
    check(
      '歌曲模板保存成功（自带模板背景 D:/e2e/newbg.jpg）',
      !!tplSongSaved && tplSongSaved.kind === 'song' && tplSongSaved.name === 'E2E歌曲模板' && tplSongSaved.id > 0 && tplSongSaved.bg === 'D:/e2e/newbg.jpg',
      JSON.stringify(tplSongSaved && { id: tplSongSaved.id, name: tplSongSaved.name, bg: tplSongSaved.bg }),
    )

    const addSong2 = await h.call('plan.addText', {
      name: 'E2E听歌',
      lines: ['E2E听歌', '第一段歌词', '第二段歌词', '第三段歌词', '第四段歌词'],
    })
    const iSong2 = addSong2.state.itemIndex
    await commit(h)
    await sleep(600)
    // 把第二首歌的背景改成旧视频/旧封面，套模板后应换成模板背景且 bgThumb 同步
    let dirtyPlan = await h.snapshot()
    {
      const it = dirtyPlan.items.find((x) => x.name === 'E2E听歌')
      it.bg = 'D:/old/old.mp4'
      it.bgThumb = 'D:/old/stale.jpg'
      delete it.bgCustom
    }
    await h.call('plan.replace', { plan: dirtyPlan })
    await commit(h)
    await sleep(600)
    await h.call('item.tpl', { i: iSong2, name: 'E2E歌曲模板' })
    await commit(h)
    await sleep(600)
    const song2 = await h.getItem(iSong2)
    out.songApply = { tpl: song2.tpl, tplId: song2.tplId, bg: song2.bg, bgThumb: song2.bgThumb }
    check(
      '歌曲模板仍能套到歌曲：tpl/tplId 写入',
      song2.tpl === 'E2E歌曲模板' && song2.tplId === tplSongSaved.id,
      JSON.stringify({ tpl: song2.tpl, tplId: song2.tplId }),
    )
    check(
      '套模板换背景后 bgThumb 同步为新背景封面（不残留旧封面）',
      song2.bg === 'D:/e2e/newbg.jpg' && song2.bgThumb === 'D:/e2e/newbg.jpg',
      `${song2.bg} / ${song2.bgThumb}`,
    )

    /* 3) 普通文本：模板入口全部被拒，样式/身份不变 */
    const addText = await h.call('plan.addText', {
      name: 'E2E普通通知',
      lines: ['第一行通知', '第二行通知', '第三行通知'],
    })
    const iText = addText.state.itemIndex
    await commit(h)
    await sleep(600)
    const textBeforeItem = await h.getItem(iText)
    const textBefore = {
      kind: templateKindOf(textBeforeItem),
      style: JSON.stringify(textBeforeItem.style ?? null),
      title: JSON.stringify(textBeforeItem.titleStyle ?? null),
      hasTpl: 'tpl' in textBeforeItem,
    }
    check('普通文本识别为 null（无模板类别）且无模板字段', textBefore.kind === null && textBefore.hasTpl === false, JSON.stringify(textBefore))

    const erTextTpl = await h.tryCall('item.tpl', { i: iText, name: 'E2E歌曲模板' })
    const errTextTpl = erTextTpl.ok ? '意外成功' : erTextTpl.error
    check('普通文本 item.tpl 被拒：提示只用于歌曲和经文', /普通文本\/媒体/.test(errTextTpl), errTextTpl)

    // 1.1 对应 6.3 tpl.save 的普通文本入口：模板面板「以当前页新建模板」必须被前端拦截且模板数不变
    await h.selectItem(iText)
    const tplsBefore = await tplCount(h)
    await h.openTplPanel()
    await h.setInputValue('#tplName', '不该存成模板')
    await sleep(200)
    await h.clickSel('#tplNew')
    await sleep(600)
    const toastTextSave = await h.toast()
    await h.closeTplPanel()
    const tplsAfter = await tplCount(h)
    await sleep(300)
    check(
      '普通文本 tpl.save 被拒且模板数量不变（1.1 模板面板 #tplNew 入口拦截）',
      /普通文本\/媒体/.test(toastTextSave) && tplsAfter === tplsBefore,
      `toast=${toastTextSave} | count ${tplsBefore}->${tplsAfter}`,
    )

    await h.call('tpl.default', { kind: 'song', name: 'E2E歌曲模板' })
    await sleep(300)
    const expectSongTargets = (await h.snapshot()).items.filter((it) => templateKindOf(it) === 'song').length
    await h.call('tpl.applyAll', { kind: 'song' })
    await commit(h)
    await sleep(900)
    const planAfterApplyAll = await h.snapshot()
    const songTargets = planAfterApplyAll.items.filter((it) => templateKindOf(it) === 'song')
    const songApplied = songTargets.filter((it) => it.tpl === 'E2E歌曲模板').length
    const textAfterApplyAll = planAfterApplyAll.items.find((it) => it.name === 'E2E普通通知')
    check(
      'tpl.applyAll(song) 只覆盖 song 类节目（普通文本不算在内）',
      songApplied === expectSongTargets && expectSongTargets >= 2,
      `applied=${songApplied} expect=${expectSongTargets}`,
    )
    check(
      'tpl.applyAll(song) 后普通文本样式与模板字段均未变',
      JSON.stringify(textAfterApplyAll.style ?? null) === textBefore.style &&
        JSON.stringify(textAfterApplyAll.titleStyle ?? null) === textBefore.title &&
        !('tpl' in textAfterApplyAll),
      JSON.stringify({ hasTpl: 'tpl' in textAfterApplyAll }),
    )

    // 2026-12-28：右栏「套用当前」已移入模板库面板；普通文本下点歌曲模板行应被拒并提示
    await h.selectItem(iText)
    const uiBeforeStyle = JSON.stringify((await h.getItem(iText)).style ?? null)
    await h.openTplPanel()
    await sleep(350)
    await h.ev(`(()=>{const b=document.querySelector('#tplTabs button[data-k="song"]');if(b)b.click();return true})()`)
    await sleep(350)
    await h.ev(`(()=>{const r=document.querySelector('#tplList .tprow');if(r)r.click();return !!r})()`)
    await sleep(500)
    const uiToast = await h.toast()
    await h.closeTplPanel()
    const uiTextAfter = await h.getItem(iText)
    out.uiBlock = { toastTxt: uiToast, styledSame: JSON.stringify(uiTextAfter.style ?? null) === uiBeforeStyle, hasTpl: 'tpl' in uiTextAfter }
    check(
      'UI applyTpl 在普通文本上被拒并给出提示，样式不变',
      /普通文本\/媒体/.test(uiToast) && out.uiBlock.styledSame === true && out.uiBlock.hasTpl === false,
      JSON.stringify(out.uiBlock),
    )
    await h.shot('02_plain_text_blocked')

    /* 4) 经文：经文模板仍可套；歌曲模板不能套到经文 */
    const addBible = await h.call('plan.addBible', {
      name: 'E2E经文测试',
      verses: [
        { ch: 3, v: 16, t: '神爱世人，甚至将他的独生子赐给他们，叫一切信他的，不至灭亡，反得永生。' },
        { ch: 3, v: 17, t: '因为神差他的儿子降世，不是要定世人的罪，乃是要叫世人因他得救。' },
      ],
    })
    const iBible = addBible.state.itemIndex
    await commit(h)
    await sleep(600)
    const bibleItem = await h.getItem(iBible)
    check('经文识别为 bible', templateKindOf(bibleItem) === 'bible', String(templateKindOf(bibleItem)))

    // 1.1 经文模板对象：克隆模板库带 face 的经文模板，改名保存（保留 face，套用后仍是整页自由版式）
    tpls0 = await h.call('tpl.list')
    const baseBibleTpl = tpls0.find((t) => t.kind === 'bible' && t.face && t.face.blocks && t.face.blocks.length) || tpls0.find((t) => t.kind === 'bible')
    if (!baseBibleTpl) throw new Error('模板库没有经文模板')
    const newBibleTpl = JSON.parse(JSON.stringify(baseBibleTpl))
    newBibleTpl.id = 0
    newBibleTpl.name = 'E2E经文模板'
    newBibleTpl.kind = 'bible'
    newBibleTpl.fixed = false
    newBibleTpl.custom = true
    newBibleTpl.at = Date.now()
    await h.call('tpl.save', { template: newBibleTpl })
    await sleep(600)
    tpls0 = await h.call('tpl.list')
    const tplBibleSaved = tpls0.find((t) => t.kind === 'bible' && t.name === 'E2E经文模板')
    await h.call('item.tpl', { i: iBible, name: 'E2E经文模板' })
    await commit(h)
    await h.call('page.goto', { i: iBible, page: 0 })
    await sleep(600)
    const bibleAfter = await h.getItem(iBible)
    const bPages = await h.call('page.list', { i: iBible })
    const bState = await h.call('page.state')
    out.bibleApply = {
      tpl: bibleAfter.tpl, tplId: bibleAfter.tplId,
      pages: itemPages(bibleAfter),
      pageList: Array.isArray(bPages) ? bPages.length : -1,
      pageState: bState.pages,
      pagesOf: Array.isArray(bibleAfter.v2Pages) ? bibleAfter.v2Pages.length : itemPages(bibleAfter),
    }
    check(
      '经文模板仍能套到经文并写入 tpl/tplId',
      !!tplBibleSaved && bibleAfter.tpl === 'E2E经文模板' && bibleAfter.tplId === tplBibleSaved.id,
      JSON.stringify({ tpl: bibleAfter.tpl, id: bibleAfter.tplId }),
    )
    check(
      '经文页数多套口径一致（item / page.list / page.state）',
      out.bibleApply.pages === out.bibleApply.pageList && out.bibleApply.pages === out.bibleApply.pageState && out.bibleApply.pages === out.bibleApply.pagesOf,
      JSON.stringify(out.bibleApply),
    )
    const erCross = await h.tryCall('item.tpl', { i: iBible, name: 'E2E歌曲模板' })
    const errCross = erCross.ok ? '意外成功' : erCross.error
    check('歌曲模板不能套到经文（跨类型被拒）', !erCross.ok && /歌曲模板/.test(errCross) && /经文/.test(errCross), errCross)

    await h.call('tpl.default', { kind: 'bible', name: 'E2E经文模板' })
    await sleep(300)
    const bibleTargets = (await h.snapshot()).items.filter((it) => templateKindOf(it) === 'bible').length
    await h.call('tpl.applyAll', { kind: 'bible' })
    await commit(h)
    await sleep(900)
    const planAfterBibleAll = await h.snapshot()
    const bibleApplied = planAfterBibleAll.items.filter((it) => templateKindOf(it) === 'bible' && it.tpl === 'E2E经文模板').length
    const songNotBible = planAfterBibleAll.items.filter((it) => templateKindOf(it) === 'song' && it.tpl !== 'E2E经文模板').length
    check(
      'tpl.applyAll(bible) 只覆盖 bible 类',
      bibleApplied === bibleTargets && bibleTargets >= 1 && songNotBible > 0,
      `applied=${bibleApplied} expect=${bibleTargets} songNotBible=${songNotBible}`,
    )

    /* 5) 分页/缩略图同步：3 页普通文本挂逐页背景 → 删第 3 页 → 数组/页面墙/提词器同步 */
    const addP = await h.call('plan.addText', { name: 'E2E分页测试', lines: ['第一页', '第二页', '第三页'] })
    const iP = addP.state.itemIndex
    await commit(h)
    await sleep(600)
    await h.call('page.goto', { i: iP, page: 0 })
    for (let p = 0; p < 3; p++) {
      await h.call('page.bg', { i: iP, page: p, path: `D:/e2e/page-bg${p}.jpg` })
      await sleep(180)
    }
    await h.selectItem(iP)
    await h.clickSel('.midtabs button[data-mv="pages"]')
    await sleep(650)
    const pItemBefore = await h.getItem(iP)
    const cardsBefore = await h.ev(`document.querySelectorAll('#pageGrid .pgcard').length`)
    out.beforeDel = {
      pages: itemPages(pItemBefore), lines: (pItemBefore.lines || []).length,
      bgs: pItemBefore.pageBgs, thumbs: pItemBefore.pageBgThumbs, thumbArr: (pItemBefore.pageBgThumbs || []).length,
      cards: cardsBefore,
    }
    check(
      '3 页文本逐页背景/缩略图/页面墙卡片都是 3',
      out.beforeDel.pages === 3 && out.beforeDel.lines === 3 &&
        Array.isArray(pItemBefore.pageBgs) && pItemBefore.pageBgs.length === 3 &&
        (pItemBefore.pageBgThumbs || []).length === 3 && cardsBefore === 3 &&
        pItemBefore.pageBgs[2] === 'D:/e2e/page-bg2.jpg' && pItemBefore.pageBgThumbs[0] === 'D:/e2e/page-bg0.jpg',
      JSON.stringify(out.beforeDel),
    )

    // 翻到第 3 页再删（与 6.3 deletePageCards 删末页后把当前页夹到第 2 页同口径）
    await h.call('page.goto', { i: iP, page: 2 })
    await sleep(350)
    await h.call('page.delete', { item: iP, pages: [2] })
    await commit(h)
    await sleep(900)
    const pItemAfter = await h.getItem(iP)
    const cardsAfter = await h.ev(`document.querySelectorAll('#pageGrid .pgcard').length`)
    out.afterDel = {
      pages: itemPages(pItemAfter), lines: (pItemAfter.lines || []).length,
      pageBgs: pItemAfter.pageBgs || [], thumbs: pItemAfter.pageBgThumbs || [],
      thumbArr: (pItemAfter.pageBgThumbs || []).length,
      pageTextBlocks: Array.isArray(pItemAfter.pageTextBlocks) ? pItemAfter.pageTextBlocks.length : -1,
      cards: cardsAfter,
    }
    check(
      '删第 3 页后页数与 lines 同步为 2',
      out.afterDel.pages === 2 && out.afterDel.lines === 2,
      JSON.stringify(out.afterDel),
    )
    check(
      '删页后逐页背景/缩略图截到 2 且不指向已删页；页面墙剩 2 张卡',
      out.afterDel.pageBgs.length === 2 && out.afterDel.thumbArr <= 2 &&
        out.afterDel.pageBgs[1] === 'D:/e2e/page-bg1.jpg' &&
        out.afterDel.thumbs[1] === 'D:/e2e/page-bg1.jpg' && out.afterDel.cards === 2,
      JSON.stringify({ bgs: out.afterDel.pageBgs, thumbs: out.afterDel.thumbs, cards: out.afterDel.cards }),
    )
    await sleep(600)
    out.prompter = readPrompter(h)
    check(
      '提词器推送状态同步删页：pageTotal=2 / pageIndex=1 / 当前文字是第二页',
      !!out.prompter && out.prompter.pageTotal === 2 && out.prompter.pageIndex === 1 &&
        String(out.prompter.currentText || '').includes('第二页'),
      JSON.stringify(out.prompter && { pageTotal: out.prompter.pageTotal, pageIndex: out.prompter.pageIndex, currentText: out.prompter.currentText }),
    )
    await h.shot('01_pages_synced')

    // 23) 重开？这里按 6.3 顺序：先加一页后页数同步为 3
    await h.selectItem(iP)
    await h.clickSel('.midtabs button[data-mv="pages"]')
    await sleep(400)
    await h.clickSel('#pageAdd')
    await sleep(700)
    const afterAdd = await h.getItem(iP)
    out.afterAdd = { pages: itemPages(afterAdd), lines: (afterAdd.lines || []).length }
    check(
      '加一页后页数同步为 3',
      out.afterAdd.pages === 3 && out.afterAdd.lines === 3,
      JSON.stringify(out.afterAdd),
    )

    /* 6) 脏数据 save.now 落盘 → 读隔离 data/plan.json 验证 sync 清理 */
    await h.call('plan.setText', { i: iP, lines: ['改后第一页', '改后第二页', '改后第三页'] })
    await commit(h)
    await sleep(600)
    dirtyPlan = await h.snapshot()
    {
      const it = dirtyPlan.items.find((x) => x.name === 'E2E分页测试')
      it.pageBgs = ['D:/e2e/page-bg0.jpg', 'D:/e2e/page-bg1.jpg', 'D:/e2e/page-bg2.jpg', 'STALE1', 'STALE2']
      it.pageBgThumbs = ['T0', 'T1', 'T2', 'STALE_T1', 'STALE_T2']
      it.pageThumbs = ['a', 'b', 'c', 'd', 'e']
      it.pageColors = ['', '', '', '', '']
      it.tpl = 'E2E歌曲模板'
      it.tplId = tplSongSaved.id
      it.tplLayout = true
    }
    await h.call('plan.replace', { plan: dirtyPlan })
    await sleep(900)
    // 1.1 的 plan.replace 只写 plan.json（内部 save_now），不会写 sessions/<id>.json；
    // reloadSession 走 session.open 读的是场次文件，所以这里再走一次保存（save.now = save_now + session_save），
    // 等价 6.3 重开前保存场次文件的口径。
    await h.call('save.now')
    await sleep(500)
    out.disk = readDisk(h)
    const diskP = out.disk.items.find((x) => x.name === 'E2E分页测试')
    const diskText = out.disk.items.find((x) => x.name === 'E2E普通通知')
    const diskSong = out.disk.items.find((x) => x.name === 'E2E听歌')
    const diskBible = out.disk.items.find((x) => x.type === 'bible' && x.tpl === 'E2E经文模板') || out.disk.items.find((x) => x.type === 'bible')
    check(
      '落盘文件：分页测试逐页数组已截到 3（STALE 尾巴被 sync 清掉），文字为改后版本',
      !!diskP && Array.isArray(diskP.pageBgs) && diskP.pageBgs.length === 3 &&
        diskP.pageBgs.every((x) => String(x).indexOf('STALE') < 0) &&
        Array.isArray(diskP.pageBgThumbs) && diskP.pageBgThumbs.length === 3 &&
        Array.isArray(diskP.pageThumbs) && diskP.pageThumbs.length === 3 &&
        diskP.lines.join('|') === '改后第一页|改后第二页|改后第三页',
      JSON.stringify(diskP && { bgs: diskP.pageBgs, thumbs: diskP.pageBgThumbs, pt: diskP.pageThumbs, lines: diskP.lines }),
    )
    check(
      '落盘文件：普通文本后加的模板残留被 sync 清掉',
      !!diskText && !('tpl' in diskText) && !('tplId' in diskText) && !('tplLayout' in diskText),
      JSON.stringify(diskText && { tpl: diskText.tpl, tplId: diskText.tplId, tplLayout: diskText.tplLayout }),
    )
    check(
      '落盘文件：歌曲/经文的合法模板引用保留',
      !!diskSong && diskSong.tpl === 'E2E歌曲模板' && diskSong.tplId === tplSongSaved.id &&
        !!diskBible && diskBible.tpl === 'E2E经文模板' && diskBible.tplId === tplBibleSaved.id,
      JSON.stringify({ song: diskSong && diskSong.tpl, songId: diskSong && diskSong.tplId, bible: diskBible && diskBible.tpl, bibleId: diskBible && diskBible.tplId }),
    )

    /* 7) 重开：编辑保存的内容/模板/派生数组仍在 */
    await h.reloadSession()
    const afterPlan = await h.snapshot()
    const pRel = afterPlan.items.find((x) => x.name === 'E2E分页测试')
    const txRel = afterPlan.items.find((x) => x.name === 'E2E普通通知')
    const sgRel = afterPlan.items.find((x) => x.name === 'E2E听歌')
    const bbRel = afterPlan.items.find((x) => x.type === 'bible' && x.tpl === 'E2E经文模板') || afterPlan.items.find((x) => x.type === 'bible')
    const tplNamesRel = (await h.call('tpl.list')).map((t) => t.kind + ':' + t.name).filter((s) => s.includes('E2E'))
    out.afterReload = {
      hasP: !!pRel,
      lines: pRel ? pRel.lines.join('|') : '',
      pages: pRel ? itemPages(pRel) : 0,
      ptb: pRel && Array.isArray(pRel.pageThumbs) ? pRel.pageThumbs.length : -1,
      bgs: pRel && Array.isArray(pRel.pageBgs) ? pRel.pageBgs.length : -1,
      textHasTpl: !!(txRel && ('tpl' in txRel || 'tplId' in txRel || 'tplLayout' in txRel)),
      songTpl: sgRel ? sgRel.tpl : '',
      songTplId: sgRel ? sgRel.tplId : -1,
      bibleTpl: bbRel ? bbRel.tpl : '',
      bibleTplId: bbRel ? bbRel.tplId : -1,
      tpls: tplNamesRel,
      badResidue: badResidues(afterPlan.items).length,
    }
    check(
      '重载后编辑保存的分页文本还在（改后 3 页）且页数一致',
      out.afterReload.hasP && out.afterReload.lines === '改后第一页|改后第二页|改后第三页' && out.afterReload.pages === 3,
      JSON.stringify({ lines: out.afterReload.lines, pages: out.afterReload.pages }),
    )
    check(
      '重载后派生数组长度一致（pageThumbs / pageBgs = 3），普通文本无残留',
      out.afterReload.ptb === 3 && out.afterReload.bgs === 3 && out.afterReload.textHasTpl === false && out.afterReload.badResidue === 0,
      JSON.stringify({ ptb: out.afterReload.ptb, bgs: out.afterReload.bgs, textHasTpl: out.afterReload.textHasTpl, bad: out.afterReload.badResidue }),
    )
    check(
      '重载后模板与歌曲/经文引用仍在（模板保存重开）',
      out.afterReload.songTpl === 'E2E歌曲模板' && out.afterReload.songTplId === tplSongSaved.id &&
        out.afterReload.bibleTpl === 'E2E经文模板' && out.afterReload.bibleTplId === tplBibleSaved.id &&
        tplNamesRel.length >= 2,
      JSON.stringify({ song: out.afterReload.songTpl, bible: out.afterReload.bibleTpl, tpls: tplNamesRel }),
    )

    /* 8) 收尾 */
    const exceptions = h.exceptions.map((x) => (x.exception && (x.exception.description || x.exception.value)) || x.text || 'exception')
    out.exceptions = exceptions
    check('运行期异常 0 条', exceptions.length === 0, exceptions.join(' | '))

    out.pass = checks.filter((c) => c.pass).length
    out.fail = checks.filter((c) => !c.pass).length
    out.checks = checks
    out.meta = {
      at: new Date().toISOString(), app: h.appDir, cdpPort: h.cdpPort, lanPort: h.lanPort,
      stageRoot: h.stageRoot, shotsDir: path.basename(outDir), shotErrors: h.shotErrors,
      note: '1.1 无 window.__API/PLAN/TPLS：写读走 core IPC（hc-core-svc 同套命令），UI 拦截走真实 CDP 点击；tpl.save 普通文本被拒由模板面板 #tplNew 入口验证。',
    }
    fs.writeFileSync(path.join(outDir, 'result.json'), JSON.stringify(out, null, 2))
    console.log('\nHC Console v1.1 · 数据一致性 30 项 E2E：' + out.pass + '/' + checks.length + ' PASS' + (out.fail ? '，' + out.fail + ' FAIL' : ''))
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