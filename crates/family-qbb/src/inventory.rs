//! 只读媒体清点。只认用户明确选定的静止快照，不跟随链接、不改文件、不联网。

use anyhow::{bail, Context, Result};
use chrono::NaiveDate;
use family_core::Asset;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path};

use crate::util::{has_sensitive, resolve_in, Gaps};

pub struct Inventory {
    /// 相对路径（大小写原样）→ 核心 Asset，输出顺序与文件系统遍历一致。
    pub assets: BTreeMap<String, Asset>,
    pub skipped: u64,
}

pub fn media_kind(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "heic" | "heif" | "webp" | "gif" | "avif" | "dng" | "tiff" => {
            Some("photo")
        }
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "3gp" | "avi" => Some("video"),
        "m4a" | "mp3" | "wav" | "flac" | "amr" | "aac" | "ogg" | "opus" | "caf" => Some("audio"),
        _ => None,
    }
}

/// PC 助手目录形如 `<昵称>/<年-月>/<年-月-日>-<文件 ID 末六位>.<扩展名>`。
/// 只在目录名、文件名形态和日历日期都成立时给出「日线索」，绝不作为身份键。
pub fn day_hint(rel: &Path) -> Option<String> {
    let stem = rel.file_stem()?.to_str()?;
    let (day, tail) = stem.rsplit_once('-')?;
    if tail.len() != 6 || !tail.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    if day.len() != 10 || !day.is_ascii() {
        return None;
    }
    let parent = rel.parent()?.file_name()?.to_str()?;
    if parent != &day[..7] || &day[4..5] != "-" || &day[7..8] != "-" {
        return None;
    }
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    Some(day.to_string())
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
        bail!("空文件或读取期间文件发生变化");
    }
    Ok((bytes, format!("{:x}", hash.finalize())))
}

fn asset_metadata(rel: &Path, tail: Option<&str>) -> Value {
    let mut map = Map::new();
    map.insert("id_basis".into(), json!("relative_path"));
    map.insert("evidence".into(), json!("filesystem"));
    map.insert(
        "directory".into(),
        json!(rel.parent().unwrap_or(Path::new("")).to_string_lossy()),
    );
    map.insert(
        "filename".into(),
        json!(rel.file_name().unwrap_or_default().to_string_lossy()),
    );
    map.insert(
        "extension_original".into(),
        json!(rel.extension().and_then(|s| s.to_str()).unwrap_or("")),
    );
    if let Some(t) = tail {
        map.insert("stem_tail".into(), json!(t));
    }
    Value::Object(map)
}

fn walk(root: &Path, dir: &Path, out: &mut Inventory, gaps: &mut Gaps) -> Result<()> {
    let mut entries = fs::read_dir(dir)?
        .map(|r| r.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort();
    for path in entries {
        let rel = path.strip_prefix(root)?.to_path_buf();
        let rel_str = rel
            .to_str()
            .context("非 UTF-8 相对路径无法进入清单，请转码后重新取样")?
            .to_string();
        if has_sensitive(&rel_str) {
            bail!("相对路径含疑似凭据或签名地址，拒绝写入清单：{rel_str}");
        }
        let meta = path.symlink_metadata()?;
        if meta.file_type().is_symlink() {
            bail!("只读扫描不接受符号链接：{rel_str}");
        }
        if meta.is_dir() {
            walk(root, &path, out, gaps)?;
            continue;
        }
        if meta.len() == 0 {
            bail!("空文件拒绝进入清单：{rel_str}");
        }
        let Some(kind) = media_kind(&path).filter(|_| meta.is_file()) else {
            out.skipped += 1;
            gaps.add(
                "unclassified_file",
                "asset",
                &rel_str,
                "非媒体扩展名或非常规文件，未纳入清单",
            );
            continue;
        };
        let (bytes, sha256) = digest(&path).with_context(|| format!("哈希失败：{rel_str}"))?;
        let hint = day_hint(&rel);
        let tail = rel
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplit_once('-'))
            .map(|(_, t)| t)
            .filter(|t| t.len() == 6 && t.bytes().all(|b| b.is_ascii_alphanumeric()));
        let id = format!("local-{:x}", Sha256::digest(rel_str.as_bytes()));
        if out.assets.contains_key(&rel_str) {
            bail!("同一相对路径被清点两次：{rel_str}");
        }
        out.assets.insert(
            rel_str.clone(),
            Asset {
                id,
                path: rel_str.clone(),
                sha256,
                bytes,
                kind: kind.to_string(),
                day_hint: hint.clone(),
                captured_at: None,
                author_id: None,
                author_name: None,
                metadata: asset_metadata(&rel, tail),
            },
        );
        if hint.is_some() {
            gaps.add(
                "filename_date_hint",
                "asset",
                &rel_str,
                "文件名日期来自 actiTime/updateTime 的设备本地日期，仅为低精度日线索，不是拍摄时刻、时区或身份键",
            );
        }
    }
    Ok(())
}

/// root 必须已由调用方 canonicalize 并确认是真实目录。
pub fn scan(root: &Path, gaps: &mut Gaps) -> Result<Inventory> {
    let mut out = Inventory {
        assets: BTreeMap::new(),
        skipped: 0,
    };
    walk(root, root, &mut out, gaps)?;
    // 清点得到的路径再走一次逐段链接检查，防止显式映射引用越界路径。
    for rel in out.assets.keys() {
        let path = Path::new(rel);
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            bail!("清点结果含非普通相对路径：{rel}");
        }
        resolve_in(root, path)?;
    }
    Ok(out)
}
