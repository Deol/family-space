//! 亲宝宝来源适配器：把本地只读媒体快照与有权取得的结构化导出物转成标准清单。
//!
//! 只做本地文件读取：不登录、不联网、不抓取、不写用户系统。真实平台未承诺会导出
//! 任何字段，所有输入形状都是本库定义的「假设格式」，见 README。

use anyhow::{bail, Context, Result};
use family_core::Manifest;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod builder;
mod csv;
pub mod history;
mod inventory;
mod json;
mod util;

use builder::Builder;
use util::Gaps;

/// 按 CONTRACT 暴露的唯一入口。`metadata` 为 `None` 时只清点媒体。
fn inventory_builder(root: &Path, instance: &str) -> Result<Builder> {
    let instance = instance.trim();
    if instance.is_empty()
        || instance.chars().any(char::is_control)
        || instance.contains('/')
        || instance.contains('\\')
    {
        bail!("实例代号不能为空、含控制字符或路径分隔符");
    }
    if root.is_symlink() {
        bail!("媒体根目录不接受符号链接");
    }
    let root = root
        .canonicalize()
        .context("媒体根目录无法定位，请传入静止的只读快照目录")?;
    let root_meta = root.symlink_metadata()?;
    if root_meta.file_type().is_symlink() || !root.is_dir() {
        bail!("媒体根目录必须是真实目录，不接受符号链接");
    }
    let mut gaps = Gaps::default();
    let inventory = inventory::scan(&root, &mut gaps)?;
    let mut builder = Builder::new(instance, inventory);
    builder.gaps = gaps;
    Ok(builder)
}

pub fn prepare(root: &Path, instance: &str, metadata: Option<&Path>) -> Result<Manifest> {
    let mut builder = inventory_builder(root, instance)?;
    match metadata {
        None => builder.gaps.add(
            "metadata_absent",
            "source",
            "qbb",
            "未提供结构化导出物；只做媒体清点，记录、评论、作者、时间、受众与权限快照均未导入，覆盖率未知",
        ),
        Some(path) => ingest_metadata(&mut builder, path)?,
    }
    builder.finish()
}

fn ingest_metadata(builder: &mut Builder, path: &Path) -> Result<()> {
    let meta = path.symlink_metadata().context("无法读取 metadata 路径")?;
    if meta.file_type().is_symlink() {
        bail!("metadata 不接受符号链接");
    }
    let canonical = path.canonicalize().context("metadata 路径无法定位")?;
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if meta.is_dir() {
        let mut entries = fs::read_dir(&canonical)?
            .map(|r| r.map(|e| e.path()))
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort();
        for entry in entries {
            let name = entry
                .file_name()
                .and_then(|n| n.to_str())
                .context("metadata 文件名不是 UTF-8")?
                .to_string();
            let entry_meta = entry.symlink_metadata()?;
            if entry_meta.file_type().is_symlink() {
                bail!("metadata 不接受符号链接：{name}");
            }
            if entry_meta.is_dir() {
                bail!("metadata 目录不接受子目录：{name}");
            }
            match entry
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "json" | "csv" => files.push((name, entry)),
                _ => builder.gaps.add(
                    "unknown_metadata_file",
                    "table",
                    &name,
                    "未认识的文件类型，未读取其内容",
                ),
            }
        }
    } else if meta.is_file() {
        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .context("metadata 文件名不是 UTF-8")?
            .to_string();
        files.push((name, canonical));
    } else {
        bail!("metadata 必须是文件或目录");
    }
    for (name, file) in files {
        ingest_file(builder, &file, &name)?;
    }
    Ok(())
}

fn ingest_file(builder: &mut Builder, path: &Path, name: &str) -> Result<()> {
    if util::has_sensitive(name) {
        bail!("导出物文件名含疑似凭据或签名地址，拒绝写入清单");
    }
    let bytes = fs::read(path).with_context(|| format!("读取导出物失败：{name}"))?;
    let decoded = String::from_utf8(bytes).with_context(|| format!("导出物不是 UTF-8：{name}"))?;
    let text = decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded);
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "json" => json::ingest_json(builder, text, name),
        "csv" => {
            let table = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !csv::TABLES.contains(&table.as_str()) {
                builder.gaps.add(
                    "unknown_metadata_file",
                    "table",
                    name,
                    "未识别的 CSV 表名，未读取其内容",
                );
                return Ok(());
            }
            csv::ingest_csv(builder, text, &table)
        }
        _ => {
            builder.gaps.add(
                "unknown_metadata_file",
                "table",
                name,
                "未认识的文件类型，未读取其内容",
            );
            Ok(())
        }
    }
}
