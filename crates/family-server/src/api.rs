use std::path::PathBuf;

use axum::{
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::get,
    Json, Router,
};
use family_core::{hash_bytes, new_id, now};
use rusqlite::{
    params,
    types::ValueRef,
    OptionalExtension, Row, ToSql, Transaction,
    TransactionBehavior::{Deferred, Immediate},
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    db::{App, Error, Result, BAD_REQUEST, NOT_FOUND, UNAVAILABLE},
    media,
};

pub fn router(root: PathBuf) -> Router {
    let collections = Router::new()
        .route("/", get(list_collections))
        .route("/{collection}/{resource}", get(list_entries))
        .route("/{collection}/{resource}/{id}", get(detail))
        .route("/{collection}/records/{id}/assets", get(links))
        .route("/{collection}/assets/{id}/original", get(media::original))
        .route(
            "/{collection}/{resource}/{id}/comments",
            get(comments).post(add_comment),
        );
    Router::new()
        .route("/health", get(health))
        .nest("/v1/collections", collections)
        .with_state(App::new(root))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(response_policy))
}

async fn response_policy(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let status = response.status();
    if status.is_client_error() || status.is_server_error() {
        // Axum extractor errors can contain parts of the submitted body or URI.
        *response.body_mut() = axum::body::Body::empty();
        response.headers_mut().remove(header::CONTENT_LENGTH);
    }
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn health(State(app): State<App>) -> Result<Json<Value>> {
    tokio::task::spawn_blocking(move || family_core::open(&app.root).map(drop))
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    limit: Option<u32>,
    offset: Option<u32>,
}

// The SELECT lists below are the public field allowlists. Never return a whole database row.
fn public_row(row: &Row<'_>) -> rusqlite::Result<Value> {
    let mut fields = serde_json::Map::new();
    for (i, name) in row.as_ref().column_names().into_iter().enumerate() {
        let value = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => Value::from(n),
            ValueRef::Text(_) => Value::String(row.get(i)?),
            value => {
                return Err(rusqlite::Error::InvalidColumnType(
                    i,
                    name.to_owned(),
                    value.data_type(),
                ))
            }
        };
        fields.insert(name.to_owned(), value);
    }
    Ok(Value::Object(fields))
}

impl Page {
    fn select(self, db: &Transaction<'_>, sql: &str, args: &[&dyn ToSql]) -> Result<Json<Value>> {
        let limit = self.limit.unwrap_or(50);
        let offset = self.offset.unwrap_or(0);
        if !(1..=100).contains(&limit) || offset.checked_add(limit).is_none() {
            return Err(BAD_REQUEST);
        }
        let mut stmt = db.prepare(sql)?;
        let count = limit + 1;
        let mut bound = args.to_vec();
        bound.extend_from_slice(params![count, offset]);
        let mut rows = stmt.query(bound.as_slice())?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(public_row(row)?);
        }
        let next = (items.len() > limit as usize).then_some(offset + limit);
        items.truncate(limit as usize);
        Ok(Json(json!({"items":items,"next_offset":next})))
    }
}

