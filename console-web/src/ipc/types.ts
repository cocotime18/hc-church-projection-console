// hc-core 契约的前端类型（与 core 的 JSON 输出对齐；W2 起由真实响应填充）。

export interface Resp<T = unknown> {
  ok: boolean
  result?: T
  error?: { code: string; message: string } | null
}

export interface SessionInfo {
  id: string
  name: string
  /** "2026-12-21 12:29" 字符串（sessions.list 原样） */
  at: string
  count: number
  thumb?: string
  thumbAt?: number
  /** P0-5：封面绝对路径（sessions.list 补出，给 convertFileSrc 用） */
  thumbFile?: string
  src?: string
}

/** sessions.list 的返回值：{current, list} */
export interface SessionsPayload {
  current?: string | null
  list: SessionInfo[]
}

export interface PlanItem {
  name?: string
  type?: string
  ref?: string
  lines?: string[]
  sections?: { no?: number; label?: string; lines?: string[]; from?: string; [k: string]: unknown }[]
  verses?: { ref?: string; t?: string }[]
  pageBgs?: string[]
  /** 播放顺序编排（6.3 item.playSeq）：页下标数组，允许重复页；空=按普通页序 */
  playSeq?: number[]
  bg?: string
  tpl?: string
  tplId?: number
  [k: string]: unknown
}

export interface Plan {
  name?: string
  items: PlanItem[]
}

export interface StateItem {
  name: string
  type: string
  pageCount: number
}

export interface MusicEntry {
  order?: number
  title: string
  src?: string
}

/** `state` 命令返回的摘要（截取界面需要的字段；键名与 core 输出一致） */
/** state.media（core 的 MediaState 摘要 + bgm 明细，媒体坞用） */
export interface MediaBgm {
  path?: string | null
  title?: string
  playing?: boolean
  position_ms?: number
  duration_ms?: number
  volume?: number
  loop?: boolean
  ducked?: boolean
  smart_mode?: string
  speaking?: boolean
  holding?: boolean
  mic?: string
  effective_volume?: number
  duck_level?: number
}

export interface MediaStateLite {
  target?: string
  title?: string
  playing?: boolean
  position_ms?: number
  volume?: number
  ducked?: boolean
  bgm?: MediaBgm | null
}

/** state.notice（NoticeState：text + until_ms；无通知时 null） */
export interface NoticeLite {
  text?: string
  until_ms?: number
}

/** W9b-2（A1）：节目媒体状态（display-svc `display.videoState` → core `VideoState` 事件 → 界面媒体条） */
export interface VideoMediaState {
  /** 当前节目项的原始媒体路径（和 store.plan.items[itemIndex].src 比对，防切项时旧状态串台） */
  src?: string
  has_video?: boolean
  kind?: string
  paused?: boolean
  position_ms?: number
  duration_ms?: number
  volume?: number
  loop?: boolean
  smart_duck?: boolean
  /** off / nomac / listening / speaking */
  duck_state?: string
  /** A1：运行时避让音量百分比（0–70，默认 10） */
  duck_vol?: number
}

export interface UiState {
  name: string
  revision: number
  dirty: boolean
  itemCount: number
  itemIndex: number
  itemName: string
  itemType: string
  pageIndex: number
  pageCount: number
  currentSession: string
  items: StateItem[]
  itemTpl?: string
  musicList?: MusicEntry[]
  media?: MediaStateLite | null
  notice?: NoticeLite | null
  /** 投影状态摘要（state.display：是否开着投影、是否冻结当前投影页） */
  display?: { open?: boolean; frozen?: boolean; seq?: number; monitor?: number | null } | null
  /** W9b-2（A1）：节目媒体状态（state.video / 桥推 video；媒体播放条用） */
  video?: VideoMediaState | null
}

/** 模板里的单份样式（标题/主体，字段全可选，与 hc-model::Style 对齐） */
export interface TplStyle {
  fs?: number
  scale?: number
  color?: string
  shadow?: number
  bgColor?: string
  bgAlpha?: number
  font?: string
  posX?: number
  posY?: number
  align?: string
  lineHeight?: number
  dim?: number
  titleOn?: boolean
  bold?: boolean
  [k: string]: unknown
}

export interface UiTemplate {
  id?: number
  name: string
  kind: string
  bg?: string
  at?: number
  fixed?: boolean
  custom?: boolean
  use?: string
  langs?: Record<string, { title?: TplStyle; body?: TplStyle }>
  [k: string]: unknown
}

/** fonts.list 项（hc-library::fonts） */
export interface UiFont {
  family: string
  file: string
  name: string
  size: number
  system?: boolean
}

/** lan.info（W5e 手机入口）：6 条角色短链（6.3 app/ipc/lan.js ROLES） */
export interface HpLink {
  key: string
  path: string
  label: string
  hint: string
  url: string
}
export interface LanInfo {
  ok: boolean
  ip?: string
  port?: number
  links?: HpLink[]
  error?: string
}

/** 收件箱条目（data/inbox/index.json：hc-service lan.rs /api/inbox 写入，core-svc inbox.* 读） */
export interface InboxItem {
  id: string
  kind: 'text' | 'file' | string
  fileKind?: string
  from?: string
  ts?: string | number
  bytes?: number
  status?: 'unread' | 'accepted' | string
  acceptedAt?: string
  name?: string
  text?: string
  file?: string
  role?: string
}

/** settings.get/set（hc-model::Settings） */
export interface SettingsData {
  scale?: number
  font?: string
  defaultTpl?: Record<string, string>
  [k: string]: unknown
}

export interface Snapshot {
  plan: Plan
  itemIndex: number
  pageIndex: number
  settings?: Record<string, unknown>
}

/** T01：素材扫描/缩略图后台任务状态（core MaterialsStatus 事件 + materials.status 定时兜底） */
export interface MaterialsStatus {
  phase: 'idle' | 'scan' | 'commit' | 'thumbs' | string
  job: number
  scanned: number
  accepted: number
  kept: number
  duplicates: number
  removed: number
  hashed: number
  hashTotal: number
  thumbTotal: number
  thumbDone: number
  thumbFailed: number
  queuedHi: number
  queuedLo: number
  startedAt: number
  updatedAt: number
  finishedAt: number
  lastError?: string | null
  lastResult?: { scanned?: number; accepted?: number; kept?: number; duplicates?: number; removed?: number } | null
  recent?: { id?: string; ok?: boolean; cover?: string; error?: string }[]
}

/** core → 前端推送（Tauri event `core://push`） */
export type UiMsg =
  | { kind: 'state'; data: UiState | null }
  | { kind: 'video'; data: VideoMediaState | null }
  /** 2026-12-25：控制台预览视频「智能音量避让」本地麦克风状态（hc-console-ui micwatch_set 命令 → core://push） */
  | { kind: 'mic'; data: { available?: boolean; speaking?: boolean } }
  | { kind: 'materials'; data: MaterialsStatus | null }
  | { kind: 'sessions'; data: SessionsPayload }
  | { kind: 'templates'; data: UiTemplate[] }
  | { kind: 'snapshot'; data: Snapshot }
  | { kind: 'toast'; data: { text: string; level?: string } }
  | { kind: 'recovered'; data: { from_disk?: boolean } }
  | { kind: 'connected'; data: boolean }
  /** P2-2：导入/导出进度（core TransferProgress → bridge 转 core://push） */
  | { kind: 'transfer'; data: { dir?: 'export' | 'import' | string; pct?: number; msg?: string } }
  /** 宿主全局热键 Alt+1~9：按段落 no 跳段（编辑台/输入框里由前端忽略） */
  | { kind: 'hotkey'; data: { no: number } }