//! Merge scoped offline observations. Never fetch a URL or promote an unbound file.
mod snapshot;

use crate::{
    builder::Builder,
    inventory_builder,
    util::{self, aliases},
};
use anyhow::{bail, ensure, Context, Result};
use family_core::{timestamp, Manifest};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

type Row = Map<String, Value>;
const ORIGIN: &str = "qbb-history-v1";
const SPACE: &[&str] = &["bid", "babyId", "baby_id"];
const ACT: &[&str] = &["actid", "actiId", "act_id", "record_id", "recordId"];
const MEDIA: &[&str] = &["fid", "asset_id", "assetId", "file_id", "fileId"];

pub struct History {
    pub manifest: Manifest,
    pub report: Value,
}

#[derive(Default)]
struct Observations {
    records: BTreeMap<String, Row>,
    comments: BTreeMap<String, Row>,
    media: BTreeMap<String, Row>,
    links: BTreeMap<(String, String), (u64, String)>,
    comment_counts: BTreeMap<String, u64>,
    reply_counts: BTreeMap<String, u64>,
    clock_evidence: BTreeMap<(&'static str, String), Row>,
    counts: BTreeMap<String, u64>,
    duplicates: usize,
    local_excluded: u64,
    scoped_out: usize,
    gaps: util::Gaps,
    partial_records: BTreeSet<String>,
    partial_replies: BTreeSet<String>,
    snapshots: usize,
    pages_continue: bool,
    pages_end: bool,
    ui_records: BTreeMap<String, u64>,
    ui_mode: Option<bool>,
}

fn clean_id(id: String) -> Result<String> {
    ensure!(
        !id.trim().is_empty()
            && !id.chars().any(char::is_control)
            && !util::has_sensitive(&id)
            && !id.contains("://"),
        "来源标识无效"
    );
    Ok(id)
}

fn selected(row: &Row, bid: &str, inherited: bool) -> Result<bool> {
    let own = util::opt_str(row, SPACE)?;
    if inherited {
        ensure!(own.as_deref().is_none_or(|s| s == bid), "内外层空间不一致");
        return Ok(true);
    }
    Ok(own.context("历史资料缺少空间标识 bid，不能猜测归属")? == bid)
}
fn count(map: &mut BTreeMap<String, u64>, id: &str, val: Option<u64>) -> Result<()> {
    if let Some(n) = val {
        ensure!(
            map.insert(id.to_string(), n).is_none_or(|old| old == n),
            "同一来源计数不一致，需要同一个截止点的快照"
        );
    }
    Ok(())
}
fn merge(target: &mut Row, src: Row) -> Result<()> {
    for (k, v) in src {
        if v.is_null() {
            continue;
        }
        if let Some(old) = target.get(&k) {
            ensure!(old == &v, "来源键相同但 {k} 不一致，拒绝静默覆盖");
        } else {
            target.insert(k, v);
        }
    }
    Ok(())
}
fn items<'a>(row: &'a Row, names: &[&str]) -> Result<&'a [Value]> {
    ensure!(
        row.iter()
            .filter(|(k, v)| !v.is_null() && names.iter().any(|n| k.eq_ignore_ascii_case(n)))
            .count()
            <= 1,
        "多个 {} 列表同时存在，需先确定对应关系",
        names[0]
    );
    match util::field(row, names)? {
        None => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        _ => bail!("{} 应为数组", names[0]),
    }
}
fn object(v: &Value) -> Result<&Row> {
    v.as_object().context("应为 JSON 对象")
}
fn flag(row: &Row, names: &[&str]) -> Result<bool> {
    match util::field(row, names)? {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) => match util::scalar(v)?.as_deref() {
            Some("0" | "false") => Ok(false),
            Some("1" | "true") => Ok(true),
            _ => bail!("无法解释 {} 的状态", names[0]),
        },
    }
}
fn take(row: &Row, keys: &[(&str, &[&str])]) -> Result<Row> {
    let mut map = Map::new();
    for (key, names) in keys {
        if let Some(s) = util::opt_str(row, names)? {
            map.insert(key.to_string(), Value::String(s));
        }
    }
    Ok(map)
}

