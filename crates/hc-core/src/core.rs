//! `AppCore`：唯一状态机（docs/03 §1.5）。P2 范围：导航 / 编辑 / 模板 / 场次 / 设置 / 通知 / 撤销重做。

use crate::events::Event;
use hc_base::err::{HcError, Result};
use hc_base::ids::{gen_id, now_ms};
use hc_base::time::now_local;
use hc_library::{BibleHit, BibleRef, Library, SongHit};
use hc_model::{
    build_pages, ensure_plan_templates, page_content, resolve_for, BibleBook, ItemKind, LangStyles,
    NoticeState, PageContent, PageRole, Plan, PlanItem, Section, SessionFile, SessionMeta,
    SessionsIndex, Settings, Style, Template, V2Page,
};
use hc_store::Store;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::Arc;

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// 背景是否为图片文件（图片背景的海报就是它自己；视频背景查背景库 `thumb`）。
fn bg_is_image(bg: &str) -> bool {
    let p = bg.trim().trim_end_matches(['/', '\\']).to_lowercase();
    p.rsplit_once('.').is_some_and(|(_, e)| {
        matches!(
            e,
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "jfif" | "jpe"
        )
    })
}

/// 写 `pageBgThumbs[page]`，与 `pageBgs` 下标对齐（旧版缩略图口径：页墙/预览/静态背景兜底用）。
fn set_page_bg_thumb(it: &mut PlanItem, page: usize, thumb: &str) {
    let arr = it
        .fields
        .entry("pageBgThumbs")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(a) = arr {
        while a.len() <= page {
            a.push(Value::String(String::new()));
        }
        a[page] = Value::String(thumb.to_string());
    }
}

/// P8-5：一页画面的纯文本（提词器 currentText / nextText 用）：优先 `lines`，逐字块页面拼 `blocks[].text`。
fn page_text_of(pc: &PageContent) -> String {
    let joined = pc.lines.join("\n");
    if !joined.trim().is_empty() {
        return joined;
    }
    let mut parts: Vec<String> = Vec::new();
    for b in &pc.blocks {
        if let Some(t) = b.get("text").and_then(Value::as_str) {
            if !t.trim().is_empty() {
                parts.push(t.to_string());
            }
        }
    }
    parts.join("\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleTarget {
    Body,
    Title,
}

impl StyleTarget {
    fn field(self) -> &'static str {
        match self {
            StyleTarget::Body => "style",
            StyleTarget::Title => "titleStyle",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    // 导航
    NavItemPrev,
    NavItemNext,
    NavPagePrev,
    NavPageNext,
    NavGoto {
        item: Option<usize>,
        page: Option<usize>,
    },
    NavGotoNo(u8),
    // 节目项
    ItemAddSong {
        name: String,
        sections: Vec<Section>,
        /// 来源歌库名（诗歌本抽屉「我的歌库」添加时传入，用于中栏改词只回写我的歌库；内置/未知=None）。
        lib: Option<String>,
    },
    ItemAddBible {
        name: String,
        verses: Vec<Value>,
    },
    ItemAddText {
        name: String,
        lines: Vec<String>,
    },
    ItemAddBlank,
    ItemAddAudio {
        name: String,
        src: String,
    },
    ItemAddVideo {
        name: String,
        src: String,
        /// A2：在线视频直链（6.3 addOnlineVideo 的 `online:true`）
        online: bool,
    },
    ItemDel {
        index: usize,
    },
    ItemMove {
        from: usize,
        to: usize,
    },
    ItemRename {
        index: usize,
        name: String,
    },
    ItemSetText {
        index: usize,
        page: usize,
        text: String,
    },
    /// 6.3 歌曲行右侧小方框：给某一页直接写编号/备注（Alt+数字 按这个标记跳页）。
    PageLabelSet {
        index: usize,
        page: usize,
        label: String,
    },
    ItemCopy {
        index: usize,
    },
    ItemCut {
        index: usize,
    },
    ItemPasteAfter {
        index: usize,
    },
    /// 节目单多选：批量删除 / 批量复制 / 批量剪切（indices 为当前节目项下标，去重排序后一次性移除）。
    ItemDelMany {
        indices: Vec<usize>,
    },
    ItemCopyMany {
        indices: Vec<usize>,
    },
    ItemCutMany {
        indices: Vec<usize>,
    },
    PlanClear,
    PlanNewService {
        name: String,
    },
    PlanSplice {
        song: String,
        at: Option<usize>,
    },
    /// 整份节目单粘贴（2026-12-27 P0-3，6.3 pasteWholePlan 对位）：用剪贴板里的节目项整体替换当前 `plan.items`
    /// （保留当前 `plan.name`）；新项按载入口径归一（模板/样式/逐页字块补齐），可撤销。
    PlanPasteItems {
        items: Vec<Value>,
    },
    /// 收藏加载（2026-12-28）：把收藏里的一个或多个节目项追加到当前节目单末尾（at 可指定插入位置），
    /// 保留现有项、可撤销，并把光标切到新增的第一项第 0 页（相当于复制粘贴中转站）。
    PlanAddItems {
        items: Vec<Value>,
        at: Option<usize>,
    },
    /// 节目单改名（2026-12-27 P0-3，6.3 applyPlanName 对位）：有当前场次 → 场次索引/场次文件/`plan.name`
    /// 一起改（沿用 session.rename 口径）；无场次 → 只改内存 `plan.name`（保存时随场次落盘）。空名报错。
    PlanSetName {
        name: String,
    },
    /// LAN/手机端整单写入（/api/plan、/api/plan/item）：把手机提交的节目单落到 core 内存并保存，
    /// 让桌面 UI/投屏立即看到，而不是只写 plan.json 造成两端不一致。
    PlanReplace {
        plan: Value,
    },
    /// P1-6：倒计时节目「重新从原秒数计时」：只改 `item.cdStart` 运行态时间戳，不落盘也不置 dirty。
    /// 传 start_ms（空则用当前毫秒）；hc-stage 的 RenderDoc 据此实时算剩余秒数，预览与投影同步。
    ItemCdReset {
        item: usize,
        start_ms: Option<i64>,
    },
    SecMove {
        item: usize,
        from: usize,
        to: usize,
    },
    PageAdd {
        item: usize,
    },
    /// 歌词区行级操作（6.3 03-lyrics / 02-schedule addBlankAfter / deleteSecRow / splitPageAtCaret / mergePageIntoPrev / pasteSecRow）：
    /// op = addBlank | delete | split | merge | paste；page 为含歌名页的页下标（poem 歌词页 p>=1）。
    /// split/paste 用 text 作为当前页（或粘贴内容）；split 用 after 作新页文字；merge 的 text 可选（当前页最新文字）。
    ItemSecOp {
        index: usize,
        page: usize,
        op: String,
        text: Option<String>,
        after: Option<String>,
    },
    /// P0-3（6.3 adoptFrontSongIntoMyLib）：把当前还没有歌库出处的诗歌存进我的歌库。
    /// 同名 0 首→新建；同名 1 首→改写歌词并挂接；同名多首→报错让用户改名。
    ItemAdoptMylib {
        index: usize,
        lib: Option<String>,
    },
    PageBgSet {
        item: usize,
        page: usize,
        bg: String,
    },
    /// 单页纯色底衬（`pageBgColors[i]`，P7-5 背景抽屉；空串=清掉用节目 bgColor）。
    PageBgColorSet {
        item: usize,
        page: usize,
        color: String,
    },
    /// 单页自由排版块（`pageTextBlocks[page]`，P7-8 逐字编辑；传空数组=清掉该页块回落 lines）。
    PageBlocksSet {
        item: usize,
        page: usize,
        blocks: Vec<Value>,
    },
    /// 复制单页到内部页面剪贴板（6.3 `copyPageCard`；仅 poem/text 的页面，可跨节目粘贴）。
    PageCopy {
        item: usize,
        page: usize,
    },
    /// 把页面剪贴板里的页粘到指定页后面（6.3 `pastePageCard`；同类型 poem/text 才能粘）。
    PagePaste {
        item: usize,
        page: usize,
    },
    /// 剪切单页（6.3 页面视图 Ctrl+X：复制进页面剪贴板后删除该页；可撤销）。
    PageCut {
        item: usize,
        page: usize,
    },
    /// 批量复制页（6.3 `copyPageCards([...ids])`：页面视图多选 / Ctrl+A 后 Ctrl+C）。
    PageCopyMany {
        item: usize,
        pages: Vec<usize>,
    },
    /// 批量剪切页（6.3 页面视图 Ctrl+X 多选：整页快照进剪贴板后删除；可撤销）。
    PageCutMany {
        item: usize,
        pages: Vec<usize>,
    },
    /// 删除页（6.3 `deletePageCards`：单页/多选 Delete、右键删除；可撤销）。
    PageDelete {
        item: usize,
        pages: Vec<usize>,
    },
    /// 页卡上移/下移一位（6.3 `moveSecPage`：页卡右键菜单；可撤销）。
    PageMove {
        item: usize,
        from: usize,
        to: usize,
    },
    // 样式
    StyleSet {
        item: usize,
        target: StyleTarget,
        style: Style,
    },
    StyleReset {
        item: usize,
        target: StyleTarget,
    },
    // 项 / 模板
    ItemSetTpl {
        index: usize,
        tpl: String,
    },
    ItemSetBg {
        index: usize,
        bg: String,
    },
    /// 手动编排当前节目播放顺序（`item.playSeq` = 页下标数组；空=清掉恢复普通翻页）。
    ItemSetPlaySeq {
        index: usize,
        seq: Vec<usize>,
    },
    /// 内置音乐列表：删掉第 index 首（`plan.musicList`，删后重排 order；同 6.3 removeMusicAt）。
    MusicDel {
        index: usize,
    },
    /// A5：内置音乐列表加一首（6.3 addOnlineMusic / addLocalMusic）：`plan.musicList` 末尾追加 `{order,title,src[,online]}`。
    MusicAdd {
        title: String,
        src: String,
        online: bool,
    },
    TplSave {
        template: Template,
    },
    TplDelete {
        name: String,
    },
    TplRename {
        from: String,
        to: String,
    },
    TplCopy {
        from: String,
        to: String,
    },
    TplDefault {
        kind: String,
        name: String,
    },
    /// 把该类「默认模板」（`settings.defaultTpl[kind]`）套到所有同类节目（覆盖 style/titleStyle）。
    /// 旧版 `tpl.applyAll {kind}`：song 类含 text 节目；未设默认模板时报错。
    TplApplyAll {
        kind: String,
    },
    ComboSave {
        name: String,
        item: usize,
    },
    ComboApply {
        name: String,
        item: usize,
    },
    ComboDel {
        name: String,
    },
    // 资料库（P2-7；歌库/经文/标签/我的歌库）
    SongAdd {
        name: String,
        sections: Vec<Section>,
        /// 旧 `songs.add {lib?}`：缺省「默认歌库」。
        lib: Option<String>,
    },
    /// P8-1 收尾：旧 `plan.setText`（歌曲改 sections / 文本改 lines；经文拒绝）。
    ItemSetBody {
        index: usize,
        sections: Option<Vec<Section>>,
        lines: Option<Vec<String>>,
    },
    /// P8-1 收尾：旧 `item.use {i?, use}`（挂/摘用途）。
    ItemUse {
        index: usize,
        tag: String,
    },
    /// P8-1 收尾：旧 `tpl.use {name?, use}`（给模板挂/摘用途）。
    TplUse {
        name: Option<String>,
        tag: String,
    },
    SongSetLyrics {
        id: i64,
        sections: Vec<Section>,
    },
    SongsLibCreate {
        name: String,
    },
    SongsLibDelete {
        id: String,
    },
    MyLibReload,
    TagsAdd {
        name: String,
    },
    TagsRename {
        from: String,
        to: String,
    },
    TagsDel {
        name: String,
    },
    // 设置 / 通知 / 外部
    SettingsSet {
        settings: Settings,
    },
    NoticeSet {
        text: String,
    },
    NoticeClear,
    Media {
        action: String,
        target: String,
        args: Value,
    },
    /// media-svc 上报的当前媒体状态（内存态：崩溃重启恢复 + 界面查询用；P6-4）。
    MediaStateSet {
        state: Value,
    },
    Display {
        action: String,
        monitor: Option<usize>,
    },
    /// W9b-2（A1）：媒体播放条 → 投影窗（视频/音频节目的 播放暂停/跳转/循环/音量/停止）
    VideoCmd {
        action: String,
        value: Option<f64>,
    },
    /// W9b-2（A1）：投影窗上报的节目媒体状态（内存态；state.video 给界面媒体条）
    VideoStateSet {
        state: Value,
    },
    /// W9b-2（A1）：给节目视频/音频项写播放选项（6.3 item.loop / volume / smartDuck 原样落盘）
    ItemSetMediaOpts {
        index: usize,
        loop_on: Option<bool>,
        volume: Option<f64>,
        smart_duck: Option<bool>,
    },
    /// 切屏：只改投影上屏的 (item,page)，不改编辑光标；None 清回跟随编辑页
    DisplayShow {
        item: Option<usize>,
        page: Option<usize>,
    },
    /// T04：冻结/解冻投影当前页（只锁投影输出光标，不影响编辑/预览/内容播放；不落盘）
    DisplayFreeze {
        frozen: bool,
    },
    // 保存 / 撤销
    SaveNow,
    Undo,
    Redo,
    // 场次
    SessionNew {
        name: String,
    },
    /// 复制场次（6.3 core/sessions.js create({copyOf})）：深拷贝源场次 plan，新 id，名字默认「源名 副本」。
    SessionCopy {
        id: String,
        name: Option<String>,
    },
    SessionOpen {
        id: String,
    },
    SessionRename {
        id: String,
        name: String,
    },
    SessionSave,
    SessionDel {
        ids: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct StateSnapshot {
    pub plan: Plan,
    pub templates: Vec<Template>,
    pub settings: Settings,
    pub sessions: SessionsIndex,
    pub current_session: Option<String>,
    pub item_index: usize,
    pub page_index: usize,
    pub dirty: bool,
    pub revision: i64,
    pub notice: Option<NoticeState>,
}

#[derive(Clone)]
struct UndoEntry {
    plan: Plan,
    templates: Vec<Template>,
    item_index: usize,
    page_index: usize,
    dirty: bool,
}

const UNDO_MAX: usize = 50;

/// 页面剪贴板（6.3 `pageClip` 同口径，内存态）：每页深拷贝按页存的数组（+ 歌曲段落）。
#[derive(Clone, Debug, Default)]
struct PageClip {
    item_type: String,
    pages: Vec<Value>,
}

pub struct AppCore {
    store: Store,
    plan: Plan,
    templates: Vec<Template>,
    settings: Settings,
    sessions: SessionsIndex,
    current_session: Option<String>,
    item_index: usize,
    page_index: usize,
    dirty: bool,
    revision: i64,
    notice: Option<NoticeState>,
    /// media-svc 最近一次上报的 `MediaState`（P6-4；默认 null）。
    media_state: Value,
    /// W9b-2（A1）：投影窗最近一次上报的节目媒体状态（display.videoState；媒体条用；默认 null）。
    video_state: Value,
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    /// 节目项剪贴板：支持多选批量复制/剪切（空 = 剪贴板为空）。
    clip: Vec<PlanItem>,
    /// 页面剪贴板：单页复制/剪切/粘贴（6.3 页面视图 Ctrl+C/V/X；与节目项剪贴板互相独立）。
    page_clip: Option<PageClip>,
    stage_seq: u64,
    library: Library,
    /// P8-1 收尾：旧 API 的界面态（用途筛选 / 首页批量管理 / 自由编辑开关）。
    use_filter: String,
    home_manage: bool,
    home_picked: Vec<String>,
    home_visible: bool,
    free_edit: bool,
    // B4：投影窗状态持久化 + 回执/状态 + core 侧投影租约
    display_open: bool,
    display_monitor: Option<usize>,
    display_acked_seq: u64,
    display_width: u32,
    display_height: u32,
    proj_lease_owner: String,
    proj_lease_expires_ms: i64,
    /// 切屏投影独立光标（不影响编辑 item_index/page_index）
    display_item: Option<usize>,
    display_page: Option<usize>,
    /// T04：投影冻结 = 只锁定投影输出当前 (item,page)，内容/媒体照常；内存态，不落盘
    display_frozen: bool,
    display_frozen_cursor: Option<(usize, usize)>,
    /// 播放顺序编排游标（6.3 `HC.seqCursor`）：`(item 下标, 编排位置)`；同一页可在编排里出现多次，按位置记
    seq_cursor: Option<(usize, usize)>,
}

fn blank_plan(name: &str) -> Plan {
    Plan {
        version: json!(2),
        name: name.to_string(),
        updated: Value::String(now_local()),
        items: Vec::new(),
        music_list: None,
        from: Value::Null,
        extra: Map::new(),
    }
}

fn template_kind_for(item: &PlanItem) -> Option<&'static str> {
    match item.kind() {
        ItemKind::Bible => Some("bible"),
        ItemKind::Poem => Some("song"),
        // 普通文本、通知、倒计时和媒体节目不继承歌曲模板。
        ItemKind::Text if item.is_song_text() => Some("song"),
        _ => None,
    }
}

/// 旧版 `isSongText` 记忆与 `poemSections` 派生：文本项识别为歌词后写 `songLike=true`，
/// 并把首行（歌名页）之后的每一行拆成 `{label:"",lines:[...]}` 段落结构。
fn annotate_song_text(item: &mut PlanItem) {
    if item.kind() != ItemKind::Text || !item.is_song_text() {
        return;
    }
    item.set("songLike", json!(true));
    let Some(arr) = item.get_array("lines").cloned() else {
        return;
    };
    let secs: Vec<Value> = arr
        .iter()
        .skip(1)
        .filter_map(Value::as_str)
        .map(|line| {
            let lines: Vec<String> = line
                .split('\n')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            json!({"label": "", "lines": lines})
        })
        .filter(|s| {
            s.get("lines")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        })
        .collect();
    item.set("poemSections", json!(secs));
}

fn finish_new_item(item: &mut PlanItem) {
    if item.get("v2Pages").is_none() {
        let pages = build_pages(item);
        if let Ok(v) = serde_json::to_value(&pages) {
            item.set("v2Pages", v);
        }
    }
    if item.kind() == ItemKind::Poem {
        rebuild_poem_pages(item);
    }
}

/// 用节目自己的 style / titleStyle 生成歌曲页的起手文字块（坐标来自模板的 posX / posY）。
/// 关键：page_content 只要看到非空 pageTextBlocks 就按自由块渲染，不再走贴底默认排版；
/// 新歌如果只写 style 不生成字块，投影上正文仍会贴底（表现为模板位置没继承）。
fn song_text_block_from_style(st: &Style, role: &str, text: &str, default_fs: f64) -> Value {
    let mut o = Map::new();
    o.insert("type".to_string(), Value::String("text".to_string()));
    o.insert("role".to_string(), Value::String(role.to_string()));
    let px = (st.pos_x_or() as f64).clamp(0.0, 49.0);
    let py = st.pos_y_or() as f64;
    set_block_num(&mut o, "x", px);
    set_block_num(&mut o, "y", py);
    set_block_num(&mut o, "w", 100.0 - px * 2.0);
    let fs = st
        .fs
        .as_ref()
        .and_then(|n| n.as_f64())
        .filter(|x| *x > 0.0)
        .unwrap_or(default_fs);
    set_block_num(&mut o, "fs", fs);
    let lh = st
        .line_height
        .as_ref()
        .and_then(|n| n.as_f64())
        .filter(|x| *x > 0.0)
        .unwrap_or(1.2);
    set_block_num(&mut o, "lh", lh);
    let col = st
        .color
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "#ffffff".to_string());
    o.insert("color".to_string(), Value::String(col));
    let align = st
        .align
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "center".to_string());
    o.insert("align".to_string(), Value::String(align));
    let font = st
        .font
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Microsoft YaHei".to_string());
    o.insert("font".to_string(), Value::String(font));
    o.insert("bold".to_string(), Value::Bool(st.bold.unwrap_or(false)));
    if !text.is_empty() {
        o.insert("text".to_string(), Value::String(text.to_string()));
    }
    Value::Object(o)
}

fn style_from_item_field(item: &PlanItem, key: &str) -> Style {
    item.get(key)
        .and_then(|v| serde_json::from_value::<Style>(v.clone()).ok())
        .unwrap_or_else(Style::default_body)
}

/// 按页存的数组随段落一起搬（sec.move 用）：`from_page/to_page` 是页下标（含歌名页，0 起）。
/// 只搬存在的数组，长度不够的跳过（之后由 seed 补齐）。
fn move_page_arrays(item: &mut PlanItem, from_page: usize, to_page: usize) {
    if from_page == to_page {
        return;
    }
    const KEYS: &[&str] = &[
        "pageBgs",
        "pageBgThumbs",
        "pageBgColors",
        "pageImages",
        "pageTextBlocks",
        "pageColors",
        "pageTexts",
        "pageThumbs",
        "lineLabels",
        "pageNos",
    ];
    for key in KEYS {
        let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) else {
            continue;
        };
        if from_page >= arr.len() || to_page >= arr.len() {
            continue;
        }
        let v = arr.remove(from_page);
        arr.insert(to_page, v);
    }
}

/// 6.3 `PAGE_CLIP_KEYS`：按页存的数组，复制/粘贴/剪切单页时逐页整体搬。
const PAGE_CLIP_KEYS: &[&str] = &[
    "lines",
    "pageTextBlocks",
    "pageBgs",
    "pageBgThumbs",
    "pageBgColors",
    "pageImages",
    "pageColors",
    "pageTexts",
    "pageThumbs",
    "lineLabels",
    "pageNos",
];

/// 6.3 `secEditable`：只有歌曲（poem）与文本（text）可做单页复制/粘贴/剪切。
fn page_clip_editable(item: &PlanItem) -> bool {
    matches!(item.kind(), ItemKind::Poem | ItemKind::Text)
}

fn page_clip_type(item: &PlanItem) -> &'static str {
    if item.kind() == ItemKind::Poem {
        "poem"
    } else {
        "text"
    }
}

/// 6.3 `pageFloor`：歌曲歌名页（第 0 页）固定，不能复制/剪切。
fn page_clip_floor(item: &PlanItem) -> usize {
    if item.kind() == ItemKind::Poem {
        1
    } else {
        0
    }
}

/// 6.3 `pageSnap`：深拷贝某一页在各数组里的值，歌曲另带段落对象。
fn page_snap(item: &PlanItem, page: usize) -> Value {
    let mut arrays = Map::new();
    for key in PAGE_CLIP_KEYS {
        if let Some(v) = item.get_array(key).and_then(|a| a.get(page)) {
            arrays.insert((*key).to_string(), v.clone());
        }
    }
    let mut snap = Map::new();
    snap.insert("arrays".into(), Value::Object(arrays));
    if item.kind() == ItemKind::Poem {
        let sec = page
            .checked_sub(1)
            .and_then(|i| item.get_array("sections").and_then(|a| a.get(i)))
            .cloned()
            .unwrap_or_else(|| json!({"label": "", "lines": [""]}));
        snap.insert("section".into(), sec);
    }
    Value::Object(snap)
}

/// 校验并取单页快照（6.3 `copyPageCards` 的校验与提示口径）。
fn take_page_snap(item: &PlanItem, page: usize) -> Result<Value> {
    if !page_clip_editable(item) {
        return Err(HcError::Invalid("这一项不能复制页面".into()));
    }
    let n = build_pages(item).len();
    let floor = page_clip_floor(item);
    if page < floor || page >= n {
        let msg = if item.kind() == ItemKind::Poem && page < floor {
            "歌名页固定在第一页，不能复制"
        } else {
            "没有可复制的页"
        };
        return Err(HcError::Invalid(msg.into()));
    }
    Ok(page_snap(item, page))
}

/// 6.3 `insertPageSnap`：把一页快照插到 `pos`（页下标，含歌名页；0 起）处，返回插入位置。
fn insert_page_snap(item: &mut PlanItem, pos: usize, snap: &Value) -> usize {
    let kind = item.kind();
    let at = pos.min(build_pages(item).len());
    if kind == ItemKind::Poem {
        let mut secs: Vec<Value> = item.get_array("sections").cloned().unwrap_or_default();
        let sec = snap
            .get("section")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!({"label": "", "lines": [""]}));
        let idx = at.saturating_sub(1).min(secs.len());
        secs.insert(idx, sec);
        item.set("sections", Value::Array(secs));
    }
    let arrays = snap.get("arrays").and_then(Value::as_object);
    for key in PAGE_CLIP_KEYS {
        if *key == "lines" && kind == ItemKind::Poem {
            continue;
        }
        let is_list_key = *key == "pageImages" || *key == "pageTextBlocks";
        let empty = if is_list_key {
            Value::Array(Vec::new())
        } else {
            Value::String(String::new())
        };
        let snap_val = arrays.and_then(|m| m.get(*key)).cloned();
        if snap_val.is_none() && item.get_array(key).is_none() {
            continue;
        }
        if item.get_array(key).is_none() {
            item.set(key, Value::Array(Vec::new()));
        }
        let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) else {
            continue;
        };
        while arr.len() < at {
            arr.push(empty.clone());
        }
        let ins_at = at.min(arr.len());
        arr.insert(ins_at, snap_val.unwrap_or_else(|| empty.clone()));
    }
    at
}

/// 6.3 `deletePageCards` 的单页版本：按页存的数组 + 歌曲段落一起删；不改 `v2Pages`（调用方删）。
fn remove_page_at(item: &mut PlanItem, page: usize) -> Result<()> {
    let kind = item.kind();
    let n = build_pages(item).len();
    if page >= n {
        return Err(HcError::Invalid(format!("页 {page} 越界（共 {n} 页）")));
    }
    if kind == ItemKind::Poem {
        if page == 0 {
            return Err(HcError::Invalid("歌名页固定在第一页，不能删除".into()));
        }
        let mut secs: Vec<Value> = item.get_array("sections").cloned().unwrap_or_default();
        if page - 1 < secs.len() {
            secs.remove(page - 1);
            item.set("sections", Value::Array(secs));
        }
    }
    for key in PAGE_CLIP_KEYS {
        if *key == "lines" && kind == ItemKind::Poem {
            continue;
        }
        if let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) {
            if page < arr.len() {
                arr.remove(page);
            }
        }
    }
    Ok(())
}

/// 按页存数组按真实页数裁剪（6.3 plan-consistency 落盘同步口径）：删页/改字后多出来的
/// STALE 尾巴清掉，保留前 n 项；`lines` 是文本页数来源不裁。
fn normalize_page_arrays(item: &mut PlanItem) {
    let n = build_pages(item).len();
    for key in PAGE_CLIP_KEYS {
        if *key == "lines" {
            continue;
        }
        if let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) {
            if arr.len() > n {
                arr.truncate(n);
            }
        }
    }
}

fn normalize_page_arrays_plan(plan: &mut Plan) {
    for item in plan.items.iter_mut() {
        normalize_page_arrays(item);
    }
}

/// 歌词区行级操作（6.3 03-lyrics-p4 split/merge、03-lyrics-p3 addBlank/delete、02-schedule addBlankAfter）：
/// 在按页数组的 `at` 位置插一个空白占位。`skip_lines`：文本页的 lines 由调用方自己插入时跳过，避免插两次。
fn page_arrays_insert_blank(item: &mut PlanItem, at: usize, skip_lines: bool) {
    for key in PAGE_CLIP_KEYS {
        if *key == "lines" && (skip_lines || item.kind() == ItemKind::Poem) {
            continue;
        }
        let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) else {
            continue;
        };
        let pos = at.min(arr.len());
        let empty = if *key == "pageTextBlocks" || *key == "pageImages" {
            Value::Array(Vec::new())
        } else {
            Value::String(String::new())
        };
        arr.insert(pos, empty);
    }
}

/// 删页时把按页数组里 `page` 位置的一项去掉（歌曲的全局 lines 不删）。
fn page_arrays_remove_at(item: &mut PlanItem, page: usize) {
    for key in PAGE_CLIP_KEYS {
        if *key == "lines" && item.kind() == ItemKind::Poem {
            continue;
        }
        if let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) {
            if page < arr.len() {
                arr.remove(page);
            }
        }
    }
}

/// 把一页的字块数组里「正文块」的文字换成 `new`（其余样式/位置/非文字块原样保留）。
/// 认块顺序同 6.3 splitPageAtCaret：文字正好等于旧正文 → role=body → 第一个非标题文字块。
fn replace_page_body_text(blocks: &mut Value, old: &str, new: &str) {
    let Some(arr) = blocks.as_array_mut() else {
        return;
    };
    let is_text = |b: &Value| {
        b.as_object().is_some_and(|o| {
            !matches!(
                o.get("type").and_then(Value::as_str),
                Some("img" | "shape" | "clock" | "timer")
            )
        })
    };
    let mut pick: Option<usize> = arr
        .iter()
        .position(|b| is_text(b) && b.get("text").and_then(Value::as_str) == Some(old));
    if pick.is_none() {
        pick = arr
            .iter()
            .position(|b| is_text(b) && b.get("role").and_then(Value::as_str) == Some("body"));
    }
    if pick.is_none() {
        pick = arr
            .iter()
            .position(|b| is_text(b) && b.get("role").and_then(Value::as_str) != Some("title"));
    }
    if let Some(i) = pick {
        if let Some(o) = arr[i].as_object_mut() {
            o.insert("text".into(), Value::String(new.to_string()));
            o.remove("richByPage");
        }
    }
}

