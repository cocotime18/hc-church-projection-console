// 2026-12-29：PPT 播放与投影舞台隔离守卫。
// 放映时让投影窗退到 PPT 下方并停舞台媒体（display.cmd ppt-hold）；放映结束/失败后恢复（ppt-resume）。
// 只记录“是否已让位”，实际发命令由 stores/ppt.ts 负责；命令失败可 rollback，让下一轮轮询重试。
export type PptStageEffect = 'hold' | 'resume' | null

export class PptStageGuard {
  private held = false

  /** 是否处于让位状态（PPT 播放/启动中） */
  get active(): boolean {
    return this.held
  }

  /**
   * 同步放映状态：
   * - 未让位且开始播放 → 'hold'
   * - 已让位且停止播放 → 'resume'
   * - 其余（重复 playing=true / playing=false 未让位）→ null
   */
  syncPlaying(playing: boolean): PptStageEffect {
    if (playing && !this.held) {
      this.held = true
      return 'hold'
    }
    if (!playing && this.held) {
      this.held = false
      return 'resume'
    }
    return null
  }

  /** display.cmd 失败时回滚本地标记，使轮询下一拍重试（返回应恢复到的 active 值） */
  rollback(active: boolean): void {
    this.held = active
  }

  /** 仅测试重置用 */
  reset(): void {
    this.held = false
  }
}