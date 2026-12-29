use hc_base::paths::Paths;
use hc_core::{AppCore, Cmd, Event, StyleTarget};
use hc_model::{Section, Style};
use hc_store::Store;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn temp_core(tag: &str) -> (PathBuf, AppCore) {
    let root = std::env::temp_dir().join(format!("hc-core-{tag}-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    let paths = Paths::load(&root).unwrap();
    let store = Store::open(paths).unwrap();
    let core = AppCore::new(store).unwrap();
    (root, core)
}

fn close(root: PathBuf) {
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn new_core_loads_old_plan_and_snapshot() {
    let (root, core) = temp_core("load");
    let snap = core.snapshot();
    assert_eq!(snap.plan.items.len(), 19);
    assert!(!snap.dirty);
    assert_eq!(snap.item_index, 0);
    assert_eq!(core.cursor(), (0, 0));
    assert!(core.revision() >= 0);
    let s = core.state_summary();
    assert_eq!(s["itemCount"], 19);
    assert_eq!(s["itemName"], "示例教会");
    close(root);
}

#[test]
fn item_add_blank_is_all_white_2026_12_28() {
    let (root, mut core) = temp_core("blankwhite");
    // 普通节目（歌/经文）旧兜底保持黑底米字。
    let before = core.live_state_doc(1);
    assert_eq!(before["payload"]["bgColor"], "#05070c");
    assert_eq!(before["payload"]["style"]["color"], "#f3ead8");
    core.dispatch(Cmd::ItemAddBlank).unwrap();
    let snap = core.snapshot();
    let it = snap.plan.items.last().unwrap();
    assert_eq!(it.get_str("bgColor"), Some("#ffffff"));
    let doc = core.live_state_doc(1);
    let p = &doc["payload"];
    assert_eq!(p["bgColor"], "#ffffff");
    assert_eq!(p["style"]["bgColor"], "#ffffff");
    assert_eq!(p["style"]["color"], "#111111");
    assert_eq!(p["bg"], "");
    let style = it.get("style").cloned().unwrap_or(Value::Null);
    assert_eq!(style["color"], "#111111");
    assert_eq!(style["bgColor"], "#ffffff");
    close(root);
}

#[test]
fn nav_item_and_page_boundaries() {
    let (root, mut core) = temp_core("nav");
    let ev = core.dispatch(Cmd::NavItemPrev).unwrap();
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::CursorChanged {
            item_index: 0,
            page_index: 0,
            ..
        }
    )));
    core.dispatch(Cmd::NavItemNext).unwrap();
    core.dispatch(Cmd::NavPageNext).unwrap();
    assert_eq!(core.cursor(), (1, 1));
    core.dispatch(Cmd::NavPagePrev).unwrap();
    assert_eq!(core.cursor(), (1, 0));
    core.dispatch(Cmd::NavPagePrev).unwrap();
    assert_eq!(core.cursor(), (1, 0));
    for _ in 0..30 {
        core.dispatch(Cmd::NavItemNext).unwrap();
    }
    assert_eq!(core.cursor().0, 18);
    let ev = core
        .dispatch(Cmd::NavGoto {
            item: Some(16),
            page: Some(3),
        })
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::StageDoc { seq, .. } if *seq > 0)));
    assert_eq!(core.cursor(), (16, 3));
    close(root);
}

#[test]
fn goto_no_jumps_to_section_page() {
    let (root, mut core) = temp_core("goto_no");
    let ev = core.dispatch(Cmd::NavGotoNo(2)).unwrap();
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::CursorChanged {
            section_no: Some(2),
            ..
        }
    )));
    assert_eq!(core.cursor(), (16, 2));
    assert!(core.dispatch(Cmd::NavGotoNo(99)).is_err());
    close(root);
}

#[test]
fn add_rename_delete_undo_redo() {
    let (root, mut core) = temp_core("edit");
    let before = core.plan().item_count();
    let ev = core
        .dispatch(Cmd::ItemAddText {
            name: "测试页".into(),
            lines: vec!["第一行".into(), "第二行".into()],
        })
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::DirtyChanged { dirty: true })));
    assert_eq!(core.plan().item_count(), before + 1);
    let it = core.plan().item(before).unwrap();
    assert_eq!(it.name(), "测试页");
    assert_eq!(it.page_count(), 2);
    assert!(
        it.tpl().is_none(),
        "普通文本不挂模板身份（旧版兜底残留已去掉）"
    );
    assert!(it.get("tplId").is_none(), "普通文本不留 tplId");

    core.dispatch(Cmd::ItemRename {
        index: before,
        name: "改名".into(),
    })
    .unwrap();
    assert_eq!(core.plan().item(before).unwrap().name(), "改名");
    core.dispatch(Cmd::ItemDel { index: before }).unwrap();
    assert_eq!(core.plan().item_count(), before);

    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item_count(), before + 1);
    assert_eq!(core.plan().item(before).unwrap().name(), "改名");
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(before).unwrap().name(), "测试页");
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item_count(), before);
    core.dispatch(Cmd::Redo).unwrap();
    assert_eq!(core.plan().item_count(), before + 1);
    close(root);
}

#[test]
fn copy_paste_is_deep_and_cut_moves() {
    let (root, mut core) = temp_core("clip");
    let before = core.plan().item_count();
    let first = core.plan().item(0).unwrap().name().to_string();
    core.dispatch(Cmd::ItemCopy { index: 0 }).unwrap();
    core.dispatch(Cmd::ItemPasteAfter { index: 0 }).unwrap();
    assert_eq!(core.plan().item_count(), before + 1);
    assert_eq!(core.plan().item(1).unwrap().name(), first);
    // 深拷贝：改副本不影响原件
    core.dispatch(Cmd::ItemRename {
        index: 1,
        name: "副本改名".into(),
    })
    .unwrap();
    assert_eq!(core.plan().item(0).unwrap().name(), first);
    // 剪切原件 → 粘贴到 0 号后面
    core.dispatch(Cmd::ItemCut { index: 0 }).unwrap();
    assert_eq!(core.plan().item_count(), before);
    core.dispatch(Cmd::ItemPasteAfter { index: 0 }).unwrap();
    assert_eq!(core.plan().item_count(), before + 1);
    assert_eq!(core.plan().item(1).unwrap().name(), first);
    close(root);
}

#[test]
fn move_text_bg_and_pagebg() {
    let (root, mut core) = temp_core("misc");
    let n0 = core.plan().item(0).unwrap().name().to_string();
    let n1 = core.plan().item(1).unwrap().name().to_string();
    core.dispatch(Cmd::ItemMove { from: 0, to: 2 }).unwrap();
    assert_eq!(core.plan().item(2).unwrap().name(), n0);
    assert_eq!(core.plan().item(0).unwrap().name(), n1);
    assert!(core.dispatch(Cmd::ItemMove { from: 99, to: 0 }).is_err());

    core.dispatch(Cmd::ItemSetText {
        index: 0,
        page: 0,
        text: "改过".into(),
    })
    .unwrap();
    let lines = core.plan().item(0).unwrap().get_array("lines").unwrap();
    assert_eq!(lines[0], "改过");

    core.dispatch(Cmd::ItemSetBg {
        index: 1,
        bg: "bg.mp4".into(),
    })
    .unwrap();
    assert_eq!(core.plan().item(1).unwrap().get_str("bg"), Some("bg.mp4"));

    core.dispatch(Cmd::PageBgSet {
        item: 0,
        page: 1,
        bg: "bg.mp4".into(),
    })
    .unwrap();
    let it = core.plan().item(0).unwrap();
    assert_eq!(it.get_array("pageBgs").unwrap()[1], "bg.mp4");
    close(root);
}

#[test]
fn style_set_and_reset() {
    let (root, mut core) = temp_core("style");
    let s: Style = serde_json::from_str(r#"{"fs":9.5}"#).unwrap();
    core.dispatch(Cmd::StyleSet {
        item: 0,
        target: StyleTarget::Body,
        style: s,
    })
    .unwrap();
    assert_eq!(core.style_of(0, StyleTarget::Body).unwrap().fs_or(), 9.5);
    core.dispatch(Cmd::StyleReset {
        item: 0,
        target: StyleTarget::Body,
    })
    .unwrap();
    assert_eq!(core.style_of(0, StyleTarget::Body).unwrap().fs_or(), 6.56);
    close(root);
}

#[test]
fn template_ops() {
    let (root, mut core) = temp_core("tpl");
    let mut t = core.templates()[0].clone();
    t.id = 0;
    t.name = "测试模板".into();
    t.fixed = Some(false);
    t.custom = Some(true);
    core.dispatch(Cmd::TplSave { template: t }).unwrap();
    assert!(core.templates().iter().any(|t| t.name == "测试模板"));

    let before = core.plan().item_count();
    core.dispatch(Cmd::ItemAddText {
        name: "新文本".into(),
        lines: vec!["a".into()],
    })
    .unwrap();
    assert_eq!(core.cursor().0, before);
    // 普通文本不能套歌曲模板：明确报错、不挂模板
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: before,
            tpl: "测试模板".into(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("不套用模板"), "{e}");
    assert!(core.plan().item(before).unwrap().tpl().is_none());

    core.dispatch(Cmd::TplDefault {
        kind: "song".into(),
        name: "测试模板".into(),
    })
    .unwrap();
    assert_eq!(
        core.settings().default_tpl.get("song").map(String::as_str),
        Some("测试模板")
    );

    core.dispatch(Cmd::TplCopy {
        from: "测试模板".into(),
        to: "测试模板2".into(),
    })
    .unwrap();
    assert!(core.templates().iter().any(|t| t.name == "测试模板2"));
    core.dispatch(Cmd::TplRename {
        from: "测试模板2".into(),
        to: "测试模板3".into(),
    })
    .unwrap();
    assert!(core.templates().iter().any(|t| t.name == "测试模板3"));
    if let Some(fixed) = core
        .templates()
        .iter()
        .find(|t| t.is_fixed())
        .map(|t| t.name.clone())
    {
        assert!(core.dispatch(Cmd::TplDelete { name: fixed }).is_err());
    }
    core.dispatch(Cmd::TplDelete {
        name: "测试模板3".into(),
    })
    .unwrap();
    assert!(core.templates().iter().all(|t| t.name != "测试模板3"));
    close(root);
}

#[test]
fn combo_save_apply_undo_del() {
    let (root, mut core) = temp_core("combo");
    core.dispatch(Cmd::ComboSave {
        name: "组合A".into(),
        item: 16,
    })
    .unwrap();
    let before = core.plan().item_count();
    let sec = Section {
        label: String::new(),
        no: 1,
        lines: vec!["一句".into()],
        extra: Default::default(),
    };
    core.dispatch(Cmd::ItemAddSong {
        name: "短歌".into(),
        lib: None,
        sections: vec![sec],
    })
    .unwrap();
    let idx = before;
    core.dispatch(Cmd::ComboApply {
        name: "组合A".into(),
        item: idx,
    })
    .unwrap();
    assert_eq!(core.plan().item(idx).unwrap().sections().len(), 8);
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(idx).unwrap().sections().len(), 1);
    core.dispatch(Cmd::ComboDel {
        name: "组合A".into(),
    })
    .unwrap();
    assert!(core
        .dispatch(Cmd::ComboApply {
            name: "组合A".into(),
            item: idx
        })
        .is_err());
    close(root);
}

#[test]
fn splice_song_records_source_and_undo() {
    let (root, mut core) = temp_core("splice");
    let before = core.plan().item_count();
    let sec = Section {
        label: String::new(),
        no: 1,
        lines: vec!["一句".into()],
        extra: Default::default(),
    };
    core.dispatch(Cmd::ItemAddSong {
        name: "短歌".into(),
        lib: None,
        sections: vec![sec],
    })
    .unwrap();
    let idx = before;
    core.dispatch(Cmd::PlanSplice {
        song: "爱的誓言".into(),
        at: None,
    })
    .unwrap();
    let secs = core.plan().item(idx).unwrap().sections();
    assert_eq!(secs.len(), 1 + 6);
    assert!(secs[1..]
        .iter()
        .all(|s| s.extra.get("from").and_then(|v| v.as_str()) == Some("爱的誓言")));
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(idx).unwrap().sections().len(), 1);
    assert!(core
        .dispatch(Cmd::PlanSplice {
            song: "不存在的歌".into(),
            at: None
        })
        .is_err());
    close(root);
}

#[test]
fn page_add_and_section_move() {
    let (root, mut core) = temp_core("pages");
    let p0 = core.plan().item(0).unwrap().page_count();
    core.dispatch(Cmd::PageAdd { item: 0 }).unwrap();
    assert_eq!(core.plan().item(0).unwrap().page_count(), p0 + 1);
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(0).unwrap().page_count(), p0);

    let before = core.plan().item(16).unwrap().sections();
    core.dispatch(Cmd::SecMove {
        item: 16,
        from: 0,
        to: 1,
    })
    .unwrap();
    let after = core.plan().item(16).unwrap().sections();
    assert_eq!(after[0].lines, before[1].lines);
    assert_eq!(after[1].lines, before[0].lines);
    assert_eq!(core.plan().item(16).unwrap().page_count(), 9);
    close(root);
}

#[test]
fn save_now_clears_dirty_bumps_revision_and_backs_up() {
    let (root, mut core) = temp_core("save");
    let rev0 = core.revision();
    core.dispatch(Cmd::ItemAddText {
        name: "x".into(),
        lines: vec!["a".into()],
    })
    .unwrap();
    assert!(core.is_dirty());
    let ev = core.dispatch(Cmd::SaveNow).unwrap();
    assert!(!core.is_dirty());
    assert_eq!(core.revision(), rev0 + 1);
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::DirtyChanged { dirty: false })));
    assert!(core
        .store()
        .paths()
        .data_root
        .join("plan.bak.json")
        .is_file());
    close(root);
}

#[test]
fn notice_set_and_tick_expiry() {
    let (root, mut core) = temp_core("notice");
    let ev = core
        .dispatch(Cmd::NoticeSet {
            text: "测试通知".into(),
        })
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::NoticeChanged(Some(n)) if n.text == "测试通知")));
    // 投影快照（完整/瘦）都要带当前通知，原生投影窗才画得出跑马灯
    assert_eq!(core.display_snapshot()["notice"]["text"], "测试通知");
    assert_eq!(core.display_view()["notice"]["text"], "测试通知");
    // 6.3 setNotice 口径：连续空白（空格/Tab/换行）归并成一个空格并去首尾空白
    let ev = core
        .dispatch(Cmd::NoticeSet {
            text: "  请 保持\t安静\n\n散会   到前台  ".into(),
        })
        .unwrap();
    assert!(
        ev.iter().any(
            |e| matches!(e, Event::NoticeChanged(Some(n)) if n.text == "请 保持 安静 散会 到前台")
        ),
        "{ev:?}"
    );
    assert_eq!(
        core.display_snapshot()["notice"]["text"],
        "请 保持 安静 散会 到前台"
    );
    let now = hc_base::ids::now_ms();
    let ev = core.tick(now + 31_000);
    assert!(ev.iter().any(|e| matches!(e, Event::NoticeChanged(None))));
    assert!(core.notice().is_none());
    assert!(core.display_view()["notice"].is_null());
    // 归一后为空 = 清除通知（同为 6.3 setNotice('') 语义）
    core.dispatch(Cmd::NoticeSet {
        text: "还有".into(),
    })
    .unwrap();
    let ev = core
        .dispatch(Cmd::NoticeSet {
            text: " \t\n ".into(),
        })
        .unwrap();
    assert!(ev.iter().any(|e| matches!(e, Event::NoticeChanged(None))));
    assert!(core.notice().is_none());
    core.dispatch(Cmd::NoticeClear).unwrap();
    close(root);
}

#[test]
fn session_new_rename_save_del() {
    let (root, mut core) = temp_core("session");
    let n0 = core.sessions().list.len();
    let ev = core
        .dispatch(Cmd::SessionNew {
            name: "测试场次".into(),
        })
        .unwrap();
    assert!(ev.iter().any(|e| matches!(e, Event::SessionsChanged)));
    let id = core.current_session().unwrap().to_string();
    assert_eq!(core.sessions().list.len(), n0 + 1);
    assert!(core.plan().items.is_empty());
    core.dispatch(Cmd::SessionRename {
        id: id.clone(),
        name: "改名场次".into(),
    })
    .unwrap();
    assert_eq!(core.plan().name, "改名场次");
    core.dispatch(Cmd::ItemAddText {
        name: "页".into(),
        lines: vec!["a".into()],
    })
    .unwrap();
    core.dispatch(Cmd::SessionSave).unwrap();
    let sf = core.store().load_session(&id).unwrap();
    assert_eq!(sf.plan.items.len(), 1);
    assert_eq!(sf.count, Some(1));
    core.dispatch(Cmd::SessionDel {
        ids: vec![id.clone()],
    })
    .unwrap();
    assert!(core.current_session().is_none());
    assert!(core.store().load_session(&id).is_err());
    close(root);
}

#[test]
fn library_queries_via_core() {
    let (root, mut core) = temp_core("lib");
    assert!(!core.songs_search("礼物").unwrap().is_empty());
    assert!(!core.songs_tree().unwrap().is_empty());
    let song = core.songs_search("爱的誓言").unwrap();
    assert!(core.song_get(song[0].id).unwrap().is_some());

    assert_eq!(core.bible_books().unwrap().len(), 66);
    assert_eq!(core.bible_chapter("创", 1).unwrap().len(), 31);
    let r = core.bible_resolve("mljs3 1 16").unwrap();
    assert_eq!(r.text, "玛拉基书 3:1-16");
    assert!(core.bible_resolve("约316").is_err());
    assert!(!core.bible_search("起初", 5).unwrap().is_empty());
    close(root);
}

