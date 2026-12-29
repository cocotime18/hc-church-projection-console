// T02：节目单/场次标题显示口径（纯函数，无副作用）。
// 标题唯一真源 = 当前已加载节目单的 plan.name（snapshot）；不读取 sessions 索引 meta。
export const PLAN_TITLE_FALLBACK = '节目单'

/** 当前场次 id 归一：仅接受字符串；null/undefined/非字符串/纯空白一律视为“无当前场次”返回 ''。 */
export function normalizeCurrentSession(raw: unknown): string {
  return typeof raw === 'string' ? raw.trim() : ''
}

/**
 * 节目单/场次标题唯一显示口径：
 * - 源字符串先 trim；纯空白/非字符串/undefined/null 回退「节目单」；
 * - 有内容则显示 trim 后的完整名称（纯名称、无前缀、不截断）；
 * - 不接收 sessions 索引 meta，也不依赖 currentSession。
 */
export function resolvePlanTitle(raw: unknown): string {
  const text = typeof raw === 'string' ? raw.trim() : ''
  return text || PLAN_TITLE_FALLBACK
}

/**
 * 首页卡片展示名：
 * - 当前已加载场次的卡片（isActive=true）必须与左栏标题一致，使用 resolvePlanTitle(planName)；
 * - 其他卡片维持既有 sessions 元数据展示口径（空显示「未命名」）。
 */
export function homeCardTitle(sessionName: unknown, isActive: boolean, planName: unknown): string {
  if (isActive) return resolvePlanTitle(planName)
  return typeof sessionName === 'string' && sessionName ? sessionName : '未命名'
}