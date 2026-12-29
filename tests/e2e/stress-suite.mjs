#!/usr/bin/env node
// HC投影控制台 v1.1 优化版综合压力/稳定性测试（隐藏桌面运行；隔离数据，不碰正式数据）
// 覆盖：页面墙滚动、21 节目切换风暴、翻页风暴、独立/背景视频播放与快切、编辑台快速输入(含 IME composition)、
//       字号调整/插入文字块/落盘校验、纯图片页“当前文字”禁用、长循环稳定性与进程内存采样。
// 用法（隐藏桌面 runner）：node tests/e2e/stress-suite.mjs --app <dist目录> --data <data目录> --out <输出目录>
import fs from 'node:fs'
import path from 'node:path'
import cp from 'node:child_process'
import { startHarness, sleep, PROJ } from './lib/isolated.mjs'

function parse(argv) {
  const o = { app: process.env.HC_TEST_APP || path.join(PROJ, 'dist', 'HC教会投影控制台V1.0'), data: process.env.HC_TEST_DATA || path.join(PROJ, 'data'), out: path.join(PROJ, 'logs', 'stress-suite') }
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--app' && argv[i + 1]) o.app = argv[++i]
    else if (argv[i] === '--data' && argv[i + 1]) o.data = argv[++i]
    else if (argv[i] === '--out' && argv[i + 1]) o.out = argv[++i]
  }
  return o
}
const args = parse(process.argv.slice(2))
const OUT = args.out
fs.mkdirSync(OUT, { recursive: true })
const TRACE = path.join(OUT, 'trace.log')
fs.writeFileSync(TRACE, '')
const trace = (s) => { try { fs.appendFileSync(TRACE, new Date().toISOString() + ' ' + s + '\n') } catch {} }
process.on('uncaughtException', (e) => trace('uncaught ' + (e && e.stack || e)))
process.on('unhandledRejection', (e) => trace('unhandled ' + (e && e.stack || e)))
const now = () => Date.now()
const j = async (fn, ...a) => await h.ev(`(${fn})(${a.map((x) => JSON.stringify(x)).join(',')})`)