#[test]
fn tags_and_mylib_commands() {
    let (root, mut core) = temp_core("tags");
    let before = core.tags().unwrap()["uses"].as_array().unwrap().len();
    core.dispatch(Cmd::TagsAdd {
        name: "测试标签".into(),
    })
    .unwrap();
    assert!(core.tags().unwrap()["uses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str() == Some("测试标签")));
    core.dispatch(Cmd::TagsRename {
        from: "测试标签".into(),
        to: "测试标签2".into(),
    })
    .unwrap();
    assert!(core.tags().unwrap()["uses"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v.as_str() != Some("测试标签")));
    core.dispatch(Cmd::TagsDel {
        name: "测试标签2".into(),
    })
    .unwrap();
    assert_eq!(
        core.tags().unwrap()["uses"].as_array().unwrap().len(),
        before
    );

    core.dispatch(Cmd::SongAdd {
        name: "我的新歌".into(),
        sections: vec![Section {
            label: String::new(),
            no: 1,
            lines: vec!["一句".into()],
            extra: Default::default(),
        }],
        lib: None,
    })
    .unwrap();
    let my = core.mylib().unwrap();
    let new_id = my["songs"][0]["id"].as_i64().unwrap();
    assert_eq!(my["songs"][0]["name"], "我的新歌");
    core.dispatch(Cmd::SongSetLyrics {
        id: new_id,
        sections: vec![Section {
            label: String::new(),
            no: 1,
            lines: vec!["改过的词".into()],
            extra: Default::default(),
        }],
    })
    .unwrap();
    assert_eq!(
        core.mylib().unwrap()["songs"][0]["sections"][0]["lines"][0],
        "改过的词"
    );
    assert!(core
        .dispatch(Cmd::SongSetLyrics {
            id: 123,
            sections: vec![]
        })
        .is_err());

    core.dispatch(Cmd::SongsLibCreate {
        name: "我的歌本".into(),
    })
    .unwrap();
    // P9-1：歌库按旧版口径只有 name（没有 id）；删库按名字
    assert_eq!(
        core.mylib().unwrap()["libs"][0]["name"].as_str(),
        Some("我的歌本")
    );
    core.dispatch(Cmd::SongsLibDelete {
        id: "我的歌本".into(),
    })
    .unwrap();
    assert!(core.mylib().unwrap()["libs"].as_array().unwrap().is_empty());
    core.dispatch(Cmd::MyLibReload).unwrap();
    close(root);
}

#[test]
fn settings_media_display_events() {
    let (root, mut core) = temp_core("misc2");
    let mut s = core.settings().clone();
    s.duck_level = 55;
    s.bg_sound.insert("d:/date/imports/x.mp4".into(), true);
    core.dispatch(Cmd::SettingsSet { settings: s }).unwrap();
    assert_eq!(core.store().load_settings().unwrap().duck_level, 55);

    // P6-5：投影窗快照要带上 settings（bgSound 背景视频出声开关 / duckLevel）
    let snap = core.display_snapshot();
    assert_eq!(snap["settings"]["duckLevel"], 55);
    assert_eq!(snap["settings"]["bgSound"]["d:/date/imports/x.mp4"], true);
    assert!(snap["plan"]["items"].is_array());

    let ev = core
        .dispatch(Cmd::Media {
            action: "play".into(),
            target: "bgm".into(),
            args: json!({"path": "a.mp3"}),
        })
        .unwrap();
    assert!(
        matches!(&ev[0], Event::MediaCmd { action, target, .. } if action == "play" && target == "bgm")
    );

    let ev = core
        .dispatch(Cmd::Display {
            action: "open".into(),
            monitor: Some(1),
        })
        .unwrap();
    assert!(
        matches!(&ev[0], Event::DisplayCmd { action, monitor } if action == "open" && *monitor == Some(1))
    );
    close(root);
}

#[test]
fn media_state_set_is_kept_in_memory_for_recovery() {
    let (root, mut core) = temp_core("media-state");
    // 未上报过：null
    assert!(core.media_state().is_null());
    assert!(core.state_summary()["media"].is_null());
    // media-svc 上报 → 原样保存（不落盘、不进撤销栈）
    let state = json!({
        "target": "bgm",
        "title": "普世欢腾",
        "position_ms": 1234,
        "volume": 0.8,
        "playing": true,
        "ducked": false,
        "bgm": {"path": "D:/date/x.mp3", "playing": true, "position_ms": 1234, "volume": 0.8, "loop": true},
        "audio": null
    });
    let ev = core
        .dispatch(Cmd::MediaStateSet {
            state: state.clone(),
        })
        .unwrap();
    assert!(ev.is_empty(), "状态上报不广播事件");
    assert_eq!(core.media_state(), &state);
    assert_eq!(core.state_summary()["media"]["title"], "普世欢腾");
    // 覆盖更新
    core.dispatch(Cmd::MediaStateSet {
        state: json!({"target": "none"}),
    })
    .unwrap();
    assert_eq!(core.media_state()["target"], "none");
    // 命令本身不影响 media_state
    core.dispatch(Cmd::Media {
        action: "pause".into(),
        target: "bgm".into(),
        args: json!({}),
    })
    .unwrap();
    assert_eq!(core.media_state()["target"], "none");
    close(root);
}

// ---------- 痛点专项（P7-5 前置）：模板按 kind 解析 / 新建自动套 / 套用全部 / 样式 patch ----------

fn font_of(item: &hc_model::PlanItem) -> String {
    item.get("style")
        .and_then(|s| s.get("font"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn fs_of(item: &hc_model::PlanItem) -> f64 {
    item.get("style")
        .and_then(|s| s.get("fs"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

#[test]
fn new_song_and_bible_attach_default_template() {
    let (root, mut core) = temp_core("auto_tpl");
    // 夹具 templates.json：song「999」(id 1797330002875, fs 6.56) 与 bible「999」(id 1797337665299, fs 4.2) 同名不同 kind
    // 新节目都套 settings.defaultTpl[kind]，并写 tpl / tplId（之后模板更新才能回套到新节目）。
    core.dispatch(Cmd::ItemAddSong {
        name: "新歌".into(),
        lib: None,
        sections: vec![Section {
            label: "主歌".into(),
            no: 1,
            lines: vec!["第一句".into(), "第二句".into()],
            extra: Default::default(),
        }],
    })
    .unwrap();
    let idx = core.cursor().0;
    let it = core.plan().item(idx).unwrap();
    assert_eq!(
        it.tpl(),
        Some("999"),
        "新歌加入后直接套默认 song 模板「999」"
    );
    assert_eq!(
        it.get("tplId").and_then(|v| v.as_i64()),
        Some(1797330002875),
        "新歌 tplId 应指向默认 song 模板"
    );
    assert_eq!(
        fs_of(it),
        6.56,
        "新歌正文样式仍应来自 song 模板（不是默认样式）"
    );
    assert_eq!(font_of(it), "Microsoft YaHei");

    core.dispatch(Cmd::ItemAddBible {
        name: "新经文".into(),
        verses: vec![json!({"t": "起初，神创造天地。"})],
    })
    .unwrap();
    let idx = core.cursor().0;
    let it = core.plan().item(idx).unwrap();
    assert_eq!(
        it.tpl(),
        Some("999"),
        "新经文加入后直接套默认 bible 模板「999」"
    );
    assert_eq!(
        it.get("tplId").and_then(|v| v.as_i64()),
        Some(1797337665299),
        "新经文 tplId 应指向默认 bible 模板（不是 song 模板）"
    );
    assert_eq!(fs_of(it), 4.2, "新经文正文样式仍应来自 bible 模板");
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("shadow"))
            .and_then(|v| v.as_f64()),
        Some(92.0)
    );
    close(root);
}

#[test]
fn tpl_apply_all_covers_kinds_with_default_template() {
    let (root, mut core) = temp_core("apply_all");
    let poem = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().kind() == hc_model::ItemKind::Poem)
        .unwrap();
    // 夹具 19 项里没有经文项：现加一条（新经文不挂模板身份，样式继承 bible 模板）
    core.dispatch(Cmd::ItemAddBible {
        name: "测试经文".into(),
        verses: vec![json!({"t": "起初，神创造天地。"})],
    })
    .unwrap();
    let bible = core.cursor().0;
    // 改坏两项的样式
    core.dispatch(Cmd::StyleSet {
        item: poem,
        target: StyleTarget::Body,
        style: Style {
            font: Some("KaiTi".into()),
            scale: Some(serde_json::Number::from_f64(1.5).unwrap()),
            ..Default::default()
        },
    })
    .unwrap();
    core.dispatch(Cmd::StyleSet {
        item: bible,
        target: StyleTarget::Body,
        style: Style {
            font: Some("SimSun".into()),
            ..Default::default()
        },
    })
    .unwrap();
    assert_eq!(font_of(core.plan().item(poem).unwrap()), "KaiTi");

    let ev = core
        .dispatch(Cmd::TplApplyAll {
            kind: "song".into(),
        })
        .unwrap();
    assert!(
        ev.iter().any(
            |e| matches!(e, Event::Toast { text, .. } if text.contains("已把模板「999」套到"))
        ),
        "{ev:?}"
    );
    let it = core.plan().item(poem).unwrap();
    assert_eq!(
        font_of(it),
        "Microsoft YaHei",
        "applyAll 后诗歌字体应回模板"
    );
    assert_eq!(fs_of(it), 6.56);
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("scale"))
            .and_then(|v| v.as_f64()),
        Some(1.0),
        "被改过的 scale 也要被模板覆盖"
    );
    assert_eq!(
        it.get("tplId").and_then(|v| v.as_i64()),
        Some(1797330002875)
    );
    // 经文不归 song 类：保持 SimSun；新经文自动套了 bible 模板「999」，tplId 指向 bible 那份
    let b = core.plan().item(bible).unwrap();
    assert_eq!(font_of(b), "SimSun");
    assert_eq!(
        b.get("tplId").and_then(|v| v.as_i64()),
        Some(1797337665299),
        "新经文挂的是 bible 模板，不是 song 模板"
    );
    // 普通文本（非歌曲）不归 song 类：不参与「套全部」，更不能被挂 song 模板
    if let Some(ti) = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().kind() == hc_model::ItemKind::Text)
    {
        let t = core.plan().item(ti).unwrap();
        assert_eq!(
            t.tpl(),
            None,
            "普通文本（示例教会）不套歌曲模板，旧版残留也要清掉"
        );
        assert_eq!(
            t.get("tplId").and_then(|v| v.as_i64()),
            None,
            "text 非歌曲项不得被 song 模板套上 tplId"
        );
    }
    let _ = ();

    // bible 类：默认模板是 bible「999」(fs 4.2) → 经文回 4.2；song 类保持 song 模板
    core.dispatch(Cmd::TplApplyAll {
        kind: "bible".into(),
    })
    .unwrap();
    let b = core.plan().item(bible).unwrap();
    assert_eq!(font_of(b), "Microsoft YaHei");
    assert_eq!(
        fs_of(b),
        4.2,
        "applyAll bible 应把经文套回 bible 模板（不是 song 模板）"
    );
    assert_eq!(b.get("tplId").and_then(|v| v.as_i64()), Some(1797337665299));
    assert_eq!(fs_of(core.plan().item(poem).unwrap()), 6.56);
    close(root);
}

#[test]
fn tpl_apply_all_unknown_kind_errors() {
    let (root, mut core) = temp_core("apply_all_err");
    let err = core
        .dispatch(Cmd::TplApplyAll {
            kind: "nope".into(),
        })
        .unwrap_err();
    assert!(err.to_string().contains("还没有默认模板"), "{err}");
    // 省略 kind 的 tpl.default 也能按模板清单推断 kind
    core.dispatch(Cmd::TplDefault {
        kind: String::new(),
        name: "999".into(),
    })
    .unwrap();
    assert_eq!(
        core.settings().default_tpl.get("song").map(String::as_str),
        Some("999")
    );
    close(root);
}

#[test]
fn item_set_tpl_is_exact_and_kind_aware() {
    let (root, mut core) = temp_core("set_tpl");
    // 夹具 19 项里没有经文项：现加一条（新经文不挂模板身份，样式继承 bible 模板）
    core.dispatch(Cmd::ItemAddBible {
        name: "测试经文".into(),
        verses: vec![json!({"t": "起初，神创造天地。"})],
    })
    .unwrap();
    let bible = core.cursor().0;
    // 不存在的模板 → 明确报错（旧实现会悄悄回退到固定模板）
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: bible,
            tpl: "不存在的模板".into(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("不存在的模板"), "{e}");
    // 同名 "999" → 经文拿 bible 那份
    core.dispatch(Cmd::ItemSetTpl {
        index: bible,
        tpl: "999".into(),
    })
    .unwrap();
    let b = core.plan().item(bible).unwrap();
    assert_eq!(b.get("tplId").and_then(|v| v.as_i64()), Some(1797337665299));
    assert_eq!(fs_of(b), 4.2);
    close(root);
}

#[test]
fn item_set_tpl_rejects_text_and_media_items() {
    let (root, mut core) = temp_core("set_tpl_reject");
    // 普通文本（祷告）不能用歌曲模板套：报错，样式/逐页字块一动不动
    let prayer = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "祷告")
        .unwrap();
    let style_before = core.plan().item(prayer).unwrap().get("style").cloned();
    let blocks_before = core
        .plan()
        .item(prayer)
        .unwrap()
        .get("pageTextBlocks")
        .cloned();
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: prayer,
            tpl: "999".into(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("不套用模板"), "{e}");
    let p = core.plan().item(prayer).unwrap();
    assert_eq!(
        p.get("style").cloned(),
        style_before,
        "祷告样式不得被歌曲模板改"
    );
    assert_eq!(
        p.get("pageTextBlocks").cloned(),
        blocks_before,
        "祷告逐页字块不得被歌曲模板压到同一位置"
    );
    assert_eq!(p.tpl(), None, "普通文本不挂模板身份");
    // 视频节目同样拒绝
    let video = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().kind() == hc_model::ItemKind::Video)
        .unwrap();
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: video,
            tpl: "999".into(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("不套用模板"), "{e}");
    // 歌曲（poem）仍然可以正常套
    let poem = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().kind() == hc_model::ItemKind::Poem)
        .unwrap();
    core.dispatch(Cmd::ItemSetTpl {
        index: poem,
        tpl: "999".into(),
    })
    .unwrap();
    assert_eq!(
        core.plan()
            .item(poem)
            .unwrap()
            .get("tplId")
            .and_then(|v| v.as_i64()),
        Some(1797330002875)
    );
    close(root);
}

#[test]
fn style_set_merges_partial_patch_and_reset_returns_to_template() {
    let (root, mut core) = temp_core("style_patch");
    let poem = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().kind() == hc_model::ItemKind::Poem)
        .unwrap();
    let before = core
        .plan()
        .item(poem)
        .unwrap()
        .get("style")
        .cloned()
        .unwrap();
    // 只改字体：其它字段（color/fs/scale…）保持原样
    core.dispatch(Cmd::StyleSet {
        item: poem,
        target: StyleTarget::Body,
        style: Style {
            font: Some("KaiTi".into()),
            ..Default::default()
        },
    })
    .unwrap();
    let after = core
        .plan()
        .item(poem)
        .unwrap()
        .get("style")
        .cloned()
        .unwrap();
    assert_eq!(after["font"], "KaiTi");
    assert_eq!(after["color"], before["color"]);
    assert_eq!(after["fs"], before["fs"]);
    // 再改字号：不能把字体改回去
    core.dispatch(Cmd::StyleSet {
        item: poem,
        target: StyleTarget::Body,
        style: Style {
            fs: Some(serde_json::Number::from_f64(8.5).unwrap()),
            ..Default::default()
        },
    })
    .unwrap();
    let after2 = core
        .plan()
        .item(poem)
        .unwrap()
        .get("style")
        .cloned()
        .unwrap();
    assert_eq!(after2["font"], "KaiTi");
    assert_eq!(after2["fs"], 8.5);
    // 恢复默认 → 回到模板样式
    core.dispatch(Cmd::StyleReset {
        item: poem,
        target: StyleTarget::Body,
    })
    .unwrap();
    let reset = core
        .plan()
        .item(poem)
        .unwrap()
        .get("style")
        .cloned()
        .unwrap();
    assert_eq!(reset["font"], "Microsoft YaHei");
    assert_eq!(reset["fs"], 6.56);
    close(root);
}

