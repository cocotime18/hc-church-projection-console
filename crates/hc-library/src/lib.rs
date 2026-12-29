//! 歌库 / 经文库 / 素材 / 字体索引与搜索（docs/03 §1.9、docs/07 §3）
//! 施工任务：P2-7 所需最小版（歌库搜索、经文速查/章节）；素材/字体/扫描在 P9-2 补齐。
//! P9-2：新增 [`bg`]（背景清单/登记表）、[`materials`]（素材库读写 + 扫描）、[`fonts`]（字体列表 / 单字体导出 / 字体包 zip）。
#![forbid(unsafe_code)]

pub mod bg;
pub mod fonts;
pub mod materials;
pub mod songlib;

use hc_base::err::{HcError, Result};
use hc_model::{Bible, BibleBook, Plan, Song};
use hc_store::Store;
use serde_json::{json, Value};

/// 旧版式拼音首字母表（照抄旧 `01-core-p1.js` 的 BIBLE_PY，书卷 id 1..66）。
const BIBLE_PY: [&[&str]; 66] = [
    &["csj"],
    &["caj"],
    &["lwj"],
    &["msj"],
    &["smj"],
    &["ysyj"],
    &["ssj"],
    &["ldj"],
    &["smrjs", "smes"],
    &["smrjx", "smex"],
    &["lwjs"],
    &["lwjx"],
    &["ldzs"],
    &["ldzx"],
    &["yslj"],
    &["nxmj"],
    &["ystj"],
    &["ybj"],
    &["sp", "spl"],
    &["zy"],
    &["cds"],
    &["yg"],
    &["ysys"],
    &["ylms"],
    &["ylmag"],
    &["yxjs"],
    &["dyls"],
    &["hxas", "hxa"],
    &["yes", "yjs"],
    &["ams"],
    &["ebdys"],
    &["yns"],
    &["mjs"],
    &["nhs"],
    &["hbgs"],
    &["xfys"],
    &["hgs"],
    &["sjlys"],
    &["mljs"],
    &["mtfy", "mt"],
    &["mkfy", "mk"],
    &["ljfy", "lj"],
    &["yhfy", "yh"],
    &["stxz"],
    &["lms"],
    &["gldqs", "gldq"],
    &["gldhs", "gldh"],
    &["jlts"],
    &["yfss"],
    &["flbs"],
    &["glxs"],
    &["tslnjqs", "tsq"],
    &["tslnjhs", "tsh"],
    &["tmtqs", "tmtq"],
    &["tmths", "tmth"],
    &["tds"],
    &["flms"],
    &["xbls"],
    &["ygs"],
    &["bdqs"],
    &["bdhs"],
    &["yhys"],
    &["yhes"],
    &["yhss"],
    &["yds"],
    &["qsl"],
];