// ---------- 进程内存采样（500ms） ----------
function startSampler(rootPid, marker) {
  const ps = `while($true){ $p = Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^(HC投影控制台\\.exe|hc-.*\\.exe|msedgewebview2\\.exe)$' } | Select-Object ProcessId,ParentProcessId,Name,WorkingSetSize,PrivatePageCount,CommandLine; $p | ConvertTo-Json -Compress -Depth 2; Start-Sleep -Milliseconds 500 }`
  const child = cp.spawn('powershell.exe', ['-NoProfile', '-Command', ps], { stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true })
  const snaps = []; let buf = ''
  child.stdout.on('data', (d) => {
    buf += d.toString('utf8'); let i
    while ((i = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, i).trim(); buf = buf.slice(i + 1)
      if (!line.startsWith('[') && !line.startsWith('{')) continue
      try {
        let arr = JSON.parse(line); if (!Array.isArray(arr)) arr = [arr]
        const byParent = new Map()
        for (const p of arr) { const k = Number(p.ParentProcessId || 0); if (!byParent.has(k)) byParent.set(k, []); byParent.get(k).push(p) }
        const out = []; const seen = new Set()
        const walk = (pid) => { for (const k of byParent.get(pid) || []) { if (seen.has(k.ProcessId)) continue; seen.add(k.ProcessId); out.push(k); walk(k.ProcessId) } }
        const root = arr.find((p) => Number(p.ProcessId) === Number(rootPid))
        if (root) { seen.add(root.ProcessId); out.push(root) }
        walk(Number(rootPid))
        for (const p of arr) if (!seen.has(p.ProcessId) && String(p.CommandLine || '').toLowerCase().includes(marker.toLowerCase())) { seen.add(p.ProcessId); out.push(p) }
        let rss = 0, priv = 0; for (const p of out) { rss += Number(p.WorkingSetSize || 0); priv += Number(p.PrivatePageCount || 0) }
        snaps.push({ t: now(), rssMB: +(rss / 1048576).toFixed(1), privMB: +(priv / 1048576).toFixed(1), count: out.length })
      } catch {}
    }
  })
  return { snaps, stop: () => { try { cp.spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore', windowsHide: true }) } catch {} } }
}
function detailProcs(rootPid, marker) {
  const r = cp.spawnSync('powershell.exe', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^(HC投影控制台\\.exe|hc-.*\\.exe|msedgewebview2\\.exe)$' } | Select-Object ProcessId,ParentProcessId,Name,WorkingSetSize,PrivatePageCount,CommandLine | ConvertTo-Json -Compress -Depth 2`], { encoding: 'utf8', windowsHide: true, timeout: 15000 })
  let arr = JSON.parse((r.stdout || '').trim() || '[]'); if (!Array.isArray(arr)) arr = [arr]
  const byParent = new Map()
  for (const p of arr) { const k = Number(p.ParentProcessId || 0); if (!byParent.has(k)) byParent.set(k, []); byParent.get(k).push(p) }
  const out = []; const seen = new Set()
  const walk = (pid) => { for (const k of byParent.get(pid) || []) { if (seen.has(k.ProcessId)) continue; seen.add(k.ProcessId); out.push(k); walk(k.ProcessId) } }
  const root = arr.find((p) => Number(p.ProcessId) === Number(rootPid))
  if (root) { seen.add(root.ProcessId); out.push(root) }
  walk(Number(rootPid))
  for (const p of arr) if (!seen.has(p.ProcessId) && String(p.CommandLine || '').toLowerCase().includes(marker.toLowerCase())) { seen.add(p.ProcessId); out.push(p) }
  return out.map((p) => {
    let role = p.Name; const cl = String(p.CommandLine || ''); const m = cl.match(/--type=([a-z-]+)/)
    if (m) role += ':' + m[1]
    return { pid: p.ProcessId, role, rssMB: +(Number(p.WorkingSetSize || 0) / 1048576).toFixed(1), privMB: +(Number(p.PrivatePageCount || 0) / 1048576).toFixed(1) }
  }).sort((a, b) => b.privMB - a.privMB)
}

const result = { t0: new Date().toISOString(), app: args.app, data: args.data, phases: {}, checks: [], errors: [] }
const check = (name, ok, detail) => { result.checks.push({ name, ok: !!ok, detail: detail == null ? '' : String(detail).slice(0, 600) }); console.log('CHECK', ok ? 'PASS' : 'FAIL', name, detail == null ? '' : String(detail).slice(0, 300)) }
const stat = (arr) => { if (!arr.length) return null; const f = arr.slice().sort((a, b) => a - b); const sum = arr.reduce((a, b) => a + b, 0); const p = (q) => +f[Math.min(f.length - 1, Math.floor(f.length * q))].toFixed(1); return { n: f.length, avg: +(sum / f.length).toFixed(1), p50: p(0.5), p95: p(0.95), p99: p(0.99), max: +f[f.length - 1].toFixed(1), over100: arr.filter((x) => x > 100).length, over300: arr.filter((x) => x > 300).length } }

let h = null
let sampler = null
let monOn = false
async function monReset() {
  if (!monOn) {
    await h.ev(`(()=>{ if(window.__sm){window.__sm.on=true; return 1;} const m=window.__sm={on:true,frames:[],maxGap:0,long50:0,long100:0,long300:0,long1000:0,last:performance.now(),t0:performance.now()}; const tick=(t)=>{const gap=t-m.last;m.last=t;if(gap>0){m.frames.push(gap);if(gap>m.maxGap)m.maxGap=gap;if(gap>50)m.long50++;if(gap>100)m.long100++;if(gap>300)m.long300++;if(gap>1000)m.long1000++;} if(m.on) requestAnimationFrame(tick)}; requestAnimationFrame(tick); return 1 })()`)
    monOn = true; return
  }
  await h.ev(`(()=>{const m=window.__sm; if(m){m.frames=[];m.maxGap=0;m.long50=0;m.long100=0;m.long300=0;m.long1000=0;m.t0=performance.now();m.last=performance.now();} return 1})()`)
}
async function monRead() {
  const raw = await h.ev(`(()=>{const m=window.__sm; if(!m) return null; const f=m.frames.slice().sort((a,b)=>a-b); const n=f.length; const sum=f.reduce((a,b)=>a+b,0); const pct=(p)=>n?f[Math.min(n-1,Math.floor(n*p))]:0; const span=performance.now()-m.t0; return JSON.stringify({frames:n, spanMs:+span.toFixed(0), avgGap:n?+(sum/n).toFixed(1):0, p50:n?+pct(0.5).toFixed(1):0, p95:n?+pct(0.95).toFixed(1):0, p99:n?+pct(0.99).toFixed(1):0, maxGap:+m.maxGap.toFixed(1), long50:m.long50, long100:m.long100, long300:m.long300, long1000:m.long1000, fps:n?+(n/(span/1000)).toFixed(1):0})})()`)
  return raw ? JSON.parse(raw) : null
}
async function center(sel) {
  return await h.ev(`(()=>{const e=document.querySelector(${JSON.stringify(sel)}); if(!e) return null; const r=e.getBoundingClientRect(); if(r.width<=0||r.height<=0) return null; return {x:r.left+r.width/2,y:r.top+r.height/2,w:r.width,h:r.height}})()`)
}
async function clickAt(x, y) {
  await h.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 })
  await h.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 })
}
async function domClick(sel) {
  return await h.ev(`(()=>{const e=document.querySelector(${JSON.stringify(sel)}); if(!e) return false; e.click(); return true})()`)
}
async function key(key, code, vk, modifiers = 0) {
  const a = { key, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, modifiers }
  await h.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...a })
  await h.send('Input.dispatchKeyEvent', { type: 'keyUp', ...a })
}
function itemPageText(it, page) {
  if (!it) return ''
  const ptb = Array.isArray(it.pageTextBlocks) ? it.pageTextBlocks[page] : null
  if (Array.isArray(ptb)) return ptb.filter((b) => !b.type || b.type === 'text').map((b) => b.text || '').join('\n')
  if (it.type === 'text') return String((it.lines || [])[page] || '')
  if (it.type === 'poem') return page === 0 ? String(it.name || '') : (((it.sections || [])[page - 1] || {}).lines || []).join('\n')
  if (it.type === 'bible') return (((it.verses || []).slice(page * 4, page * 4 + 4)).map((v) => v.t || '')).join('\n')
  return ''
}
const videoExpr = `(()=>{const v=document.getElementById('bgEl')||document.querySelector('#stage video'); if(!v) return JSON.stringify({noVideo:true,videos:document.querySelectorAll('video').length}); const q=v.getVideoPlaybackQuality?v.getVideoPlaybackQuality():{}; return JSON.stringify({src:(v.currentSrc||v.src||'').split('/').pop().slice(0,50),paused:v.paused,muted:v.muted,readyState:v.readyState,currentTime:+v.currentTime.toFixed(2),duration:+Number(v.duration||0).toFixed(2),w:v.videoWidth,h:v.videoHeight,total:q.totalVideoFrames||0,dropped:q.droppedVideoFrames||0,err:v.error?v.error.code:null})})()`