impl Observations {
    fn clocks(&mut self, kind: &'static str, id: &str, row: &Row) -> Result<()> {
        let clocks = self.clock_evidence.entry((kind, id.into())).or_default();
        for name in [
            "actiTime",
            "actTime",
            "recordTime",
            "date",
            "published_at",
            "publishTime",
            "createTime",
            "created_at",
            "updateTime",
            "updated_at",
            "commentTime",
            "time_raw",
            "time",
            "timestamp",
        ] {
            let Some(raw) = util::checked_time(util::opt_str(row, &[name])?, kind, id)? else {
                continue;
            };
            merge(clocks, Map::from_iter([(name.to_string(), json!(raw))]))?;
        }
        Ok(())
    }

    fn comment(
        &mut self,
        bid: &str,
        row: &Row,
        target: Option<(&str, &str)>,
        parent: Option<&str>,
    ) -> Result<()> {
        selected(row, bid, true)?;
        let id = clean_id(util::req_str(row, aliases::COMMENT_ID, "commentId")?)?;
        if excluded(row)? {
            self.gaps.add(
                "unconfirmed_comment",
                "comment",
                &id,
                "本地待发或已删除状态，未进入正式历史",
            );
            self.local_excluded += 1;
            return Ok(());
        }
        let explicit_act = util::opt_str(row, ACT)?;
        let kind = util::opt_str(row, aliases::TARGET_KIND)?
            .or_else(|| target.map(|t| t.0.to_string()))
            .or_else(|| explicit_act.as_ref().map(|_| "record".into()))
            .context("缺少评论目标类型")?;
        let explicit = util::opt_str(row, &["target_id", "targetId", "targetKey"])?;
        let key = clean_id(
            explicit
                .or_else(|| {
                    if kind == "record" {
                        explicit_act.clone()
                    } else {
                        None
                    }
                })
                .or_else(|| target.map(|t| t.1.to_string()))
                .context("评论缺少目标 ID")?,
        )?;
        ensure!(
            matches!(kind.as_str(), "record" | "asset")
                && target.is_none_or(|(k, v)| k == kind && v == key),
            "评论目标冲突"
        );
        ensure!(
            kind != "record" || explicit_act.as_ref().is_none_or(|a| a == &key),
            "评论记录标识冲突"
        );
        let explicit_parent = util::opt_str(
            row,
            &["parentId", "parent_id", "parentCommentId", "parentKey"],
        )?;
        ensure!(
            parent.is_none() || explicit_parent.as_deref().is_none_or(|p| Some(p) == parent),
            "父评论与嵌套关系冲突"
        );
        let parent_id = explicit_parent.or_else(|| parent.map(String::from));
        ensure!(
            parent_id.is_some() || util::field(row, &["replyId", "reply_id"])?.is_none(),
            "孤立 replyId 语义不明，需补充明确的 parentId"
        );
        let mut entry = take(
            row,
            &[
                ("author_id", aliases::AUTHOR_ID_FIELD),
                ("author_name", aliases::AUTHOR_NAME),
                ("body", aliases::BODY),
                ("emoji", aliases::EMOJI),
                ("attachment_id", aliases::ATTACHMENT_REF),
                ("at_ms", aliases::AT_MS),
                (
                    "time_raw",
                    &[
                        "time_raw",
                        "commentTime",
                        "comment_time",
                        "createTime",
                        "createdAt",
                        "created_at",
                        "time",
                        "timestamp",
                    ],
                ),
                ("updated_at", aliases::UPDATED),
            ],
        )?;
        if !entry.contains_key("body")
            && !entry.contains_key("emoji")
            && !entry.contains_key("attachment_id")
        {
            self.gaps
                .add("body_missing", "comment", &id, "没有取得正文或附件");
        }
        entry.insert("id".into(), json!(id));
        entry.insert("target_kind".into(), json!(kind));
        entry.insert("target_id".into(), json!(key));
        if let Some(p) = parent_id {
            entry.insert("parent_id".into(), json!(clean_id(p)?));
        }
        if let Some(old) = self.comments.get(&id) {
            ensure!(
                old.get("parent_id") == entry.get("parent_id"),
                "同一评论存在不同回复关系"
            );
            self.duplicates += 1;
        }
        merge(self.comments.entry(id.clone()).or_default(), entry)?;
        self.clocks("comment", &id, row)?;
        count(
            &mut self.reply_counts,
            &id,
            util::opt_int(row, &["replyNum", "replyCount", "reply_count"])?,
        )?;
        if flag(row, &["hasReplyMore", "hasMoreReplies", "hasMoreReply"])? {
            self.partial_replies.insert(id.clone());
        }
        if util::field(row, &["localReplyList"])?.is_some() {
            self.gaps.add(
                "local_replies_unconfirmed",
                "comment",
                &id,
                "另有本地回复字段，未纳入已发布历史",
            );
        }
        for reply in items(
            row,
            &[
                "replyList",
                "replies",
                "children",
                "reply_list",
                "allReplyList",
            ],
        )? {
            self.comment(bid, object(reply)?, Some((&kind, &key)), Some(&id))?;
        }
        Ok(())
    }