#[derive(Debug, Clone, PartialEq)]
pub struct SongHit {
    pub id: i64,
    pub name: String,
    /// 命中的歌词行（歌名命中则为 None）。
    pub line: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BibleEntry {
    pub ch: u32,
    pub v: i64,
    pub t: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BibleRef {
    pub book_id: i64,
    pub book: String,
    pub ch1: u32,
    pub v1: i64,
    pub ch2: u32,
    pub v2: i64,
    pub whole: bool,
    pub text: String,
    pub entries: Vec<BibleEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BibleHit {
    pub book: String,
    pub ch: u32,
    pub v: i64,
    pub t: String,
}

pub struct Library {
    store: Store,
    songs: Option<Vec<Song>>,
    bible: Option<Bible>,
}

impl Library {
    pub fn load(store: &Store) -> Result<Library> {
        Ok(Library {
            store: store.clone(),
            songs: None,
            bible: None,
        })
    }

    fn songs_mut(&mut self) -> Result<&mut Vec<Song>> {
        if self.songs.is_none() {
            self.songs = Some(self.store.load_songs()?);
        }
        self.songs
            .as_mut()
            .ok_or_else(|| HcError::Invalid("歌库未加载".into()))
    }

    fn bible_loaded(&mut self) -> Result<&Bible> {
        if self.bible.is_none() {
            self.bible = Some(self.store.load_bible()?);
        }
        self.bible
            .as_ref()
            .ok_or_else(|| HcError::Invalid("圣经库未加载".into()))
    }

    pub fn song_count(&mut self) -> Result<usize> {
        Ok(self.songs_mut()?.len())
    }

    /// 搜歌：歌名或任意歌词行包含 `q`（忽略大小写）。
    pub fn search_songs(&mut self, q: &str) -> Result<Vec<SongHit>> {
        let ql = q.trim().to_lowercase();
        if ql.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for s in self.songs_mut()?.iter() {
            let name_hit = s.name.to_lowercase().contains(&ql);
            let line = s
                .sections
                .iter()
                .flat_map(|sec| sec.lines.iter())
                .find(|l| l.to_lowercase().contains(&ql))
                .cloned();
            if name_hit || line.is_some() {
                out.push(SongHit {
                    id: s.id,
                    name: s.name.clone(),
                    line,
                });
                if out.len() >= 100 {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub fn song(&mut self, id: i64) -> Result<Option<Song>> {
        Ok(self.songs_mut()?.iter().find(|s| s.id == id).cloned())
    }

    pub fn song_by_name(&mut self, name: &str) -> Result<Option<Song>> {
        Ok(self.songs_mut()?.iter().find(|s| s.name == name).cloned())
    }

    pub fn song_tree(&mut self) -> Result<Vec<(i64, String)>> {
        Ok(self
            .songs_mut()?
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect())
    }

    pub fn bible_books(&mut self) -> Result<Vec<BibleBook>> {
        Ok(self.bible_loaded()?.books.clone())
    }

    /// 取某卷某章 `[(节号, 经文)]`；`book` 可传全名/简称/拼音首字母。
    pub fn bible_chapter(&mut self, book: &str, ch: u32) -> Result<Vec<(i64, String)>> {
        let b = self.bible_loaded()?;
        let bk = find_book(b, book).ok_or_else(|| HcError::NotFound(format!("书卷 {book}")))?;
        b.verses
            .get(&format!("{}-{}", bk.id, ch))
            .cloned()
            .ok_or_else(|| HcError::NotFound(format!("{} {ch} 章", bk.name)))
    }

    /// 经文速查（docs/07 §3）：`约3:16` / `诗23` / `mljs3 1 16` / `mljs3-4` / `mljs3:1-4:6`。
    /// 无冒号无空格的 `约316` 明确**不解析**。
    pub fn resolve_bible_ref(&mut self, input: &str) -> Result<BibleRef> {
        let b = self.bible_loaded()?;
        parse_bible_ref(b, input)
            .ok_or_else(|| HcError::Invalid(format!("经文引用解析不了：{input}")))
    }

    pub fn search_verses(&mut self, kw: &str, limit: usize) -> Result<Vec<BibleHit>> {
        let kw = kw.trim().to_lowercase();
        if kw.is_empty() {
            return Ok(Vec::new());
        }
        let b = self.bible_loaded()?;
        let mut out = Vec::new();
        for bk in &b.books {
            for ch in 1..=bk.chapters {
                if let Some(arr) = b.verses.get(&format!("{}-{ch}", bk.id)) {
                    for (v, t) in arr {
                        if t.to_lowercase().contains(&kw) {
                            out.push(BibleHit {
                                book: bk.name.clone(),
                                ch,
                                v: *v,
                                t: t.clone(),
                            });
                            if out.len() >= limit {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    // ---------- P9-1：我的歌库 / 标签 / 经文库版本（旧版 14-tail-p2/p4 口径） ----------

    /// 我的歌库原文 `{libs:[], songs:[]}`。
    pub fn mylib(&self) -> Result<Value> {
        self.store.load_mylib()
    }

    /// 标签表原文 `{version, uses:[...], colors:{...}}`。
    pub fn tags(&self) -> Result<Value> {
        self.load_tags_or_default()
    }

    fn load_tags_or_default(&self) -> Result<Value> {
        match self.store.load_tags() {
            Ok(v) => Ok(v),
            Err(_) => Ok(json!({"version": 1, "uses": [], "colors": {}})),
        }
    }

    /// `tags.list`：用途清单 + 每个用途挂了几项 + 没挂的项数。
    pub fn tags_list(&self, plan: &Plan, filter: &str) -> Result<Value> {
        let t = self.load_tags_or_default()?;
        let uses: Vec<String> = t
            .get("uses")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let colors = t.get("colors").cloned().unwrap_or_else(|| json!({}));
        let mut counts = serde_json::Map::new();
        for u in &uses {
            counts.insert(u.clone(), json!(0));
        }
        let mut unset = 0usize;
        for it in &plan.items {
            let u = it.get_str("use").unwrap_or("").trim();
            if u.is_empty() {
                unset += 1;
            } else if let Some(c) = counts.get_mut(u) {
                *c = json!(c.as_i64().unwrap_or(0) + 1);
            }
        }
        Ok(json!({
            "uses": uses,
            "colors": colors,
            "counts": counts,
            "unset": unset,
            "filter": filter,
        }))
    }

    /// `tags.add {name}`：新用途追加到 uses，并按旧版调色板补一个颜色；已存在不重复加。
    pub fn tags_add(&mut self, name: &str) -> Result<Value> {
        let u = name.trim();
        if u.is_empty() {
            return Err(HcError::Invalid("要给 name（用途名）".into()));
        }
        let mut t = self.load_tags_or_default()?;
        let obj = t
            .as_object_mut()
            .ok_or_else(|| HcError::Invalid("tags.json 格式错误".into()))?;
        let uses = obj.entry("uses").or_insert_with(|| json!([]));
        let arr = uses
            .as_array_mut()
            .ok_or_else(|| HcError::Invalid("tags.uses 不是数组".into()))?;
        if !arr.iter().any(|x| x.as_str() == Some(u)) {
            arr.push(Value::String(u.to_string()));
            let idx = arr.len() % USE_PALETTE.len();
            let colors = obj.entry("colors").or_insert_with(|| json!({}));
            if let Some(c) = colors.as_object_mut() {
                c.entry(u.to_string())
                    .or_insert_with(|| Value::String(USE_PALETTE[idx].to_string()));
            }
        }
        self.store.save_tags(&t)?;
        let uses = t.get("uses").cloned().unwrap_or_else(|| json!([]));
        Ok(json!({"added": u, "uses": uses}))
    }

    /// `tags.rename {from,to}`：改 uses 与 colors（旧版：没有这个用途报错）。
    pub fn tags_rename(&mut self, from: &str, to: &str) -> Result<Value> {
        let to = to.trim();
        if from.is_empty() || to.is_empty() {
            return Err(HcError::Invalid("要给 from 和 to".into()));
        }
        let mut t = self.load_tags_or_default()?;
        let has = t
            .get("uses")
            .and_then(Value::as_array)
            .map(|a| a.iter().any(|x| x.as_str() == Some(from)))
            .unwrap_or(false);
        if !has {
            return Err(HcError::NotFound(format!("没有这个用途：{from}")));
        }
        if let Some(arr) = t.get_mut("uses").and_then(Value::as_array_mut) {
            for x in arr.iter_mut() {
                if x.as_str() == Some(from) {
                    *x = Value::String(to.to_string());
                }
            }
        }
        if let Some(colors) = t
            .as_object_mut()
            .and_then(|o| o.get_mut("colors"))
            .and_then(Value::as_object_mut)
        {
            let old = colors.remove(from);
            colors.insert(
                to.to_string(),
                old.unwrap_or_else(|| Value::String("#7a869a".into())),
            );
        }
        self.store.save_tags(&t)?;
        let uses = t.get("uses").cloned().unwrap_or_else(|| json!([]));
        Ok(json!({"from": from, "to": to, "uses": uses}))
    }

    /// `tags.del {name}`：从 uses 与 colors 删除（旧版：没有这个用途报错）。
    pub fn tags_del(&mut self, name: &str) -> Result<Value> {
        let u = name.trim();
        let mut t = self.load_tags_or_default()?;
        let has = t
            .get("uses")
            .and_then(Value::as_array)
            .map(|a| a.iter().any(|x| x.as_str() == Some(u)))
            .unwrap_or(false);
        if !has {
            return Err(HcError::NotFound(format!("没有这个用途：{u}")));
        }
        if let Some(arr) = t.get_mut("uses").and_then(Value::as_array_mut) {
            arr.retain(|x| x.as_str() != Some(u));
        }
        if let Some(colors) = t
            .as_object_mut()
            .and_then(|o| o.get_mut("colors"))
            .and_then(Value::as_object_mut)
        {
            colors.remove(u);
        }
        self.store.save_tags(&t)?;
        let uses = t.get("uses").cloned().unwrap_or_else(|| json!([]));
        Ok(json!({"removed": u, "uses": uses}))
    }

    /// `songs.add {name, lib?, sections?}`：往我的歌库加一首（同名内置/我的歌库均拒绝）。
    pub fn song_add(
        &mut self,
        name: &str,
        lib: Option<&str>,
        sections: Option<&Value>,
    ) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(HcError::Invalid("要给 name".into()));
        }
        let mut my = self.store.load_mylib()?;
        // 同名只查「我的歌库」：内置歌库同名可另存进我的歌库（控制台诗歌本窗「加入我的歌库」靠这个）
        let my_hit = my
            .get("songs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .any(|s| s.get("name").and_then(Value::as_str) == Some(name))
            })
            .unwrap_or(false);
        if my_hit {
            return Err(HcError::Invalid(format!("歌库里已经有「{name}」")));
        }
        let lib_name = lib
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("默认歌库")
            .to_string();
        let secs = norm_sections(sections)?;
        let sec_count = secs.len();
        let now = hc_base::ids::now_ms();
        let obj = my
            .as_object_mut()
            .ok_or_else(|| HcError::Invalid("mylib.json 格式错误".into()))?;
        let mut id = now;
        {
            let songs = obj.entry("songs").or_insert_with(|| json!([]));
            let arr = songs
                .as_array_mut()
                .ok_or_else(|| HcError::Invalid("mylib.songs 不是数组".into()))?;
            while arr
                .iter()
                .any(|s| s.get("id").and_then(Value::as_i64) == Some(id))
            {
                id += 1;
            }
            arr.push(json!({
                "id": id,
                "name": name,
                "lib": lib_name,
                "sections": secs,
                "at": now,
            }));
        }
        if lib_name != "默认歌库" {
            let libs = obj.entry("libs").or_insert_with(|| json!([]));
            let larr = libs
                .as_array_mut()
                .ok_or_else(|| HcError::Invalid("mylib.libs 不是数组".into()))?;
            if !larr
                .iter()
                .any(|l| l.get("name").and_then(Value::as_str) == Some(lib_name.as_str()))
            {
                larr.push(json!({"name": lib_name, "at": now}));
            }
        }
        self.store.save_mylib(&my)?;
        Ok(json!({"id": id, "name": name, "lib": lib_name, "sections": sec_count}))
    }

    /// `songs.setLyrics {id|name, sections}`：只改我的歌库里的歌（内置只读）。
    /// 返回 `(id, name, sections)`，节目单同名项同步由 core 做。
    pub fn song_set_lyrics(
        &mut self,
        id: Option<i64>,
        name: Option<&str>,
        sections: Option<&Value>,
    ) -> Result<(i64, String, Vec<Value>)> {
        let mut my = self.store.load_mylib()?;
        let secs = norm_sections(sections)?;
        let songs = my
            .get_mut("songs")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| HcError::NotFound("我的歌库里没有这首（内置歌库不能改，先用 plan.addSong {create:true} 或 songs.add 建一首）".into()))?;
        let found = songs.iter_mut().find(|s| {
            id.is_some() && s.get("id").and_then(Value::as_i64) == id
                || id.is_none() && name.is_some() && s.get("name").and_then(Value::as_str) == name
        });
        let Some(song) = found else {
            return Err(HcError::NotFound(
                "我的歌库里没有这首（内置歌库不能改，先用 plan.addSong {create:true} 或 songs.add 建一首）"
                    .into(),
            ));
        };
        let sid = song.get("id").and_then(Value::as_i64).unwrap_or(0);
        let sname = song
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(o) = song.as_object_mut() {
            o.insert("sections".into(), Value::Array(secs.clone()));
        }
        self.store.save_mylib(&my)?;
        Ok((sid, sname, secs))
    }

    /// `songs.lib.create {name}`：建自建歌库（内置歌库/默认歌库固定，不能建；重名报错）。
    pub fn song_lib_create(&mut self, name: &str) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(HcError::Invalid("要给歌库名".into()));
        }
        if name == "内置歌库" || name == "默认歌库" {
            return Err(HcError::Invalid("这两个是固定的，不能建".into()));
        }
        let mut my = self.store.load_mylib()?;
        let obj = my
            .as_object_mut()
            .ok_or_else(|| HcError::Invalid("mylib.json 格式错误".into()))?;
        let libs = obj.entry("libs").or_insert_with(|| json!([]));
        let arr = libs
            .as_array_mut()
            .ok_or_else(|| HcError::Invalid("mylib.libs 不是数组".into()))?;
        if arr
            .iter()
            .any(|l| l.get("name").and_then(Value::as_str) == Some(name))
        {
            return Err(HcError::Invalid(format!("已存在：{name}")));
        }
        arr.push(json!({"name": name, "at": hc_base::ids::now_ms()}));
        self.store.save_mylib(&my)?;
        Ok(json!({"libs": lib_names(&my)}))
    }

    /// `songs.lib.delete {name}`：删歌库，库里歌回「默认歌库」。
    pub fn song_lib_delete(&mut self, name_or_id: &str) -> Result<Value> {
        let mut my = self.store.load_mylib()?;
        let obj = my
            .as_object_mut()
            .ok_or_else(|| HcError::Invalid("mylib.json 格式错误".into()))?;
        let libs = obj.entry("libs").or_insert_with(|| json!([]));
        let arr = libs
            .as_array_mut()
            .ok_or_else(|| HcError::Invalid("mylib.libs 不是数组".into()))?;
        let pos = arr.iter().position(|l| {
            l.get("name").and_then(Value::as_str) == Some(name_or_id)
                || l.get("id").and_then(Value::as_str) == Some(name_or_id)
        });
        let Some(pos) = pos else {
            return Err(HcError::NotFound(format!("没有这个歌库：{name_or_id}")));
        };
        let real_name = arr[pos]
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(name_or_id)
            .to_string();
        arr.remove(pos);
        if let Some(songs) = obj.get_mut("songs").and_then(Value::as_array_mut) {
            for s in songs.iter_mut() {
                if s.get("lib").and_then(Value::as_str) == Some(real_name.as_str()) {
                    if let Some(o) = s.as_object_mut() {
                        o.insert("lib".into(), json!("默认歌库"));
                    }
                }
            }
        }
        self.store.save_mylib(&my)?;
        Ok(json!({"libs": lib_names(&my)}))
    }

    /// `bible.versions`：经文库清单（`content/library/bible/index.json`）与当前版本。
    pub fn bible_versions(&mut self) -> Result<Value> {
        let b = self.bible_loaded()?;
        let current = b.version.as_str().unwrap_or("").to_string();
        let name = b.name.clone();
        let idx = self
            .store
            .paths()
            .root
            .join("content")
            .join("library")
            .join("bible")
            .join("index.json");
        let list: Vec<Value> = std::fs::read(&idx)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|v| v.get("versions").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        let list = if list.is_empty() {
            vec![json!({"key": current, "name": name})]
        } else {
            list
        };
        Ok(json!({"current": current, "name": name, "list": list}))
    }

    /// `bible.version {key}`：切经文库（读 `content/library/bible/<key>.json` 进内存，不覆盖 data/bible.json）。
    pub fn switch_bible_version(&mut self, key: &str) -> Result<Value> {
        let key = key.trim();
        if key.len() < 2 || key.len() > 10 || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(HcError::Invalid(format!("经文库版本键不合法：{key}")));
        }
        let file = self
            .store
            .paths()
            .root
            .join("content")
            .join("library")
            .join("bible")
            .join(format!("{key}.json"));
        let b: Bible = hc_base::fsx::read_json(&file)
            .map_err(|_| HcError::NotFound(format!("没有这个经文库版本：{key}")))?;
        let out = json!({
            "current": b.version.as_str().unwrap_or(key),
            "name": b.name.clone(),
            "books": b.books.len(),
        });
        self.bible = Some(b);
        Ok(out)
    }
}

fn lib_names(my: &Value) -> Vec<String> {
    my.get("libs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 旧版调色板（`USE_PALETTE`，02-schedule-templates-p3.js）。
const USE_PALETTE: [&str; 13] = [
    "#6d5efc", "#2f80ed", "#f2994a", "#9b51e0", "#eb5757", "#27ae60", "#828282", "#e75480",
    "#4f4f4f", "#00a3a3", "#3d7ea6", "#c9a227", "#7a869a",
];

/// 旧版分节规整：缺省 `[{label:"",lines:[""]}]`；每段 `{label, no?, lines:[字串]}`。
fn norm_sections(sections: Option<&Value>) -> Result<Vec<Value>> {
    let arr = match sections {
        None | Some(Value::Null) => return Ok(vec![json!({"label": "", "lines": [""]})]),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(HcError::Invalid("sections 不是数组".into())),
    };
    let mut out = Vec::with_capacity(arr.len());
    for s in arr {
        let label = s.get("label").and_then(Value::as_str).unwrap_or("");
        let lines: Vec<String> = s
            .get("lines")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(value_to_string).collect())
            .unwrap_or_default();
        let mut o = serde_json::Map::new();
        o.insert("label".into(), json!(label));
        if let Some(no) = s.get("no") {
            if !no.is_null() {
                o.insert("no".into(), no.clone());
            }
        }
        o.insert("lines".into(), json!(lines));
        out.push(Value::Object(o));
    }
    Ok(out)
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

fn parse_u32(s: &str) -> Option<u32> {
    s.trim().parse::<u32>().ok()
}

fn parse_i64(s: &str) -> Option<i64> {
    s.trim().parse::<i64>().ok()
}

fn last_of(b: &Bible, book_id: i64, ch: u32) -> Option<i64> {
    b.verses
        .get(&format!("{book_id}-{ch}"))
        .and_then(|a| a.last())
        .map(|(v, _)| *v)
}

/// 书卷解析：全名 / 和合本简称 / 拼音首字母（最长匹配优先，忽略大小写）。
pub fn find_book<'a>(b: &'a Bible, s: &str) -> Option<&'a BibleBook> {
    book_by_ref(b, s).map(|(bk, _)| bk)
}

fn book_by_ref<'a>(b: &'a Bible, s: &str) -> Option<(&'a BibleBook, String)> {
    let raw = s.replace('：', ":").trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let mut cands: Vec<(String, &BibleBook)> = Vec::new();
    for bk in &b.books {
        if !bk.name.is_empty() {
            cands.push((bk.name.clone(), bk));
        }
        if !bk.abb.is_empty() {
            cands.push((bk.abb.clone(), bk));
        }
        let idx = (bk.id - 1).max(0) as usize;
        if let Some(list) = BIBLE_PY.get(idx) {
            for k in list.iter() {
                cands.push((k.to_string(), bk));
            }
        }
    }
    // 最长 key 优先（避免“约一”被“约”抢走）
    cands.sort_by_key(|c| std::cmp::Reverse(c.0.chars().count()));
    let low = raw.to_lowercase();
    for (key, bk) in cands {
        let kl = key.to_lowercase();
        if low.starts_with(&kl) {
            let n = key.chars().count();
            let rest = raw
                .char_indices()
                .nth(n)
                .map(|(i, _)| raw[i..].to_string())
                .unwrap_or_default();
            return Some((bk, rest));
        }
    }
    None
}

/// 把余下的引用串规范成便于解析的形状（照抄旧 JS `normRefRest`）：
/// 全角→半角、`至/到/～`→`-`、`第/章/节`→空格，去掉 `:` `-` 两侧空格，空白折叠为单空格。
fn norm_ref_rest(rest: &str) -> String {
    let chars: Vec<char> = rest
        .chars()
        .map(|c| match c {
            '，' | ',' | '；' | ';' | '、' => ' ',
            '～' | '~' | '—' | '–' | '－' | '−' => '-',
            '至' | '到' => '-',
            '第' | '章' | '节' => ' ',
            '：' => ':',
            '０'..='９' => char::from_u32('0' as u32 + (c as u32 - '０' as u32)).unwrap_or(c),
            other => other,
        })
        .collect();
    let mut out = String::new();
    let mut pending_space = false;
    for c in chars {
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if c == ':' || c == '-' {
            if out.ends_with(' ') {
                out.pop();
            }
            out.push(c);
            pending_space = false;
            continue;
        }
        if pending_space {
            if !out.ends_with([':', '-']) {
                out.push(' ');
            }
            pending_space = false;
        }
        out.push(c);
    }
    out.trim().to_string()
}

fn bible_ref_text(b: &Bible, book: &BibleBook, ch1: u32, v1: i64, ch2: u32, v2: i64) -> String {
    let last = |ch: u32| last_of(b, book.id, ch).unwrap_or(v2);
    if ch1 == ch2 {
        if v1 == 1 && v2 >= last(ch1) {
            format!("{} {}", book.name, ch1)
        } else if v2 > v1 {
            format!("{} {}:{}-{}", book.name, ch1, v1, v2)
        } else {
            format!("{} {}:{}", book.name, ch1, v1)
        }
    } else if v1 == 1 && v2 >= last(ch2) {
        format!("{} {}-{}", book.name, ch1, ch2)
    } else {
        format!("{} {}:{}-{}:{}", book.name, ch1, v1, ch2, v2)
    }
}

/// 经文范围解析（照旧 `parseBibleRange` 规则；返回 None = 不解析/不合法）。
pub fn parse_bible_ref(b: &Bible, raw: &str) -> Option<BibleRef> {
    let (book, rest_raw) = book_by_ref(b, raw)?;
    let rest = norm_ref_rest(&rest_raw);
    let mut ch1: u32 = 1;
    let mut ch2: u32 = book.chapters;
    let mut v1: i64 = 1;
    let mut v2: i64 = 0;
    let mut whole = true;

    if rest.is_empty() {
        v2 = last_of(b, book.id, 1).unwrap_or(0);
    } else if rest.contains(' ') {
        let toks: Vec<&str> = rest.split_whitespace().collect();
        if toks.len() < 2 {
            let c = parse_u32(toks.first().copied()?)?;
            ch1 = c;
            ch2 = c;
        } else {
            let c = parse_u32(toks[0])?;
            ch1 = c;
            ch2 = c;
            whole = false;
            let vp = toks[1];
            if let Some((a, z)) = vp.split_once('-') {
                v1 = parse_i64(a)?;
                v2 = if z.is_empty() { v1 } else { parse_i64(z)? };
            } else if toks.len() >= 3 {
                v1 = parse_i64(vp)?;
                v2 = parse_i64(toks[2])?;
            } else {
                let v = parse_i64(vp)?;
                v1 = v;
                v2 = v;
            }
        }
    } else if let Some((l, r)) = rest.split_once('-') {
        if let (Some((c, a)), Some((d, z))) = (l.split_once(':'), r.split_once(':')) {
            ch1 = parse_u32(c)?;
            v1 = parse_i64(a)?;
            ch2 = parse_u32(d)?;
            v2 = parse_i64(z)?;
            whole = false;
        } else if let Some((c, a)) = l.split_once(':') {
            let c = parse_u32(c)?;
            let a = parse_i64(a)?;
            let z = parse_u32(r)?;
            let last = last_of(b, book.id, c).unwrap_or(0);
            if i64::from(z) <= last {
                ch1 = c;
                ch2 = c;
                v1 = a;
                v2 = i64::from(z);
                whole = false;
            } else {
                ch1 = c;
                v1 = a;
                ch2 = z;
                whole = false;
            }
        } else {
            ch1 = parse_u32(l)?;
            ch2 = parse_u32(r)?;
        }
    } else if let Some((c, v)) = rest.split_once(':') {
        let c = parse_u32(c)?;
        let v = parse_i64(v)?;
        ch1 = c;
        ch2 = c;
        v1 = v;
        v2 = v;
        whole = false;
    } else {
        let c = parse_u32(&rest)?;
        ch1 = c;
        ch2 = c;
    }

    if whole {
        v2 = last_of(b, book.id, ch2).unwrap_or(0);
    } else if v2 == 0 {
        v2 = last_of(b, book.id, ch2).unwrap_or(v1);
    }
    if ch1 < 1 || ch1 > book.chapters || ch2 < 1 || ch2 > book.chapters {
        return None;
    }
    if ch1 > ch2 {
        std::mem::swap(&mut ch1, &mut ch2);
    }
    if !whole && ch1 == ch2 && v2 < v1 {
        std::mem::swap(&mut v1, &mut v2);
    }

    let mut entries = Vec::new();
    for ch in ch1..=ch2 {
        let Some(arr) = b.verses.get(&format!("{}-{}", book.id, ch)) else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let first = arr[0].0;
        let last = arr[arr.len() - 1].0;
        let a = if ch == ch1 {
            v1.clamp(first, last)
        } else {
            first
        };
        let z = if ch == ch2 { v2.clamp(a, last) } else { last };
        for (v, t) in arr {
            if *v >= a && *v <= z {
                entries.push(BibleEntry {
                    ch,
                    v: *v,
                    t: t.clone(),
                });
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    Some(BibleRef {
        book_id: book.id,
        book: book.name.clone(),
        ch1,
        v1,
        ch2,
        v2,
        whole,
        text: bible_ref_text(b, book, ch1, v1, ch2, v2),
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hc_base::paths::Paths;
    use std::path::PathBuf;

    fn temp_lib(tag: &str) -> (PathBuf, Library) {
        let root = std::env::temp_dir().join(format!("hc-lib-{tag}-{}", hc_base::ids::now_ms()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
        let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
        std::fs::copy(fx.join("songs.json"), data.join("songs.json")).unwrap();
        std::fs::copy(fx.join("bible.json"), data.join("bible.json")).unwrap();
        std::fs::copy(fx.join("tags.json"), data.join("tags.json")).unwrap();
        let paths = Paths::load(&root).unwrap();
        let store = Store::open(paths).unwrap();
        (root.clone(), Library::load(&store).unwrap())
    }

    #[test]
    fn songs_354_and_search() {
        let (root, mut lib) = temp_lib("songs");
        assert_eq!(lib.song_count().unwrap(), 354);
        let hits = lib.search_songs("礼物").unwrap();
        assert!(!hits.is_empty());
        assert!(hits
            .iter()
            .any(|h| h.name.contains("礼物") || h.line.is_some()));
        assert!(lib.search_songs("").unwrap().is_empty());
        assert!(lib.song_by_name("爱的誓言").unwrap().is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bible_books_and_chapter() {
        let (root, mut lib) = temp_lib("bible");
        assert_eq!(lib.bible_books().unwrap().len(), 66);
        let ch = lib.bible_chapter("创", 1).unwrap();
        assert_eq!(ch.len(), 31);
        assert!(ch[0].1.starts_with("起初"));
        assert_eq!(lib.bible_chapter("创世记", 1).unwrap().len(), 31);
        assert!(lib.bible_chapter("不存在", 1).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bible_quick_refs() {
        let (root, mut lib) = temp_lib("refs");
        let r = lib.resolve_bible_ref("约3:16").unwrap();
        assert_eq!((r.book_id, r.ch1, r.v1, r.ch2, r.v2), (43, 3, 16, 3, 16));
        assert_eq!(r.text, "约翰福音 3:16");
        assert_eq!(r.entries.len(), 1);

        let r = lib.resolve_bible_ref("mljs3 1 16").unwrap();
        assert_eq!((r.book_id, r.ch1, r.v1, r.ch2, r.v2), (39, 3, 1, 3, 16));
        assert_eq!(r.text, "玛拉基书 3:1-16");
        assert_eq!(r.entries.len(), 16);

        let r = lib.resolve_bible_ref("mljs3-4").unwrap();
        assert_eq!((r.book_id, r.ch1, r.ch2, r.whole), (39, 3, 4, true));
        assert_eq!(r.text, "玛拉基书 3-4");

        let r = lib.resolve_bible_ref("mljs3:1-4:6").unwrap();
        assert_eq!((r.book_id, r.ch1, r.v1, r.ch2, r.v2), (39, 3, 1, 4, 6));
        // 旧版 bibleRefText：v1==1 且到末节，显示成整章区间
        assert_eq!(r.text, "玛拉基书 3-4");
        assert_eq!(r.entries.len(), 24); // 玛拉基书 3 章 18 节 + 4 章 6 节

        let r = lib.resolve_bible_ref("诗23").unwrap();
        assert_eq!((r.book_id, r.ch1, r.ch2, r.whole), (19, 23, 23, true));
        assert_eq!(r.entries.len(), 6);

        // 无冒号无空格：旧版明确不解析
        assert!(lib.resolve_bible_ref("约316").is_err());
        // 全名 / 拼音首字母
        assert_eq!(lib.resolve_bible_ref("约翰福音3:16").unwrap().book_id, 43);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn search_verses_hits_genesis() {
        let (root, mut lib) = temp_lib("search");
        let hits = lib.search_verses("起初", 10).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].book, "创世记");
        assert_eq!(hits[0].ch, 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn all_1189_chapters_readable() {
        let (root, mut lib) = temp_lib("allch");
        let books = lib.bible_books().unwrap();
        assert_eq!(books.len(), 66);
        let total: u32 = books.iter().map(|b| b.chapters).sum();
        assert_eq!(total, 1189, "圣经 66 卷应共 1189 章");
        let mut read = 0u32;
        for bk in &books {
            for ch in 1..=bk.chapters {
                let verses = lib
                    .bible_chapter(&bk.name, ch)
                    .unwrap_or_else(|e| panic!("{} 第 {ch} 章读不出: {e}", bk.name));
                assert!(!verses.is_empty(), "{} 第 {ch} 章没有经文", bk.name);
                assert_eq!(verses[0].0, 1, "{} 第 {ch} 章应从第 1 节开始", bk.name);
                read += 1;
            }
        }
        assert_eq!(read, 1189, "1189 章应全部可读");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mylib_song_add_set_lyrics_and_lib_crud() {
        let (root, mut lib) = temp_lib("mylib");
        // 加歌：自定义歌库会自动建库；同名（含内置歌库）拒绝
        let added = lib
            .song_add(
                "测试新歌",
                Some("青年团契"),
                Some(&json!([{"label":"主歌","lines":["第一句", 2]}])),
            )
            .unwrap();
        assert!(added["id"].as_i64().unwrap() > 0);
        assert_eq!(added["lib"], "青年团契");
        assert_eq!(added["sections"], 1);
        assert!(
            lib.song_add("测试新歌", None, None).is_err(),
            "我的歌库重名应拒绝"
        );
        // 内置歌库同名可另存进我的歌库（诗歌本窗「加入我的歌库」靠这个）
        let copy = lib.song_add("爱的誓言", None, None).unwrap();
        assert_eq!(copy["lib"], "默认歌库");
        let my = lib.mylib().unwrap();
        let songs = my["songs"].as_array().unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0]["sections"][0]["lines"][1], "2");
        assert!(my["libs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["name"] == "青年团契"));

        // 改词：按 id 或 name；不存在的报旧版口径错误
        let id = added["id"].as_i64().unwrap();
        let (sid, sname, secs) = lib
            .song_set_lyrics(
                Some(id),
                None,
                Some(&json!([{"label":"副歌","lines":["新的一句"]}])),
            )
            .unwrap();
        assert_eq!((sid, sname.as_str()), (id, "测试新歌"));
        assert_eq!(secs[0]["label"], "副歌");
        assert!(lib
            .song_set_lyrics(None, Some("不存在的歌xyz"), Some(&json!([])))
            .is_err());
        let my = lib.mylib().unwrap();
        assert_eq!(my["songs"][0]["sections"][0]["lines"][0], "新的一句");

        // 建库/删库：固定名与重名拒绝；删库歌回默认歌库
        assert!(lib.song_lib_create("内置歌库").is_err());
        assert!(lib.song_lib_create("默认歌库").is_err());
        assert!(lib.song_lib_create("青年团契").is_err());
        let lc = lib.song_lib_create("复活节").unwrap();
        assert!(lc["libs"].as_array().unwrap().iter().any(|n| n == "复活节"));
        let ld = lib.song_lib_delete("青年团契").unwrap();
        assert!(!ld["libs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n == "青年团契"));
        assert!(lib.song_lib_delete("不存在的库").is_err());
        let my = lib.mylib().unwrap();
        assert_eq!(my["songs"][0]["lib"], "默认歌库");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tags_list_add_rename_del_roundtrip() {
        let (root, mut lib) = temp_lib("tags");
        let plan: Plan = serde_json::from_value(json!({
            "items": [{"type":"text","name":"a","use":"敬拜"},{"type":"text","name":"b"},{"type":"text","name":"c","use":"敬拜"}]
        }))
        .unwrap();
        let list = lib.tags_list(&plan, "敬拜").unwrap();
        assert!(list["uses"].as_array().unwrap().iter().any(|x| x == "敬拜"));
        assert_eq!(list["counts"]["敬拜"], 2);
        assert_eq!(list["unset"], 1);
        assert_eq!(list["filter"], "敬拜");
        assert_eq!(list["colors"]["敬拜"], "#6d5efc");

        // 加用途（自动补色），重复加不重复；空名报错
        assert!(lib.tags_add("  ").is_err());
        let a = lib.tags_add("新用途").unwrap();
        assert_eq!(a["added"], "新用途");
        let col = lib.tags().unwrap()["colors"]["新用途"].clone();
        assert!(col.as_str().unwrap().starts_with('#'));
        let n = lib.tags().unwrap()["uses"].as_array().unwrap().len();
        lib.tags_add("新用途").unwrap();
        assert_eq!(lib.tags().unwrap()["uses"].as_array().unwrap().len(), n);

        // 改名：uses 与 colors 同步；不存在报错
        let r = lib.tags_rename("新用途", "改名后").unwrap();
        assert_eq!(r["to"], "改名后");
        let t = lib.tags().unwrap();
        assert!(t["uses"].as_array().unwrap().iter().any(|x| x == "改名后"));
        assert!(t["colors"].get("改名后").is_some());
        assert!(t["colors"].get("新用途").is_none());
        assert!(lib.tags_rename("没有这个", "x").is_err());

        // 删除
        lib.tags_del("改名后").unwrap();
        assert!(lib.tags().unwrap()["colors"].get("改名后").is_none());
        assert!(lib.tags_del("改名后").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bible_versions_list_and_switch() {
        let (root, mut lib) = temp_lib("bver");
        let bdir = root.join("content").join("library").join("bible");
        std::fs::create_dir_all(&bdir).unwrap();
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/old-data/bible.json"),
            bdir.join("CUVT.json"),
        )
        .unwrap();
        std::fs::write(
            bdir.join("index.json"),
            r#"{"versions":[{"key":"CUVS","name":"和合本"},{"key":"CUVT","name":"和合本（繁体）"}]}"#,
        )
        .unwrap();
        let v = lib.bible_versions().unwrap();
        assert_eq!(v["current"], "CUVS");
        assert_eq!(v["list"].as_array().unwrap().len(), 2);
        let sw = lib.switch_bible_version("CUVT").unwrap();
        assert_eq!(sw["books"], 66);
        assert!(lib.switch_bible_version("../evil").is_err());
        assert!(lib.switch_bible_version("NOPE").is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
