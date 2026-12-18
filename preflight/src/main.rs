use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    sources: Vec<Source>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Counts {
    assets: Option<usize>,
    records: Option<usize>,
    comments: Option<usize>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    source: String,
    instance: String,
    expected: Counts,
    assets: Vec<Asset>,
    records: Vec<Record>,
    comments: Vec<Comment>,
    #[serde(default)]
    skipped: usize,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Asset {
    id: String,
    path: String,
    sha256: String,
    bytes: u64,
    kind: String,
    day_hint: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    kind: String,
    text: String,
    assets: Vec<String>,
    date: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Comment {
    id: String,
    target_kind: String,
    target_id: String,
    author_id: String,
    parent_id: Option<String>,
    body: String,
    time_raw: Option<String>,
}

fn check_source(name: &str, instance: &str) -> Result<()> {
    if !matches!(name, "qbb" | "zspace") || instance.trim().is_empty() {
        return Err("来源必须为 qbb 或 zspace，且实例代号不可为空".into());
    }
    Ok(())
}

fn file_in(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut p = root.to_owned();
    for component in rel.components() {
        let Component::Normal(name) = component else {
            return Err("路径越界".into());
        };
        p.push(name);
        if p.symlink_metadata()?.is_symlink() {
            return Err("不能跟随链接".into());
        }
    }
    if !p.is_file() {
        return Err("文件缺失".into());
    }
    Ok(p)
}

fn digest(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path)?;
    let before = file.metadata()?;
    let mut hash = Sha256::new();
    let bytes = io::copy(&mut file, &mut hash)?;
    let after = file.metadata()?;
    if bytes == 0
        || bytes != before.len()
        || bytes != after.len()
        || before.modified()? != after.modified()?
    {
        return Err("空文件或读取期间文件发生变化".into());
    }
    Ok((bytes, format!("{:x}", hash.finalize())))
}

fn kind(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "heic" | "heif" | "webp" | "gif" | "avif" | "dng" | "tiff" => {
            Some("photo")
        }
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "3gp" | "avi" => Some("video"),
        "m4a" | "mp3" | "wav" | "flac" | "amr" | "aac" | "ogg" | "opus" | "caf" => Some("audio"),
        _ => None,
    }
}

fn day_hint(rel: &Path) -> Option<String> {
    let stem = rel.file_stem()?.to_str()?;
    let (day, suffix) = stem.rsplit_once('-')?;
    if suffix.len() != 6
        || !suffix.bytes().all(|v| v.is_ascii_alphanumeric())
        || day.len() != 10
        || !day.is_ascii()
    {
        return None;
    }
    if rel.parent()?.file_name()?.to_str()? != &day[..7] || &day[4..5] != "-" || &day[7..8] != "-" {
        return None;
    }
    let year = day[..4].parse::<u32>().ok()?;
    let month = day[5..7].parse::<u32>().ok()?;
    let d = day[8..].parse::<u32>().ok()?;
    let max = match month {
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (year > 0 && d > 0 && d <= max).then(|| day.to_owned())
}

fn inventory(root: &Path, folder: &Path, source: &mut Source) -> Result<()> {
    let mut paths = fs::read_dir(folder)?
        .map(|r| r.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    for path in paths {
        let meta = path.symlink_metadata()?;
        if meta.is_dir() {
            inventory(root, &path, source)?;
            continue;
        }
        let Some(media_kind) = kind(&path).filter(|_| meta.is_file()) else {
            source.skipped += 1;
            continue;
        };
        let rel = path.strip_prefix(root)?;
        let name = rel.to_str().ok_or("非 UTF-8 相对路径需要单独处理")?;
        let (bytes, sha256) = digest(&path)?;
        source.assets.push(Asset {
            id: format!("local-{:x}", Sha256::digest(name.as_bytes())),
            path: name.into(),
            sha256,
            bytes,
            kind: media_kind.into(),
            day_hint: if source.source == "qbb" {
                day_hint(rel)
            } else {
                None
            },
        });
    }
    Ok(())
}

fn stage(db: &mut Connection, root: &Path, manifest: &Manifest) -> Result<usize> {
    if manifest.version != 1 || manifest.sources.is_empty() {
        return Err("需要第 1 版清单和至少一个来源".into());
    }
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;
        CREATE TABLE IF NOT EXISTS staged(
            source TEXT, instance TEXT, kind TEXT, external_id TEXT, payload TEXT NOT NULL,
            visible INTEGER NOT NULL DEFAULT 0 CHECK(visible=0),
            PRIMARY KEY(source,instance,kind,external_id)
        ) WITHOUT ROWID;",
    )?;
    let tx = db.transaction()?;
    let mut added = 0;
    let mut seen = BTreeSet::new();
    for s in &manifest.sources {
        check_source(&s.source, &s.instance)?;
        if !seen.insert((&s.source, &s.instance)) {
            return Err("同一来源实例请先合并清单".into());
        }
        let mut keys = BTreeSet::new();
        let mut put = |kind: &'static str, id: &str, payload: String| -> Result<()> {
            if id.trim().is_empty() || !keys.insert((kind, id.to_owned())) {
                return Err("来源键为空或冲突".into());
            }
            let n = tx.execute("INSERT INTO staged(source,instance,kind,external_id,payload) VALUES(?1,?2,?3,?4,?5) ON CONFLICT DO NOTHING",params![s.source,s.instance,kind,id,payload])?;
            if n == 0 {
                let old:String=tx.query_row("SELECT payload FROM staged WHERE source=?1 AND instance=?2 AND kind=?3 AND external_id=?4",params![s.source,s.instance,kind,id],|r| r.get(0))?;
                if old != payload {
                    return Err("同键数据有变化，请人工检查".into());
                }
            }
            added += n;
            Ok(())
        };
        let mut assets = BTreeSet::new();
        for a in &s.assets {
            let path = file_in(root, Path::new(&a.path))?;
            if kind(&path) != Some(a.kind.as_str()) || digest(&path)? != (a.bytes, a.sha256.clone())
            {
                return Err("类型、长度或哈希与清单不符".into());
            }
            put("asset", &a.id, serde_json::to_string(a)?)?;
            assets.insert(&a.id);
        }
        let mut records = BTreeSet::new();
        for r in &s.records {
            if !matches!(r.kind.as_str(), "post" | "posting" | "growth_day")
                || r.assets.iter().any(|k| !assets.contains(k))
            {
                return Err("记录类型或关联媒体无效".into());
            }
            put("record", &r.id, serde_json::to_string(r)?)?;
            records.insert(&r.id);
        }
        let comments: BTreeMap<_, _> = s.comments.iter().map(|c| (&c.id, c)).collect();
        let mut checked = BTreeSet::new();
        for c in &s.comments {
            let found = match c.target_kind.as_str() {
                "asset" => assets.contains(&c.target_id),
                "record" => records.contains(&c.target_id),
                _ => false,
            };
            if !found || c.author_id.trim().is_empty() {
                return Err("未匹配的评论目标或作者".into());
            }
            let mut visited = BTreeSet::new();
            let mut node = c;
            while !checked.contains(&node.id) {
                if !visited.insert(&node.id) {
                    return Err("回复关系成环".into());
                }
                let Some(key) = &node.parent_id else { break };
                node = comments.get(key).ok_or("缺少父评论")?;
                if node.target_kind != c.target_kind || node.target_id != c.target_id {
                    return Err("回复跨讨论".into());
                }
            }
            checked.extend(visited);
            put("comment", &c.id, serde_json::to_string(c)?)?;
        }
    }
    tx.commit()?;
    Ok(added)
}

