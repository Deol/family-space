//! 标准化清单的中间表示、字段白名单取值与关系校验。

use anyhow::{bail, Context, Result};
use family_core::{Asset, Comment, Counts, Manifest, Record, Source};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

use crate::inventory::Inventory;
use crate::util::{self, aliases, Gaps};

/// 记录与媒体的关联证据；`path` 必须命中实际文件，`asset_id` 必须命中显式映射。
#[derive(Clone, Debug)]
pub struct Link {
    pub record_id: String,
    pub asset_id: Option<String>,
    pub path: Option<String>,
    pub item_id: Option<String>,
    pub position: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub id: String,
    pub comment_id: Option<String>,
    pub asset_id: Option<String>,
    pub kind: Option<String>,
    pub path: Option<String>,
    pub body: Option<String>,
    pub time_raw: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Reaction {
    pub id: Option<String>,
    pub target_kind: String,
    pub target_id: String,
    pub author_id: Option<String>,
    pub emoji: String,
    pub time_raw: Option<String>,
}

pub const ASSET_KEYS: &[&str] = &[
    "id",
    "asset_id",
    "assetId",
    "fileId",
    "file_id",
    "itemId",
    "item_id",
    "path",
    "filePath",
    "file_path",
    "relativePath",
    "relative_path",
    "fileName",
    "file_name",
    "locator",
    "record_id",
    "recordId",
    "actid",
    "position",
    "sort",
    "order",
    "seq",
    "kind",
    "type",
    "mediaType",
    "captured_at",
    "capturedAt",
    "author_id",
    "authorId",
    "author_name",
    "authorName",
    "sha256",
    "bytes",
    "size",
    "quality",
];
pub const RECORD_KEYS: &[&str] = &[
    "id",
    "key",
    "actid",
    "actId",
    "recordId",
    "record_id",
    "kind",
    "type",
    "recordKind",
    "text",
    "content",
    "description",
    "desc",
    "des",
    "comments",
    "commentList",
    "comment_list",
    "assets",
    "assetList",
    "files",
    "fileList",
    "itemList",
    "items",
    "date",
    "day",
    "recordDate",
    "actiDate",
    "line_date",
    "published_at",
    "publishedAt",
    "publishTime",
    "createdAt",
    "createTime",
    "actiTime",
    "acti_time",
    "time",
    "timestamp",
    "updated_at",
    "updatedAt",
    "updateTime",
    "update_time",
    "editTime",
    "author_id",
    "authorId",
    "userId",
    "user_id",
    "author_name",
    "authorName",
    "nickName",
    "name",
    "status",
];
pub const ITEM_KEYS: &[&str] = &[
    "id",
    "itemId",
    "item_id",
    "itemKey",
    "fileId",
    "file_id",
    "asset_id",
    "assetId",
    "path",
    "filePath",
    "file_path",
    "relativePath",
    "fileName",
    "file_name",
    "position",
    "sort",
    "order",
    "seq",
    "kind",
    "type",
    "mediaType",
    "status",
];
pub const COMMENT_KEYS: &[&str] = &[
    "id",
    "key",
    "cid",
    "commentId",
    "comment_id",
    "target_kind",
    "targetKind",
    "targetType",
    "target_type",
    "target",
    "target_id",
    "targetId",
    "targetKey",
    "recordId",
    "record_id",
    "actid",
    "parent_id",
    "parentId",
    "replyId",
    "reply_id",
    "author_id",
    "authorId",
    "userId",
    "user_id",
    "uid",
    "author_name",
    "authorName",
    "nickName",
    "name",
    "body",
    "content",
    "text",
    "comment",
    "message",
    "time_raw",
    "timeRaw",
    "time",
    "commentTime",
    "createTime",
    "createdAt",
    "created_at",
    "updated_at",
    "updateTime",
    "at_ms",
    "atMs",
    "offsetMs",
    "attachment_id",
    "attachmentId",
    "replies",
    "replyList",
    "reply_list",
    "children",
    "status",
    "emoji",
    "reaction",
];
pub const ATTACHMENT_KEYS: &[&str] = &[
    "id",
    "key",
    "attachmentId",
    "attachment_id",
    "comment_id",
    "commentId",
    "asset_id",
    "assetId",
    "kind",
    "type",
    "path",
    "filePath",
    "body",
    "content",
    "text",
    "description",
    "time_raw",
    "time",
    "emoji",
];
pub const REACTION_KEYS: &[&str] = &[
    "id",
    "key",
    "reactionId",
    "reaction_id",
    "likeId",
    "target_kind",
    "targetKind",
    "targetType",
    "target",
    "target_id",
    "targetId",
    "recordId",
    "author_id",
    "authorId",
    "userId",
    "emoji",
    "reaction",
    "sticker",
    "symbol",
    "code",
    "time_raw",
    "time",
    "createTime",
];
pub const AUTHOR_KEYS: &[&str] = &[
    "id",
    "key",
    "authorId",
    "author_id",
    "userId",
    "memberId",
    "uid",
    "name",
    "author_name",
    "authorName",
    "nickName",
    "displayName",
    "role",
    "relation",
    "title",
];
pub const EXPECTED_KEYS: &[&str] = &[
    "entity", "type", "kind", "name", "count", "total", "expected", "value", "n",
];

pub struct Builder {
    pub instance: String,
    pub assets: BTreeMap<String, Asset>,
    pub asset_ids: BTreeMap<String, String>,
    pub records: BTreeMap<String, Record>,
    pub comments: BTreeMap<String, Comment>,
    pub attachments: BTreeMap<String, Attachment>,
    pub comment_attachments: BTreeMap<String, Vec<String>>,
    pub reactions: Vec<Reaction>,
    pub authors: BTreeMap<String, String>,
    pub expected: [Option<u64>; 3],
    pub expected_set: [bool; 3],
    pub links: Vec<Link>,
    pub gaps: Gaps,
    pub skipped: u64,
}

impl Builder {
    pub fn new(instance: &str, inventory: Inventory) -> Self {
        let mut asset_ids = BTreeMap::new();
        for (path, asset) in &inventory.assets {
            asset_ids.insert(asset.id.clone(), path.clone());
        }
        Builder {
            instance: instance.to_string(),
            assets: inventory.assets,
            asset_ids,
            records: BTreeMap::new(),
            comments: BTreeMap::new(),
            attachments: BTreeMap::new(),
            comment_attachments: BTreeMap::new(),
            reactions: Vec::new(),
            authors: BTreeMap::new(),
            expected: [None, None, None],
            expected_set: [false; 3],
            links: Vec::new(),
            gaps: Gaps::default(),
            skipped: inventory.skipped,
        }
    }

