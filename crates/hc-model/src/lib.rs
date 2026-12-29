//! 数据结构 / 分页推导 / 样式模型（零系统依赖）
//! 规格：docs/02-数据契约.md、docs/03-模块接口.md §1.2；施工任务 P1。
#![forbid(unsafe_code)]

pub mod block;
pub mod library;
pub mod notice;
pub mod page;
pub mod plan;
pub mod session;
pub mod settings;
pub mod style;
pub mod template;

pub use block::{Block, RunPatch, RunStyle, TextRun};
pub use library::{
    Bible, BibleBook, LocalMedia, LocalMediaItem, MaterialFile, Song, SongSection, SongStyleEntry,
    SongStyleMap,
};
pub use notice::NoticeState;
pub use page::{
    bible_chunks, bible_is_fixed, bible_verse_texts, build_pages, page_content, PageContent,
    PageRole, V2Page,
};
pub use plan::{ItemKind, Plan, PlanItem, Section, Verse};
pub use session::{SessionFile, SessionMeta, SessionsIndex};
pub use settings::Settings;
pub use style::Style;
pub use template::{ensure_plan_templates, resolve_for, LangStyles, Template};
