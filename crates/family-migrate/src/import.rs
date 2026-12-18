use anyhow::{bail, ensure, Context, Result};
use family_core::{hash_bytes, new_id, now, open, storage, timestamp::parse, Comment, Gap, Source};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
};

fn fingerprint(v: &impl serde::Serialize) -> Result<String> {
    Ok(hash_bytes(&serde_json::to_vec(v)?))
}

fn metadata(v: &Value) -> Result<String> {
    fn validate(v: &Value) -> Result<()> {
        match v {
            Value::Object(m) => {
                for (key, v) in m {
                    let key = key.to_lowercase().replace(['-', '_'], "");
                    ensure!(
                        !matches!(
                            key.as_str(),
                            "cookie"
                                | "authorization"
                                | "token"
                                | "actsecret"
                                | "accesstoken"
                                | "refreshtoken"
                                | "sessionkey"
                                | "password"
                                | "accesskeysecret"
                                | "secretkey"
                        ),
                        "metadata 包含凭据字段，请先移除"
                    );
                    validate(v)?;
                }
            }
            Value::Array(a) => {
                for item in a {
                    validate(item)?;
                }
            }
            Value::String(t) if t.contains("://") && t.contains('?') => {
                bail!("metadata 包含带参数的 URL，请移除后再导入")
            }
            _ => (),
        }
        Ok(())
    }
    validate(v)?;
    Ok(serde_json::to_string(v)?)
}

