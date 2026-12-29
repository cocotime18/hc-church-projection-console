// T01：素材扫描/缩略图后台状态机（纯函数，供 BgDrawer 与单测共用）
import type { MaterialsStatus } from '../ipc/types'

export type MaterialsPhase = 'idle' | 'scan' | 'commit' | 'thumbs'

export function phaseOf(s?: MaterialsStatus | null): MaterialsPhase {
  const p = String(s?.phase ?? 'idle')
  if (p === 'scan' || p === 'commit' || p === 'thumbs') return p
  return 'idle'
}

export function isScanPhase(s?: MaterialsStatus | null): boolean {
  const p = phaseOf(s)
  return p === 'scan' || p === 'commit'
}

export function isAnyBusyPhase(s?: MaterialsStatus | null): boolean {
  return phaseOf(s) !== 'idle'
}

export const MATERIALS_FRESH_MAX_FAILS = 3
export const MATERIALS_FRESH_STALE_MS = 8000

export interface MaterialsFreshInput {
  connected: boolean
  pollFails: number
  at: number
  now: number
}

/**
 * T01 §4.2.1 fresh 新鲜度（防断线/轮询持续失败导致按钮永久锁死）：
 * - 必须已连接 core；
 * - 连续 poll 失败 < 3 次；
 * - 最近一次有效状态（materialsAt）距 now < 8s。
 * fresh=false 时保留旧 status 仅作展示，不再据此禁用按钮；重连/收到新状态后恢复。
 */
export function isMaterialsFresh({ connected, pollFails, at, now }: MaterialsFreshInput): boolean {
  if (!connected) return false
  const fails = Number.isFinite(pollFails) ? pollFails : 0
  if (fails >= MATERIALS_FRESH_MAX_FAILS) return false
  if (!Number.isFinite(at) || at <= 0) return false
  if (!Number.isFinite(now)) return false
  return now - at < MATERIALS_FRESH_STALE_MS
}

/**
 * 扫描/补缩略图按钮是否应禁用：
 * - starting：materials.scan 启动 RPC 在途（无论 fresh 都锁，最迟由超时/结果落地解锁）；
 * - fresh 且后端处于 scan/commit/thumbs：防互抢禁用；
 * - fresh=false（断线 / 连续失败>=3 / 状态超过 8s 未更新）：自动解锁，允许用户重新发起扫描。
 */
export function scanButtonBusy(s: MaterialsStatus | null | undefined, starting: boolean, fresh = true): boolean {
  return !!starting || (!!fresh && isAnyBusyPhase(s))
}

export interface LifecycleStep {
  /** 本轮 job 从 active 落回 idle：需要刷新列表（并 toast 一次） */
  finalize: boolean
  /** 需要重拉素材清单（thumbs 进行中也周期性刷新封面） */
  reloadLib: boolean
}

/**
 * 后端状态 → 前端幂等收敛：
 * - 唯一真值：后端 status（push 即时 + 2.5s 轮询兜底）；
 * - 首次拿到 idle 基线只记 job，不 finalize（避免重开抽屉重复 toast）；
 * - 之后任意 job 完成（含丢 push 只靠轮询看到 idle）→ finalize 恰好一次；
 * - 同一 job 重复收到 idle 不会重复 finalize。
 */
export class MaterialsLifecycle {
  private baselineDone = false
  private lastFinalizedJob = 0
  private activeJob = 0
  private activePhase: MaterialsPhase = 'idle'

  /** 初始基线：记录当前 job 作为已处理（不触发 finalize/toast） */
  noteBaseline(st?: MaterialsStatus | null): void {
    if (this.baselineDone) return
    this.baselineDone = true
    this.lastFinalizedJob = Number(st?.job ?? 0) || 0
    const p = phaseOf(st)
    if (p !== 'idle') {
      this.activeJob = Number(st?.job ?? 0) || 0
      this.activePhase = p
    }
  }

  onStatus(st: MaterialsStatus): LifecycleStep {
    if (!this.baselineDone) this.noteBaseline(st)
    const p = phaseOf(st)
    const job = Number(st.job ?? 0) || 0
    if (p !== 'idle') {
      this.activeJob = job
      this.activePhase = p
      return { finalize: false, reloadLib: p === 'thumbs' }
    }
    // idle：① job 比基线/上次 finalize 更新；② 本组件亲眼见过该 job 处于 active（重开抽屉时基线 job 就是 active 的也要 finalize）
    let finalize = false
    const observedActive = this.activePhase !== 'idle' && this.activeJob === job
    if (job > this.lastFinalizedJob || observedActive) {
      finalize = true
      this.lastFinalizedJob = Math.max(this.lastFinalizedJob, job)
    }
    this.activePhase = 'idle'
    return { finalize, reloadLib: false }
  }

  get activeJobSeen(): number {
    return this.activeJob
  }

  get finalizedJob(): number {
    return this.lastFinalizedJob
  }
}

/** 哪些素材卡片需要请求后端核验/补缩略图（可视优先懒加载） */
export function needsThumb(it: { id?: string; path?: string; cover?: string; thumbSrc?: string }, errIds?: Set<string>): boolean {
  if (!it || !it.id || !it.path) return false
  if (errIds && errIds.has(String(it.id))) return true
  const cover = String(it.cover ?? '')
  if (!cover) return true
  // 只接受绝对路径（盘符或 / 开头）；旧的相对 cover=thumbs/xx.jpg 一律重生成
  if (!/^(?:[A-Za-z]:[\\/]|\/)/.test(cover)) return true
  // 没有 thumbSrc（旧索引/旧坏图）：让后端校验一次（坏图/黑图会被重建）
  if (!it.thumbSrc) return true
  return false
}

/** 素材卡片缩略图 URL 缓存刷新键：thumbAt 变 → 换 URL + 换 img 元素 */
export function thumbVersion(it: { thumbAt?: number }): number {
  const n = Number(it?.thumbAt ?? 0)
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0
}

/** 可视卡片批量去重、保持输入顺序（后端按传入顺序入高优队列） */
export function uniqIds(ids: string[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const raw of ids) {
    const s = String(raw || '').trim()
    if (!s || seen.has(s)) continue
    seen.add(s)
    out.push(s)
  }
  return out
}