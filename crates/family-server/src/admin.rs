use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use clap::Args;
use family_core::{hash_bytes, new_id, now, open};
use rusqlite::{params, Transaction, TransactionBehavior};
use serde_json::json;

#[derive(Args)]
pub struct Issue {
    #[arg(long, required_unless_present = "member", conflicts_with = "member")]
    name: Option<String>,
    #[arg(long, required_unless_present = "member", conflicts_with = "member",
        value_parser = ["owner", "reader", "commenter"])]
    role: Option<String>,
    /// Existing active member ID. Keeps the same role and grants.
    #[arg(long)]
    member: Option<String>,
    /// New file for the bearer credential. Never overwritten.
    #[arg(long)]
    out: PathBuf,
    #[arg(long, default_value_t = 2_592_000, value_parser = clap::value_parser!(i64).range(1..))]
    ttl_seconds: i64,
}

#[derive(Args)]
pub struct Grant {
    #[arg(long)]
    member: String,
    #[arg(long)]
    collection: String,
    #[arg(long)]
    allow_original: bool,
}

#[derive(Args)]
pub struct Revoke {
    #[arg(
        long,
        required_unless_present = "token_id",
        conflicts_with = "token_id"
    )]
    member: Option<String>,
    #[arg(long, requires = "member")]
    collection: Option<String>,
    /// Public token identifier printed at issuance, never the credential itself.
    #[arg(long)]
    token_id: Option<String>,
}

fn audit(tx: &Transaction<'_>, action: &str, subject: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO audit_log(action,subject,at) VALUES(?,?,?)",
        params![action, subject, now()],
    )?;
    Ok(())
}

pub fn issue(root: &Path, args: Issue) -> Result<()> {
    let mut db = open(root)?;
    let mut random = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let credential = hash_bytes(&random);
    let digest = hash_bytes(credential.as_bytes());
    let token_id = &digest[..32];
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let at = now();
    let expires_at = at.checked_add(args.ttl_seconds).context("TTL too large")?;
    let member = if let Some(id) = args.member {
        ensure!(
            tx.prepare("SELECT 1 FROM members WHERE id=? AND revoked_at IS NULL")?
                .exists([&id])?,
            "active member not found"
        );
        id
    } else {
        let name = args.name.context("name required")?;
        ensure!(
            !name.trim().is_empty() && name.len() <= 256,
            "invalid display name"
        );
        let id = new_id();
        tx.execute(
            "INSERT INTO members(id,name,role,created_at) VALUES(?,?,?,?)",
            params![id, name, args.role, at],
        )?;
        id
    };
    tx.execute(
        "INSERT INTO auth_tokens(token_hash,member_id,created_at,expires_at) VALUES(?,?,?,?)",
        params![digest, member, at, expires_at],
    )?;
    audit(&tx, "issue", &format!("{member}/{token_id}"))?;

    // Never open an existing file (including a symlink), even during rotation.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&args.out)?;
    let result = (|| -> Result<()> {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        ensure!(
            file.metadata()?.permissions().mode() & 0o777 == 0o600,
            "credential file requires private permissions"
        );
        writeln!(file, "{credential}")?;
        file.sync_all()?;
        tx.commit()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&args.out);
    }
    result?;
    println!(
        "{}",
        json!({"member_id":member,"token_id":token_id,"expires_at":expires_at})
    );
    Ok(())
}

pub fn grant(root: &Path, args: Grant) -> Result<()> {
    let mut db = open(root)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "INSERT INTO collection_grants(collection_id,member_id,allow_original)
         SELECT c.id,m.id,? FROM collections c, members m
         WHERE c.id=? AND m.id=? AND m.revoked_at IS NULL
         ON CONFLICT(collection_id,member_id) DO UPDATE SET allow_original=excluded.allow_original",
        params![args.allow_original, args.collection, args.member],
    )?;
    ensure!(changed == 1, "collection or active member not found");
    audit(
        &tx,
        if args.allow_original {
            "grant_original"
        } else {
            "grant"
        },
        &format!("{}/{}", args.member, args.collection),
    )?;
    tx.commit()?;
    Ok(())
}

pub fn revoke(root: &Path, args: Revoke) -> Result<()> {
    let mut db = open(root)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(token_id) = args.token_id {
        ensure!(token_id.len() == 32, "expected public token ID");
        let changed = tx.execute(
            "UPDATE auth_tokens SET revoked_at=?
             WHERE substr(token_hash,1,32)=? AND revoked_at IS NULL",
            params![now(), token_id],
        )?;
        ensure!(changed == 1, "token absent, revoked or ambiguous");
        audit(&tx, "revoke_token", &token_id)?;
    } else {
        let member = args.member.context("member required")?;
        if let Some(collection) = args.collection {
            let changed = tx.execute(
                "DELETE FROM collection_grants WHERE member_id=? AND collection_id=?",
                params![member, collection],
            )?;
            ensure!(changed == 1, "grant not found");
            audit(&tx, "revoke_grant", &format!("{member}/{collection}"))?;
        } else {
            let changed = tx.execute(
                "UPDATE members SET revoked_at=? WHERE id=? AND revoked_at IS NULL",
                params![now(), member],
            )?;
            ensure!(changed == 1, "active member not found");
            tx.execute(
                "UPDATE auth_tokens SET revoked_at=? WHERE member_id=? AND revoked_at IS NULL",
                params![now(), member],
            )?;
            audit(&tx, "revoke_member", &member)?;
        }
    }
    tx.commit()?;
    Ok(())
}
