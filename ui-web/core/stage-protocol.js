'use strict';
/* stage.v1：控制台 → 投屏的唯一消息契约。
 *
 * 为什么要有它：
 *   原来的 display:update 直接把 payload 丢给投屏。快速连点 10 次切歌时，
 *   IPC/局域网 WebSocket/轮询三条路可能乱序；旧帧后到就会把新画面盖掉。
 *   重连时投屏也不知道自己拿到的是不是最新一帧。
 *
 * 兼容策略：
 *   - 新消息带 protocol/seq/sessionRevision，payload 仍是原来的完整画面，不改 UI；
 *   - 投屏收到旧格式（没有 protocol）且还没见过新帧时照常 apply；
 *     一旦见过 stage.v1，旧格式无法排序，直接丢弃；
 *   - 投屏应用成功后回 ACK，主进程记录并转给控制台诊断。
 */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory()
  else root.HCStageProtocol = factory()
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  var PROTOCOL = 'stage.v1'
  var SCHEMA_VERSION = 1

  function isObject (v) { return !!v && typeof v === 'object' }

  function isEnvelope (m) {
    return isObject(m) && m.protocol === PROTOCOL && isObject(m.payload)
  }

  function seqOf (m) {
    if (!isObject(m)) return 0
    var n = Number(m.seq)
    return Number.isFinite(n) && n > 0 ? n : 0
  }

  function make (payload, meta) {
    meta = meta || {}
    var seq = Number(meta.seq) || 0
    var rev = Number(meta.sessionRevision) || 0
    var item = meta.itemIndex
    var page = meta.pageIndex
    return {
      protocol: PROTOCOL,
      schemaVersion: SCHEMA_VERSION,
      seq: seq,
      sessionRevision: rev,
      itemIndex: Number.isFinite(Number(item)) ? Number(item) : null,
      itemName: String(meta.itemName == null ? '' : meta.itemName),
      pageIndex: Number.isFinite(Number(page)) ? Number(page) : null,
      // P2-4 投影租约：这一帧是谁推的。没有它就是老格式，投屏侧按老规则处理。
      owner: String(meta.owner == null ? '' : meta.owner),
      sentAt: Number(meta.sentAt) || Date.now(),
      payload: payload
    }
  }

  function unwrap (m) {
    return isEnvelope(m) ? m.payload : m
  }

  /* 旧格式（没有 protocol）在还没见过新帧时继续接收；一旦见过 stage.v1，
     旧格式就视为“无法排序的历史帧”丢弃，避免它盖掉新画面。 */
  function shouldApply (m, lastSeq) {
    var seen = Number(lastSeq) || 0
    if (!isEnvelope(m)) return seen === 0
    var seq = seqOf(m)
    if (!seq) return seen === 0
    return seq > seen
  }

  function isNewer (m, lastSeq) {
    return shouldApply(m, lastSeq)
  }

  function makeAck (m, who, extra) {
    var a = {
      protocol: PROTOCOL,
      schemaVersion: SCHEMA_VERSION,
      seq: seqOf(m),
      sessionRevision: isObject(m) ? (Number(m.sessionRevision) || 0) : 0,
      display: String(who || ''),
      at: Date.now(),
      ok: true
    }
    if (isObject(extra)) {
      for (var k in extra) if (Object.prototype.hasOwnProperty.call(extra, k)) a[k] = extra[k]
    }
    return a
  }

  return {
    PROTOCOL: PROTOCOL,
    SCHEMA_VERSION: SCHEMA_VERSION,
    isEnvelope: isEnvelope,
    seqOf: seqOf,
    make: make,
    unwrap: unwrap,
    shouldApply: shouldApply,
    isNewer: isNewer,
    makeAck: makeAck
  }
})
