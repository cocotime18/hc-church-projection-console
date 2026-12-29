//! 文件读写：data/ JSON 原子写、备份、场次、只读 sqlite
//! 规格：docs/03-模块接口.md §1.3；施工任务 P1-3/P1-4。
#![forbid(unsafe_code)]

use hc_base::err::{HcError, Result};
use hc_base::fsx;
use hc_base::paths::Paths;
use hc_model::{
    Bible, LocalMedia, MaterialFile, Plan, SessionFile, SessionsIndex, Settings, Song,
    SongStyleMap, Template,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PlanRevision {
    #[serde(default)]
    revision: i64,
    #[serde(default)]
    updated: Value,
}

#[derive(Clone)]
pub struct Store {
    paths: Paths,
}

impl Store {
    pub fn open(paths: Paths) -> Result<Store> {
        Ok(Store { paths })
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    fn data(&self, name: &str) -> PathBuf {
        self.paths.data_root.join(name)
    }

    fn sessions_dir(&self) -> PathBuf {
        self.paths.data_root.join("sessions")
    }

    pub fn session_path(&self, id: &str) -> PathBuf {
        self.sessions_dir().join(format!("{id}.json"))
    }

    // ---- plan ----
    pub fn load_plan(&self) -> Result<Plan> {
        fsx::read_json(&self.paths.plan_file())
    }

    /// 写 `plan.json`：先备份 `plan.bak.json`，再原子写，最后 revision+1。
    pub fn save_plan(&self, plan: &Plan) -> Result<()> {
        fsx::write_json_atomic(&self.paths.plan_file(), plan, true)?;
        self.bump_revision()?;
        Ok(())
    }

    pub fn load_revision(&self) -> Result<i64> {
        let path = self.data("plan-revision.json");
        if !path.is_file() {
            return Ok(0);
        }
        let rev: PlanRevision = fsx::read_json(&path)?;
        Ok(rev.revision)
    }

    fn bump_revision(&self) -> Result<()> {
        let rev = PlanRevision {
            revision: self.load_revision()? + 1,
            updated: Value::String(hc_base::time::now_local()),
        };
        fsx::write_json_atomic(&self.data("plan-revision.json"), &rev, false)
    }

    // ---- 配置类 ----
    pub fn load_templates(&self) -> Result<Vec<Template>> {
        fsx::read_json(&self.data("templates.json"))
    }
    pub fn save_templates(&self, t: &[Template]) -> Result<()> {
        fsx::write_json_atomic(&self.data("templates.json"), &t.to_vec(), true)
    }

    pub fn load_settings(&self) -> Result<Settings> {
        fsx::read_json(&self.data("settings.json"))
    }
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        fsx::write_json_atomic(&self.data("settings.json"), s, true)
    }

    /// B4：投影开关/显示器持久化（`data/display.json`，旧版 DISP_FILE{on,monitor} 对照）。
    pub fn load_display_state(&self) -> Value {
        let p = self.data("display.json");
        if !p.is_file() {
            return serde_json::json!({"on": false, "monitor": null});
        }
        fsx::read_json(&p).unwrap_or_else(|_| serde_json::json!({"on": false, "monitor": null}))
    }
    pub fn save_display_state(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.data("display.json"), v, true)
    }

    pub fn load_local_media(&self) -> Result<LocalMedia> {
        fsx::read_json(&self.data("local-media.json"))
    }
    pub fn save_local_media(&self, m: &LocalMedia) -> Result<()> {
        fsx::write_json_atomic(&self.data("local-media.json"), m, true)
    }

    pub fn load_songstyle(&self) -> Result<SongStyleMap> {
        fsx::read_json(&self.data("songstyle.json"))
    }
    pub fn save_songstyle(&self, m: &SongStyleMap) -> Result<()> {
        fsx::write_json_atomic(&self.data("songstyle.json"), m, true)
    }

    pub fn load_tags(&self) -> Result<Value> {
        fsx::read_json(&self.data("tags.json"))
    }
    pub fn save_tags(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.data("tags.json"), v, true)
    }

    // ---- 场次 ----
    pub fn load_sessions_index(&self) -> Result<SessionsIndex> {
        fsx::read_json(&self.sessions_dir().join("index.json"))
    }
    pub fn save_sessions_index(&self, idx: &SessionsIndex) -> Result<()> {
        fsx::write_json_atomic(&self.sessions_dir().join("index.json"), idx, true)
    }
    pub fn load_session(&self, id: &str) -> Result<SessionFile> {
        fsx::read_json(&self.session_path(id))
    }
    pub fn save_session(&self, s: &SessionFile) -> Result<()> {
        fsx::write_json_atomic(&self.session_path(&s.id), s, false)
    }
    pub fn delete_session(&self, id: &str) -> Result<()> {
        let path = self.session_path(id);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(HcError::io_at(&path, e)),
        }
    }

    // ---- 资料库 ----
    pub fn load_songs(&self) -> Result<Vec<Song>> {
        fsx::read_json(&self.data("songs.json"))
    }
    pub fn save_songs(&self, s: &[Song]) -> Result<()> {
        fsx::write_json_atomic(&self.data("songs.json"), &s.to_vec(), true)
    }

    pub fn load_bible(&self) -> Result<Bible> {
        fsx::read_json(&self.data("bible.json"))
    }

    /// 我的歌库文件：旧版口径——内容根 `content/library/mylib.json` 存在就用它（6900+ 首），否则用 `data/mylib.json`。
    fn mylib_file(&self) -> PathBuf {
        let lib = self
            .paths
            .root
            .join("content")
            .join("library")
            .join("mylib.json");
        if lib.is_file() {
            return lib;
        }
        self.data("mylib.json")
    }

    /// 我的歌库 `mylib.json`（旧结构 `{libs:[], songs:[]}`；缺文件给默认空库）。
    pub fn load_mylib(&self) -> Result<Value> {
        let path = self.mylib_file();
        if !path.is_file() {
            return Ok(serde_json::json!({"libs": [], "songs": []}));
        }
        fsx::read_json(&path)
    }
    pub fn save_mylib(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.mylib_file(), v, true)
    }

    pub fn load_materials(&self) -> Result<MaterialFile> {
        fsx::read_json(&self.data("materials.json"))
    }
    pub fn save_materials(&self, m: &MaterialFile) -> Result<()> {
        fsx::write_json_atomic(&self.data("materials.json"), m, true)
    }

    pub fn load_backgrounds(&self) -> Result<Vec<String>> {
        fsx::read_json(&self.data("backgrounds.json"))
    }
    pub fn load_backgrounds_registry(&self) -> Result<Value> {
        fsx::read_json(&self.data("backgrounds-registry.json"))
    }

    // ---- 组合 / 状态 ----
    pub fn load_combos(&self) -> Result<Value> {
        let path = self.data("combos.json");
        if !path.is_file() {
            return Ok(Value::Array(Vec::new()));
        }
        fsx::read_json(&path)
    }
    pub fn save_combos(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.data("combos.json"), v, true)
    }

    pub fn read_prompter_state(&self) -> Result<Value> {
        fsx::read_json(&self.data("prompter-state.json"))
    }
    pub fn write_prompter_state(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.data("prompter-state.json"), v, false)
    }
    pub fn write_live_state(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.data("live-state.json"), v, false)
    }
    pub fn write_api_json(&self, v: &Value) -> Result<()> {
        fsx::write_json_atomic(&self.data("api.json"), v, false)
    }

    /// 只读打开旧 `hc-console.sqlite`（文件不存在返回 `None`）。
    pub fn doc_db(&self) -> Result<Option<rusqlite::Connection>> {
        let path = self.data("hc-console.sqlite");
        if !path.is_file() {
            return Ok(None);
        }
        let conn = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| HcError::Invalid(format!("sqlite {}: {e}", path.display())))?;
        Ok(Some(conn))
    }

    /// 数据目录（供调用方拼其它文件路径）。
    pub fn data_root(&self) -> &Path {
        &self.paths.data_root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_store(tag: &str) -> (PathBuf, Store) {
        let root = std::env::temp_dir().join(format!("hc-store-{tag}-{}", hc_base::ids::now_ms()));
        let data = root.join("data");
        std::fs::create_dir_all(data.join("sessions")).unwrap();
        std::fs::write(
            root.join("hc.paths.json"),
            r#"{"dataRoot":"./data","fontsRoot":"./content","assetsRoot":"./assets","legacyMediaRoot":"D:/date","uiWebRoot":"./ui-web"}"#,
        )
        .unwrap();
        let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
        for ent in std::fs::read_dir(&fx).unwrap().flatten() {
            let name = ent.file_name();
            let src = ent.path();
            if src.is_dir() {
                for sub in std::fs::read_dir(&src).unwrap().flatten() {
                    std::fs::copy(sub.path(), data.join(&name).join(sub.file_name())).unwrap();
                }
            } else {
                std::fs::copy(&src, data.join(&name)).unwrap();
            }
        }
        let paths = Paths::load(&root).unwrap();
        (root, Store::open(paths).unwrap())
    }

    #[test]
    fn load_all_files_from_old_fixture() {
        let (root, store) = temp_store("load");
        assert_eq!(store.load_plan().unwrap().items.len(), 19);
        assert_eq!(store.load_templates().unwrap().len(), 2);
        assert_eq!(store.load_settings().unwrap().duck_level, 70);
        assert!(store.load_songstyle().unwrap().len() > 3);
        assert!(store.load_sessions_index().unwrap().list.len() >= 3);
        assert_eq!(store.load_songs().unwrap().len(), 354);
        assert_eq!(store.load_bible().unwrap().books.len(), 66);
        assert!(!store.load_local_media().unwrap().video.is_empty());
        assert!(!store.load_backgrounds().unwrap().is_empty());
        assert!(store.load_backgrounds_registry().unwrap().is_object());
        assert!(store.load_materials().unwrap().contains_key("items"));
        assert!(store.load_tags().unwrap().is_object());
        assert!(store.doc_db().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_plan_backs_up_and_bumps_revision() {
        let (root, store) = temp_store("save");
        let orig: Value =
            serde_json::from_str(&std::fs::read_to_string(store.paths().plan_file()).unwrap())
                .unwrap();
        let before_rev = store.load_revision().unwrap();
        let mut plan = store.load_plan().unwrap();
        plan.name = "新名字".into();
        store.save_plan(&plan).unwrap();

        // 备份是旧内容
        let bak: Value = serde_json::from_str(
            &std::fs::read_to_string(store.paths().data_root.join("plan.bak.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(bak, orig);
        // 现值是新内容
        let cur = store.load_plan().unwrap();
        assert_eq!(cur.name, "新名字");
        // revision +1
        assert_eq!(store.load_revision().unwrap(), before_rev + 1);
        // 无临时文件残留
        let leftovers: Vec<_> = std::fs::read_dir(&store.paths().data_root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn session_crud() {
        let (root, store) = temp_store("sess");
        let idx = store.load_sessions_index().unwrap();
        let first = idx
            .list
            .iter()
            .find(|m| store.session_path(&m.id).is_file())
            .expect("fixture 里应有场次文件")
            .id
            .clone();
        let mut sf = store.load_session(&first).unwrap();
        sf.name = "改名场次".into();
        store.save_session(&sf).unwrap();
        assert_eq!(store.load_session(&first).unwrap().name, "改名场次");
        store.delete_session(&first).unwrap();
        assert!(store.load_session(&first).is_err());
        // 删不存在的场次不报错
        store.delete_session("no-such-id").unwrap();
        // combos 缺省是空数组
        assert_eq!(store.load_combos().unwrap(), json!([]));
        store
            .save_combos(&json!([{"name":"x","sections":[]}]))
            .unwrap();
        assert_eq!(store.load_combos().unwrap()[0]["name"], "x");
        let _ = std::fs::remove_dir_all(&root);
    }
}
