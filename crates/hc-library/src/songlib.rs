//! A7（W9c）：大歌库 —— 6.3 `content/library/songlib`（`index.json` + `sNN.json` 分片，6.8 万首，含 `zh-hant` 繁体版）。
//! `songs.search { q, byName, withLyric, hant }`：hant=true 时把大歌库（含繁体版）也搜进来；结果带 `sl:true`。
//! 索引/分片按需加载并在进程内缓存（index.json ≈4.4MB 只读一次；分片用到才读）。

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

type IndexSlot = Option<(PathBuf, Vec<Value>)>;
type ShardMap = HashMap<(PathBuf, usize), Vec<Value>>;

static INDEX: OnceLock<Mutex<IndexSlot>> = OnceLock::new();
static SHARDS: OnceLock<Mutex<ShardMap>> = OnceLock::new();

/// 大歌库目录：`<content 根>/library/songlib`（content 根 = hc.paths.json 的 fontsRoot）。
pub fn songlib_dir(content_root: &Path) -> PathBuf {
    content_root.join("library").join("songlib")
}

fn load_index(dir: &Path) -> Vec<Value> {
    std::fs::read(dir.join("index.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("songs").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

fn load_shard(dir: &Path, n: usize) -> Vec<Value> {
    std::fs::read(dir.join(format!("s{:02}.json", n)))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// 6.3 SL_CREDIT：作词/作曲… 署名行
fn is_credit(line: &str) -> bool {
    let t = line.trim_start_matches([' ', '（', '(', '【', '[', '《']);
    let heads = [
        "作词", "作曲", "编曲", "词曲", "演唱", "歌手", "混音", "和声", "和聲", "制作", "製作",
        "监制", "監製", "出品", "发行", "發行", "统筹", "統籌", "录音", "錄音", "吉他", "键盘",
        "鍵盤", "鼓手", "贝斯", "貝斯", "弦乐", "弦樂", "合唱", "专辑", "專輯", "填词", "填詞",
        "谱曲", "譜曲", "词：", "曲：", "詞：", "曲:",
    ];
    for h in heads {
        if let Some(rest) = t.strip_prefix(h) {
            let r = rest.trim_start();
            if h.ends_with('：') || h.ends_with(':') || r.starts_with(':') || r.starts_with('：')
            {
                return true;
            }
        }
    }
    false
}

fn is_junk(line: &str) -> bool {
    let t = line.trim();
    t.contains("++") || t.contains("反复开始") || t.contains("最后反复") || t.contains("反复多次")
}

/// 歌词文本 → 分段（每 4 行一段，去署名/垃圾行，空行分节）。
fn sections_from_lyric(c: &str) -> Vec<Value> {
    let mut secs: Vec<Value> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    fn flush(cur: &mut Vec<String>, secs: &mut Vec<Value>) {
        if cur.is_empty() {
            return;
        }
        let no = secs.len() + 1;
        secs.push(json!({"no": no, "label": "", "lines": std::mem::take(cur)}));
    }
    for raw in c.replace("\r\n", "\n").split('\n') {
        let owned = raw.replace('\u{00a0}', " ");
        let t = owned.trim();
        if t.is_empty() {
            if cur.len() >= 2 {
                flush(&mut cur, &mut secs);
            }
            continue;
        }
        if is_credit(t) || is_junk(t) {
            continue;
        }
        cur.push(t.to_string());
        if cur.len() >= 4 {
            flush(&mut cur, &mut secs);
        }
    }
    flush(&mut cur, &mut secs);
    secs
}

fn shard_get(dir: &Path, s: usize, id: u64) -> String {
    let mut g = SHARDS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let key = (dir.to_path_buf(), s);
    if !g.contains_key(&key) {
        let sh = load_shard(dir, s);
        g.insert(key.clone(), sh);
    }
    g.get(&key)
        .and_then(|arr| {
            arr.iter()
                .find(|x| x.get("i").and_then(Value::as_u64) == Some(id))
        })
        .and_then(|x| x.get("c").and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

/// 大歌库搜索：返回 `[{name, sl:true, sections:[{no,label,lines}]}]`（最多 limit 条）。
/// `tokens` 已小写；空 tokens 直接返回空（大歌库不参与「列全部」）。
pub fn search(
    content_root: &Path,
    tokens: &[String],
    by_name: bool,
    with_lyric: bool,
    hant: bool,
    limit: usize,
) -> Vec<Value> {
    if tokens.is_empty() || limit == 0 {
        return Vec::new();
    }
    let dir = songlib_dir(content_root);
    let mut ig = INDEX
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let need_init = match ig.as_ref() {
        Some((d, _)) => *d != dir,
        None => true,
    };
    if need_init {
        *ig = Some((dir.clone(), load_index(&dir)));
    }
    let index = &ig.as_ref().unwrap().1;

    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let lang_ok = |it: &Value| -> bool {
        let l = it.get("l").and_then(Value::as_str).unwrap_or("zh");
        hant || l != "zh-hant"
    };
    let id_of = |it: &Value| it.get("i").and_then(Value::as_u64).unwrap_or(u64::MAX);
    let shard_of = |it: &Value| it.get("s").and_then(Value::as_u64).unwrap_or(0) as usize;

    // 第 1 趟：歌名命中（只看 index，便宜）
    if by_name {
        for it in index {
            if out.len() >= limit {
                break;
            }
            if !lang_ok(it) {
                continue;
            }
            let name = it.get("n").and_then(Value::as_str).unwrap_or("");
            let low = name.to_lowercase();
            if tokens.iter().all(|t| low.contains(t.as_str())) {
                let id = id_of(it);
                if seen.insert(id) {
                    let lyric = shard_get(&dir, shard_of(it), id);
                    out.push(
                        json!({"name": name, "sl": true, "sections": sections_from_lyric(&lyric)}),
                    );
                }
            }
        }
    }
    // 第 2 趟：歌词命中（按需加载分片）
    if with_lyric && out.len() < limit {
        for it in index {
            if out.len() >= limit {
                break;
            }
            if !lang_ok(it) {
                continue;
            }
            let id = id_of(it);
            if seen.contains(&id) {
                continue;
            }
            let lyric = shard_get(&dir, shard_of(it), id);
            if lyric.is_empty() {
                continue;
            }
            let lowc = lyric.to_lowercase();
            if tokens.iter().all(|t| lowc.contains(t.as_str())) {
                seen.insert(id);
                let name = it.get("n").and_then(Value::as_str).unwrap_or("");
                out.push(
                    json!({"name": name, "sl": true, "sections": sections_from_lyric(&lyric)}),
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credit_and_junk_filtering() {
        assert!(is_credit("作词：某某"));
        assert!(is_credit("作曲: 张三"));
        assert!(!is_credit("带着你的欢笑"));
        assert!(is_junk("++反复"));
        let secs = sections_from_lyric("作词：张三\n第一句\n第二句\n第三句\n第四句\n第五句\n");
        let lines: Vec<String> = secs
            .iter()
            .flat_map(|s| s["lines"].as_array().cloned().unwrap_or_default())
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            lines,
            vec!["第一句", "第二句", "第三句", "第四句", "第五句"]
        );
        assert_eq!(secs.len(), 2);
    }

    #[test]
    fn search_finds_real_songlib_when_present() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content");
        if !songlib_dir(&root).join("index.json").is_file() {
            return; // 无大歌库数据 → 跳过
        }
        let hits = search(&root, &["带着你的欢笑".to_string()], true, false, true, 10);
        assert!(!hits.is_empty(), "大歌库应能搜到《带着你的欢笑》");
        assert!(hits.iter().any(|h| h["sl"] == true));
        let hant = search(&root, &["帶着你的歡笑".to_string()], true, false, true, 10);
        assert!(!hant.is_empty(), "繁体（zh-hant）版在 hant=true 时应能搜到");
        let no_hant = search(&root, &["帶着你的歡笑".to_string()], true, false, false, 10);
        assert!(no_hant.is_empty(), "hant=false 不搜繁体版");
    }
}