async fn list_collections(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Json<Value>> {
    app.run(&headers, None, Deferred, move |db, m| {
        page.select(
            db,
            "SELECT c.id,c.source,coalesce(g.allow_original,0) AS allow_original FROM collections c
             LEFT JOIN collection_grants g ON g.collection_id=c.id AND g.member_id=?
             WHERE c.state='published' AND (?='owner' OR g.member_id IS NOT NULL)
             ORDER BY c.created_at,c.id LIMIT ? OFFSET ?",
            params![m.id, m.role],
        )
    })
    .await
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Resource {
    Assets,
    Records,
}

const ASSETS: &str = "SELECT id,kind,bytes,mime,day_hint,captured_at,captured_nanos,capture_raw,
                       capture_precision,capture_offset_min,author_name FROM assets WHERE collection_id=?";
const RECORDS: &str = "SELECT id,kind,text,author_name,recorded_at,recorded_nanos,date_raw,date_precision,
                        date_offset_min,published_at,published_raw,updated_at,updated_raw FROM records WHERE collection_id=?";

impl Resource {
    fn query(self) -> &'static str {
        match self {
            Self::Assets => ASSETS,
            Self::Records => RECORDS,
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Assets => "asset",
            Self::Records => "record",
        }
    }

    fn check(self, db: &Transaction<'_>, collection: &str, id: &str) -> Result<()> {
        let sql = match self {
            Self::Assets => "SELECT 1 FROM assets WHERE collection_id=? AND id=?",
            Self::Records => "SELECT 1 FROM records WHERE collection_id=? AND id=?",
        };
        if !db.prepare(sql)?.exists([collection, id])? {
            return Err(NOT_FOUND);
        }
        Ok(())
    }
}

async fn list_entries(
    State(app): State<App>,
    headers: HeaderMap,
    Path((collection, resource)): Path<(String, Resource)>,
    Query(page): Query<Page>,
) -> Result<Json<Value>> {
    app.run(
        &headers,
        Some(collection.clone()),
        Deferred,
        move |db, _| {
            let order = match resource {
                Resource::Assets => "captured_at DESC,captured_nanos DESC,id",
                Resource::Records => "recorded_at DESC,recorded_nanos DESC,id",
            };
            let sql = format!("{} ORDER BY {order} LIMIT ? OFFSET ?", resource.query());
            page.select(db, &sql, params![collection])
        },
    )
    .await
}

async fn detail(
    State(app): State<App>,
    headers: HeaderMap,
    Path((collection, resource, id)): Path<(String, Resource, String)>,
) -> Result<Json<Value>> {
    app.run(
        &headers,
        Some(collection.clone()),
        Deferred,
        move |db, _| {
            let sql = format!("{} AND id=?", resource.query());
            db.query_row(&sql, [collection, id], public_row)
                .optional()?
                .map(Json)
                .ok_or(NOT_FOUND)
        },
    )
    .await
}

async fn links(
    State(app): State<App>,
    headers: HeaderMap,
    Path((collection, id)): Path<(String, String)>,
    Query(page): Query<Page>,
) -> Result<Json<Value>> {
    app.run(
        &headers,
        Some(collection.clone()),
        Deferred,
        move |db, _| {
            Resource::Records.check(db, &collection, &id)?;
            page.select(
                db,
                "SELECT position,asset_id FROM record_assets WHERE collection_id=? AND record_id=?
             ORDER BY position LIMIT ? OFFSET ?",
                params![collection, id],
            )
        },
    )
    .await
}

const COMMENTS: &str = "SELECT id,origin,target_kind,target_id,parent_id,author_name,body,created_at,
                         created_nanos,time_raw,time_precision,time_offset_min,updated_at,updated_raw,at_ms,attachment_id,
                         CASE WHEN json_valid(metadata) THEN CASE WHEN json_type(metadata,'$.emoji')='text'
                           THEN json_extract(metadata,'$.emoji') END END AS emoji
                         FROM comments WHERE collection_id=? AND target_kind=? AND target_id=?";

async fn comments(
    State(app): State<App>,
    headers: HeaderMap,
    Path((collection, resource, id)): Path<(String, Resource, String)>,
    Query(page): Query<Page>,
) -> Result<Json<Value>> {
    app.run(
        &headers,
        Some(collection.clone()),
        Deferred,
        move |db, _| {
            resource.check(db, &collection, &id)?;
            let sql = format!("{COMMENTS} ORDER BY created_at,created_nanos,id LIMIT ? OFFSET ?");
            page.select(db, &sql, params![collection, resource.kind(), id])
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comment {
    body: String,
    parent_id: Option<String>,
    at_ms: Option<i64>,
}

async fn add_comment(
    State(app): State<App>,
    headers: HeaderMap,
    Path((collection, resource, id)): Path<(String, Resource, String)>,
    Json(input): Json<Comment>,
) -> Result<(StatusCode, Json<Value>)> {
    let mut keys = headers.get_all("idempotency-key").iter();
    let key = keys
        .next()
        .and_then(|v| v.to_str().ok())
        .ok_or(BAD_REQUEST)?
        .to_owned();
    if keys.next().is_some()
        || !(1..=128).contains(&key.len())
        || !key.bytes().all(|b| b.is_ascii_graphic())
        || input.body.trim().is_empty()
        || input.body.len() > 16_384
        || input
            .at_ms
            .is_some_and(|ms| ms < 0 || matches!(resource, Resource::Records))
    {
        return Err(BAD_REQUEST);
    }
    app.run(&headers, Some(collection.clone()), Immediate, move |db, m| {
        if !matches!(m.role.as_str(), "owner" | "commenter") {
            return Err(Error(StatusCode::FORBIDDEN));
        }
        resource.check(db, &collection, &id)?;
        let kind = resource.kind();
        let payload = json!([kind, id, input.body, input.parent_id, input.at_ms]);
        let fingerprint = hash_bytes(payload.to_string().as_bytes());
        let previous = db.query_row(
            "SELECT id,fingerprint FROM comments
             WHERE collection_id=? AND author_id=? AND request_id=? AND origin='native'",
            params![collection, m.id, key],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ).optional()?;
        let (status, comment_id) = if let Some((existing, hash)) = previous {
            if hash != fingerprint {
                return Err(Error(StatusCode::CONFLICT));
            }
            (StatusCode::OK, existing)
        } else {
            if let Some(parent) = &input.parent_id {
                let mut parents = db.prepare(
                    "SELECT 1 FROM comments
                     WHERE collection_id=? AND target_kind=? AND target_id=? AND id=?",
                )?;
                if !parents.exists(params![collection, kind, id, parent])? {
                    return Err(NOT_FOUND);
                }
            }
            let comment_id = new_id();
            let time = now();
            db.execute(
                "INSERT INTO comments(id,collection_id,origin,external_id,target_kind,target_id,parent_id,
                 author_id,author_name,body,created_at,time_precision,at_ms,imported_at,fingerprint,request_id)
                 VALUES(?,?,'native',?,?,?,?,?,?,?,?,'second',?,?,?,?)",
                params![comment_id, collection, new_id(), kind, id, input.parent_id,
                        m.id, m.name, input.body, time, input.at_ms, time, fingerprint, key],
            )?;
            (StatusCode::CREATED, comment_id)
        };
        let sql = format!("{COMMENTS} AND id=?");
        let row = db.query_row(&sql, params![collection, kind, id, comment_id], public_row)?;
        Ok((status, Json(row)))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    #[tokio::test]
    async fn errors_do_not_echo_headers_or_request_data() {
        let temp = tempfile::tempdir().unwrap();
        family_core::init(temp.path()).unwrap();
        let app = router(temp.path().to_owned());
        let unauthenticated = Request::get("/v1/collections").body(Body::empty()).unwrap();
        let response = app.clone().oneshot(unauthenticated).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
        let malformed = Request::post("/v1/collections/a/assets/b/comments")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"body":"x","private-extra-field":"hidden"}"#))
            .unwrap();
        let response = app.oneshot(malformed).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(to_bytes(response.into_body(), 1024)
            .await
            .unwrap()
            .is_empty());
    }
}
