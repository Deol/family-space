use anyhow::{ensure, Context, Result};
use family_core::{
    now, object_path, open, storage, Asset, Comment, Counts, Gap, Manifest, Record, Source,
};
use rusqlite::{params, Connection, Row, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    path::Path,
};

pub fn list(root: &Path) -> Result<()> {
    let c = open(root)?;
    let mut q = c.prepare(
        "SELECT id,source,instance,state,policy_rev FROM collections ORDER BY created_at,id",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        println!(
            "{}",
            json!({"collection":r.get::<_,String>(0)?,"source":r.get::<_,String>(1)?,"instance":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"policy_rev":r.get::<_,i64>(4)?})
        );
    }
    Ok(())
}

const ASSETS:&str="SELECT id,external_id,filename,sha256,bytes,kind,day_hint,capture_raw,author_id,author_name,metadata FROM assets WHERE collection_id=?1 ORDER BY rowid";
fn asset(r: &Row<'_>) -> Result<Asset> {
    let id: String = r.get(0)?;
    let name: String = r.get(2)?;
    ensure!(
        family_core::hex_id(&id, 32)
            && Path::new(&name).file_name().and_then(|s| s.to_str()) == Some(&name)
            && !name.contains('\\'),
        "unsafe export path"
    );
    Ok(Asset {
        id: r.get(1)?,
        path: format!("media/{id}/{name}"),
        sha256: r.get(3)?,
        bytes: r.get(4)?,
        kind: r.get(5)?,
        day_hint: r.get(6)?,
        captured_at: r.get(7)?,
        author_id: r.get(8)?,
        author_name: r.get(9)?,
        metadata: serde_json::from_str(&r.get::<_, String>(10)?)?,
    })
}

fn last(c: &Connection, cid: &str) -> Result<Value> {
    let value:String=c.query_row("SELECT result_json FROM import_runs WHERE collection_id=?1 AND state='done' ORDER BY rowid DESC LIMIT 1",[cid],|r|r.get(0)).context("尚无已完成的导入批次")?;
    Ok(serde_json::from_str(&value)?)
}