#[test]
fn item_set_text_edits_poem_sections_and_bible_verses() {
    let (root, mut core) = temp_core("settext");
    // 歌名页（poem page 0）不可改字：无操作、不标脏
    core.dispatch(Cmd::ItemSetText {
        index: 16,
        page: 0,
        text: "不该生效".into(),
    })
    .unwrap();
    assert_eq!(core.state_summary()["dirty"], false);
    assert!(!core.plan().item(16).unwrap().name().contains("不该生效"));

    // 诗歌 page 1 = 第 1 段：改字写进 sections[0].lines，stage 页内容读得到
    core.dispatch(Cmd::ItemSetText {
        index: 16,
        page: 1,
        text: "改后第一行\n改后第二行".into(),
    })
    .unwrap();
    let secs = core.plan().item(16).unwrap().sections();
    assert_eq!(
        secs[0].lines,
        vec!["改后第一行".to_string(), "改后第二行".to_string()]
    );
    let pc = hc_model::page_content(core.plan(), 16, 1).unwrap();
    // 启动时旧数据歌曲（一件礼物）已按页补齐 pageTextBlocks：改字同步进字块，stage 渲染走字块（不再回落 lines）。
    let blk_text = pc
        .blocks
        .iter()
        .filter_map(|b| b.get("text").and_then(|v| v.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(blk_text.contains("改后第一行"), "{blk_text}");
    assert_eq!(core.state_summary()["dirty"], true);
    // 越界页报错
    let e = core
        .dispatch(Cmd::ItemSetText {
            index: 16,
            page: 99,
            text: "x".into(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("越界"), "{e}");

    // 经文：page = 第几节 → 改 verses[page].t
    core.dispatch(Cmd::ItemAddBible {
        name: "测试经文".into(),
        verses: vec![json!({"t": "旧一"}), json!({"t": "旧二"})],
    })
    .unwrap();
    let bi = core.cursor().0;
    core.dispatch(Cmd::ItemSetText {
        index: bi,
        page: 1,
        text: "新二".into(),
    })
    .unwrap();
    let v = core
        .plan()
        .item(bi)
        .unwrap()
        .get("verses")
        .cloned()
        .unwrap();
    assert_eq!(v[1]["t"], "新二");
    assert_eq!(v[0]["t"], "旧一");
    close(root);
}

#[test]
fn page_bg_color_set_per_page_and_clear() {
    let (root, mut core) = temp_core("pagebgcolor");
    core.dispatch(Cmd::PageBgColorSet {
        item: 0,
        page: 1,
        color: "#112233".into(),
    })
    .unwrap();
    let pc = hc_model::page_content(core.plan(), 0, 1).unwrap();
    assert_eq!(pc.bg_color.as_deref(), Some("#112233"));
    // 清掉 → 回到节目 bgColor
    core.dispatch(Cmd::PageBgColorSet {
        item: 0,
        page: 1,
        color: String::new(),
    })
    .unwrap();
    let pc = hc_model::page_content(core.plan(), 0, 1).unwrap();
    assert_ne!(pc.bg_color.as_deref(), Some("#112233"));
    close(root);
}

#[test]
fn prompter_state_doc_and_write_preserves_lan_fields() {
    let (root, mut core) = temp_core("pstate");
    let doc = core.prompter_state_doc();
    let sum = core.state_summary();
    assert_eq!(doc["itemIndex"], 0);
    assert_eq!(doc["itemName"], sum["itemName"]);
    assert_eq!(doc["itemType"], sum["itemType"]);
    assert_eq!(doc["pageIndex"], 0);
    assert!(doc["pageTotal"].as_i64().unwrap_or(0) >= 1);
    assert_eq!(doc["navSource"], "console");
    assert_eq!(doc["navSeq"], 0);
    assert!(doc["pageId"].is_string());
    assert!(doc["currentText"].is_string());
    assert!(doc["nextText"].is_string());
    assert!(doc["updated"].as_str().unwrap().ends_with('Z'));
    // 导航到第 2 项：doc 跟着走
    let ev = core
        .dispatch(Cmd::NavGoto {
            item: Some(1),
            page: Some(0),
        })
        .unwrap();
    assert!(!ev.is_empty());
    let doc2 = core.prompter_state_doc();
    assert_eq!(doc2["itemIndex"], 1);
    assert_eq!(doc2["currentAtItem"], 1);
    assert_eq!(doc2["currentAtPage"], 0);
    assert_eq!(doc2["itemName"], core.state_summary()["itemName"]);
    // 写盘：已存在的 navSeq/navSource/audience/durationSec 保留（手机翻页计数不被控制台冲掉）
    let path = root.join("data").join("prompter-state.json");
    std::fs::write(
        &path,
        json!({"navSeq": 7, "navSource": "phone", "audience": "elder", "durationSec": 120})
            .to_string(),
    )
    .unwrap();
    core.write_prompter_state().unwrap();
    let w: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(w["itemIndex"], 1);
    assert_eq!(w["currentText"], doc2["currentText"]);
    assert_eq!(w["navSeq"], 7);
    assert_eq!(w["navSource"], "phone");
    assert_eq!(w["audience"], "elder");
    assert_eq!(w["durationSec"], 120);
    assert!(w["updated"].as_str().unwrap().ends_with('Z'));
    // 再写一次：navSeq 仍保留
    core.write_prompter_state().unwrap();
    let w2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(w2["navSeq"], 7);
    // 没有旧文件的新目录也能写出来
    let (root2, core2) = temp_core("pstate2");
    core2.write_prompter_state().unwrap();
    let p2 = root2.join("data").join("prompter-state.json");
    assert!(p2.is_file());
    let w3: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p2).unwrap()).unwrap();
    assert_eq!(w3["itemIndex"], core2.state_summary()["itemIndex"]);
    close(root);
    close(root2);
}

#[test]
fn live_state_doc_write_seq_notice_and_page() {
    let (root, mut core) = temp_core("lstate");
    let sum = core.state_summary();
    let doc = core.live_state_doc(1000);
    assert_eq!(doc["protocol"], "stage.v1");
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["seq"], 1000);
    assert_eq!(doc["sessionRevision"], core.revision());
    assert_eq!(doc["itemIndex"], 0);
    assert_eq!(doc["itemName"], sum["itemName"]);
    assert_eq!(doc["owner"], "console");
    let p = &doc["payload"];
    assert_eq!(p["cls"], "layer mid-pos");
    assert_eq!(p["fsr"], "9");
    assert_eq!(p["meta"], sum["itemName"]);
    assert_eq!(p["notice"], "");
    assert_eq!(p["itemIndex"], 0);
    assert_eq!(p["pageIndex"], 0);
    assert!(p["page"].as_str().unwrap().contains(" / 19 · "));
    assert!(p["html"].as_str().unwrap().contains("display:flex"));
    assert_eq!(p["video"], serde_json::Value::Null);

    // 写盘：seq 取 max(上一帧+1, 当前毫秒)；再写 seq 递增
    core.write_live_state().unwrap();
    let path = root.join("data").join("live-state.json");
    let w: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(w["payload"]["protocol"], "stage.v1");
    assert!(w["updated"].as_str().unwrap().ends_with('Z'));
    let s1 = w["payload"]["seq"].as_i64().unwrap();
    assert!(s1 > 1_000_000_000_000, "seq 应是毫秒级: {s1}");
    core.write_live_state().unwrap();
    let w2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let s2 = w2["payload"]["seq"].as_i64().unwrap();
    assert!(s2 > s1, "seq 必须递增: {s1} → {s2}");

    // 通知（30 秒有效）进 live 帧 notice
    core.dispatch(Cmd::NoticeSet {
        text: "主日平安".into(),
    })
    .unwrap();
    core.write_live_state().unwrap();
    let w3: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(w3["payload"]["payload"]["notice"], "主日平安");
    // 导航到第 2 项：live 帧跟着走，页码串更新
    core.dispatch(Cmd::NavGoto {
        item: Some(1),
        page: Some(0),
    })
    .unwrap();
    let doc4 = core.live_state_doc(5000);
    assert_eq!(doc4["itemIndex"], 1);
    assert_eq!(doc4["payload"]["itemIndex"], 1);
    assert!(doc4["payload"]["page"]
        .as_str()
        .unwrap()
        .starts_with("2 / 19 · 1/"));
    core.dispatch(Cmd::NoticeClear).unwrap();
    let doc5 = core.live_state_doc(5001);
    assert_eq!(doc5["payload"]["notice"], "");
    close(root);
}

#[test]
fn b3_display_view_is_slim_current_item_snapshot() {
    let (root, mut core) = temp_core("b3view");
    core.dispatch(Cmd::NavGoto {
        item: Some(16),
        page: Some(1),
    })
    .unwrap();
    let full = core.display_snapshot();
    let view = core.display_view();
    assert_eq!(full["plan"]["items"].as_array().unwrap().len(), 19);
    assert_eq!(view["plan"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(view["itemIndex"], 0);
    assert_eq!(view["pageIndex"], 1);
    assert_eq!(view["slim"], true);
    assert_eq!(
        view["plan"]["items"][0]["name"],
        full["plan"]["items"][16]["name"]
    );
    assert_eq!(view["seq"], core.display_snapshot()["seq"]);
    assert!(
        view.to_string().len() * 3 < full.to_string().len(),
        "view={} full={}",
        view.to_string().len(),
        full.to_string().len()
    );
    close(root);
}

#[test]
fn split_display_show_moves_projection_not_editor() {
    let (root, mut core) = temp_core("splitdisp");
    core.dispatch(Cmd::NavGoto {
        item: Some(16),
        page: Some(1),
    })
    .unwrap();
    let full = core.display_snapshot();
    let want_name = full["plan"]["items"][2]["name"].clone();
    core.dispatch(Cmd::DisplayShow {
        item: Some(2),
        page: Some(0),
    })
    .unwrap();
    let view = core.display_view();
    assert_eq!(view["plan"]["items"][0]["name"], want_name);
    assert_eq!(view["pageIndex"], 0);
    // 投影快照走独立光标；编辑光标完全不动
    let snap = core.display_snapshot();
    assert_eq!(snap["itemIndex"], 2);
    assert_eq!(snap["pageIndex"], 0);
    let st = core.state_summary();
    assert_eq!(st["itemIndex"], 16);
    assert_eq!(st["pageIndex"], 1);
    // 清空独立光标 → 投影回到跟随编辑页
    core.dispatch(Cmd::DisplayShow {
        item: None,
        page: None,
    })
    .unwrap();
    assert_eq!(core.display_view()["pageIndex"], 1);
    assert_eq!(
        core.display_view()["plan"]["items"][0]["name"],
        full["plan"]["items"][16]["name"]
    );
    close(root);
}

#[test]
fn t04_display_freeze_requires_open_and_pins_projection_only() {
    let (root, mut core) = temp_core("t04freeze");
    // 未打开投影时冻结应拒绝，不能把按钮状态弄脏
    assert!(core.dispatch(Cmd::DisplayFreeze { frozen: true }).is_err());
    assert_eq!(core.display_status()["frozen"], false);

    // 打开投影，编辑光标先停在第 2 项第 0 页
    core.dispatch(Cmd::Display {
        action: "fullscreen".into(),
        monitor: Some(1),
    })
    .unwrap();
    core.dispatch(Cmd::NavGoto {
        item: Some(2),
        page: Some(0),
    })
    .unwrap();
    let frozen_item = core.display_view()["plan"]["items"][0].clone();

    // 冻结投影当前页（第 2 项第 0 页）；控制台随后翻到歌曲第 16 项第 1 页并改字，投影输出不动
    core.dispatch(Cmd::DisplayFreeze { frozen: true }).unwrap();
    assert_eq!(core.display_status()["frozen"], true);
    core.dispatch(Cmd::NavGoto {
        item: Some(16),
        page: Some(1),
    })
    .unwrap();
    core.dispatch(Cmd::ItemSetText {
        index: 16,
        page: 1,
        text: "解冻前改的字".into(),
    })
    .unwrap();
    let view = core.display_view();
    assert_eq!(view["plan"]["items"][0]["name"], frozen_item["name"]);
    assert_eq!(view["pageIndex"], 0);
    // 后台编辑光标与预览快照照常跟随当前项（冻结只锁投影输出 display_view）
    assert_eq!(core.state_summary()["itemIndex"], 16);
    assert_eq!(core.display_snapshot()["itemIndex"], 16);
    assert_eq!(core.display_snapshot()["pageIndex"], 1);

    // 解冻立即追上当前最新项/页，并额外发一次 StageDoc 让投影窗刷新
    let evs = core.dispatch(Cmd::DisplayFreeze { frozen: false }).unwrap();
    assert!(evs.iter().any(|e| matches!(e, Event::DisplayStatus { .. })));
    assert!(evs.iter().any(|e| matches!(e, Event::StageDoc { .. })));
    let view = core.display_view();
    assert_eq!(core.display_status()["frozen"], false);
    assert_eq!(
        view["plan"]["items"][0]["name"],
        core.plan().item(16).unwrap().name()
    );
    assert_eq!(view["pageIndex"], 1);
    assert!(view["plan"]["items"][0]
        .to_string()
        .contains("解冻前改的字"));

    // 切屏独立光标优先：冻结后即使编辑光标再变也只锁切屏页；解冻回到 display_cursor()（切屏页仍在）
    core.dispatch(Cmd::DisplayShow {
        item: Some(2),
        page: Some(0),
    })
    .unwrap();
    core.dispatch(Cmd::DisplayFreeze { frozen: true }).unwrap();
    core.dispatch(Cmd::NavGoto {
        item: Some(0),
        page: Some(0),
    })
    .unwrap();
    assert_eq!(
        core.display_view()["plan"]["items"][0]["name"],
        core.plan().item(2).unwrap().name()
    );
    core.dispatch(Cmd::DisplayFreeze { frozen: false }).unwrap();
    assert_eq!(
        core.display_view()["plan"]["items"][0]["name"],
        core.plan().item(2).unwrap().name()
    );
    core.dispatch(Cmd::DisplayShow {
        item: None,
        page: None,
    })
    .unwrap();
    assert_eq!(
        core.display_view()["plan"]["items"][0]["name"],
        core.plan().item(0).unwrap().name()
    );

    // 冻结态只存在内存，display.json 不写入 frozen
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("data").join("display.json")).unwrap())
            .unwrap();
    assert!(disk.get("frozen").is_none());
    close(root);
}

#[test]
fn t04_display_freeze_resets_on_close_and_session_change() {
    let (root, mut core) = temp_core("t04reset");
    core.dispatch(Cmd::Display {
        action: "fullscreen".into(),
        monitor: None,
    })
    .unwrap();
    core.dispatch(Cmd::DisplayFreeze { frozen: true }).unwrap();
    assert_eq!(core.display_status()["frozen"], true);

    // 关闭投影 / toggle 关闭：冻结自动复位，再次打开投影不会死锁
    let evs = core
        .dispatch(Cmd::Display {
            action: "toggle".into(),
            monitor: None,
        })
        .unwrap();
    assert!(
        matches!(&evs[..], [Event::DisplayCmd { .. }, Event::DisplayStatus { status }] if status["frozen"] == false)
    );
    assert_eq!(core.display_status()["frozen"], false);
    assert_eq!(core.display_status()["open"], false);
    core.dispatch(Cmd::Display {
        action: "toggle".into(),
        monitor: None,
    })
    .unwrap();
    assert_eq!(core.display_status()["open"], true);
    assert_eq!(core.display_status()["frozen"], false);

    // 打开态下再次冻结，DisplayAck 报 open=false 也应清掉冻结
    core.dispatch(Cmd::DisplayFreeze { frozen: true }).unwrap();
    let st = core.display_ack(&json!({"open": false}));
    assert_eq!(st["frozen"], false);
    assert_eq!(core.display_status()["frozen"], false);

    // 打开投影并冻结，换场次/新建场次会复位冻结
    core.dispatch(Cmd::Display {
        action: "fullscreen".into(),
        monitor: None,
    })
    .unwrap();
    core.dispatch(Cmd::DisplayFreeze { frozen: true }).unwrap();
    assert_eq!(core.display_status()["frozen"], true);
    core.dispatch(Cmd::SessionNew {
        name: "T04 新场次".into(),
    })
    .unwrap();
    assert_eq!(core.display_status()["frozen"], false);
    close(root);
}

#[test]
fn b4_display_persist_ack_and_projection_lease() {
    let (root, mut core) = temp_core("b4disp");
    // 初始 display.json 缺省：关闭
    assert_eq!(core.display_status()["open"], false);
    // display.cmd fullscreen monitor=1 → DisplayCmd + DisplayStatus，并落盘 data/display.json
    let evs = core
        .dispatch(Cmd::Display {
            action: "fullscreen".into(),
            monitor: Some(1),
        })
        .unwrap();
    assert!(evs.iter().any(|e| matches!(e, Event::DisplayCmd { .. })));
    assert!(evs.iter().any(|e| matches!(e, Event::DisplayStatus { .. })));
    let st = core.display_status();
    assert_eq!(st["open"], true);
    assert_eq!(st["monitor"], 1);
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("data").join("display.json")).unwrap())
            .unwrap();
    assert_eq!(disk["on"], true);
    assert_eq!(disk["monitor"], 1);
    // DisplayAck 更新 acked_seq + 尺寸 + 实际 open/monitor
    let acked = core
        .display_ack(&json!({"seq": 7, "open": true, "monitor": 1, "width": 1920, "height": 1080}));
    assert_eq!(acked["acked_seq"], 7);
    assert_eq!(acked["width"], 1920);
    assert_eq!(acked["height"], 1080);
    // 关投影：状态落盘 open=false
    let evs = core
        .dispatch(Cmd::Display {
            action: "hide".into(),
            monitor: None,
        })
        .unwrap();
    assert!(evs
        .iter()
        .any(|e| matches!(e, Event::DisplayCmd { action, .. } if action == "hide")));
    assert_eq!(core.display_status()["open"], false);
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("data").join("display.json")).unwrap())
            .unwrap();
    assert_eq!(disk["on"], false);
    // 投影租约：空 owner 拒绝；phone acquire；console acquire 冲突 HC_PROJECTION_IN_USE；console takeover；原 owner release 非持有者
    assert_eq!(
        core.proj_lease_acquire("  ", 15000)["code"],
        "HC_PROJECTION_OWNER_REQUIRED"
    );
    let a = core.proj_lease_acquire("phone", 1000);
    assert_eq!(a["ok"], true);
    assert_eq!(a["lease"]["ttlMs"], 3000, "ttl 最小钳到 3000");
    let b = core.proj_lease_acquire("tablet", 15000);
    assert_eq!(b["ok"], false);
    assert_eq!(b["code"], "HC_PROJECTION_IN_USE");
    assert_eq!(b["holder"], "phone");
    let t = core.proj_lease_takeover("");
    assert_eq!(t["ok"], true);
    assert_eq!(t["holder"], "console");
    assert_eq!(t["prev"], "phone");
    let r = core.proj_lease_release("phone");
    assert_eq!(r["ok"], false);
    assert_eq!(r["code"], "HC_PROJECTION_NOT_OWNER");
    assert_eq!(core.proj_lease_release("console")["ok"], true);
    assert_eq!(core.proj_lease_snapshot()["owner"], "");
    close(root);
}