try {
  h = await startHarness({
    tag: 'stress-suite', app: args.app, outDir: OUT,
    beforeLaunch: async ({ dataDir }) => {
      const rd = args.data
      fs.rmSync(dataDir, { recursive: true, force: true }); fs.mkdirSync(dataDir, { recursive: true })
      for (const f of fs.readdirSync(rd)) {
        const p = path.join(rd, f)
        if (!fs.statSync(p).isFile() || !/\.json$/i.test(f) || /lock|api\.json/i.test(f) || fs.statSync(p).size > 8 * 1024 * 1024) continue
        fs.copyFileSync(p, path.join(dataDir, f))
      }
      fs.mkdirSync(path.join(dataDir, 'sessions'), { recursive: true })
      for (const f of fs.readdirSync(path.join(rd, 'sessions'))) {
        const p = path.join(rd, 'sessions', f)
        if (fs.statSync(p).isFile()) fs.copyFileSync(p, path.join(dataDir, 'sessions', f))
      }
    },
  })
  await h.waitReady(45000)
  await h.send('Emulation.setDeviceMetricsOverride', { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false })
  await h.enterEditor()
  const rootPid = h.child.pid, marker = h.stageRoot || ''
  sampler = startSampler(rootPid, marker)
  await sleep(2500)
  result.procsIdle = detailProcs(rootPid, marker)
  result.memIdle = { rssMB: +result.procsIdle.reduce((s, p) => s + p.rssMB, 0).toFixed(1), privMB: +result.procsIdle.reduce((s, p) => s + p.privMB, 0).toFixed(1) }
  console.log('IDLE_MEM', JSON.stringify(result.memIdle))
  const snap0 = await h.snapshot()
  const names = snap0.items.map((x) => String(x.name || ''))
  const idxOf = (re) => names.findIndex((n) => re.test(n))
  result.items = names
  trace('items=' + JSON.stringify(names))
  await monReset()

  // ---------- 1) 页面墙滚动（67 页「祷告」） ----------
  try {
    const iP = idxOf(/祷告/); if (iP < 0) throw new Error('找不到祷告节目')
    await h.call('page.goto', { i: iP, page: 0 }); await sleep(1400)
    const sc = await h.ev(`(()=>{let e=document.querySelector('.pgcard'); while(e){ if(e.scrollHeight>e.clientHeight+20 && e.getBoundingClientRect().height>120){const r=e.getBoundingClientRect(); return {x:r.left+r.width/2,y:r.top+Math.min(300,r.height/2),sh:e.scrollHeight,ch:e.clientHeight,st:e.scrollTop,cls:e.className,id:e.id}} e=e.parentElement } return null })()`)
    const infoBefore = await h.ev(`(()=>{const imgs=[...document.querySelectorAll('.pgcard img')]; return {cards:document.querySelectorAll('.pgcard').length, imgs:imgs.length, loaded:imgs.filter(i=>i.complete&&i.naturalWidth>0).length}})()`)
    if (sc) {
      await monReset(); const t0 = now(); const sts = []
      for (let k = 0; k < 26; k++) { await h.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: sc.x, y: sc.y, deltaX: 0, deltaY: 520 }); if (k % 4 === 0) sts.push(await h.ev(`(()=>{let e=document.querySelector('.pgcard'); while(e){ if(e.scrollHeight>e.clientHeight+20 && e.getBoundingClientRect().height>120) return e.scrollTop; e=e.parentElement } return null})()`)); await sleep(18) }
      await sleep(300)
      const stEnd = await h.ev(`(()=>{let e=document.querySelector('.pgcard'); while(e){ if(e.scrollHeight>e.clientHeight+20 && e.getBoundingClientRect().height>120) return e.scrollTop; e=e.parentElement } return null})()`)
      const infoMid = await h.ev(`(()=>{const imgs=[...document.querySelectorAll('.pgcard img')]; return {cards:document.querySelectorAll('.pgcard').length,imgs:imgs.length,loaded:imgs.filter(i=>i.complete&&i.naturalWidth>0).length}})()`)
      for (let k = 0; k < 26; k++) { await h.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: sc.x, y: sc.y, deltaX: 0, deltaY: -520 }); await sleep(18) }
      await sleep(300); const mon = await monRead()
      const phase = { item: '祷告', scrollable: sc, scrollSamples: sts, scrollEnd: stEnd, before: infoBefore, mid: infoMid, ms: now() - t0, mon }
      result.phases.wallScroll = phase
      check('页面墙滚动有效（scrollTop 明显变化且无长冻结）', stEnd > 200 && sts.some((x) => x > 0) && mon && mon.long1000 === 0, JSON.stringify({ stEnd, loadedMid: infoMid.loaded, mon }))
    } else {
      check('页面墙滚动有效', false, '找不到可滚动容器')
    }
    await sleep(1200)
    result.memAfterWall = { privMB: detailProcs(rootPid, marker).reduce((s, p) => s + p.privMB, 0) }
  } catch (e) { result.errors.push('wall: ' + e.message); check('页面墙滚动阶段', false, e.message); trace('wall ' + e.stack) }

  // ---------- 2) 21 节目切换风暴 ----------
  try {
    await monReset(); const t0 = now(); let err = 0
    for (let round = 0; round < 2; round++) for (let i = 0; i < names.length; i++) {
      try { await h.call('page.goto', { i, page: 0 }) } catch { err++ }
      await sleep(55)
    }
    await sleep(1200); const mon = await monRead()
    const st = await h.call('page.state')
    const title = await h.ev(`(()=>{const e=document.getElementById('midTitle'); return e?e.innerText.trim():''})()`)
    result.phases.itemStorm = { ms: now() - t0, keys: names.length * 2, err, mon, title, itemIndex: st?.itemIndex }
    check('21 节目来回切换 2 轮：无调用失败、无 >1s 冻结', err === 0 && mon && mon.long1000 === 0, JSON.stringify({ err, mon }))
    result.memAfterItems = { privMB: +detailProcs(rootPid, marker).reduce((s, p) => s + p.privMB, 0).toFixed(1) }
  } catch (e) { result.errors.push('items: ' + e.message); check('节目切换风暴', false, e.message); trace('items ' + e.stack) }

  // ---------- 3) 翻页风暴 128 键 ----------
  try {
    const i3 = idxOf(/敬拜前经文/) >= 0 ? idxOf(/敬拜前经文/) : 0
    await h.call('page.goto', { i: i3, page: 0 }); await sleep(600)
    await monReset(); const rtts = []; let err = 0; const t0 = now()
    for (let r = 0; r < 8; r++) {
      for (let i = 0; i < 15; i++) { const a = performance.now(); try { await key('ArrowDown', 'ArrowDown', 40) } catch { err++ } rtts.push(performance.now() - a); await sleep(15) }
      const a = performance.now(); try { await key('ArrowRight', 'ArrowRight', 39) } catch { err++ } rtts.push(performance.now() - a); await sleep(15)
    }
    const dur = now() - t0; await sleep(500); const mon = await monRead()
    result.phases.navStorm = { ms: dur, keys: rtts.length, err, rttStat: stat(rtts), mon }
    check('翻页风暴 128 键：无调用失败、无 >1s 冻结', err === 0 && mon && mon.long1000 === 0 && mon.long300 === 0, JSON.stringify({ err, mon }))
    await sleep(1200)
    result.memAfterNav = { privMB: +detailProcs(rootPid, marker).reduce((s, p) => s + p.privMB, 0).toFixed(1) }
  } catch (e) { result.errors.push('nav: ' + e.message); check('翻页风暴', false, e.message); trace('nav ' + e.stack) }

  // ---------- 4) 视频播放 + 快速切换 ----------
  try {
    const iv = idxOf(/圣餐视频/); if (iv < 0) throw new Error('找不到圣餐视频')
    await h.call('page.goto', { i: iv, page: 0 }); await sleep(1300)
    const v0 = JSON.parse(await h.ev(videoExpr)); await sleep(3200); const v1 = JSON.parse(await h.ev(videoExpr))
    const adv = +(v1.currentTime - v0.currentTime).toFixed(2); const fr = (v1.total || 0) - (v0.total || 0)
    result.phases.video = { v0, v1, adv, framesDelta: fr }
    check('视频节目播放：在放、画面在推进、无报错无丢帧', !v1.noVideo && v1.readyState >= 2 && v1.err == null && v1.currentTime > v0.currentTime + 1.5 && fr >= 30 && v1.dropped <= 5, JSON.stringify({ adv, fr, dropped: v1.dropped, w: v1.w, h: v1.h }))
    const ib = idxOf(/示例教会/); await h.call('page.goto', { i: ib >= 0 ? ib : 0, page: 0 }); await sleep(1500)
    const b0 = JSON.parse(await h.ev(videoExpr)); await sleep(2600); const b1 = JSON.parse(await h.ev(videoExpr))
    result.phases.bgVideo = { b0, b1 }
    check('背景视频播放：在放且时间推进', !b1.noVideo && b1.readyState >= 2 && b1.currentTime > b0.currentTime + 1.2, JSON.stringify({ dt: +(b1.currentTime - b0.currentTime).toFixed(2), dropped: b1.dropped, w: b1.w, h: b1.h }))
    await monReset(); const flipT0 = now()
    for (let k = 0; k < 30; k++) { await key('ArrowDown', 'ArrowDown', 40); await sleep(30) }
    await sleep(1400); const mon = await monRead(); const v2 = JSON.parse(await h.ev(videoExpr)); await sleep(1200); const v3 = JSON.parse(await h.ev(videoExpr))
    result.phases.bgVideoFlip = { ms: now() - flipT0, mon, v2, v3 }
    check('背景视频连续快切 30 页后仍能恢复播放、无 >300ms 冻结', !v3.noVideo && v3.readyState >= 2 && v3.currentTime > v2.currentTime + 0.4 && mon && mon.long300 === 0, JSON.stringify({ ready: v3.readyState, dt: +(v3.currentTime - v2.currentTime).toFixed(2), mon }))
    result.memAfterVideo = { privMB: +detailProcs(rootPid, marker).reduce((s, p) => s + p.privMB, 0).toFixed(1) }
  } catch (e) { result.errors.push('video: ' + e.message); check('视频播放/切换阶段', false, e.message); trace('video ' + e.stack) }

  // ---------- 5) 编辑台快速输入 + IME composition + 样式/插入块 + 落盘 ----------
  try {
    const ie = idxOf(/敬拜前经文/); if (ie < 0) throw new Error('找不到敬拜前经文')
    await h.call('page.goto', { i: ie, page: 0 }); await sleep(900)
    const eb = await center('#fEdit')
    if (!eb) throw new Error('#fEdit 不可见')
    await clickAt(eb.x, eb.y)
    let opened = false
    for (let i = 0; i < 50; i++) { const r = await center('#edeskText'); if (r && r.w > 10) { opened = true; break } await sleep(120) }
    if (!opened) throw new Error('编辑台未打开')
    await sleep(350)
    await h.ev(`(()=>{const t=document.getElementById('edeskText'); t.focus(); t.setSelectionRange(t.value.length,t.value.length); return 1})()`)
    const itBefore = await h.getItem(ie)
    const len0 = itBefore ? itemPageText(itBefore, 0).length : -1
    const domLen0 = await h.ev(`document.getElementById('edeskText').value.length`)
    const text = '哈利路亚赞美主恩典够用平安喜乐与你同在愿主赐福保守看顾我们'.repeat(4).slice(0, 120)
    const rtts = []; let ierr = 0
    await monReset(); const tIn = now()
    for (const ch of text) { const a = performance.now(); try { const r = await h.send('Input.insertText', { text: ch }); if (r && r.__timeout) ierr++ } catch { ierr++ } rtts.push(performance.now() - a); await sleep(10) }
    const inputMs = now() - tIn
    await sleep(700); const monEdit = await monRead()
    const domLen1 = await h.ev(`document.getElementById('edeskText').value.length`)
    const itAfter = await h.getItem(ie); const coreText1 = itemPageText(itAfter, 0)
    result.phases.editInput = { len0, domLen0, domLen1, expectDom: domLen0 + text.length, coreLen: coreText1.length, coreEnd: coreText1.slice(-24), inputMs, rtt: stat(rtts), ierr, mon: monEdit }
    check('编辑台快速输入 120 字：DOM 长度正确、无丢字、无 >300ms 冻结', ierr === 0 && domLen1 === domLen0 + text.length && coreText1.endsWith(text) && monEdit && monEdit.long300 === 0, JSON.stringify({ domLen0, domLen1, coreLen: coreText1.length, mon: monEdit }))

    // IME composition 模拟（先拼字中间态，再 commit）
    await h.ev(`(()=>{window.__comp={start:0,update:0,end:0}; for(const k of ['compositionstart','compositionupdate','compositionend']) document.addEventListener(k,()=>{window.__comp[k==='compositionstart'?'start':k==='compositionupdate'?'update':'end']++},true); const t=document.getElementById('edeskText'); t.focus(); t.setSelectionRange(t.value.length,t.value.length); return 1})()`)
    try {
      await h.send('Input.imeSetComposition', { text: 'gan', selectionStart: 3, selectionEnd: 3 })
      await sleep(60)
      await h.send('Input.imeSetComposition', { text: 'ganxie', selectionStart: 6, selectionEnd: 6 })
      await sleep(60)
      await h.send('Input.insertText', { text: '感谢主恩' })
    } catch (e) { trace('ime err ' + e.message) }
    await sleep(700)
    const comp = await h.ev(`JSON.stringify(window.__comp || {})`)
    const domLen2 = await h.ev(`document.getElementById('edeskText').value.length`)
    const domTail = await h.ev(`document.getElementById('edeskText').value.slice(-12)`)
    const itAfter2 = await h.getItem(ie); const coreText2 = itemPageText(itAfter2, 0)
    result.phases.editIme = { comp: JSON.parse(comp || '{}'), domLen2, domTail, coreTail: coreText2.slice(-12), coreLen: coreText2.length }
    check('编辑台输入法拼字/提交：DOM 与 core 落盘都含提交文字', JSON.parse(comp || '{}').start >= 1 && JSON.parse(comp || '{}').end >= 1 && domTail.includes('感谢主恩') && coreText2.includes('感谢主恩'), comp + ' tail=' + domTail)

    // 字号调整 A+ / A−
    const fsBefore = await h.ev(`(()=>{const s=document.getElementById('fSize'); return s?Number(s.value):null})()`)
    await domClick('[data-f="fs+"]'); await sleep(450)
    const fsUp = await h.ev(`(()=>{const s=document.getElementById('fSize'); return s?Number(s.value):null})()`)
    await domClick('[data-f="fs-"]'); await sleep(450)
    const fsBack = await h.ev(`(()=>{const s=document.getElementById('fSize'); return s?Number(s.value):null})()`)
    check('编辑台样式调整：字号 A+ 增大、A− 恢复', fsBefore != null && fsUp != null && fsUp > fsBefore && fsBack != null && Math.abs(fsBack - fsBefore) < 0.11, JSON.stringify({ fsBefore, fsUp, fsBack }))

    // 插入文字块
    const blocksBefore = await h.ev(`document.querySelectorAll('#layer .fb').length`)
    await domClick('[data-jy="text"]'); await sleep(850)
    const blocksAfter = await h.ev(`document.querySelectorAll('#layer .fb').length`)
    result.phases.editAddBlock = { blocksBefore, blocksAfter }
    check('编辑台插入文字块：画布块数 +1', blocksAfter === blocksBefore + 1, `${blocksBefore}→${blocksAfter}`)
    await sleep(500)
    const itAfter3 = await h.getItem(ie); const pageBlocks = (itAfter3.pageTextBlocks || [])[0] || []
    check('编辑台改动落盘到 core：当前页字块仍含追加文字且块数增加', itemPageText(itAfter3, 0).includes('感谢主恩') && pageBlocks.length >= blocksAfter, `coreBlocks=${pageBlocks.length}`)
    // 不保存退出，丢弃本次压测改动
    await domClick('#edeskDiscardExit'); await sleep(900)
    const edGone = await h.ev(`(()=>!document.querySelector('#editDesk') || document.querySelector('#editDesk').getBoundingClientRect().height===0)()`)
    check('编辑台「不保存退出」可关闭并恢复', edGone, String(edGone))
    result.memAfterEdit = { privMB: +detailProcs(rootPid, marker).reduce((s, p) => s + p.privMB, 0).toFixed(1) }
  } catch (e) { result.errors.push('edit: ' + e.message); check('编辑台压测阶段', false, e.message); trace('edit ' + e.stack); try { await domClick('#edeskDiscardExit') } catch {} await sleep(500) }

  // ---------- 6) 纯图片页「当前文字」禁用（本次修复项） ----------
  try {
    const ip = idxOf(/示例教会/)
    if (ip >= 0) {
      await h.call('page.goto', { i: ip, page: 0 }); await sleep(700)
      const fb = await center('#fEdit'); if (fb) await clickAt(fb.x, fb.y)
      for (let i = 0; i < 30; i++) { const r = await center('#edeskText'); if (r && r.w > 10) break; await sleep(120) }
      await sleep(300)
      const ta = await h.ev(`(()=>{const t=document.getElementById('edeskText'); if(!t) return null; return {disabled:!!t.disabled, ph:t.placeholder, sel:t.selectionStart}})()`)
      result.phases.imagePageTextarea = ta
      check('纯图片页「当前文字」框禁用并给出引导（不再假输入）', !!ta && ta.disabled === true && /没有可改字/.test(ta.ph), JSON.stringify(ta))
      // 确保从该页正常退出编辑台
      await domClick('#edeskDiscardExit'); await sleep(500)
    }
  } catch (e) { result.errors.push('imgpage: ' + e.message); check('纯图片页输入框检查', false, e.message); trace('imgpage ' + e.stack); try { await domClick('#edeskDiscardExit') } catch {} }

  // ---------- 7) 长循环稳定性（20 轮：切节目+翻页+视频页穿插） ----------
  try {
    const iv = idxOf(/圣餐视频/), ib = idxOf(/示例教会/), ie = idxOf(/敬拜前经文/)
    const cyc = []; await monReset(); const tLoop = now()
    for (let r = 0; r < 20; r++) {
      try {
        await h.call('page.goto', { i: r % 2 ? (ib >= 0 ? ib : 0) : (ie >= 0 ? ie : 0), page: 0 }); await sleep(120)
        for (let k = 0; k < 8; k++) { await key('ArrowDown', 'ArrowDown', 40); await sleep(40) }
        await h.call('page.goto', { i: iv >= 0 ? iv : 0, page: 0 }); await sleep(250)
        await key('ArrowRight', 'ArrowRight', 39); await sleep(150)
      } catch (e) { trace('loop ' + e.message) }
      if (r % 5 === 4) { const pr = detailProcs(rootPid, marker).reduce((s, p) => s + p.privMB, 0); cyc.push({ r: r + 1, privMB: +pr.toFixed(1) }); console.log('LOOP', r + 1, +pr.toFixed(1)) }
    }
    await sleep(1200); const mon = await monRead()
    result.phases.longLoop = { ms: now() - tLoop, samples: cyc, mon }
    check('20 轮长循环（切节目/翻页/视频页）无 >1s 冻结，进程仍存活', mon && mon.long1000 === 0 && cyc.length === 4, JSON.stringify({ mon, cyc }))
    await sleep(12000); result.procsEnd = detailProcs(rootPid, marker)
    result.memEnd = { rssMB: +result.procsEnd.reduce((s, p) => s + p.rssMB, 0).toFixed(1), privMB: +result.procsEnd.reduce((s, p) => s + p.privMB, 0).toFixed(1) }
    result.memSamples = sampler.snaps
    result.sampler = { samples: sampler.snaps.length, peakPrivMB: Math.max(0, ...sampler.snaps.map((x) => x.privMB)), peakRssMB: Math.max(0, ...sampler.snaps.map((x) => x.rssMB)), minPrivMB: Math.min(...sampler.snaps.map((x) => x.privMB)) }
    console.log('SUMMARY', JSON.stringify({ idle: result.memIdle, end: result.memEnd, sampler: result.sampler, checks: result.checks.map((c) => [c.ok, c.name]) }))
    result.ok = result.errors.length === 0 && result.checks.every((c) => c.ok)
  } catch (e) { result.errors.push('loop: ' + e.message); check('长循环阶段', false, e.message); trace('loop ' + e.stack) }
} catch (e) {
  result.errors.push('fatal: ' + e.message); trace('FATAL ' + (e.stack || e))
  console.log('FATAL', String(e.stack || e).slice(0, 800))
} finally {
  try { if (sampler) sampler.stop() } catch {}
  fs.writeFileSync(path.join(OUT, 'stress.json'), JSON.stringify(result, null, 2))
  try { if (h) await h.close() } catch (e) { trace('close ' + e) }
  console.log('DONE', result.ok ? 'OK' : 'FAIL')
  process.exit(0)
}