fn gaps(c: &Connection, run: &str) -> Result<Vec<Gap>> {
    let mut q = c.prepare(
        "SELECT code,entity,source_key,detail FROM import_gaps WHERE run_id=?1 ORDER BY ordinal",
    )?;
    let rows = q.query_map([run], |r| {
        Ok(Gap {
            code: r.get(0)?,
            entity: r.get(1)?,
            key: r.get(2)?,
            detail: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn audit(root: &Path, cid: &str, gap_path: Option<&Path>) -> Result<Value> {
    let mut db = open(root)?;
    let c = db.transaction()?;
    let last = last(&c, cid)?;
    let run = last["run"].as_str().context("missing run")?;
    let expected = &last["expected"];
    let revision: i64 = c.query_row(
        "SELECT policy_rev FROM collections WHERE id=?1",
        [cid],
        |r| r.get(0),
    )?;
    let mut issues = gaps(&c, run)?;
    let quick: String = c.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    let fk: i64 = c.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
        r.get(0)
    })?;
    let mut broken = 0u64;
    let mut bytes = 0u64;
    let mut files = 0u64;
    let mut q = c.prepare(ASSETS)?;
    let mut rows = q.query([cid])?;
    while let Some(r) = rows.next()? {
        let a = asset(r)?;
        files += 1;
        let f = File::open(object_path(root, cid, &a.sha256)?);
        if f.ok().and_then(|f| storage::verify(f, &a).ok()).is_some() {
            bytes += a.bytes;
        } else {
            broken += 1;
            issues.push(Gap {
                code: "missing_or_modified".into(),
                entity: "asset".into(),
                key: a.id,
                detail: "对象缺失、大小、类型或哈希异常".into(),
            });
        }
    }
    let count = |sql: &str| -> Result<u64> { Ok(c.query_row(sql, [cid], |r| r.get(0))?) };
    let records = count("SELECT count(*) FROM records WHERE collection_id=?1")?;
    let comments =
        count("SELECT count(*) FROM comments WHERE collection_id=?1 AND origin='import'")?;
    let native = count("SELECT count(*) FROM comments WHERE collection_id=?1 AND origin='native'")?;
    let pending = count("SELECT count(*) FROM pending_comments WHERE collection_id=?1")?;
    let replies=count("SELECT count(*) FROM comments WHERE collection_id=?1 AND origin='import' AND parent_id IS NOT NULL")?;
    let mut coverage = json!({});
    let mut matched = true;
    for (k, n) in [
        ("assets", files),
        ("records", records),
        ("comments", comments),
    ] {
        let flag = match expected[k].as_u64() {
            Some(x) if n == x => "count_match",
            Some(_) => "count_mismatch",
            None => "unknown",
        };
        matched &= flag == "count_match" && last["input"][k] == n;
        coverage[k] = json!({"expected":expected[k],"received":n,"status":flag});
    }
    let storage_ok = broken == 0 && quick == "ok" && fk == 0;
    let checks_match =
        storage_ok && matched && issues.is_empty() && last["skipped"] == 0 && pending == 0;
    coverage["comments"]["pending"] = json!(pending);
    if let Some(path) = gap_path {
        super::save_json(path, &issues)?;
    }
    Ok(
        json!({"collection":cid,"run":run,"policy_rev":revision,"storage_ok":storage_ok,"checks_match":checks_match,"coverage":coverage,"bad_objects":broken,"verified_logical_bytes":bytes,"database_check":quick,"foreign_key_errors":fk,"gaps":issues.len(),"skipped":last["skipped"],"imported_replies":replies,"native_comments":native}),
    )
}

pub fn access(root: &Path, cid: &str, publish: bool, accept: bool) -> Result<()> {
    let report = if publish {
        Some(audit(root, cid, None)?)
    } else {
        None
    };
    let mut db = open(root)?;
    let c = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rev: i64 = c.query_row(
        "SELECT policy_rev FROM collections WHERE id=?1",
        [cid],
        |r| r.get(0),
    )?;
    if let Some(r) = report {
        ensure!(r["storage_ok"] == true, "完整性异常，不得发布");
        ensure!(
            last(&c, cid)?["run"] == r["run"] && r["policy_rev"] == rev,
            "审核期间数据发生变化，请重试"
        );
        ensure!(
            r["checks_match"] == true || accept,
            "分母未知、不符或有缺口。先 audit，接受现有范围后可用 --accept-incomplete"
        );
    } else {
        c.execute(
            "DELETE FROM collection_grants WHERE collection_id=?1",
            [cid],
        )?;
    }
    let state = if publish { "published" } else { "quarantined" };
    c.execute(
        "UPDATE collections SET state=?1,policy_rev=policy_rev+1 WHERE id=?2",
        params![state, cid],
    )?;
    c.execute(
        "INSERT INTO audit_log(action,subject,at) VALUES(?1,?2,?3)",
        params![
            if publish && accept {
                "publish_explicit_partial"
            } else {
                state
            },
            cid,
            now()
        ],
    )?;
    c.commit()?;
    println!("{}", json!({"collection":cid,"state":state}));
    Ok(())
}

pub fn export(root: &Path, cid: &str, out: &Path) -> Result<()> {
    let mut db = open(root)?;
    let c = db.transaction()?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.starts_with(root.canonicalize()?) && !out.exists(),
        "请使用应用存储之外的全新目录"
    );
    let tmp = tempfile::Builder::new()
        .prefix(".family-export-")
        .tempdir_in(parent)?;
    let (source, instance): (String, String) = c.query_row(
        "SELECT source,instance FROM collections WHERE id=?1",
        [cid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let last = last(&c, cid)?;
    let mut s = Source {
        source,
        instance,
        scope_hash: last["scope_hash"].as_str().map(str::to_owned),
        expected: serde_json::from_value::<Counts>(last["expected"].clone())?,
        skipped: last["skipped"].as_u64().unwrap_or(0),
        gaps: gaps(&c, last["run"].as_str().context("missing run")?)?,
        ..Default::default()
    };
    let mut q = c.prepare(ASSETS)?;
    let mut rows = q.query([cid])?;
    while let Some(r) = rows.next()? {
        let a = asset(r)?;
        let path = tmp.path().join(&a.path);
        fs::create_dir_all(path.parent().unwrap())?;
        storage::export_copy(root, cid, &a, &path)?;
        s.assets.push(a);
    }
    let mut q=c.prepare("SELECT id,external_id,kind,text,date_raw,published_raw,updated_raw,author_id,author_name,metadata FROM records WHERE collection_id=?1 ORDER BY rowid")?;
    let mut items=c.prepare("SELECT a.external_id FROM record_assets ra JOIN assets a ON a.id=ra.asset_id WHERE ra.collection_id=?1 AND ra.record_id=?2 ORDER BY ra.position")?;
    let mut rows = q.query([cid])?;
    while let Some(r) = rows.next()? {
        let assets = items
            .query_map(params![cid, r.get::<_, String>(0)?], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        s.records.push(Record {
            id: r.get(1)?,
            kind: r.get(2)?,
            text: r.get(3)?,
            assets,
            date: r.get(4)?,
            published_at: r.get(5)?,
            updated_at: r.get(6)?,
            author_id: r.get(7)?,
            author_name: r.get(8)?,
            metadata: serde_json::from_str(&r.get::<_, String>(9)?)?,
        });
    }
    let mut q=c.prepare("SELECT m.external_id,m.target_kind,coalesce(a.external_id,r.external_id),m.author_id,m.author_name,p.external_id,m.body,m.time_raw,m.updated_raw,m.at_ms,f.external_id,m.metadata,m.origin,m.created_at,p.origin
        FROM comments m LEFT JOIN assets a ON a.id=m.asset_target LEFT JOIN records r ON r.id=m.record_target
        LEFT JOIN comments p ON p.id=m.parent_id LEFT JOIN assets f ON f.id=m.attachment_id
        WHERE m.collection_id=?1 ORDER BY m.rowid")?;
    let mut rows = q.query([cid])?;
    let mut ids = std::collections::HashSet::new();
    while let Some(r) = rows.next()? {
        let mut id: String = r.get(0)?;
        let mut parent_id: Option<String> = r.get(5)?;
        if r.get::<_, String>(12)? == "native" {
            id = format!("native:{id}");
        }
        if r.get::<_, Option<String>>(14)?.as_deref() == Some("native") {
            parent_id = parent_id.map(|p| format!("native:{p}"));
        }
        ensure!(ids.insert(id.clone()), "导出时发现重复评论标识");
        let time_raw = r
            .get::<_, Option<String>>(7)?
            .or(r.get::<_, Option<i64>>(13)?.map(|n| n.to_string()));
        s.comments.push(Comment {
            id,
            target_kind: r.get(1)?,
            target_id: r.get(2)?,
            author_id: r.get(3)?,
            author_name: r.get(4)?,
            parent_id,
            body: r.get(6)?,
            time_raw,
            updated_at: r.get(8)?,
            at_ms: r.get(9)?,
            attachment_id: r.get(10)?,
            metadata: serde_json::from_str(&r.get::<_, String>(11)?)?,
        });
    }
    let mut waiting = c.prepare(
        "SELECT payload FROM pending_comments WHERE collection_id=?1 ORDER BY external_id",
    )?;
    for row in waiting.query_map([cid], |r| r.get::<_, String>(0))? {
        s.pending_comments.push(serde_json::from_str(&row?)?);
    }
    super::report(&s);
    super::save_json(
        &tmp.path().join("manifest.json"),
        &Manifest {
            version: 1,
            sources: vec![s],
        },
    )?;
    fs::rename(tmp.path(), out)?;
    storage::sync_dir(
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    Ok(())
}