/// 把 poem.sections 重新摊平写回节目级 `lines`（与 ItemSetText 同口径，歌词区改字后两处保持一致）。
fn sync_poem_flat_lines(item: &mut PlanItem) {
    let secs = item.sections();
    let all: Vec<String> = secs.iter().flat_map(|s| s.lines.clone()).collect();
    if let Ok(v) = serde_json::to_value(all) {
        item.set("lines", v);
    }
}

/// 6.3 `copyPageCards/deletePageCards` 的页号清洗：去重、升序、去掉歌名页/越界页；空集报错。
fn normalize_page_selection(
    item: &PlanItem,
    pages: &[usize],
    empty_msg: &str,
) -> Result<Vec<usize>> {
    let n = build_pages(item).len();
    let floor = page_clip_floor(item);
    let mut idxs: Vec<usize> = pages
        .iter()
        .copied()
        .filter(|&p| p >= floor && p < n)
        .collect();
    idxs.sort_unstable();
    idxs.dedup();
    if idxs.is_empty() {
        return Err(HcError::Invalid(empty_msg.into()));
    }
    Ok(idxs)
}

/// 按页删除（`idxs` 升序）：歌曲段落与按页数组一起删；不动 `v2Pages`（调用方删）。
fn remove_pages_at(item: &mut PlanItem, idxs: &[usize]) -> Result<()> {
    let n = build_pages(item).len();
    let floor = page_clip_floor(item);
    let min_keep = if item.kind() == ItemKind::Poem { 2 } else { 1 };
    let valid: Vec<usize> = idxs
        .iter()
        .copied()
        .filter(|&p| p >= floor && p < n)
        .collect();
    if valid.is_empty() {
        return Err(HcError::Invalid("没有可删的页".into()));
    }
    if n.saturating_sub(valid.len()) < min_keep {
        return Err(HcError::Invalid("至少得留一页，不能再删了".into()));
    }
    // 从后往前删，页下标不会互相影响
    for &page in valid.iter().rev() {
        remove_page_at(item, page)?;
    }
    Ok(())
}

/// 6.3 `moveSecPage`：页 `from` 与 `to`（含歌名页，0 起）互换位置；歌曲段落随页一起搬。
fn move_page_to(item: &mut PlanItem, from: usize, to: usize) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let n = build_pages(item).len();
    let floor = page_clip_floor(item);
    if from < floor || to < floor || from >= n || to >= n {
        return Err(HcError::Invalid(format!(
            "移动页码越界：{from} -> {to}（共 {n} 页）"
        )));
    }
    if item.kind() == ItemKind::Poem {
        let mut secs: Vec<Value> = item.get_array("sections").cloned().unwrap_or_default();
        if from >= 1 && to >= 1 && from - 1 < secs.len() {
            let sec = secs.remove(from - 1);
            let at = (to - 1).min(secs.len());
            secs.insert(at, sec);
            item.set("sections", Value::Array(secs));
        }
    }
    for key in PAGE_CLIP_KEYS {
        if *key == "lines" && item.kind() == ItemKind::Poem {
            continue;
        }
        if let Some(arr) = item.fields.get_mut(*key).and_then(Value::as_array_mut) {
            if from < arr.len() && to < arr.len() {
                let v = arr.remove(from);
                arr.insert(to, v);
            }
        }
    }
    Ok(())
}

/// 给已存在的 `pageTextBlocks` 补空数组占位到当前真实页数（page.add 新页占一格；
/// 新页之后被编辑时 `sync_edited_text_to_page_blocks` 会在这格生成文字块）。
fn pad_page_text_blocks(item: &mut PlanItem) {
    let n = build_pages(item).len();
    if let Some(arr) = item
        .fields
        .get_mut("pageTextBlocks")
        .and_then(Value::as_array_mut)
    {
        while arr.len() < n {
            arr.push(Value::Array(Vec::new()));
        }
    }
}

/// 给歌曲的每一页补上缺失的文字块（已有非空字块的页面保留，不覆盖用户手工调整）。
/// 返回是否改动。
fn seed_song_page_blocks(item: &mut PlanItem) -> bool {
    if item.kind() != ItemKind::Poem {
        return false;
    }
    let pages = build_pages(item);
    if pages.is_empty() {
        return false;
    }
    let title_style = style_from_item_field(item, "titleStyle");
    let body_style = style_from_item_field(item, "style");
    let name = item.name().to_string();
    let sections = item.sections();
    let mut existing: Vec<Value> = item
        .get_array("pageTextBlocks")
        .cloned()
        .unwrap_or_default();
    if existing.len() < pages.len() {
        existing.resize(pages.len(), Value::Array(Vec::new()));
    }
    // 注意：不截断超出当前页数的旧字块（页数临时变少时用户手工排的块先留着，别静默丢）
    let mut changed = false;
    for (pi, pg) in pages.iter().enumerate() {
        let has_blocks = existing[pi].as_array().is_some_and(|a| !a.is_empty());
        if has_blocks {
            continue;
        }
        let block = match &pg.role {
            PageRole::Cover => {
                if name.trim().is_empty() {
                    None
                } else {
                    Some(song_text_block_from_style(
                        &title_style,
                        "title",
                        &name,
                        6.3,
                    ))
                }
            }
            PageRole::Lyric => {
                let idx = pg
                    .section_id
                    .as_deref()
                    .and_then(|s| s.strip_prefix("sec_"))
                    .and_then(|n| n.parse::<usize>().ok())
                    .map(|n| n.saturating_sub(1));
                idx.and_then(|i| sections.get(i))
                    .filter(|sec| !sec.lines.is_empty())
                    .map(|sec| {
                        song_text_block_from_style(&body_style, "body", &sec.lines.join("\n"), 4.2)
                    })
            }
            _ => None,
        };
        if let Some(b) = block {
            existing[pi] = Value::Array(vec![b]);
            changed = true;
        }
    }
    if changed {
        item.set("pageTextBlocks", Value::Array(existing));
    }
    changed
}

/// 歌曲是否缺「逐页实际字块」`pageTextBlocks`：按 `build_pages` 的真实页数逐页看，任何一页没有非空字块都算缺。
/// 只认 `pageTextBlocks`：旧数据里整首共用一份的节目级 `blocks`（layout=free 的标题/正文样式块，例如「一件礼物」）
/// 是样式块，不是逐页字块，不能当成「已补齐」。补齐由 `seed_song_page_blocks` 按页数只填空页，
/// 已有非空页面和手工排版一概不动。
fn poem_missing_page_blocks(item: &PlanItem) -> bool {
    if item.kind() != ItemKind::Poem {
        return false;
    }
    let pages = build_pages(item);
    let arr = item.get_array("pageTextBlocks");
    pages.iter().enumerate().any(|(i, _)| {
        !arr.and_then(|a| a.get(i))
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    })
}

/// 重建诗歌类项目的 `v2Pages`：cover + 每段一张 lyric（`sec_1..N`），尽量保留旧页 id。
fn rebuild_poem_pages(item: &mut PlanItem) {
    let sections = item.sections();
    if sections.is_empty() {
        return;
    }
    let old = build_pages(item);
    let cover = old
        .iter()
        .find(|p| p.role == PageRole::Cover)
        .cloned()
        .unwrap_or_else(|| V2Page {
            id: gen_id("page_"),
            role: PageRole::Cover,
            section_id: None,
            extra: Map::new(),
        });
    let old_lyrics: Vec<V2Page> = old
        .into_iter()
        .filter(|p| p.role == PageRole::Lyric)
        .collect();
    let mut pages = Vec::with_capacity(sections.len() + 1);
    pages.push(cover);
    for i in 0..sections.len() {
        let mut pg = old_lyrics.get(i).cloned().unwrap_or_else(|| V2Page {
            id: gen_id("page_"),
            role: PageRole::Lyric,
            section_id: None,
            extra: Map::new(),
        });
        pg.role = PageRole::Lyric;
        pg.section_id = Some(format!("sec_{}", i + 1));
        pages.push(pg);
    }
    if let Ok(v) = serde_json::to_value(&pages) {
        item.set("v2Pages", v);
    }
}

/// 写字块里的数值字段（保留 2 位小数，6.3 `+n.toFixed(2)` 同口径）。
fn set_block_num(b: &mut Map<String, Value>, key: &str, v: f64) {
    let r = (v * 100.0).round() / 100.0;
    if let Some(n) = serde_json::Number::from_f64(r) {
        b.insert(key.to_string(), Value::Number(n));
    }
}

/// 文字块判定：没有 type 或 type=text。
fn block_is_text(b: &Map<String, Value>) -> bool {
    matches!(
        b.get("type").and_then(Value::as_str),
        None | Some("") | Some("text")
    )
}

/// 改字同步进「真正上屏的逐页字块」`pageTextBlocks[page]`：stage 只要看到非空 pageTextBlocks 就只画字块，
/// 光改 lines / sections 屏幕上看不见（歌词列表改字、item.setText 都会白改）。
/// 规则：
/// - 这页没有文字块 → 不动（继续走 lines / sections 默认排版）；
/// - 只有 1 个文字块（歌曲歌词页、歌曲文本页都是这种）→ 整段文字写进它；
/// - 有多个文字块（旧版逐页导入的绝对版式：每块的文字就是 lines[page] 按块顺序拼出来的那几行）→
///   按旧的「行 → 块」对应关系把新文本写回各自的块，多出来的行归最后一个文字块，空出来的行清空。
fn sync_edited_text_to_page_blocks(item: &mut PlanItem, page: usize, text: &str) {
    let style = style_from_item_field(item, "style");
    let Some(blocks) = item
        .fields
        .get_mut("pageTextBlocks")
        .and_then(Value::as_array_mut)
        .and_then(|pages| pages.get_mut(page))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    if blocks.is_empty() {
        // 空页占位（page.add 出来的新页 / 被清空的页）：按节目正文字体样式生成单块，
        // 否则这页改字后 pageTextBlocks 仍是空数组，屏幕继续走默认排版、看不到改的字。
        blocks.push(song_text_block_from_style(&style, "body", text, 4.2));
        return;
    }
    let idx: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.as_object().is_some_and(block_is_text))
        .map(|(i, _)| i)
        .collect();
    if idx.is_empty() {
        return;
    }
    if idx.len() == 1 {
        if let Some(o) = blocks[idx[0]].as_object_mut() {
            o.insert("text".to_string(), Value::String(text.to_string()));
        }
        return;
    }
    // 多个文字块：先量每块原来的行数（空块算 0 行），得到旧的「行 → 块」区间
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(idx.len());
    let mut cur = 0usize;
    for &i in &idx {
        let n = blocks[i]
            .as_object()
            .and_then(|o| o.get("text"))
            .and_then(Value::as_str)
            .map(|s| {
                if s.is_empty() {
                    0
                } else {
                    s.split('\n').count()
                }
            })
            .unwrap_or(0);
        spans.push((cur, cur + n));
        cur += n;
    }
    let new_lines: Vec<&str> = if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    };
    let total = new_lines.len();
    let last = idx.len() - 1;
    for (k, &i) in idx.iter().enumerate() {
        let (s, e) = spans[k];
        // 多出来的行全部归最后一个文字块，保证文本不丢
        let take_end = if k == last { total } else { e.min(total) };
        let piece = if s >= take_end {
            String::new()
        } else {
            new_lines[s..take_end].join("\n")
        };
        if let Some(o) = blocks[i].as_object_mut() {
            o.insert("text".to_string(), Value::String(piece));
        }
    }
}

/// 改歌名同步进歌名页字块：pageTextBlocks[0]（或自由排版 `blocks`）里 role=title 或文字正好是旧名的那块。
fn sync_renamed_title_to_blocks(item: &mut PlanItem, old_name: &str, new_name: &str) {
    let old = old_name.trim();
    let paint = |arr: &mut Vec<Value>| {
        for b in arr.iter_mut() {
            let Some(o) = b.as_object_mut() else { continue };
            if !block_is_text(o) {
                continue;
            }
            let is_title = o.get("role").and_then(Value::as_str) == Some("title")
                || o.get("text").and_then(Value::as_str).map(str::trim) == Some(old);
            if is_title {
                o.insert("text".to_string(), Value::String(new_name.to_string()));
            }
        }
    };
    if let Some(blocks) = item
        .fields
        .get_mut("pageTextBlocks")
        .and_then(Value::as_array_mut)
        .and_then(|pages| pages.first_mut())
        .and_then(Value::as_array_mut)
    {
        paint(blocks);
    }
    if let Some(blocks) = item.fields.get_mut("blocks").and_then(Value::as_array_mut) {
        paint(blocks);
    }
}

/// 6.3 `syncPageTextBlocks`：旧版逐页导入/逐字编辑过的节目，屏幕上生效的是每个字块自己的
/// fs / lh / x / y / w / color / align / font——只改 item.style 盖不住它们（“套了模板只换背景”）。
/// 歌曲按「歌名页的标题块套 title 样式、歌词页的正文块套 body 样式」逐页同步；
/// 每页所有文字块都应用对应模板样式，保留页面内图片、形状等非文字块。
#[allow(clippy::too_many_arguments)]
fn sync_page_blocks_to_template(
    blocks: &mut [Value],
    page_idx: usize,
    item_name: &str,
    item_kind: &str,
    ts: &Style,
    bs: &Style,
    one_font: &str,
) {
    let name = item_name.trim();
    let _ = item_kind;
    // 6.3 syncPageTextBlocks：一页里有两块以上非空文字的是旧版逐页导入的绝对版式（周次条 + 经文 + 正文…），
    // 页面级 style 里没有它们各自的位置；模板只有一个「正文 posY」，同步下去会把所有块压到同一行，投影上直接叠成一团。
    // 这种页只认自己的坐标，模板同步一律绕开（连字体都不改）。
    let text_n = blocks
        .iter()
        .filter(|b| {
            b.as_object().is_some_and(|o| {
                block_is_text(o)
                    && !o
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .is_empty()
            })
        })
        .count();
    if text_n > 1 {
        return;
    }
    for b in blocks.iter_mut() {
        let Some(o) = b.as_object_mut() else { continue };
        if !block_is_text(o) {
            continue;
        }
        let txt = o
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let is_title = o.get("role").and_then(Value::as_str) == Some("title")
            || (page_idx == 0 && !txt.is_empty() && txt == name);
        let st = if is_title { ts } else { bs };
        let is_song = item_kind == "poem" || item_kind == "text";
        let lh = st
            .line_height
            .as_ref()
            .and_then(|n| n.as_f64())
            .filter(|x| *x > 0.0)
            .unwrap_or(1.2);
        let py = if is_song && !is_title {
            st.pos_y.as_ref().and_then(|n| n.as_f64()).unwrap_or(0.0)
        } else {
            st.pos_y.as_ref().and_then(|n| n.as_f64()).unwrap_or(0.0)
        };
        let px = st
            .pos_x
            .as_ref()
            .and_then(|n| n.as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, 49.0);
        let col = st
            .color
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                o.get("color")
                    .and_then(Value::as_str)
                    .unwrap_or("#ffffff")
                    .to_string()
            });
        let align = st
            .align
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                o.get("align")
                    .and_then(Value::as_str)
                    .unwrap_or("center")
                    .to_string()
            });
        let before = Value::Object(o.clone());
        set_block_num(o, "lh", lh);
        set_block_num(o, "y", py);
        set_block_num(o, "x", px);
        set_block_num(o, "w", 100.0 - px * 2.0);
        o.insert("color".to_string(), Value::String(col));
        o.insert("align".to_string(), Value::String(align));
        o.insert("font".to_string(), Value::String(one_font.to_string()));
        if let Some(bold) = st.bold {
            o.insert("bold".to_string(), Value::Bool(bold));
        }
        // 字号：模板写了绝对字号就用模板的；没有绝对字号时保留节目当前字号。
        let fs_tpl = st.fs.as_ref().and_then(|n| n.as_f64()).filter(|x| *x > 0.0);
        if let Some(fs) = fs_tpl {
            set_block_num(o, "fs", fs);
        }
        if Value::Object(o.clone()) != before {
            // 换了字号/行距，逐字富文本的旧值会跟模板打架
            o.remove("richByPage");
        }
    }
}

/// 自由排版字块（6.3 applyTplToItem 的 keepFixed 分支）：按 title / body 块刷字号、颜色、
/// 阴影、行距、位置、粗体，字体统一成模板那一种。
/// 以前这里只统一字体、保留手工字号/颜色/行距，结果「更新模板」后自由排版节目（一件礼物等）
/// 在编辑台里仍是旧字号/旧行距，看起来像模板没套上。
#[allow(clippy::too_many_arguments)]
fn paint_free_blocks_for_template(
    blocks: &mut [Value],
    title_page_hint: usize,
    item_name: &str,
    item_kind: &str,
    song_like: bool,
    ts: &Style,
    bs: &Style,
    one_font: &str,
) {
    let _ = item_kind;
    let _ = item_name;
    for b in blocks.iter_mut() {
        let Some(o) = b.as_object_mut() else { continue };
        if !block_is_text(o) {
            continue;
        }
        o.insert("font".to_string(), Value::String(one_font.to_string()));
        // 6.3 keepFixed：粗体取正文模板（song/bible 模板的 bold 未写时不动原值）。
        if let Some(bold) = bs.bold {
            o.insert("bold".to_string(), Value::Bool(bold));
        }
        let role = o.get("role").and_then(Value::as_str).unwrap_or("");
        // 6.3：显式 role=title，或没有 role 且是歌名页（hint 0）的那块。
        let is_title = role == "title" || (role.is_empty() && title_page_hint == 0);
        if is_title {
            if let Some(fs) = ts.fs.as_ref().and_then(|n| n.as_f64()).filter(|x| *x > 0.0) {
                set_block_num(o, "fs", fs);
            }
            if let Some(y) = ts.pos_y.as_ref().and_then(|n| n.as_f64()) {
                set_block_num(o, "y", y);
            }
            if let Some(c) = ts.color.as_deref().filter(|s| !s.is_empty()) {
                o.insert("color".to_string(), Value::String(c.to_string()));
            }
            if let Some(a) = ts.align.as_deref().filter(|s| !s.is_empty()) {
                o.insert("align".to_string(), Value::String(a.to_string()));
            }
            if let Some(sh) = ts.shadow.as_ref().and_then(|n| n.as_f64()) {
                set_block_num(o, "shadow", sh);
            }
        } else {
            if let Some(fs) = bs.fs.as_ref().and_then(|n| n.as_f64()).filter(|x| *x > 0.0) {
                set_block_num(o, "fs", fs);
            }
            // 6.3：正文位置只挪跟歌曲同类的节目（songLike）；经文正文块各有各的排法，不一刀切。
            if song_like {
                if let Some(y) = bs.pos_y.as_ref().and_then(|n| n.as_f64()) {
                    set_block_num(o, "y", y);
                }
            }
            if let Some(c) = bs.color.as_deref().filter(|s| !s.is_empty()) {
                o.insert("color".to_string(), Value::String(c.to_string()));
            }
            if let Some(a) = bs.align.as_deref().filter(|s| !s.is_empty()) {
                o.insert("align".to_string(), Value::String(a.to_string()));
            }
            if let Some(sh) = bs.shadow.as_ref().and_then(|n| n.as_f64()) {
                set_block_num(o, "shadow", sh);
            }
            if let Some(lh) = bs
                .line_height
                .as_ref()
                .and_then(|n| n.as_f64())
                .filter(|x| *x > 0.0)
            {
                set_block_num(o, "lh", lh);
            }
        }
    }
}

/// 套模板时把样式同步进该项真正上屏的字块（6.3 applyTplToItem / tplPaintFonts / syncPageTextBlocks）。
fn sync_item_blocks_to_template(item: &mut PlanItem, ts: &Style, bs: &Style, one_font: &str) {
    let name = item.name().to_string();
    let kind = item.kind().as_str().to_string();
    let has_multi_pages = item
        .get_array("v2Pages")
        .map(|a| a.len() > 1)
        .unwrap_or_else(|| item.page_count() > 1);
    let song_like = (kind == "poem" || kind == "text") && has_multi_pages;

    // ① 逐页字块：按歌名页/歌词页应用模板的字体、字号、位置、颜色、行距和粗体。
    // （字体也由 sync_page_blocks_to_template 统一写：一页多块文字的旧版页面会被整页跳过，
    //   不能再在循环外先把字体改掉，否则和 6.3 syncPageTextBlocks 的「绕开」口径不一致。）
    if let Some(Value::Array(pages)) = item.fields.get_mut("pageTextBlocks") {
        for (pi, pg) in pages.iter_mut().enumerate() {
            if let Some(arr) = pg.as_array_mut() {
                sync_page_blocks_to_template(arr, pi, &name, &kind, ts, bs, one_font);
            }
        }
    }

    // ② 自由排版字块（layout=free 的 blocks）与 v2Pages[].blocks
    // 经文套了带 face 的模板后同样是 layout=free + blocks（标题/正文块），模板更新时也要逐块同步；
    // 6.3 keepFixed 分支对 poem/bible/text 一视同仁，这里不再单独跳过 bible。
    if let Some(Value::Array(arr)) = item.get_mut("blocks") {
        if !arr.is_empty() {
            paint_free_blocks_for_template(arr, 0, &name, &kind, song_like, ts, bs, one_font);
        }
    }
    if let Some(Value::Array(pages)) = item.get_mut("v2Pages") {
        for pg in pages.iter_mut() {
            if let Some(blocks) = pg.get_mut("blocks").and_then(Value::as_array_mut) {
                paint_free_blocks_for_template(
                    blocks, 1, &name, &kind, song_like, ts, bs, one_font,
                );
            }
        }
    }
}

/// 模板的整页字块（6.3 `t.face.blocks`）：歌曲模板只给 poem、经文模板只给 bible，
/// 跨类型/无 face 一律 None（保证旧歌曲模板/歌曲节目无 face 套用路径一个字不变）。
fn face_blocks_for(t: &Template, item_kind: &ItemKind) -> Option<Vec<Value>> {
    let allowed = matches!(
        (t.kind.as_str(), item_kind),
        ("bible", ItemKind::Bible) | ("song", ItemKind::Poem)
    );
    if !allowed {
        return None;
    }
    let arr = t.extra.get("face")?.get("blocks")?.as_array()?;
    if arr.is_empty() {
        return None;
    }
    Some(arr.clone())
}

fn item_has_free_blocks(item: &PlanItem) -> bool {
    item.get_str("layout") == Some("free")
        && item.get_array("blocks").is_some_and(|a| !a.is_empty())
}

/// 6.3 `applyTplToItem` 的 face 分支（经文 + 歌曲模板套 poem）：模板自带整页字块时，
/// 直接把节目改成 `layout:"free"` + `blocks`：标题块填经卷名/歌名，正文块填第一节/首段歌词，
/// 字体统一成模板那一种、scale=1。旧歌曲模板和没有 face 的模板不走这里，行为不变。
fn apply_face_blocks(item: &mut PlanItem, t: &Template, ls: &LangStyles) -> bool {
    let kind = item.kind();
    if !matches!(
        (t.kind.as_str(), &kind),
        ("bible", ItemKind::Bible) | ("song", ItemKind::Poem)
    ) {
        return false;
    }
    let Some(face) = face_blocks_for(t, &kind) else {
        return false;
    };
    let one_font = ls
        .body
        .font
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| ls.title.font.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "Microsoft YaHei".to_string());
    let title_text = if kind == ItemKind::Bible {
        item.get_str("ref")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| item.name().to_string())
    } else {
        item.name().to_string()
    };
    let first_body = if kind == ItemKind::Bible {
        item.verses()
            .first()
            .map(|v| v.t().to_string())
            .unwrap_or_default()
    } else {
        // 6.3：((p.sections && p.sections[0] && p.sections[0].lines) || []).join('\n')
        item.sections()
            .first()
            .map(|s| s.lines.join("\n"))
            .unwrap_or_default()
    };
    let mut blocks = Vec::with_capacity(face.len());
    for b in face {
        let mut b = b;
        if let Some(o) = b.as_object_mut() {
            let is_text = matches!(
                o.get("type").and_then(Value::as_str),
                None | Some("") | Some("text")
            );
            if is_text {
                let role = o
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let text = match role.as_str() {
                    "title" => title_text.clone(),
                    "body" => first_body.clone(),
                    _ => String::new(),
                };
                o.insert("text".to_string(), Value::String(text));
                o.insert("font".to_string(), Value::String(one_font.clone()));
            }
        }
        blocks.push(b);
    }
    let section_texts: Vec<String> = item.sections().iter().map(|s| s.lines.join("\n")).collect();
    let blocks_val = Value::Array(blocks);
    item.set("layout", "free");
    item.set("blocks", blocks_val.clone());
    if kind == ItemKind::Poem {
        // 1.1 歌曲页显示优先用逐页 pageTextBlocks；新歌默认已播种了自动排版字块，
        // 不一起换成 face 模板字块的话「套了 face 模板画面还是老排版」。按 6.3 自由排版
        // 歌曲的翻页规则写：歌名页藏正文块、歌词页藏标题块且正文换成该段歌词，
        // 其它块（形状/图片/其他文字）原样保留。
        let n = build_pages(item).len();
        let arr = blocks_val.as_array().cloned().unwrap_or_default();
        let mut ptb: Vec<Value> = Vec::with_capacity(n);
        for pi in 0..n {
            let mut page_blocks: Vec<Value> = Vec::new();
            for b in &arr {
                let mut b = b.clone();
                if let Some(o) = b.as_object_mut() {
                    let is_text = matches!(
                        o.get("type").and_then(Value::as_str),
                        None | Some("") | Some("text")
                    );
                    let role = o
                        .get("role")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if is_text && role == "body" && pi == 0 {
                        continue;
                    }
                    if is_text && role == "title" && pi > 0 {
                        continue;
                    }
                    if is_text && role == "body" && pi > 0 {
                        let text = section_texts.get(pi - 1).cloned().unwrap_or_default();
                        o.insert("text".to_string(), Value::String(text));
                    }
                }
                page_blocks.push(b);
            }
            ptb.push(Value::Array(page_blocks));
        }
        item.set("pageTextBlocks", Value::Array(ptb));
    }
    // 6.3：p.style = {...s.body, scale:1, font:oneFont}；p.titleStyle 同理
    let mut body = serde_json::to_value(&ls.body).unwrap_or_else(|_| json!({}));
    if let Some(o) = body.as_object_mut() {
        o.insert("scale".to_string(), json!(1));
        o.insert("font".to_string(), Value::String(one_font.clone()));
    }
    item.set("style", body);
    let mut title = serde_json::to_value(&ls.title).unwrap_or_else(|_| json!({}));
    if let Some(o) = title.as_object_mut() {
        o.insert("scale".to_string(), json!(1));
        o.insert("font".to_string(), Value::String(one_font));
    }
    item.set("titleStyle", title);
    item.set("tplEdited", false);
    item.set("tplLayout", true);
    item.set("tplCustom", !t.is_fixed());
    true
}

