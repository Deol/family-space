//! JSON 导出物入口：标准化对象映射与常见 `actid`/`actiTime`/`itemList` 结构。

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};

use crate::builder::Builder;
use crate::util::{self, DOCUMENT_KEYS};

const WRAPPERS: &[&str] = &["data", "list", "result", "items"];
const ACT_MARKERS: &[&str] = &["actid", "actiTime", "itemList"];
const COMMENT_MARKERS: &[&str] = &[
    "commentId",
    "target_kind",
    "targetKind",
    "parent_id",
    "replies",
];
const ASSET_MARKERS: &[&str] = &["fileId", "path", "filePath", "relativePath", "sha256"];

fn has_marker(obj: &Map<String, Value>, markers: &[&str]) -> bool {
    obj.keys()
        .any(|k| markers.iter().any(|m| m.eq_ignore_ascii_case(k.as_str())))
}

fn array<'a>(value: &'a Value, origin: &str, what: &str) -> Result<&'a [Value]> {
    match value {
        Value::Array(list) => Ok(list),
        _ => bail!("{origin} 中 {what} 应为数组"),
    }
}

fn object<'a>(value: &'a Value, origin: &str, what: &str) -> Result<&'a Map<String, Value>> {
    match value {
        Value::Object(obj) => Ok(obj),
        _ => bail!("{origin} 中 {what} 元素应为对象"),
    }
}

fn ingest_expected(builder: &mut Builder, value: &Value, origin: &str) -> Result<()> {
    match value {
        Value::Object(obj) => {
            if has_marker(obj, ACT_MARKERS) && !has_marker(obj, &["records", "files", "file_map"]) {
                return builder.ingest_act_record(obj, origin);
            }
            for key in util::unknown_keys(obj, &["assets", "records", "comments"]) {
                builder.gaps.add(
                    "unknown_json_field",
                    "counts",
                    &format!("{origin}:expected:{key}"),
                    "未认识的分母字段，未写入 expected",
                );
            }
            for name in ["assets", "records", "comments"] {
                let Some(v) = util::field(obj, &[name])? else {
                    continue;
                };
                let raw = util::scalar(v)?;
                let count =
                    match raw {
                        None => None,
                        Some(s) => Some(s.trim().parse::<u64>().with_context(|| {
                            format!("{origin} 中 expected.{name} 不是十进制整数")
                        })?),
                    };
                builder.set_expected(name, count, origin)?;
            }
        }
        Value::Array(list) => {
            for item in list {
                builder.ingest_expected_row(object(item, origin, "expected")?, origin)?;
            }
        }
        _ => bail!("{origin} 中 expected 应为对象或数组"),
    }
    Ok(())
}

fn ingest_element(builder: &mut Builder, value: &Value, origin: &str) -> Result<()> {
    let obj = object(value, origin, "顶层数组")?;
    if has_marker(obj, ACT_MARKERS) {
        builder.ingest_act_record(obj, origin)
    } else if has_marker(obj, COMMENT_MARKERS) {
        builder.ingest_comment_row(obj, origin, None, None)
    } else if has_marker(obj, ASSET_MARKERS) {
        builder.ingest_asset_row(obj, origin)
    } else if has_marker(obj, &["id", "text", "content", "date"]) {
        builder.ingest_record_row(obj, origin)
    } else {
        bail!("无法识别的 JSON 数组元素：{origin}")
    }
}

fn ingest_rows<F>(
    builder: &mut Builder,
    obj: &Map<String, Value>,
    keys: &[&str],
    origin: &str,
    mut f: F,
) -> Result<()>
where
    F: FnMut(&mut Builder, &Map<String, Value>, &str) -> Result<()>,
{
    for key in keys {
        let Some(value) = util::field(obj, &[key])? else {
            continue;
        };
        for item in array(value, origin, key)? {
            f(builder, object(item, origin, key)?, origin)?;
        }
    }
    Ok(())
}

/// 递归展开一层常见包装；无法判断的顶层结构直接报错，不静默略过。
pub fn ingest_document(
    builder: &mut Builder,
    value: &Value,
    origin: &str,
    depth: usize,
) -> Result<()> {
    if depth > 3 {
        bail!("JSON 包装层数过多：{origin}");
    }
    match value {
        Value::Array(list) => {
            for item in list {
                ingest_element(builder, item, origin)?;
            }
            Ok(())
        }
        Value::Object(obj) => {
            if let Some(v) = util::field(obj, &["format"])? {
                if util::scalar(v)?.as_deref() != Some("family-qbb/1") {
                    bail!("不支持的 format（仅接受 family-qbb/1）：{origin}");
                }
            }
            let known = obj.keys().any(|k| {
                DOCUMENT_KEYS
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(k.as_str()))
            });
            if !known {
                if let Some(inner) = util::field(obj, WRAPPERS)? {
                    return ingest_document(builder, inner, origin, depth + 1);
                }
                if has_marker(obj, ACT_MARKERS) {
                    return builder.ingest_act_record(obj, origin);
                }
                if has_marker(obj, COMMENT_MARKERS) {
                    return builder.ingest_comment_row(obj, origin, None, None);
                }
                bail!("不支持的 JSON 顶层结构：{origin}");
            }
            for key in util::unknown_keys(obj, DOCUMENT_KEYS) {
                builder.gaps.add(
                    "unknown_json_field",
                    "document",
                    &format!("{origin}:{key}"),
                    "未认识的顶层键，未纳入清单（可能含签名地址、会话或凭据）",
                );
            }
            // 显式文件映射先于记录与评论，保证来源键可被引用。
            ingest_rows(
                builder,
                obj,
                &["assets", "files", "file_map"],
                origin,
                |b, row, o| b.ingest_asset_row(row, o),
            )?;
            for key in ["records"] {
                if let Some(value) = util::field(obj, &[key])? {
                    for item in array(value, origin, key)? {
                        let row = object(item, origin, key)?;
                        if has_marker(row, ACT_MARKERS) {
                            builder.ingest_act_record(row, origin)?;
                        } else {
                            builder.ingest_record_row(row, origin)?;
                        }
                    }
                }
            }
            ingest_rows(
                builder,
                obj,
                &["comments", "replies"],
                origin,
                |b, row, o| b.ingest_comment_row(row, o, None, None),
            )?;
            ingest_rows(builder, obj, &["attachments"], origin, |b, row, o| {
                b.ingest_attachment_row(row, o)
            })?;
            ingest_rows(
                builder,
                obj,
                &["reactions", "likes"],
                origin,
                |b, row, o| b.ingest_reaction_row(row, o),
            )?;
            ingest_rows(
                builder,
                obj,
                &["authors", "members"],
                origin,
                |b, row, o| b.ingest_author_row(row, o),
            )?;
            for key in ["expected", "counts"] {
                if let Some(value) = util::field(obj, &[key])? {
                    ingest_expected(builder, value, origin)?;
                }
            }
            Ok(())
        }
        _ => bail!("不支持的 JSON 顶层类型：{origin}"),
    }
}

pub fn ingest_json(builder: &mut Builder, text: &str, origin: &str) -> Result<()> {
    let value: Value =
        serde_json::from_str(text).with_context(|| format!("JSON 解析失败：{origin}"))?;
    ingest_document(builder, &value, origin, 0)
}