    fn file(&mut self, bid: &str, row: &Row, record: Option<&str>, pos: u64) -> Result<()> {
        selected(row, bid, true)?;
        let nested = match util::field(row, &["data"])? {
            Some(Value::String(s)) => {
                Some(serde_json::from_str::<Value>(s).context("条目 data 不是可解析的 JSON")?)
            }
            Some(x) => Some(x.clone()),
            None => None,
        };
        let mut details = Row::new();
        for obj in [Some(row), nested.as_ref().map(object).transpose()?]
            .into_iter()
            .flatten()
        {
            selected(obj, bid, true)?;
            merge(
                &mut details,
                take(
                    obj,
                    &[
                        ("id", MEDIA),
                        (
                            "path",
                            &["relativePath", "relative_path", "path", "local_path"],
                        ),
                        ("sha256", &["sha256"]),
                        ("captured_at", &["captured_at", "capturedAt"]),
                    ],
                )?,
            )?;
        }
        let fid = clean_id(util::req_str(&details, &["id"], "完整媒体 ID（fid）")?)?;
        merge(self.media.entry(fid.clone()).or_default(), details)?;
        let own = util::opt_str(row, ACT)?;
        ensure!(
            record.is_none() || own.as_deref().is_none_or(|r| Some(r) == record),
            "条目与记录冲突"
        );
        if let Some(r) = record.or(own.as_deref()) {
            let item =
                clean_id(util::opt_str(row, aliases::ITEM_ID)?.unwrap_or_else(|| fid.clone()))?;
            let order = util::opt_int(row, aliases::POSITION)?.unwrap_or(pos);
            let link = (order, fid);
            let old = self
                .links
                .insert((clean_id(r.to_owned())?, item), link.clone());
            ensure!(
                old.as_ref().is_none_or(|p| p == &link),
                "同一媒体条目的位置或归属冲突"
            );
        }
        Ok(())
    }

    fn record(&mut self, bid: &str, row: &Row) -> Result<()> {
        selected(row, bid, true)?;
        let id = clean_id(util::req_str(row, aliases::RECORD_ID, "actid")?)?;
        if excluded(row)? {
            self.gaps.add(
                "unconfirmed_record",
                "record",
                &id,
                "本地或删除状态，未作为已发布记录迁入",
            );
            self.local_excluded += 1;
            return Ok(());
        }
        let mut fields = take(
            row,
            &[
                ("text", aliases::TEXT),
                ("author_id", aliases::AUTHOR_ID_FIELD),
                ("author_name", aliases::AUTHOR_NAME),
                (
                    "published_at",
                    &[
                        "published_at",
                        "publishTime",
                        "createTime",
                        "created_at",
                        "createdAt",
                    ],
                ),
                ("updated_at", aliases::UPDATED),
            ],
        )?;
        fields.insert("id".into(), json!(id));
        for key in ["recordTime", "actiTime", "actTime", "date", "day"] {
            if let Some(s) = util::opt_str(row, &[key])?
                .filter(|s| !s.trim().is_empty() && !matches!(s.as_str(), "0" | "-1"))
            {
                fields.insert("date".into(), json!(s));
                break;
            }
        }
        // A page of comments alone must not create an empty target record.
        if fields.len() > 1 || util::field(row, &["itemList", "item_list"])?.is_some() {
            merge(self.records.entry(id.clone()).or_default(), fields)?;
        }
        self.clocks("record", &id, row)?;
        count(
            &mut self.comment_counts,
            &id,
            util::opt_int(row, &["commentCount", "commentNum", "comment_count"])?,
        )?;
        if flag(
            row,
            &["hasMoreComments", "hasCommentMore", "hasMore", "hasNext"],
        )? {
            self.partial_records.insert(id.clone());
        }
        if util::field(row, &["localComments"])?.is_some() {
            self.gaps.add(
                "local_comments_unconfirmed",
                "record",
                &id,
                "另有本地留言字段，未自动合入已发布讨论",
            );
        }
        for (i, item) in items(row, &["itemList", "item_list"])?.iter().enumerate() {
            self.file(bid, object(item)?, Some(&id), i as u64)?;
        }
        for c in items(row, &["comments", "commentList", "comment_list"])? {
            let c = object(c)?;
            if util::opt_str(c, aliases::TARGET_KIND)?.as_deref() == Some("asset") {
                self.comment(bid, c, None, None)?;
            } else {
                self.comment(bid, c, Some(("record", &id)), None)?;
            }
        }
        Ok(())
    }