/// 模板保存（tpl.save）时把模板 zh 样式同步回 face 字块：
/// 6.3 saveCurTpl 用当前页字块重写 face；v1.1 模板面板改的是 langs 样式，不同步的话
/// 改了字号/位置后套用仍按旧 face 画，看起来像「改了模板不生效」。
fn sync_face_with_styles(t: &mut Template) {
    if !matches!(t.kind.as_str(), "bible" | "song") {
        return;
    }
    let Some(ls) = t.styles_for("zh").cloned() else {
        return;
    };
    let Some(blocks) = t
        .extra
        .get_mut("face")
        .and_then(Value::as_object_mut)
        .and_then(|f| f.get_mut("blocks"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for b in blocks.iter_mut() {
        let Some(o) = b.as_object_mut() else { continue };
        let is_text = matches!(
            o.get("type").and_then(Value::as_str),
            None | Some("") | Some("text")
        );
        if !is_text {
            continue;
        }
        let role = o.get("role").and_then(Value::as_str).unwrap_or("");
        let st = match role {
            "title" => &ls.title,
            "body" => &ls.body,
            _ => continue,
        };
        let num = |v: &Option<serde_json::Number>| v.as_ref().and_then(|n| n.as_f64());
        if let Some(fs) = num(&st.fs).filter(|x| *x > 0.0) {
            set_block_num(o, "fs", fs);
        }
        if let Some(x) = num(&st.pos_x) {
            set_block_num(o, "x", x);
        }
        if let Some(y) = num(&st.pos_y) {
            set_block_num(o, "y", y);
        }
        if let Some(lh) = num(&st.line_height).filter(|x| *x > 0.0) {
            set_block_num(o, "lh", lh);
        }
        if let Some(c) = st.color.as_deref().filter(|s| !s.is_empty()) {
            o.insert("color".to_string(), Value::String(c.to_string()));
        }
        if let Some(a) = st.align.as_deref().filter(|s| !s.is_empty()) {
            o.insert("align".to_string(), Value::String(a.to_string()));
        }
        if let Some(bold) = st.bold {
            o.insert("bold".to_string(), Value::Bool(bold));
        }
        if let Some(font) = st.font.as_deref().filter(|s| !s.trim().is_empty()) {
            o.insert("font".to_string(), Value::String(font.to_string()));
        }
    }
}

fn apply_template_styles(item: &mut PlanItem, t: &Template, bg_thumb: &str) {
    let mut one_font = String::new();
    let mut title_style: Option<Style> = None;
    let mut body_style: Option<Style> = None;
    let mut face_done = false;
    if let Some(ls) = t.styles_for("zh") {
        // 模板带整页 face 字块：按 6.3 face 分支整块套用（bible 模板只对 bible；有 face 的
        // song 模板只对 poem；跨类型由 face_blocks_for 返回 None 不生效）
        face_done = apply_face_blocks(item, t, ls);
        one_font = ls
            .body
            .font
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ls.title.font.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "Microsoft YaHei".to_string());
        title_style = Some(ls.title.clone());
        body_style = Some(ls.body.clone());
        if !face_done {
            if let Ok(v) = serde_json::to_value(&ls.body) {
                item.set("style", v);
            }
            if let Ok(v) = serde_json::to_value(&ls.title) {
                item.set("titleStyle", v);
            }
        }
    }
    // 新节目按默认模板同步字体、粗体、背景和布局；用户之后仍可逐页手工调整。
    // face 分支已把 style/titleStyle 与整页字块一起写好（6.3 在该分支直接 return），不再走逐块同步。
    if !face_done {
        if let (Some(ts), Some(bs)) = (title_style.as_ref(), body_style.as_ref()) {
            sync_item_blocks_to_template(item, ts, bs, &one_font);
        }
    }
    // 6.3 applyTplToItem：`if (t.bg && !p.bgCustom) p.bg = t.bg` —— 模板自带的背景跟着一起换，
    // 节目自己设过背景（bgCustom）的不动。模板背景多为 mp4 视频，缩略图靠 `bgThumb` 静态海报；
    // 只写 bg 不写 bgThumb 会让页墙缩略图退回黑底（视频背景无海报可画），所以必须一起更新。
    if let Some(bg) = t.bg.as_deref() {
        let custom = item
            .get("bgCustom")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !bg.trim().is_empty() && !custom {
            item.set("bg", bg.to_string());
            item.set("bgThumb", Value::String(bg_thumb.to_string()));
            // 逐页背景覆盖（旧版导入节目每页都写了一份自己的 pageBgs）优先于 item.bg：
            // 不清掉的话模板换完 bg 画面仍显示旧背景，和模板预览框不一致、看起来像套用无效。
            for key in ["pageBgs", "pageBgThumbs"] {
                if let Some(Value::Array(arr)) = item.fields.get_mut(key) {
                    for v in arr.iter_mut() {
                        *v = Value::String(String::new());
                    }
                }
            }
        }
    }
    item.set("tpl", t.name.clone());
    item.set("tplId", t.id);
    item.set("tplAt", now_ms());
}

/// 缺样式时按模板补齐：已挂模板的按自己那份；没挂过模板的新节目走 `settings.defaultTpl[kind]`
/// （6.3 `inheritLook`：新加节目用「设默认」那套模板的样式，不能永远落到固定模板 999）。
/// `force=false` 只补缺的（启动兜底/加文本页时不能把已有节目改过的样式冲掉）；
/// `force=true` 用于刚创建的新节目：无条件按默认模板写一份完整样式。
fn ensure_item_styles(
    item: &mut PlanItem,
    templates: &[Template],
    default_name: &str,
    force: bool,
) {
    let need_body = force || item.get("style").is_none();
    let need_title = force || item.get("titleStyle").is_none();
    if !need_body && !need_title {
        return;
    }
    let Some(kind) = template_kind_for(item) else {
        return;
    };
    let cur = item.tpl().unwrap_or("");
    let pick = if cur.is_empty() { default_name } else { cur };
    let styles = resolve_for(templates, kind, pick)
        .and_then(|t| t.styles_for("zh"))
        .cloned();
    let (body, title) = match styles {
        Some(ls) => (ls.body, ls.title),
        None => (Style::default_body(), Style::default_body()),
    };
    if need_body {
        if let Ok(v) = serde_json::to_value(&body) {
            item.set("style", v);
        }
    }
    if need_title {
        if let Ok(v) = serde_json::to_value(&title) {
            item.set("titleStyle", v);
        }
    }
    if need_body || need_title {
        let one_font = body
            .font
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| title.font.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "Microsoft YaHei".to_string());
        sync_item_blocks_to_template(item, &title, &body, &one_font);
    }
}

/// 背景路径可用性（6.3 `bgUsable`）：绝对路径看文件在不在，相对路径相对 `assets/`（如 `bible-bg.jpg`）。
fn bg_usable(assets_root: &Path, bg: &str) -> bool {
    let p = Path::new(bg.trim());
    if p.as_os_str().is_empty() {
        return false;
    }
    if p.is_absolute() {
        p.exists()
    } else {
        assets_root.join(p).exists()
    }
}

/// 6.3 `inheritLook(kind)`：新加节目跟着默认模板（`settings.defaultTpl[kind]`）的背景；
/// 模板没带背景或文件不存在时留空（由页面背景兜底）。返回选中的背景（由调用方连同 `bgThumb`
/// 静态海报一起写入——模板背景多是 mp4 视频，缺海报时缩略图会黑底）。
fn inherit_look_bg(
    settings: &Settings,
    templates: &[Template],
    assets_root: &Path,
    item: &mut PlanItem,
) -> Option<String> {
    let has_bg = item
        .get("bg")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_bg
        || item
            .get("bgCustom")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        return None;
    }
    let kind = template_kind_for(item)?;
    let def = settings
        .default_tpl
        .get(kind)
        .map(String::as_str)
        .unwrap_or("");
    resolve_for(templates, kind, def)
        .and_then(|t| t.bg.clone())
        .filter(|b| bg_usable(assets_root, b))
}

/// 把选中的背景 + 它的静态缩略图一起写到节目上（`bgThumb` 供页墙缩略图/视频背景静态兜底）。
fn set_item_bg_with_thumb(item: &mut PlanItem, bg: String, bg_thumb: String) {
    item.set("bg", bg);
    item.set("bgThumb", Value::String(bg_thumb));
}

/// 编排数组有效化（6.3 `validSeq`）：只留 0..page_count 的整数页下标，顺序与重复页原样保留。
fn valid_play_seq(item: &PlanItem) -> Vec<usize> {
    let n = item.page_count();
    item.get_array("playSeq")
        .map(|a| {
            a.iter()
                .filter_map(Value::as_u64)
                .map(|v| v as usize)
                .filter(|&i| i < n)
                .collect()
        })
        .unwrap_or_default()
}

fn clamp_index(v: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        v.min(len - 1)
    }
}

/// 旧版导入（from=legacy）曾把导入自带的节目背景误标成 `bgCustom=true`，导致套模板时
/// 模板背景永远被挡住（6.3 applyTplToItem 只在 !bgCustom 时换背景）。只在背景确实落在
/// 导入目录、且逐页背景都等于这个默认背景（或为空）时纠正；用户后来自选的背景不动。
fn migrate_imported_bg_custom(item: &mut PlanItem) {
    if item.get_str("from") != Some("legacy") {
        return;
    }
    if item.get("bgCustom").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let bg = item
        .get_str("bg")
        .unwrap_or("")
        .trim()
        .replace('\\', "/")
        .to_lowercase();
    if bg.is_empty() || !bg.contains("/imports/") {
        return;
    }
    let same_pages = item
        .get_array("pageBgs")
        .map(|arr| {
            arr.iter().all(|v| {
                let s = v
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .replace('\\', "/")
                    .to_lowercase();
                s.is_empty() || s == bg
            })
        })
        .unwrap_or(true);
    if same_pages {
        item.set("bgCustom", false);
    }
}

/// 节目自身引用到的背景（节目级 bg + 逐页 pageBgs）及对应缩略图，去重后返回 `(bg, thumb)`。
fn item_bg_entries(item: &PlanItem) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |bg: &str, thumb: &str| {
        let b = bg.trim().replace('\\', "/");
        if b.is_empty() {
            return;
        }
        if out.iter().any(|(f, _)| f.eq_ignore_ascii_case(&b)) {
            return;
        }
        out.push((b, thumb.trim().replace('\\', "/")));
    };
    push(
        item.get_str("bg").unwrap_or(""),
        item.get_str("bgThumb").unwrap_or(""),
    );
    let thumbs = item.get_array("pageBgThumbs");
    if let Some(bgs) = item.get_array("pageBgs") {
        for (i, v) in bgs.iter().enumerate() {
            let th = thumbs
                .and_then(|t| t.get(i))
                .and_then(Value::as_str)
                .unwrap_or("");
            push(v.as_str().unwrap_or(""), th);
        }
    }
    out
}

fn is_bg_media_path(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mp4"
            | "mov"
            | "webm"
            | "mkv"
            | "avi"
            | "m4v"
            | "png"
            | "jpg"
            | "jpeg"
            | "jfif"
            | "webp"
            | "bmp"
            | "gif"
    )
}

/// 把本机存在、尚未入库的背景（如歌曲包导入出的视频/图片背景）登记进背景库
/// `data/backgrounds-registry.json`，并把文件名补进旧版 `backgrounds.json` 名单；
/// 同一 file 已登记则跳过（add_registry_item 按 file 去重）。返回是否新登记。
fn register_bg_in_library(store: &Store, file: &str, thumb: &str) -> bool {
    let f = file.trim().replace('\\', "/");
    if f.is_empty() {
        return false;
    }
    let p = Path::new(&f);
    if !p.is_absolute() || !p.is_file() || !is_bg_media_path(p) {
        return false;
    }
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return false;
    }
    let is_img = !matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v"
    );
    let th = thumb.trim().replace('\\', "/");
    let thumb_use = if !th.is_empty() && Path::new(&th).is_file() {
        th
    } else if is_img {
        f.clone()
    } else {
        String::new()
    };
    let bytes = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
    let item = json!({
        "name": name,
        "file": f,
        "thumb": thumb_use,
        "kind": "shared",
        "bytes": bytes,
        "from": "import",
        "muted": true
    });
    match hc_library::bg::add_registry_item(store, item) {
        Ok(v) => {
            let added = v.get("added").and_then(Value::as_bool).unwrap_or(false);
            if added {
                let mut names = hc_library::bg::load_names(store).unwrap_or_default();
                if !names.iter().any(|n| n == &name) {
                    names.push(name);
                    let _ = hc_library::bg::save_names(store, &names);
                }
            }
            added
        }
        Err(_) => false,
    }
}

impl AppCore {
    pub fn new(store: Store) -> Result<AppCore> {
        let plan = store.load_plan()?;
        let templates = store.load_templates()?;
        let settings = store.load_settings()?;
        let sessions = store.load_sessions_index().unwrap_or_default();
        let revision = store.load_revision().unwrap_or(0);
        let current_session = sessions.current.clone();
        let library = Library::load(&store)?;
        let ds = store.load_display_state();
        // 投影启动默认关闭：不恢复上次退出时的开/关状态，必须由用户点「打开投影」（或 F1）才显示。
        // 同一会话内 display-svc 崩溃重启仍由 display_open 内存状态走 restore 恢复。
        let display_open = false;
        let display_monitor = ds["monitor"].as_u64().map(|v| v as usize);
        let mut core = AppCore {
            store,
            plan,
            templates,
            settings,
            sessions,
            current_session,
            item_index: 0,
            page_index: 0,
            dirty: false,
            revision,
            notice: None,
            media_state: Value::Null,
            video_state: Value::Null,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            clip: Vec::new(),
            page_clip: None,
            stage_seq: 0,
            library,
            use_filter: String::new(),
            home_manage: false,
            home_picked: Vec::new(),
            home_visible: false,
            free_edit: false,
            display_open,
            display_monitor,
            display_acked_seq: 0,
            display_width: 0,
            display_height: 0,
            proj_lease_owner: String::new(),
            proj_lease_expires_ms: 0,
            display_item: None,
            display_page: None,
            display_frozen: false,
            display_frozen_cursor: None,
            seq_cursor: None,
        };
        core.normalize_loaded_plan();
        core.clamp_cursor();
        Ok(core)
    }

    /// 载入 / 切换节目单后的统一兜底：启动（AppCore::new）与切场次（session.open）都走这里，口径一致；
    /// 只在内存里改，不标脏（下次保存才随 plan 落盘）：
    /// 1) 模板出口兜底：只有歌曲 / 经文补 tpl/tplId；普通文本 / 通知 / 倒计时 / 媒体清掉旧版残留、不挂模板；
    /// 2) 缺 style / titleStyle 的按默认模板补；
    /// 3) 歌曲缺「逐页实际字块」pageTextBlocks 的按实际页数补齐（只补空页，已有页面 / 手工排版不动；
    ///    节目级 blocks 是整首共用一份的样式块，不算逐页字块）——否则模板更新没有真正的逐页字块可同步；
    /// 4) 视频背景 / 视频节目缺缩略图的，按背景库登记表补齐（避免缩略图只剩一块黑）。
    fn normalize_loaded_plan(&mut self) {
        ensure_plan_templates(&mut self.plan, &self.templates, &self.settings);
        let defaults = self.settings.default_tpl.clone();
        for it in self.plan.items.iter_mut() {
            migrate_imported_bg_custom(it);
            let def = template_kind_for(it)
                .and_then(|kind| defaults.get(kind))
                .map(String::as_str)
                .unwrap_or("");
            ensure_item_styles(it, &self.templates, def, false);
            // 旧经文只有 style/titleStyle、没有 face 整页字块（layout=free + blocks）：
            // 按已挂的经文模板（没挂就按默认经文模板）补出 face 字块，和 6.3 经文套模板后的节目结构一致。
            // 已有自由字块的（layout=free 且 blocks 非空）不动，保留手工排版。
            if it.kind() == ItemKind::Bible && !item_has_free_blocks(it) {
                let pick = it.tpl().unwrap_or("").to_string();
                if let Some(t) = resolve_for(&self.templates, "bible", &pick).cloned() {
                    if let Some(ls) = t.styles_for("zh").cloned() {
                        apply_face_blocks(it, &t, &ls);
                    }
                }
            }
            // 旧数据兼容：歌曲缺「逐页实际字块」的，按实际页数补齐 pageTextBlocks（只补空页，
            // 已有非空页面和手工排版保持不动）。旧数据里的节目级 `blocks`（整首共用一份的标题/正文样式块，
            // 如「一件礼物」）不算逐页字块——不能因为它存在就跳过补齐，否则模板更新只能落到样式块上。
            if poem_missing_page_blocks(it) {
                seed_song_page_blocks(it);
            }
        }
        self.backfill_bg_thumbs();
        self.sync_plan_backgrounds_to_library();
    }

    /// 把节目里引用的本机背景（尤其是歌曲包/场次包导入出来的背景）同步登记进背景库，
    /// 供背景抽屉「已入库背景」下次直接复用；已登记的按 file 去重跳过。
    fn sync_plan_backgrounds_to_library(&self) {
        for it in &self.plan.items {
            for (bg, th) in item_bg_entries(it) {
                register_bg_in_library(&self.store, &bg, &th);
            }
        }
    }

