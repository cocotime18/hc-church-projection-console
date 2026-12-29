// 1.1 隔离 E2E 公共夹具：独立 data/runtime/webview2 + 真实 Tauri 实例 + core IPC 直连 + CDP。
// 说明：1.1 没有 6.3 的 window.__API / PLAN / TPLS 全局，验收改为
//   ① core TCP IPC（与前端同一套 hc-core-svc 命令）读状态/落盘；② CDP 做真实 UI 点击与截图。
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import net from 'node:net'
import cp from 'node:child_process'
import { fileURLToPath } from 'node:url'

export const PROJ = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..')
export const DEFAULT_APP = process.env.HC_TEST_APP || path.join(PROJ, 'dist', 'HC教会投影控制台V1.0')
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

export function parseArgs(argv = process.argv.slice(2)) {
  const out = { app: DEFAULT_APP }
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--app' && argv[i + 1]) out.app = argv[++i]
    else if (argv[i] === '--out' && argv[i + 1]) out.out = argv[++i]
  }
  return out
}

export function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer()
    srv.unref()
    srv.on('error', reject)
    srv.listen(0, '127.0.0.1', () => {
      const p = srv.address().port
      srv.close(() => resolve(p))
    })
  })
}

export function killTree(pid) {
  if (!pid) return
  try {
    if (process.platform === 'win32') {
      cp.spawnSync('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore', timeout: 15000, windowsHide: true })
    } else process.kill(pid, 'SIGKILL')
  } catch {}
}

export function copyFixture(dataDir) {
  const src = path.join(PROJ, 'tests', 'fixtures', 'old-data')
  const r = cp.spawnSync(
    'robocopy',
    [src, dataDir, '/E', '/NFL', '/NDL', '/NJH', '/NJS', '/NP'],
    { windowsHide: true, stdio: 'ignore', timeout: 60000 },
  )
  if (r.status > 7) throw new Error('robocopy 复制夹具失败 status=' + r.status)
}

export function templateKindOf(it) {
  if (!it) return null
  const type = String(it.type || '')
  if (type === 'bible') return 'bible'
  if (type === 'poem') return 'song'
  if (type === 'text') {
    const hasPoemSecs = Array.isArray(it.poemSections) && it.poemSections.some((s) => s && Object.prototype.hasOwnProperty.call(s, 'lines'))
    if (hasPoemSecs) return 'song'
    const title = String(it.name || '').trim()
    if (!title) return null
    // 与 hc-model plan.rs is_song_text 同口径：空白归一、去掉空行、首行=歌名、≥4 行、
    // 每行平均字数（不含换行）≤32
    const lines = (Array.isArray(it.lines) ? it.lines : [])
      .map((x) => String(x ?? '').split(/\s+/).filter(Boolean).join(' ').trim())
      .filter(Boolean)
    if (lines.length < 4) return null
    if (lines[0].replace(/\n/g, ' ').trim() !== title) return null
    const total = lines.reduce((n, s) => n + [...s.replace(/\n/g, '')].length, 0)
    return total / lines.length <= 32 ? 'song' : null
  }
  return null
}

export function itemPages(it) {
  if (!it) return 0
  if (Array.isArray(it.v2Pages) && it.v2Pages.length) return it.v2Pages.length
  const type = String(it.type || '')
  if (type === 'poem') return 1 + (Array.isArray(it.sections) ? it.sections.length : 0)
  if (type === 'bible') return Math.max(1, Math.ceil((Array.isArray(it.verses) ? it.verses.length : 0) / 4))
  if (type === 'text') {
    const l = Array.isArray(it.lines) ? it.lines.length : 0
    const b = Array.isArray(it.pageTextBlocks) ? it.pageTextBlocks.length : 0
    return Math.max(1, l, b)
  }
  return 1
}

