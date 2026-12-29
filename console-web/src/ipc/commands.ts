// hc-core 命令名常量（与 6.3 命令表逐一对应；W2 起由 core_cmd 转发）。
// W4 起补齐日常编辑闭环用到的命令；禁止在组件里直接写裸字符串命令。
export const CMD = {
  // 只读 / 状态
  state: 'state',
  snapshot: 'display.snapshot',
  sessionsList: 'sessions.list',
  templatesList: 'tpl.list',
  settingsGet: 'settings.get',
  styleGet: 'style.get',
  // 场次
  sessionOpen: 'session.open',
  sessionNew: 'session.new',
  sessionCopy: 'session.copy',
  sessionRename: 'session.rename',
  sessionDelMany: 'session.delMany',
  sessionSave: 'session.save',
  planReplace: 'plan.replace',
  sessionSetCover: 'session.setCover',
  sessionClearCover: 'session.clearCover',
  sessionsReorder: 'sessions.reorder',
  // 导航
  navGoto: 'nav.goto',
  navGotoNo: 'nav.gotoNo',
  navPrev: 'nav.pagePrev',
  navNext: 'nav.pageNext',
  navItemPrev: 'nav.itemPrev',
  navItemNext: 'nav.itemNext',
  // 投影
  displayShow: 'display.show',
  displayFreeze: 'display.freeze',
  displayOpen: 'display.open',
  displayClose: 'display.close',
  displayCmd: 'display.cmd',
  displayStatus: 'display.status',
  // 节目单
  itemAddBlank: 'item.addBlank',
  itemAddText: 'item.addText',
  itemAddSong: 'item.addSong',
  itemAddBible: 'item.addBible',
  itemRename: 'item.rename',
  itemDel: 'item.del',
  itemMove: 'item.move',
  itemCopy: 'item.copy',
  itemCut: 'item.cut',
  itemPasteAfter: 'item.pasteAfter',
  itemDelMany: 'item.delMany',
  itemCopyMany: 'item.copyMany',
  itemCutMany: 'item.cutMany',
  secMove: 'sec.move',
  // 页 / 文本
  pageAdd: 'page.add',
  pageCopy: 'page.copy',
  pageCopyMany: 'page.copyMany',
  pagePaste: 'page.paste',
  pageCut: 'page.cut',
  pageCutMany: 'page.cutMany',
  pageDelete: 'page.delete',
  pageMove: 'page.move',
  pageBlocksSet: 'page.blocksSet',
  itemSetText: 'item.setText',
  itemSecOp: 'item.secOp',
  itemAdoptMylib: 'item.adoptMylib',
  itemSetTpl: 'item.setTpl',
  itemSetBg: 'item.setBg',
  itemSetPlaySeq: 'item.setPlaySeq',
  pageLabelSet: 'page.labelSet',
  pageBgSet: 'page.bgSet',
  pageBgColorSet: 'page.bgColorSet',
  // 模板
  tplDefault: 'tpl.default',
  tplApplyAll: 'tpl.applyAll',
  tplSave: 'tpl.save',
  tplCopy: 'tpl.copy',
  tplRename: 'tpl.rename',
  tplDelete: 'tpl.delete',
  // 设置 / 字体库（W5）
  settingsSet: 'settings.set',
  fontsList: 'fonts.list',
  // 背景 / 素材（W5b）
  bgsList: 'bgs.list',
  materialsLoad: 'materials.load',
  materialsSetRoots: 'materials.setRoots',
  materialsScan: 'materials.scan',
  materialsStatus: 'materials.status',
  materialsEnsureThumbs: 'materials.ensureThumbs',
  materialsLayout: 'materials.layout',
  // W9b-2（A10）：素材库管理（分组/移出/排序，6.3 hcMaterials.setgroup/remove/reorder）
  materialsSetGroup: 'materials.setGroup',
  materialsRemove: 'materials.remove',
  materialsReorder: 'materials.reorder',
  // 通知（W5b）
  noticeSet: 'notice.set',
  noticeClear: 'notice.clear',
  noticeGet: 'notice.get',
  // 媒体 / 音乐坞（W5b）
  mediaCmd: 'media.cmd',
  mediaState: 'media.state',
  mediaLocalList: 'media.localList',
  // 样式
  styleSet: 'style.set',
  styleReset: 'style.reset',
  // 保存 / 撤销
  saveNow: 'saveNow',
  undo: 'undo',
  redo: 'redo',
  // 歌库 / 圣经（诗歌本抽屉、圣经窗）
  songsSearch: 'songs.search',
  songsTree: 'songs.tree',
  songsAdd: 'songs.add',
  songsSetLyrics: 'songs.setLyrics',
  songsLibCreate: 'songs.lib.create',
  songsLibDelete: 'songs.lib.delete',
  bibleBooks: 'bible.books',
  bibleChapter: 'bible.chapter',
  bibleSearch: 'bible.search',
  // 首页全局搜索（6.3 runHomeGlobalSearch：场次名 / 节目·歌曲名 / 内容（歌词·经文），跨全部场次）
  searchGlobal: 'search.global',
  // 收件箱（W5d：core-svc 读写 data/inbox/index.json，与 LAN /api/inbox 同一份）
  inboxList: 'inbox.list',
  inboxAccept: 'inbox.accept',
  inboxDismiss: 'inbox.dismiss',
  inboxDelete: 'inbox.delete',
  inboxClear: 'inbox.clear',
  inboxTempEnd: 'inbox.tempEnd',
  // 手机入口（W5e：core-svc 读 data/lan.json → 角色短链，6.3 app/ipc/lan.js lan:info）
  lanInfo: 'lan.info',
  // 手机入口：电脑端给扫码手机发一条顶部提醒（core-svc 写 data/phone-notice.json）
  lanNotify: 'lan.notify',
  // 电脑 ↔ 手机双向聊天记录（core-svc 读 data/phone-chat.jsonl）
  lanChat: 'lan.chat',
  // 节目单（扫码纯展示页）背景设置：core-svc 读写 data/program-bg.json
  programBgGet: 'programBg.get',
  programBgSet: 'programBg.set',
  // 导出 / 导入（W7：core-svc session.exportPect / exportPptx / importPect / importPC，原生文件框走 tauri-plugin-dialog）
  sessionExportPect: 'session.exportPect',
  sessionExportPptx: 'session.exportPptx',
  // W7c 导出菜单：新版工程包 .pcast / 旧版工程包 .pect / 便携包 zip
  sessionExportPcast: 'session.exportPcast',
  sessionExportPectOld: 'session.exportPectOld',
  sessionExportPortable: 'session.exportPortable',
  sessionExportHc: 'session.exportHc',
  sessionExportJson: 'session.exportJson',
  sessionImportPect: 'session.importPect',
  sessionImportPC: 'session.importPC',
  // P1-6：倒计时节目点击重新计时（运行态 cdStart）
  itemCdReset: 'item.cdReset',
  // W9b-P0：6.3 对等补齐（后端命令早已在 core-svc，只差前端接线）
  itemAddVideo: 'item.addVideo',
  itemAddAudio: 'item.addAudio',
  planSplice: 'plan.splice',
  // 2026-12-27 P0-3：整份节目单粘贴 / 节目单改名（6.3 左上角节目单标题菜单；注意不要用 plan.rename——legacy 里是改项名）
  planPasteItems: 'plan.pasteItems',
  planAddItems: 'plan.addItems',
  planSetName: 'plan.setName',
  planMusicDel: 'plan.musicDel',
  // W9c（A5）：内置音乐列表加一首（6.3 addOnlineMusic / addLocalMusic）
  planMusicAdd: 'plan.musicAdd',
  bibleVersions: 'bible.versions',
  bibleVersion: 'bible.version',
  bibleResolve: 'bible.resolve',
  fontsSavePack: 'fonts.savePack',
  // W9b-2（A3）：剪贴板/OCR 加歌（core-svc ocr.addSong：同名用歌库版，否则存「我的歌库」+ 插节目单）
  ocrAddSong: 'ocr.addSong',
  // W9b-2（A1）：媒体播放条（video.cmd → core VideoCmd 事件 → display-svc MediaEngine；item.setMediaOpts 落盘 loop/volume/smartDuck）
  videoCmd: 'video.cmd',
  itemSetMediaOpts: 'item.setMediaOpts',
} as const