    // ---------- 只读查询 ----------
    pub fn snapshot(&self) -> Arc<StateSnapshot> {
        Arc::new(StateSnapshot {
            plan: self.plan.clone(),
            templates: self.templates.clone(),
            settings: self.settings.clone(),
            sessions: self.sessions.clone(),
            current_session: self.current_session.clone(),
            item_index: self.item_index,
            page_index: self.page_index,
            dirty: self.dirty,
            revision: self.revision,
            notice: self.notice.clone(),
        })
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }
    pub fn templates(&self) -> &[Template] {
        &self.templates
    }
    /// P7-10：已存组合清单（data/combos.json：`[{name, sections:[...]}]`；只读命令 `combo.list` 用）。
    /// P7-11B：本机媒体库（data/local-media.json → `{version, music, video}`）。
    pub fn local_media(&self) -> Result<Value> {
        let m = self.store.load_local_media()?;
        serde_json::to_value(&m).map_err(|e| HcError::Invalid(format!("local-media: {e}")))
    }
    /// P7-9D：背景库登记表（data/backgrounds-registry.json：`{version, root, items:[{id,name,file,thumb,…}]}`）。
    pub fn backgrounds_registry(&self) -> Result<Value> {
        self.store.load_backgrounds_registry()
    }
    /// 背景对应的缩略图（写 pageBgThumbs / bgThumb 用）：图片=自身；视频=背景库 registry 的 `thumb`（按 file/name 匹配，`\`→`/` 小写）。
    pub fn bg_thumb_for(&self, bg: &str) -> String {
        let b = bg.trim();
        if b.is_empty() {
            return String::new();
        }
        if bg_is_image(b) {
            return b.to_string();
        }
        let key = b.replace('\\', "/").to_lowercase();
        let reg = self.backgrounds_registry().ok();
        let items = reg
            .as_ref()
            .and_then(|r| r.get("items"))
            .and_then(Value::as_array);
        for it in items.into_iter().flatten() {
            let same = ["file", "name"].iter().any(|k| {
                it.get(*k).and_then(Value::as_str).is_some_and(|s| {
                    !s.trim().is_empty() && s.trim().replace('\\', "/").to_lowercase() == key
                })
            });
            if same {
                return it
                    .get("thumb")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
        }
        // 同一段视频可能登记在别的目录（导入目录 D:/date/imports/… vs 背景库 D:/date/video/…）：
        // 绝对路径对不上时再按文件名兜底匹配一次。
        let base = key.rsplit('/').next().unwrap_or("").to_string();
        if !base.is_empty() {
            for it in items.into_iter().flatten() {
                let hit = ["file", "name"].iter().any(|k| {
                    it.get(*k).and_then(Value::as_str).is_some_and(|s| {
                        s.trim()
                            .replace('\\', "/")
                            .to_lowercase()
                            .rsplit('/')
                            .next()
                            == Some(base.as_str())
                    })
                });
                if hit {
                    return it
                        .get("thumb")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                }
            }
        }
        // 2026-12-25：6.3 遗留海报兜底——背景库没登记（如 D:/date/video/1549640413512.mp4）时：
        //   1) 视频同目录同名图 `1549640413512.jpg`（6.3 的 video/<id>.mp4 + video/<id>.jpg 约定，实测数据如此）；
        //   2) `<上层目录>/thumbs/<文件名去扩展名>.jpg`（bg-<id>.jpg 或 <id>.jpg）。
        // 找不到的话视频背景的歌曲页墙缩略图整块黑底。
        let bp = std::path::Path::new(b);
        let mut cands: Vec<std::path::PathBuf> = Vec::new();
        if bp.extension().is_some() {
            for ext in ["jpg", "jpeg", "png", "webp"] {
                cands.push(bp.with_extension(ext));
            }
        }
        if let (Some(dir), Some(stem)) = (
            bp.parent().and_then(|d| d.parent()),
            bp.file_stem().and_then(|s| s.to_str()),
        ) {
            if !stem.is_empty() {
                let tdir = dir.join("thumbs");
                for ext in ["jpg", "jpeg", "png", "webp"] {
                    cands.push(tdir.join(format!("{stem}.{ext}")));
                    cands.push(tdir.join(format!("bg-{stem}.{ext}")));
                }
            }
        }
        for cand in cands {
            if cand != bp && cand.is_file() {
                return cand.to_string_lossy().replace('\\', "/");
            }
        }
        String::new()
    }

    /// 旧节目缺缩略图时按背景库登记表补齐（视频背景/视频节目不再在缩略图里只剩一块黑）：
    /// - 节目 bg 是视频且 bgThumb 为空 → 用 bg_thumb_for(bg)；
    /// - pageBgs[i] 是视频且 pageBgThumbs[i] 为空 → 同上；
    /// - 视频节目（type=video）：自己的视频 src 在背景库里的缩略图优先当封面
    ///   （旧 bgThumb 可能是导入时留下的 400×200 全黑图，缩略图整块黑）。
    fn backfill_bg_thumbs(&mut self) -> usize {
        let mut changed = 0;
        let n = self.plan.items.len();
        for i in 0..n {
            let (bg, bg_thumb, is_video) = {
                let it = &self.plan.items[i];
                (
                    it.get_str("bg").unwrap_or("").to_string(),
                    it.get_str("bgThumb").unwrap_or("").to_string(),
                    it.kind() == ItemKind::Video,
                )
            };
            if !bg.is_empty() && !bg_is_image(&bg) && bg_thumb.trim().is_empty() {
                let t = self.bg_thumb_for(&bg);
                if !t.is_empty() {
                    self.plan.items[i].set("bgThumb", t);
                    changed += 1;
                }
            }
            let page_bgs: Vec<String> = self.plan.items[i]
                .get_array("pageBgs")
                .map(|a| {
                    a.iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default();
            for (p, pb) in page_bgs.iter().enumerate() {
                if pb.is_empty() || bg_is_image(pb) {
                    continue;
                }
                let has = self.plan.items[i]
                    .get_array("pageBgThumbs")
                    .and_then(|a| a.get(p))
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if has {
                    continue;
                }
                let t = self.bg_thumb_for(pb);
                if !t.is_empty() {
                    set_page_bg_thumb(&mut self.plan.items[i], p, &t);
                    changed += 1;
                }
            }
            if is_video {
                let src = self.plan.items[i].get_str("src").unwrap_or("").to_string();
                if !src.is_empty() && !bg_is_image(&src) {
                    let t = self.bg_thumb_for(&src);
                    let cur = self.plan.items[i]
                        .get_str("bgThumb")
                        .unwrap_or("")
                        .to_string();
                    if !t.is_empty() && cur != t {
                        self.plan.items[i].set("bgThumb", t);
                        changed += 1;
                    }
                }
            }
        }
        changed
    }
    pub fn list_combos(&self) -> Result<Value> {
        self.store.load_combos()
    }
    /// P7-10：歌库清单（data/songs.json；只读命令 `songs.list` 用）。
    pub fn list_songs(&self) -> Result<Vec<hc_model::library::Song>> {
        self.store.load_songs()
    }
    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    pub fn sessions(&self) -> &SessionsIndex {
        &self.sessions
    }

    /// UI 1:1：保存场次后回写首页封面缩略图相对路径（`thumbs/<id>.png`）。
    pub fn set_session_thumb(&mut self, id: &str, thumb: &str) -> Result<Value> {
        let Some(meta) = self.sessions.list.iter_mut().find(|m| m.id == id) else {
            return Err(HcError::NotFound(format!("场次不存在：{id}")));
        };
        meta.thumb = Some(thumb.to_string());
        self.store.save_sessions_index(&self.sessions)?;
        Ok(json!({"ok": true, "id": id, "thumb": thumb}))
    }

    /// UI 1:1：旧版首页卡片拖拽排序 → 按 ids 重排 sessions/index.json（未列出的保持原顺序接后）。
    pub fn reorder_sessions(&mut self, ids: &[String]) -> Result<Value> {
        let mut rest = std::mem::take(&mut self.sessions.list);
        let mut ordered: Vec<SessionMeta> = Vec::new();
        for id in ids {
            if let Some(pos) = rest.iter().position(|m| &m.id == id) {
                ordered.push(rest.remove(pos));
            }
        }
        ordered.append(&mut rest);
        let count = ordered.len();
        self.sessions.list = ordered;
        self.store.save_sessions_index(&self.sessions)?;
        Ok(json!({"ok": true, "count": count}))
    }
    pub fn current_session(&self) -> Option<&str> {
        self.current_session.as_deref()
    }
    pub fn cursor(&self) -> (usize, usize) {
        (self.item_index, self.page_index)
    }
    pub fn revision(&self) -> i64 {
        self.revision
    }
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
    pub fn notice(&self) -> Option<&NoticeState> {
        self.notice.as_ref()
    }
    /// T01：投影活跃提示（只读内存，不碰磁盘/不触发事件）。返回 (前台正在播视频, 状态签名)。
    /// 签名用于 core-svc 300ms tick 里检测「切歌/暂停/开合投影」等变化，变化后 1.5s 内视作投影活跃。
    pub fn projection_activity_snapshot(&self) -> (bool, String) {
        let paused = self
            .video_state
            .get("paused")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let src = self
            .video_state
            .get("src")
            .and_then(Value::as_str)
            .unwrap_or("");
        let has_video = !src.is_empty()
            || self
                .video_state
                .get("hasVideo")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let active = self.display_open && has_video && !paused;
        let pos = self
            .video_state
            .get("position_ms")
            .or_else(|| self.video_state.get("positionMs"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let sig = format!(
            "{}|{}|{}|{}|{}",
            self.display_open, src, has_video, paused, pos
        );
        (active, sig)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// 某 item 的 style / titleStyle（缺省 → 空 Style）。
    pub fn style_of(&self, item: usize, target: StyleTarget) -> Option<Style> {
        let it = self.plan.item(item)?;
        Some(
            serde_json::from_value(it.get(target.field()).cloned().unwrap_or(Value::Null))
                .unwrap_or_default(),
        )
    }

    // ---------- 资料库查询（P2-7） ----------
    pub fn songs_search(&mut self, q: &str) -> Result<Vec<SongHit>> {
        self.library.search_songs(q)
    }
    pub fn song_get(&mut self, id: i64) -> Result<Option<Value>> {
        Ok(self
            .library
            .song(id)?
            .map(|s| serde_json::to_value(s).unwrap_or(Value::Null)))
    }
    pub fn songs_tree(&mut self) -> Result<Vec<Value>> {
        Ok(self
            .library
            .song_tree()?
            .into_iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect())
    }
    pub fn bible_books(&mut self) -> Result<Vec<BibleBook>> {
        self.library.bible_books()
    }
    pub fn bible_chapter(&mut self, book: &str, ch: u32) -> Result<Vec<(i64, String)>> {
        self.library.bible_chapter(book, ch)
    }
    pub fn bible_resolve(&mut self, input: &str) -> Result<BibleRef> {
        self.library.resolve_bible_ref(input)
    }
    pub fn bible_search(&mut self, kw: &str, limit: usize) -> Result<Vec<BibleHit>> {
        self.library.search_verses(kw, limit)
    }
    pub fn tags(&self) -> Result<Value> {
        self.store.load_tags()
    }
    pub fn mylib(&self) -> Result<Value> {
        self.store.load_mylib()
    }

    // ---------- P8-1 收尾：旧 API 资料的读写方法（旧响应形状，供 core-svc legacy_compat 调用） ----------
    pub fn old_tags_list(&self, filter: &str) -> Result<Value> {
        self.library.tags_list(&self.plan, filter)
    }
    pub fn old_use_filter(&self) -> &str {
        &self.use_filter
    }
    pub fn old_songs_tree(&mut self) -> Result<Value> {
        let builtin = self.library.song_count()?;
        let tree = self
            .library
            .song_tree()?
            .into_iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect::<Vec<_>>();
        let my = self.library.mylib()?;
        let my_songs = my
            .get("songs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let count_lib = |name: &str| {
            my_songs
                .iter()
                .filter(|s| {
                    let l = s
                        .get("lib")
                        .and_then(Value::as_str)
                        .filter(|x| !x.is_empty())
                        .unwrap_or("默认歌库");
                    l == name
                })
                .count()
        };
        let mut libs = vec![
            json!({"name": "内置歌库", "count": builtin}),
            json!({"name": "默认歌库", "count": count_lib("默认歌库")}),
        ];
        if let Some(arr) = my.get("libs").and_then(Value::as_array) {
            for l in arr {
                if let Some(n) = l.get("name").and_then(Value::as_str) {
                    if n != "默认歌库" {
                        libs.push(json!({"name": n, "count": count_lib(n)}));
                    }
                }
            }
        }
        let big_idx = self
            .store
            .paths()
            .root
            .join("content")
            .join("library")
            .join("songlib")
            .join("index.json");
        let big = std::fs::read(&big_idx)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|v| v.get("count").and_then(Value::as_i64));
        Ok(json!({
            "builtin": builtin,
            "total": builtin + my_songs.len(),
            "big": big,
            "bigHant": Value::Null,
            "libs": libs,
            "tree": tree,
        }))
    }
    pub fn old_song_get(
        &mut self,
        id: Option<i64>,
        name: Option<&str>,
        lib: Option<&str>,
    ) -> Result<Value> {
        let my = self.library.mylib()?;
        if let Some(arr) = my.get("songs").and_then(Value::as_array) {
            if let Some(hit) = arr.iter().find(|s| {
                let name_ok = name.is_some()
                    && s.get("name").and_then(Value::as_str) == name
                    && lib
                        .map(|l| s.get("lib").and_then(Value::as_str) == Some(l))
                        .unwrap_or(true);
                let id_ok = id.is_some() && s.get("id").and_then(Value::as_i64) == id;
                name_ok || id_ok
            }) {
                return Ok(hit.clone());
            }
        }
        if let Some(id) = id {
            if let Some(s) = self.library.song(id)? {
                return Ok(serde_json::to_value(s)?);
            }
            return Err(HcError::NotFound(format!("歌库里没有 id={id}")));
        }
        let n = name.ok_or_else(|| HcError::Invalid("缺少参数 name".into()))?;
        if let Some(s) = self.library.song_by_name(n)? {
            return Ok(serde_json::to_value(s)?);
        }
        let lower = n.to_lowercase();
        let hits = self.library.search_songs(n)?;
        let _ = lower;
        if let Some(h) = hits.iter().find(|h| h.name == n) {
            if let Some(s) = self.library.song(h.id)? {
                return Ok(serde_json::to_value(s)?);
            }
        }
        Err(HcError::NotFound(format!("歌库里没有：{n}")))
    }
    pub fn old_songs_add(
        &mut self,
        name: &str,
        lib: Option<&str>,
        sections: Option<&Value>,
    ) -> Result<Value> {
        self.library.song_add(name, lib, sections)
    }
    pub fn old_song_set_lyrics(
        &mut self,
        id: Option<i64>,
        name: Option<&str>,
        sections: Option<&Value>,
    ) -> Result<(Value, Vec<Event>)> {
        let (sid, sname, new_secs) = self.library.song_set_lyrics(id, name, sections)?;
        let matches = self.plan.items.iter().any(|it| {
            it.kind() == ItemKind::Poem
                && (it.get("songId").and_then(Value::as_i64) == Some(sid)
                    || (it.get("songId").map(|v| v.is_null()).unwrap_or(true)
                        && it.name() == sname))
        });
        let mut synced = 0usize;
        let mut events = Vec::new();
        if matches {
            let sec_arr = Value::Array(new_secs.clone());
            self.mutate(|c| {
                for it in c.plan.items.iter_mut() {
                    if it.kind() == ItemKind::Poem
                        && (it.get("songId").and_then(Value::as_i64) == Some(sid)
                            || (it.get("songId").map(|v| v.is_null()).unwrap_or(true)
                                && it.name() == sname))
                    {
                        it.set("sections", sec_arr.clone());
                        synced += 1;
                    }
                }
                Ok(())
            })?;
            events = self.change_events();
        }
        Ok((
            json!({"id": sid, "name": sname, "sections": new_secs.len(), "syncedItems": synced}),
            events,
        ))
    }
    pub fn old_song_lib_create(&mut self, name: &str) -> Result<Value> {
        self.library.song_lib_create(name)
    }
    pub fn old_song_lib_delete(&mut self, name_or_id: &str) -> Result<Value> {
        self.library.song_lib_delete(name_or_id)
    }
    pub fn old_tags_add(&mut self, name: &str) -> Result<Value> {
        self.library.tags_add(name)
    }
    pub fn old_tags_rename(&mut self, from: &str, to: &str) -> Result<Value> {
        self.library.tags_rename(from, to)
    }
    pub fn old_tags_del(&mut self, name: &str) -> Result<Value> {
        self.library.tags_del(name)
    }
    pub fn old_plan_set_text(
        &mut self,
        index: Option<usize>,
        sections: Option<Vec<Section>>,
        lines: Option<Vec<String>>,
    ) -> Result<(Value, Vec<Event>)> {
        let i = index.unwrap_or(self.item_index);
        if self.plan.item(i).is_none() {
            return Err(HcError::NotFound("项不存在".into()));
        }
        let events = self.dispatch(Cmd::ItemSetBody {
            index: i,
            sections,
            lines,
        })?;
        let pages = self.plan.item(i).map(|it| it.page_count()).unwrap_or(0);
        Ok((json!({"i": i, "pages": pages}), events))
    }
    pub fn old_item_use(&mut self, index: Option<usize>, tag: &str) -> Result<(Value, Vec<Event>)> {
        let i = index.unwrap_or(self.item_index);
        let total = self.plan.items.len();
        if self.plan.item(i).is_none() {
            return Err(HcError::NotFound(format!(
                "第 {i} 项不存在（共 {total} 项）"
            )));
        }
        let events = self.dispatch(Cmd::ItemUse {
            index: i,
            tag: tag.to_string(),
        })?;
        let (name, use_) = self
            .plan
            .item(i)
            .map(|it| (it.name(), it.get_str("use").unwrap_or("").to_string()))
            .unwrap_or_default();
        Ok((json!({"i": i, "name": name, "use": use_}), events))
    }
    pub fn old_tpl_use(&mut self, name: Option<&str>, tag: &str) -> Result<(Value, Vec<Event>)> {
        if self.templates.is_empty() {
            return Err(HcError::Invalid(
                "没有模板可挂（模板库是空的，先新建一个）".into(),
            ));
        }
        let chosen = name
            .and_then(|n| {
                self.templates
                    .iter()
                    .find(|t| t.name == n)
                    .map(|t| t.name.clone())
            })
            .unwrap_or_else(|| self.templates[0].name.clone());
        let events = self.dispatch(Cmd::TplUse {
            name: Some(chosen.clone()),
            tag: tag.to_string(),
        })?;
        let use_ = self
            .templates
            .iter()
            .find(|t| t.name == chosen)
            .and_then(|t| t.extra.get("use"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let uses = self
            .library
            .tags()?
            .get("uses")
            .cloned()
            .unwrap_or_else(|| json!([]));
        Ok((
            json!({
                "name": chosen,
                "use": use_,
                "uses": uses,
            }),
            events,
        ))
    }
    pub fn old_plan_use_filter(&mut self, tag: &str) -> Value {
        let u = tag.trim().to_string();
        let uses = self
            .library
            .tags()
            .ok()
            .and_then(|t| t.get("uses").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        if !u.is_empty() && uses.iter().any(|x| x.as_str() == Some(u.as_str())) {
            self.use_filter = u;
        } else {
            self.use_filter.clear();
        }
        let showing = if self.use_filter.is_empty() {
            self.plan.items.len()
        } else {
            self.plan
                .items
                .iter()
                .filter(|it| it.get_str("use") == Some(self.use_filter.as_str()))
                .count()
        };
        json!({"filter": self.use_filter, "showing": showing, "total": self.plan.items.len()})
    }
    pub fn old_home(&mut self, action: &str, on: Option<bool>, pick: Option<Vec<String>>) -> Value {
        match action {
            "show" => {
                self.home_visible = true;
                json!({"home": true})
            }
            "hide" => {
                self.home_visible = false;
                json!({"home": false})
            }
            _ => {
                if let Some(on) = on {
                    self.home_manage = on;
                }
                if let Some(pick) = pick {
                    self.home_picked = pick;
                }
                json!({
                    "manage": self.home_manage,
                    "picked": self.home_picked,
                    "total": self.sessions.list.len(),
                })
            }
        }
    }
    pub fn old_item_free_edit(&mut self, index: Option<usize>, on: Option<bool>) -> Result<Value> {
        let i = index.unwrap_or(self.item_index);
        let it = self
            .plan
            .item(i)
            .ok_or_else(|| HcError::NotFound("项不存在".into()))?;
        if on == Some(false) {
            self.free_edit = false;
        } else if on == Some(true) {
            self.free_edit = true;
        }
        Ok(json!({
            "edit": self.free_edit,
            "layout": it.get_str("layout").unwrap_or("lines"),
            "blocks": it.get_array("blocks").map(|a| a.len()).unwrap_or(0),
        }))
    }
    pub fn old_bible_versions(&mut self) -> Result<Value> {
        self.library.bible_versions()
    }
    pub fn old_bible_version(&mut self, key: &str) -> Result<Value> {
        self.library.switch_bible_version(key)
    }
    /// UI 1:1：首页全局搜索（场次名 / 节目名 / 页面正文），跨本机全部场次文件。
    /// 返回 `{q,total,hits:[{kind:"session"|"item"|"content", sessionId, sessionName, itemIndex, itemName, pageIndex, text}]}`。
    pub fn global_search(&self, q: &str, limit: usize) -> Value {
        // 6.3 runHomeGlobalSearch：空白分词的任一词命中；场次名 / 节目·歌曲名（含 ref）/ 每页正文（歌词·经文）
        let q_raw = q.trim().to_string();
        let terms: Vec<String> = q_raw
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if terms.is_empty() {
            return json!({"q": "", "total": 0, "hits": []});
        }
        let hit = |s: &str| -> bool {
            let low = s.to_lowercase();
            terms.iter().any(|t| low.contains(t.as_str()))
        };
        let excerpt = |s: &str| -> String {
            for line in s.split('\n') {
                if !hit(line) {
                    continue;
                }
                let trimmed = line.trim();
                let chars: Vec<char> = trimmed.chars().collect();
                if chars.len() <= 72 {
                    return chars.into_iter().collect();
                }
                let low_chars: Vec<char> = trimmed.to_lowercase().chars().collect();
                let mut at = 0usize;
                'outer: for t in &terms {
                    let tc: Vec<char> = t.chars().collect();
                    if tc.is_empty() || low_chars.len() < tc.len() {
                        continue;
                    }
                    for i in 0..=low_chars.len() - tc.len() {
                        if low_chars[i..i + tc.len()] == tc[..] {
                            at = i;
                            break 'outer;
                        }
                    }
                }
                let start = at.saturating_sub(22);
                let end = (start + 72).min(chars.len());
                let mut out: String = chars[start..end].iter().collect();
                if start > 0 {
                    out.insert(0, '…');
                }
                if end < chars.len() {
                    out.push('…');
                }
                return out;
            }
            String::new()
        };
        let mut hits: Vec<Value> = Vec::new();
        let mut total = 0usize;
        let mut push = |h: Value| {
            total += 1;
            if hits.len() < limit {
                hits.push(h);
            }
        };
        for meta in &self.sessions.list {
            let sname = meta.name.clone().to_string();
            if hit(&sname) {
                push(json!({
                    "kind": "session", "sessionId": meta.id, "sessionName": sname,
                    "itemIndex": 0, "itemName": "", "itemType": "", "pageIndex": 0,
                    "text": meta.at.clone().unwrap_or_default()
                }));
            }
            let Ok(sf) = self.store.load_session(&meta.id) else {
                continue;
            };
            for (ii, it) in sf.plan.items.iter().enumerate() {
                let iname = it.name().to_string();
                let itype = it.kind().as_str().to_string();
                let iref = it.get_str("ref").unwrap_or("");
                if hit(&iname) || (!iref.is_empty() && hit(iref)) {
                    push(json!({
                        "kind": "item", "sessionId": meta.id, "sessionName": sname,
                        "itemIndex": ii, "itemName": iname, "itemType": itype, "pageIndex": 0, "text": ""
                    }));
                }
                let pages = build_pages(it).len().max(1);
                for pi in 0..pages {
                    let Some(pc) = page_content(&sf.plan, ii, pi) else {
                        continue;
                    };
                    let text = page_text_of(&pc);
                    if hit(&text) {
                        push(json!({
                            "kind": "content", "sessionId": meta.id, "sessionName": sname,
                            "itemIndex": ii, "itemName": iname, "itemType": itype, "pageIndex": pi,
                            "text": excerpt(&text)
                        }));
                    }
                }
            }
        }
        // 场次名命中排最前，其次节目名，再正文
        hits.sort_by_key(|h| match h.get("kind").and_then(Value::as_str) {
            Some("session") => 0,
            Some("item") => 1,
            _ => 2,
        });
        json!({"q": q_raw, "total": total, "hits": hits})
    }

    pub fn materials_value(&self) -> Result<Value> {
        let m = self.store.load_materials()?;
        serde_json::to_value(m).map_err(|e| HcError::Invalid(format!("materials: {e}")))
    }
    /// A7（W9c）：大歌库搜索（6.3 content/library/songlib，6.8 万首，含 zh-hant 繁体版；`hant=false` 不搜繁体）。
    pub fn songlib_search(
        &self,
        tokens: &[String],
        by_name: bool,
        with_lyric: bool,
        hant: bool,
        limit: usize,
    ) -> Vec<Value> {
        let root = self.store.paths().fonts_root.clone();
        hc_library::songlib::search(&root, tokens, by_name, with_lyric, hant, limit)
    }
    /// P9-2：字体清单（系统兜底微软雅黑 + content/fonts 的 `_fonts_meta.json` / 目录扫描）。
    pub fn fonts_list(&self) -> Value {
        Value::Array(hc_library::fonts::list(
            &self.store.paths().fonts_root,
            true,
        ))
    }

    /// B7：字体根目录（`content/fonts`）。
    pub fn fonts_root_dir(&self) -> std::path::PathBuf {
        self.store.paths().fonts_root.clone()
    }

    /// B7：导出单个字体到指定路径（`dest` 缺省报错，由调用方先弹另存框）。
    pub fn fonts_export_one(&self, file: &str, dest: &str) -> Result<Value> {
        if dest.trim().is_empty() {
            return Err(HcError::Invalid("缺少保存路径 dest".into()));
        }
        let bytes = hc_library::fonts::export_one(&self.store.paths().fonts_root, file)?;
        let p = std::path::PathBuf::from(dest);
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| HcError::io_at(parent, e))?;
            }
        }
        std::fs::write(&p, &bytes).map_err(|e| HcError::io_at(&p, e))?;
        Ok(json!({"ok": true, "path": dest, "bytes": bytes.len(), "file": file}))
    }

    /// B7：打包整套字体 zip（含 `_fonts_meta.json`）并写到 `dest`。
    pub fn fonts_export_pack(&self, dest: &str) -> Result<Value> {
        if dest.trim().is_empty() {
            return Err(HcError::Invalid("缺少保存路径 dest".into()));
        }
        let bytes = hc_library::fonts::pack_zip(&self.store.paths().fonts_root)?;
        let p = std::path::PathBuf::from(dest);
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| HcError::io_at(parent, e))?;
            }
        }
        std::fs::write(&p, &bytes).map_err(|e| HcError::io_at(&p, e))?;
        Ok(json!({"ok": true, "path": dest, "bytes": bytes.len()}))
    }

    /// B6：素材库整份目录（`data/materials.json`）。
    pub fn materials_catalog(&self) -> Result<Value> {
        self.materials_value()
    }

    /// 设置素材库扫描根目录（视频/图片文件夹）并写回 `data/materials.json`。
    /// 只改 `roots`，不删除/移动任何本机文件；已有 items 保留到下一次重新扫描。
    pub fn materials_set_roots(&self, args: &Value) -> Result<Value> {
        let arr = args
            .get("roots")
            .and_then(Value::as_array)
            .ok_or_else(|| HcError::Invalid("缺 roots 数组".into()))?;
        let defaults = [("app", "本机素材总库"), ("img", "素材总库（图片）")];
        let mut roots: Vec<Value> = Vec::new();
        for (idx, r) in arr.iter().enumerate() {
            let raw = r
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .replace('\\', "/");
            let path = raw.trim_end_matches('/');
            let path = if path.len() == 2 && path.ends_with(':') {
                format!("{path}/")
            } else {
                path.to_string()
            };
            if path.is_empty() {
                continue;
            }
            if !Path::new(&path).is_dir() {
                return Err(HcError::Invalid(format!("文件夹不存在：{path}")));
            }
            let (def_key, def_label) = defaults
                .get(idx)
                .copied()
                .unwrap_or(("app", "本机素材总库"));
            let key = r
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(def_key)
                .to_string();
            if roots
                .iter()
                .any(|x| x.get("key").and_then(Value::as_str) == Some(key.as_str()))
            {
                return Err(HcError::Invalid(format!("重复的素材目录键：{key}")));
            }
            let label = r
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(def_label)
                .to_string();
            roots.push(json!({"key": key, "label": label, "path": path}));
        }
        if roots.is_empty() {
            return Err(HcError::Invalid("至少保留一个素材文件夹".into()));
        }
        let roots_val = Value::Array(roots);
        let mut m = self.store.load_materials().unwrap_or_default();
        m.insert("roots".into(), roots_val.clone());
        m.insert("updatedAt".into(), json!(hc_base::time::now_iso()));
        hc_library::materials::save(&self.store, &m)?;
        Ok(json!({"ok": true, "roots": roots_val}))
    }

    /// B6：扫描素材根目录并写回（roots/policy 缺省沿用现有目录/策略）。
    pub fn materials_scan(&self, args: &Value) -> Result<Value> {
        let existing = self.store.load_materials().unwrap_or_default();
        let roots = args
            .get("roots")
            .filter(|v| v.is_array())
            .cloned()
            .or_else(|| existing.get("roots").cloned())
            .unwrap_or_else(|| json!([]));
        let policy = args
            .get("policy")
            .filter(|v| v.is_object())
            .cloned()
            .or_else(|| existing.get("policy").cloned())
            .unwrap_or_else(|| json!({}));
        let machine = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "本机".into());
        let mf = hc_library::materials::scan(
            &existing,
            &roots,
            &policy,
            &machine,
            &hc_base::time::now_iso(),
        );
        hc_library::materials::save(&self.store, &mf)?;
        let mut v =
            serde_json::to_value(&mf).map_err(|e| HcError::Invalid(format!("materials: {e}")))?;
        if let Some(o) = v.as_object_mut() {
            o.insert("ok".into(), json!(true));
        }
        Ok(v)
    }