#[test]
fn page_blocks_set_syncs_item_lines_like_63() {
    let (root, mut core) = temp_core("blockslines");
    // fixture 第 0 项「示例教会」= 30 页逐页文本（lines 30 条 + pageTextBlocks 30 页）
    let item = 0usize;
    let lines0: Vec<String> = core
        .plan()
        .item(item)
        .unwrap()
        .get_array("lines")
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect();
    assert!(lines0.len() > 1);
    let blocks = json!([
        {"type":"text","text":"第一块","x":10,"y":10,"w":80,"fs":6},
        {"type":"img","src":"a.png","x":0,"y":0,"w":20,"h":20},
        {"type":"clock","x":6,"y":6,"w":34,"fs":5},
        {"type":"text","text":"第二块","x":10,"y":40,"w":80,"fs":5}
    ]);
    core.dispatch(Cmd::PageBlocksSet {
        item,
        page: 3,
        blocks: blocks.as_array().unwrap().clone(),
    })
    .unwrap();
    let it = core.plan().item(item).unwrap();
    let lines = it.get_array("lines").unwrap();
    assert_eq!(
        lines.len(),
        lines0.len(),
        "多页文本只改当前页那格，页数不变"
    );
    assert_eq!(
        lines[3].as_str().unwrap(),
        "第一块\n第二块",
        "只拼文字块，图片/组件不算"
    );
    assert_eq!(lines[2].as_str().unwrap(), lines0[2], "别的页 lines 不动");
    assert_eq!(
        it.get_array("pageTextBlocks").unwrap()[3]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    // 清空块（空数组）→ 不动 lines（回落默认排版时还有原文可显示）
    let before = lines[3].as_str().unwrap().to_string();
    core.dispatch(Cmd::PageBlocksSet {
        item,
        page: 3,
        blocks: Vec::new(),
    })
    .unwrap();
    let it = core.plan().item(item).unwrap();
    assert_eq!(it.get_array("lines").unwrap()[3].as_str().unwrap(), before);
    // 单页文本（lines 只有 1 条）：整表改为 [本页文字]，不会因多块把 lines 撑成多页
    let single = (0..core.plan().items.len())
        .find(|&i| {
            let it = core.plan().item(i).unwrap();
            it.kind() == hc_model::ItemKind::Text
                && it.get_array("lines").map(|a| a.len()) == Some(1)
        })
        .expect("fixture 应有单页文本项");
    let two = json!([
        {"type":"text","text":"示例晚堂","x":28,"y":3,"w":50,"fs":12},
        {"type":"text","text":"欢迎参加聚会","x":14,"y":26,"w":76,"fs":3.85}
    ]);
    core.dispatch(Cmd::PageBlocksSet {
        item: single,
        page: 0,
        blocks: two.as_array().unwrap().clone(),
    })
    .unwrap();
    let it = core.plan().item(single).unwrap();
    let lines = it.get_array("lines").unwrap();
    assert_eq!(
        lines.len(),
        1,
        "单页文本 lines 仍 1 条（join 成一段，不撑页数）"
    );
    assert_eq!(lines[0].as_str().unwrap(), "示例晚堂\n欢迎参加聚会");
    assert_eq!(it.page_count(), 1);
    close(root);
}

#[test]
fn new_item_and_set_tpl_inherit_template_bg_like_63() {
    let root = std::env::temp_dir().join(format!("hc-core-tplbg-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::write(root.join("assets/tpl-bg.jpg"), b"x").unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    // 模板背景改成确定存在的相对路径（assets/tpl-bg.jpg）
    let p = data.join("templates.json");
    let mut tj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let arr = match tj.get_mut("templates").and_then(|v| v.as_array_mut()) {
        Some(a) => a,
        None => tj.as_array_mut().unwrap(),
    };
    for t in arr {
        t["bg"] = json!("tpl-bg.jpg");
    }
    std::fs::write(&p, serde_json::to_vec(&tj).unwrap()).unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let mut core = AppCore::new(store).unwrap();
    // 新加歌（6.3 inheritLook）→ 自动继承默认模板 999 的背景
    core.dispatch(Cmd::ItemAddSong {
        name: "新歌".into(),
        lib: None,
        sections: vec![Section {
            label: String::new(),
            no: 1,
            lines: vec!["一句".into()],
            extra: Default::default(),
        }],
    })
    .unwrap();
    let song = core.cursor().0;
    let bg = |it: &hc_model::PlanItem| {
        it.get("bg")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(bg(core.plan().item(song).unwrap()), "tpl-bg.jpg");
    // 新加经文 → 同样继承 bible 999 模板背景
    core.dispatch(Cmd::ItemAddBible {
        name: "测试经文".into(),
        verses: vec![json!({"t": "起初，神创造天地。"})],
    })
    .unwrap();
    let bib = core.cursor().0;
    assert_eq!(bg(core.plan().item(bib).unwrap()), "tpl-bg.jpg");
    // 自定义过背景的节目（bgCustom）→ 套模板不覆盖 bg（6.3 applyTplToItem）
    core.dispatch(Cmd::ItemSetBg {
        index: song,
        bg: "my-own.jpg".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemSetTpl {
        index: song,
        tpl: "999".into(),
    })
    .unwrap();
    assert_eq!(bg(core.plan().item(song).unwrap()), "my-own.jpg");
    // 普通文本不是歌曲/经文：item.setTpl 明确报错，样式与背景都不动（不套模板也就拿不到模板背景）
    core.dispatch(Cmd::ItemAddText {
        name: "纯文字".into(),
        lines: vec!["文字".into()],
    })
    .unwrap();
    let txt = core.cursor().0;
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: txt,
            tpl: "999".into(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("不套用模板"), "{e}");
    let t = core.plan().item(txt).unwrap();
    assert_eq!(bg(t), "", "普通文本不套模板，也就不会拿到模板背景");
    assert!(t.tpl().is_none(), "普通文本不挂模板身份");
    close(root);
}

#[test]
fn state_summary_exposes_plan_music_list() {
    let root = std::env::temp_dir().join(format!("hc-core-ml-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    let p = data.join("plan.json");
    let mut pj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    pj["musicList"] = json!([
        {"order": 0, "title": "普世欢腾", "src": "D:/date/imports/x/1796647557306.mp3"},
        {"order": 1, "title": "287 有一件礼物", "src": "C:/a/b/c.mp3"}
    ]);
    std::fs::write(&p, serde_json::to_vec(&pj).unwrap()).unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let core = AppCore::new(store).unwrap();
    let ml = core.state_summary()["musicList"].clone();
    assert_eq!(ml.as_array().map(|a| a.len()), Some(2));
    assert_eq!(ml[0]["title"], "普世欢腾");
    close(root);
}

#[test]
fn item_set_tpl_syncs_page_text_blocks_like_63() {
    let (root, mut core) = temp_core("tpl_blocks");
    // 9「普世欢腾」= 旧版逐页导入：每页一块文字，屏幕上生效的是字块自己的 fs/font/lh/y……
    let idx = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "普世欢腾")
        .unwrap();
    let mk = |text: &str, fs: f64, font: &str, y: f64, lh: f64, color: &str| {
        json!({"type": "text", "text": text, "x": 3.0, "y": y, "w": 94.0, "fs": fs,
               "color": color, "align": "center", "lh": lh, "bold": false, "font": font})
    };
    core.dispatch(Cmd::PageBlocksSet {
        item: idx,
        page: 0,
        blocks: vec![mk("普世欢腾", 8.75, "syhtnormal", 3.44, 1.4, "#ff0000")],
    })
    .unwrap();
    core.dispatch(Cmd::PageBlocksSet {
        item: idx,
        page: 1,
        blocks: vec![mk(
            "普世欢腾 救主下降",
            6.67,
            "syhtnormal",
            1.01,
            1.3,
            "#00ff00",
        )],
    })
    .unwrap();

    core.dispatch(Cmd::ItemSetTpl {
        index: idx,
        tpl: "999".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let pages = it.get_array("pageTextBlocks").unwrap();
    let p0 = pages[0].as_array().unwrap()[0].as_object().unwrap().clone();
    let p1 = pages[1].as_array().unwrap()[0].as_object().unwrap().clone();
    let f = |o: &serde_json::Map<String, serde_json::Value>, k: &str| {
        o.get(k)
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(f64::NAN)
    };
    // 歌名页（首页写着歌名的那块）整块套模板 999 的 title 样式（fs 6.05 / posY 1.81 / lh 1.4）
    assert!(
        (f(&p0, "fs") - 6.05).abs() < 0.01,
        "歌名页字号要套标题样式: {p0:?}"
    );
    assert!((f(&p0, "y") - 1.81).abs() < 0.01, "歌名页位置要套标题样式");
    assert!((f(&p0, "lh") - 1.4).abs() < 0.01, "歌名页行距要套标题样式");
    assert_eq!(
        p0.get("font").and_then(|v| v.as_str()),
        Some("Microsoft YaHei")
    );
    assert_eq!(p0.get("color").and_then(|v| v.as_str()), Some("#ffffff"));
    assert_eq!(p0.get("bold").and_then(|v| v.as_bool()), Some(true));
    // 歌词页（正文）整块套模板 999 的 body 样式（fs 6.56 / posY 0 / lh 1.16 / 居中）
    assert!(
        (f(&p1, "fs") - 6.56).abs() < 0.01,
        "歌词页字号要套正文样式: {p1:?}"
    );
    assert!((f(&p1, "y") - 0.0).abs() < 0.01, "歌词页位置要套正文样式");
    assert!((f(&p1, "lh") - 1.16).abs() < 0.01, "歌词页行距要套正文样式");
    assert!((f(&p1, "x") - 0.0).abs() < 0.01);
    assert!((f(&p1, "w") - 100.0).abs() < 0.01);
    assert_eq!(
        p1.get("font").and_then(|v| v.as_str()),
        Some("Microsoft YaHei")
    );
    assert_eq!(p1.get("color").and_then(|v| v.as_str()), Some("#ffffff"));
    assert_eq!(p1.get("align").and_then(|v| v.as_str()), Some("center"));
    assert_eq!(p1.get("bold").and_then(|v| v.as_bool()), Some(true));
    close(root);
}

#[test]
fn new_song_generates_page_blocks_from_template_position() {
    let (root, mut core) = temp_core("new_song_tpl_blocks");
    let before = core.plan().item_count();
    core.dispatch(Cmd::ItemAddSong {
        name: "新歌位置测试".into(),
        lib: None,
        sections: vec![
            Section {
                label: String::new(),
                no: 1,
                lines: vec!["第一句".into(), "第二句".into()],
                extra: Default::default(),
            },
            Section {
                label: String::new(),
                no: 2,
                lines: vec!["副歌一句".into()],
                extra: Default::default(),
            },
        ],
    })
    .unwrap();
    let idx = before;
    let it = core.plan().item(idx).unwrap();
    let pb = it
        .get_array("pageTextBlocks")
        .expect("新歌必须生成 pageTextBlocks 才能真正按模板位置渲染");
    assert_eq!(pb.len(), 3, "cover + 2 段歌词");
    let p0 = pb[0].as_array().unwrap()[0].as_object().unwrap();
    let f = |o: &serde_json::Map<String, serde_json::Value>, k: &str| {
        o.get(k)
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(f64::NAN)
    };
    // 夹具模板 999 的 title：posX 0 / posY 1.81 / fs 6.05 / lh 1.4
    assert_eq!(p0.get("role").and_then(|v| v.as_str()), Some("title"));
    assert_eq!(
        p0.get("text").and_then(|v| v.as_str()),
        Some("新歌位置测试")
    );
    assert!(
        (f(p0, "x") - 0.0).abs() < 0.01,
        "歌名页 x 要继承 title posX"
    );
    assert!(
        (f(p0, "y") - 1.81).abs() < 0.01,
        "歌名页 y 要继承 title posY"
    );
    assert!((f(p0, "w") - 100.0).abs() < 0.01);
    assert!((f(p0, "fs") - 6.05).abs() < 0.01);
    // 夹具模板 999 的 body：posX 0 / posY 0 / fs 6.56 / lh 1.16
    let p1 = pb[1].as_array().unwrap()[0].as_object().unwrap();
    assert_eq!(p1.get("role").and_then(|v| v.as_str()), Some("body"));
    assert_eq!(
        p1.get("text").and_then(|v| v.as_str()),
        Some("第一句\n第二句")
    );
    assert!((f(p1, "x") - 0.0).abs() < 0.01, "歌词页 x 要继承 body posX");
    assert!((f(p1, "y") - 0.0).abs() < 0.01, "歌词页 y 要继承 body posY");
    assert!((f(p1, "w") - 100.0).abs() < 0.01);
    assert!((f(p1, "fs") - 6.56).abs() < 0.01, "歌词页字号也要跟模板");
    assert!((f(p1, "lh") - 1.16).abs() < 0.01);
    assert_eq!(
        p1.get("font").and_then(|v| v.as_str()),
        Some("Microsoft YaHei")
    );
    assert_eq!(p1.get("align").and_then(|v| v.as_str()), Some("center"));
    assert_eq!(p1.get("bold").and_then(|v| v.as_bool()), Some(true));
    let p2 = pb[2].as_array().unwrap()[0].as_object().unwrap();
    assert_eq!(p2.get("text").and_then(|v| v.as_str()), Some("副歌一句"));
    // 实际渲染来源 page_content 必须走非空字块，而不是贴底默认歌词排版。
    let pc = hc_model::page_content(core.plan(), idx, 1).unwrap();
    assert_eq!(pc.blocks.len(), 1);
    assert!((pc.blocks[0].x() - 0.0).abs() < 0.01);
    assert!((pc.blocks[0].y() - 0.0).abs() < 0.01);
    assert!(pc.lines.is_empty(), "有显式字块时不能再叠默认 lines");
    close(root);
}

#[test]
fn item_set_tpl_skips_multi_text_block_pages_like_63() {
    let (root, mut core) = temp_core("tpl_blocks_multi");
    // 6.3 syncPageTextBlocks：一页里有两块以上非空文字的，是旧版逐页导入的绝对版式（一块一个位置），
    // 模板只有一个「正文 posY」；同步下去会把所有块压到同一行 → 投影上叠成一团。这种页要整页绕开。
    let idx = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "普世欢腾")
        .unwrap();
    core.dispatch(Cmd::PageBlocksSet {
        item: idx,
        page: 1,
        blocks: vec![
            json!({"type":"text","text":"祷 告","x":20,"y":10,"w":60,"fs":8.5,"color":"#F7D488","align":"center","lh":1.2,"bold":false,"font":"syhtnormal"}),
            json!({"type":"text","text":"把 一 切 交 托 给 神","x":15,"y":86,"w":70,"fs":2.6,"color":"#F2E2C4","align":"center","lh":1.2,"bold":false,"font":"syhtnormal"}),
        ],
    })
    .unwrap();
    let pages_before = core
        .plan()
        .item(idx)
        .unwrap()
        .get_array("pageTextBlocks")
        .unwrap()
        .clone();
    core.dispatch(Cmd::ItemSetTpl {
        index: idx,
        tpl: "999".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let pages = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(
        pages[1], pages_before[1],
        "一页两块以上文字的旧版版式页要整页绕开（字号/位置/字体都不动），不能把两块压到同一位置"
    );
    assert_ne!(
        pages[0], pages_before[0],
        "单块页（歌名页）仍要跟着模板更新"
    );
    // 模板样式本身照样写进 item.style / titleStyle
    let body_lh = it
        .get("style")
        .and_then(|s| s.get("lineHeight"))
        .and_then(|v| v.as_f64())
        .unwrap_or(f64::NAN);
    assert!(
        (body_lh - 1.16).abs() < 0.01,
        "正文样式仍按模板写: {body_lh}"
    );
    close(root);
}

#[test]
fn item_set_tpl_paints_free_layout_blocks_like_63() {
    // 自由排版歌曲（layout=free + blocks=[title, body]，没有逐页字块）：套/更新模板时
    // 字号、位置、行距、颜色、阴影、粗体、字体都要同步进 blocks，不能只换字体。
    let root = std::env::temp_dir().join(format!("hc-core-freeblk-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    let p = data.join("plan.json");
    let mut pj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let items = pj.get_mut("items").and_then(|v| v.as_array_mut()).unwrap();
    let poem = items
        .iter_mut()
        .find(|it| it.get("type").and_then(|v| v.as_str()) == Some("poem"))
        .expect("fixture 应有 poem");
    poem["layout"] = json!("free");
    poem["blocks"] = json!([
        {"type":"text","role":"title","text":poem["name"],"x":2.0,"y":4.0,"w":96.0,"fs":9.5,"color":"#ff0000","align":"left","lh":1.9,"bold":false,"font":"syhtnormal","shadow":0},
        {"type":"text","role":"body","text":"第一句\n第二句","x":3.0,"y":30.0,"w":94.0,"fs":3.5,"color":"#00ff00","align":"right","lh":2.2,"bold":false,"font":"syhtnormal","shadow":0}
    ]);
    let poem_idx = items
        .iter()
        .position(|it| it.get("type").and_then(|v| v.as_str()) == Some("poem"))
        .unwrap();
    std::fs::write(&p, serde_json::to_vec(&pj).unwrap()).unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let mut core = AppCore::new(store).unwrap();
    core.dispatch(Cmd::ItemSetTpl {
        index: poem_idx,
        tpl: "999".into(),
    })
    .unwrap();
    let it = core.plan().item(poem_idx).unwrap();
    let blk = it.get_array("blocks").unwrap();
    let t = blk[0].as_object().unwrap();
    let b = blk[1].as_object().unwrap();
    let f = |o: &serde_json::Map<String, serde_json::Value>, k: &str| {
        o.get(k)
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(f64::NAN)
    };
    // 夹具模板 999：title fs 6.05 / posY 1.81 / color #ffffff / bold true / shadow 85
    assert!((f(t, "fs") - 6.05).abs() < 0.01, "标题块字号: {t:?}");
    assert!((f(t, "y") - 1.81).abs() < 0.01, "标题块位置: {t:?}");
    assert_eq!(t.get("color").and_then(|v| v.as_str()), Some("#ffffff"));
    assert_eq!(
        t.get("font").and_then(|v| v.as_str()),
        Some("Microsoft YaHei")
    );
    assert_eq!(t.get("bold").and_then(|v| v.as_bool()), Some(true));
    // 夹具模板 999 的 shadow = 0：块的旧值（0）之外用模板值覆盖（6.3 keepFixed 同口径）
    assert!(
        (f(t, "shadow") - 0.0).abs() < 0.01,
        "标题块阴影跟模板: {t:?}"
    );
    // 正文块：fs 6.56 / posY 0 / lh 1.16 / color #ffffff / bold true / shadow 85
    assert!((f(b, "fs") - 6.56).abs() < 0.01, "正文块字号: {b:?}");
    assert!((f(b, "y") - 0.0).abs() < 0.01, "正文块位置: {b:?}");
    assert!((f(b, "lh") - 1.16).abs() < 0.01, "正文块行距: {b:?}");
    assert_eq!(b.get("color").and_then(|v| v.as_str()), Some("#ffffff"));
    assert_eq!(
        b.get("font").and_then(|v| v.as_str()),
        Some("Microsoft YaHei")
    );
    assert_eq!(b.get("bold").and_then(|v| v.as_bool()), Some(true));
    assert!(
        (f(b, "shadow") - 0.0).abs() < 0.01,
        "正文块阴影跟模板: {b:?}"
    );
    // 自由排版的块坐标由用户自己摆：x / w 不能被模板抹平
    assert!((f(t, "x") - 2.0).abs() < 0.01, "自由排版 x 保留: {t:?}");
    assert!((f(b, "x") - 3.0).abs() < 0.01, "自由排版 x 保留: {b:?}");
    close(root);
}

#[test]
fn tpl_save_matches_by_id_not_name_across_kinds() {
    let (root, mut core) = temp_core("tpl_save_kind");
    let mut bt = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "bible")
        .unwrap()
        .clone();
    if let Some(zh) = bt.langs.get_mut("zh") {
        zh.body.fs = serde_json::Number::from_f64(5.5);
    }
    core.dispatch(Cmd::TplSave { template: bt }).unwrap();
    let song = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "song")
        .unwrap();
    let song_fs = song
        .langs
        .get("zh")
        .unwrap()
        .body
        .fs
        .as_ref()
        .and_then(|n| n.as_f64());
    assert_eq!(
        song_fs,
        Some(6.56),
        "保存经文 999 不能把歌曲 999 一起覆盖（同名不同 kind）"
    );
    let bible = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "bible")
        .unwrap();
    let bible_fs = bible
        .langs
        .get("zh")
        .unwrap()
        .body
        .fs
        .as_ref()
        .and_then(|n| n.as_f64());
    assert_eq!(bible_fs, Some(5.5));
    close(root);
}

#[test]
fn tpl_save_reapplies_to_attached_items_immediately() {
    let (root, mut core) = temp_core("tpl_save_apply");
    let idx_of = |core: &AppCore, name: &str| {
        (0..core.plan().item_count())
            .find(|&i| core.plan().item(i).unwrap().name() == name)
            .unwrap_or_else(|| panic!("fixture 缺节目 {name}"))
    };
    let a = idx_of(&core, "普世欢腾");
    let b = idx_of(&core, "齐来崇拜歌");
    // 普通文本（非歌曲类别）作对照：tpl.save 只回套同 kind 且已挂该模板的节目
    let c = idx_of(&core, "散会结束");
    for i in [a, b] {
        core.dispatch(Cmd::ItemSetTpl {
            index: i,
            tpl: "999".into(),
        })
        .unwrap();
    }
    let before_c = core
        .plan()
        .item(c)
        .unwrap()
        .get_array("pageTextBlocks")
        .unwrap()[1]
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()
        .clone();

    // 模拟用户改好当前页后点「更新模板」：模板 999（song）的标题/正文改成新值
    let mut t = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "song")
        .unwrap()
        .clone();
    {
        let zh = t.langs.get_mut("zh").unwrap();
        zh.title.fs = serde_json::Number::from_f64(7.25);
        zh.title.pos_y = serde_json::Number::from_f64(3.5);
        zh.title.font = Some("KaiTi".into());
        zh.body.fs = serde_json::Number::from_f64(9.5);
        zh.body.pos_y = serde_json::Number::from_f64(22.0);
        zh.body.line_height = serde_json::Number::from_f64(1.8);
        zh.body.font = Some("KaiTi".into());
        zh.body.align = Some("left".into());
    }
    let ev = core.dispatch(Cmd::TplSave { template: t }).unwrap();
    assert!(
        ev.iter().any(|e| matches!(e, Event::TemplatesChanged)),
        "tpl.save 仍要发 TemplatesChanged"
    );
    assert!(
        ev.iter().any(|e| matches!(e, Event::PlanChanged { .. })),
        "tpl.save 回套后要发 PlanChanged，预览/缩略图才会刷新：{ev:?}"
    );

    for i in [a, b] {
        let it = core.plan().item(i).unwrap();
        let pages = it.get_array("pageTextBlocks").unwrap();
        let p0 = pages[0].as_array().unwrap()[0].as_object().unwrap();
        let p1 = pages[1].as_array().unwrap()[0].as_object().unwrap();
        let num = |o: &serde_json::Map<String, serde_json::Value>, k: &str| {
            o.get(k)
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(f64::NAN)
        };
        assert!(
            (num(p0, "fs") - 7.25).abs() < 0.01,
            "歌名页字号要跟着更新: {p0:?}"
        );
        assert!(
            (num(p0, "y") - 3.5).abs() < 0.01,
            "歌名页位置要跟着更新: {p0:?}"
        );
        assert_eq!(p0.get("font").and_then(|v| v.as_str()), Some("KaiTi"));
        assert!(
            (num(p1, "fs") - 9.5).abs() < 0.01,
            "歌词页字号要跟着更新: {p1:?}"
        );
        assert!(
            (num(p1, "y") - 22.0).abs() < 0.01,
            "歌词页位置要跟着更新: {p1:?}"
        );
        assert!(
            (num(p1, "lh") - 1.8).abs() < 0.01,
            "歌词页行距要跟着更新: {p1:?}"
        );
        assert_eq!(p1.get("font").and_then(|v| v.as_str()), Some("KaiTi"));
        assert_eq!(p1.get("align").and_then(|v| v.as_str()), Some("left"));
        // 模板直接写在 item.style 上的值也要是新的
        let body_fs = it
            .get("style")
            .and_then(|s| s.get("fs"))
            .and_then(|v| v.as_f64());
        assert_eq!(body_fs, Some(9.5));
    }
    // 没挂这套模板的节目不能被殃及
    let after_c = core
        .plan()
        .item(c)
        .unwrap()
        .get_array("pageTextBlocks")
        .unwrap()[1]
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(
        serde_json::Value::Object(before_c),
        serde_json::Value::Object(after_c.clone()),
        "未挂 999 的节目不应被 tpl.save 改动"
    );
    close(root);
}

#[test]
fn tpl_save_reapplies_to_bible_items_immediately() {
    let (root, mut core) = temp_core("tpl_save_bible");
    core.dispatch(Cmd::ItemAddBible {
        name: "测试经文".into(),
        verses: vec![json!({"ch":1,"v":1,"t":"起初，神创造天地。"})],
    })
    .unwrap();
    let idx = core.cursor().0;
    core.dispatch(Cmd::ItemSetTpl {
        index: idx,
        tpl: "999".into(),
    })
    .unwrap();
    let st_fs = |core: &AppCore, field: &str| {
        core.plan()
            .item(idx)
            .unwrap()
            .get(field)
            .and_then(|s| s.get("fs"))
            .and_then(|v| v.as_f64())
    };
    assert_eq!(
        st_fs(&core, "style"),
        Some(4.2),
        "先套上经文模板 999（body fs 4.2）"
    );
    assert_eq!(st_fs(&core, "titleStyle"), Some(4.2));

    let mut t = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "bible")
        .unwrap()
        .clone();
    {
        let zh = t.langs.get_mut("zh").unwrap();
        zh.title.fs = serde_json::Number::from_f64(4.8);
        zh.title.pos_y = serde_json::Number::from_f64(1.5);
        zh.body.fs = serde_json::Number::from_f64(5.5);
        zh.body.pos_y = serde_json::Number::from_f64(12.5);
        zh.body.line_height = serde_json::Number::from_f64(1.35);
        zh.body.font = Some("KaiTi".into());
        zh.title.font = Some("KaiTi".into());
    }
    let ev = core.dispatch(Cmd::TplSave { template: t }).unwrap();
    assert!(ev.iter().any(|e| matches!(e, Event::TemplatesChanged)));
    assert!(
        ev.iter().any(|e| matches!(e, Event::PlanChanged { .. })),
        "更新经文模板后要立刻回套经文稿件并发 PlanChanged：{ev:?}"
    );
    let it = core.plan().item(idx).unwrap();
    let num = |field: &str, key: &str| {
        it.get(field)
            .and_then(|s| s.get(key))
            .and_then(|v| v.as_f64())
    };
    assert_eq!(
        num("style", "fs"),
        Some(5.5),
        "经文正文 fs 要立刻跟着模板变"
    );
    assert_eq!(num("style", "posY"), Some(12.5));
    assert_eq!(num("style", "lineHeight"), Some(1.35));
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("font"))
            .and_then(|v| v.as_str()),
        Some("KaiTi")
    );
    assert_eq!(
        num("titleStyle", "fs"),
        Some(4.8),
        "经文标题 fs 要立刻跟着模板变"
    );
    assert_eq!(num("titleStyle", "posY"), Some(1.5));
    // 歌曲模板不能被经文 tpl.save 连带改了
    let song_fs = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "song")
        .unwrap()
        .langs
        .get("zh")
        .unwrap()
        .body
        .fs
        .as_ref()
        .and_then(|n| n.as_f64());
    assert_eq!(song_fs, Some(6.56));
    close(root);
}

#[test]
fn bible_face_template_creates_free_blocks_and_never_touches_song_template() {
    let (root, mut core) = temp_core("bible_face_blocks");
    // 新加经文：自动套默认经文模板 999（夹具里带 face 整页字块）
    core.dispatch(Cmd::ItemAddBible {
        name: "创世记 1".into(),
        verses: vec![
            json!({"ch":1,"v":1,"t":"起初，神创造天地。"}),
            json!({"ch":1,"v":2,"t":"地是空虚混沌，深渊上面一片黑暗。"}),
        ],
    })
    .unwrap();
    let bi = core.cursor().0;
    let num =
        |o: &serde_json::Value, k: &str| o.get(k).and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
    {
        let it = core.plan().item(bi).unwrap();
        assert_eq!(
            it.get_str("layout"),
            Some("free"),
            "经文套 face 模板必须变成自由排版"
        );
        assert_eq!(it.get("tplLayout").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(it.get("tplEdited").and_then(|v| v.as_bool()), Some(false));
        let blocks = it.get_array("blocks").expect("经文必须生成整页字块 blocks");
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            blocks[0].get("role").and_then(|v| v.as_str()),
            Some("title")
        );
        assert_eq!(
            blocks[0].get("text").and_then(|v| v.as_str()),
            Some("创世记 1")
        );
        assert_eq!(blocks[1].get("role").and_then(|v| v.as_str()), Some("body"));
        assert_eq!(
            blocks[1].get("text").and_then(|v| v.as_str()),
            Some("起初，神创造天地。")
        );
        // 与 6.3 经文模板 face 字块同值：title x1.43 y1.28 w95 fs4.2；body x1.43 y11.54 w98.57 h85.44 fs4.2 lh1.2
        assert!((num(&blocks[0], "x") - 1.43).abs() < 0.01);
        assert!((num(&blocks[0], "y") - 1.28).abs() < 0.01);
        assert!((num(&blocks[0], "fs") - 4.2).abs() < 0.01);
        assert!((num(&blocks[1], "x") - 1.43).abs() < 0.01);
        assert!((num(&blocks[1], "y") - 11.54).abs() < 0.01);
        assert!((num(&blocks[1], "w") - 98.57).abs() < 0.01);
        assert!((num(&blocks[1], "h") - 85.44).abs() < 0.01);
        assert!((num(&blocks[1], "fs") - 4.2).abs() < 0.01);
        assert!((num(&blocks[1], "lh") - 1.2).abs() < 0.01);
        assert_eq!(
            blocks[1].get("font").and_then(|v| v.as_str()),
            Some("Microsoft YaHei")
        );
        // style/titleStyle 也按模板写、scale=1（6.3 face 分支同口径）
        assert_eq!(
            it.get("style")
                .and_then(|s| s.get("fs"))
                .and_then(|v| v.as_f64()),
            Some(4.2)
        );
        assert_eq!(
            it.get("style")
                .and_then(|s| s.get("scale"))
                .and_then(|v| v.as_f64()),
            Some(1.0)
        );
    }
    // 渲染来源：page_content 走字块（标题=经卷名、正文=该页经文），不再走 lines 兜底
    let pc = hc_model::page_content(core.plan(), bi, 0).unwrap();
    assert_eq!(pc.blocks.len(), 2);
    assert_eq!(
        pc.blocks[0].get("text").and_then(|v| v.as_str()),
        Some("创世记 1")
    );
    let body = pc.blocks[1].get("text").and_then(|v| v.as_str()).unwrap();
    assert!(
        body.starts_with('¹') && body.contains("起初，神创造天地。"),
        "{body}"
    );
    assert!(
        body.contains("²") && body.contains("地是空虚混沌"),
        "{body}"
    );

    // 再加一首歌：歌曲模板 999 没有 face，歌曲路径必须保持原样（pageTextBlocks，不生成 layout/blocks）
    core.dispatch(Cmd::ItemAddSong {
        name: "测试歌曲".into(),
        lib: None,
        sections: vec![Section {
            label: String::new(),
            no: 1,
            lines: vec!["第一句".into()],
            extra: Default::default(),
        }],
    })
    .unwrap();
    let si = core.cursor().0;
    let song_before = core.plan().item(si).unwrap().clone();
    assert!(
        song_before.get("layout").is_none(),
        "歌曲不应变成经文那套 layout=free 整页字块"
    );
    assert!(
        song_before.get("blocks").is_none(),
        "歌曲没有整页 blocks，仍是逐页 pageTextBlocks"
    );
    assert_eq!(
        song_before.get_array("pageTextBlocks").map(|a| a.len()),
        Some(2)
    );
    let song_tpl_before = core
        .templates()
        .iter()
        .find(|t| t.kind == "song")
        .unwrap()
        .clone();
    assert!(
        song_tpl_before.extra.get("face").is_none(),
        "歌曲模板不带 face"
    );

    // 更新经文模板：改标题/正文字号位置 → 经文 blocks 立刻跟着变；歌曲节目和歌曲模板一个字不动
    let mut t = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "bible")
        .unwrap()
        .clone();
    {
        let zh = t.langs.get_mut("zh").unwrap();
        zh.title.fs = serde_json::Number::from_f64(4.8);
        zh.title.pos_y = serde_json::Number::from_f64(1.5);
        zh.body.fs = serde_json::Number::from_f64(5.5);
        zh.body.pos_y = serde_json::Number::from_f64(12.5);
        zh.body.line_height = serde_json::Number::from_f64(1.35);
        zh.body.font = Some("KaiTi".into());
        zh.title.font = Some("KaiTi".into());
    }
    core.dispatch(Cmd::TplSave { template: t }).unwrap();
    let it = core.plan().item(bi).unwrap();
    let blocks = it.get_array("blocks").unwrap();
    assert!(
        (num(&blocks[0], "fs") - 4.8).abs() < 0.01,
        "经文标题块字号跟模板"
    );
    assert!((num(&blocks[0], "y") - 1.5).abs() < 0.01);
    assert!(
        (num(&blocks[1], "fs") - 5.5).abs() < 0.01,
        "经文正文块字号跟模板"
    );
    assert!((num(&blocks[1], "y") - 12.5).abs() < 0.01);
    assert!((num(&blocks[1], "lh") - 1.35).abs() < 0.01);
    assert_eq!(
        blocks[1].get("font").and_then(|v| v.as_str()),
        Some("KaiTi")
    );
    let song_after = core.plan().item(si).unwrap().clone();
    assert_eq!(song_after, song_before, "更新经文模板不能动歌曲节目");
    let song_tpl_after = core
        .templates()
        .iter()
        .find(|t| t.kind == "song")
        .unwrap()
        .clone();
    assert_eq!(
        song_tpl_after, song_tpl_before,
        "更新经文模板不能动歌曲模板"
    );
    // 经文模板自己的 face 也同步了新样式（否则下次套用又按旧值画）
    let saved = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "bible")
        .unwrap();
    let fb = saved
        .extra
        .get("face")
        .and_then(|f| f.get("blocks"))
        .and_then(|b| b.as_array())
        .unwrap();
    assert!((num(&fb[1], "fs") - 5.5).abs() < 0.01);
    assert!((num(&fb[1], "y") - 12.5).abs() < 0.01);
    close(root);
}

#[test]
fn legacy_bible_without_blocks_gets_face_blocks_on_load() {
    let (root, mut core) = temp_core("bible_face_normalize");
    core.dispatch(Cmd::ItemAddBible {
        name: "旧经文".into(),
        verses: vec![
            json!({"ch":1,"v":1,"t":"起初，神创造天地。"}),
            json!({"ch":1,"v":2,"t":"地是空虚混沌。"}),
        ],
    })
    .unwrap();
    let bi = core.cursor().0;
    // 模拟豆包修之前落盘的旧经文：只有 style/titleStyle/verses，没有 layout / blocks / tplLayout
    let mut plan = core.snapshot().plan.clone();
    {
        let it = &mut plan.items[bi];
        for k in ["layout", "blocks", "tplLayout", "tplEdited", "tplCustom"] {
            it.remove(k);
        }
    }
    drop(core);
    std::fs::write(
        root.join("data/plan.json"),
        serde_json::to_vec(&plan).unwrap(),
    )
    .unwrap();
    let paths = Paths::load(&root).unwrap();
    let store = Store::open(paths).unwrap();
    let core2 = AppCore::new(store).unwrap();
    let it = core2.plan().item(bi).unwrap();
    assert_eq!(
        it.get_str("layout"),
        Some("free"),
        "旧经文载入时补出 face 自由排版"
    );
    assert_eq!(it.get("tplLayout").and_then(|v| v.as_bool()), Some(true));
    let blocks = it.get_array("blocks").expect("旧经文载入时补出 blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(
        blocks[0].get("text").and_then(|v| v.as_str()),
        Some("旧经文")
    );
    assert_eq!(
        blocks[1].get("text").and_then(|v| v.as_str()),
        Some("起初，神创造天地。")
    );
    let pc = hc_model::page_content(core2.plan(), bi, 0).unwrap();
    assert_eq!(pc.blocks.len(), 2, "补完后渲染走字块");
    close(root);
}

#[test]
fn new_bible_follows_tpl_save_without_manual_set_tpl() {
    let (root, mut core) = temp_core("new_bible_follows_tpl");
    core.dispatch(Cmd::ItemAddBible {
        name: "新经文".into(),
        verses: vec![json!({"ch":1,"v":1,"t":"起初，神创造天地。"})],
    })
    .unwrap();
    let idx = core.cursor().0;
    {
        let it = core.plan().item(idx).unwrap();
        assert_eq!(it.tpl(), Some("999"), "新经文自动套默认 bible 模板");
        assert_eq!(
            it.get("tplId").and_then(|v| v.as_i64()),
            Some(1797337665299),
            "新经文 tplId 指向 bible 模板"
        );
    }
    // 更新经文模板：不显式 item.setTpl，新经文也要立刻跟着变
    let mut t = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "bible")
        .unwrap()
        .clone();
    {
        let zh = t.langs.get_mut("zh").unwrap();
        zh.body.fs = serde_json::Number::from_f64(6.15);
        zh.body.color = Some("#00ff66".into());
    }
    core.dispatch(Cmd::TplSave { template: t }).unwrap();
    let it = core.plan().item(idx).unwrap();
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("fs"))
            .and_then(|v| v.as_f64()),
        Some(6.15),
        "更新经文模板后新经文正文 fs 立刻跟着变"
    );
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("color"))
            .and_then(|v| v.as_str()),
        Some("#00ff66")
    );
    // 歌曲模板没被动过
    let song_fs = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "song")
        .unwrap()
        .langs
        .get("zh")
        .unwrap()
        .body
        .fs
        .as_ref()
        .and_then(|n| n.as_f64());
    assert_eq!(song_fs, Some(6.56));
    close(root);
}

