//! 核心事件（docs/03 §1.5、§4.3 的事件名一一对应）。

use hc_model::NoticeState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Event {
    PlanChanged {
        revision: i64,
        dirty: bool,
        item_count: usize,
    },
    /// P2 阶段 `doc` 为 hc-model 的页面内容 JSON；P3 接入 hc-stage 后换成 RenderDocDto。
    StageDoc {
        doc: Value,
        seq: u64,
    },
    CursorChanged {
        item_index: usize,
        page_index: usize,
        section_no: Option<i64>,
    },
    DirtyChanged {
        dirty: bool,
    },
    TemplatesChanged,
    SettingsChanged,
    SessionsChanged,
    NoticeChanged(Option<NoticeState>),
    MediaCmd {
        action: String,
        target: String,
        args: Value,
    },
    DisplayCmd {
        action: String,
        monitor: Option<usize>,
    },
    /// W9b-2（A1）：媒体播放条 → 投影窗（视频/音频节目：play/pause/seek/loop/volume/stop）。
    VideoCmd {
        action: String,
        value: Option<f64>,
    },
    /// W9b-2（A1）：投影窗上报的节目媒体状态（display.videoState）—— 界面媒体条直接吃。
    VideoState {
        state: Value,
    },
    /// B4：投影窗回执后的状态广播 `{open, monitor, seq, acked_seq, width, height}`。
    DisplayStatus {
        status: Value,
    },
    PrompterChanged,
    Recovered {
        from_disk: bool,
    },
    Toast {
        text: String,
        level: String,
    },
}