    /// T01：后台扫描所需的输入快照（短锁内取一次，随后扫描线程无锁跑）。
    pub fn materials_scan_bundle(&self, args: &Value) -> Result<Value> {
        let existing = self.store.load_materials().unwrap_or_default();
        let roots = args
            .get("roots")
            .filter(|v| v.is_array())
            .cloned()
            .or_else(|| existing.get("roots").cloned())
            .unwrap_or_else(|| json!([]));
        let policy = args
            .get("policy")
            .filter(|v| v.is_object())
            .cloned()
            .or_else(|| existing.get("policy").cloned())
            .unwrap_or_else(|| json!({}));
        let machine = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "本机".into());
        let user_order: Vec<String> = self
            .settings
            .extra
            .get("materialOrder")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Ok(json!({
            "existing": existing,
            "roots": roots,
            "policy": policy,
            "machine": machine,
            "user_order": user_order,
        }))
    }

    /// T01：扫描结果提交（短锁）：用最新 deletedIds 再过滤一次（防扫描期间用户移除被复活），
    /// 修正 stats.removed/kept 后原子保存 materials.json。
    pub fn materials_scan_commit(&self, mf: Value) -> Result<Value> {
        let mut m: hc_model::MaterialFile = serde_json::from_value(mf)
            .map_err(|e| HcError::Invalid(format!("materials_scan_commit 解析失败: {e}")))?;
        let latest = self.store.load_materials().unwrap_or_default();
        let deleted: std::collections::HashSet<String> = latest
            .get("deletedIds")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut newly_removed: u64 = 0;
        let mut new_len: Option<usize> = None;
        if let Some(arr) = m.get_mut("items").and_then(Value::as_array_mut) {
            let before = arr.len();
            arr.retain(|it| {
                let id = it.get("id").and_then(Value::as_str).unwrap_or("");
                !deleted.contains(id)
            });
            newly_removed = (before - arr.len()) as u64;
            new_len = Some(arr.len());
        }
        if let Some(st) = m.get_mut("stats").and_then(Value::as_object_mut) {
            if newly_removed > 0 {
                let cur = st.get("removed").and_then(Value::as_u64).unwrap_or(0);
                st.insert("removed".into(), json!(cur + newly_removed));
            }
            if let Some(len) = new_len {
                st.insert("kept".into(), json!(len as u64));
            }
        }
        m.insert("updatedAt".into(), json!(hc_base::time::now_iso()));
        hc_library::materials::save(&self.store, &m)?;
        let mut v =
            serde_json::to_value(&m).map_err(|e| HcError::Invalid(format!("materials: {e}")))?;
        if let Some(o) = v.as_object_mut() {
            o.insert("ok".into(), json!(true));
        }
        Ok(v)
    }

    /// T01：按 id patch 缩略图字段（cover/thumbAt/thumbSrc/thumbFailAt），只改这些字段并原子保存。
    pub fn materials_apply_thumbs(&self, updates: &Value) -> Result<Value> {
        let arr_updates = updates
            .get("updates")
            .and_then(Value::as_array)
            .or_else(|| updates.as_array())
            .cloned()
            .unwrap_or_default();
        if arr_updates.is_empty() {
            return Ok(json!({"ok": true, "updated": 0}));
        }
        let mut m = self.store.load_materials()?;
        let mut changed = 0u64;
        if let Some(items) = m.get_mut("items").and_then(Value::as_array_mut) {
            for u in &arr_updates {
                let Some(id) = u.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(it) = items
                    .iter_mut()
                    .find(|it| it.get("id").and_then(Value::as_str) == Some(id))
                else {
                    continue;
                };
                let Some(obj) = it.as_object_mut() else {
                    continue;
                };
                let mut any = false;
                for k in ["cover", "thumbAt", "thumbSrc", "thumbFailAt"] {
                    if let Some(v) = u.get(k) {
                        obj.insert(k.to_string(), v.clone());
                        any = true;
                    }
                }
                if any {
                    changed += 1;
                }
            }
        }
        if changed > 0 {
            m.insert("updatedAt".into(), json!(hc_base::time::now_iso()));
            hc_library::materials::save(&self.store, &m)?;
        }
        Ok(json!({"ok": true, "updated": changed}))
    }

    fn save_materials_map(&self, m: &Map<String, Value>) -> Result<()> {
        let mf = m.clone();
        hc_library::materials::save(&self.store, &mf)
    }

    /// B6：设置素材分组（组必须是现有 groups 之一）。
    pub fn materials_set_group(&self, args: &Value) -> Result<Value> {
        let id = args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let group = args
            .get("group")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if id.is_empty() || group.is_empty() {
            return Err(HcError::Invalid("缺素材或分组".into()));
        }
        let mut m = self.store.load_materials()?;
        let groups: Vec<String> = m
            .get("groups")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if !groups.iter().any(|g| g == &group) {
            return Err(HcError::Invalid("没有这个分组".into()));
        }
        let count = {
            let items = m.entry("items".to_string()).or_insert_with(|| json!([]));
            let Some(arr) = items.as_array_mut() else {
                return Err(HcError::Invalid("素材库还没有扫描".into()));
            };
            let Some(item) = arr
                .iter_mut()
                .find(|it| it.get("id").and_then(Value::as_str) == Some(id.as_str()))
            else {
                return Err(HcError::NotFound("素材已经不在库里".into()));
            };
            if let Some(o) = item.as_object_mut() {
                o.insert("group".into(), json!(group));
            }
            arr.len()
        };
        let now = hc_base::time::now_iso();
        m.insert("updatedAt".into(), json!(now));
        let m2 = m.clone();
        self.save_materials_map(&m2)?;
        Ok(json!({"ok": true, "id": id, "group": group, "count": count}))
    }

    /// B6：从素材库移除（进 deletedIds，之后 rescan 不再收录）。
    pub fn materials_remove(&self, args: &Value) -> Result<Value> {
        let id = args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if id.is_empty() {
            return Err(HcError::Invalid("缺素材 id".into()));
        }
        let mut m = self.store.load_materials()?;
        let Some(arr) = m.get_mut("items").and_then(Value::as_array_mut) else {
            return Err(HcError::Invalid("素材库还没有扫描".into()));
        };
        let Some(pos) = arr
            .iter()
            .position(|it| it.get("id").and_then(Value::as_str) == Some(id.as_str()))
        else {
            return Err(HcError::NotFound("素材已经不在库里".into()));
        };
        let removed = arr.remove(pos);
        let name = removed
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let count = arr.len();
        let deleted = m
            .entry("deletedIds".to_string())
            .or_insert_with(|| json!([]));
        if let Some(d) = deleted.as_array_mut() {
            if !d.iter().any(|x| x.as_str() == Some(id.as_str())) {
                d.push(json!(id));
            }
        }
        m.insert("updatedAt".into(), json!(hc_base::time::now_iso()));
        let m2 = m.clone();
        self.save_materials_map(&m2)?;
        Ok(json!({"ok": true, "removed": name, "count": count, "deleted": id}))
    }

    /// B6：按 ids 重排（未列出的条目按原顺序接在后面）。
    pub fn materials_reorder(&self, args: &Value) -> Result<Value> {
        let ids: Vec<String> = args
            .get("ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .ok_or_else(|| HcError::Invalid("排序列表不对".into()))?;
        let mut m = self.store.load_materials()?;
        let Some(arr) = m.get_mut("items").and_then(Value::as_array_mut) else {
            return Err(HcError::Invalid("素材库还没有扫描".into()));
        };
        let mut ordered: Vec<Value> = Vec::new();
        for id in &ids {
            if let Some(pos) = arr
                .iter()
                .position(|it| it.get("id").and_then(Value::as_str) == Some(id.as_str()))
            {
                ordered.push(arr.remove(pos));
            }
        }
        ordered.append(arr);
        let count = ordered.len();
        *arr = ordered;
        m.insert("updatedAt".into(), json!(hc_base::time::now_iso()));
        let m2 = m.clone();
        self.save_materials_map(&m2)?;
        Ok(json!({"ok": true, "count": count}))
    }

    /// B6：保存素材网格列数（0..8）。
    pub fn materials_layout(&self, args: &Value) -> Result<Value> {
        let raw = args
            .get("cols")
            .and_then(Value::as_f64)
            .or_else(|| {
                args.get("cols")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok())
            })
            .unwrap_or(0.0);
        let cols = raw.clamp(0.0, 8.0) as i64;
        let mut m = self.store.load_materials()?;
        m.insert("cols".into(), json!(cols));
        m.insert("updatedAt".into(), json!(hc_base::time::now_iso()));
        let m2 = m.clone();
        self.save_materials_map(&m2)?;
        Ok(json!({"ok": true, "cols": cols}))
    }

    /// 投影窗用快照：完整 plan + 当前光标 + settings（P6-5：`bgSound` 背景视频出声开关等；
    /// display-svc 收到 `SettingsChanged` 等事件后重拉本快照，重建 RenderDoc 并更新播放规则）。
    pub fn display_snapshot(&self) -> Value {
        let (di, dp) = self.display_cursor();
        json!({
            "plan": self.plan,
            "itemIndex": di,
            "pageIndex": dp,
            "settings": self.settings,
            "seq": self.stage_seq,
            "revision": self.revision,
            // 通知跑马灯：投影窗/预览据此画底栏滚动条（30 秒由 NoticeState.until_ms 判定过期）
            "notice": self.notice,
        })
    }

    /// 切屏：投影显示位置（独立于编辑光标）。`item=None` 表示回到跟随编辑页。
    pub fn display_cursor(&self) -> (usize, usize) {
        let len = self.plan.items.len();
        if len == 0 {
            return (0, 0);
        }
        if let Some(i) = self.display_item.filter(|i| *i < len) {
            let pages = self.plan.items[i].page_count().max(1);
            let p = self.display_page.unwrap_or(0).min(pages - 1);
            (i, p)
        } else {
            (self.item_index, self.page_index)
        }
    }

    /// T04：投影窗实际输出光标——冻结时固定在 pin（按当前 plan 边界 clamp），否则沿用切屏/编辑光标。
    fn display_output_cursor(&self) -> (usize, usize) {
        if self.display_frozen {
            if let Some((i, p)) = self.display_frozen_cursor {
                let len = self.plan.items.len();
                if len == 0 {
                    return (0, 0);
                }
                let i = i.min(len - 1);
                let pages = self.plan.items[i].page_count().max(1);
                return (i, p.min(pages - 1));
            }
        }
        self.display_cursor()
    }

    fn clear_display_freeze(&mut self) {
        self.display_frozen = false;
        self.display_frozen_cursor = None;
    }

    /// B3：投影窗专用瘦快照——只带当前项（`itemIndex:0`）+ settings + seq，避免每事件 470KB 整份 plan。
    pub fn display_view(&self) -> Value {
        let (di, dp) = self.display_output_cursor();
        let item = self.plan.item(di).cloned();
        let items: Vec<PlanItem> = item.into_iter().collect();
        let slim = json!({
            "version": self.plan.version,
            "name": self.plan.name,
            "items": items,
        });
        json!({
            "plan": slim,
            "itemIndex": 0,
            "pageIndex": dp,
            "settings": self.settings,
            "seq": self.stage_seq,
            "revision": self.revision,
            "slim": true,
            // 通知跑马灯：瘦快照也带通知，投影窗才能画底栏滚动条
            "notice": self.notice,
        })
    }

    /// B4：DisplayStatus `{open, monitor, seq, acked_seq, width, height, frozen}`。
    pub fn display_status(&self) -> Value {
        json!({
            "open": self.display_open,
            "monitor": self.display_monitor,
            "seq": self.stage_seq,
            "acked_seq": self.display_acked_seq,
            "width": self.display_width,
            "height": self.display_height,
            "frozen": self.display_frozen,
        })
    }

    /// B4：投影窗回执（DisplayAck）——更新实际 open/monitor/size 与 acked_seq，返回最新 DisplayStatus。
    pub fn display_ack(&mut self, args: &Value) -> Value {
        if let Some(seq) = args.get("seq").and_then(Value::as_u64) {
            if seq > self.display_acked_seq {
                self.display_acked_seq = seq;
            }
        }
        if let Some(open) = args.get("open").and_then(Value::as_bool) {
            self.display_open = open;
        }
        if let Some(m) = args.get("monitor") {
            self.display_monitor = m.as_u64().map(|v| v as usize);
        }
        if let Some(w) = args.get("width").and_then(Value::as_u64) {
            self.display_width = w as u32;
        }
        if let Some(h) = args.get("height").and_then(Value::as_u64) {
            self.display_height = h as u32;
        }
        if !self.display_open {
            self.clear_display_freeze();
        }
        self.display_status()
    }

    fn save_display_state(&self) {
        let v = json!({
            "on": self.display_open,
            "monitor": self.display_monitor,
            "at": now_ms(),
        });
        let _ = self.store.save_display_state(&v);
    }

    /// B4：core 侧投影租约（单 owner、TTL 自动失效、同 owner 续租、console 可 takeOver）。
    fn lease_alive(&self, now: i64) -> bool {
        !self.proj_lease_owner.is_empty() && now < self.proj_lease_expires_ms
    }
    pub fn proj_lease_snapshot(&self) -> Value {
        let now = now_ms();
        if self.lease_alive(now) {
            json!({"owner": self.proj_lease_owner, "expiresAt": self.proj_lease_expires_ms, "now": now})
        } else {
            json!({"owner": "", "expiresAt": 0, "now": now})
        }
    }
    pub fn proj_lease_acquire(&mut self, owner: &str, ttl_ms: i64) -> Value {
        let owner = owner.trim();
        if owner.is_empty() {
            return json!({"ok": false, "code": "HC_PROJECTION_OWNER_REQUIRED"});
        }
        let ttl = if ttl_ms <= 0 {
            15000
        } else {
            ttl_ms.clamp(3000, 120_000)
        };
        let now = now_ms();
        if self.lease_alive(now) && self.proj_lease_owner != owner {
            return json!({
                "ok": false,
                "code": "HC_PROJECTION_IN_USE",
                "holder": self.proj_lease_owner,
                "expiresAt": self.proj_lease_expires_ms,
            });
        }
        self.proj_lease_owner = owner.to_string();
        self.proj_lease_expires_ms = now + ttl;
        json!({"ok": true, "lease": {"owner": owner, "expiresAt": self.proj_lease_expires_ms, "ttlMs": ttl}})
    }
    pub fn proj_lease_release(&mut self, owner: &str) -> Value {
        let owner = owner.trim();
        let now = now_ms();
        if self.lease_alive(now) && self.proj_lease_owner != owner {
            return json!({"ok": false, "code": "HC_PROJECTION_NOT_OWNER", "holder": self.proj_lease_owner});
        }
        self.proj_lease_owner.clear();
        self.proj_lease_expires_ms = 0;
        json!({"ok": true})
    }
    pub fn proj_lease_takeover(&mut self, owner: &str) -> Value {
        let owner = if owner.trim().is_empty() {
            "console"
        } else {
            owner.trim()
        };
        let prev = if self.lease_alive(now_ms()) {
            self.proj_lease_owner.clone()
        } else {
            String::new()
        };
        let now = now_ms();
        self.proj_lease_owner = owner.to_string();
        self.proj_lease_expires_ms = now + 15000;
        json!({"ok": true, "holder": owner, "prev": prev, "lease": {"owner": owner, "expiresAt": self.proj_lease_expires_ms}})
    }

    /// 导入场次包 / 旧节目单 JSON：Plan 存成新场次（不切当前），返回场次 id。
    pub fn import_plan_value(&mut self, v: &Value, name_hint: &str, src: &str) -> Result<String> {
        let mut plan: Plan = serde_json::from_value(v.clone())
            .map_err(|e| HcError::Invalid(format!("节目单格式不对：{e}")))?;
        if plan.name.trim().is_empty() {
            plan.name = if name_hint.trim().is_empty() {
                "导入的场次".to_string()
            } else {
                name_hint.to_string()
            };
        }
        // 导入包自带的背景（音乐/视频/图片）同时登记进背景库，之后可直接从「已入库背景」选用。
        for it in plan.items.iter() {
            for (bg, th) in item_bg_entries(it) {
                register_bg_in_library(&self.store, &bg, &th);
            }
        }
        let id = gen_id("s");
        let at = now_local();
        let sf = SessionFile {
            id: id.clone(),
            name: plan.name.clone(),
            at: Some(at.clone()),
            count: Some(plan.items.len() as i64),
            src: Some(src.to_string()),
            plan,
            extra: Map::new(),
        };
        self.store.save_session(&sf)?;
        self.sessions.list.retain(|m| m.id != id);
        self.sessions.list.push(SessionMeta {
            id: id.clone(),
            name: sf.name.clone(),
            at: Some(at),
            count: sf.count.unwrap_or(0),
            thumb: Some(String::new()),
            src: Some(src.to_string()),
            file_name: None,
            extra: Map::new(),
        });
        self.store.save_sessions_index(&self.sessions)?;
        Ok(id)
    }

    /// media-svc 最近一次上报的 `MediaState`（P6-4；未上报过为 `null`）。
    /// 数据根目录（data/，场次包附件解包用）。
    pub fn data_root_dir(&self) -> Result<std::path::PathBuf> {
        Ok(self.store.data_root().to_path_buf())
    }
    pub fn media_state(&self) -> &Value {
        &self.media_state
    }

    pub fn state_summary(&self) -> Value {
        let item = self.plan.item(self.item_index);
        // P7-2：带一份精简节目清单（名字/类型/页数）供控制台左栏节目单直接渲染
        let items: Vec<Value> = self
            .plan
            .items
            .iter()
            .map(|i| {
                json!({
                    "name": i.name(),
                    "type": i.kind().as_str(),
                    "pageCount": i.page_count(),
                })
            })
            .collect();
        json!({
            "name": self.plan.name,
            "revision": self.revision,
            "dirty": self.dirty,
            "itemCount": self.plan.item_count(),
            "itemIndex": self.item_index,
            "pageIndex": self.page_index,
            "pageCount": item.map(|i| i.page_count()).unwrap_or(0),
            "itemName": item.map(|i| i.name()).unwrap_or(""),
            "itemType": item.map(|i| i.kind().as_str().to_string()).unwrap_or_default(),
            "currentSession": self.current_session,
            "media": self.media_state,
            // P7-11：当前通知（`{text, until_ms}` 或 null；30 秒自动过期，NoticeChanged 触发 UI 重拉）
            "notice": self.notice,
            // B4：投影窗状态（open/monitor/seq/acked_seq/width/height）
            "display": self.display_status(),
            // W9b-2（A1）：投影窗上报的节目媒体状态（媒体播放条：paused/position_ms/duration_ms/volume/loop/duck）
            "video": self.video_state,
            "items": items,
            // 当前项模板与正文字体样式（P7-5 前置「快捷样式·模板」条用；完整样式面板 P7-7）
            "itemTpl": item.and_then(|i| i.tpl()).unwrap_or(""),
            "itemStyle": item.and_then(|i| i.get("style")).cloned().unwrap_or(Value::Null),
            // P7-7：标题样式（样式面板切「标题」时编辑它；缺省 null）
            "itemTitleStyle": item.and_then(|i| i.get("titleStyle")).cloned().unwrap_or(Value::Null),
            // P7-11C：软件默认设置（设置窗：默认缩放/字体/背景音乐闪避）
            "settings": self.settings,
            // 内置音乐（plan.musicList：`{order,title,src}`；右栏「内置音乐」列表直接显示）
            "musicList": self.plan.music_list(),
        })
    }

    /// P8-5 第二刀：投屏 live 帧（`data/live-state.json` 的 `payload`，stage.v1 信封）。
    /// 电视端兜底页/旧 display-web 按 `protocol/seq/sessionRevision` 只增应用，内层是保守整版画面
    /// （标题+正文 html、style、page、video、notice；本地媒体路径原样写，LAN `/api/display` 读侧再改写）。
    pub fn live_state_doc(&self, seq: i64) -> Value {
        let item = self.plan.item(self.item_index);
        let item_name = item.map(|i| i.name()).unwrap_or_default();
        let pages_len = item.map(|i| build_pages(i).len().max(1)).unwrap_or(1);
        let item_total = self.plan.items.len().max(1);
        let text = page_content(&self.plan, self.item_index, self.page_index)
            .map(|c| page_text_of(&c))
            .unwrap_or_default();
        // 2026-12-28：只有“新建空场次/新建白底空白页”兜底为白底深字；歌曲/经文等普通节目保持原黑底米字。
        let legacy_white = match item {
            None => true,
            Some(it) => {
                it.get_bool("bgCustom").unwrap_or(false)
                    && it.get_str("bgColor") == Some("#ffffff")
                    && it.get_str("bg").unwrap_or("").trim().is_empty()
            }
        };
        let legacy_bg = if legacy_white { "#ffffff" } else { "#05070c" };
        let legacy_fg = if legacy_white { "#111111" } else { "#f3ead8" };
        let mut html = String::new();
        let mut video = Value::Null;
        if let Some(it) = item {
            let kind = it.kind();
            let src = it.get_str("src").unwrap_or("").to_string();
            let volume = it
                .get("volume")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(1));
            let is_video = matches!(kind, ItemKind::Video) && !src.is_empty();
            let is_audio = matches!(kind, ItemKind::Audio) && !src.is_empty();
            if is_video {
                video = json!({"src": src, "audio": false, "playing": true, "loop": false, "volume": volume});
            } else {
                let title_html = html_escape(item_name);
                let body_html: String = if text.is_empty() {
                    "<div> </div>".to_string()
                } else {
                    text.split('\n')
                        .map(|x| {
                            format!(
                                "<div>{}</div>",
                                html_escape(if x.is_empty() { " " } else { x })
                            )
                        })
                        .collect()
                };
                html = format!(
                    "<div style=\"display:flex;flex-direction:column;align-items:center;justify-content:center;gap:26px;text-align:center;width:100%;color:{legacy_fg}\"><div style=\"font-size:clamp(30px,3.1vw,64px);letter-spacing:.08em;opacity:.72\">{title_html}</div><div style=\"font-size:clamp(42px,4.6vw,108px);line-height:1.45;max-width:88vw\">{body_html}</div></div>"
                );
                if is_audio {
                    video = json!({"src": src, "audio": true, "playing": true, "loop": false, "volume": volume});
                }
            }
        }
        let notice = match &self.notice {
            Some(n) if n.is_active(now_ms()) => n.text.clone(),
            _ => String::new(),
        };
        let page_label = format!(
            "{} / {} · {}/{}",
            self.item_index + 1,
            item_total,
            self.page_index + 1,
            pages_len
        );
        let payload = json!({
            "html": html,
            "fsr": "9",
            "cls": "layer mid-pos",
            "padBottom": "0",
            "dim": 0,
            "style": {
                "color": legacy_fg,
                "font": "'Noto Serif SC', 'Songti SC', 'SimSun', serif",
                "shadow": if legacy_white { "none" } else { "0 3px 22px rgba(0,0,0,.72)" },
                "bgColor": legacy_bg,
                "bgAlpha": 1,
                "lineHeight": 1.45,
                "align": "center",
                "posX": 0
            },
            "images": [],
            "meta": item_name,
            "page": page_label,
            "bg": "",
            "bgColor": legacy_bg,
            "video": video,
            "notice": notice,
            "empty": item.is_none(),
            "itemIndex": self.item_index,
            "pageIndex": self.page_index,
            "itemName": item_name,
        });
        json!({
            "protocol": "stage.v1",
            "schemaVersion": 1,
            "seq": seq,
            "sessionRevision": self.revision,
            "itemIndex": self.item_index,
            "itemName": item_name,
            "pageIndex": self.page_index,
            "owner": "console",
            "sentAt": now_ms(),
            "payload": payload,
        })
    }

    /// P8-5 第二刀：原子写 `data/live-state.json`（tmp+rename）。
    /// seq = `max(上一帧 seq+1, 当前毫秒)`——单调递增，电视端只认 seq 变大的帧，重启后也不会被当旧帧丢弃。
    pub fn write_live_state(&self) -> std::result::Result<(), String> {
        let dir = self.store.data_root().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| format!("建目录失败：{e}"))?;
        let path = dir.join("live-state.json");
        let prev = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("payload").cloned())
            .filter(|p| p.get("protocol").and_then(Value::as_str) == Some("stage.v1"))
            .and_then(|p| p.get("seq").and_then(Value::as_i64))
            .unwrap_or(0);
        let seq = (prev + 1).max(now_ms());
        let doc = json!({
            "updated": hc_base::time::now_iso(),
            "payload": self.live_state_doc(seq),
        });
        let tmp = dir.join(format!("live-state.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, doc.to_string()).map_err(|e| format!("写临时文件失败：{e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename 失败：{e}")
        })
    }

    /// P8-5：提词器 LAN 服务读的 `data/prompter-state.json` 内容（对齐旧版 `STATE_FILE` 的 raw 字段）。
    /// 字段：itemIndex/itemName/itemType/pageIndex/pageTotal/pageId/currentText/nextText/nextLabel/
    /// currentAtItem/currentAtPage/currentAtPageId/durationSec/audience/navSource/navSeq/revision/updated。
    pub fn prompter_state_doc(&self) -> Value {
        let item = self.plan.item(self.item_index);
        let item_name = item.map(|i| i.name()).unwrap_or_default();
        let item_type = item
            .map(|i| i.kind().as_str().to_string())
            .unwrap_or_default();
        let pages = item.map(build_pages).unwrap_or_default();
        let page_total = pages.len().max(1) as i64;
        let page_index = self.page_index as i64;
        // 稳定页 id 只认节目项里已存的 v2Pages 槽位（旧 pageIdOf；没有就空串，不拿随机 id）
        let page_id = item
            .and_then(|it| it.get_array("v2Pages"))
            .and_then(|a| a.get(self.page_index))
            .and_then(|s| s.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let cur = page_content(&self.plan, self.item_index, self.page_index)
            .map(|c| page_text_of(&c))
            .unwrap_or_default();
        // 下一段：同项下一页 → 下一项首页（旧 buildState 语义；与当前页同文则跳过）
        let mut next = String::new();
        let mut next_label = "下一段";
        if item.is_some() {
            let ps = pages.len();
            for j in (self.page_index + 1)..ps {
                let t = page_content(&self.plan, self.item_index, j)
                    .map(|c| page_text_of(&c))
                    .unwrap_or_default();
                if !t.trim().is_empty() && t.trim() != cur.trim() {
                    next = t;
                    break;
                }
            }
        }
        if next.is_empty() {
            let items = &self.plan.items;
            'outer: for (k, it) in items.iter().enumerate().skip(self.item_index + 1) {
                let ps = build_pages(it).len().max(1);
                for j in 0..ps {
                    let t = page_content(&self.plan, k, j)
                        .map(|c| page_text_of(&c))
                        .unwrap_or_default();
                    if !t.trim().is_empty() && t.trim() != cur.trim() {
                        next = t;
                        next_label = "下一项";
                        break 'outer;
                    }
                }
            }
        }
        json!({
            "itemIndex": self.item_index,
            "itemName": item_name,
            "itemType": item_type,
            "pageIndex": page_index,
            "pageTotal": page_total,
            "pageId": page_id,
            "currentText": cur,
            "nextText": next,
            "nextLabel": next_label,
            "currentAtItem": self.item_index,
            "currentAtPage": page_index,
            "currentAtPageId": page_id,
            "durationSec": 300,
            "audience": "youth",
            "navSource": "console",
            "navSeq": 0,
            "revision": self.revision,
            "updated": hc_base::time::now_iso(),
        })
    }

    /// P8-5：原子写 `data/prompter-state.json`（tmp+rename）。保留旧文件里由 LAN 服务/控制台写入的
    /// `navSeq/navSource/audience/durationSec/shot*`——控制台推页绝不冲掉手机翻页计数（旧版「方案甲」）。
    pub fn write_prompter_state(&self) -> std::result::Result<(), String> {
        let dir = self.store.data_root().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| format!("建目录失败：{e}"))?;
        let path = dir.join("prompter-state.json");
        let mut doc = self.prompter_state_doc();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(old) = serde_json::from_str::<Value>(&text) {
                for k in [
                    "navSeq",
                    "navSource",
                    "audience",
                    "durationSec",
                    "shotRev",
                    "shotAtItem",
                    "shotAtPage",
                    "shotAtPageId",
                ] {
                    if let Some(v) = old.get(k) {
                        doc[k] = v.clone();
                    }
                }
            }
        }
        let tmp = dir.join(format!("prompter-state.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, doc.to_string()).map_err(|e| format!("写临时文件失败：{e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename 失败：{e}")
        })
    }

    // ---------- 内部工具 ----------
    fn clamp_cursor(&mut self) {
        self.item_index = clamp_index(self.item_index, self.plan.items.len());
        let pages = self
            .plan
            .item(self.item_index)
            .map(|i| i.page_count())
            .unwrap_or(0);
        self.page_index = clamp_index(self.page_index, pages);
    }

    /// 手动上一页/下一页（6.3 `stepPage`）：节目有 `playSeq` 编排时严格按编排走（同一页可多次出现；
    /// 到头停住不再前进/后退）；没有编排时走原有页序（当前项内 clamp）。
    fn step_page(&mut self, delta: i64) {
        let Some(item) = self.plan.item(self.item_index) else {
            return;
        };
        let seq = valid_play_seq(item);
        if !seq.is_empty() {
            let len = seq.len();
            let at = match self.seq_cursor {
                Some((ci, cp))
                    if ci == self.item_index && cp < len && seq[cp] == self.page_index =>
                {
                    Some(cp)
                }
                _ => seq.iter().position(|&s| s == self.page_index),
            };
            let to = match at {
                Some(a) => {
                    let t = a as i64 + delta;
                    if t < 0 || t >= len as i64 {
                        return;
                    }
                    t as usize
                }
                None => {
                    if delta > 0 {
                        0
                    } else {
                        len - 1
                    }
                }
            };
            self.page_index = seq[to];
            self.seq_cursor = Some((self.item_index, to));
            return;
        }
        self.seq_cursor = None;
        if delta > 0 {
            let pages = item.page_count();
            self.page_index = (self.page_index + 1).min(pages.saturating_sub(1));
        } else {
            self.page_index = self.page_index.saturating_sub(1);
        }
    }

    fn current_section_no(&self) -> Option<i64> {
        let item = self.plan.item(self.item_index)?;
        let pages = build_pages(item);
        let page = pages.get(self.page_index)?;
        let idx: usize = page
            .section_id
            .as_deref()?
            .strip_prefix("sec_")?
            .parse()
            .ok()?;
        let sections = item.sections();
        sections.get(idx.saturating_sub(1)).map(|s| s.no)
    }

    fn stage_doc_value(&self) -> Value {
        let Some(item) = self.plan.item(self.item_index) else {
            return json!({"empty": true});
        };
        let pages = build_pages(item);
        let Some(page) = pages.get(self.page_index) else {
            return json!({"empty": true});
        };
        let content = page_content(&self.plan, self.item_index, self.page_index);
        let c = content.unwrap_or_default();
        json!({
            "item_index": self.item_index,
            "page_index": self.page_index,
            "page_count": pages.len(),
            "item_type": item.kind().as_str(),
            "item_name": item.name(),
            "role": page.role.as_str(),
            "title": c.title,
            "lines": c.lines,
            "blocks": c.blocks,
            "bg": c.bg,
            "bg_color": c.bg_color,
        })
    }

    fn stage_event(&mut self) -> Event {
        self.stage_seq += 1;
        Event::StageDoc {
            doc: self.stage_doc_value(),
            seq: self.stage_seq,
        }
    }

    fn cursor_events(&mut self) -> Vec<Event> {
        let section_no = self.current_section_no();
        let cur = Event::CursorChanged {
            item_index: self.item_index,
            page_index: self.page_index,
            section_no,
        };
        let stage = self.stage_event();
        vec![cur, stage]
    }

    fn change_events(&mut self) -> Vec<Event> {
        let section_no = self.current_section_no();
        let plan = Event::PlanChanged {
            revision: self.revision,
            dirty: self.dirty,
            item_count: self.plan.items.len(),
        };
        let cur = Event::CursorChanged {
            item_index: self.item_index,
            page_index: self.page_index,
            section_no,
        };
        let stage = self.stage_event();
        vec![plan, cur, stage, Event::DirtyChanged { dirty: self.dirty }]
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= UNDO_MAX {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoEntry {
            plan: self.plan.clone(),
            templates: self.templates.clone(),
            item_index: self.item_index,
            page_index: self.page_index,
            dirty: self.dirty,
        });
        self.redo_stack.clear();
    }

    fn restore(&mut self, u: UndoEntry) {
        self.plan = u.plan;
        self.templates = u.templates;
        self.item_index = u.item_index;
        self.page_index = u.page_index;
        self.dirty = u.dirty;
        self.seq_cursor = None;
    }

    /// 执行一次会改状态的操作：先压撤销栈；出错回滚、成功标 dirty 并产出事件。
    fn mutate(&mut self, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<Vec<Event>> {
        self.push_undo();
        match f(self) {
            Ok(()) => {
                self.dirty = true;
                self.clamp_cursor();
                Ok(self.change_events())
            }
            Err(e) => {
                if let Some(u) = self.undo_stack.pop() {
                    self.restore(u);
                }
                Err(e)
            }
        }
    }

    fn ensure_templates(&mut self) {
        ensure_plan_templates(&mut self.plan, &self.templates, &self.settings);
        let defaults = self.settings.default_tpl.clone();
        for it in self.plan.items.iter_mut() {
            let def = template_kind_for(it)
                .and_then(|kind| defaults.get(kind))
                .map(String::as_str)
                .unwrap_or("");
            ensure_item_styles(it, &self.templates, def, false);
        }
    }

    /// 新节目：按默认模板补样式（背景由 inherit_look_bg 处理），
    /// 不回写模板身份（tpl/tplId）；未手动套用前不得挂到默认模板（现场口径）。
    fn ensure_new_item_style(&mut self, index: usize) {
        let kwargs = self.settings.default_tpl.clone();
        if let Some(it) = self.plan.items.get_mut(index) {
            let def = template_kind_for(it)
                .and_then(|kind| kwargs.get(kind))
                .map(String::as_str)
                .unwrap_or("");
            ensure_item_styles(it, &self.templates, def, true);
        }
    }

    fn item_at(&self, index: usize) -> Result<&PlanItem> {
        self.plan
            .item(index)
            .ok_or_else(|| HcError::NotFound(format!("item {index}")))
    }

    // ---------- 命令入口 ----------
    pub fn dispatch(&mut self, cmd: Cmd) -> Result<Vec<Event>> {
        match cmd {
            Cmd::NavItemPrev => {
                self.item_index = self.item_index.saturating_sub(1);
                self.page_index = 0;
                Ok(self.cursor_events())
            }
            Cmd::NavItemNext => {
                if !self.plan.items.is_empty() {
                    self.item_index = (self.item_index + 1).min(self.plan.items.len() - 1);
                }
                self.page_index = 0;
                Ok(self.cursor_events())
            }
            Cmd::NavPagePrev => {
                self.step_page(-1);
                Ok(self.cursor_events())
            }
            Cmd::NavPageNext => {
                self.step_page(1);
                Ok(self.cursor_events())
            }
            Cmd::NavGoto { item, page } => {
                self.seq_cursor = None;
                if let Some(i) = item {
                    self.item_index = clamp_index(i, self.plan.items.len());
                }
                if let Some(p) = page {
                    self.page_index = p;
                }
                self.clamp_cursor();
                Ok(self.cursor_events())
            }
            Cmd::NavGotoNo(no) => self.goto_no(no),
            Cmd::ItemAddSong {
                name,
                sections,
                lib,
            } => {
                // 我的歌库来源：查同库同名歌曲的 id（用于绑定 songId/songLib，中栏改词回写）。
                // 内置歌库/大歌库不写 songId（避免与 mylib 数字 id 混用），只记 songLib 出处，
                // 用于「存前台进我的歌库」判断是否已有歌库出处（6.3 libRef 口径）。
                let lib_clean = lib
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let my_song_id = match lib_clean.as_deref() {
                    Some(l) if l != "内置歌库" && l != "大歌库" => {
                        self.library.mylib().ok().and_then(|my| {
                            my.get("songs").and_then(Value::as_array).and_then(|arr| {
                                arr.iter()
                                    .find(|s| {
                                        s.get("name").and_then(Value::as_str) == Some(name.as_str())
                                            && s.get("lib")
                                                .and_then(Value::as_str)
                                                .unwrap_or("默认歌库")
                                                == l
                                    })
                                    .and_then(|s| s.get("id").and_then(Value::as_i64))
                            })
                        })
                    }
                    _ => None,
                };
                self.mutate(|c| {
                    let mut it = PlanItem::new(ItemKind::Poem, &name);
                    it.set("sections", serde_json::to_value(&sections)?);
                    if let Some(lib_name) = lib_clean.as_deref() {
                        if lib_name == "内置歌库" || lib_name == "大歌库" {
                            it.set("songLib", json!(lib_name));
                        } else if let Some(id) = my_song_id {
                            it.set("songId", json!(id));
                            it.set("songLib", json!(lib_name));
                        }
                    }
                    let all: Vec<String> = sections.iter().flat_map(|s| s.lines.clone()).collect();
                    it.set("lines", serde_json::to_value(all)?);
                    finish_new_item(&mut it);
                    c.plan.items.push(it);
                    c.item_index = c.plan.items.len() - 1;
                    c.page_index = 0;
                    let ar = c.store.paths().assets_root.clone();
                    let n = c.plan.items.len();
                    if let Some(bg) =
                        inherit_look_bg(&c.settings, &c.templates, &ar, &mut c.plan.items[n - 1])
                    {
                        let thumb = c.bg_thumb_for(&bg);
                        set_item_bg_with_thumb(&mut c.plan.items[n - 1], bg, thumb);
                    }
                    let kind = template_kind_for(&c.plan.items[n - 1]);
                    let default_name = kind
                        .and_then(|kind| c.settings.default_tpl.get(kind))
                        .cloned()
                        .unwrap_or_default();
                    if let Some(t) = c
                        .templates
                        .iter()
                        .find(|t| t.name == default_name && Some(t.kind.as_str()) == kind)
                        .cloned()
                    {
                        let thumb =
                            t.bg.as_deref()
                                .map(|b| c.bg_thumb_for(b))
                                .unwrap_or_default();
                        apply_template_styles(&mut c.plan.items[n - 1], &t, &thumb);
                    } else {
                        c.ensure_new_item_style(n - 1);
                    }
                    // 新歌生成实际上屏的逐页字块，坐标继承刚写入的模板 posX / posY；
                    // 之后用户手工拖动/编辑写回 pageTextBlocks 会覆盖这里，不会被再次套模板改掉。
                    seed_song_page_blocks(&mut c.plan.items[n - 1]);
                    Ok(())
                })
            }
            Cmd::ItemAddBible { name, verses } => self.mutate(|c| {
                let mut it = PlanItem::new(ItemKind::Bible, &name);
                it.set("verses", Value::Array(verses));
                finish_new_item(&mut it);
                c.plan.items.push(it);
                c.item_index = c.plan.items.len() - 1;
                c.page_index = 0;
                let ar = c.store.paths().assets_root.clone();
                let n = c.plan.items.len();
                if let Some(bg) =
                    inherit_look_bg(&c.settings, &c.templates, &ar, &mut c.plan.items[n - 1])
                {
                    let thumb = c.bg_thumb_for(&bg);
                    set_item_bg_with_thumb(&mut c.plan.items[n - 1], bg, thumb);
                }
                // 新经文与新增歌曲同口径：套 settings.defaultTpl[bible] 并写 tpl / tplId。
                // 旧实现走 ensure_new_item_style（只写 style/titleStyle，不回写模板身份），
                // 新经文 tpl 为空 → 之后「更新经文模板」回套时永远漏掉它。
                let default_name = c
                    .settings
                    .default_tpl
                    .get("bible")
                    .cloned()
                    .unwrap_or_default();
                if let Some(t) = c
                    .templates
                    .iter()
                    .find(|t| t.name == default_name && t.kind == "bible")
                    .cloned()
                {
                    let thumb =
                        t.bg.as_deref()
                            .map(|b| c.bg_thumb_for(b))
                            .unwrap_or_default();
                    apply_template_styles(&mut c.plan.items[n - 1], &t, &thumb);
                } else {
                    c.ensure_new_item_style(n - 1);
                }
                Ok(())
            }),
            Cmd::ItemAddText { name, lines } => self.mutate(|c| {
                let mut it = PlanItem::new(ItemKind::Text, &name);
                it.set("lines", serde_json::to_value(&lines)?);
                annotate_song_text(&mut it);
                finish_new_item(&mut it);
                c.plan.items.push(it);
                c.item_index = c.plan.items.len() - 1;
                c.page_index = 0;
                c.ensure_templates();
                let ar = c.store.paths().assets_root.clone();
                let n = c.plan.items.len();
                if let Some(bg) =
                    inherit_look_bg(&c.settings, &c.templates, &ar, &mut c.plan.items[n - 1])
                {
                    let thumb = c.bg_thumb_for(&bg);
                    set_item_bg_with_thumb(&mut c.plan.items[n - 1], bg, thumb);
                }
                Ok(())
            }),
            Cmd::ItemAddBlank => self.mutate(|c| {
                let mut it = PlanItem::new(ItemKind::Text, "新页面");
                it.set("lines", json!([""]));
                // 2026-12-28 用户要求：新建页全白底（不再继承模板的深色/视频背景），文字默认深色。
                it.set("bgColor", json!("#ffffff"));
                it.set("bgCustom", json!(true));
                let mut st = Map::new();
                st.insert("color".into(), json!("#111111"));
                st.insert("bgColor".into(), json!("#ffffff"));
                st.insert("bgAlpha".into(), json!(1.0));
                st.insert("shadow".into(), json!(0));
                it.set("style", Value::Object(st.clone()));
                it.set("titleStyle", Value::Object(st));
                finish_new_item(&mut it);
                c.plan.items.push(it);
                c.item_index = c.plan.items.len() - 1;
                c.page_index = 0;
                c.ensure_templates();
                Ok(())
            }),
            Cmd::ItemAddAudio { name, src } => {
                self.add_media_item(ItemKind::Audio, name, src, false)
            }
            Cmd::ItemAddVideo { name, src, online } => {
                self.add_media_item(ItemKind::Video, name, src, online)
            }
            Cmd::ItemDel { index } => self.mutate(|c| {
                c.item_at(index)?;
                c.plan.items.remove(index);
                Ok(())
            }),
            Cmd::ItemMove { from, to } => self.mutate(|c| {
                let len = c.plan.items.len();
                if from >= len || to >= len {
                    return Err(HcError::Invalid(format!("move {from}->{to} 越界")));
                }
                let it = c.plan.items.remove(from);
                c.plan.items.insert(to, it);
                c.item_index = to;
                Ok(())
            }),
            Cmd::ItemRename { index, name } => {
                let old_name = self.item_at(index)?.name().to_string();
                self.mutate(|c| {
                    c.item_at(index)?;
                    c.plan.items[index].set("name", name.clone());
                    annotate_song_text(&mut c.plan.items[index]);
                    // 歌名页字块（pageTextBlocks[0] / 自由排版 blocks 的标题块）写的是歌名：改名要一起换，
                    // 否则封面仍画旧歌名（屏幕只看字块）。
                    sync_renamed_title_to_blocks(&mut c.plan.items[index], &old_name, &name);
                    Ok(())
                })
            }
            // P7-5 改字：按节目类型落到该页真正的数据（诗歌曲→sections[p-1].lines；经文→verses[p].t；文本→lines[p]）
            Cmd::ItemSecOp {
                index,
                page,
                op,
                text,
                after,
            } => {
                let ev = self.item_sec_op(index, page, &op, text.as_deref(), after.as_deref())?;
                // 行级操作（拆/并/粘/删）同样只回写绑定「我的歌库」的歌曲
                self.sync_item_mylib(index);
                Ok(ev)
            }
            Cmd::ItemSetText { index, page, text } => {
                let kind = self.item_at(index)?.kind();
                match kind {
                    // 诗歌：page 0 = 歌名页（不可改字，无操作返回）；page p>=1 = 第 p 段
                    ItemKind::Poem => {
                        if page == 0 {
                            return Ok(Vec::new());
                        }
                        let ev = self.mutate(|c| {
                            let it = c
                                .plan
                                .items
                                .get_mut(index)
                                .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                            let mut secs = it.sections();
                            let si = page - 1;
                            if si >= secs.len() {
                                return Err(HcError::Invalid(format!(
                                    "页 {page} 越界（共 {} 页，含歌名页）",
                                    secs.len() + 1
                                )));
                            }
                            secs[si].lines = if text.is_empty() {
                                Vec::new()
                            } else {
                                text.lines().map(str::to_string).collect()
                            };
                            it.set("sections", serde_json::to_value(&secs)?);
                            let all: Vec<String> =
                                secs.iter().flat_map(|s| s.lines.clone()).collect();
                            it.set("lines", serde_json::to_value(all)?);
                            // 屏幕画的是 pageTextBlocks：改字必须同步进该页字块，否则歌词已改、画面还是旧字。
                            sync_edited_text_to_page_blocks(it, page, &text);
                            Ok(())
                        })?;
                        // P0-3：中栏改词只回写「我的歌库」（songId 属于我的歌库的歌曲；内置歌库只读）。
                        self.sync_item_mylib(index);
                        Ok(ev)
                    }
                    // 经文：page = 第几节（0 起）→ 改 verses[page].t
                    ItemKind::Bible => self.mutate(|c| {
                        let it = c
                            .plan
                            .items
                            .get_mut(index)
                            .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                        let verses = it
                            .fields
                            .get_mut("verses")
                            .and_then(Value::as_array_mut)
                            .ok_or_else(|| HcError::Invalid("经文项缺少 verses".into()))?;
                        let n = verses.len();
                        let v = verses.get_mut(page).ok_or_else(|| {
                            HcError::Invalid(format!("节 {page} 越界（共 {n} 节）"))
                        })?;
                        match v {
                            Value::Object(o) => {
                                o.insert("t".into(), Value::String(text));
                            }
                            other => *other = Value::String(text),
                        }
                        Ok(())
                    }),
                    // 文本等：一行一页，lines[page] = text
                    _ => self.mutate(|c| {
                        let it = c
                            .plan
                            .items
                            .get_mut(index)
                            .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                        match it.fields.get_mut("lines").and_then(Value::as_array_mut) {
                            Some(arr) => {
                                while arr.len() <= page {
                                    arr.push(Value::String(String::new()));
                                }
                                arr[page] = Value::String(text.clone());
                            }
                            None => it.set("lines", json!([text.clone()])),
                        }
                        annotate_song_text(it);
                        // 逐页字块是真正上屏的层：旧版逐页导入的文本/歌曲（text + pageTextBlocks）
                        // 在歌词列表或编辑框里改字，也必须同步进该页字块（单块整段替换、多块按旧行序回填）。
                        sync_edited_text_to_page_blocks(it, page, &text);
                        Ok(())
                    }),
                }
            }
            Cmd::PageLabelSet { index, page, label } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(index)
                    .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                let kind = it.kind();
                if !matches!(kind, ItemKind::Poem | ItemKind::Text) {
                    return Err(HcError::Invalid("只有歌曲可以标记跳转编号".into()));
                }
                if template_kind_for(it) != Some("song") {
                    return Err(HcError::Invalid("这一项不是歌曲".into()));
                }
                let v: String = label.trim().chars().take(20).collect();
                let mut arr = it.get_array("lineLabels").cloned().unwrap_or_default();
                while arr.len() <= page {
                    arr.push(Value::String(String::new()));
                }
                arr[page] = Value::String(v.clone());
                it.set("lineLabels", Value::Array(arr));
                if kind == ItemKind::Poem && page >= 1 {
                    if let Some(sec) = it
                        .fields
                        .get_mut("sections")
                        .and_then(Value::as_array_mut)
                        .and_then(|a| a.get_mut(page - 1))
                        .and_then(Value::as_object_mut)
                    {
                        if v.is_empty() {
                            sec.remove("label");
                            sec.remove("no");
                        } else {
                            sec.insert("label".into(), Value::String(v.clone()));
                            if v.chars().all(|ch| ch.is_ascii_digit()) {
                                if let Ok(n) = v.parse::<i64>() {
                                    sec.insert("no".into(), json!(n));
                                }
                            } else {
                                sec.remove("no");
                            }
                        }
                    }
                }
                Ok(())
            }),
            Cmd::ItemCopy { index } => {
                self.clip = vec![self.item_at(index)?.clone()];
                Ok(vec![Event::Toast {
                    text: "已复制".into(),
                    level: "info".into(),
                }])
            }
            Cmd::ItemCut { index } => self.mutate(|c| {
                c.clip = vec![c.item_at(index)?.clone()];
                c.plan.items.remove(index);
                Ok(())
            }),
            Cmd::ItemPasteAfter { index } => {
                if self.clip.is_empty() {
                    return Err(HcError::Invalid("剪贴板为空".into()));
                }
                let clip = self.clip.clone();
                self.mutate(|c| {
                    let at = (index + 1).min(c.plan.items.len());
                    for (k, it) in clip.into_iter().enumerate() {
                        c.plan.items.insert(at + k, it);
                    }
                    c.item_index = at;
                    c.page_index = 0;
                    Ok(())
                })
            }
            Cmd::ItemDelMany { indices } => self.mutate(|c| {
                let mut idx: Vec<usize> = indices
                    .iter()
                    .copied()
                    .filter(|&i| i < c.plan.items.len())
                    .collect();
                idx.sort_unstable();
                idx.dedup();
                for &i in idx.iter().rev() {
                    c.plan.items.remove(i);
                }
                if c.item_index >= c.plan.items.len() {
                    c.item_index = c.plan.items.len().saturating_sub(1);
                }
                Ok(())
            }),
            Cmd::ItemCopyMany { indices } => {
                let mut clip: Vec<PlanItem> = Vec::with_capacity(indices.len());
                for &i in indices.iter() {
                    clip.push(self.item_at(i)?.clone());
                }
                self.clip = clip;
                Ok(vec![Event::Toast {
                    text: format!("已复制 {} 项", indices.len()),
                    level: "info".into(),
                }])
            }
            Cmd::ItemCutMany { indices } => self.mutate(|c| {
                let mut idx: Vec<usize> = indices
                    .iter()
                    .copied()
                    .filter(|&i| i < c.plan.items.len())
                    .collect();
                idx.sort_unstable();
                idx.dedup();
                let mut clip: Vec<PlanItem> = Vec::with_capacity(idx.len());
                for &i in idx.iter() {
                    clip.push(c.plan.items[i].clone());
                }
                for &i in idx.iter().rev() {
                    c.plan.items.remove(i);
                }
                c.clip = clip;
                if c.item_index >= c.plan.items.len() {
                    c.item_index = c.plan.items.len().saturating_sub(1);
                }
                Ok(())
            }),
            Cmd::PlanClear => self.mutate(|c| {
                c.plan.items.clear();
                c.item_index = 0;
                c.page_index = 0;
                Ok(())
            }),
            Cmd::PlanNewService { name } => self.mutate(|c| {
                c.plan = blank_plan(&name);
                c.item_index = 0;
                c.page_index = 0;
                Ok(())
            }),
            Cmd::PlanSplice { song, at } => self.splice_song(&song, at),
            Cmd::PlanPasteItems { items } => self.mutate(|c| {
                let parsed: Vec<PlanItem> = serde_json::from_value(Value::Array(items))
                    .map_err(|e| HcError::Invalid(format!("节目单数据不合法：{e}")))?;
                c.plan.items = parsed;
                c.item_index = 0;
                c.page_index = 0;
                c.seq_cursor = None;
                // 与载入同一套兜底：模板/样式补齐、歌曲逐页字块、视频缩略图回填
                c.normalize_loaded_plan();
                Ok(())
            }),
            Cmd::PlanAddItems { items, at } => self.mutate(|c| {
                let parsed: Vec<PlanItem> = serde_json::from_value(Value::Array(items))
                    .map_err(|e| HcError::Invalid(format!("收藏数据不合法：{e}")))?;
                if parsed.is_empty() {
                    return Err(HcError::Invalid("收藏里没有可添加的节目".into()));
                }
                let idx = at.unwrap_or(c.plan.items.len()).min(c.plan.items.len());
                for (k, it) in parsed.into_iter().enumerate() {
                    c.plan.items.insert(idx + k, it);
                }
                c.item_index = idx;
                c.page_index = 0;
                c.seq_cursor = None;
                Ok(())
            }),
            Cmd::PlanSetName { name } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(HcError::Invalid("节目单名字不能为空".into()));
                }
                if self.plan.name == name {
                    return Ok(Vec::new());
                }
                if let Some(id) = self.current_session.clone() {
                    // 有场次：沿用 6.3 applyPlanName → hcSession.rename 口径（场次索引 + 场次文件 + plan.name 一起改）。
                    // 注意：pack/legacy 场次没有自己的 sessions/<id>.json（当前 plan 来自 plan.json），
                    // session_rename 会报找不到场次——这时退回「改 plan.name + 同步索引名字」，不让改名失败。
                    if self.store.load_session(&id).is_ok() {
                        self.session_rename(&id, &name)?;
                        let mut ev = vec![Event::SessionsChanged];
                        ev.extend(self.change_events());
                        return Ok(ev);
                    }
                    let mut ev = self.mutate(|c| {
                        c.plan.name = name.clone();
                        Ok(())
                    })?;
                    if let Some(m) = self.sessions.list.iter_mut().find(|m| m.id == id) {
                        m.name = name.clone();
                        let _ = self.store.save_sessions_index(&self.sessions);
                    }
                    ev.push(Event::SessionsChanged);
                    Ok(ev)
                } else {
                    self.mutate(|c| {
                        c.plan.name = name.clone();
                        Ok(())
                    })
                }
            }
            Cmd::PlanReplace { plan } => {
                let next: Plan = serde_json::from_value(plan)
                    .map_err(|e| HcError::Invalid(format!("节目单数据不合法：{e}")))?;
                self.push_undo();
                self.plan = next;
                self.ensure_templates();
                if self.plan.items.is_empty() {
                    self.item_index = 0;
                    self.page_index = 0;
                } else if self.item_index >= self.plan.items.len() {
                    self.item_index = self.plan.items.len() - 1;
                }
                self.clamp_cursor();
                let mut ev = self.save_now()?;
                ev.extend(self.change_events());
                Ok(ev)
            }
            Cmd::ItemCdReset { item, start_ms } => self.item_cd_reset(item, start_ms),
            Cmd::SecMove { item, from, to } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(item)
                    .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                let mut sections = it.sections();
                if from >= sections.len() || to >= sections.len() {
                    return Err(HcError::Invalid(format!("sec.move {from}->{to} 越界")));
                }
                let sec = sections.remove(from);
                sections.insert(to, sec);
                it.set("sections", serde_json::to_value(&sections)?);
                // 逐页字块 / 单页背景等按页存的数组跟着段落一起搬（page 0 是歌名页，固定不动）
                move_page_arrays(it, from + 1, to + 1);
                rebuild_poem_pages(it);
                Ok(())
            }),
            Cmd::PageAdd { item } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(item)
                    .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                let go_last: Option<usize>;
                match it.kind() {
                    ItemKind::Poem => {
                        let mut secs = it.sections();
                        let next_no = secs.iter().map(|s| s.no).max().unwrap_or(0) + 1;
                        secs.push(Section {
                            label: String::new(),
                            no: next_no,
                            lines: Vec::new(),
                            extra: Map::new(),
                        });
                        it.set("sections", serde_json::to_value(&secs)?);
                        rebuild_poem_pages(it);
                        // 新段占一页：pageTextBlocks 补空数组占位（已有缺块页顺带补齐；空段不生成块）
                        pad_page_text_blocks(it);
                        seed_song_page_blocks(it);
                        go_last = Some(build_pages(it).len().saturating_sub(1));
                    }
                    _ => {
                        let mut pages = build_pages(it);
                        pages.push(V2Page {
                            id: gen_id("page_"),
                            role: PageRole::Free,
                            section_id: None,
                            extra: Map::new(),
                        });
                        go_last = Some(pages.len() - 1);
                        it.set("v2Pages", serde_json::to_value(&pages)?);
                        if let Some(lines) =
                            it.fields.get_mut("lines").and_then(Value::as_array_mut)
                        {
                            lines.push(Value::String(String::new()));
                        }
                        // 逐页模型（有 pageTextBlocks）新页也要占一格，否则页数不涨、点了像没反应
                        pad_page_text_blocks(it);
                    }
                }
                // 6.3 口径：加一页后光标跟到新页（否则界面停在旧页，进编辑会写错页）
                if let Some(p) = go_last {
                    c.item_index = item;
                    c.page_index = p;
                }
                Ok(())
            }),
            Cmd::PageBgSet { item, page, bg } => {
                // 6.3 口径：媒体路径一律正斜杠（Windows 文件对话框拿到的反斜杠要归一，保证数据一致）
                let bg = bg.replace('\\', "/");
                // 同步本页缩略图（旧版口径）：页墙/预览/视频未播放时的静态兜底背景都靠它
                let thumb = self.bg_thumb_for(&bg);
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    let arr = it
                        .fields
                        .entry("pageBgs")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(a) = arr {
                        while a.len() <= page {
                            a.push(Value::String(String::new()));
                        }
                        a[page] = Value::String(bg);
                    }
                    set_page_bg_thumb(it, page, &thumb);
                    Ok(())
                })
            }
            Cmd::PageBgColorSet { item, page, color } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(item)
                    .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                let arr = it
                    .fields
                    .entry("pageBgColors")
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Value::Array(a) = arr {
                    while a.len() <= page {
                        a.push(Value::String(String::new()));
                    }
                    a[page] = Value::String(color);
                }
                Ok(())
            }),
            Cmd::PageBlocksSet { item, page, blocks } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(item)
                    .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                if it.page_count() <= page {
                    return Err(HcError::Invalid(format!(
                        "item {item} 页 {page} 越界（共 {} 页）",
                        it.page_count()
                    )));
                }
                let empty = blocks.is_empty();
                {
                    let arr = it
                        .fields
                        .entry("pageTextBlocks")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(a) = arr {
                        while a.len() <= page {
                            a.push(Value::Array(Vec::new()));
                        }
                        a[page] = Value::Array(blocks.clone());
                    }
                }
                // 6.3 `syncLinesFromBlocks`：把本页文字块的文字同步回 `lines`（多页只改当前页那格），
                // 否则逐字编辑后 item.lines 还是旧文案（如「点击编辑文字」）。清空块时不动 lines（回落默认排版）。
                if !empty {
                    let joined = blocks
                        .iter()
                        .filter(|b| {
                            !matches!(
                                b.get("type").and_then(Value::as_str),
                                Some("img" | "shape" | "clock" | "timer")
                            )
                        })
                        .filter_map(|b| b.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if it.get_array("lines").map(Vec::len).unwrap_or(0) > 1 {
                        let arr = it
                            .fields
                            .entry("lines")
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Value::Array(a) = arr {
                            while a.len() <= page {
                                a.push(Value::String(String::new()));
                            }
                            a[page] = Value::String(joined);
                        }
                    } else {
                        it.set("lines", json!([joined]));
                    }
                }
                Ok(())
            }),
            Cmd::PageCopy { item, page } => {
                let it = self.item_at(item)?;
                let snap = take_page_snap(it, page)?;
                let item_type = page_clip_type(it).to_string();
                self.page_clip = Some(PageClip {
                    item_type,
                    pages: vec![snap],
                });
                Ok(vec![])
            }
            Cmd::PageCopyMany { item, pages } => {
                let it = self.item_at(item)?;
                if !page_clip_editable(it) {
                    return Err(HcError::Invalid("这一项不能复制页面".into()));
                }
                let idxs = normalize_page_selection(it, &pages, "没有可复制的页")?;
                let snaps: Vec<Value> = idxs.iter().map(|&p| page_snap(it, p)).collect();
                self.page_clip = Some(PageClip {
                    item_type: page_clip_type(it).to_string(),
                    pages: snaps,
                });
                Ok(vec![])
            }
            Cmd::PageCutMany { item, pages } => {
                let (clip, idxs) = {
                    let it = self.item_at(item)?;
                    if !page_clip_editable(it) {
                        return Err(HcError::Invalid("这一项不能剪切页面".into()));
                    }
                    let idxs = normalize_page_selection(it, &pages, "没有可剪切的页")?;
                    let n = build_pages(it).len();
                    let min_keep = if it.kind() == ItemKind::Poem { 2 } else { 1 };
                    if n.saturating_sub(idxs.len()) < min_keep {
                        return Err(HcError::Invalid("至少得留一页，不能再删了".into()));
                    }
                    let snaps: Vec<Value> = idxs.iter().map(|&p| page_snap(it, p)).collect();
                    let clip = PageClip {
                        item_type: page_clip_type(it).to_string(),
                        pages: snaps,
                    };
                    (clip, idxs)
                };
                let first_del = idxs[0];
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    remove_pages_at(it, &idxs)?;
                    it.remove("v2Pages");
                    let new_n = build_pages(it).len();
                    c.item_index = item;
                    c.page_index = first_del.min(new_n.saturating_sub(1));
                    Ok(())
                })?;
                self.page_clip = Some(clip);
                Ok(vec![])
            }
            Cmd::PageDelete { item, pages } => {
                let idxs = {
                    let it = self.item_at(item)?;
                    if !page_clip_editable(it) {
                        return Err(HcError::Invalid("这一项不能删页".into()));
                    }
                    let idxs = normalize_page_selection(it, &pages, "没有可删的页")?;
                    let n = build_pages(it).len();
                    let min_keep = if it.kind() == ItemKind::Poem { 2 } else { 1 };
                    if n.saturating_sub(idxs.len()) < min_keep {
                        return Err(HcError::Invalid("至少得留一页，不能再删了".into()));
                    }
                    idxs
                };
                let first_del = idxs[0];
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    remove_pages_at(it, &idxs)?;
                    it.remove("v2Pages");
                    let new_n = build_pages(it).len();
                    c.item_index = item;
                    c.page_index = first_del.min(new_n.saturating_sub(1));
                    Ok(())
                })
            }
            Cmd::PageMove { item, from, to } => {
                if from == to {
                    return Ok(vec![]);
                }
                {
                    let it = self.item_at(item)?;
                    if !page_clip_editable(it) {
                        return Err(HcError::Invalid("这一项不能移动页面".into()));
                    }
                    let n = build_pages(it).len();
                    let floor = page_clip_floor(it);
                    if from < floor || to < floor || from >= n || to >= n {
                        return Err(HcError::Invalid(format!(
                            "移动页码越界：{from} -> {to}（共 {n} 页）"
                        )));
                    }
                }
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    move_page_to(it, from, to)?;
                    it.remove("v2Pages");
                    c.item_index = item;
                    c.page_index = to;
                    Ok(())
                })
            }
            Cmd::PagePaste { item, page } => {
                let Some(clip) = self.page_clip.clone() else {
                    return Err(HcError::Invalid(
                        "先复制页面（页卡右键「复制这一页」或 Ctrl+C）".into(),
                    ));
                };
                if clip.pages.is_empty() {
                    return Err(HcError::Invalid("页面剪贴板为空，先复制一页".into()));
                }
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    if !page_clip_editable(it) {
                        return Err(HcError::Invalid("这种节目不能粘贴页面".into()));
                    }
                    if page_clip_type(it) != clip.item_type {
                        return Err(HcError::Invalid(
                            "这一页来自另一种节目，不能粘到这里".into(),
                        ));
                    }
                    let n = build_pages(it).len();
                    if page >= n {
                        return Err(HcError::Invalid(format!(
                            "粘贴页码越界：{page}（共 {n} 页）"
                        )));
                    }
                    // 6.3 同口径：删掉旧 v2Pages，页列表按新数组重建（否则页数/页内容不跟）
                    // 注意必须先删：insert_page_snap 用 build_pages().len() 夹紧插入位置，
                    // 若旧 v2Pages 还在（长度未随插入增长），多页粘贴每页都会被夹回同一位置导致顺序倒置。
                    it.remove("v2Pages");
                    let mut pos = (page + 1).min(n);
                    let first_pos = pos;
                    for snap in &clip.pages {
                        pos = insert_page_snap(it, pos, snap) + 1;
                    }
                    let new_n = build_pages(it).len();
                    c.item_index = item;
                    c.page_index = (first_pos + clip.pages.len() - 1).min(new_n.saturating_sub(1));
                    Ok(())
                })
            }
            Cmd::PageCut { item, page } => {
                let clip = {
                    let it = self.item_at(item)?;
                    let snap = take_page_snap(it, page)?;
                    let item_type = page_clip_type(it).to_string();
                    let n = build_pages(it).len();
                    let min_keep = if it.kind() == ItemKind::Poem { 2 } else { 1 };
                    if n <= min_keep {
                        return Err(HcError::Invalid("至少得留一页，不能再删了".into()));
                    }
                    PageClip {
                        item_type,
                        pages: vec![snap],
                    }
                };
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    remove_page_at(it, page)?;
                    it.remove("v2Pages");
                    let new_n = build_pages(it).len();
                    c.item_index = item;
                    c.page_index = page.min(new_n.saturating_sub(1));
                    Ok(())
                })?;
                self.page_clip = Some(clip);
                Ok(vec![])
            }
            Cmd::StyleSet {
                item,
                target,
                style,
            } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(item)
                    .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                let cur: Style =
                    serde_json::from_value(it.get(target.field()).cloned().unwrap_or(Value::Null))
                        .unwrap_or_default();
                let merged = style.merge_over(&cur);
                let changed = serde_json::to_value(&merged)? != serde_json::to_value(&cur)?;
                it.set(target.field(), serde_json::to_value(&merged)?);
                // 6.3：套过模板后手工改样式 → tplEdited=true（模板引用保留，重开后仍保留）。
                if changed && template_kind_for(it).is_some() && it.tpl().is_some() {
                    it.set("tplEdited", true);
                }
                Ok(())
            }),
            Cmd::StyleReset { item, target } => self.mutate(|c| {
                let kind = template_kind_for(c.item_at(item)?);
                let tpl_name = c.item_at(item)?.tpl().unwrap_or("").to_string();
                let tpl = kind
                    .and_then(|kind| resolve_for(&c.templates, kind, &tpl_name))
                    .cloned();
                let st = tpl
                    .and_then(|t| t.styles_for("zh").cloned())
                    .map(|ls| match target {
                        StyleTarget::Body => ls.body,
                        StyleTarget::Title => ls.title,
                    })
                    .unwrap_or_else(Style::default_body);
                let it = c
                    .plan
                    .items
                    .get_mut(item)
                    .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                it.set(target.field(), serde_json::to_value(&st)?);
                Ok(())
            }),
            Cmd::ItemSetTpl { index, tpl } => self.mutate(|c| {
                // 模板只按歌曲 / 经文两种类型匹配：普通文本、通知、倒计时和媒体节目没有模板类别（None），
                // 一律拒绝套用——旧实现 `kind.is_none_or(...)` 会把歌曲模板套到祷告、视频等节目上
                // （把祷告的多文字块旧版页面压成同一位置）。同名「999」时只认同类那份。
                let kind = template_kind_for(c.item_at(index)?).ok_or_else(|| {
                    HcError::Invalid(format!(
                        "{}是普通文本/媒体，不套用模板：模板只用于歌曲和经文",
                        c.item_at(index).map(|i| i.name()).unwrap_or("")
                    ))
                })?;
                // 找不到就报错，不能悄悄回退到固定模板或别的类型（旧版「点了套用没反应/套错」的坑）。
                // 同名但类别不同（歌曲模板套到经文，或反之）给出 6.3 同口径的明确提示。
                let Some(t) = c
                    .templates
                    .iter()
                    .find(|t| t.name == tpl && t.kind == kind)
                    .cloned()
                else {
                    let cross = c.templates.iter().find(|t| t.name == tpl);
                    if let Some(ct) = cross {
                        let tpl_label = if ct.kind == "song" {
                            "歌曲模板"
                        } else {
                            "经文模板"
                        };
                        let item_label = match kind {
                            "song" => "歌曲",
                            "bible" => "经文",
                            _ => "该节目",
                        };
                        return Err(HcError::Invalid(format!(
                            "{tpl_label}「{tpl}」不能套到{item_label}「{}」：模板只能套同类节目",
                            c.item_at(index).map(|i| i.name()).unwrap_or("")
                        )));
                    }
                    return Err(HcError::NotFound(format!("模板 {tpl}")));
                };
                let thumb =
                    t.bg.as_deref()
                        .map(|b| c.bg_thumb_for(b))
                        .unwrap_or_default();
                let it = c
                    .plan
                    .items
                    .get_mut(index)
                    .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                apply_template_styles(it, &t, &thumb);
                Ok(())
            }),
            Cmd::ItemSetBg { index, bg } => {
                let bg = bg.replace('\\', "/");
                let thumb = self.bg_thumb_for(&bg);
                self.mutate(|c| {
                    c.item_at(index)?;
                    let it = &mut c.plan.items[index];
                    it.set("bg", bg);
                    it.set("bgCustom", true);
                    it.set("bgThumb", serde_json::Value::String(thumb));
                    Ok(())
                })
            }
            Cmd::ItemSetPlaySeq { index, seq } => self.mutate(|c| {
                c.item_at(index)?;
                let it = &mut c.plan.items[index];
                if seq.is_empty() {
                    it.remove("playSeq");
                } else {
                    it.set("playSeq", serde_json::json!(seq));
                }
                c.seq_cursor = None;
                Ok(())
            }),
            Cmd::MusicDel { index } => self.mutate(|c| {
                let list = c.plan.music_list_mut();
                if index >= list.len() {
                    return Err(HcError::NotFound(format!("音乐 {index}")));
                }
                list.remove(index);
                for (i, m) in list.iter_mut().enumerate() {
                    if let Some(o) = m.as_object_mut() {
                        o.insert("order".into(), serde_json::json!(i));
                    }
                }
                Ok(())
            }),
            // A5：6.3 addOnlineMusic / addLocalMusic —— 往 plan.musicList 末尾追加（order = 当前条数）
            Cmd::MusicAdd { title, src, online } => self.mutate(|c| {
                let list = c.plan.music_list_mut();
                let order = list.len();
                let mut m = serde_json::json!({"order": order, "title": title, "src": src});
                if online {
                    if let Some(o) = m.as_object_mut() {
                        o.insert("online".into(), true.into());
                    }
                }
                list.push(m);
                Ok(())
            }),
            Cmd::TplSave { mut template } => {
                // 经文模板：面板改的是 langs 样式，保存时同步回 face 字块，套用才按新字号/位置画
                // （6.3 saveCurTpl 用当前页字块重写 face 同口径；歌曲模板不动）。
                sync_face_with_styles(&mut template);
                // 定位槽位：先按 id（同名 song / bible 各一条「999」时，只按 name 会把
                // 经文模板的更新写进歌曲模板）；id 没带/没对上再按「name + kind」精确找；
                // 都找不到才当新模板追加。
                let pos = if template.id != 0 {
                    self.templates.iter().position(|t| t.id == template.id)
                } else {
                    None
                }
                .or_else(|| {
                    self.templates
                        .iter()
                        .position(|t| t.name == template.name && t.kind == template.kind)
                });
                if template.at.is_none() {
                    template.at = Some(now_ms());
                }
                let slot = match pos {
                    Some(i) => {
                        if template.id == 0 {
                            template.id = self.templates[i].id;
                        }
                        self.templates[i] = template;
                        i
                    }
                    None => {
                        if template.id == 0 {
                            template.id = now_ms();
                        }
                        self.templates.push(template);
                        self.templates.len() - 1
                    }
                };
                self.store.save_templates(&self.templates)?;
                // 模板内容更新后，立即把同 kind 且已挂这套模板的歌曲/经文同步到新样式（6.3 saveCurTpl → 节目跟着变）。
                // 旧版只发 TemplatesChanged：模板文件变了，但节目实际渲染的 pageTextBlocks 还是旧的，
                // 用户点「更新模板」只看到当前页没变化、切到别的歌也没变化，表现为“改模板不成功”。
                // 用已保存到槽位的副本回套，避免 move 之后再用 template。
                let saved = self.templates[slot].clone();
                let attached = |it: &PlanItem| {
                    template_kind_for(it) == Some(saved.kind.as_str())
                        && (it.tpl() == Some(saved.name.as_str())
                            || it.get("tplId").and_then(Value::as_i64) == Some(saved.id))
                };
                let mut ev = if self.plan.items.iter().any(&attached) {
                    let tpl_thumb = saved
                        .bg
                        .as_deref()
                        .map(|b| self.bg_thumb_for(b))
                        .unwrap_or_default();
                    self.mutate(|c| {
                        for it in c.plan.items.iter_mut() {
                            if attached(it) {
                                apply_template_styles(it, &saved, &tpl_thumb);
                            }
                        }
                        Ok(())
                    })?
                } else {
                    Vec::new()
                };
                ev.push(Event::TemplatesChanged);
                Ok(ev)
            }
            Cmd::TplDelete { name } => {
                let pos = self
                    .templates
                    .iter()
                    .position(|t| t.name == name)
                    .ok_or_else(|| HcError::NotFound(format!("模板 {name}")))?;
                if self.templates[pos].is_fixed() {
                    return Err(HcError::Invalid(format!("固定模板 {name} 不能删")));
                }
                self.templates.remove(pos);
                self.store.save_templates(&self.templates)?;
                Ok(vec![Event::TemplatesChanged])
            }
            Cmd::TplRename { from, to } => {
                if self.templates.iter().any(|t| t.name == to) {
                    return Err(HcError::Invalid(format!("模板名 {to} 已存在")));
                }
                let pos = self
                    .templates
                    .iter()
                    .position(|t| t.name == from)
                    .ok_or_else(|| HcError::NotFound(format!("模板 {from}")))?;
                self.templates[pos].name = to.clone();
                self.store.save_templates(&self.templates)?;
                let mut changed = false;
                for it in self.plan.items.iter_mut() {
                    if it.tpl() == Some(from.as_str()) {
                        it.set("tpl", to.clone());
                        changed = true;
                    }
                }
                let mut ev = vec![Event::TemplatesChanged];
                if changed {
                    self.dirty = true;
                    ev.extend(self.change_events());
                }
                Ok(ev)
            }
            Cmd::TplCopy { from, to } => {
                if self.templates.iter().any(|t| t.name == to) {
                    return Err(HcError::Invalid(format!("模板名 {to} 已存在")));
                }
                let mut t = self
                    .templates
                    .iter()
                    .find(|t| t.name == from)
                    .cloned()
                    .ok_or_else(|| HcError::NotFound(format!("模板 {from}")))?;
                t.id = now_ms();
                t.name = to;
                t.at = Some(now_ms());
                t.fixed = Some(false);
                t.custom = Some(true);
                self.templates.push(t);
                self.store.save_templates(&self.templates)?;
                Ok(vec![Event::TemplatesChanged])
            }
            Cmd::TplDefault { kind, name } => {
                // kind 省略（旧版 `tpl.default {name}`）→ 按模板清单查该模板的 kind
                let kind = if kind.is_empty() {
                    self.templates
                        .iter()
                        .find(|t| t.name == name)
                        .map(|t| t.kind.clone())
                        .ok_or_else(|| HcError::NotFound(format!("模板 {name}")))?
                } else {
                    kind
                };
                if self
                    .templates
                    .iter()
                    .all(|t| !(t.name == name && t.kind == kind))
                {
                    return Err(HcError::NotFound(format!("模板 {name}（{kind}）")));
                }
                self.settings.default_tpl.insert(kind, name);
                self.store.save_settings(&self.settings)?;
                Ok(vec![Event::SettingsChanged])
            }
            Cmd::TplApplyAll { kind } => {
                let default_name = self
                    .settings
                    .default_tpl
                    .get(&kind)
                    .cloned()
                    .unwrap_or_default();
                if default_name.is_empty() {
                    return Err(HcError::NotFound(format!(
                        "{kind} 还没有默认模板（先 tpl.default）"
                    )));
                }
                let t = self
                    .templates
                    .iter()
                    .find(|t| t.name == default_name && t.kind == kind)
                    .cloned()
                    .ok_or_else(|| HcError::NotFound(format!("模板 {default_name}（{kind}）")))?;
                let applied = self
                    .plan
                    .items
                    .iter()
                    .filter(|it| template_kind_for(it) == Some(kind.as_str()))
                    .count();
                let tname = t.name.clone();
                let tpl_thumb =
                    t.bg.as_deref()
                        .map(|b| self.bg_thumb_for(b))
                        .unwrap_or_default();
                let mut ev = self.mutate(|c| {
                    for it in c.plan.items.iter_mut() {
                        if template_kind_for(it) == Some(kind.as_str()) {
                            apply_template_styles(it, &t, &tpl_thumb);
                        }
                    }
                    Ok(())
                })?;
                ev.push(Event::Toast {
                    text: format!("已把模板「{tname}」套到 {applied} 个节目"),
                    level: "info".into(),
                });
                Ok(ev)
            }
            Cmd::ComboSave { name, item } => {
                let sections = self.item_at(item)?.sections();
                let mut combos = match self.store.load_combos()? {
                    Value::Array(a) => a,
                    _ => Vec::new(),
                };
                combos.retain(|c| c.get("name").and_then(Value::as_str) != Some(name.as_str()));
                combos.push(json!({"name": name, "sections": sections}));
                self.store.save_combos(&Value::Array(combos))?;
                Ok(vec![Event::Toast {
                    text: format!("已存组合「{name}」"),
                    level: "info".into(),
                }])
            }
            Cmd::ComboApply { name, item } => {
                let combos = self.store.load_combos()?;
                let entry = combos
                    .as_array()
                    .and_then(|a| {
                        a.iter()
                            .find(|c| c.get("name").and_then(Value::as_str) == Some(name.as_str()))
                    })
                    .cloned()
                    .ok_or_else(|| HcError::NotFound(format!("组合 {name}")))?;
                let sections: Vec<Section> = serde_json::from_value(
                    entry
                        .get("sections")
                        .cloned()
                        .unwrap_or(Value::Array(Vec::new())),
                )
                .unwrap_or_default();
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(item)
                        .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
                    it.set("sections", serde_json::to_value(&sections)?);
                    rebuild_poem_pages(it);
                    // 组合是「替换全部段落」：旧逐页字块对应的是旧段落，必须按新段落整体重建
                    // （歌名页 title 块 + 每段 body 块），否则套完组合画面还是旧歌词。
                    it.fields.remove("pageTextBlocks");
                    seed_song_page_blocks(it);
                    Ok(())
                })
            }
            Cmd::ComboDel { name } => {
                let mut combos = match self.store.load_combos()? {
                    Value::Array(a) => a,
                    _ => Vec::new(),
                };
                combos.retain(|c| c.get("name").and_then(Value::as_str) != Some(name.as_str()));
                self.store.save_combos(&Value::Array(combos))?;
                Ok(vec![Event::Toast {
                    text: format!("已删除组合「{name}」"),
                    level: "info".into(),
                }])
            }
            Cmd::ItemAdoptMylib { index, lib } => {
                let it = self.item_at(index)?;
                if it.kind() != ItemKind::Poem {
                    return Err(HcError::Invalid("只有诗歌页才能存进我的歌库".into()));
                }
                let bound = it.get("songId").and_then(Value::as_i64).is_some()
                    || !it.get_str("songLib").unwrap_or("").is_empty();
                if bound {
                    let lb = it.get_str("songLib").unwrap_or("我的歌库");
                    return Err(HcError::Invalid(format!(
                        "这首已经有歌库出处了（{lb}），不能重复存进我的歌库"
                    )));
                }
                let name = it.name().trim().to_string();
                if name.is_empty() || name == "新歌" || name == "新建页" {
                    return Err(HcError::Invalid("先给这首歌起个名字再存".into()));
                }
                let sections = it.sections();
                if sections
                    .iter()
                    .flat_map(|s| s.lines.iter())
                    .all(|l| l.trim().is_empty())
                {
                    return Err(HcError::Invalid("这首歌还没有歌词，存了也是空壳".into()));
                }
                let my = self.mylib()?;
                let same: Vec<(i64, String)> = my
                    .get("songs")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter(|s| {
                                s.get("name").and_then(Value::as_str) == Some(name.as_str())
                            })
                            .filter_map(|s| {
                                s.get("id").and_then(Value::as_i64).map(|id| {
                                    (
                                        id,
                                        s.get("lib")
                                            .and_then(Value::as_str)
                                            .filter(|l| !l.is_empty())
                                            .unwrap_or("默认歌库")
                                            .to_string(),
                                    )
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if same.len() > 1 {
                    return Err(HcError::Invalid(format!(
                        "歌库里已经有 {} 首叫「{}」，先改个名再存",
                        same.len(),
                        name
                    )));
                }
                let secs = serde_json::to_value(&sections)?;
                let (id, lib_name, updated) = if let Some((id, l)) = same.first() {
                    let _ = self.library.song_set_lyrics(Some(*id), None, Some(&secs))?;
                    (*id, l.clone(), true)
                } else {
                    let want = lib
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| {
                            !s.is_empty() && *s != "全部歌曲" && *s != "内置歌库" && *s != "大歌库"
                        })
                        .unwrap_or("默认歌库");
                    let added = self.library.song_add(&name, Some(want), Some(&secs))?;
                    let id = added
                        .get("id")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| HcError::Invalid("歌曲写入后缺少 id".into()))?;
                    let l = added
                        .get("lib")
                        .and_then(Value::as_str)
                        .filter(|x| !x.is_empty())
                        .unwrap_or(want)
                        .to_string();
                    (id, l, false)
                };
                let mut events = self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(index)
                        .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                    it.set("songId", json!(id));
                    it.set("songLib", json!(lib_name));
                    Ok(())
                })?;
                events.push(Event::Toast {
                    text: if updated {
                        format!(
                            "已更新「我的歌库」里同名的那首：《{name}》（{} 段）",
                            sections.len()
                        )
                    } else {
                        format!("已存进「我的歌库」：《{name}》（{} 段）", sections.len())
                    },
                    level: "info".into(),
                });
                Ok(events)
            }
            Cmd::SongAdd {
                name,
                sections,
                lib,
            } => {
                let secs = serde_json::to_value(&sections)?;
                let _ = self.library.song_add(&name, lib.as_deref(), Some(&secs))?;
                Ok(vec![Event::Toast {
                    text: format!("已存入我的歌库：{name}"),
                    level: "info".into(),
                }])
            }
            Cmd::SongSetLyrics { id, sections } => {
                let secs = serde_json::to_value(&sections)?;
                let (sid, sname, new_secs) =
                    self.library.song_set_lyrics(Some(id), None, Some(&secs))?;
                let matches = self.plan.items.iter().any(|it| {
                    it.kind() == ItemKind::Poem
                        && (it.get("songId").and_then(Value::as_i64) == Some(sid)
                            || (it.get("songId").map(|v| v.is_null()).unwrap_or(true)
                                && it.name() == sname))
                });
                let mut events = Vec::new();
                if matches {
                    self.mutate(|c| {
                        for it in c.plan.items.iter_mut() {
                            if it.kind() == ItemKind::Poem
                                && (it.get("songId").and_then(Value::as_i64) == Some(sid)
                                    || (it.get("songId").map(|v| v.is_null()).unwrap_or(true)
                                        && it.name() == sname))
                            {
                                it.set("sections", Value::Array(new_secs.clone()));
                            }
                        }
                        Ok(())
                    })?;
                    events = self.change_events();
                }
                events.push(Event::Toast {
                    text: "歌词已保存到我的歌库".into(),
                    level: "info".into(),
                });
                Ok(events)
            }
            Cmd::SongsLibCreate { name } => {
                let _ = self.library.song_lib_create(&name)?;
                Ok(vec![Event::Toast {
                    text: format!("已建歌本：{name}"),
                    level: "info".into(),
                }])
            }
            Cmd::SongsLibDelete { id } => {
                let _ = self.library.song_lib_delete(&id)?;
                Ok(vec![Event::Toast {
                    text: "已删歌本".into(),
                    level: "info".into(),
                }])
            }
            Cmd::ItemSetBody {
                index,
                sections,
                lines,
            } => {
                let kind = self.item_at(index)?.kind();
                match kind {
                    ItemKind::Bible => Err(HcError::Invalid(
                        "经文正文来自经文库，不能直接改写；请用 plan.addBible 加新的，再 plan.del 删旧的"
                            .into(),
                    )),
                    ItemKind::Poem => {
                        let secs = sections.ok_or_else(|| {
                            HcError::Invalid(
                                "歌曲要传 sections:[{label,lines:[...]}]，且至少一段".into(),
                            )
                        })?;
                        if secs.is_empty() {
                            return Err(HcError::Invalid(
                                "歌曲要传 sections:[{label,lines:[...]}]，且至少一段".into(),
                            ));
                        }
                        self.mutate(|c| {
                            let all: Vec<String> =
                                secs.iter().flat_map(|s| s.lines.clone()).collect();
                            let it = c
                                .plan
                                .items
                                .get_mut(index)
                                .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                            it.set("sections", serde_json::to_value(&secs)?);
                            it.set("lines", serde_json::to_value(all)?);
                            rebuild_poem_pages(it);
                            // 段落整批换掉（plan.setText）：逐页字块必须跟着改，否则屏幕还是旧词。
                            // 页数没变 → 逐页把新文字写回（保留手工排版）；页数变了 → 按新段落重建。
                            let pages_len = build_pages(it).len();
                            let same_len = it
                                .get_array("pageTextBlocks")
                                .map(|a| a.len() == pages_len)
                                .unwrap_or(false);
                            if same_len {
                                for p in 1..pages_len {
                                    if let Some(sec) = secs.get(p - 1) {
                                        sync_edited_text_to_page_blocks(
                                            it,
                                            p,
                                            &sec.lines.join("\n"),
                                        );
                                    }
                                }
                            } else {
                                it.fields.remove("pageTextBlocks");
                                seed_song_page_blocks(it);
                            }
                            Ok(())
                        })
                    }
                    _ => {
                        let lines = lines.ok_or_else(|| {
                            HcError::Invalid("文本要传 lines:[]，且至少一行（一行一页）".into())
                        })?;
                        if lines.is_empty() {
                            return Err(HcError::Invalid(
                                "文本要传 lines:[]，且至少一行（一行一页）".into(),
                            ));
                        }
                        self.mutate(|c| {
                            let it = c
                                .plan
                                .items
                                .get_mut(index)
                                .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                            it.set("lines", serde_json::to_value(&lines)?);
                            // 逐页文本节目（有 pageTextBlocks）：页数没变就逐页写回文字；
                            // 页数变了旧块已对不上，清掉回落 lines 默认排版（内容仍正确）。
                            if it.get_array("pageTextBlocks").is_some() {
                                let same_len = it
                                    .get_array("pageTextBlocks")
                                    .map(|a| a.len() == lines.len())
                                    .unwrap_or(false);
                                if same_len {
                                    for (p, text) in lines.iter().enumerate() {
                                        sync_edited_text_to_page_blocks(it, p, text);
                                    }
                                } else {
                                    it.fields.remove("pageTextBlocks");
                                }
                            }
                            Ok(())
                        })
                    }
                }
            }
            Cmd::ItemUse { index, tag } => {
                let tag = tag.trim().to_string();
                if !tag.is_empty() {
                    let _ = self.library.tags_add(&tag)?;
                }
                self.mutate(|c| {
                    let it = c
                        .plan
                        .items
                        .get_mut(index)
                        .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
                    if tag.is_empty() {
                        it.remove("use");
                    } else {
                        it.set("use", tag.clone());
                    }
                    Ok(())
                })
            }
            Cmd::TplUse { name, tag } => {
                let idx = match &name {
                    Some(n) => self.templates.iter().position(|t| &t.name == n),
                    None => {
                        if self.templates.is_empty() {
                            None
                        } else {
                            Some(0)
                        }
                    }
                };
                let Some(idx) = idx else {
                    return Err(HcError::Invalid(match name {
                        Some(n) => format!("没有模板：{n}"),
                        None => "没有模板可挂（模板库是空的，先新建一个）".into(),
                    }));
                };
                let tag = tag.trim().to_string();
                if !tag.is_empty() {
                    let _ = self.library.tags_add(&tag)?;
                }
                let mut tpl = self.templates[idx].clone();
                if tag.is_empty() {
                    tpl.extra.remove("use");
                } else {
                    tpl.extra.insert("use".into(), Value::String(tag.clone()));
                }
                self.templates[idx] = tpl;
                self.store.save_templates(&self.templates)?;
                Ok(vec![Event::TemplatesChanged])
            }
            Cmd::TagsAdd { name } => {
                let _ = self.library.tags_add(&name)?;
                Ok(vec![Event::Toast {
                    text: "标签已添加".into(),
                    level: "info".into(),
                }])
            }
            Cmd::TagsRename { from, to } => {
                let _ = self.library.tags_rename(&from, &to)?;
                Ok(vec![Event::Toast {
                    text: "标签已改名".into(),
                    level: "info".into(),
                }])
            }
            Cmd::TagsDel { name } => {
                let _ = self.library.tags_del(&name)?;
                Ok(vec![Event::Toast {
                    text: "标签已删除".into(),
                    level: "info".into(),
                }])
            }
            Cmd::MyLibReload => {
                let my = self.store.load_mylib()?;
                let songs = my
                    .get("songs")
                    .and_then(Value::as_array)
                    .map(|a| a.len())
                    .unwrap_or(0);
                let libs = my
                    .get("libs")
                    .and_then(Value::as_array)
                    .map(|a| a.len())
                    .unwrap_or(0);
                Ok(vec![Event::Toast {
                    text: format!("我的歌库已重载：{songs} 首 / {libs} 个歌库"),
                    level: "info".into(),
                }])
            }
            Cmd::SettingsSet { settings } => {
                self.settings = settings;
                self.store.save_settings(&self.settings)?;
                Ok(vec![Event::SettingsChanged])
            }
            Cmd::NoticeSet { text } => {
                // 6.3 setNotice：连续空白归并成一个空格并去掉首尾空白；归一后为空 = 清除通知。
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if text.is_empty() {
                    self.notice = None;
                    return Ok(vec![Event::NoticeChanged(None)]);
                }
                let n = NoticeState::new(text, now_ms());
                self.notice = Some(n.clone());
                Ok(vec![Event::NoticeChanged(Some(n))])
            }
            Cmd::NoticeClear => {
                self.notice = None;
                Ok(vec![Event::NoticeChanged(None)])
            }
            Cmd::Media {
                action,
                target,
                args,
            } => Ok(vec![Event::MediaCmd {
                action,
                target,
                args,
            }]),
            Cmd::MediaStateSet { state } => {
                self.media_state = state;
                Ok(vec![])
            }
            Cmd::DisplayShow { item, page } => {
                match item {
                    Some(i) if i < self.plan.items.len() => {
                        let pages = self.plan.items[i].page_count().max(1);
                        self.display_item = Some(i);
                        self.display_page = Some(page.unwrap_or(0).min(pages - 1));
                    }
                    _ => {
                        self.display_item = None;
                        self.display_page = None;
                    }
                }
                let ev = self.stage_event();
                Ok(vec![ev])
            }
            Cmd::DisplayFreeze { frozen } => {
                if frozen {
                    if !self.display_open {
                        return Err(HcError::Invalid("请先打开投影，再冻结画面".into()));
                    }
                    if !self.display_frozen {
                        let (i, p) = self.display_cursor();
                        self.display_frozen_cursor = Some((i, p));
                        self.display_frozen = true;
                    }
                    Ok(vec![Event::DisplayStatus {
                        status: self.display_status(),
                    }])
                } else {
                    let was_frozen = self.display_frozen;
                    self.clear_display_freeze();
                    if was_frozen {
                        let ev = self.stage_event();
                        Ok(vec![
                            Event::DisplayStatus {
                                status: self.display_status(),
                            },
                            ev,
                        ])
                    } else {
                        Ok(vec![Event::DisplayStatus {
                            status: self.display_status(),
                        }])
                    }
                }
            }
            Cmd::Display { action, monitor } => {
                let open = match action.as_str() {
                    "fullscreen" | "full" | "open" | "windowed" | "restore" | "show" => true,
                    "hide" | "close" => false,
                    "toggle" => !self.display_open,
                    _ => self.display_open,
                };
                let was_open = self.display_open;
                self.display_open = open;
                if !open || !was_open {
                    self.clear_display_freeze();
                }
                if open {
                    if let Some(m) = monitor {
                        self.display_monitor = Some(m);
                    }
                }
                self.save_display_state();
                Ok(vec![
                    Event::DisplayCmd { action, monitor },
                    Event::DisplayStatus {
                        status: self.display_status(),
                    },
                ])
            }
            // W9b-2（A1）：媒体播放条的指令转发给投影窗（display-svc 收 VideoCmd）；状态上报只存内存
            Cmd::VideoCmd { action, value } => Ok(vec![Event::VideoCmd { action, value }]),
            Cmd::VideoStateSet { state } => {
                self.video_state = state.clone();
                Ok(vec![Event::VideoState { state }])
            }
            // W9b-2（A1）：6.3 的 p.loop / p.volume / p.smartDuck 原样落在节目项上（可撤销、会标脏）
            Cmd::ItemSetMediaOpts {
                index,
                loop_on,
                volume,
                smart_duck,
            } => self.mutate(|c| {
                let it = c
                    .plan
                    .items
                    .get_mut(index)
                    .ok_or_else(|| HcError::NotFound(format!("节目 {index}")))?;
                if let Some(v) = loop_on {
                    it.set("loop", json!(v));
                }
                if let Some(v) = volume {
                    it.set("volume", json!(v.clamp(0.0, 100.0)));
                }
                if let Some(v) = smart_duck {
                    it.set("smartDuck", json!(v));
                }
                Ok(())
            }),
            Cmd::SaveNow => {
                let mut ev = self.save_now()?;
                // 保存(S) 必须同时落盘当前场次文件，否则重启后刚建的单页会消失（只剩全局草稿）
                if self.current_session.is_some() {
                    if let Ok(mut sev) = self.session_save() {
                        ev.append(&mut sev);
                    }
                }
                Ok(ev)
            }
            Cmd::Undo => self.undo(),
            Cmd::Redo => self.redo(),
            Cmd::SessionNew { name } => self.session_new(&name),
            Cmd::SessionCopy { id, name } => self.session_copy(&id, name.as_deref()),
            Cmd::SessionOpen { id } => self.session_open(&id),
            Cmd::SessionRename { id, name } => self.session_rename(&id, &name),
            Cmd::SessionSave => self.session_save(),
            Cmd::SessionDel { ids } => self.session_del(&ids),
        }
    }

    fn add_media_item(
        &mut self,
        kind: ItemKind,
        name: String,
        src: String,
        online: bool,
    ) -> Result<Vec<Event>> {
        self.mutate(|c| {
            let mut it = PlanItem::new(kind.clone(), &name);
            it.set("src", src);
            if online {
                it.set("online", true);
            }
            finish_new_item(&mut it);
            c.plan.items.push(it);
            c.item_index = c.plan.items.len() - 1;
            c.page_index = 0;
            c.ensure_templates();
            Ok(())
        })
    }

    fn goto_no(&mut self, no: u8) -> Result<Vec<Event>> {
        // 6.3 口径：当前是歌曲时，Alt+数字先按歌曲行右侧小方框里写的标记跳本歌对应页
        // （lineLabels 对所有歌曲页统一生效；诗歌另兼容 sections[].label）。
        let want = no.to_string();
        if let Some(it) = self.plan.items.get(self.item_index) {
            if template_kind_for(it) == Some("song") {
                let pages_len = build_pages(it).len();
                let mut hit: Option<usize> = it.get_array("lineLabels").and_then(|a| {
                    a.iter()
                        .position(|v| v.as_str().map(str::trim) == Some(want.as_str()))
                });
                if hit.is_none() && it.kind() == ItemKind::Poem {
                    hit = it.get_array("sections").and_then(|a| {
                        a.iter()
                            .position(|s| {
                                s.get("label").and_then(Value::as_str).map(str::trim)
                                    == Some(want.as_str())
                            })
                            .map(|i| i + 1)
                    });
                }
                if let Some(pg) = hit {
                    if pg < pages_len {
                        self.page_index = pg;
                        return Ok(self.cursor_events());
                    }
                }
            }
        }
        let target = self.plan.items.iter().enumerate().find_map(|(ii, it)| {
            let secs = it.sections();
            let pos = secs.iter().position(|s| s.no == no as i64)?;
            let pages = build_pages(it);
            let want = format!("sec_{}", pos + 1);
            let pg = pages
                .iter()
                .position(|p| {
                    p.role == PageRole::Lyric && p.section_id.as_deref() == Some(want.as_str())
                })
                .unwrap_or(0);
            Some((ii, pg))
        });
        match target {
            Some((ii, pg)) => {
                self.item_index = ii;
                self.page_index = pg;
                Ok(self.cursor_events())
            }
            None => Err(HcError::NotFound(format!("没有段落编号 no={no}"))),
        }
    }

    fn splice_song(&mut self, song: &str, at: Option<usize>) -> Result<Vec<Event>> {
        let songs = self.store.load_songs()?;
        let s = songs
            .into_iter()
            .find(|s| s.name == song)
            .ok_or_else(|| HcError::NotFound(format!("歌库没有《{song}》")))?;
        let new_secs: Vec<Section> = s
            .sections
            .iter()
            .map(|ss| {
                let mut extra = Map::new();
                extra.insert("from".into(), Value::String(song.to_string()));
                Section {
                    label: ss.label.clone(),
                    no: 0,
                    lines: ss.lines.clone(),
                    extra,
                }
            })
            .collect();
        let item = self.item_index;
        let n_new = new_secs.len();
        self.mutate(|c| {
            let it = c
                .plan
                .items
                .get_mut(item)
                .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
            let was_poem = it.kind() == ItemKind::Poem;
            let mut sections = it.sections();
            let idx = at.unwrap_or(sections.len()).min(sections.len());
            sections.splice(idx..idx, new_secs);
            it.set("sections", serde_json::to_value(&sections)?);
            it.set("type", "poem");
            rebuild_poem_pages(it);
            if was_poem {
                // 拼进来的段各占一页：在 idx+1（歌名页之后）插入空字块占位，后面页的字块随之后移不错位
                if let Some(arr) = it
                    .fields
                    .get_mut("pageTextBlocks")
                    .and_then(Value::as_array_mut)
                {
                    for k in 0..n_new {
                        let pos = (idx + 1 + k).min(arr.len());
                        arr.insert(pos, Value::Array(Vec::new()));
                    }
                }
            } else {
                // 文本改歌曲：旧逐页字块对应旧行，拼完按新段落整体重建
                it.fields.remove("pageTextBlocks");
            }
            seed_song_page_blocks(it);
            Ok(())
        })
    }

    fn item_cd_reset(&mut self, item: usize, start_ms: Option<i64>) -> Result<Vec<Event>> {
        let it = self
            .plan
            .items
            .get_mut(item)
            .ok_or_else(|| HcError::NotFound(format!("item {item}")))?;
        if it.kind() != ItemKind::Countdown {
            return Err(HcError::Invalid("这不是倒计时节目".into()));
        }
        let _ = it.get_f64("secs").unwrap_or(600.0);
        // 仅在缺失/非数值时补默认 600，已有 secs 原样保留（不把整数 600 改成 600.0）
        if it.get_f64("secs").is_none() {
            it.set("secs", 600.0);
        }
        it.set("cdStart", start_ms.unwrap_or_else(now_ms));
        Ok(self.change_events())
    }

    /// P1-8：导入场次包「接到当前节目单末尾」——把导入 plan 的全部节目项追加到当前 plan 尾部，
    /// 保留当前场次名/前面所有项；补登记背景、重建模板引用，并立即落盘（当前场次文件 + 活 plan）。
    /// 返回 `(新增项数, 追加后总项数, 事件)`。
    pub fn append_imported_plan(
        &mut self,
        v: &Value,
        name_hint: &str,
        _src: &str,
    ) -> Result<(usize, usize, Vec<Event>)> {
        let mut plan: Plan = serde_json::from_value(v.clone())
            .map_err(|e| HcError::Invalid(format!("节目单格式不对：{e}")))?;
        if plan.name.trim().is_empty() {
            plan.name = if name_hint.trim().is_empty() {
                "导入的场次".to_string()
            } else {
                name_hint.to_string()
            };
        }
        for it in plan.items.iter() {
            for (bg, th) in item_bg_entries(it) {
                register_bg_in_library(&self.store, &bg, &th);
            }
        }
        let before = self.plan.items.len();
        let added = plan.items.len();
        if added == 0 {
            return Err(HcError::Invalid("这个包里没有可导入的节目".into()));
        }
        self.plan.items.extend(plan.items);
        let total = self.plan.items.len();
        self.item_index = before.min(total.saturating_sub(1));
        self.page_index = 0;
        self.ensure_templates();
        self.sync_plan_backgrounds_to_library();
        let mut ev = self.save_now()?;
        ev.extend(self.change_events());
        ev.extend(self.session_save()?);
        Ok((added, total, ev))
    }

    pub fn save_now(&mut self) -> Result<Vec<Event>> {
        // 6.3 保存前统一 sync：清掉非歌曲/经文上的模板残留、逐页数组按真实页数截掉 STALE 尾巴，
        // 保证落盘与重开后的派生口径一致（不新增 dirty，只让内存与磁盘一致）。
        let _ = ensure_plan_templates(&mut self.plan, &self.templates, &self.settings);
        normalize_page_arrays_plan(&mut self.plan);
        self.plan.updated = Value::String(now_local());
        self.store.save_plan(&self.plan)?;
        self.revision = self.store.load_revision()?;
        self.dirty = false;
        Ok(vec![
            Event::DirtyChanged { dirty: false },
            Event::PlanChanged {
                revision: self.revision,
                dirty: false,
                item_count: self.plan.items.len(),
            },
        ])
    }

    fn undo(&mut self) -> Result<Vec<Event>> {
        let Some(u) = self.undo_stack.pop() else {
            return Ok(vec![]);
        };
        self.redo_stack.push(UndoEntry {
            plan: self.plan.clone(),
            templates: self.templates.clone(),
            item_index: self.item_index,
            page_index: self.page_index,
            dirty: self.dirty,
        });
        self.restore(u);
        self.dirty = true;
        Ok(self.change_events())
    }

    fn redo(&mut self) -> Result<Vec<Event>> {
        let Some(u) = self.redo_stack.pop() else {
            return Ok(vec![]);
        };
        self.undo_stack.push(UndoEntry {
            plan: self.plan.clone(),
            templates: self.templates.clone(),
            item_index: self.item_index,
            page_index: self.page_index,
            dirty: self.dirty,
        });
        self.restore(u);
        self.dirty = true;
        Ok(self.change_events())
    }

    // ---------- 歌词区行级操作（P0-1，6.3 03-lyrics / 02-schedule 对位） ----------
    fn item_sec_op(
        &mut self,
        index: usize,
        page: usize,
        op: &str,
        text: Option<&str>,
        after: Option<&str>,
    ) -> Result<Vec<Event>> {
        self.mutate(|c| {
            let it = c
                .plan
                .items
                .get_mut(index)
                .ok_or_else(|| HcError::NotFound(format!("item {index}")))?;
            let kind = it.kind();
            let new_page;
            match op {
                "addBlank" => match kind {
                    ItemKind::Poem => {
                        let mut secs = it.sections();
                        let at = page.min(secs.len());
                        secs.insert(
                            at,
                            Section {
                                label: String::new(),
                                no: 0,
                                lines: vec![String::new()],
                                extra: Map::new(),
                            },
                        );
                        it.set("sections", serde_json::to_value(&secs)?);
                        sync_poem_flat_lines(it);
                        page_arrays_insert_blank(it, at + 1, false);
                        it.fields.remove("v2Pages");
                        new_page = at + 1;
                    }
                    ItemKind::Text => {
                        let mut lines: Vec<Value> =
                            it.get_array("lines").cloned().unwrap_or_default();
                        if lines.is_empty() {
                            lines.push(Value::String(String::new()));
                        }
                        let at = (page + 1).min(lines.len());
                        lines.insert(at, Value::String(String::new()));
                        it.set("lines", Value::Array(lines));
                        page_arrays_insert_blank(it, at, true);
                        it.fields.remove("v2Pages");
                        new_page = at;
                    }
                    _ => return Err(HcError::Invalid("经文请用顶部「圣经」窗口添加".into())),
                },
                "delete" => match kind {
                    ItemKind::Poem => {
                        if page < 1 {
                            return Err(HcError::Invalid("歌名页不能删除".into()));
                        }
                        let mut secs = it.sections();
                        if page > secs.len() {
                            return Err(HcError::Invalid(format!("页 {page} 越界")));
                        }
                        secs.remove(page - 1);
                        it.set("sections", serde_json::to_value(&secs)?);
                        sync_poem_flat_lines(it);
                        page_arrays_remove_at(it, page);
                        it.fields.remove("v2Pages");
                        new_page = page.saturating_sub(1);
                    }
                    ItemKind::Text => {
                        let mut lines: Vec<Value> =
                            it.get_array("lines").cloned().unwrap_or_default();
                        if page >= lines.len() {
                            return Err(HcError::Invalid(format!("页 {page} 越界")));
                        }
                        let mut single_cleared = false;
                        if lines.len() <= 1 {
                            lines[0] = Value::String(String::new());
                            single_cleared = true;
                        } else {
                            lines.remove(page);
                            page_arrays_remove_at(it, page);
                        }
                        it.set("lines", Value::Array(lines));
                        it.fields.remove("v2Pages");
                        if single_cleared {
                            sync_edited_text_to_page_blocks(it, 0, "");
                        }
                        new_page = page.saturating_sub(1);
                    }
                    ItemKind::Bible => {
                        let Some(verses) =
                            it.fields.get_mut("verses").and_then(Value::as_array_mut)
                        else {
                            return Err(HcError::Invalid("经文项缺少 verses".into()));
                        };
                        if page >= verses.len() {
                            return Err(HcError::Invalid(format!("节 {page} 越界")));
                        }
                        if verses.len() <= 1 {
                            return Err(HcError::Invalid("至少留一节经文".into()));
                        }
                        verses.remove(page);
                        page_arrays_remove_at(it, page);
                        it.fields.remove("pageTexts");
                        new_page = page.saturating_sub(1);
                    }
                    _ => return Err(HcError::Invalid("这一项不能删除页".into())),
                },
                "split" => match kind {
                    ItemKind::Poem => {
                        if page < 1 {
                            return Err(HcError::Invalid("歌名页不能拆页".into()));
                        }
                        let before = text.unwrap_or("");
                        let aft = after.unwrap_or("");
                        let old_text = {
                            let secs = it.sections();
                            secs.get(page - 1)
                                .map(|s| s.lines.join("\n"))
                                .unwrap_or_default()
                        };
                        let mut secs = it.sections();
                        let Some(sec) = secs.get_mut(page - 1) else {
                            return Err(HcError::Invalid(format!("页 {page} 越界")));
                        };
                        sec.lines = before.split('\n').map(str::to_string).collect();
                        let new_lines: Vec<String> = if aft.is_empty() {
                            vec![String::new()]
                        } else {
                            aft.split('\n').map(str::to_string).collect()
                        };
                        secs.insert(
                            page,
                            Section {
                                label: String::new(),
                                no: 0,
                                lines: new_lines,
                                extra: Map::new(),
                            },
                        );
                        it.set("sections", serde_json::to_value(&secs)?);
                        sync_poem_flat_lines(it);
                        // 逐页字块：新页长得和原页一模一样，只有正文文字换成 after。
                        let mut need_blank = true;
                        if let Some(arr) = it
                            .fields
                            .get_mut("pageTextBlocks")
                            .and_then(Value::as_array_mut)
                        {
                            if page < arr.len() {
                                let mut cp = arr[page].clone();
                                let mut next = arr[page].clone();
                                replace_page_body_text(&mut cp, &old_text, before);
                                replace_page_body_text(&mut next, &old_text, aft);
                                arr[page] = cp;
                                arr.insert(page + 1, next);
                                need_blank = false;
                            }
                        }
                        if need_blank {
                            page_arrays_insert_blank(it, page + 1, false);
                        }
                        it.fields.remove("v2Pages");
                        new_page = page + 1;
                    }
                    ItemKind::Text => {
                        let before = text.unwrap_or("");
                        let aft = after.unwrap_or("");
                        let mut lines: Vec<Value> =
                            it.get_array("lines").cloned().unwrap_or_default();
                        while lines.len() <= page {
                            lines.push(Value::String(String::new()));
                        }
                        let old_text = lines[page].as_str().unwrap_or("").to_string();
                        lines[page] = Value::String(before.to_string());
                        lines.insert(page + 1, Value::String(aft.to_string()));
                        it.set("lines", Value::Array(lines));
                        // 背景继承当前页（缺省退节目级 bg/bgThumb/bgColor）
                        let fallback = [
                            it.get_str("bg").unwrap_or("").to_string(),
                            it.get_str("bgThumb").unwrap_or("").to_string(),
                            it.get_str("bgColor").unwrap_or("").to_string(),
                        ];
                        for (k, key) in ["pageBgs", "pageBgThumbs", "pageBgColors"]
                            .iter()
                            .enumerate()
                        {
                            if let Some(arr) = it.fields.get_mut(*key).and_then(Value::as_array_mut)
                            {
                                if arr.len() > page {
                                    let cur = arr[page]
                                        .as_str()
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string)
                                        .unwrap_or_else(|| fallback[k].clone());
                                    arr.insert(page + 1, Value::String(cur));
                                }
                            }
                        }
                        for key in ["pageImages", "pageColors"] {
                            if let Some(arr) = it.fields.get_mut(key).and_then(Value::as_array_mut)
                            {
                                if arr.len() > page {
                                    let empty = if arr[page].is_array() {
                                        Value::Array(Vec::new())
                                    } else {
                                        Value::String(String::new())
                                    };
                                    arr.insert(page + 1, empty);
                                }
                            }
                        }
                        if let Some(arr) = it
                            .fields
                            .get_mut("pageTextBlocks")
                            .and_then(Value::as_array_mut)
                        {
                            if arr.len() > page {
                                let mut cp = arr[page].clone();
                                let mut next = arr[page].clone();
                                replace_page_body_text(&mut cp, &old_text, before);
                                replace_page_body_text(&mut next, &old_text, aft);
                                arr[page] = cp;
                                arr.insert(page + 1, next);
                            } else {
                                arr.push(Value::Array(Vec::new()));
                            }
                        }
                        for key in ["pageTexts", "pageThumbs", "lineLabels", "pageNos"] {
                            if let Some(arr) = it.fields.get_mut(key).and_then(Value::as_array_mut)
                            {
                                if arr.len() > page {
                                    arr.insert(page + 1, Value::String(String::new()));
                                }
                            }
                        }
                        it.fields.remove("v2Pages");
                        new_page = page + 1;
                    }
                    _ => return Err(HcError::Invalid("这一项不能拆页".into())),
                },
                "merge" => match kind {
                    ItemKind::Poem => {
                        if page < 2 {
                            return Err(HcError::Invalid(
                                "第一段歌词上面是歌名页，不能合并".into(),
                            ));
                        }
                        let mut secs = it.sections();
                        if page > secs.len() {
                            return Err(HcError::Invalid(format!("页 {page} 越界")));
                        }
                        if let Some(t) = text {
                            secs[page - 1].lines = if t.is_empty() {
                                Vec::new()
                            } else {
                                t.split('\n').map(str::to_string).collect()
                            };
                        }
                        let cur = secs.remove(page - 1);
                        secs[page - 2].lines.extend(cur.lines);
                        it.set("sections", serde_json::to_value(&secs)?);
                        sync_poem_flat_lines(it);
                        page_arrays_remove_at(it, page);
                        it.fields.remove("v2Pages");
                        new_page = page - 1;
                    }
                    ItemKind::Text => {
                        if page < 1 {
                            return Err(HcError::Invalid("第一页上面没有可合并的页".into()));
                        }
                        let mut lines: Vec<Value> =
                            it.get_array("lines").cloned().unwrap_or_default();
                        if page >= lines.len() {
                            return Err(HcError::Invalid(format!("页 {page} 越界")));
                        }
                        if let Some(t) = text {
                            lines[page] = Value::String(t.to_string());
                        }
                        let prev = lines[page - 1].as_str().unwrap_or("").to_string();
                        let cur = lines[page].as_str().unwrap_or("").to_string();
                        let merged = if prev.is_empty() {
                            cur
                        } else if cur.is_empty() {
                            prev
                        } else {
                            format!("{prev}\n{cur}")
                        };
                        lines[page - 1] = Value::String(merged.clone());
                        lines.remove(page);
                        it.set("lines", Value::Array(lines));
                        if let Some(arr) = it
                            .fields
                            .get_mut("lineLabels")
                            .and_then(Value::as_array_mut)
                        {
                            if page < arr.len() {
                                arr.remove(page);
                            }
                        }
                        page_arrays_remove_at(it, page);
                        it.fields.remove("v2Pages");
                        sync_edited_text_to_page_blocks(it, page - 1, &merged);
                        new_page = page - 1;
                    }
                    _ => return Err(HcError::Invalid("这一项不能并页".into())),
                },
                "paste" => {
                    let txt = text.unwrap_or("");
                    match kind {
                        ItemKind::Poem => {
                            // 6.3：粘歌词不覆盖原段，在选中段下面新开空白段（原段落一字不动）。
                            let mut secs = it.sections();
                            let at = page.min(secs.len());
                            let lines: Vec<String> = if txt.is_empty() {
                                vec![String::new()]
                            } else {
                                txt.replace('\r', "")
                                    .split('\n')
                                    .map(str::to_string)
                                    .collect()
                            };
                            secs.insert(
                                at,
                                Section {
                                    label: String::new(),
                                    no: 0,
                                    lines,
                                    extra: Map::new(),
                                },
                            );
                            it.set("sections", serde_json::to_value(&secs)?);
                            sync_poem_flat_lines(it);
                            page_arrays_insert_blank(it, at + 1, false);
                            it.fields.remove("v2Pages");
                            new_page = at + 1;
                        }
                        ItemKind::Text => {
                            let mut lines: Vec<Value> =
                                it.get_array("lines").cloned().unwrap_or_default();
                            while lines.len() <= page {
                                lines.push(Value::String(String::new()));
                            }
                            let flat = txt.replace('\r', "").replace('\n', " ");
                            lines[page] = Value::String(flat.clone());
                            it.set("lines", Value::Array(lines));
                            sync_edited_text_to_page_blocks(it, page, &flat);
                            new_page = page;
                        }
                        ItemKind::Bible => {
                            let verses = it
                                .fields
                                .get_mut("verses")
                                .and_then(Value::as_array_mut)
                                .ok_or_else(|| HcError::Invalid("经文项缺少 verses".into()))?;
                            let v = verses
                                .get_mut(page)
                                .ok_or_else(|| HcError::Invalid(format!("节 {page} 越界")))?;
                            match v {
                                Value::Object(o) => {
                                    o.insert("t".into(), Value::String(txt.to_string()));
                                }
                                other => *other = Value::String(txt.to_string()),
                            }
                            new_page = page;
                        }
                        _ => return Err(HcError::Invalid("这一项不能粘贴段".into())),
                    }
                }
                other => return Err(HcError::Invalid(format!("未知的段操作：{other}"))),
            }
            let total = build_pages(it).len();
            c.item_index = index;
            c.page_index = new_page.min(total.saturating_sub(1));
            Ok(())
        })
    }

    /// 把当前节目里绑定「我的歌库」的诗歌段落回写到 mylib.json（只认 songId + 非内置 songLib；失败静默 = 不可写）。
    fn sync_item_mylib(&mut self, index: usize) {
        let Some(it) = self.plan.items.get(index) else {
            return;
        };
        if it.kind() != ItemKind::Poem {
            return;
        }
        let Some(id) = it.get("songId").and_then(Value::as_i64) else {
            return;
        };
        let lib = it.get_str("songLib").unwrap_or("");
        if lib.is_empty() || lib == "内置歌库" || lib == "大歌库" {
            return;
        }
        if let Ok(secs) = serde_json::to_value(it.sections()) {
            let _ = self.library.song_set_lyrics(Some(id), None, Some(&secs));
        }
    }

    /// 复制场次（P0-5，6.3 core/sessions.js create({copyOf})）：读源场次文件、深拷贝 plan，新 id/新名，
    /// 落盘新场次并设为当前（返回 SessionsChanged + change_events，与 session.new 同口径）。
    fn session_copy(&mut self, id: &str, name: Option<&str>) -> Result<Vec<Event>> {
        // 复制当前打开的场次时以内存里的最新 plan 为准（未保存的改动也一起复制，和 6.3 现场复制一致）；
        // 复制别的场次才读它的会话文件。
        let (src_name, src_plan) = if self.sessions.current.as_deref() == Some(id) {
            (self.plan.name.clone(), self.plan.clone())
        } else {
            let sf = self.store.load_session(id)?;
            (sf.name, sf.plan)
        };
        let new_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{src_name} 副本"));
        let mut new_id = gen_id("s");
        while self.sessions.list.iter().any(|m| m.id == new_id)
            || self.store.load_session(&new_id).is_ok()
        {
            new_id = gen_id("s");
        }
        let at = now_local();
        let mut plan = src_plan.clone();
        plan.name = new_name.clone();
        let count = plan.items.len() as i64;
        let sf = SessionFile {
            id: new_id.clone(),
            name: new_name.clone(),
            at: Some(at.clone()),
            count: Some(count),
            src: Some("local".into()),
            plan: plan.clone(),
            extra: Map::new(),
        };
        self.store.save_session(&sf)?;
        self.sessions.list.insert(
            0,
            SessionMeta {
                id: new_id.clone(),
                name: new_name,
                at: Some(at),
                count,
                thumb: Some(String::new()),
                src: Some("local".into()),
                file_name: None,
                extra: Map::new(),
            },
        );
        self.sessions.current = Some(new_id.clone());
        self.store.save_sessions_index(&self.sessions)?;
        self.plan = plan;
        self.current_session = Some(new_id);
        self.revision = self.store.load_revision().unwrap_or(0);
        self.dirty = false;
        self.item_index = 0;
        self.page_index = 0;
        self.clear_display_freeze();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.normalize_loaded_plan();
        self.clamp_cursor();
        let mut ev = vec![Event::SessionsChanged];
        ev.extend(self.change_events());
        Ok(ev)
    }

    /// P0-5：封面图（前端裁好 800×450 JPEG 的原始字节）写入 `sessions/thumbs/<id>.jpg`，
    /// 更新 index 的 thumb/thumbAt；返回可给 convertFileSrc 用的绝对路径。
    pub fn set_session_cover_jpeg(&mut self, id: &str, bytes: &[u8]) -> Result<Value> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(HcError::Invalid("场次 id 不合法".into()));
        }
        if !self.sessions.list.iter().any(|m| m.id == id) {
            return Err(HcError::NotFound(format!("场次不存在：{id}")));
        }
        let dir = self.store.data_root().join("sessions").join("thumbs");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{id}.jpg"));
        std::fs::write(&path, bytes)?;
        let rel = format!("thumbs/{id}.jpg");
        let at = now_ms();
        if let Some(meta) = self.sessions.list.iter_mut().find(|m| m.id == id) {
            meta.thumb = Some(rel.clone());
            meta.extra.insert("thumbAt".into(), json!(at));
        }
        self.store.save_sessions_index(&self.sessions)?;
        Ok(json!({
            "ok": true,
            "id": id,
            "thumb": rel,
            "thumbAt": at,
            "thumbFile": path.to_string_lossy().replace('\\', "/"),
        }))
    }

    /// P0-5：清除场次封面：删掉 thumbs/<id>.*（及索引里记录的旧 thumb 文件），index.thumb 清空、去 thumbAt。
    pub fn clear_session_cover(&mut self, id: &str) -> Result<Value> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(HcError::Invalid("场次 id 不合法".into()));
        }
        let Some(pos) = self.sessions.list.iter().position(|m| m.id == id) else {
            return Err(HcError::NotFound(format!("场次不存在：{id}")));
        };
        let sess_dir = self.store.data_root().join("sessions");
        if let Some(old) = self.sessions.list[pos].thumb.clone() {
            let old = old.trim();
            if old.starts_with("thumbs/") || old.starts_with("thumbs\\") {
                let _ = std::fs::remove_file(sess_dir.join(old));
            }
        }
        for ext in ["jpg", "jpeg", "png", "webp"] {
            let _ = std::fs::remove_file(sess_dir.join("thumbs").join(format!("{id}.{ext}")));
        }
        self.sessions.list[pos].thumb = Some(String::new());
        self.sessions.list[pos].extra.remove("thumbAt");
        self.store.save_sessions_index(&self.sessions)?;
        Ok(json!({"ok": true, "id": id, "thumb": ""}))
    }

    // ---------- 场次 ----------
    fn session_new(&mut self, name: &str) -> Result<Vec<Event>> {
        let id = gen_id("s");
        let plan = blank_plan(name);
        let at = now_local();
        let sf = SessionFile {
            id: id.clone(),
            name: name.to_string(),
            at: Some(at.clone()),
            count: Some(0),
            src: Some("local".into()),
            plan: plan.clone(),
            extra: Map::new(),
        };
        self.store.save_session(&sf)?;
        self.sessions.list.retain(|m| m.id != id);
        self.sessions.list.push(SessionMeta {
            id: id.clone(),
            name: name.to_string(),
            at: Some(at),
            count: 0,
            thumb: Some(String::new()),
            src: Some("local".into()),
            file_name: None,
            extra: Map::new(),
        });
        self.sessions.current = Some(id.clone());
        self.store.save_sessions_index(&self.sessions)?;
        self.plan = plan;
        self.current_session = Some(id);
        self.revision = self.store.load_revision().unwrap_or(0);
        self.dirty = false;
        self.item_index = 0;
        self.page_index = 0;
        self.clear_display_freeze();
        self.undo_stack.clear();
        self.redo_stack.clear();
        let mut ev = vec![Event::SessionsChanged];
        ev.extend(self.change_events());
        Ok(ev)
    }

    fn session_open(&mut self, id: &str) -> Result<Vec<Event>> {
        let sf = self.store.load_session(id)?;
        self.plan = sf.plan;
        self.current_session = Some(id.to_string());
        self.sessions.current = Some(id.to_string());
        self.store.save_sessions_index(&self.sessions)?;
        self.revision = self.store.load_revision().unwrap_or(0);
        self.dirty = false;
        self.item_index = 0;
        self.page_index = 0;
        self.clear_display_freeze();
        self.undo_stack.clear();
        self.redo_stack.clear();
        // 切场次后同样按载入兜底：旧数据歌曲补齐逐页字块、清模板残留、补视频缩略图（口径同启动）
        self.normalize_loaded_plan();
        self.clamp_cursor();
        let mut ev = vec![Event::SessionsChanged];
        ev.extend(self.change_events());
        Ok(ev)
    }

    fn session_rename(&mut self, id: &str, name: &str) -> Result<Vec<Event>> {
        let mut sf = self.store.load_session(id)?;
        sf.name = name.to_string();
        self.store.save_session(&sf)?;
        if let Some(m) = self.sessions.list.iter_mut().find(|m| m.id == id) {
            m.name = name.to_string();
        }
        self.store.save_sessions_index(&self.sessions)?;
        if self.current_session.as_deref() == Some(id) {
            self.plan.name = name.to_string();
            self.dirty = true;
        }
        Ok(vec![Event::SessionsChanged])
    }

    fn session_save(&mut self) -> Result<Vec<Event>> {
        let Some(id) = self.current_session.clone() else {
            return Err(HcError::NotFound("当前没有打开的场次".into()));
        };
        let at = now_local();
        let mut sf = self
            .store
            .load_session(&id)
            .unwrap_or_else(|_| SessionFile {
                id: id.clone(),
                ..Default::default()
            });
        sf.name = self.plan.name.clone();
        sf.at = Some(at.clone());
        sf.count = Some(self.plan.items.len() as i64);
        sf.plan = self.plan.clone();
        self.store.save_session(&sf)?;
        if let Some(m) = self.sessions.list.iter_mut().find(|m| m.id == id) {
            m.name = sf.name.clone();
            m.at = Some(at);
            m.count = self.plan.items.len() as i64;
        } else {
            self.sessions.list.push(SessionMeta {
                id: id.clone(),
                name: sf.name.clone(),
                at: sf.at.clone(),
                count: sf.count.unwrap_or(0),
                thumb: Some(String::new()),
                src: sf.src.clone(),
                file_name: None,
                extra: Map::new(),
            });
        }
        self.store.save_sessions_index(&self.sessions)?;
        Ok(vec![Event::SessionsChanged])
    }

    fn session_del(&mut self, ids: &[String]) -> Result<Vec<Event>> {
        for id in ids {
            self.store.delete_session(id)?;
            self.sessions.list.retain(|m| &m.id != id);
        }
        let current_deleted = self
            .current_session
            .as_ref()
            .map(|c| ids.iter().any(|i| i == c))
            .unwrap_or(false);
        if current_deleted {
            self.current_session = None;
            self.sessions.current = self.sessions.list.first().map(|m| m.id.clone());
            self.plan = blank_plan("");
            self.dirty = false;
            self.item_index = 0;
            self.page_index = 0;
        }
        self.store.save_sessions_index(&self.sessions)?;
        let mut ev = vec![Event::SessionsChanged];
        if current_deleted {
            ev.extend(self.change_events());
        }
        Ok(ev)
    }

    /// 时钟滴答：通知 30 秒到期自动清除（docs/04 §10.2）。
    pub fn tick(&mut self, now_ms: i64) -> Vec<Event> {
        if let Some(n) = &self.notice {
            if !n.is_active(now_ms) {
                self.notice = None;
                return vec![Event::NoticeChanged(None)];
            }
        }
        Vec::new()
    }
}