/** 启动一份隔离的 1.1 真实实例（真实 exe + 真实 core + 真实 WebView2）。 */
export async function startHarness({ tag, app, outDir, beforeLaunch }) {
  const appDir = app || DEFAULT_APP
  const exe = path.join(appDir, 'HC投影控制台.exe')
  if (!fs.existsSync(exe)) throw new Error('找不到 1.1 可执行文件：' + exe + '（先跑 scripts/package.ps1）')
  const out = outDir || path.join(PROJ, 'logs', 'e2e-friendly', tag)
  fs.mkdirSync(out, { recursive: true })
  const stageRoot = path.join(PROJ, 'logs', 'e2e-friendly', '_stage-' + tag + '-' + process.pid + '-' + Date.now())
  const root = path.join(stageRoot, 'root')
  const dataDir = path.join(root, 'data')
  const rtDir = path.join(stageRoot, 'rt')
  const wvDir = path.join(stageRoot, 'webview2')
  fs.mkdirSync(dataDir, { recursive: true })
  fs.mkdirSync(rtDir, { recursive: true })
  fs.mkdirSync(wvDir, { recursive: true })
  fs.writeFileSync(
    path.join(root, 'hc.paths.json'),
    JSON.stringify({
      dataRoot: './data',
      fontsRoot: path.join(appDir, 'content').replace(/\\/g, '/'),
      assetsRoot: path.join(appDir, 'assets').replace(/\\/g, '/'),
      legacyMediaRoot: 'D:/date',
      uiWebRoot: path.join(appDir, 'ui-web').replace(/\\/g, '/'),
    }),
  )
  copyFixture(dataDir)
  // 夹具 sessions/index.json current 指向一个 pack 场次（只带 index 没有本地文件），
  // 根 plan.json 才是那份 19 项节目单。给 current 物化一份本地场次文件，首页卡片才点得开；
  // 否则点首页卡片会报「找不到 sessions/<id>.json」。
  try {
    const idxPath = path.join(dataDir, 'sessions', 'index.json')
    const planPath = path.join(dataDir, 'plan.json')
    if (fs.existsSync(idxPath) && fs.existsSync(planPath)) {
      const idx = JSON.parse(fs.readFileSync(idxPath, 'utf8'))
      const cur = (idx.list || []).find((x) => x.id === idx.current)
      const curFile = cur ? path.join(dataDir, 'sessions', cur.id + '.json') : null
      if (cur && curFile && !fs.existsSync(curFile)) {
        const plan = JSON.parse(fs.readFileSync(planPath, 'utf8'))
        fs.writeFileSync(curFile, JSON.stringify({ ...cur, src: 'local', plan }))
      }
    }
  } catch {}
  if (beforeLaunch) await beforeLaunch({ root, dataDir })

  const cdpPort = await freePort()
  let lanPort = await freePort()
  while (lanPort === cdpPort) lanPort = await freePort()
  const env = {
    ...process.env,
    HC_ROOT: root,
    HC_SESSION_DIR: rtDir,
    HC_SUPERVISOR_MUTEX: 'Local\\HCConsoleSupervisor_v11_e2e_' + tag + '_' + process.pid + '_' + Date.now(),
    HC_LAN_PORT: String(lanPort),
    HC_API_PORT: '0',
    HC_GUEST_PORT: '0',
    WEBVIEW2_USER_DATA_FOLDER: wvDir,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort} --remote-allow-origins=*`,
  }
  let stderr = ''
  const child = cp.spawn(exe, [], { cwd: appDir, env, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true })
  child.stderr.on('data', (d) => { stderr = (stderr + d.toString()).slice(-6000) })
  child.stdout.on('data', () => {})

  const logTail = () => {
    try {
      const f = path.join(root, 'logs', 'ui.log')
      const core = path.join(root, 'logs', 'hc-core-svc.log')
      return (stderr + '\n--ui.log--\n' + (fs.existsSync(f) ? fs.readFileSync(f, 'utf8').slice(-1500) : '') + '\n--core.log--\n' + (fs.existsSync(core) ? fs.readFileSync(core, 'utf8').slice(-1500) : '')).slice(-4000)
    } catch { return stderr.slice(-2000) }
  }

  let ws = null
  let coreSock = null
  let page = null
  const exceptions = []
  const shotErrors = []
  let closed = false

  try {
    // 1) 等 supervisor 写 runtime.json（core_addr/token）
    const rtPath = path.join(rtDir, 'runtime.json')
    let rt = null
    const dl = Date.now() + 40000
    while (Date.now() < dl) {
      if (child.exitCode != null) throw new Error('隔离实例提前退出 code=' + child.exitCode + '\n' + logTail())
      try {
        if (fs.existsSync(rtPath)) {
          const j = JSON.parse(fs.readFileSync(rtPath, 'utf8'))
          if (j && j.core_addr && j.token) { rt = j; break }
        }
      } catch {}
      await sleep(250)
    }
    if (!rt) throw new Error('等 runtime.json 超时\n' + logTail())

    // 2) 等 CDP 页面
    const dl2 = Date.now() + 45000
    while (Date.now() < dl2) {
      if (child.exitCode != null) throw new Error('隔离实例提前退出 code=' + child.exitCode + '\n' + logTail())
      try {
        const list = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`, { signal: AbortSignal.timeout(1500) })).json()
        page = list.find((x) => x.type === 'page' && /tauri\.localhost/.test(x.url || ''))
        if (page) break
      } catch {}
      await sleep(300)
    }
    if (!page) throw new Error('等不到 CDP 页面（端口 ' + cdpPort + '）\n' + logTail())

    // 3) core TCP IPC（4 字节大端长度 + JSON；hello 后 req）
    const [host, portStr] = rt.core_addr.split(':')
    const port = Number(portStr)
    let acc = Buffer.alloc(0)
    const frames = []
    const waiters = []
    coreSock = await new Promise((resolve, reject) => {
      const s = net.connect(port, host || '127.0.0.1')
      s.on('connect', () => resolve(s))
      s.on('error', reject)
      s.on('data', (d) => {
        acc = Buffer.concat([acc, d])
        while (acc.length >= 4) {
          const len = acc.readUInt32BE(0)
          if (acc.length < 4 + len) break
          try { frames.push(JSON.parse(acc.subarray(4, 4 + len).toString('utf8'))) } catch {}
          acc = acc.subarray(4 + len)
          waiters.forEach((fn) => fn())
        }
      })
    })
    const sendFrame = (obj) => {
      const b = Buffer.from(JSON.stringify(obj))
      const h = Buffer.alloc(4)
      h.writeUInt32BE(b.length)
      coreSock.write(Buffer.concat([h, b]))
    }
    const waitFrame = (kind, id, timeoutMs = 15000) => new Promise((resolve, reject) => {
      const until = Date.now() + timeoutMs
      const check = () => {
        const i = frames.findIndex((m) => m.kind === kind && m.id === id)
        if (i >= 0) {
          const [x] = frames.splice(i, 1)
          resolve(x)
          return true
        }
        if (Date.now() > until) {
          reject(new Error(`core IPC 超时 kind=${kind} id=${id}`))
          return true
        }
        return false
      }
      if (check()) return
      const tick = () => { if (!check()) setTimeout(tick, 30) }
      setTimeout(tick, 30)
    })
    sendFrame({ v: 1, id: 0, kind: 'hello', body: { token: rt.token, role: 'hcmd' } })
    const hello = await waitFrame('resp', 0, 10000)
    if (!hello.body || !hello.body.ok) throw new Error('core hello 失败: ' + JSON.stringify(hello.body))
    let rpcId = 0
    const rpc = async (cmd, args = {}, timeoutMs = 20000) => {
      const id = ++rpcId
      sendFrame({ v: 1, id, kind: 'req', body: { cmd, args } })
      const r = await waitFrame('resp', id, timeoutMs)
      return r.body
    }
    const call = async (cmd, args = {}, timeoutMs = 20000) => {
      const r = await rpc(cmd, args, timeoutMs)
      if (!r || !r.ok) {
        const err = new Error(cmd + ' 失败：' + JSON.stringify(r && r.error))
        err.code = r && r.error && r.error.code
        throw err
      }
      return r.result
    }
    const tryCall = async (cmd, args = {}, timeoutMs = 20000) => {
      const r = await rpc(cmd, args, timeoutMs)
      if (r && r.ok) return { ok: true, result: r.result }
      return { ok: false, error: String((r && r.error && r.error.message) || (r && r.error && JSON.stringify(r.error)) || '') }
    }

    // 4) CDP
    ws = new WebSocket(page.webSocketDebuggerUrl)
    await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', rej) })
    let cdpId = 0
    const pending = new Map()
    ws.addEventListener('message', (e) => {
      const d = JSON.parse(e.data)
      if (d.id && pending.has(d.id)) { const p = pending.get(d.id); pending.delete(d.id); p(d) }
      else if (d.method === 'Runtime.exceptionThrown') exceptions.push(d.params.exceptionDetails)
    })
    const send = (method, params = {}) => new Promise((resolve) => {
      const id = ++cdpId
      const timer = setTimeout(() => { pending.delete(id); resolve({ __timeout: method }) }, 20000)
      pending.set(id, (d) => { clearTimeout(timer); resolve(d) })
      ws.send(JSON.stringify({ id, method, params }))
    })
    const ev = async (expr) => {
      const r = await send('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true, userGesture: true })
      if (r.__timeout) throw new Error('CDP timeout ' + r.__timeout)
      if (r.result && r.result.exceptionDetails) throw new Error('页面异常：' + JSON.stringify(r.result.exceptionDetails).slice(0, 700))
      return r.result && r.result.result ? r.result.result.value : null
    }
    const j = async (expr) => JSON.parse(await ev(`JSON.stringify(${expr})`))
    const center = (sel) => ev(`(()=>{const e=document.querySelector(${JSON.stringify(sel)});if(!e)return null;e.scrollIntoView({block:'center',inline:'center'});const r=e.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2,w:r.width,h:r.height}})()`)
    const clickAt = async (c) => {
      for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
        await send('Input.dispatchMouseEvent', {
          type, x: c.x, y: c.y,
          button: type === 'mouseMoved' ? 'none' : 'left',
          clickCount: type === 'mouseMoved' ? 0 : 1,
          buttons: type === 'mousePressed' ? 1 : 0,
        })
      }
    }
    const clickSel = async (sel) => {
      const c = await center(sel)
      if (!c || c.w <= 0 || c.h <= 0) throw new Error('元素不可见/不存在: ' + sel)
      await clickAt(c)
    }
    const shot = async (name, tries = 3) => {
      for (let i = 0; i < tries; i++) {
        try {
          const r = await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false })
          if (r && r.result && r.result.data) {
            fs.writeFileSync(path.join(out, name + '.png'), Buffer.from(r.result.data, 'base64'))
            return
          }
          shotErrors.push(name + ': ' + JSON.stringify(r && (r.error || r.__timeout || r)).slice(0, 160))
        } catch (e) { shotErrors.push(name + ': ' + String((e && e.message) || e).slice(0, 160)) }
        await sleep(300)
      }
    }
    const waitReady = async (timeoutMs = 30000) => {
      const until = Date.now() + timeoutMs
      while (Date.now() < until) {
        try {
          const ok = await ev(`document.readyState==='complete' && (!!document.getElementById('home') || !!document.querySelector('.app'))`)
          if (ok) { await sleep(350); return true }
        } catch {}
        await sleep(200)
      }
      throw new Error('页面 waitReady 超时')
    }
    const state = () => call('state')
    const snapshot = async () => (await call('plan.snapshot')).plan
    const findIdx = async (name) => {
      const p = await snapshot()
      return p.items.findIndex((x) => x.name === name)
    }
    const getItem = async (i) => (await call('plan.get', { i })).item
    const waitUntil = async (fn, timeoutMs = 8000, step = 150) => {
      const until = Date.now() + timeoutMs
      let last
      while (Date.now() < until) {
        try { last = await fn(); if (last) return last } catch {}
        await sleep(step)
      }
      return false
    }
    const enterEditor = async () => {
      await waitReady()
      let sessionName = ''
      try { sessionName = String((await call('session.current')).name || '') } catch {}
      for (let k = 0; k < 40; k++) {
        const inApp = await ev(`!!document.querySelector('.app') && !document.getElementById('home')?.classList.contains('on')`)
        if (inApp) return true
        // 首页弹窗（如果有）先关掉
        await ev(`(()=>{const d=document.getElementById('hDlg');if(d&&d.classList.contains('on')){d.classList.remove('on')}return 1})()`)
        const clicked = await ev(`(()=>{const cards=[...document.querySelectorAll('.hcard')];if(!cards.length)return false;const st=document.getElementById('home');if(st&&!st.classList.contains('on')){const back=document.getElementById('backHome');if(back){back.click();return 'home'}}const nm=${JSON.stringify(sessionName || '')};const hit=nm?cards.find(c=>String(c.innerText||'').includes(nm)):null;(hit||cards[0]).click();return true})()`)
        if (clicked === 'home') { await sleep(500); continue }
        await sleep(350)
        const ok = await ev(`!!document.querySelector('.app') && !document.getElementById('home')?.classList.contains('on')`)
        if (ok) { await sleep(1000); return true }
      }
      throw new Error('无法进入编辑页（home 卡片点击后 .app 未出现）')
    }
    const selectItem = async (i) => {
      let okSelect = false
      for (let attempt = 0; attempt < 3 && !okSelect; attempt++) {
        const ok = await ev(`(()=>{const its=document.querySelectorAll('.app aside .item');const e=its[${i}];if(!e)return false;e.scrollIntoView({block:'center'});e.click();return true})()`)
        if (!ok) throw new Error('侧栏找不到第 ' + i + ' 项（共 ' + (await ev(`document.querySelectorAll('.app aside .item').length`)) + ' 项）')
        okSelect = await waitUntil(async () => (await call('page.state')).i === i, attempt === 0 ? 3500 : 2500)
      }
      if (!okSelect) {
        const st = await call('page.state')
        throw new Error('侧栏点击第 ' + i + ' 项后当前项仍是 ' + st.i)
      }
      await sleep(550)
    }
    const gotoPage = async (i, pageNo) => {
      await call('page.goto', { i, page: pageNo })
      await sleep(350)
    }
    const toast = async () => (await ev(`(document.getElementById('toast')?.innerText||'').trim()`)) || ''
    const reloadSession = async () => {
      // 真实保存重开：让 core 从磁盘重新打开当前场次，再刷新页面（等价 6.3 重开控制台）
      const cur = await call('session.current')
      const id = cur && cur.id
      if (!id) throw new Error('session.current 没有当前场次 id')
      await call('session.open', { id })
      await sleep(300)
      await send('Page.reload', { ignoreCache: true })
      await sleep(900)
      await waitReady(40000)
      await sleep(700)
      await enterEditor()
      await sleep(500)
      return id
    }
    const openTplPanel = async () => {
      const visible = await ev(`!!document.querySelector('#tplPanel.on, #tplPanel.open, #tplPanel.show') || (()=>{const e=document.getElementById('tplPanel');if(!e)return false;const r=e.getBoundingClientRect();return r.width>0&&r.height>0})()`)
      if (!visible) await clickSel('#tTpl')
      await sleep(550)
    }
    const closeTplPanel = async () => {
      try { await clickSel('#tplPanelClose') } catch { await ev(`document.getElementById('tplPanelClose')?.click()` ) }
      await sleep(350)
    }
    const setInputValue = async (sel, value) => {
      await ev(`(()=>{const e=document.querySelector(${JSON.stringify(sel)});if(!e)return false;const set=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;set.call(e,${JSON.stringify(value)});e.dispatchEvent(new Event('input',{bubbles:true}));e.dispatchEvent(new Event('change',{bubbles:true}));return true})()`)
    }
    const close = async () => {
      if (closed) return
      closed = true
      try { ws && ws.close() } catch {}
      try { coreSock && coreSock.end() } catch {}
      try { fs.writeFileSync(path.join(rtDir, 'quit.request'), '1') } catch {}
      const until = Date.now() + 9000
      while (Date.now() < until && child.exitCode == null) await sleep(250)
      if (child.exitCode == null) killTree(child.pid)
      await sleep(500)
      // 保留 outDir 里的截图/result；隔离运行目录默认清掉（失败时调用方先保存想看的内容）
      if (!process.env.HC_E2E_KEEP_STAGE) {
        try { fs.rmSync(stageRoot, { recursive: true, force: true, maxRetries: 4, retryDelay: 250 }) } catch {}
      }
    }

    await send('Runtime.enable')
    await send('Page.enable')
    await send('Emulation.setDeviceMetricsOverride', { width: 1482, height: 1000, deviceScaleFactor: 1, mobile: false })
    await waitReady(40000)

    return {
      appDir, out, stageRoot, root, dataDir, rtDir, cdpPort, lanPort,
      child, exceptions, shotErrors, logTail,
      rpc, call, tryCall, state, snapshot, findIdx, getItem, waitUntil,
      send, ev, j, clickSel, clickAt, center, shot, waitReady, enterEditor, selectItem, gotoPage, toast,
      reloadSession, openTplPanel, closeTplPanel, setInputValue, reloadPage: async () => { await send('Page.reload', { ignoreCache: true }); await sleep(900); await waitReady(40000); await sleep(600) },
      close,
    }
  } catch (e) {
    try { ws && ws.close() } catch {}
    try { coreSock && coreSock.end() } catch {}
    try { fs.writeFileSync(path.join(rtDir, 'quit.request'), '1') } catch {}
    await sleep(2000)
    killTree(child.pid)
    throw e
  }
}

export function makeReporter() {
  const checks = []
  const check = (name, cond, detail) => {
    const ok = !!cond
    checks.push({ name, pass: ok, detail: detail == null ? '' : String(detail).slice(0, 900) })
    console.log((ok ? 'PASS  ' : 'FAIL  ') + name + (detail ? '  ' + String(detail).slice(0, 280) : ''))
    return ok
  }
  return { checks, check }
}