const { spawn } = require('child_process')
const path = require('path')

class PptHost {
  constructor() {
    this.proc = null
    this.buf = ''
    this.seq = 0
    this.pending = new Map()
    this.lastError = ''
    this.script = path.join(__dirname, 'ppt_server.ps1')
  }

  ensure() {
    if (this.proc && this.proc.exitCode === null) return
    this.proc = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', this.script], {
      windowsHide: true,
      cwd: __dirname,
      stdio: ['pipe', 'pipe', 'pipe']
    })
    this.proc.stdout.setEncoding('utf8')
    this.proc.stderr.setEncoding('utf8')
    this.buf = ''
    this.proc.stdout.on('data', chunk => this.onData(chunk))
    this.proc.stderr.on('data', chunk => {
      const text = String(chunk || '').trim()
      if (text) this.lastError = text.slice(0, 500)
    })
    this.proc.on('error', err => {
      this.lastError = String(err && err.message || err)
      this.failAll('PPT 服务启动失败：' + this.lastError)
    })
    this.proc.on('exit', (code) => {
      this.lastError = this.lastError || ('PPT 服务已退出（代码 ' + code + '）')
      this.failAll(this.lastError)
      this.proc = null
    })
  }

  onData(chunk) {
    this.buf += chunk
    let idx
    while ((idx = this.buf.indexOf('\n')) >= 0) {
      const line = this.buf.slice(0, idx).replace(/\r$/, '').replace(/^\uFEFF/, '').trim()
      this.buf = this.buf.slice(idx + 1)
      if (!line || line[0] !== '{') continue
      let msg
      try { msg = JSON.parse(line) } catch (e) { continue }
      const waiter = this.pending.get(msg.id)
      if (!waiter) continue
      this.pending.delete(msg.id)
      clearTimeout(waiter.timer)
      if (msg.ok) waiter.resolve(msg.data)
      else waiter.reject(new Error(msg.error || 'PPT 操作失败'))
    }
  }

  failAll(error) {
    for (const [, waiter] of this.pending) {
      clearTimeout(waiter.timer)
      waiter.reject(new Error(error))
    }
    this.pending.clear()
  }

  request(cmd, args = {}, timeoutMs = 45000) {
    this.ensure()
    return new Promise((resolve, reject) => {
      if (!this.proc || !this.proc.stdin.writable) {
        reject(new Error(this.lastError || 'PPT 服务不可用'))
        return
      }
      const id = ++this.seq
      const timer = setTimeout(() => {
        this.pending.delete(id)
        reject(new Error('PPT 操作超时，请稍后重试'))
      }, timeoutMs)
      this.pending.set(id, { resolve, reject, timer })
      try {
        this.proc.stdin.write(JSON.stringify({ id, cmd, args }) + '\n', 'utf8')
      } catch (err) {
        clearTimeout(timer)
        this.pending.delete(id)
        reject(err)
      }
    })
  }

  close() {
    if (!this.proc) return
    const proc = this.proc
    try { proc.stdin.write(JSON.stringify({ id: ++this.seq, cmd: 'quit', args: {} }) + '\n', 'utf8') } catch (e) {}
    try { proc.stdin.end() } catch (e) {}
    setTimeout(() => {
      try { if (proc.exitCode === null) proc.kill() } catch (e) {}
    }, 1200)
  }
}

module.exports = new PptHost()
