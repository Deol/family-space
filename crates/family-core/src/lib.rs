mod manifest;
pub use manifest::*;
pub mod storage;
pub mod timestamp;

use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before 1970")
        .as_secs() as i64
}
pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn hex_id(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub fn object_path(root: &Path, collection_id: &str, sha256: &str) -> Result<PathBuf> {
    ensure!(
        hex_id(collection_id, 32) && hex_id(sha256, 64),
        "invalid storage identifier"
    );
    let mut p = root.join("media/objects");
    for name in [collection_id, &sha256[..2], sha256] {
        p.push(name);
        ensure!(!p.is_symlink(), "unexpected storage symlink");
    }
    Ok(p)
}

fn connect(root: &Path) -> Result<Connection> {
    for name in ["state", "media", "media/objects"] {
        let p = root.join(name);
        ensure!(
            p.is_dir() && !p.is_symlink(),
            "missing volume or symlink at {}",
            name
        );
    }
    let database = root.join("state/family.sqlite3");
    ensure!(
        database.is_file() && !database.is_symlink(),
        "database missing, check mount before init"
    );
    let c = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    c.busy_timeout(Duration::from_secs(10))?;
    c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")?;
    Ok(c)
}

pub fn init(root: &Path) -> Result<()> {
    fs::create_dir_all(root)?;
    for name in ["state", "media"] {
        let p = root.join(name);
        ensure!(!p.is_symlink(), "refusing symlink");
        fs::create_dir_all(&p)?;
        ensure!(fs::read_dir(&p)?.next().is_none(),"init requires empty state and media directories. Verify mounts, do not delete existing data");
    }
    let id = new_id();
    let state = root.join("state");
    let media = root.join("media");
    let db = fs::File::create_new(state.join("family.sqlite3"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        db.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    drop(db);
    fs::create_dir(media.join("objects"))?;
    let mut marker = fs::File::create_new(media.join(".family-volume"))?;
    marker.write_all(id.as_bytes())?;
    marker.sync_all()?;
    let mut c = connect(root)?;
    let mode: String = c.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    ensure!(mode == "wal", "volume does not support WAL");
    let tx = c.transaction()?;
    tx.execute_batch(include_str!("schema.sql"))?;
    tx.execute("INSERT INTO instance VALUES(?1,?2)", params![id, now()])?;
    tx.commit()?;
    for path in [&media, &state] {
        storage::sync_dir(path)?;
    }
    Ok(())
}

pub fn open(root: &Path) -> Result<Connection> {
    let c = connect(root)?;
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version == 1, "database schema mismatch");
    let id: String = c.query_row("SELECT id FROM instance", [], |r| r.get(0))?;
    let marker = root.join("media/.family-volume");
    ensure!(
        !marker.is_symlink()
            && marker.is_file()
            && hex_id(&id, 32)
            && fs::read_to_string(marker).context("missing volume marker")? == id,
        "database and media volume do not match"
    );
    Ok(c)
}
