use std::{path::PathBuf, sync::Arc};

use axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use family_core::{hash_bytes, now, open};
use rusqlite::{params, ErrorCode, OptionalExtension, Transaction, TransactionBehavior};
use tokio::sync::Semaphore;

pub struct Error(pub StatusCode);
pub type Result<T> = std::result::Result<T, Error>;
pub const NOT_FOUND: Error = Error(StatusCode::NOT_FOUND);
pub const BAD_REQUEST: Error = Error(StatusCode::BAD_REQUEST);
pub const UNAVAILABLE: Error = Error(StatusCode::SERVICE_UNAVAILABLE);
const UNAUTHORIZED: Error = Error(StatusCode::UNAUTHORIZED);

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        match err.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => UNAVAILABLE,
            _ => Self(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        if self.0 == StatusCode::UNAUTHORIZED {
            (self.0, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response()
        } else {
            self.0.into_response()
        }
    }
}

#[derive(Clone)]
pub struct App {
    pub root: PathBuf,
    slots: Arc<Semaphore>,
}

pub struct Member {
    pub id: String,
    pub name: String,
    pub role: String,
    pub original: bool,
}

fn bearer_digest(headers: &HeaderMap) -> Result<String> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (scheme, token) = values
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .ok_or(UNAUTHORIZED)?;
    if values.next().is_some()
        || !scheme.eq_ignore_ascii_case("Bearer")
        || token.len() != 64
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(UNAUTHORIZED);
    }
    Ok(hash_bytes(token.as_bytes()))
}

impl App {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            slots: Arc::new(Semaphore::new(16)),
        }
    }

    pub async fn run<T: Send + 'static>(
        &self,
        headers: &HeaderMap,
        collection: Option<String>,
        mode: TransactionBehavior,
        operation: impl FnOnce(&Transaction<'_>, Member) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let digest = bearer_digest(headers)?;
        let root = self.root.clone();
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| UNAVAILABLE)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut db = open(&root).map_err(|_| UNAVAILABLE)?;
            // Authorization and the operation must see the same snapshot, including on retries.
            let tx = db.transaction_with_behavior(mode)?;
            let mut member = tx.query_row(
                "SELECT m.id,m.name,m.role FROM auth_tokens t JOIN members m ON t.member_id=m.id
                 WHERE t.token_hash=? AND t.expires_at>? AND t.revoked_at IS NULL AND m.revoked_at IS NULL",
                params![digest, now()],
                |row| Ok(Member {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    role: row.get(2)?,
                    original: false,
                }),
            ).optional()?.ok_or(UNAUTHORIZED)?;
            if let Some(id) = collection {
                member.original = tx.query_row(
                    "SELECT coalesce(g.allow_original,0) FROM collections c
                     LEFT JOIN collection_grants g ON g.collection_id=c.id AND g.member_id=?
                     WHERE c.id=? AND c.state='published' AND (?='owner' OR g.member_id IS NOT NULL)",
                    params![member.id, id, member.role],
                    |row| row.get(0),
                ).optional()?.ok_or(NOT_FOUND)?;
            }
            let result = operation(&tx, member)?;
            tx.commit()?;
            Ok(result)
        }).await.map_err(|_| UNAVAILABLE)?
    }
}