    /// 未认识的键名也会进缺口的 key，先脱敏键名本身。
    fn gap_key(&mut self, origin: &str, key: &str) -> String {
        let (clean, changed) = util::redact(&format!("{origin}:{key}"));
        if changed {
            self.gaps.add(
                "sensitive_value_redacted",
                "key",
                "unknown_field_key",
                "未认识的字段名含疑似凭据或签名地址，已替换为 [redacted]",
            );
        }
        clean
    }

    pub fn unknown(
        &mut self,
        row: &Map<String, Value>,
        recognized: &[&str],
        entity: &str,
        origin: &str,
    ) {
        for key in util::unknown_keys(row, recognized) {
            let gap_key = self.gap_key(origin, &key);
            self.gaps.add(
                "unknown_json_field",
                entity,
                &gap_key,
                "未认识的字段或列，未纳入清单（可能含签名地址、会话或凭据）",
            );
        }
    }

    pub fn unknown_columns(&mut self, columns: &[String], recognized: &[&str], table: &str) {
        for column in util::unknown_keys(
            &columns
                .iter()
                .map(|c| (c.clone(), Value::Null))
                .collect::<Map<String, Value>>(),
            recognized,
        ) {
            let gap_key = self.gap_key(table, &column);
            self.gaps.add(
                "unknown_csv_column",
                "table",
                &gap_key,
                "未认识的 CSV 列，未纳入清单",
            );
        }
    }

    /// 身份键不能被脱敏，出现可疑内容直接报错。
    fn safe_id(&self, raw: &str, entity: &str, key: &str) -> Result<String> {
        if raw.is_empty() || raw.chars().any(char::is_control) {
            bail!("{entity} 的标识为空或含控制字符（{key}）");
        }
        if util::has_sensitive(raw) {
            bail!("{entity} 的标识含疑似凭据或签名地址，拒绝写入清单（{key}）");
        }
        Ok(raw.to_string())
    }

    /// 正文/人名只做片段级脱敏，保留 emoji 与原文其余部分，并登记缺口。
    fn safe_text(&mut self, raw: &str, entity: &str, key: &str) -> String {
        let (clean, changed) = util::redact(raw);
        if changed {
            self.gaps.add(
                "sensitive_value_redacted",
                entity,
                key,
                "疑似凭据或签名地址已替换为 [redacted]，原文其余部分保留",
            );
        }
        if util::looks_like_emoji_shortcode(raw) {
            self.gaps.add(
                "emoji_shortcode",
                entity,
                key,
                "疑似表情短码，未推断语义、未替换，原文保留待人工核对",
            );
        }
        clean
    }