fn verify(root: &Path, data: &Manifest) -> Result<serde_json::Value> {
    let mut db = Connection::open_in_memory()?;
    let first = stage(&mut db, root, data)?;
    let replay = stage(&mut db, root, data)?;
    let visible: usize = db.query_row("SELECT count(*) FROM staged WHERE visible!=0", [], |r| {
        r.get(0)
    })?;
    let mut report = Vec::new();
    for s in &data.sources {
        let status = |n: Option<usize>, got: usize| match n {
            None => "unknown",
            Some(v) if v == got => "count_match",
            _ => "count_mismatch",
        };
        let mut count = BTreeMap::new();
        for a in &s.assets {
            *count.entry(&a.kind).or_insert(0usize) += 1;
        }
        report.push(
            serde_json::json!({"source":s.source,"types":count,"unclassified":s.skipped,
            "assets":[s.assets.len(),status(s.expected.assets,s.assets.len())],
            "records":[s.records.len(),status(s.expected.records,s.records.len())],
            "comments":[s.comments.len(),status(s.expected.comments,s.comments.len())],
            "unknown_comment_time":s.comments.iter().filter(|c|c.time_raw.is_none()).count(),
            "provisional_ids":s.assets.iter().filter(|a|a.id.starts_with("local-")).count()}),
        );
    }
    Ok(
        serde_json::json!({"mode":"dry_run","sources":report,"staged":first,"replay_added":replay,"published":visible}),
    )
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [verb,source,instance,root] if verb=="scan"=>{
            check_source(source,instance)?;
            let root=Path::new(root).canonicalize()?;
            let mut s=Source{source:source.clone(),instance:instance.clone(),expected:Counts::default(),assets:vec![],records:vec![],comments:vec![],skipped:0};
            inventory(&root,&root,&mut s)?;
            serde_json::to_writer_pretty(io::stdout().lock(),&Manifest{version:1,sources:vec![s]})?;
        }
        [verb,root,manifest] if verb=="check"=>{
            let data:Manifest=serde_json::from_reader(File::open(manifest)?)?;
            println!("{}",serde_json::to_string_pretty(&verify(&Path::new(root).canonicalize()?,&data)?)?);
        }
        _=>return Err("用法 family-preflight scan qbb|zspace 实例代号 只读目录 或 family-preflight check 只读目录 清单.json".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