    fn page(&mut self, bid: &str, value: &Value) -> Result<()> {
        if let Value::Array(arr) = value {
            for x in arr {
                self.page(bid, x)?;
            }
            return Ok(());
        }
        let row = object(value)?;
        if !selected(row, bid, false)? {
            self.scoped_out += 1;
            return Ok(());
        }
        let ui = util::opt_str(row, &["origin"])?.as_deref() == Some("android_visible_ui");
        ensure!(
            self.ui_mode.replace(ui).is_none_or(|old| old == ui),
            "界面观察与平台结构化历史应分开核对"
        );
        if ui {
            ensure!(
                bid.starts_with("ui-") && row.get("expected").is_none(),
                "界面读取无法声明平台总数"
            );
            let observed = row
                .get("observed_at")
                .and_then(Value::as_u64)
                .context("缺少界面读取时间")?;
            let records = items(row, &["records"])?;
            ensure!(
                records.len() == 1 && row.len() == 5 && row.contains_key("issues"),
                "需要原始界面观察格式"
            );
            let record = object(&records[0])?;
            let id = clean_id(util::req_str(record, ACT, "界面记录代号")?)?;
            ensure!(
                id.starts_with("ui-") && self.ui_records.insert(id.clone(), observed).is_none(),
                "界面记录代号冲突"
            );
            self.gaps.add(
                "visible_ui_unverified",
                "record",
                &id,
                "仅从当前账号界面读到，标识为本地位置代号，未核实远端完整性、原始时刻和回复归属",
            );
            for issue in items(row, &["issues"])? {
                let code = issue
                    .as_str()
                    .filter(|s| {
                        s.len() <= 64 && s.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
                    })
                    .context("界面缺口格式不合法")?;
                self.gaps
                    .add(&format!("ui_{code}"), "record", &id, "原始页面存在待核对项");
            }
        }
        if let Some(expected) = util::field(row, &["expected"])? {
            for k in ["records", "comments", "assets"] {
                count(&mut self.counts, k, util::opt_int(object(expected)?, &[k])?)?;
            }
        }
        if util::field(row, &["commentId", "comment_id"])?.is_some() {
            return self.comment(bid, row, None, None);
        }
        if let Some(thread) = util::opt_str(row, &["page_kind"])? {
            ensure!(
                matches!(thread.as_str(), "comments" | "replies"),
                "未知的分页类型"
            );
            let act = clean_id(util::req_str(row, ACT, "评论页需要 actid")?)?;
            let parent = (thread == "replies")
                .then(|| {
                    util::req_str(row, &["parentId", "parent_id"], "回复页需要 parentId")
                        .and_then(clean_id)
                })
                .transpose()?;
            let total = util::opt_int(row, &["total"])?;
            let more = flag(row, &["hasMore", "hasNext"])?;
            if let Some(id) = &parent {
                count(&mut self.reply_counts, id, total)?;
                if more {
                    self.partial_replies.insert(id.clone());
                }
            } else {
                count(&mut self.comment_counts, &act, total)?;
                if more {
                    self.partial_records.insert(act.clone());
                }
            }
            ensure!(util::field(row, &["list"])?.is_some(), "评论页缺少 list");
            for item in items(row, &["list"])? {
                self.comment(
                    bid,
                    object(item)?,
                    Some(("record", &act)),
                    parent.as_deref(),
                )?;
            }
            return Ok(());
        }
        if util::field(row, ACT)?.is_some() {
            return self.record(bid, row);
        }
        ensure!(
            util::field(row, &["records"])?.is_some()
                || util::field(row, &["list"])?.is_some()
                || util::field(row, &["comments", "commentList"])?.is_some()
                || util::field(row, &["assets"])?.is_some()
                || util::field(row, &["expected"])?.is_some(),
            "未识别的历史资料格式"
        );
        if util::field(row, &["hasMore", "hasNext"])?.is_some() {
            if flag(row, &["hasMore", "hasNext"])? {
                self.pages_continue = true;
            } else {
                self.pages_end = true;
            }
        }
        for list in ["records", "list"] {
            for x in items(row, &[list])? {
                let entry = object(x)?;
                ensure!(
                    util::field(entry, &["commentId", "comment_id"])?.is_none(),
                    "独立评论页需要 page_kind=comments 以及明确记录 ID"
                );
                self.record(bid, entry)?;
            }
        }
        for x in items(row, &["comments", "commentList"])? {
            self.comment(bid, object(x)?, None, None)?;
        }
        for (i, x) in items(row, &["assets"])?.iter().enumerate() {
            self.file(bid, object(x)?, None, i as u64)?;
        }
        Ok(())
    }
}