fn index(
    c: &Connection,
    collection: &str,
    table: &str,
) -> Result<HashMap<String, (String, String)>> {
    let filter = if table == "comments" {
        " AND origin='import'"
    } else {
        ""
    };
    let mut query = c.prepare(&format!(
        "SELECT external_id,id,fingerprint FROM {table} WHERE collection_id=?1{filter}"
    ))?;
    let rows = query.query_map([collection], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn reserve(
    map: &mut HashMap<String, (String, String)>,
    key: &str,
    digest: &str,
) -> Result<Option<String>> {
    if let Some((_, existing)) = map.get(key) {
        ensure!(
            existing == digest,
            "同一来源键的内容已变化，停止覆盖。请核对或使用新的来源实例代号"
        );
        return Ok(None);
    }
    let id = new_id();
    map.insert(key.into(), (id.clone(), digest.into()));
    Ok(Some(id))
}

fn unique<'a>(ids: impl Iterator<Item = &'a String>) -> Result<()> {
    let mut seen = HashSet::new();
    for id in ids {
        ensure!(
            !id.trim().is_empty() && seen.insert(id),
            "来源键为空或重复，需先核对"
        );
    }
    Ok(())
}

// Kahn order keeps arbitrarily long, out-of-order reply chains off the stack.
fn ordered(comments: &[Comment]) -> Result<Vec<&Comment>> {
    let ids: HashSet<_> = comments.iter().map(|c| &c.id).collect();
    let mut children: HashMap<&String, Vec<&Comment>> = HashMap::new();
    let mut ready = VecDeque::new();
    for c in comments {
        if let Some(parent) = c.parent_id.as_ref().filter(|id| ids.contains(id)) {
            children.entry(parent).or_default().push(c)
        } else {
            ready.push_back(c)
        }
    }
    let mut ordered = Vec::with_capacity(comments.len());
    while let Some(c) = ready.pop_front() {
        ordered.push(c);
        if let Some(list) = children.remove(&c.id) {
            ready.extend(list);
        }
    }
    ensure!(ordered.len() == comments.len(), "回复关系成环");
    Ok(ordered)
}

pub fn run(root: &Path, from: &Path, s: &Source, check: bool) -> Result<Value> {
    ensure!(
        matches!(s.source.as_str(), "qbb" | "zspace" | "native") && !s.instance.trim().is_empty(),
        "来源或实例名称无效"
    );
    unique(s.assets.iter().map(|v| &v.id))?;
    unique(s.records.iter().map(|v| &v.id))?;
    unique(s.comments.iter().chain(&s.pending_comments).map(|v| &v.id))?;
    let order = ordered(&s.comments)?;
    let mut c = open(root)?;
    let run = new_id();
    let started = now();
    let manifest_hash = fingerprint(s)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO collections(id,source,instance,created_at) VALUES (?1,?2,?3,?4) ON CONFLICT(source,instance) DO NOTHING",params![new_id(),s.source,s.instance,started])?;
    let cid: String = tx.query_row(
        "SELECT id FROM collections WHERE source=?1 AND instance=?2",
        params![s.source, s.instance],
        |r| r.get(0),
    )?;
    ensure!(
        s.scope_hash
            .as_ref()
            .is_none_or(|s| family_core::hex_id(s, 64)),
        "来源绑定字段无效"
    );
    let previous:Option<Option<String>>=tx.query_row("SELECT json_extract(result_json,'$.scope_hash') FROM import_runs WHERE collection_id=?1 AND state='done' ORDER BY rowid DESC LIMIT 1",[&cid],|r|r.get(0)).optional()?;
    if let Some(old) = previous {
        ensure!(
            old == s.scope_hash,
            "该实例代号已绑定另一空间或无空间标识的旧清单，请分别存放"
        );
    }
    tx.execute("INSERT INTO import_runs(id,collection_id,manifest_hash,started_at,state,expected_json,skipped) VALUES (?1,?2,?3,?4,'running',?5,?6)",params![run,cid,manifest_hash,started,serde_json::to_string(&s.expected)?,s.skipped])?;
    tx.commit()?;
    let result = (|| -> Result<Value> {
        let mut types = Vec::with_capacity(s.assets.len());
        let mut copied = 0;
        let mut bytes = 0u64;
        let mut gaps = s.gaps.clone();
        for (i, a) in s.assets.iter().enumerate() {
            let (mime, fresh) = if check {
                (
                    storage::verify(storage::input(from, &a.path)?, a)
                        .with_context(|| format!("第 {} 件文件校验失败", i + 1))?,
                    false,
                )
            } else {
                storage::ingest(root, &cid, from, a).with_context(|| {
                    format!("第 {} 件文件未能安全落盘。重试可复用已校验对象", i + 1)
                })?
            };
            if mime == "application/octet-stream" {
                gaps.push(Gap {
                    code: "unknown_header".into(),
                    entity: "asset".into(),
                    key: a.id.clone(),
                    detail: "未识别媒体头，需另行核验".into(),
                });
            }
            if fresh {
                copied += 1;
                bytes = bytes.checked_add(a.bytes).context("字节溢出")?;
            }
            types.push(mime);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM import_runs WHERE collection_id=?1 AND state='done' AND json_extract(result_json,'$.scope_hash') IS NOT ?2)",params![cid,s.scope_hash],|r|r.get(0))?;
        ensure!(!changed, "该集合已被并发绑定到另一来源");
        let mut assets = index(&tx, &cid, "assets")?;
        let mut records = index(&tx, &cid, "records")?;
        let mut comments = index(&tx, &cid, "comments")?;
        let initial = [assets.len(), records.len(), comments.len()];
        for pending in &s.pending_comments {
            ensure!(
                !comments.contains_key(&pending.id),
                "已发布的来源评论无法作为未匹配项覆盖"
            );
            metadata(&pending.metadata)?;
            let payload = serde_json::to_string(pending)?;
            let changed=tx.execute("INSERT INTO pending_comments(collection_id,external_id,payload,run_id) VALUES(?1,?2,?3,?4) ON CONFLICT(collection_id,external_id) DO UPDATE SET run_id=excluded.run_id WHERE pending_comments.payload=excluded.payload",params![cid,pending.id,payload,run])?;
            ensure!(changed == 1, "未匹配评论内容发生变化，请先核对");
        }
        let mut time_issue = |entity: &str, key: &str, precision: &str| {
            if matches!(precision, "unparsed" | "unknown" | "local") {
                gaps.push(Gap {
                    code: format!("time_{precision}"),
                    entity: entity.into(),
                    key: key.into(),
                    detail: "保留原始时间，未推断 UTC 时刻".into(),
                });
            }
        };
        for (a, mime) in s.assets.iter().zip(types) {
            let filename = Path::new(&a.path)
                .file_name()
                .and_then(|s| s.to_str())
                .context("无效文件名")?;
            let mut canonical = a.clone();
            canonical.path = filename.to_owned();
            let fingerprint = fingerprint(&canonical)?;
            let time = parse(a.captured_at.as_deref());
            time_issue("asset", &a.id, time.precision);
            let Some(id) = reserve(&mut assets, &a.id, &fingerprint)? else {
                continue;
            };
            tx.execute("INSERT INTO assets(id,collection_id,external_id,kind,filename,sha256,bytes,mime,day_hint,captured_at,captured_nanos,capture_raw,capture_precision,capture_offset_min,author_id,author_name,metadata,run_id,imported_at,fingerprint) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",params![id,cid,a.id,a.kind,filename,a.sha256,a.bytes,mime,a.day_hint,time.seconds,time.nanos,a.captured_at,time.precision,time.offset_min,a.author_id,a.author_name,metadata(&a.metadata)?,run,started,fingerprint])?;
        }
        for (ordinal, r) in s.records.iter().enumerate() {
            let fingerprint = fingerprint(r)?;
            let time = parse(r.date.as_deref());
            time_issue("record", &r.id, time.precision);
            let Some(id) = reserve(&mut records, &r.id, &fingerprint)? else {
                continue;
            };
            tx.execute("INSERT INTO records(id,collection_id,external_id,kind,text,author_id,author_name,recorded_at,recorded_nanos,date_raw,date_precision,date_offset_min,published_at,published_raw,updated_at,updated_raw,metadata,run_id,imported_at,fingerprint) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",params![id,cid,r.id,r.kind,r.text,r.author_id,r.author_name,time.seconds,time.nanos,r.date,time.precision,time.offset_min,parse(r.published_at.as_deref()).seconds,r.published_at,parse(r.updated_at.as_deref()).seconds,r.updated_at,metadata(&r.metadata)?,run,started,fingerprint])?;
            for (pos, external) in r.assets.iter().enumerate() {
                let (aid, _) = assets.get(external).with_context(|| {
                    format!("第 {} 条记录缺少第 {} 件媒体", ordinal + 1, pos + 1)
                })?;
                tx.execute(
                    "INSERT INTO record_assets VALUES(?1,?2,?3,?4)",
                    params![cid, id, pos, aid],
                )?;
            }
        }
        for (pos, m) in order.iter().enumerate() {
            let time = parse(m.time_raw.as_deref());
            time_issue("comment", &m.id, time.precision);
            ensure!(!m.author_id.trim().is_empty(), "缺少来源作者代号");
            let target = match m.target_kind.as_str() {
                "asset" => assets.get(&m.target_id),
                "record" => records.get(&m.target_id),
                _ => None,
            }
            .with_context(|| format!("第 {} 条评论无法确定目标", pos + 1))?;
            let parent = m
                .parent_id
                .as_ref()
                .map(|k| comments.get(k).map(|v| v.0.clone()).context("缺少父评论"))
                .transpose()?;
            let attachment = m
                .attachment_id
                .as_ref()
                .map(|k| assets.get(k).map(|v| &v.0).context("缺少评论附件"))
                .transpose()?;
            let fingerprint = fingerprint(*m)?;
            let waiting: Option<String> = tx
                .query_row(
                    "SELECT payload FROM pending_comments WHERE collection_id=? AND external_id=?",
                    params![cid, m.id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = waiting {
                let before: Comment = serde_json::from_str(&old)?;
                ensure!(
                    before.body == m.body
                        && before.author_id == m.author_id
                        && before.time_raw == m.time_raw
                        && before.target_id == m.target_id
                        && before.target_kind == m.target_kind
                        && before.parent_id == m.parent_id,
                    "待匹配评论的内容或归属冲突"
                );
                tx.execute(
                    "DELETE FROM pending_comments WHERE collection_id=? AND external_id=?",
                    params![cid, m.id],
                )?;
            }
            let Some(id) = reserve(&mut comments, &m.id, &fingerprint)? else {
                continue;
            };
            tx.execute("INSERT INTO comments(id,collection_id,origin,external_id,target_kind,target_id,parent_id,author_id,author_name,body,created_at,created_nanos,time_raw,time_precision,time_offset_min,updated_at,updated_raw,at_ms,attachment_id,metadata,run_id,imported_at,fingerprint) VALUES(?1,?2,'import',?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",params![id,cid,m.id,m.target_kind,target.0,parent,m.author_id,m.author_name,m.body,time.seconds,time.nanos,m.time_raw,time.precision,time.offset_min,parse(m.updated_at.as_deref()).seconds,m.updated_at,m.at_ms,attachment,metadata(&m.metadata)?,run,started,fingerprint]).with_context(||format!("第 {} 条评论完整性错误，请核对回复目标",pos+1))?;
        }
        let added = [
            assets.len() - initial[0],
            records.len() - initial[1],
            comments.len() - initial[2],
        ];
        let state: String =
            tx.query_row("SELECT state FROM collections WHERE id=?1", [&cid], |r| {
                r.get(0)
            })?;
        ensure!(
            state == "quarantined" || added == [0, 0, 0],
            "请先用 unpublish 隔离集合，再追加原始记录，避免扩大旧权限"
        );
        let mut seen_gaps = HashSet::new();
        gaps.retain(|g| {
            seen_gaps.insert((
                g.code.clone(),
                g.entity.clone(),
                g.key.clone(),
                g.detail.clone(),
            ))
        });
        for (ordinal, g) in gaps.iter().enumerate() {
            tx.execute(
                "INSERT INTO import_gaps VALUES(?1,?2,?3,?4,?5,?6)",
                params![run, ordinal, g.code, g.entity, g.key, g.detail],
            )?;
        }
        let counts =
            json!({"assets":assets.len(),"records":records.len(),"comments":comments.len()});
        let result = json!({"check_only":check,"collection":cid,"state":state,"run":run,"objects_copied":copied,"bytes_copied":bytes,"added":{"assets":added[0],"records":added[1],"comments":added[2]},"input":{"assets":s.assets.len(),"records":s.records.len(),"comments":s.comments.len()},"totals":counts,"expected":s.expected,"gaps":gaps.len(),"skipped":s.skipped,"scope_hash":s.scope_hash});
        tx.execute(
            "UPDATE import_runs SET state='done',finished_at=?2,result_json=?3 WHERE id=?1",
            params![run, now(), result.to_string()],
        )?;
        tx.execute(
            "INSERT INTO audit_log(action,subject,at) VALUES('import',?1,?2)",
            params![run, now()],
        )?;
        tx.commit()?;
        Ok(result)
    })();
    if result.is_err() {
        c.execute(
            "UPDATE import_runs SET state='failed',finished_at=?2 WHERE id=?1",
            params![run, now()],
        )?;
    }
    result
}
