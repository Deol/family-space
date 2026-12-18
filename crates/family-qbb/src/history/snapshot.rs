use super::{clean_id, selected, Observations, Row, ACT};
use crate::util;
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::json;
use std::path::Path;

fn ordinary(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=?1 COLLATE NOCASE AND type='table')",[name],|r|r.get(0))?)
}

fn open(path: &Path) -> Result<Connection> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        ensure!(!Path::new(&side).try_exists()?,"发现 WAL、共享内存或日志，请先提供通过 SQLite 在线备份生成的一致副本，不要单独移除日志");
    }
    // macOS /var is an alias of /private/var. The selected leaf was already checked.
    let absolute = path.canonicalize()?;
    // SQLite can create WAL sidecars even for a read-only handle. This input is a frozen copy.
    let uri = format!(
        "file:{}?immutable=1",
        absolute
            .to_str()
            .context("快照路径必须是 UTF-8")?
            .replace('%', "%25")
            .replace('?', "%3F")
            .replace('#', "%23")
    );
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch(
        "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; BEGIN;",
    )?;
    Ok(db)
}

pub(super) fn spaces(path: &Path, out: &mut std::collections::BTreeSet<String>) -> Result<()> {
    let db = open(path)?;
    for table in ["TbActivity", "TbDownloadTask"] {
        if ordinary(&db, table)? {
            let mut q = db.prepare(&format!(
                "SELECT DISTINCT CAST(bid AS TEXT) FROM main.{table} WHERE bid IS NOT NULL LIMIT 2"
            ))?;
            for r in q.query_map([], |row| row.get::<_, String>(0))? {
                out.insert(clean_id(r?)?);
            }
        }
    }
    Ok(())
}

/// Only use allowlisted columns in a quiescent, user-supplied plain SQLite snapshot.
pub(super) fn read(data: &mut Observations, path: &Path, bid: &str) -> Result<()> {
    let db = open(path)?;
    let act = ordinary(&db, "TbActivity")?;
    data.snapshots += 1;
    let download = ordinary(&db, "TbDownloadTask")? && ordinary(&db, "TbDownloadFile")?;
    ensure!(
        act || download,
        "此快照不含支持的普通记录表或下载映射表，不能推断为零条历史"
    );
    if ordinary(&db, "TbLocalComment")? {
        data.gaps.add(
            "local_queue_not_history",
            "source",
            "TbLocalComment",
            "检测到本地评论表，无法区分草稿和已发状态，未读取其正文",
        );
    }
    if act {
        let mut q=db.prepare("SELECT CAST(actid AS TEXT), CAST(actiTime AS TEXT), local, data FROM main.TbActivity WHERE CAST(bid AS TEXT)=?1").context("TbActivity 字段与候选结构不一致")?;
        let mut rows = q.query([bid])?;
        while let Some(r) = rows.next()? {
            let key = clean_id(r.get::<_, String>(0)?)?;
            if r.get::<_, Option<i64>>(2)? != Some(0) {
                data.gaps.add(
                    "local_state_unknown",
                    "record",
                    &key,
                    "local 非零或未知，不能确认为云端记录",
                );
                data.local_excluded += 1;
                continue;
            }
            let mut row: Row = match r
                .get_ref(3)?
                .as_str()
                .ok()
                .and_then(|s| serde_json::from_str(s).ok())
            {
                Some(v) => v,
                None => {
                    data.gaps.add(
                        "unreadable_record",
                        "record",
                        &key,
                        "未能从 data 读取明文 JSON 对象，跳过该行",
                    );
                    continue;
                }
            };
            selected(&row, bid, true)?;
            match util::opt_str(&row, ACT)? {
                Some(id) => ensure!(id == key, "记录主键与 JSON 内层 ID 不一致"),
                None => {
                    row.insert("actid".into(), json!(key));
                }
            }
            if let Some(raw) = r.get::<_, Option<String>>(1)? {
                match util::opt_str(&row, &["actiTime"])? {
                    Some(inner) if inner != raw => {
                        data.gaps.add(
                            "clock_conflict",
                            "record",
                            &key,
                            "表中时间与记录内容中的 actiTime 不同，两者都留存",
                        );
                        data.clock_evidence
                            .entry(("record", key.clone()))
                            .or_default()
                            .insert("sqlite_actiTime".into(), json!(raw));
                    }
                    None => {
                        row.insert("actiTime".into(), json!(raw));
                    }
                    _ => (),
                }
            }
            data.record(bid, &row)?;
        }
    }
    if download {
        let mut q=db.prepare("SELECT CAST(f.act_id AS TEXT),CAST(f.item_id AS TEXT),CAST(f.fid AS TEXT),f.sort_index,f.local_path FROM main.TbDownloadFile f JOIN main.TbDownloadTask t ON t.task_id=f.task_id WHERE CAST(t.bid AS TEXT)=?1").context("下载表的映射列与样本不符")?;
        let mut rows = q.query([bid])?;
        while let Some(r) = rows.next()? {
            let act: String = r.get(0)?;
            let item: String = r.get(1)?;
            let fid: String = r.get(2)?;
            let mut fields =
                Row::from_iter([("fid".into(), json!(fid)), ("itemid".into(), json!(item))]);
            if let Some(rel) = r.get::<_, Option<String>>(4)?.filter(|s| {
                util::safe_rel(s).is_ok() && !util::has_sensitive(s) && !s.contains("://")
            }) {
                fields.insert("path".into(), json!(rel));
            }
            data.file(bid, &fields, Some(&act), r.get::<_, u64>(3)?)?;
        }
    }
    data.gaps.add(
        "snapshot_scope_unverified",
        "source",
        "sqlite",
        "SQLite 为单一视角的离线快照，不能证明覆盖远端所有历史和最新回复",
    );
    Ok(())
}
