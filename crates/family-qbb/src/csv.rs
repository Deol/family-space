//! 标准化 UTF-8 CSV 目录：一个文件一张表，列名大小写不敏感。

use anyhow::{bail, Context, Result};
use csv::{ReaderBuilder, Trim};
use serde_json::{Map, Value};

use crate::builder::{
    Builder, ASSET_KEYS, ATTACHMENT_KEYS, AUTHOR_KEYS, COMMENT_KEYS, EXPECTED_KEYS, REACTION_KEYS,
    RECORD_KEYS,
};

pub const TABLES: &[&str] = &[
    "assets",
    "files",
    "file_map",
    "records",
    "comments",
    "replies",
    "attachments",
    "reactions",
    "likes",
    "authors",
    "members",
    "expected",
    "counts",
];

fn recognized(table: &str) -> &'static [&'static str] {
    match table {
        "assets" | "files" | "file_map" => ASSET_KEYS,
        "records" => RECORD_KEYS,
        "comments" | "replies" => COMMENT_KEYS,
        "attachments" => ATTACHMENT_KEYS,
        "reactions" | "likes" => REACTION_KEYS,
        "authors" | "members" => AUTHOR_KEYS,
        "expected" | "counts" => EXPECTED_KEYS,
        _ => &[],
    }
}

pub fn ingest_csv(builder: &mut Builder, text: &str, table: &str) -> Result<()> {
    if text.trim().is_empty() {
        bail!("空 CSV 文件拒绝进入清单：{table}");
    }
    let mut reader = ReaderBuilder::new()
        .has_headers(true)
        .flexible(false)
        .trim(Trim::None)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let mut columns = Vec::with_capacity(headers.len());
    let mut seen = std::collections::BTreeSet::new();
    for header in headers.iter() {
        let name = header.trim().to_ascii_lowercase();
        if name.is_empty() || name.chars().any(char::is_control) || name.contains('\\') {
            bail!("CSV 列名不合法：{table}");
        }
        if !seen.insert(name.clone()) {
            bail!("CSV 列名重复：{table}:{name}");
        }
        columns.push(name);
    }
    builder.unknown_columns(&columns, recognized(table), table);
    for (line, result) in reader.records().enumerate() {
        let record =
            result.with_context(|| format!("CSV 行解析失败：{table} 第 {} 行", line + 2))?;
        if record.len() != columns.len() {
            bail!("CSV 列数不一致：{table} 第 {} 行", line + 2);
        }
        let mut row = Map::new();
        for (index, cell) in record.iter().enumerate() {
            let value = if cell.is_empty() {
                Value::Null
            } else {
                Value::String(cell.to_string())
            };
            row.insert(columns[index].clone(), value);
        }
        match table {
            "assets" | "files" | "file_map" => builder.ingest_asset_row(&row, table)?,
            "records" => builder.ingest_record_row(&row, table)?,
            "comments" | "replies" => builder.ingest_comment_row(&row, table, None, None)?,
            "attachments" => builder.ingest_attachment_row(&row, table)?,
            "reactions" | "likes" => builder.ingest_reaction_row(&row, table)?,
            "authors" | "members" => builder.ingest_author_row(&row, table)?,
            "expected" | "counts" => builder.ingest_expected_row(&row, table)?,
            _ => bail!("未识别的 CSV 表：{table}"),
        }
    }
    Ok(())
}