enum Evidence<'a> {
    Sqlite(&'a Path),
    Page(&'a Value),
}

fn visit(files: &[PathBuf], mut accept: impl FnMut(Evidence<'_>) -> Result<()>) -> Result<()> {
    ensure!(!files.is_empty(), "需要至少一份历史资料");
    for (i, p) in files.iter().enumerate() {
        ensure!(fs::symlink_metadata(p)?.is_file(), "来源必须是普通文件");
        let mut reader = BufReader::new(File::open(p)?);
        if reader.fill_buf()?.starts_with(b"SQLite format 3\0") {
            accept(Evidence::Sqlite(p))?;
            continue;
        }
        if p.extension().is_some_and(|x| x == "jsonl" || x == "ndjson") {
            for (line, s) in reader.lines().enumerate() {
                let s = s?;
                if s.trim().is_empty() {
                    continue;
                }
                let v = serde_json::from_str(s.trim_start_matches('\u{feff}'))
                    .with_context(|| format!("第 {} 份文件第 {} 行 JSON 无效", i + 1, line + 1))?;
                accept(Evidence::Page(&v))?;
            }
        } else {
            let mut text = String::new();
            reader
                .read_to_string(&mut text)
                .context("需要明文 SQLite 或 UTF-8 JSON 快照")?;
            accept(Evidence::Page(&serde_json::from_str(
                text.trim_start_matches('\u{feff}'),
            )?))?;
        }
    }
    Ok(())
}

/// Resolve a single scope without emitting household identifiers to terminal logs.
pub fn unique_space(files: &[PathBuf]) -> Result<String> {
    let mut ids = BTreeSet::new();
    visit(files, |input| match input {
        Evidence::Sqlite(p) => snapshot::spaces(p, &mut ids),
        Evidence::Page(v) => {
            let rows = if let Some(a) = v.as_array() {
                a.as_slice()
            } else {
                std::slice::from_ref(v)
            };
            for item in rows {
                ids.insert(clean_id(util::req_str(
                    object(item)?,
                    SPACE,
                    "空间标识 bid",
                )?)?);
            }
            Ok(())
        }
    })?;
    ensure!(
        ids.len() == 1,
        "无法唯一确定来源空间，请检查资料并用 --bid 选择一个空间"
    );
    ids.pop_first().context("缺少来源空间")
}

/// Explicit local snapshots only. Inputs are grouped by stable source ID, not by time.
pub fn collect(root: &Path, instance: &str, bid: &str, files: &[PathBuf]) -> Result<History> {
    clean_id(bid.into())?;
    let mut data = Observations::default();
    visit(files, |input| match input {
        Evidence::Sqlite(p) => snapshot::read(&mut data, p, bid),
        Evidence::Page(v) => data.page(bid, v),
    })?;
    ensure!(
        !data.records.is_empty() || !data.comments.is_empty(),
        "在所选空间未找到可用记录或已关联留言，下载表和本地待发队列不足以重建历史"
    );
    ensure!(
        data.ui_records.is_empty() || (instance == bid && data.snapshots == 0),
        "界面采集需单独使用 ui- 开头的同名实例，不能混用快照"
    );
    data.finish(inventory_builder(root, instance)?, bid)
}

fn excluded(row: &Row) -> Result<bool> {
    for key in ["isLocal", "pending", "isDeleted", "deleted"] {
        if flag(row, &[key])? {
            return Ok(true);
        }
    }
    Ok(matches!(
        util::opt_str(row, &["status"])?.as_deref(),
        Some("deleted" | "draft" | "pending" | "failed" | "unsent")
    ))
}

fn precision<'a>(values: impl Iterator<Item = Option<&'a str>>) -> Value {
    let mut counts = BTreeMap::new();
    for raw in values {
        let clock = timestamp::parse(raw);
        let kind = if clock.seconds.is_some() {
            "instant"
        } else {
            clock.precision
        };
        *counts.entry(kind).or_insert(0u64) += 1;
    }
    json!(counts)
}

impl Observations {
    fn bind_media(&mut self, b: &mut Builder) -> Result<usize> {
        let mut hashes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for a in b.assets.values() {
            hashes
                .entry(a.sha256.clone())
                .or_default()
                .push(a.path.clone());
        }
        let mut matched = BTreeSet::new();
        for (fid, file) in &self.media {
            let explicit = util::opt_str(file, &["path"])?;
            let by_path = explicit.as_ref().filter(|p| b.assets.contains_key(*p));
            let sha = util::opt_str(file, &["sha256"])?;
            let by_hash = sha
                .as_ref()
                .and_then(|s| hashes.get(&s.to_ascii_lowercase()))
                .filter(|v| v.len() == 1)
                .map(|v| &v[0]);
            let Some(path) = by_path.or(by_hash) else {
                self.gaps.add(
                    "media_unbound",
                    "asset",
                    fid,
                    "没有精确的媒体相对路径或唯一完整哈希，不按文件尾号合并",
                );
                continue;
            };
            ensure!(
                matched.insert(path.clone()),
                "同一物理路径对应多个文件 ID，请先分别核对"
            );
            let mut row = file.clone();
            row.insert("path".into(), json!(path));
            b.ingest_asset_row(&row, ORIGIN)?;
        }
        let unbound = b.assets.len() - matched.len();
        // Avoid publishing unrelated files when one PC directory has several family spaces.
        b.assets.retain(|p, _| matched.contains(p));
        b.asset_ids.retain(|_, p| matched.contains(p));
        if unbound > 0 {
            self.gaps.add(
                "unbound_files",
                "asset",
                "pc",
                format!("有 {unbound} 个文件缺少此空间的明确关联，已从本次导入隔离"),
            );
        }
        for ((act, item), (pos, fid)) in &self.links {
            b.links.push(crate::builder::Link {
                record_id: act.clone(),
                asset_id: Some(fid.clone()),
                path: None,
                item_id: Some(item.clone()),
                position: Some(*pos),
            });
        }
        Ok(unbound)
    }

    fn finish(mut self, mut b: Builder, bid: &str) -> Result<History> {
        if self.pages_continue && (!self.pages_end || !self.counts.contains_key("records")) {
            self.gaps.add(
                "more_pages",
                "source",
                "history",
                "存在翻页标记，缺少末页或外部记录总数",
            );
        }
        let unbound = self.bind_media(&mut b)?;
        for (id, row) in &self.records {
            b.ingest_record_row(row, ORIGIN)?;
            if let Some(r) = b.records.get_mut(id) {
                r.metadata["source_clocks"] =
                    json!(self.clock_evidence.get(&("record", id.clone())));
                if let Some(t) = self.ui_records.get(id) {
                    r.metadata["visible_ui"] =
                        json!({"observed_at":t,"provisional_id":true,"remote_verified":false});
                }
            }
        }
        for (id, row) in &self.comments {
            b.ingest_comment_row(row, ORIGIN, None, None)?;
            if let Some(c) = b.comments.get_mut(id) {
                c.metadata["source_clocks"] =
                    json!(self.clock_evidence.get(&("comment", id.clone())));
                if let Some(t) = self.ui_records.get(&c.target_id) {
                    c.metadata["visible_ui"] =
                        json!({"observed_at":t,"provisional_id":true,"reply_link_verified":false});
                }
            }
        }
        for (key, n) in &self.counts {
            b.set_expected(key, Some(*n), ORIGIN)?;
        }
        let mut manifest = b.finish()?;
        let source = &mut manifest.sources[0];
        source.scope_hash = Some(family_core::hash_bytes(
            format!("qbb-bid-v1\0{bid}").as_bytes(),
        ));
        let mut totals = BTreeMap::<&str, u64>::new();
        let mut children = BTreeMap::<&str, u64>::new();
        for c in &source.comments {
            if c.target_kind == "record" {
                *totals.entry(&c.target_id).or_default() += 1;
            }
            if let Some(parent) = &c.parent_id {
                *children.entry(parent).or_default() += 1;
            }
        }
        let mut discrepancies = Vec::new();
        for key in &self.partial_records {
            if self
                .comment_counts
                .get(key)
                .is_none_or(|n| *n == 0 || Some(n) != totals.get(key.as_str()))
            {
                self.gaps.add(
                    "more_comments",
                    "record",
                    key,
                    "未能证明该记录的所有评论页已收齐",
                );
            }
        }
        for key in &self.partial_replies {
            if self
                .reply_counts
                .get(key)
                .is_none_or(|n| *n == 0 || Some(n) != children.get(key.as_str()))
            {
                self.gaps.add(
                    "more_replies",
                    "comment",
                    key,
                    "未能证明该评论的所有回复页已收齐",
                );
            }
        }
        for (entity, claimed, found, code) in [
            (
                "record",
                &self.comment_counts,
                &totals,
                "comment_count_mismatch",
            ),
            (
                "comment",
                &self.reply_counts,
                &children,
                "reply_count_mismatch",
            ),
        ] {
            for (key, n) in claimed {
                let actual = found.get(key.as_str()).copied().unwrap_or(0);
                if actual != *n {
                    self.gaps.add(code,entity,key,format!("来源标注 {n} 条，按当前口径关联 {actual} 条，需核实是否含回复或存在缺页"));
                    discrepancies
                        .push(json!({"entity":entity,"id":key,"declared":n,"linked":actual}));
                }
            }
        }
        let replies: u64 = children.values().sum();
        let unknown = source.expected.records.is_none()
            || source.expected.comments.is_none()
            || source.expected.assets.is_none();
        source.gaps.extend(self.gaps.into_vec());
        let mut kinds = BTreeMap::new();
        for g in &source.gaps {
            *kinds.entry(&g.code).or_insert(0usize) += 1;
        }
        let uncertain = source.gaps.iter().any(|g| {
            !matches!(
                g.code.as_str(),
                "filename_date_hint"
                    | "timestamp_unit_assumed"
                    | "date_only"
                    | "timezone_unknown"
                    | "emoji_shortcode"
                    | "expected_unknown"
                    | "snapshot_scope_unverified"
            )
        });
        let scope = if unknown {
            "unknown"
        } else if uncertain || source.skipped > 0 || !source.pending_comments.is_empty() {
            "incomplete"
        } else {
            "matched_declared_counts"
        };
        let times = json!({"records":precision(source.records.iter().map(|x|x.date.as_deref())),"comments":precision(source.comments.iter().map(|x|x.time_raw.as_deref())),"published":precision(source.records.iter().map(|x|x.published_at.as_deref()))});
        let precise = !source.comments.is_empty()
            && source.pending_comments.is_empty()
            && !source.records.is_empty()
            && times["comments"]["instant"].as_u64().unwrap_or_default()
                == source.comments.len() as u64
            && times["records"]["instant"].as_u64().unwrap_or_default()
                == source.records.len() as u64;
        let report = json!({"scope":scope,"remote_verified":false,"times":times,"expected":source.expected,
            "all_linked_record_and_comment_times_exact":precise,"sqlite_snapshots":self.snapshots,
            "linked":{"assets":source.assets.len(),"records":source.records.len(),"comments":source.comments.len(),"replies":replies},
            "duplicates":self.duplicates,"pending":source.pending_comments.len(),"local_excluded":self.local_excluded,"other_scopes":self.scoped_out,"unbound_files":unbound,"issues":kinds,"differences":discrepancies});
        Ok(History { manifest, report })
    }
}