#[test]
fn new_song_inherits_default_template_not_fixed() {
    let (root, mut core) = temp_core("new_default_tpl");
    let mut t = core
        .templates()
        .iter()
        .find(|t| t.kind == "song")
        .unwrap()
        .clone();
    t.id = 987654321;
    t.name = "自定义歌模板".into();
    t.fixed = Some(false);
    t.custom = Some(true);
    if let Some(zh) = t.langs.get_mut("zh") {
        zh.body.fs = serde_json::Number::from_f64(7.25);
    }
    core.dispatch(Cmd::TplSave { template: t }).unwrap();
    core.dispatch(Cmd::TplDefault {
        kind: "song".into(),
        name: "自定义歌模板".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemAddSong {
        name: "新歌".into(),
        lib: None,
        sections: vec![Section {
            label: String::new(),
            no: 1,
            lines: vec!["第一句".into()],
            extra: Default::default(),
        }],
    })
    .unwrap();
    let idx = core.cursor().0;
    let it = core.plan().item(idx).unwrap();
    assert_eq!(
        fs_of(it),
        7.25,
        "新歌样式要跟 settings.defaultTpl[song]（自定义歌模板），不能永远是固定模板 999"
    );
    assert_eq!(
        it.tpl(),
        Some("自定义歌模板"),
        "新歌要套上 settings.defaultTpl[song] 那套模板的身份"
    );
    close(root);
}

#[test]
fn item_set_text_syncs_song_page_blocks() {
    let (root, mut core) = temp_core("settext_songblocks");
    // 9「普世欢腾」= 旧版逐页导入的歌曲文本：每页 1 个文字块，屏幕只画 pageTextBlocks。
    let idx = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "普世欢腾")
        .unwrap();
    let other_before = core
        .plan()
        .item(idx)
        .unwrap()
        .get_array("pageTextBlocks")
        .unwrap()[2]
        .clone();
    core.dispatch(Cmd::ItemSetText {
        index: idx,
        page: 1,
        text: "改后第一行\n改后第二行".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    assert_eq!(it.get_array("lines").unwrap()[1], "改后第一行\n改后第二行");
    let pages = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(
        pages[1][0]["text"], "改后第一行\n改后第二行",
        "改歌词必须同步进该页字块，否则屏幕仍是旧字"
    );
    // 样式字段不能被改字冲掉
    assert_eq!(pages[1][0]["font"], "Microsoft YaHei");
    assert!(pages[1][0]["fs"].as_f64().unwrap_or(0.0) > 0.0);
    assert_eq!(pages[2], other_before, "其它页的字块不受影响");
    let pc = hc_model::page_content(core.plan(), idx, 1).unwrap();
    assert_eq!(pc.blocks.len(), 1);
    assert!(pc.lines.is_empty(), "该页仍按字块渲染，不再叠默认 lines");
    close(root);
}

#[test]
fn item_set_text_syncs_multi_block_pages_by_original_line_spans() {
    let (root, mut core) = temp_core("settext_multiblock");
    let idx = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "普世欢腾")
        .unwrap();
    // 旧版逐页导入的多文字块页：两块各有各的位置，lines[1] 是两块文字按块顺序拼出来的两行
    core.dispatch(Cmd::PageBlocksSet {
        item: idx,
        page: 1,
        blocks: vec![
            json!({"type":"text","text":"祷 告","x":20,"y":10,"w":60,"fs":8.5,"color":"#F7D488","align":"center","lh":1.2,"bold":false,"font":"syhtnormal"}),
            json!({"type":"text","text":"把 一 切 交 托 给 神","x":15,"y":86,"w":70,"fs":2.6,"color":"#F2E2C4","align":"center","lh":1.2,"bold":false,"font":"syhtnormal"}),
        ],
    })
    .unwrap();
    assert_eq!(
        core.plan().item(idx).unwrap().get_array("lines").unwrap()[1],
        "祷 告\n把 一 切 交 托 给 神",
        "PageBlocksSet 把两块文字按块顺序拼成 lines"
    );
    core.dispatch(Cmd::ItemSetText {
        index: idx,
        page: 1,
        text: "祷 告\n把一切交托给神\n新增的一行".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let blk = it.get_array("pageTextBlocks").unwrap()[1]
        .as_array()
        .unwrap();
    assert_eq!(blk[0]["text"], "祷 告", "第一块只拿第一行，样式位置不变");
    assert_eq!(
        blk[1]["text"], "把一切交托给神\n新增的一行",
        "第二块拿后面的行（多出来的行归最后一块，不丢字）"
    );
    assert_eq!(blk[0]["x"], 20.0);
    assert_eq!(blk[1]["y"], 86.0);
    assert_eq!(
        it.get_array("lines").unwrap()[1],
        "祷 告\n把一切交托给神\n新增的一行"
    );
    close(root);
}

#[test]
fn item_rename_syncs_title_page_block() {
    let (root, mut core) = temp_core("rename_title_block");
    let idx = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "普世欢腾")
        .unwrap();
    core.dispatch(Cmd::ItemRename {
        index: idx,
        name: "普世欢腾（新）".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    assert_eq!(it.name(), "普世欢腾（新）");
    assert_eq!(
        it.get_array("pageTextBlocks").unwrap()[0][0]["text"],
        "普世欢腾（新）",
        "歌名页字块写的是歌名：改名要一起换，否则封面仍画旧歌名"
    );
    assert_eq!(
        it.get_array("pageTextBlocks").unwrap()[1][0]["text"],
        "普世欢腾 救主下降\n大地接他君王 惟愿众心预备地方",
        "歌词页不动"
    );
    close(root);
}

#[test]
fn startup_backfills_video_poster_thumbs_from_registry() {
    // 旧节目缺少 bgThumb / pageBgThumbs（或视频节目带着导入时留下的黑图）：启动时按背景库登记表补齐，
    // 缩略图不再只剩一块黑。视频节目用自己的视频 src 的封面。
    let root = std::env::temp_dir().join(format!("hc-core-bgthumb-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    std::fs::write(
        data.join("backgrounds-registry.json"),
        serde_json::to_vec(&json!({
            "version": 1,
            "items": [
                // 登记在别的目录（背景库 D:/date/video），节目 bg 写的是导入目录 D:/date/imports/…
                {"name": "vbg.mp4", "file": "D:/date/video/vbg.mp4", "thumb": "D:/date/thumbs/bg-vbg.jpg"},
                {"name": "vsrc.mp4", "file": "D:/date/imports/vsrc.mp4", "thumb": "D:/date/thumbs/bg-vsrc.jpg"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let p = data.join("plan.json");
    let mut pj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let items = pj.get_mut("items").and_then(|v| v.as_array_mut()).unwrap();
    let poem_idx = items
        .iter()
        .position(|it| it.get("type").and_then(|v| v.as_str()) == Some("poem"))
        .unwrap();
    items[poem_idx]["bg"] = json!("D:/date/imports/old/vbg.mp4");
    items[poem_idx]["bgThumb"] = json!("");
    let vid_idx = items
        .iter()
        .position(|it| it.get("type").and_then(|v| v.as_str()) == Some("video"))
        .unwrap();
    items[vid_idx]["src"] = json!("D:/date/imports/old/vsrc.mp4");
    items[vid_idx]["bgThumb"] = json!("D:/date/imports/old/black.jpg");
    std::fs::write(&p, serde_json::to_vec(&pj).unwrap()).unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let core = AppCore::new(store).unwrap();
    let poem = core.plan().item(poem_idx).unwrap();
    assert_eq!(
        poem.get_str("bgThumb"),
        Some("D:/date/thumbs/bg-vbg.jpg"),
        "视频背景缺 bgThumb 时按背景库（文件名兜底）补上"
    );
    let vid = core.plan().item(vid_idx).unwrap();
    assert_eq!(
        vid.get_str("bgThumb"),
        Some("D:/date/thumbs/bg-vsrc.jpg"),
        "视频节目用自己视频的封面，替换旧的黑图"
    );
    // 补缩略图不算改节目单（不标脏）
    assert!(!core.snapshot().dirty);
    close(root);
}

#[test]
fn startup_backfills_video_poster_from_legacy_thumbs_dir() {
    // 2026-12-25：背景库没登记的老视频（如 D:/date/video/1549640413512.mp4），6.3 的静态海报在
    // `<上层目录>/thumbs/<文件名>.jpg`（D:/date/thumbs/1549640413512.jpg）→ 启动补 bgThumb 也要找得到，
    // 否则视频背景的歌曲页墙缩略图整块黑底。
    let root =
        std::env::temp_dir().join(format!("hc-core-bgthumb-legacy-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    std::fs::write(
        data.join("backgrounds-registry.json"),
        br#"{"version":1,"items":[]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("video")).unwrap();
    std::fs::create_dir_all(root.join("thumbs")).unwrap();
    std::fs::write(root.join("video/clip.mp4"), b"mp4").unwrap();
    std::fs::write(root.join("video/clip.jpg"), b"jpg").unwrap();
    let bg = root
        .join("video/clip.mp4")
        .to_string_lossy()
        .replace('\\', "/");
    let want = root
        .join("video/clip.jpg")
        .to_string_lossy()
        .replace('\\', "/");
    let p = data.join("plan.json");
    let mut pj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let items = pj.get_mut("items").and_then(|v| v.as_array_mut()).unwrap();
    let poem_idx = items
        .iter()
        .position(|it| it.get("type").and_then(|v| v.as_str()) == Some("poem"))
        .unwrap();
    items[poem_idx]["bg"] = json!(bg);
    items[poem_idx]["bgThumb"] = json!("");
    std::fs::write(&p, serde_json::to_vec(&pj).unwrap()).unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let core = AppCore::new(store).unwrap();
    assert_eq!(
        core.plan().item(poem_idx).unwrap().get_str("bgThumb"),
        Some(want.as_str()),
        "背景库没登记的视频背景，按 6.3 同目录同名 .jpg 海报兜底补 bgThumb"
    );
    close(root);
}

fn copy_fixture_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("hc-core-{tag}-{}", hc_base::ids::now_ms()));
    let data = root.join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
    for ent in std::fs::read_dir(&fx).unwrap().flatten() {
        let src = ent.path();
        let dst = data.join(ent.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            for sub in std::fs::read_dir(&src).unwrap().flatten() {
                std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
    root
}

/// 把夹具里的 poem「一件礼物」改成现场旧数据形态：layout=free + 节目级 blocks（标题/正文样式块，正文块里是某一段的字）、
/// 没有 pageTextBlocks，保留 8 段 sections 与 9 页 v2Pages。`manual_page` 给定时预置一页手工排版字块。
fn patch_legacy_free_poem(root: &Path, manual_page: Option<usize>) -> usize {
    let p = root.join("data/plan.json");
    let mut pj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let items = pj.get_mut("items").and_then(|v| v.as_array_mut()).unwrap();
    let idx = items
        .iter()
        .position(|it| it.get("type").and_then(|v| v.as_str()) == Some("poem"))
        .expect("fixture 应有 poem");
    {
        let poem = items[idx].as_object_mut().unwrap();
        poem.remove("pageTextBlocks");
        poem.insert("layout".into(), json!("free"));
        let name = poem
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        poem.insert(
            "blocks".into(),
            json!([
                {"type":"text","role":"title","text":name,"x":0,"y":1.81,"w":100,"fs":6.05,"color":"#ffffff","font":"Microsoft YaHei","align":"center","lh":1.4,"bold":true,"shadow":0},
                {"type":"text","role":"body","text":"礼物虽然好 如果你不要\\n你怎么能够得到？\\n怎么能得到？","x":0.39,"y":0,"w":99.61,"fs":6.56,"color":"#ffffff","font":"Microsoft YaHei","align":"center","lh":1.4,"bold":true,"shadow":0}
            ]),
        );
        if let Some(pg) = manual_page {
            let mut arr: Vec<serde_json::Value> = (0..9).map(|_| json!([])).collect();
            arr[pg] = json!([{
                "type":"text","role":"body","text":"手工排版这一页","x":9,"y":12,"w":60,"fs":3.3,
                "color":"#ff00ff","align":"left","lh":1.7,"bold":false,"font":"KaiTi","shadow":0
            }]);
            poem.insert("pageTextBlocks".into(), serde_json::Value::Array(arr));
        }
    }
    std::fs::write(&p, serde_json::to_vec(&pj).unwrap()).unwrap();
    idx
}

#[test]
fn legacy_poem_with_item_blocks_seeds_page_blocks_by_real_page_count() {
    // 旧数据里的「节目级 blocks」不是逐页字块：启动时按 9 页实际页数补齐 pageTextBlocks，
    // 歌词 9 页内容与分页保持不变（标题块 = 歌名页，正文块 = 每段自己的歌词）。
    let root = copy_fixture_root("legacy_free_seed");
    let idx = patch_legacy_free_poem(&root, None);
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let core = AppCore::new(store).unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it
        .get_array("pageTextBlocks")
        .expect("启动后应补齐 pageTextBlocks");
    assert_eq!(pb.len(), 9, "按实际页数补齐：封面 + 8 段歌词 = 9 页");
    let f = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
    // 第 0 页：歌名页标题块，样式取 titleStyle（fs 6.05 / posY 1.81 / lh 1.4）
    let cover = &pb[0].as_array().unwrap()[0];
    assert_eq!(cover["role"], "title");
    assert_eq!(cover["text"], "一件礼物");
    assert!((f(cover, "fs") - 6.05).abs() < 0.01);
    assert!((f(cover, "y") - 1.81).abs() < 0.01);
    assert!((f(cover, "lh") - 1.4).abs() < 0.01);
    assert_eq!(cover["bold"], true);
    // 第 1..8 页：每段自己的歌词（不是把节目级 blocks 里那一段抄到所有页）
    let secs = it.sections();
    assert_eq!(secs.len(), 8);
    for p in 1..=8 {
        let blk = &pb[p].as_array().unwrap()[0];
        assert_eq!(blk["role"], "body", "第 {p} 页是正文块");
        assert_eq!(
            blk["text"],
            secs[p - 1].lines.join("\n"),
            "第 {p} 页歌词内容必须来自第 {p} 段，不留空不串段"
        );
        assert!((f(blk, "fs") - 6.56).abs() < 0.01);
        assert!((f(blk, "y") - 0.0).abs() < 0.01);
        assert!((f(blk, "lh") - 1.16).abs() < 0.01);
    }
    // 分页信息（v2Pages）和节目级 blocks 原样保留
    assert_eq!(it.get_array("v2Pages").unwrap().len(), 9);
    let blocks = it.get_array("blocks").unwrap();
    assert_eq!(
        blocks.len(),
        2,
        "节目级样式块原样保留，不被当成逐页字块覆盖或删除"
    );
    assert_eq!(
        blocks[1]["text"], "礼物虽然好 如果你不要\\n你怎么能够得到？\\n怎么能得到？",
        "节目级 blocks 的文字不能被改写"
    );
    assert_eq!(it.sections().len(), 8);
    close(root);
}

#[test]
fn legacy_poem_seed_keeps_existing_manual_page_blocks() {
    // 已有页面和手工排版保持不变：只补空页（第 2 页手工排版的字块原样保留）
    let root = copy_fixture_root("legacy_free_manual");
    let idx = patch_legacy_free_poem(&root, Some(2));
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let core = AppCore::new(store).unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(pb.len(), 9);
    let manual = &pb[2].as_array().unwrap()[0];
    assert_eq!(manual["text"], "手工排版这一页", "已有页面不能被覆盖");
    assert_eq!(manual["fs"], 3.3);
    assert_eq!(manual["x"], 9.0);
    assert_eq!(manual["color"], "#ff00ff");
    assert_eq!(manual["align"], "left");
    // 其它空页照样补齐
    assert_eq!(
        pb[1].as_array().unwrap()[0]["text"],
        it.sections()[0].lines.join("\n")
    );
    assert_eq!(
        pb[3].as_array().unwrap()[0]["text"],
        it.sections()[2].lines.join("\n")
    );
    close(root);
}

#[test]
fn legacy_poem_template_update_syncs_seeded_page_blocks_only_style() {
    // 启动补齐逐页字块后，更新歌曲模板 → 模板只同步真正存在的逐页字块的样式
    // （字体/字号/位置/行距/颜色/对齐/粗体），9 页歌词文字与分页原样保留。
    let root = copy_fixture_root("legacy_free_tpl");
    let idx = patch_legacy_free_poem(&root, None);
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let mut core = AppCore::new(store).unwrap();
    let secs_text: Vec<String> = core
        .plan()
        .item(idx)
        .unwrap()
        .sections()
        .iter()
        .map(|s| s.lines.join("\n"))
        .collect();
    let blocks_before = core.plan().item(idx).unwrap().get("blocks").cloned();
    let mut t = core
        .templates()
        .iter()
        .find(|t| t.name == "999" && t.kind == "song")
        .unwrap()
        .clone();
    {
        let zh = t.langs.get_mut("zh").unwrap();
        zh.title.fs = serde_json::Number::from_f64(7.1);
        zh.title.pos_y = serde_json::Number::from_f64(2.5);
        zh.title.color = Some("#ffcc00".into());
        zh.title.align = Some("right".into());
        zh.title.font = Some("KaiTi".into());
        zh.title.bold = Some(false);
        zh.body.fs = serde_json::Number::from_f64(5.9);
        zh.body.pos_y = serde_json::Number::from_f64(4.0);
        zh.body.line_height = serde_json::Number::from_f64(1.33);
        zh.body.color = Some("#00ffcc".into());
        zh.body.align = Some("left".into());
        zh.body.font = Some("KaiTi".into());
        zh.body.bold = Some(false);
    }
    let ev = core.dispatch(Cmd::TplSave { template: t }).unwrap();
    assert!(ev.iter().any(|e| matches!(e, Event::PlanChanged { .. })));
    let it = core.plan().item(idx).unwrap();
    let pb = it.get_array("pageTextBlocks").unwrap();
    let f = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
    // 歌名页（标题块）：标题样式
    let cover = &pb[0].as_array().unwrap()[0];
    assert!((f(cover, "fs") - 7.1).abs() < 0.01);
    assert!((f(cover, "y") - 2.5).abs() < 0.01);
    assert_eq!(cover["color"], "#ffcc00");
    assert_eq!(cover["align"], "right");
    assert_eq!(cover["font"], "KaiTi");
    assert_eq!(cover["bold"], false);
    assert_eq!(cover["text"], "一件礼物", "歌名文字不能被模板改掉");
    // 歌词 8 页（正文块）：正文样式，歌词文字逐页保留
    for p in 1..=8 {
        let blk = &pb[p].as_array().unwrap()[0];
        assert!((f(blk, "fs") - 5.9).abs() < 0.01, "第 {p} 页字号");
        assert!((f(blk, "y") - 4.0).abs() < 0.01, "第 {p} 页位置");
        assert!((f(blk, "lh") - 1.33).abs() < 0.01, "第 {p} 页行距");
        assert_eq!(blk["color"], "#00ffcc", "第 {p} 页颜色");
        assert_eq!(blk["align"], "left", "第 {p} 页对齐");
        assert_eq!(blk["font"], "KaiTi", "第 {p} 页字体");
        assert_eq!(blk["bold"], false, "第 {p} 页粗体");
        assert_eq!(
            blk["text"],
            secs_text[p - 1],
            "第 {p} 页歌词文字不能被模板同步改掉"
        );
    }
    // 分页与原节目级 blocks 都在
    assert_eq!(it.get_array("v2Pages").unwrap().len(), 9);
    assert_eq!(it.sections().len(), 8);
    assert!(it.get("blocks").is_some(), "节目级样式块仍保留");
    let _ = blocks_before;
    close(root);
}

#[test]
fn session_open_also_normalizes_loaded_plan_like_startup() {
    // 真实现场流程是「首页点场次卡片 → session.open」：切场次后载入的是 sessions/<id>.json 的旧节目单，
    // 同样要做好启动兜底——旧数据歌曲（只有节目级 blocks、没有 pageTextBlocks）按页补齐逐页字块，
    // 不能只在 AppCore::new 加载 plan.json 时补一次，切完场次又丢了。
    let root = copy_fixture_root("session_open_normalize");
    let idx = patch_legacy_free_poem(&root, None);
    let plan_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("data/plan.json")).unwrap()).unwrap();
    let sec1_text: String = plan_json["items"][idx]["sections"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let sf = json!({
        "id": "s_legacy_test",
        "name": "旧场次（一件礼物旧数据）",
        "at": "2026-12-24 10:00:00",
        "count": 19,
        "src": "local",
        "plan": plan_json
    });
    std::fs::write(
        root.join("data/sessions/s_legacy_test.json"),
        serde_json::to_vec(&sf).unwrap(),
    )
    .unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let mut core = AppCore::new(store).unwrap();
    core.dispatch(Cmd::SessionOpen {
        id: "s_legacy_test".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it
        .get_array("pageTextBlocks")
        .expect("切场次后也要按实际页数补齐 pageTextBlocks");
    assert_eq!(pb.len(), 9, "封面 + 8 段歌词仍 9 页");
    assert_eq!(pb[0].as_array().unwrap()[0]["text"], "一件礼物");
    assert_eq!(
        pb[1].as_array().unwrap()[0]["text"],
        sec1_text,
        "第 1 段歌词补齐到第 1 页（逐页实际字块，不是节目级 blocks）"
    );
    assert!(!core.snapshot().dirty, "补齐只在内存做，不把节目单标脏");
    close(root);
}

#[test]
fn template_apply_sets_video_bg_poster_thumb() {
    // 模板 999 song 的背景是 mp4 视频（夹具 1796647557305.mp4 → 背景库 thumb bg-86996b47eb3efd0b.jpg）。
    // 套模板/新加歌曲会把 bg 换成模板的视频背景；旧实现只写 bg 不写 bgThumb，
    // 视频背景没有静态海报 → 页墙缩略图退回黑底。这里钉住：换背景时必须同步 bgThumb。
    let (root, mut core) = temp_core("tpl_bg_thumb");
    let thumb = "D:/date/thumbs/bg-86996b47eb3efd0b.jpg";
    let poem = (0..core.plan().item_count())
        .find(|&i| core.plan().item(i).unwrap().name() == "普世欢腾")
        .unwrap();
    let mut planv = serde_json::to_value(core.plan()).unwrap();
    planv["items"][poem]["bgThumb"] = json!("");
    core.dispatch(Cmd::PlanReplace { plan: planv }).unwrap();
    assert_eq!(
        core.plan().item(poem).unwrap().get_str("bgThumb"),
        Some(""),
        "造一个 bgThumb 为空的旧节目再套模板"
    );

    // 单个套模板：背景换模板视频 → bgThumb 同步成背景库海报
    core.dispatch(Cmd::ItemSetTpl {
        index: poem,
        tpl: "999".into(),
    })
    .unwrap();
    assert_eq!(
        core.plan().item(poem).unwrap().get_str("bgThumb"),
        Some(thumb),
        "item.setTpl 换模板视频背景时必须写 bgThumb（否则缩略图黑底）"
    );

    // 套全部：同样同步 bgThumb
    let mut planv = serde_json::to_value(core.plan()).unwrap();
    planv["items"][poem]["bgThumb"] = json!("");
    core.dispatch(Cmd::PlanReplace { plan: planv }).unwrap();
    core.dispatch(Cmd::TplApplyAll {
        kind: "song".into(),
    })
    .unwrap();
    assert_eq!(
        core.plan().item(poem).unwrap().get_str("bgThumb"),
        Some(thumb),
        "tpl.applyAll 换模板视频背景时必须写 bgThumb"
    );

    // 新加歌曲继承默认模板视频背景时也要带上海报
    core.dispatch(Cmd::ItemAddSong {
        name: "新歌".into(),
        lib: None,
        sections: vec![Section {
            label: "主歌".into(),
            no: 1,
            lines: vec!["第一句".into()],
            extra: Default::default(),
        }],
    })
    .unwrap();
    let idx = core.cursor().0;
    let it = core.plan().item(idx).unwrap();
    assert_eq!(
        it.get_str("bg"),
        Some("D:/date/imports/1792917497934/1796647557305.mp4")
    );
    assert_eq!(
        it.get_str("bgThumb"),
        Some(thumb),
        "新加歌曲继承模板视频背景时必须写 bgThumb"
    );

    // 新经文继承 bible 模板背景（图片背景 → bgThumb 就是背景本身）
    core.dispatch(Cmd::ItemAddBible {
        name: "新经文".into(),
        verses: vec![json!({"t": "起初，神创造天地。"})],
    })
    .unwrap();
    let idx = core.cursor().0;
    let it = core.plan().item(idx).unwrap();
    assert_eq!(it.get_str("bg"), Some("bible-bg.jpg"));
    assert_eq!(it.get_str("bgThumb"), Some("bible-bg.jpg"));
    close(root);
}

// ---------- 字块维护缺口回归（sec.move / page.add / combo.apply / plan.splice / plan.setText / 多余字块不截断） ----------

fn add_test_song(core: &mut AppCore, name: &str, secs: &[&str]) -> usize {
    let before = core.plan().item_count();
    let sections: Vec<Section> = secs
        .iter()
        .enumerate()
        .map(|(i, t)| Section {
            label: String::new(),
            no: (i + 1) as i64,
            lines: t.split('\n').map(str::to_string).collect(),
            extra: Default::default(),
        })
        .collect();
    core.dispatch(Cmd::ItemAddSong {
        name: name.into(),
        lib: None,
        sections,
    })
    .unwrap();
    before
}

#[test]
fn sec_move_moves_page_text_blocks_with_sections() {
    let (root, mut core) = temp_core("secmove_blocks");
    let idx = add_test_song(&mut core, "重排测试", &["甲句", "乙句", "丙句"]);
    {
        let it = core.plan().item(idx).unwrap();
        let pb = it.get_array("pageTextBlocks").unwrap();
        assert_eq!(pb.len(), 4, "cover + 3 段");
        assert_eq!(pb[1][0]["text"], "甲句");
        assert_eq!(pb[3][0]["text"], "丙句");
    }
    core.dispatch(Cmd::SecMove {
        item: idx,
        from: 0,
        to: 2,
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let order: Vec<String> = it.sections().iter().map(|s| s.lines.join("")).collect();
    assert_eq!(order, vec!["乙句", "丙句", "甲句"]);
    let pb = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(pb.len(), 4);
    assert_eq!(pb[0][0]["role"], "title", "歌名页字块固定不动");
    assert_eq!(pb[1][0]["text"], "乙句", "第 1 页字块跟着段落走");
    assert_eq!(pb[2][0]["text"], "丙句");
    assert_eq!(pb[3][0]["text"], "甲句");
    close(root);
}

#[test]
fn page_add_pads_blocks_and_editing_new_page_creates_block() {
    let (root, mut core) = temp_core("pageadd_blocks");
    let idx = add_test_song(&mut core, "加页测试", &["原句"]);
    core.dispatch(Cmd::PageAdd { item: idx }).unwrap();
    {
        let it = core.plan().item(idx).unwrap();
        let pb = it.get_array("pageTextBlocks").unwrap();
        assert_eq!(pb.len(), 3, "cover + 原段 + 新段");
        assert!(pb[2].as_array().unwrap().is_empty(), "新页先占一格空数组");
    }
    core.dispatch(Cmd::ItemSetText {
        index: idx,
        page: 2,
        text: "新页第一句".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it.get_array("pageTextBlocks").unwrap();
    let blk = &pb[2].as_array().unwrap()[0];
    assert_eq!(blk["role"], "body");
    assert_eq!(blk["text"], "新页第一句", "新页改字必须生成字块才上屏");
    assert!((blk["fs"].as_f64().unwrap() - 6.56).abs() < 0.01);
    assert!((blk["y"].as_f64().unwrap() - 0.0).abs() < 0.01);
    close(root);
}

#[test]
fn combo_apply_rebuilds_page_text_blocks_for_new_sections() {
    let (root, mut core) = temp_core("combo_blocks");
    let idx = add_test_song(&mut core, "组合测试", &["组合一", "组合二"]);
    core.dispatch(Cmd::ComboSave {
        name: "测试组合".into(),
        item: idx,
    })
    .unwrap();
    core.dispatch(Cmd::ItemSetText {
        index: idx,
        page: 1,
        text: "改过的词".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemSetText {
        index: idx,
        page: 2,
        text: "也改过".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ComboApply {
        name: "测试组合".into(),
        item: idx,
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(pb.len(), 3);
    assert_eq!(pb[1][0]["text"], "组合一", "套组合后字块按组合段落重建");
    assert_eq!(pb[2][0]["text"], "组合二");
    close(root);
}

#[test]
fn splice_song_inserts_page_text_blocks_in_order() {
    let (root, mut core) = temp_core("splice_blocks");
    let idx = add_test_song(&mut core, "短歌拼接", &["本地一句"]);
    core.dispatch(Cmd::NavGoto {
        item: Some(idx),
        page: Some(0),
    })
    .unwrap();
    core.dispatch(Cmd::PlanSplice {
        song: "爱的誓言".into(),
        at: Some(0),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let secs = it.sections();
    assert_eq!(secs.len(), 7);
    let pb = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(pb.len(), 8, "cover + 7 段");
    for p in 1..=6 {
        if !secs[p - 1].lines.is_empty() {
            assert_eq!(
                pb[p][0]["text"],
                secs[p - 1].lines.join("\n"),
                "第 {p} 页字块=拼进来的第 {p} 段"
            );
        }
    }
    assert_eq!(
        pb[7][0]["text"], "本地一句",
        "原段后移到最后一页，字块不能错位"
    );
    close(root);
}

#[test]
fn item_set_body_syncs_page_text_blocks() {
    let (root, mut core) = temp_core("setbody_blocks");
    let idx = add_test_song(&mut core, "改词测试", &["第一段", "第二段"]);
    let secs = vec![
        Section {
            label: String::new(),
            no: 1,
            lines: vec!["改后一".into()],
            extra: Default::default(),
        },
        Section {
            label: String::new(),
            no: 2,
            lines: vec!["改后二".into(), "第二行".into()],
            extra: Default::default(),
        },
    ];
    core.dispatch(Cmd::ItemSetBody {
        index: idx,
        sections: Some(secs),
        lines: None,
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(pb.len(), 3);
    assert_eq!(pb[1][0]["text"], "改后一");
    assert_eq!(pb[2][0]["text"], "改后二\n第二行");
    close(root);
}

#[test]
fn legacy_poem_seed_keeps_extra_page_blocks_beyond_page_count() {
    let root = copy_fixture_root("legacy_extra_blocks");
    let p = root.join("data/plan.json");
    let mut pj: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let items = pj["items"].as_array_mut().unwrap();
    let mut target = None;
    for (i, it) in items.iter_mut().enumerate() {
        if it["type"] == "poem" {
            let n = it["v2Pages"].as_array().map(|a| a.len()).unwrap_or(0);
            if n >= 2 {
                let nm = it["name"].clone();
                let mut pb = vec![serde_json::json!([]); n + 1];
                pb[0] = serde_json::json!([{
                    "type": "text", "role": "title", "text": nm,
                    "x": 0, "y": 0, "w": 100, "fs": 6.05, "lh": 1.4
                }]);
                it["pageTextBlocks"] = serde_json::Value::Array(pb);
                if let Some(o) = it.as_object_mut() {
                    o.remove("blocks");
                }
                target = Some((i, n));
                break;
            }
        }
    }
    let (idx, n) = target.expect("夹具里要有歌曲项");
    std::fs::write(&p, serde_json::to_vec(&pj).unwrap()).unwrap();
    let store = Store::open(Paths::load(&root).unwrap()).unwrap();
    let core = AppCore::new(store).unwrap();
    let it = core.plan().item(idx).unwrap();
    let pb = it.get_array("pageTextBlocks").unwrap();
    assert_eq!(
        pb.len(),
        n + 1,
        "超出当前页数的旧字块不能被静默截掉（保留 n+1 页）"
    );
    for (p, page) in pb.iter().enumerate().take(n).skip(1) {
        assert!(
            !page.as_array().unwrap().is_empty(),
            "第 {p} 页空页照常补齐"
        );
    }
    assert!(pb[n].as_array().unwrap().is_empty(), "多出来的那页保持原样");
    close(root);
}

#[test]
fn page_copy_paste_single_image_page_to_first_item_and_undo() {
    let (root, mut core) = temp_core("page_copy_text");
    // 造一个「单页图片」文本节目（与圣诞单页同构：一整页 img 字块 + 图片背景）
    let before_n = core.plan().item_count();
    core.dispatch(Cmd::ItemAddText {
        name: "单页图片".into(),
        lines: vec!["".into()],
    })
    .unwrap();
    let single_idx = before_n;
    assert_eq!(core.plan().item(single_idx).unwrap().page_count(), 1);
    core.dispatch(Cmd::PageBgSet {
        item: single_idx,
        page: 0,
        bg: "D:/x/单页.png".into(),
    })
    .unwrap();
    let img = json!([{
        "type": "img", "src": "D:/x/单页.png",
        "x": 0, "y": 0, "w": 100, "h": 100, "z": 1, "rotate": 0
    }]);
    core.dispatch(Cmd::PageBlocksSet {
        item: single_idx,
        page: 0,
        blocks: img.as_array().unwrap().clone(),
    })
    .unwrap();

    core.dispatch(Cmd::NavGoto {
        item: Some(0),
        page: Some(0),
    })
    .unwrap();
    let before_pages = core.plan().item(0).unwrap().page_count();
    let p0_bg = core.plan().item(0).unwrap().get_array("pageBgs").unwrap()[0].clone();
    let p1_bg = core.plan().item(0).unwrap().get_array("pageBgs").unwrap()[1].clone();
    core.dispatch(Cmd::PageCopy {
        item: single_idx,
        page: 0,
    })
    .unwrap();
    core.dispatch(Cmd::PagePaste { item: 0, page: 0 }).unwrap();

    let it0 = core.plan().item(0).unwrap();
    assert_eq!(it0.page_count(), before_pages + 1, "第一个节目应多出一页");
    assert_eq!(
        core.cursor(),
        (0, 1),
        "粘到第 1 页后面，光标落到新页（第 2 页）"
    );
    assert!(core.snapshot().dirty);
    let bgs = it0.get_array("pageBgs").unwrap();
    assert_eq!(bgs[0], p0_bg, "原第 1 页背景不动");
    assert_eq!(bgs[1], json!("D:/x/单页.png"), "新页带过来图片背景");
    assert_eq!(bgs[2], p1_bg, "原第 2 页顺延到第 3 页");
    let blocks = it0.get_array("pageTextBlocks").unwrap()[1]
        .as_array()
        .unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["type"], "img");
    assert_eq!(blocks[0]["src"], "D:/x/单页.png");
    assert_eq!(it0.get_array("lines").unwrap()[1], json!(""));

    // Ctrl+Z 撤销：页数/光标复原，原节目数据不变
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(0).unwrap().page_count(), before_pages);
    assert_eq!(core.cursor(), (0, 0));
    close(root);
}

#[test]
fn page_copy_paste_poem_guards_type_cover_and_cut() {
    let (root, mut core) = temp_core("page_copy_poem");
    let poem_idx = 16;
    let n = core.plan().item(poem_idx).unwrap().page_count();
    let sec0 = core
        .plan()
        .item(poem_idx)
        .unwrap()
        .get_array("sections")
        .unwrap()[0]
        .clone();

    // 歌名页固定，不能复制
    let e = core
        .dispatch(Cmd::PageCopy {
            item: poem_idx,
            page: 0,
        })
        .unwrap_err();
    assert!(e.to_string().contains("歌名页"), "{e}");
    // 媒体节目不能复制页面
    let e = core
        .dispatch(Cmd::PageCopy { item: 8, page: 0 })
        .unwrap_err();
    assert!(e.to_string().contains("不能复制页面"), "{e}");

    core.dispatch(Cmd::PageCopy {
        item: poem_idx,
        page: 1,
    })
    .unwrap();
    // 歌曲页不能粘进文本节目
    let e = core
        .dispatch(Cmd::PagePaste { item: 0, page: 0 })
        .unwrap_err();
    assert!(e.to_string().contains("另一种节目"), "{e}");
    // 粘回同类型歌曲：粘到歌名页（第 0 页）后面
    core.dispatch(Cmd::PagePaste {
        item: poem_idx,
        page: 0,
    })
    .unwrap();
    let it = core.plan().item(poem_idx).unwrap();
    assert_eq!(it.page_count(), n + 1);
    assert_eq!(core.cursor(), (poem_idx, 1));
    assert_eq!(
        it.get_array("sections").unwrap()[0],
        sec0,
        "原第 1 段顺延到第 2 段"
    );

    // 撤销恢复到原状后，剪切第 1 段并粘到最后一页后面
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(poem_idx).unwrap().page_count(), n);
    core.dispatch(Cmd::PageCut {
        item: poem_idx,
        page: 1,
    })
    .unwrap();
    assert_eq!(core.plan().item(poem_idx).unwrap().page_count(), n - 1);
    let last = core.plan().item(poem_idx).unwrap().page_count() - 1;
    core.dispatch(Cmd::PagePaste {
        item: poem_idx,
        page: last,
    })
    .unwrap();
    assert_eq!(core.plan().item(poem_idx).unwrap().page_count(), n);
    assert_eq!(core.cursor(), (poem_idx, n - 1));
    close(root);
}

#[test]
fn page_copy_paste_preserves_dynamic_video_bg_and_overlay() {
    let (root, mut core) = temp_core("page_copy_video");
    let before_n = core.plan().item_count();
    core.dispatch(Cmd::ItemAddText {
        name: "动态单页".into(),
        lines: vec!["".into()],
    })
    .unwrap();
    let src = before_n;
    // 动态页 = 视频背景 + 透明无 logo 文字叠层（与圣诞单页同构）
    core.dispatch(Cmd::PageBgSet {
        item: src,
        page: 0,
        bg: "D:/x/wreath.mp4".into(),
    })
    .unwrap();
    let overlay = json!([{
        "type": "img", "src": "D:/x/overlay.png",
        "x": 0, "y": 0, "w": 100, "h": 100, "z": 1, "rotate": 0
    }]);
    core.dispatch(Cmd::PageBlocksSet {
        item: src,
        page: 0,
        blocks: overlay.as_array().unwrap().clone(),
    })
    .unwrap();

    core.dispatch(Cmd::PageCopy { item: src, page: 0 }).unwrap();
    core.dispatch(Cmd::NavGoto {
        item: Some(0),
        page: Some(0),
    })
    .unwrap();
    core.dispatch(Cmd::PagePaste { item: 0, page: 0 }).unwrap();

    let it0 = core.plan().item(0).unwrap();
    assert_eq!(
        it0.get_array("pageBgs").unwrap()[1],
        json!("D:/x/wreath.mp4"),
        "复制粘贴必须保留动态视频背景，不能退化成静态图"
    );
    let blocks = it0.get_array("pageTextBlocks").unwrap()[1]
        .as_array()
        .unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["src"], "D:/x/overlay.png");
    assert_eq!(blocks[0]["w"].as_f64(), Some(100.0));
    close(root);
}

#[test]
fn page_multi_copy_move_delete_undo_2026_12_25() {
    let (root, mut core) = temp_core("page_multi");
    let before_n = core.plan().item_count();
    core.dispatch(Cmd::ItemAddText {
        name: "多选页".into(),
        lines: vec!["p0".into(), "p1".into(), "p2".into(), "p3".into()],
    })
    .unwrap();
    let idx = before_n;
    let lines_of = |core: &AppCore| -> Vec<String> {
        core.plan()
            .item(idx)
            .unwrap()
            .get_array("lines")
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect()
    };
    assert_eq!(lines_of(&core), vec!["p0", "p1", "p2", "p3"]);

    // 1) PageMove：第 3 页上移到第 1 页 → 顺序变 p0,p3,p1,p2；光标跟到新位置；可撤销
    core.dispatch(Cmd::PageMove {
        item: idx,
        from: 3,
        to: 1,
    })
    .unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p3", "p1", "p2"]);
    assert_eq!(core.cursor(), (idx, 1));
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p1", "p2", "p3"]);

    // 2) PageCopyMany：复制第 1、2 页，粘到最后一页（下标 3）后面 → p0,p1,p2,p3,p1,p2（顺序不能倒）；一次撤销复原
    core.dispatch(Cmd::PageCopyMany {
        item: idx,
        pages: vec![1, 2],
    })
    .unwrap();
    core.dispatch(Cmd::PagePaste { item: idx, page: 3 })
        .unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p1", "p2", "p3", "p1", "p2"]);
    assert_eq!(core.cursor(), (idx, 5), "多页粘贴后光标落在最后一页新页");
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p1", "p2", "p3"]);

    // 3) PageDelete：多选删 [1,3] → 剩 p0,p2；光标落到最小被删页 1；可撤销
    core.dispatch(Cmd::PageDelete {
        item: idx,
        pages: vec![3, 1],
    })
    .unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p2"]);
    assert_eq!(core.cursor(), (idx, 1));
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p1", "p2", "p3"]);

    // 4) PageCutMany：剪 [2,3] 进剪贴板并删除；粘到第 0 页后面恢复两页
    core.dispatch(Cmd::PageCutMany {
        item: idx,
        pages: vec![2, 3],
    })
    .unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p1"]);
    core.dispatch(Cmd::PagePaste { item: idx, page: 0 })
        .unwrap();
    assert_eq!(lines_of(&core), vec!["p0", "p2", "p3", "p1"]);

    // 5) 边界：空/越界选集报错；只剩 1 页时不能再删；媒体项不能移动/删页
    core.dispatch(Cmd::PageDelete {
        item: idx,
        pages: vec![2],
    })
    .unwrap();
    core.dispatch(Cmd::PageDelete {
        item: idx,
        pages: vec![2],
    })
    .unwrap();
    core.dispatch(Cmd::PageDelete {
        item: idx,
        pages: vec![0],
    })
    .unwrap();
    assert_eq!(lines_of(&core), vec!["p2"], "删到只剩一页");
    let e = core
        .dispatch(Cmd::PageCopyMany {
            item: idx,
            pages: vec![99],
        })
        .unwrap_err();
    assert!(e.to_string().contains("没有可复制的页"), "{e}");
    let e = core
        .dispatch(Cmd::PageDelete {
            item: idx,
            pages: vec![0],
        })
        .unwrap_err();
    assert!(e.to_string().contains("至少得留一页"), "{e}");
    let e = core
        .dispatch(Cmd::PageMove {
            item: 8,
            from: 0,
            to: 1,
        })
        .unwrap_err();
    assert!(e.to_string().contains("不能移动页面"), "{e}");
    close(root);
}

#[test]
fn page_multi_poem_title_page_guards_and_sections_move_2026_12_25() {
    let (root, mut core) = temp_core("page_multi_poem");
    let poem_idx = 16;
    let it = core.plan().item(poem_idx).unwrap();
    let n = it.page_count();
    assert!(n >= 3, "样本歌曲至少 2 段歌词");
    let sec0 = it.get_array("sections").unwrap()[0].clone();
    let sec1 = it.get_array("sections").unwrap()[1].clone();

    // 只选歌名页(0)：normalize 过滤掉固定歌名页后空集报错
    let e = core
        .dispatch(Cmd::PageDelete {
            item: poem_idx,
            pages: vec![0],
        })
        .unwrap_err();
    assert!(e.to_string().contains("没有可删的页"), "{e}");
    let e = core
        .dispatch(Cmd::PageCopyMany {
            item: poem_idx,
            pages: vec![0],
        })
        .unwrap_err();
    assert!(e.to_string().contains("没有可复制的页"), "{e}");

    // 歌曲页移动：sections 与按页数组同步换位（第 1 段与第 2 段互换）
    core.dispatch(Cmd::PageMove {
        item: poem_idx,
        from: 1,
        to: 2,
    })
    .unwrap();
    assert_eq!(core.cursor(), (poem_idx, 2));
    let secs = core
        .plan()
        .item(poem_idx)
        .unwrap()
        .get_array("sections")
        .unwrap()
        .clone();
    assert_eq!(secs[0], sec1, "原第 2 段挪到第 1 段位置");
    assert_eq!(secs[1], sec0, "原第 1 段挪到第 2 段位置");
    // 歌名页不能被移动
    let e = core
        .dispatch(Cmd::PageMove {
            item: poem_idx,
            from: 0,
            to: 1,
        })
        .unwrap_err();
    assert!(e.to_string().contains("移动页码越界"), "{e}");

    // 歌曲最少保留歌名页 + 1 段 = 2 页：把全部段落页都选上删除/剪切必须被拦
    let all_sections: Vec<usize> = (1..n).collect();
    let e = core
        .dispatch(Cmd::PageDelete {
            item: poem_idx,
            pages: all_sections.clone(),
        })
        .unwrap_err();
    assert!(e.to_string().contains("至少得留一页"), "{e}");
    let e = core
        .dispatch(Cmd::PageCutMany {
            item: poem_idx,
            pages: all_sections,
        })
        .unwrap_err();
    assert!(e.to_string().contains("至少得留一页"), "{e}");
    assert_eq!(
        core.plan().item(poem_idx).unwrap().page_count(),
        n,
        "被拦后页数不变"
    );

    // 删一段可撤销
    core.dispatch(Cmd::PageDelete {
        item: poem_idx,
        pages: vec![1],
    })
    .unwrap();
    assert_eq!(core.plan().item(poem_idx).unwrap().page_count(), n - 1);
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item(poem_idx).unwrap().page_count(), n);
    close(root);
}

#[test]
fn materials_set_roots_changes_scan_folders_without_touching_files() {
    let (root, core) = temp_core("matroots");
    let video = root.join("media/video");
    let image = root.join("media/image");
    std::fs::create_dir_all(&video).unwrap();
    std::fs::create_dir_all(&image).unwrap();
    let vp = video.to_string_lossy().replace('\\', "/");
    let ip = image.to_string_lossy().replace('\\', "/");
    // 用户传反斜杠 + 结尾斜杠，后端统一成正斜杠并去掉多余结尾斜杠
    let vp_raw = format!("{vp}\\");
    let r = core
        .materials_set_roots(&json!({"roots": [
            {"key": "app", "label": "本机素材总库", "path": vp_raw},
            {"key": "img", "label": "素材总库（图片）", "path": ip}
        ]}))
        .unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["roots"][0]["path"], vp);
    assert_eq!(r["roots"][1]["path"], ip);
    // 已持久化到 data/materials.json
    let cat = core.materials_catalog().unwrap();
    assert_eq!(cat["roots"][0]["path"], vp);
    assert_eq!(cat["roots"][1]["path"], ip);
    // 文件夹不存在要明确报错，不覆盖旧配置
    let e = core
        .materials_set_roots(&json!({"roots": [
            {"key": "app", "label": "本机素材总库", "path": format!("{vp}/not-exist")}
        ]}))
        .unwrap_err();
    assert!(e.to_string().contains("文件夹不存在"), "{e}");
    assert_eq!(core.materials_catalog().unwrap()["roots"][0]["path"], vp);
    close(root);
}

#[test]
fn song_label_box_and_alt_digit_jumps_within_current_song() {
    // 6.3 歌曲行右侧小方框：写数字标记后 Alt+数字 优先跳当前歌曲的对应页（不再只按 sections[].no 全节目单找）。
    let (root, mut core) = temp_core("song_label");
    core.dispatch(Cmd::NavGoto {
        item: Some(16),
        page: Some(0),
    })
    .unwrap();
    core.dispatch(Cmd::PageLabelSet {
        index: 16,
        page: 4,
        label: "7".into(),
    })
    .unwrap();
    let it = core.plan().item(16).unwrap();
    assert_eq!(
        it.get_array("lineLabels")
            .and_then(|a| a.get(4))
            .and_then(|v| v.as_str()),
        Some("7")
    );
    assert_eq!(
        it.get_array("sections")
            .and_then(|a| a.get(3))
            .and_then(|s| s.get("label"))
            .and_then(|v| v.as_str()),
        Some("7"),
        "诗歌同步写 sections[page-1].label"
    );
    let ev = core.dispatch(Cmd::NavGotoNo(7)).unwrap();
    assert!(
        ev.iter().any(|e| matches!(
            e,
            Event::CursorChanged {
                section_no: Some(7),
                page_index: 4,
                ..
            }
        )),
        "{ev:?}"
    );
    assert_eq!(core.cursor(), (16, 4));
    // 清空标记后 lineLabels/sections.label 也清掉；非歌曲项拒绝写标记。
    core.dispatch(Cmd::PageLabelSet {
        index: 16,
        page: 4,
        label: "".into(),
    })
    .unwrap();
    let it = core.plan().item(16).unwrap();
    assert_eq!(
        it.get_array("lineLabels")
            .and_then(|a| a.get(4))
            .and_then(|v| v.as_str()),
        Some("")
    );
    assert!(it
        .get_array("sections")
        .and_then(|a| a.get(3))
        .and_then(|s| s.get("label"))
        .is_none());
    assert!(core
        .dispatch(Cmd::PageLabelSet {
            index: 0,
            page: 0,
            label: "1".into()
        })
        .is_err());
    close(root);
}

#[test]
fn legacy_imported_bg_migrates_and_template_apply_clears_stale_page_bgs() {
    // 旧导入歌曲 bgCustom 误标 true 会挡住模板背景；启动时迁移为 false；套模板时逐页 pageBgs 清空回落到 item.bg。
    let (root, mut core) = temp_core("legacy_bg");
    let it = core.plan().item(3).unwrap();
    assert_eq!(it.get("from").and_then(|v| v.as_str()), Some("legacy"));
    assert_eq!(
        it.get("bgCustom"),
        Some(&json!(false)),
        "旧导入背景不再锁 bgCustom"
    );
    // 给诗歌项（一件礼物）先显式设一页旧页背景；套模板 999 后逐页 pageBgs 必须清空回落到 item.bg。
    core.dispatch(Cmd::PageBgSet {
        item: 16,
        page: 0,
        bg: "D:/date/imports/1792917497934/1796647557204.mp4".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemSetTpl {
        index: 16,
        tpl: "999".into(),
    })
    .unwrap();
    let it = core.plan().item(16).unwrap();
    assert_eq!(
        it.get("bg").and_then(|v| v.as_str()),
        Some("D:/date/imports/1792917497934/1796647557305.mp4"),
        "模板 999 的 mp4 背景已写入"
    );
    let pg = it.get_array("pageBgs").cloned().unwrap_or_default();
    assert!(
        pg.iter().all(|v| v.as_str().unwrap_or("").is_empty()),
        "逐页旧背景清空：{pg:?}"
    );
    close(root);
}

#[test]
fn plan_paste_items_replaces_normalizes_and_undo_2026_12_27() {
    // 2026-12-27 P0-3：整份节目单粘贴（6.3 pasteWholePlan 对位）
    let (root, mut core) = temp_core("plan_paste");
    let before_name = core.plan().name.clone();
    let before_count = core.plan().item_count();
    // 取本夹具第 16 项（歌曲「一件礼物」）+ 一个两行文本项，模拟 HCPLAN1 剪贴板 items
    let poem = serde_json::to_value(core.plan().item(16).unwrap()).unwrap();
    let text = json!({"type": "text", "name": "新文本", "lines": ["第一行", "第二行"]});
    let ev = core
        .dispatch(Cmd::PlanPasteItems {
            items: vec![poem.clone(), text.clone()],
        })
        .unwrap();
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::PlanChanged { item_count: 2, .. })),
        "应广播 PlanChanged item_count=2: {ev:?}"
    );
    assert_eq!(core.plan().item_count(), 2);
    assert_eq!(core.cursor(), (0, 0), "粘贴后光标回第 1 项第 1 页");
    assert_eq!(core.plan().name, before_name, "整单粘贴保留当前节目单名字");
    assert!(core.is_dirty());
    // 与载入同一套归一：歌曲补齐逐页字块
    let pbt = core
        .plan()
        .item(0)
        .unwrap()
        .get("pageTextBlocks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    assert!(!pbt.is_empty(), "粘贴进来的歌曲应补齐逐页字块");
    assert_eq!(core.plan().item(1).unwrap().get_str("name"), Some("新文本"));
    // 撤销恢复原节目单（19 项），名字不变
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item_count(), before_count);
    assert_eq!(core.plan().name, before_name);
    // 坏项（非对象/字段不合法）拒收，不影响当前节目单
    let e = core.dispatch(Cmd::PlanPasteItems {
        items: vec![json!(123)],
    });
    assert!(e.is_err(), "非对象项应报 E_INVALID");
    assert_eq!(core.plan().item_count(), before_count);
    close(root);
}

#[test]
fn plan_add_items_appends_selects_and_undo_2026_12_28() {
    // 2026-12-28 收藏加载：追加到当前节目单末尾、选中新增第一项、可撤销，不覆盖原节目
    let (root, mut core) = temp_core("plan_add_items");
    let before_count = core.plan().item_count();
    let first_name = core.plan().item(0).unwrap().name().to_string();
    let src = serde_json::to_value(core.plan().item(16).unwrap()).unwrap();
    let single = json!({"type": "text", "name": "收藏单页", "lines": ["收藏文字"], "pageTextBlocks": [[{"type":"text","text":"收藏文字","x":10,"y":10,"w":80,"h":20,"fs":6}]]});
    let ev = core
        .dispatch(Cmd::PlanAddItems {
            items: vec![src.clone(), single.clone()],
            at: None,
        })
        .unwrap();
    assert!(
        ev.iter().any(|e| matches!(e, Event::PlanChanged { item_count, .. } if *item_count == before_count + 2)),
        "应广播追加后的 item_count: {ev:?}"
    );
    assert_eq!(core.plan().item_count(), before_count + 2);
    assert_eq!(
        core.cursor(),
        (before_count, 0),
        "光标应切到新增第一项第 1 页"
    );
    assert_eq!(
        core.plan().item(0).unwrap().name(),
        first_name,
        "原节目项不能被覆盖"
    );
    assert_eq!(
        core.plan().item(before_count + 1).unwrap().get_str("name"),
        Some("收藏单页")
    );
    assert!(core.is_dirty(), "添加收藏后应标未保存");
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().item_count(), before_count);
    // 指定 at 可插到中间
    core.dispatch(Cmd::PlanAddItems {
        items: vec![single.clone()],
        at: Some(1),
    })
    .unwrap();
    assert_eq!(
        core.plan().item(1).unwrap().get_str("name"),
        Some("收藏单页")
    );
    // 空收藏拒收，不改节目单
    let n = core.plan().item_count();
    assert!(core
        .dispatch(Cmd::PlanAddItems {
            items: vec![],
            at: None
        })
        .is_err());
    assert_eq!(core.plan().item_count(), n);
    close(root);
}

#[test]
fn plan_set_name_with_and_without_session_2026_12_27() {
    // 2026-12-27 P0-3：节目单改名（6.3 applyPlanName 对位）
    let (root, mut core) = temp_core("plan_name");
    let old = core.plan().name.clone();
    // 空名报错，不改
    assert!(core
        .dispatch(Cmd::PlanSetName { name: "   ".into() })
        .is_err());
    assert_eq!(core.plan().name, old);
    // 旧夹具当前场次是 pack 场次（没有 sessions/<id>.json）：退回改 plan.name + 同步索引名字，仍要成功，可撤销
    core.dispatch(Cmd::PlanSetName {
        name: "  改名后的节目单  ".into(),
    })
    .unwrap();
    assert_eq!(core.plan().name, "改名后的节目单");
    assert!(core.is_dirty());
    core.dispatch(Cmd::Undo).unwrap();
    assert_eq!(core.plan().name, old);
    // 有场次：沿用 session.rename 口径（场次索引 + 场次文件 + plan.name 一起改）
    core.dispatch(Cmd::SessionNew {
        name: "场次甲".into(),
    })
    .unwrap();
    assert_eq!(core.plan().name, "场次甲");
    let ev = core
        .dispatch(Cmd::PlanSetName {
            name: "场次乙".into(),
        })
        .unwrap();
    assert!(
        ev.iter().any(|e| matches!(e, Event::SessionsChanged)),
        "改名后应广播 SessionsChanged: {ev:?}"
    );
    let snap = core.snapshot();
    assert_eq!(snap.plan.name, "场次乙");
    assert!(core.is_dirty());
    let cur = snap.current_session.clone().expect("当前场次");
    let meta = snap
        .sessions
        .list
        .iter()
        .find(|m| m.id == cur)
        .expect("索引里有当前场次");
    assert_eq!(meta.name, "场次乙");
    // 同名再改一次：幂等，不报错
    core.dispatch(Cmd::PlanSetName {
        name: "场次乙".into(),
    })
    .unwrap();
    assert_eq!(core.plan().name, "场次乙");
    close(root);
}

// ===== 2026-12-28 P0-1/P0-5 =====
#[test]
fn p0_1_poem_sec_ops_split_merge_delete_and_persist() {
    let (root, mut core) = temp_core("p0-1-poem");
    core.dispatch(Cmd::SessionNew {
        name: "P0-1 诗歌".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemAddSong {
        name: "测试歌".into(),
        sections: vec![
            Section {
                label: "1".into(),
                no: 1,
                lines: vec!["第一段甲".into(), "第一段乙".into()],
                extra: Default::default(),
            },
            Section {
                label: "2".into(),
                no: 2,
                lines: vec!["第二段".into()],
                extra: Default::default(),
            },
        ],
        lib: None,
    })
    .unwrap();
    let idx = core.plan().items.len() - 1;
    // 拆页：第 1 页光标处拆成两页 → 段数 2→3，正文按 before/after
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 1,
        op: "split".into(),
        text: Some("第一段甲".into()),
        after: Some("第一段乙".into()),
    })
    .unwrap();
    let it = &core.plan().items[idx];
    let secs = it.sections();
    assert_eq!(secs.len(), 3);
    assert_eq!(secs[0].lines, vec!["第一段甲"]);
    assert_eq!(secs[1].lines, vec!["第一段乙"]);
    assert_eq!(secs[2].lines, vec!["第二段"]);
    assert_eq!(core.cursor(), (idx, 2));
    // 并页：第 2 页并到上一页 → 段数 3→2，文字接回
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 2,
        op: "merge".into(),
        text: None,
        after: None,
    })
    .unwrap();
    let secs = core.plan().items[idx].sections();
    assert_eq!(secs.len(), 2);
    assert_eq!(secs[0].lines, vec!["第一段甲", "第一段乙"]);
    assert_eq!(core.cursor(), (idx, 1));
    // 下方加空白段 → 3 段
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 1,
        op: "addBlank".into(),
        text: None,
        after: None,
    })
    .unwrap();
    assert_eq!(core.plan().items[idx].sections().len(), 3);
    // 删除第 2 空白页 → 2 段
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 2,
        op: "delete".into(),
        text: None,
        after: None,
    })
    .unwrap();
    assert_eq!(core.plan().items[idx].sections().len(), 2);
    // 粘贴歌词：诗歌原段不动，在下面新开一段
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 1,
        op: "paste".into(),
        text: Some("粘贴一\n粘贴二".into()),
        after: None,
    })
    .unwrap();
    let secs = core.plan().items[idx].sections();
    assert_eq!(secs.len(), 3);
    assert_eq!(secs[0].lines, vec!["第一段甲", "第一段乙"]);
    assert_eq!(secs[1].lines, vec!["粘贴一", "粘贴二"]);
    // 保存重开仍在
    core.dispatch(Cmd::SessionSave).unwrap();
    let paths = Paths::load(&root).unwrap();
    let mut again = AppCore::new(Store::open(paths).unwrap()).unwrap();
    let sid = again.sessions().current.clone().unwrap();
    again.dispatch(Cmd::SessionOpen { id: sid }).unwrap();
    let it2 = again
        .plan()
        .items
        .iter()
        .find(|x| x.get_str("name") == Some("测试歌"))
        .unwrap();
    assert_eq!(it2.sections().len(), 3);
    assert_eq!(it2.sections()[1].lines, vec!["粘贴一", "粘贴二"]);
    close(root);
}

#[test]
fn p0_1_text_split_merge_and_bounds() {
    let (root, mut core) = temp_core("p0-1-text");
    core.dispatch(Cmd::SessionNew {
        name: "P0-1 文本".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemAddText {
        name: "通知".into(),
        lines: vec!["甲乙".into(), "丙".into()],
    })
    .unwrap();
    let idx = core.plan().items.len() - 1;
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 0,
        op: "split".into(),
        text: Some("甲".into()),
        after: Some("乙".into()),
    })
    .unwrap();
    let lines = core.plan().items[idx].get_array("lines").unwrap();
    assert_eq!(
        lines
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["甲", "乙", "丙"]
    );
    core.dispatch(Cmd::ItemSecOp {
        index: idx,
        page: 2,
        op: "merge".into(),
        text: Some("丙".into()),
        after: None,
    })
    .unwrap();
    let lines = core.plan().items[idx].get_array("lines").unwrap();
    assert_eq!(
        lines
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["甲", "乙\n丙"]
    );
    // 非法操作被拒：文本第 1 页上面没有页 → 不能合并；第一页不能拆（无歌名页概念但 idx0 是首行可拆，这里改用歌名页语义的诗歌验证）
    assert!(core
        .dispatch(Cmd::ItemSecOp {
            index: idx,
            page: 0,
            op: "merge".into(),
            text: None,
            after: None
        })
        .unwrap_err()
        .to_string()
        .contains("合并"));
    close(root);
}

#[test]
fn p0_3_adopt_mylib_new_reuse_and_bound_guard() {
    let (root, mut core) = temp_core("p0-3-adopt");
    core.dispatch(Cmd::SessionNew {
        name: "P0-3".into(),
    })
    .unwrap();
    let sec = |lines: Vec<&str>| {
        vec![Section {
            label: String::new(),
            no: 1,
            lines: lines.into_iter().map(String::from).collect(),
            extra: Default::default(),
        }]
    };
    // 1) 新歌：新建到当前自建库并挂接 songId/songLib，后续改词回写我的歌库
    core.dispatch(Cmd::ItemAddSong {
        name: "临场新歌".into(),
        sections: sec(vec!["原词"]),
        lib: None,
    })
    .unwrap();
    let idx = core.plan().items.len() - 1;
    let ev = core
        .dispatch(Cmd::ItemAdoptMylib {
            index: idx,
            lib: Some("P0自建库".into()),
        })
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::Toast { text, .. } if text.contains("已存进"))));
    let sid = core.plan().items[idx]
        .get("songId")
        .and_then(|v| v.as_i64())
        .unwrap();
    assert_eq!(core.plan().items[idx].get_str("songLib"), Some("P0自建库"));
    let my = core.mylib().unwrap();
    assert!(my["songs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"].as_i64() == Some(sid) && s["lib"] == "P0自建库"));
    core.dispatch(Cmd::ItemSetText {
        index: idx,
        page: 1,
        text: "改后词".into(),
    })
    .unwrap();
    let my = core.mylib().unwrap();
    let song = my["songs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"].as_i64() == Some(sid))
        .unwrap();
    assert_eq!(song["sections"][0]["lines"][0], "改后词");
    let err = core
        .dispatch(Cmd::ItemAdoptMylib {
            index: idx,
            lib: None,
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("已经有歌库出处"));

    // 2) 同名 1 首：复用我的歌库里那首改词并挂接，不新建重复歌
    core.dispatch(Cmd::SongAdd {
        name: "旧歌同名".into(),
        sections: sec(vec!["旧词"]),
        lib: Some("默认歌库".into()),
    })
    .unwrap();
    let before = core.mylib().unwrap()["songs"].as_array().unwrap().len();
    core.dispatch(Cmd::ItemAddSong {
        name: "旧歌同名".into(),
        sections: sec(vec!["前台改过的词"]),
        lib: None,
    })
    .unwrap();
    let idx2 = core.plan().items.len() - 1;
    let ev = core
        .dispatch(Cmd::ItemAdoptMylib {
            index: idx2,
            lib: None,
        })
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::Toast { text, .. } if text.contains("已更新"))));
    let my = core.mylib().unwrap();
    let arr = my["songs"].as_array().unwrap();
    assert_eq!(arr.len(), before);
    let same: Vec<_> = arr.iter().filter(|s| s["name"] == "旧歌同名").collect();
    assert_eq!(same.len(), 1);
    assert_eq!(same[0]["sections"][0]["lines"][0], "前台改过的词");
    assert_eq!(
        core.plan().items[idx2]
            .get("songId")
            .and_then(|v| v.as_i64()),
        same[0]["id"].as_i64()
    );

    // 3) 内置歌库出处：存前台被拒，不误覆盖同名我的歌库歌曲
    core.dispatch(Cmd::ItemAddSong {
        name: "旧歌同名".into(),
        sections: sec(vec!["内置词"]),
        lib: Some("内置歌库".into()),
    })
    .unwrap();
    let idx3 = core.plan().items.len() - 1;
    assert!(core.plan().items[idx3].get("songId").is_none());
    assert_eq!(core.plan().items[idx3].get_str("songLib"), Some("内置歌库"));
    let err = core
        .dispatch(Cmd::ItemAdoptMylib {
            index: idx3,
            lib: None,
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("已经有歌库出处"));
    close(root);
}

#[test]
fn p0_5_session_copy_is_deep_independent_and_cover_writes_clears() {
    let (root, mut core) = temp_core("p0-5-copy");
    // 先用真实新场次做母本（fixture 的旧索引可能指向不存在文件）
    core.dispatch(Cmd::SessionNew {
        name: "母场次".into(),
    })
    .unwrap();
    core.dispatch(Cmd::ItemAddText {
        name: "原内容".into(),
        lines: vec!["原第一行".into(), "原第二行".into()],
    })
    .unwrap();
    core.dispatch(Cmd::SessionSave).unwrap();
    let orig_id = core.sessions().current.clone().unwrap();
    let before_sessions = core.sessions().list.len();
    let orig_name = core.plan().name.clone();
    // 复制场次 → 新增一场，名字「源名 副本」，当前切到副本
    let ev = core
        .dispatch(Cmd::SessionCopy {
            id: orig_id.clone(),
            name: None,
        })
        .unwrap();
    assert!(ev.iter().any(|e| matches!(e, Event::SessionsChanged)));
    let copy_id = core.sessions().current.clone().unwrap();
    assert_ne!(orig_id, copy_id);
    assert_eq!(core.sessions().list.len(), before_sessions + 1);
    assert_eq!(core.plan().name, format!("{orig_name} 副本"));
    // 副本改第 0 项（文本）第 1 页文字 → 不影响原场次
    let copy_index = core.plan().items.len() - 1;
    core.dispatch(Cmd::ItemSetText {
        index: copy_index,
        page: 0,
        text: "副本里改过".into(),
    })
    .unwrap();
    assert_eq!(
        core.plan().items[copy_index].get_array("lines").unwrap()[0].as_str(),
        Some("副本里改过")
    );
    core.dispatch(Cmd::SessionOpen {
        id: orig_id.clone(),
    })
    .unwrap();
    assert_eq!(
        core.plan().items[copy_index].get_array("lines").unwrap()[0].as_str(),
        Some("原第一行")
    );
    assert_eq!(core.plan().name, orig_name);
    // 封面：写 bytes → index.thumb=thumbs/<id>.jpg、thumbAt 有值、文件存在；清封面 → 文件删除、thumb 空、thumbAt 去掉
    let out = core
        .set_session_cover_jpeg(&copy_id, &[1u8, 2, 3, 4])
        .unwrap();
    assert_eq!(
        out["thumb"],
        "thumbs/s-evil.jpg".replace("s-evil", &copy_id).as_str()
    );
    let thumb_path = root
        .join("data")
        .join("sessions")
        .join("thumbs")
        .join(format!("{copy_id}.jpg"));
    assert!(thumb_path.is_file());
    let meta = core
        .sessions()
        .list
        .iter()
        .find(|m| m.id == copy_id)
        .unwrap();
    assert_eq!(
        meta.thumb.as_deref(),
        Some(format!("thumbs/{copy_id}.jpg").as_str())
    );
    assert!(meta.extra.get("thumbAt").is_some());
    core.clear_session_cover(&copy_id).unwrap();
    assert!(!thumb_path.is_file());
    let meta = core
        .sessions()
        .list
        .iter()
        .find(|m| m.id == copy_id)
        .unwrap();
    assert_eq!(meta.thumb.as_deref(), Some(""));
    assert!(meta.extra.get("thumbAt").is_none());
    close(root);
}

#[test]
fn p1_item_cd_reset_marks_cd_start_without_dirty_and_rejects_non_countdown() {
    let (root, mut core) = temp_core("p1-cd");
    let plan = json!({
        "name": "倒计时测试",
        "items": [
            {"type": "countdown", "name": "聚会倒计时", "secs": 600},
            {"type": "text", "name": "普通文本", "lines": ["哈利路亚"]}
        ]
    });
    core.dispatch(Cmd::PlanReplace { plan }).unwrap();
    let dirty_before = core.snapshot().dirty;
    let ev = core
        .dispatch(Cmd::ItemCdReset {
            item: 0,
            start_ms: Some(1_000_000),
        })
        .unwrap();
    assert!(!ev.is_empty(), "重置倒计时应发出刷新事件");
    let snap = core.snapshot();
    assert_eq!(
        snap.plan.items[0].get("cdStart").and_then(|v| v.as_i64()),
        Some(1_000_000)
    );
    assert_eq!(
        snap.plan.items[0].get("secs").and_then(|v| v.as_i64()),
        Some(600),
        "原秒数必须原样保留"
    );
    assert_eq!(snap.dirty, dirty_before, "倒计时重置是运行态，不应置 dirty");
    // 非倒计时项 / 越界项必须报错
    assert!(core
        .dispatch(Cmd::ItemCdReset {
            item: 1,
            start_ms: Some(1)
        })
        .is_err());
    assert!(core
        .dispatch(Cmd::ItemCdReset {
            item: 99,
            start_ms: Some(1)
        })
        .is_err());
    close(root);
}

#[test]
fn p1_append_imported_plan_appends_to_tail_and_keeps_existing() {
    let (root, mut core) = temp_core("p1-append");
    let before_len = core.plan().items.len();
    let before_name = core.plan().name.clone();
    let before_first = core.plan().items[0].name().to_string();
    let incoming = json!({
        "name": "应被忽略的导入名",
        "items": [
            {"type": "text", "name": "追加一", "lines": ["第一行"]},
            {"type": "text", "name": "追加二", "lines": ["第二行"]}
        ]
    });
    let (added, total, ev) = core
        .append_imported_plan(&incoming, "导入提示名", "test")
        .unwrap();
    assert_eq!(added, 2);
    assert_eq!(total, before_len + 2);
    assert!(!ev.is_empty(), "追加后应发出刷新事件");
    let snap = core.snapshot();
    assert_eq!(snap.plan.items.len(), before_len + 2);
    assert_eq!(snap.plan.name, before_name, "追加不得改当前场次名");
    assert_eq!(
        snap.plan.items[0].name(),
        before_first,
        "原有节目项必须原样保留"
    );
    assert_eq!(snap.plan.items[before_len].name(), "追加一");
    assert_eq!(snap.plan.items[before_len + 1].name(), "追加二");
    assert_eq!(snap.item_index, before_len.min(total - 1));
    // 空节目单报错
    let empty = json!({"name": "空", "items": []});
    assert!(core.append_imported_plan(&empty, "hint", "test").is_err());
    close(root);
}

#[test]
fn song_face_template_applies_free_blocks_and_unifies_font() {
    let (root, mut core) = temp_core("song-face");
    // 复制一份 6.3 式带 face 的歌曲模板：正文/标题字体故意不同，看套用后是否统一成正文一种
    let mut t = core
        .templates()
        .iter()
        .find(|t| t.kind == "song")
        .unwrap()
        .clone();
    t.id = 0;
    t.name = "E2E带脸歌曲模板".into();
    t.fixed = Some(false);
    t.custom = Some(true);
    t.langs.get_mut("zh").unwrap().body.font = Some("KaiTi".into());
    t.langs.get_mut("zh").unwrap().title.font = Some("SimHei".into());
    t.extra.insert(
        "face".into(),
        json!({
            "blocks": [
                {"type":"text","role":"title","text":"占位","font":"Arial","x":1.0,"y":2.0,"w":98.0,"fs":7.0,"lh":1.2,"align":"center","color":"#ffffff"},
                {"type":"text","role":"body","text":"占位","font":"Arial","x":0.0,"y":20.0,"w":100.0,"fs":6.0,"lh":1.3,"align":"left","color":"#ffee00"},
                {"type":"shape","role":"deco","x":5.0,"y":5.0,"w":10.0,"h":3.0}
            ]
        }),
    );
    core.dispatch(Cmd::TplSave { template: t }).unwrap();
    let tpl_id = core
        .templates()
        .iter()
        .find(|t| t.name == "E2E带脸歌曲模板")
        .unwrap()
        .id;

    let before = core.plan().item_count();
    let sec = Section {
        label: "主歌".into(),
        no: 1,
        lines: vec!["第一句歌词".into(), "第二句歌词".into()],
        extra: Default::default(),
    };
    core.dispatch(Cmd::ItemAddSong {
        name: "E2E带脸歌".into(),
        lib: None,
        sections: vec![sec],
    })
    .unwrap();
    let idx = before;
    // 套前：新歌无 blocks/layout
    assert!(core.plan().item(idx).unwrap().get("blocks").is_none());
    core.dispatch(Cmd::ItemSetTpl {
        index: idx,
        tpl: "E2E带脸歌曲模板".into(),
    })
    .unwrap();
    let it = core.plan().item(idx).unwrap();
    assert_eq!(it.get_str("tpl"), Some("E2E带脸歌曲模板"));
    assert_eq!(it.get("tplId").and_then(|v| v.as_i64()), Some(tpl_id));
    assert_eq!(it.get_str("layout"), Some("free"));
    assert_eq!(it.get_str("tplLayout"), None, "tplLayout 是 bool");
    assert_eq!(it.get("tplLayout").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(it.get("tplEdited").and_then(|v| v.as_bool()), Some(false));
    let blocks = it.get_array("blocks").unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(
        blocks[0].get("text").and_then(|v| v.as_str()),
        Some("E2E带脸歌")
    );
    assert_eq!(
        blocks[1].get("text").and_then(|v| v.as_str()),
        Some("第一句歌词\n第二句歌词")
    );
    assert_eq!(
        blocks[0].get("font").and_then(|v| v.as_str()),
        Some("KaiTi")
    );
    assert_eq!(
        blocks[1].get("font").and_then(|v| v.as_str()),
        Some("KaiTi")
    );
    assert_eq!(
        blocks[2].get("w").and_then(|v| v.as_f64()),
        Some(10.0),
        "非文字块原样保留"
    );
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("font"))
            .and_then(|v| v.as_str()),
        Some("KaiTi")
    );
    assert_eq!(
        it.get("titleStyle")
            .and_then(|s| s.get("font"))
            .and_then(|v| v.as_str()),
        Some("KaiTi")
    );
    assert_eq!(
        it.get("style")
            .and_then(|s| s.get("scale"))
            .and_then(|v| v.as_f64()),
        Some(1.0)
    );
    // 页数仍按 poem 歌曲口径：歌名页 + 1 段 = 2 页；显示层取逐页字块，歌名页标题=歌名、歌词页正文=首段
    assert_eq!(it.page_count(), 2);
    let pc0 = hc_model::page::page_content(core.plan(), idx, 0).unwrap();
    let t0 = pc0
        .blocks
        .iter()
        .find(|b| b.role() == "title")
        .and_then(|b| b.fields.get("text").and_then(|v| v.as_str()))
        .unwrap_or("");
    assert_eq!(t0, "E2E带脸歌");
    let pc1 = hc_model::page::page_content(core.plan(), idx, 1).unwrap();
    let body1 = pc1
        .blocks
        .iter()
        .find(|b| b.role() == "body")
        .and_then(|b| b.fields.get("text").and_then(|v| v.as_str()))
        .unwrap_or("");
    assert!(
        body1.contains("第一句歌词") && body1.contains("第二句歌词"),
        "{body1}"
    );
    // 6.3：套模板后改样式 → style 写入且 tplEdited=true，模板引用保留
    let st: Style = serde_json::from_str(r##"{"color":"#ffee00"}"##).unwrap();
    core.dispatch(Cmd::StyleSet {
        item: idx,
        target: StyleTarget::Body,
        style: st,
    })
    .unwrap();
    let it2 = core.plan().item(idx).unwrap();
    assert_eq!(it2.get("tplEdited").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(it2.tpl(), Some("E2E带脸歌曲模板"));
    assert_eq!(
        it2.get("style")
            .and_then(|s| s.get("color"))
            .and_then(|v| v.as_str()),
        Some("#ffee00")
    );
    close(root);
}

#[test]
fn template_errors_align_with_63_wording() {
    let (root, mut core) = temp_core("tpl-err");
    // 普通文本：提示含 普通文本/媒体
    let before = core.plan().item_count();
    core.dispatch(Cmd::ItemAddText {
        name: "E2E普通通知".into(),
        lines: vec!["a".into()],
    })
    .unwrap();
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: before,
            tpl: "999".into(),
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("普通文本/媒体"), "{e}");

    // 经文套歌曲专用模板：跨类型拒绝，文案含 歌曲模板 与 经文
    let mut song_tpl = core
        .templates()
        .iter()
        .find(|t| t.kind == "song")
        .unwrap()
        .clone();
    song_tpl.id = 0;
    song_tpl.name = "只给歌曲的模板".into();
    song_tpl.fixed = Some(false);
    song_tpl.custom = Some(true);
    core.dispatch(Cmd::TplSave { template: song_tpl }).unwrap();
    let b = core.plan().item_count();
    core.dispatch(Cmd::ItemAddBible {
        name: "E2E经文".into(),
        verses: vec![json!({"ref":"约翰福音 3:16","t":"神爱世人"})],
    })
    .unwrap();
    let before_tpl = core.plan().item(b).unwrap().tpl().map(str::to_string);
    let e = core
        .dispatch(Cmd::ItemSetTpl {
            index: b,
            tpl: "只给歌曲的模板".into(),
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("歌曲模板"), "{e}");
    assert!(e.contains("经文"), "{e}");
    // 套用失败后经文模板身份不被改
    assert_eq!(
        core.plan().item(b).unwrap().tpl().map(str::to_string),
        before_tpl
    );
    close(root);
}

#[test]
fn save_now_trims_stale_page_arrays_and_cleans_template_residue() {
    let (root, mut core) = temp_core("save-sync");
    let before = core.plan().item_count();
    core.dispatch(Cmd::ItemAddText {
        name: "E2E分页测试".into(),
        lines: vec!["第一页".into(), "第二页".into(), "第三页".into()],
    })
    .unwrap();
    let idx = before;
    for p in 0..3 {
        core.dispatch(Cmd::PageBgSet {
            item: idx,
            page: p,
            bg: format!("D:/e2e/page-bg{p}.jpg"),
        })
        .unwrap();
    }
    // 先存一份干净基线再制造“脏内存”：多出来的逐页尾巴 + 普通文本模板残留
    let mut dirty = core.plan().clone();
    {
        let it = &mut dirty.items[idx];
        it.set(
            "pageBgs",
            json!([
                "D:/e2e/page-bg0.jpg",
                "D:/e2e/page-bg1.jpg",
                "D:/e2e/page-bg2.jpg",
                "STALE1",
                "STALE2"
            ]),
        );
        it.set(
            "pageBgThumbs",
            json!(["T0", "T1", "T2", "STALE_T1", "STALE_T2"]),
        );
        it.set("pageThumbs", json!(["a", "b", "c", "d", "e"]));
        it.set("pageColors", json!(["", "", "", "", ""]));
        it.set("tpl", "999");
        it.set("tplId", 999);
        it.set("tplLayout", true);
    }
    core.dispatch(Cmd::PlanReplace {
        plan: serde_json::to_value(&dirty).unwrap(),
    })
    .unwrap();
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("data/plan.json")).unwrap()).unwrap();
    let disk_p = disk["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "E2E分页测试")
        .unwrap();
    let bgs = disk_p["pageBgs"].as_array().unwrap();
    assert_eq!(bgs.len(), 3, "STALE 尾巴必须截到 3: {bgs:?}");
    assert!(bgs
        .iter()
        .all(|x| !x.as_str().unwrap_or("").contains("STALE")));
    assert_eq!(disk_p["pageBgThumbs"].as_array().unwrap().len(), 3);
    assert_eq!(disk_p["pageThumbs"].as_array().unwrap().len(), 3);
    assert_eq!(
        disk_p["pageColors"].as_array().unwrap().len(),
        3,
        "空串数组也按页数裁"
    );
    assert!(
        disk_p.get("tpl").is_none(),
        "普通文本模板残留保存时清掉: {disk_p}"
    );
    assert!(disk_p.get("tplId").is_none());
    assert!(disk_p.get("tplLayout").is_none());
    // 歌曲类合法引用保留（fixture 第 10 项「普世欢腾」文本歌曲）
    let song = disk["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "普世欢腾")
        .unwrap();
    assert_eq!(song["tpl"], "999");
    close(root);
}