    fn add_record(&mut self, record: Record) -> Result<()> {
        if let Some(old) = self.records.get(&record.id) {
            if serde_json::to_string(old).unwrap_or_default()
                != serde_json::to_string(&record).unwrap_or_default()
            {
                bail!("同一记录来源键出现内容冲突：{}", record.id);
            }
            return Ok(());
        }
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    fn add_comment(&mut self, comment: Comment) -> Result<()> {
        if let Some(old) = self.comments.get(&comment.id) {
            if serde_json::to_string(old).unwrap_or_default()
                != serde_json::to_string(&comment).unwrap_or_default()
            {
                bail!("同一评论来源键出现内容冲突：{}", comment.id);
            }
            return Ok(());
        }
        self.comments.insert(comment.id.clone(), comment);
        Ok(())
    }

    pub fn set_expected(&mut self, entity: &str, count: Option<u64>, origin: &str) -> Result<()> {
        let (entity, redacted) = util::redact(entity);
        if redacted {
            self.gaps.add(
                "sensitive_value_redacted",
                "counts",
                "expected_entity",
                "分母对象名含疑似凭据或签名地址，已替换为 [redacted]",
            );
        }
        let index = match entity.to_ascii_lowercase().as_str() {
            "asset" | "assets" => 0,
            "record" | "records" => 1,
            "comment" | "comments" => 2,
            _ => {
                self.gaps.add(
                    "unknown_expected_entity",
                    "counts",
                    &entity,
                    "分母对象类型未认识，未写入 expected",
                );
                return Ok(());
            }
        };
        if self.expected_set[index] && self.expected[index] != count {
            bail!("{origin} 中 {entity} 的源端总数前后不一致");
        }
        self.expected_set[index] = true;
        self.expected[index] = count;
        Ok(())
    }

    /// 显式完整文件映射：用真实来源键替换路径临时键，并核对摘要/长度/类型。
    pub fn ingest_asset_row(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        self.unknown(row, ASSET_KEYS, "asset", origin);
        let path_raw = util::req_str(row, aliases::PATH, "媒体相对路径")?;
        if util::has_sensitive(&path_raw) {
            bail!("媒体相对路径含疑似凭据或签名地址，拒绝写入清单");
        }
        let rel = util::safe_rel(&path_raw).context("显式映射中的路径不合法")?;
        let path = rel.to_string_lossy().to_string();
        if !self.assets.contains_key(&path) {
            self.gaps.add(
                "unmapped_asset_path",
                "asset",
                &path,
                "显式映射指向快照中不存在的相对路径，未创建媒体对象",
            );
            return Ok(());
        }
        let id_raw = util::opt_str(row, aliases::ASSET_ID)?;
        if let Some(id) = &id_raw {
            let id = self.safe_id(id, "asset", &path)?;
            if let Some(previous) = self.asset_ids.get(&id) {
                if previous != &path {
                    bail!("同一媒体来源键映射到两个不同文件：{id}");
                }
            }
            let asset = self.assets.get_mut(&path).expect("已检查存在");
            if asset.id != id {
                if asset.metadata.get("id_basis").and_then(|v| v.as_str()) == Some("explicit") {
                    bail!("同一文件出现两个不同的显式媒体来源键：{path}");
                }
                self.asset_ids.remove(&asset.id);
                asset.id = id.clone();
                self.asset_ids.insert(id.clone(), path.clone());
                if let Value::Object(meta) = &mut asset.metadata {
                    meta.insert("id_basis".into(), json!("explicit"));
                    meta.insert("source_key".into(), json!(id.clone()));
                }
            }
        }
        let sha = util::opt_str(row, aliases::SHA256)?;
        let bytes: Option<u64> = util::opt_int(row, aliases::BYTES)?;
        let kind = util::opt_str(row, aliases::KIND)?;
        let captured = util::checked_time(
            util::opt_str(row, &["captured_at", "capturedAt"])?,
            "asset",
            &path,
        )?;
        let raw_author_id = util::opt_str(row, aliases::AUTHOR_ID_FIELD)?;
        let raw_author_name = util::opt_str(row, aliases::AUTHOR_NAME)?;
        let quality = util::opt_str(row, aliases::QUALITY)?;
        let item_id = util::opt_str(row, aliases::ITEM_ID)?;
        let position: Option<u64> = util::opt_int(row, aliases::POSITION)?;
        let raw_record_id = util::opt_str(row, aliases::RECORD_REF)?;

        let author_id = raw_author_id
            .as_deref()
            .map(|v| self.safe_id(v, "asset", &path))
            .transpose()?;
        let author_name = raw_author_name
            .as_deref()
            .map(|v| self.safe_text(v, "asset", &path));
        let quality = quality
            .as_deref()
            .map(|v| self.safe_text(v, "asset", &path));
        let item_id = item_id
            .as_deref()
            .map(|v| self.safe_id(v, "asset", &path))
            .transpose()?;
        let item_id_clean = item_id.clone();
        let record_id = raw_record_id
            .as_deref()
            .map(|v| self.safe_id(v, "record", origin))
            .transpose()?;
        if author_id.is_none() && author_name.is_some() {
            self.gaps.add(
                "author_id_missing",
                "asset",
                &path,
                "只有显示名、没有来源代号，未与其他同名成员合并",
            );
        }
        {
            let asset = self.assets.get_mut(&path).expect("已检查存在");
            if let Some(sha) = sha {
                if !sha.eq_ignore_ascii_case(&asset.sha256) {
                    bail!("显式映射的 sha256 与实际文件不符：{path}");
                }
            }
            if let Some(bytes) = bytes {
                if bytes != asset.bytes {
                    bail!("显式映射的字节数与实际文件不符：{path}");
                }
            }
            if let Some(kind) = kind {
                if kind.to_ascii_lowercase() != asset.kind {
                    bail!("显式映射的媒体类型与扩展名推定的类型不符：{path}");
                }
            }
            if captured.is_some() {
                asset.captured_at = captured.clone();
            }
            if author_id.is_some() {
                asset.author_id = author_id;
            }
            if author_name.is_some() {
                asset.author_name = author_name;
            }
        }
        let mut meta = match self.assets.get(&path).map(|a| a.metadata.clone()) {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        meta.insert("mapping_origin".into(), json!(origin));
        if let Some(q) = quality {
            meta.insert("quality".into(), json!(q));
        }
        if let Some(i) = item_id_clean {
            meta.insert("item_id".into(), json!(i));
        }
        if let Some(p) = position {
            meta.insert("position".into(), json!(p));
        }
        util::attach_time(
            &mut meta,
            "captured_at",
            captured.as_deref(),
            &mut self.gaps,
            "asset",
            &path,
        );
        let asset_id = {
            let asset = self.assets.get_mut(&path).expect("已检查存在");
            asset.metadata = Value::Object(meta);
            asset.id.clone()
        };
        if let Some(record_id) = record_id {
            self.links.push(Link {
                record_id,
                asset_id: Some(asset_id),
                path: None,
                item_id,
                position,
            });
        }
        Ok(())
    }

    fn build_record(
        &mut self,
        row: &Map<String, Value>,
        origin: &str,
        published_override: Option<(String, &'static str)>,
    ) -> Result<Record> {
        self.unknown(row, RECORD_KEYS, "record", origin);
        let id = util::req_str(row, aliases::RECORD_ID, "记录 ID")?;
        let id = self.safe_id(&id, "record", origin)?;
        let kind = util::opt_str(row, aliases::KIND)?.unwrap_or_else(|| "post".to_string());
        if !matches!(kind.as_str(), "post" | "posting" | "growth_day") {
            bail!("不支持的记录类型（{kind}）；核心清单只接受 post / posting / growth_day");
        }
        let text = util::opt_str(row, aliases::TEXT)?.unwrap_or_default();
        let text = self.safe_text(&text, "record", &id);
        let date = util::checked_time(util::opt_str(row, aliases::DATE)?, "record", &id)?;
        let time_source = published_override.as_ref().map(|(_, source)| *source);
        let published = match published_override {
            Some((raw, _)) => Some(raw),
            None => util::opt_str(row, aliases::PUBLISHED)?,
        };
        let published = util::checked_time(published, "record", &id)?;
        let updated = util::checked_time(util::opt_str(row, aliases::UPDATED)?, "record", &id)?;
        let author_id = util::opt_str(row, aliases::AUTHOR_ID_FIELD)?;
        let author_name = util::opt_str(row, aliases::AUTHOR_NAME)?;
        let status = util::opt_str(row, aliases::STATUS)?;
        let mut meta = Map::new();
        meta.insert("evidence".into(), json!(origin));
        if let Some(source) = time_source {
            meta.insert("time_source".into(), json!(source));
        }
        if let Some(s) = &status {
            meta.insert(
                "source_status".into(),
                json!(self.safe_text(s, "record", &id)),
            );
        }
        util::attach_time(
            &mut meta,
            "date",
            date.as_deref(),
            &mut self.gaps,
            "record",
            &id,
        );
        util::attach_time(
            &mut meta,
            "published_at",
            published.as_deref(),
            &mut self.gaps,
            "record",
            &id,
        );
        util::attach_time(
            &mut meta,
            "updated_at",
            updated.as_deref(),
            &mut self.gaps,
            "record",
            &id,
        );
        if author_id.is_none() && author_name.is_some() {
            self.gaps.add(
                "author_id_missing",
                "record",
                &id,
                "只有显示名、没有来源代号，未与其他同名成员合并",
            );
        }
        Ok(Record {
            id,
            kind,
            text,
            assets: Vec::new(),
            date,
            published_at: published,
            updated_at: updated,
            author_id: author_id
                .as_deref()
                .map(|v| self.safe_id(v, "record", origin))
                .transpose()?,
            author_name: author_name
                .as_deref()
                .map(|v| self.safe_text(v, "record", origin)),
            metadata: Value::Object(meta),
        })
    }

    /// 标准化记录行（records.csv 或标准化 JSON 的 records 数组元素）。
    pub fn ingest_record_row(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        let record = self.build_record(row, origin, None)?;
        self.add_record(record)?;
        self.ingest_record_assets(row, origin)?;
        Ok(())
    }

    fn ingest_record_assets(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        let id = util::req_str(row, aliases::RECORD_ID, "记录 ID")?;
        if let Some(value) = util::field(row, &["comments", "commentList", "comment_list"])? {
            for comment in value.as_array().context("记录内的评论需要是数组")? {
                let entry = comment.as_object().context("评论需要是对象")?;
                let kind = util::opt_str(entry, aliases::TARGET_KIND)?;
                let target = util::opt_str(entry, aliases::TARGET_ID)?;
                if kind.as_deref() == Some("asset") {
                    self.ingest_comment_row(entry, origin, None, None)?;
                } else {
                    if target.as_ref().is_some_and(|v| v != &id) {
                        bail!("评论与外层记录不一致");
                    }
                    self.ingest_comment_row(entry, origin, None, Some(("record", &id)))?;
                }
            }
        }
        let Some(value) = util::field(row, &["assets", "assetList", "files", "fileList"])? else {
            return Ok(());
        };
        let Value::Array(list) = value else {
            bail!("{origin} 中记录的 assets 应为数组");
        };
        for (index, entry) in list.iter().enumerate() {
            match entry {
                Value::String(s) => {
                    // 同一字符串可能是显式媒体来源键，也可能是完整相对路径；
                    // 到 finish 阶段才解析，避免受文件处理顺序影响。
                    self.links.push(Link {
                        record_id: id.clone(),
                        asset_id: Some(s.clone()),
                        path: Some(s.clone()),
                        item_id: None,
                        position: Some(index as u64),
                    });
                }
                Value::Object(obj) => self.ingest_item(&id, obj, origin, Some(index as u64))?,
                _ => bail!("{origin} 中记录的 assets 元素应为 ID 字符串或对象"),
            }
        }
        Ok(())
    }

    /// itemList 条目：只有完整路径或已映射的媒体 ID 才能建立关联。
    fn ingest_item(
        &mut self,
        record_id: &str,
        item: &Map<String, Value>,
        origin: &str,
        position: Option<u64>,
    ) -> Result<()> {
        self.unknown(item, ITEM_KEYS, "item", origin);
        let item_id = util::opt_str(item, aliases::ITEM_ID)?
            .as_deref()
            .map(|v| self.safe_id(v, "item", origin))
            .transpose()?;
        let asset_id = util::opt_str(item, &["asset_id", "assetId", "fileId", "file_id", "fid"])?
            .as_deref()
            .map(|v| self.safe_id(v, "item", origin))
            .transpose()?;
        let path = util::opt_str(item, aliases::PATH)?;
        let position = util::opt_int(item, aliases::POSITION)?.or(position);
        if let Some(p) = &path {
            if util::has_sensitive(p) {
                bail!("{origin} 中 itemList 路径含疑似凭据或签名地址");
            }
            util::safe_rel(p).with_context(|| format!("{origin} 中 itemList 路径不合法"))?;
        }
        if path.is_none() && asset_id.is_none() {
            self.gaps.add(
                "item_without_path",
                "record",
                record_id,
                "itemList 条目没有完整文件路径或已映射媒体 ID；不按同日、文件尾号或近似画面串接",
            );
            return Ok(());
        }
        self.links.push(Link {
            record_id: record_id.to_string(),
            asset_id,
            path,
            item_id,
            position,
        });
        Ok(())
    }

    /// 常见本地 JSON：`actid` / `actiTime` / `updateTime` / `itemList`。
    pub fn ingest_act_record(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        let acti = util::opt_str(row, &["actiTime", "acti_time", "actTime"])?;
        let update = util::opt_str(row, &["updateTime", "update_time"])?;
        let positive =
            |s: &str| s.bytes().all(|b| b.is_ascii_digit()) && s.bytes().any(|b| b != b'0');
        let (published, source): (Option<String>, &'static str) = match acti {
            Some(v) if positive(&v) => (Some(v), "actiTime"),
            _ => {
                let id = util::req_str(row, aliases::RECORD_ID, "记录 ID")?;
                self.gaps.add(
                    "time_fallback",
                    "record",
                    &id,
                    "actiTime 非正数或缺失，回退到 updateTime 原始值；它只是更新时间，不是发布或拍摄时刻",
                );
                (update, "updateTime")
            }
        };
        let mut copy = row.clone();
        if source == "actiTime" && util::opt_str(row, aliases::DATE)?.is_none() {
            copy.insert("date".into(), json!(published));
        }
        copy.retain(|k, _| {
            !["actitime", "acti_time", "acttime"].contains(&k.to_ascii_lowercase().as_str())
        });
        let mut record = self.build_record(&copy, origin, None)?;
        record.metadata["time_source"] = json!(source);
        record.metadata["acti_time_raw"] = json!(util::checked_time(
            util::opt_str(row, &["actiTime", "acti_time", "actTime"])?,
            "record",
            &record.id
        )?);
        if source == "updateTime" {
            record.metadata["directory_time_hint"] = json!(record.updated_at);
        }
        let record_id = record.id.clone();
        self.add_record(record)?;
        self.ingest_record_assets(row, origin)?;
        if let Some(value) = util::field(row, &["itemList", "item_list", "items"])? {
            let Value::Array(list) = value else {
                bail!("{origin} 中 itemList 应为数组");
            };
            for (index, item) in list.iter().enumerate() {
                let Value::Object(obj) = item else {
                    bail!("{origin} 中 itemList 元素应为对象");
                };
                self.ingest_item(&record_id, obj, origin, Some(index as u64))?;
            }
        }
        Ok(())
    }

    /// 评论或回复行；`parent_hint`/`thread` 仅由嵌套 replies 结构提供，属于结构证据。
    pub fn ingest_comment_row(
        &mut self,
        row: &Map<String, Value>,
        origin: &str,
        parent_hint: Option<&str>,
        thread: Option<(&str, &str)>,
    ) -> Result<()> {
        self.unknown(row, COMMENT_KEYS, "comment", origin);
        let id = util::req_str(row, aliases::COMMENT_ID, "评论 ID")?;
        let id = self.safe_id(&id, "comment", origin)?;
        let target_kind = match util::opt_str(row, aliases::TARGET_KIND)? {
            Some(v) => v,
            None => thread
                .map(|t| t.0.to_string())
                .context("缺少评论目标类型 target_kind，不能推断为记录或媒体")?,
        };
        if !matches!(target_kind.as_str(), "record" | "asset") {
            bail!("不支持的评论目标类型（{target_kind}），核心清单只接受 record / asset");
        }
        let target_id = match util::opt_str(row, aliases::TARGET_ID)? {
            Some(v) => v,
            None => thread
                .map(|t| t.1.to_string())
                .context("缺少评论目标 ID target_id")?,
        };
        let target_id = self.safe_id(&target_id, "comment", &id)?;
        if let Some((kind, tid)) = thread {
            if target_kind != kind || target_id != tid {
                bail!("回复显式跨讨论：{id}");
            }
        }
        let parent_id =
            util::opt_str(row, aliases::PARENT)?.or_else(|| parent_hint.map(str::to_string));
        if parent_hint.is_some() && parent_id.as_deref() != parent_hint {
            bail!("显式父评论与嵌套关系冲突");
        }
        let parent_id = parent_id
            .as_deref()
            .map(|p| self.safe_id(p, "comment", &id))
            .transpose()?;
        let author_id = util::opt_str(row, aliases::AUTHOR_ID_FIELD)?.unwrap_or_default();
        let author_id = if author_id.trim().is_empty() {
            // 同一行独有的稳定占位，绝不按显示名或人名去重合并。
            let digest = format!("{:x}", Sha256::digest(format!("{origin}:{id}").as_bytes()));
            self.gaps.add(
                "author_id_missing",
                "comment",
                &id,
                "缺少原作者来源代号，使用仅该行可复现的占位代号；同名成员未合并，需成员认领",
            );
            format!("unresolved-author-{digest}")
        } else {
            self.safe_id(&author_id, "comment", &id)?
        };
        let author_name = util::opt_str(row, aliases::AUTHOR_NAME)?;
        let body = util::opt_str(row, aliases::BODY)?.unwrap_or_default();
        let body = self.safe_text(&body, "comment", &id);
        let time_raw = util::checked_time(util::opt_str(row, aliases::TIME_RAW)?, "comment", &id)?;
        let updated_at = util::checked_time(util::opt_str(row, aliases::UPDATED)?, "comment", &id)?;
        let at_ms = match util::opt_str(row, aliases::AT_MS)? {
            None => None,
            Some(raw) => match raw.trim().parse::<i64>() {
                Ok(v) if v >= 0 => Some(v),
                _ => {
                    self.gaps.add(
                        "at_ms_invalid",
                        "comment",
                        &id,
                        "at_ms 不是非负十进制整数，留空；原值不进清单",
                    );
                    None
                }
            },
        };
        let attachment_id = util::opt_str(row, aliases::ATTACHMENT_REF)?;
        let status = util::opt_str(row, aliases::STATUS)?;
        let mut meta = Map::new();
        meta.insert("evidence".into(), json!(origin));
        if let Some(value) = util::opt_str(row, aliases::EMOJI)? {
            meta.insert(
                "emoji".into(),
                json!(self.safe_text(&value, "comment", &id)),
            );
        }
        if let Some(s) = &status {
            meta.insert(
                "source_status".into(),
                json!(self.safe_text(s, "comment", &id)),
            );
        }
        util::attach_time(
            &mut meta,
            "time_raw",
            time_raw.as_deref(),
            &mut self.gaps,
            "comment",
            &id,
        );
        util::attach_time(
            &mut meta,
            "updated_at",
            updated_at.as_deref(),
            &mut self.gaps,
            "comment",
            &id,
        );
        let comment = Comment {
            id: id.clone(),
            target_kind: target_kind.clone(),
            target_id: target_id.clone(),
            author_id,
            author_name: author_name
                .as_deref()
                .map(|v| self.safe_text(v, "comment", &id)),
            parent_id,
            body,
            time_raw,
            updated_at,
            at_ms,
            attachment_id: attachment_id
                .as_deref()
                .map(|v| self.safe_id(v, "comment", &id))
                .transpose()?,
            metadata: Value::Object(meta),
        };
        self.add_comment(comment)?;
        if let Some(value) = util::field(row, &["replies", "replyList", "reply_list", "children"])?
        {
            let Value::Array(list) = value else {
                bail!("{origin} 中 replies 应为数组");
            };
            for reply in list {
                let Value::Object(obj) = reply else {
                    bail!("{origin} 中 replies 元素应为对象");
                };
                self.ingest_comment_row(obj, origin, Some(&id), Some((&target_kind, &target_id)))?;
            }
        }
        Ok(())
    }

    pub fn ingest_attachment_row(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        self.unknown(row, ATTACHMENT_KEYS, "attachment", origin);
        let id = util::req_str(row, aliases::ATTACHMENT_ID, "附件 ID")?;
        let id = self.safe_id(&id, "attachment", origin)?;
        let comment_id = util::opt_str(row, &["comment_id", "commentId"])?
            .as_deref()
            .map(|v| self.safe_id(v, "attachment", origin))
            .transpose()?;
        let asset_id = util::opt_str(row, &["asset_id", "assetId"])?
            .as_deref()
            .map(|v| self.safe_id(v, "attachment", origin))
            .transpose()?;
        let kind = util::opt_str(row, aliases::KIND)?
            .as_deref()
            .map(|v| self.safe_text(v, "attachment", &id));
        let path = util::opt_str(row, aliases::PATH)?;
        let body = util::opt_str(row, aliases::BODY)?;
        let time_raw =
            util::checked_time(util::opt_str(row, aliases::TIME_RAW)?, "attachment", &id)?;
        if let Some(p) = &path {
            if util::has_sensitive(p) {
                bail!("{origin} 中附件路径含疑似凭据或签名地址");
            }
            util::safe_rel(p).with_context(|| format!("{origin} 中附件路径不合法"))?;
        }
        let attachment = Attachment {
            id: id.clone(),
            comment_id: comment_id.clone(),
            asset_id,
            kind,
            path,
            body: body
                .as_deref()
                .map(|v| self.safe_text(v, "attachment", &id)),
            time_raw,
        };
        if let Some(cid) = comment_id {
            self.comment_attachments
                .entry(cid)
                .or_default()
                .push(id.clone());
        } else {
            self.gaps.add(
                "unattached_attachment",
                "attachment",
                &id,
                "附件没有 comment_id，仅保留在附件表中，未挂到评论",
            );
        }
        if self.attachments.insert(id.clone(), attachment).is_some() {
            bail!("同一附件来源键重复：{id}");
        }
        Ok(())
    }

    pub fn ingest_reaction_row(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        self.unknown(row, REACTION_KEYS, "reaction", origin);
        let target_kind = util::req_str(row, aliases::TARGET_KIND, "表情目标类型")?;
        let target_id = self.safe_id(
            &util::req_str(row, &["target_id", "targetId", "targetKey"], "表情目标 ID")?,
            "reaction",
            origin,
        )?;
        let emoji = util::req_str(row, aliases::EMOJI, "表情原文")?;
        let emoji = self.safe_text(&emoji, "reaction", &target_id);
        let id = util::opt_str(row, aliases::REACTION_ID)?
            .as_deref()
            .map(|v| self.safe_id(v, "reaction", origin))
            .transpose()?;
        let author_id = util::opt_str(row, aliases::AUTHOR_ID_FIELD)?
            .as_deref()
            .map(|v| self.safe_id(v, "reaction", origin))
            .transpose()?;
        let time_raw = util::checked_time(
            util::opt_str(row, aliases::TIME_RAW)?,
            "reaction",
            &target_id,
        )?;
        self.reactions.push(Reaction {
            id,
            target_kind,
            target_id,
            author_id,
            emoji,
            time_raw,
        });
        Ok(())
    }

    pub fn ingest_author_row(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        self.unknown(row, AUTHOR_KEYS, "author", origin);
        let id = util::req_str(row, aliases::AUTHOR_ID, "成员来源代号")?;
        let id = self.safe_id(&id, "author", origin)?;
        let name = util::opt_str(row, aliases::AUTHOR_NAME)?;
        let role = util::opt_str(row, aliases::ROLE)?;
        let name = name.as_deref().map(|v| self.safe_text(v, "author", &id));
        if role.is_some() {
            self.gaps.add(
                "author_role_not_native",
                "author",
                &id,
                "成员角色/亲属称谓不入清单（仅显示用途），不推断为权限",
            );
        }
        if let Some(name) = name {
            self.authors.insert(id, name);
        }
        Ok(())
    }

    pub fn ingest_expected_row(&mut self, row: &Map<String, Value>, origin: &str) -> Result<()> {
        self.unknown(row, EXPECTED_KEYS, "counts", origin);
        let entity = util::req_str(row, aliases::ENTITY, "分母对象类型")?;
        let count: Option<u64> = util::opt_int(row, aliases::COUNT)?;
        self.set_expected(&entity, count, origin)
    }

    fn resolve_links(&mut self) -> Result<()> {
        let mut grouped: BTreeMap<String, Vec<(u64, String)>> = BTreeMap::new();
        let mut item_keys: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for link in &self.links {
            let mut asset_id = link
                .asset_id
                .as_ref()
                .filter(|id| self.asset_ids.contains_key(*id))
                .cloned();
            if asset_id.is_none() {
                if let Some(path) = &link.path {
                    let rel = util::safe_rel(path);
                    if let Ok(rel) = rel {
                        let key = rel.to_string_lossy().to_string();
                        asset_id = self.assets.get(&key).map(|a| a.id.clone());
                    }
                }
            }
            if asset_id.is_none() {
                let code = if link.path.is_some() {
                    "unmapped_item_path"
                } else {
                    "unmapped_asset_id"
                };
                self.gaps.add(
                    code,
                    "record",
                    &link.record_id,
                    "itemList/记录引用的媒体来源键或完整相对路径不在快照中，未建立关联",
                );
            }
            if let Some(id) = asset_id {
                if let Some(item) = &link.item_id {
                    item_keys
                        .entry(id.clone())
                        .or_default()
                        .insert(item.clone());
                }
                grouped
                    .entry(link.record_id.clone())
                    .or_default()
                    .push((link.position.unwrap_or(u64::MAX), id));
            }
        }
        for (asset_id, items) in item_keys {
            if let Some(path) = self.asset_ids.get(&asset_id).cloned() {
                if let Some(asset) = self.assets.get_mut(&path) {
                    if let Value::Object(meta) = &mut asset.metadata {
                        meta.insert(
                            "item_ids".into(),
                            Value::Array(items.into_iter().map(Value::String).collect()),
                        );
                    }
                }
            }
        }
        for (record_id, mut links) in grouped {
            let Some(record) = self.records.get_mut(&record_id) else {
                self.gaps.add(
                    "unmapped_record_link",
                    "record",
                    &record_id,
                    "媒体映射指向本清单中不存在的记录，未建立关联",
                );
                continue;
            };
            links.sort();
            let mut seen = BTreeSet::new();
            for (_, id) in links {
                if seen.insert(id.clone()) {
                    record.assets.push(id);
                }
            }
        }
        Ok(())
    }

    fn validate_comments(&mut self) -> Result<BTreeSet<String>> {
        let mut active: BTreeSet<String> = self.comments.keys().cloned().collect();
        for (id, comment) in &self.comments {
            let found = match comment.target_kind.as_str() {
                "record" => self.records.contains_key(&comment.target_id),
                "asset" => self.asset_ids.contains_key(&comment.target_id),
                other => bail!("不支持的评论目标类型（{other}）"),
            };
            if !found {
                self.gaps.add(
                    "unmatched_comment_target",
                    "comment",
                    id,
                    "评论目标不在本清单中，该评论及其缺口未进入清单",
                );
                active.remove(id);
            }
        }
        loop {
            let mut removed = false;
            for id in active.clone() {
                let comment = &self.comments[&id];
                if let Some(parent) = &comment.parent_id {
                    if !active.contains(parent) {
                        self.gaps.add(
                            "missing_parent_comment",
                            "comment",
                            &id,
                            "父评论未取得，未静默改成顶层留言",
                        );
                        active.remove(&id);
                        removed = true;
                        continue;
                    }
                    let p = &self.comments[parent];
                    if p.target_kind != comment.target_kind || p.target_id != comment.target_id {
                        bail!("回复跨讨论：{id}");
                    }
                }
            }
            if !removed {
                break;
            }
        }
        for id in &active {
            let mut visited = BTreeSet::new();
            let mut node = id;
            loop {
                if !visited.insert(node.clone()) {
                    bail!("回复关系成环：{id}");
                }
                let Some(parent) = self.comments[node].parent_id.as_ref() else {
                    break;
                };
                node = parent;
            }
        }
        Ok(active)
    }

    fn attach_attachments(&mut self, active: &BTreeSet<String>) -> Result<()> {
        let entries: Vec<(String, Vec<String>)> = self
            .comment_attachments
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (comment_id, ids) in entries {
            if !active.contains(&comment_id) {
                self.gaps.add(
                    "unattached_attachment",
                    "attachment",
                    &comment_id,
                    "附件指向不在清单中的评论，未挂载",
                );
                continue;
            }
            let mut values = Vec::new();
            for id in &ids {
                if let Some(a) = self.attachments.get(id) {
                    if let Some(asset) = &a.asset_id {
                        if !self.asset_ids.contains_key(asset) {
                            self.gaps.add(
                                "unmatched_attachment_asset",
                                "attachment",
                                id,
                                "附件引用的媒体来源键不在清单中",
                            );
                        }
                    }
                    if let Some(path) = &a.path {
                        if !self.assets.contains_key(path) {
                            self.gaps.add(
                                "unmapped_attachment_path",
                                "attachment",
                                id,
                                "附件引用的相对路径不在快照中",
                            );
                        }
                    }
                    let mut map = Map::new();
                    map.insert("id".into(), json!(a.id));
                    if let Some(v) = &a.comment_id {
                        map.insert("comment_id".into(), json!(v));
                    }
                    if let Some(v) = &a.kind {
                        map.insert("kind".into(), json!(v));
                    }
                    if let Some(v) = &a.asset_id {
                        map.insert("asset_id".into(), json!(v));
                    }
                    if let Some(v) = &a.path {
                        map.insert("path".into(), json!(v));
                    }
                    if let Some(v) = &a.body {
                        map.insert("body".into(), json!(v));
                    }
                    if let Some(v) = &a.time_raw {
                        map.insert("time_raw".into(), json!(v));
                    }
                    values.push(Value::Object(map));
                }
            }
            let comment = self.comments.get_mut(&comment_id).expect("已校验");
            if comment.attachment_id.is_none() {
                comment.attachment_id = ids.first().cloned();
            }
            if let Value::Object(meta) = &mut comment.metadata {
                meta.insert("attachments".into(), Value::Array(values));
            }
        }
        for (id, comment) in &mut self.comments {
            let Some(key) = comment.attachment_id.take() else {
                continue;
            };
            comment.metadata["source_attachment_id"] = json!(key);
            let media = if let Some(a) = self.attachments.get(&key) {
                if a.comment_id.as_ref().is_some_and(|c| c != id) {
                    bail!("评论引用了另一条评论的附件");
                }
                let by_id = a
                    .asset_id
                    .as_ref()
                    .filter(|v| self.asset_ids.contains_key(*v))
                    .cloned();
                let by_path = a
                    .path
                    .as_ref()
                    .and_then(|p| self.assets.get(p))
                    .map(|a| a.id.clone());
                if by_id.is_some() && by_path.is_some() && by_id != by_path {
                    bail!("附件的媒体标识和路径不一致");
                }
                by_id.or(by_path)
            } else {
                self.asset_ids.contains_key(&key).then_some(key)
            };
            if media.is_none() {
                self.gaps.add(
                    "unmatched_attachment",
                    "comment",
                    id,
                    "未取得附件对应的文件，原标识保留在 metadata",
                );
            }
            comment.attachment_id = media;
        }
        Ok(())
    }

    fn attach_reactions(&mut self) {
        if self.reactions.is_empty() {
            return;
        }
        self.gaps.add(
            "reaction_not_native",
            "counts",
            "reactions",
            "核心清单 v1 没有点赞/表情实体，只以白名单 metadata 保留原文，不生成评论、不推断全体点赞者",
        );
        let mut grouped: BTreeMap<(String, String), Vec<Value>> = BTreeMap::new();
        for r in &self.reactions {
            let mut map = Map::new();
            if let Some(v) = &r.id {
                map.insert("id".into(), json!(v));
            }
            if let Some(v) = &r.author_id {
                map.insert("author_id".into(), json!(v));
            }
            map.insert("emoji".into(), json!(r.emoji));
            if let Some(v) = &r.time_raw {
                map.insert("time_raw".into(), json!(v));
            }
            grouped
                .entry((r.target_kind.clone(), r.target_id.clone()))
                .or_default()
                .push(Value::Object(map));
        }
        for ((kind, id), values) in grouped {
            let target: Option<&mut Value> = match kind.as_str() {
                "record" => self.records.get_mut(&id).map(|r| &mut r.metadata),
                "asset" => self
                    .asset_ids
                    .get(&id)
                    .and_then(|p| self.assets.get_mut(p))
                    .map(|a| &mut a.metadata),
                _ => {
                    self.gaps.add(
                        "unmatched_reaction_target",
                        "reaction",
                        &id,
                        "表情目标类型未认识，未写入清单",
                    );
                    continue;
                }
            };
            match target {
                Some(Value::Object(meta)) => {
                    meta.insert("reactions".into(), Value::Array(values));
                }
                _ => self.gaps.add(
                    "unmatched_reaction_target",
                    "reaction",
                    &id,
                    "表情目标不在本清单中，未写入",
                ),
            }
        }
    }

    fn author_gaps(&mut self) {
        if !self.authors.is_empty() {
            self.gaps.add(
                "author_roster_not_native",
                "counts",
                "authors",
                "核心清单 v1 没有成员实体，来源代号与显示名保留在各实体字段；成员名册留在本地导出物",
            );
        }
        let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
        for name in self.authors.values() {
            *by_name.entry(name.clone()).or_default() += 1;
        }
        for (name, count) in by_name {
            if count > 1 {
                self.gaps.add(
                    "ambiguous_author_name",
                    "author",
                    &name,
                    "多个不同来源代号使用相同显示名，没有自动合并或去重",
                );
            }
        }
    }

    pub fn finish(mut self) -> Result<Manifest> {
        let provisional = self
            .assets
            .values()
            .filter(|a| {
                a.metadata.get("id_basis").and_then(|v| v.as_str()) == Some("relative_path")
            })
            .count();
        if provisional > 0 {
            self.gaps.add(
                "provisional_asset_id",
                "counts",
                "assets",
                format!("{provisional} 件媒体使用 local-<sha256(相对路径)> 临时身份，未经显式映射不能与平台文件 ID 对接"),
            );
        }
        self.resolve_links()?;
        let active = self.validate_comments()?;
        self.attach_attachments(&active)?;
        self.attach_reactions();
        self.author_gaps();
        if self.skipped > 0 {
            self.gaps.add(
                "unclassified_files",
                "counts",
                "assets",
                format!(
                    "{} 个非媒体文件计入 skipped，并逐项列入 unclassified_file 缺口",
                    self.skipped
                ),
            );
        }
        let counts = [
            self.assets.len() as u64,
            self.records.len() as u64,
            self.comments
                .iter()
                .filter(|(id, _)| active.contains(*id))
                .count() as u64,
        ];
        for (index, name) in ["assets", "records", "comments"].iter().enumerate() {
            match self.expected[index] {
                None => self.gaps.add(
                    "expected_unknown",
                    "counts",
                    name,
                    "未提供源端可确认总数，覆盖率未知；清单条数不能当分母",
                ),
                Some(expected) if expected != counts[index] => self.gaps.add(
                    "count_mismatch",
                    "counts",
                    name,
                    format!(
                        "源端可确认总数 {expected}，本清单 {} 条，差额需按类别核对",
                        counts[index]
                    ),
                ),
                _ => {}
            }
        }
        let assets = self.assets.into_values().collect::<Vec<_>>();
        let records = self.records.into_values().collect::<Vec<_>>();
        let (comments, pending_comments) = self
            .comments
            .into_values()
            .partition(|c| active.contains(&c.id));
        Ok(Manifest {
            version: 1,
            sources: vec![Source {
                source: "qbb".to_string(),
                instance: self.instance,
                scope_hash: None,
                expected: Counts {
                    assets: self.expected[0],
                    records: self.expected[1],
                    comments: self.expected[2],
                },
                assets,
                records,
                comments,
                pending_comments,
                skipped: self.skipped,
                gaps: std::mem::take(&mut self.gaps).into_vec(),
            }],
        })
    }
}
