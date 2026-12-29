// 播放控制条「循环」按钮状态：单独视频/音频节目读项上的 loop（缺省关）；背景视频默认循环（恒 true），
// 允许在当前页用按钮临时关掉（loopLocal 本地覆盖，切项/切页时清空恢复默认）。
export function mediaLoopOn(isBg: boolean, localOverride: boolean | null, itemLoop: unknown): boolean {
  return localOverride ?? (isBg ? true : !!itemLoop)
}