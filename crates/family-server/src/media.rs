use std::io::SeekFrom;

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::Response,
};
use futures_util::stream;
use rusqlite::{OptionalExtension, TransactionBehavior::Deferred};
use std::time::{Duration, Instant};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};

use crate::db::{App, Error, Result, NOT_FOUND, UNAVAILABLE};

fn decimal(value: &str) -> Option<u64> {
    if !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

// Return inclusive bounds. The schema and the file check guarantee a nonempty object.
fn byte_range(headers: &HeaderMap, len: u64) -> Option<(u64, u64)> {
    let mut values = headers.get_all(header::RANGE).iter();
    let (unit, spec) = values.next()?.to_str().ok()?.split_once('=')?;
    if values.next().is_some() || !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (first, last) = spec.split_once('-')?;
    let start = if first.is_empty() {
        len.saturating_sub(decimal(last)?)
    } else {
        decimal(first)?
    };
    let end = if first.is_empty() || last.is_empty() {
        len - 1
    } else {
        decimal(last)?.min(len - 1)
    };
    (start <= end).then_some((start, end))
}

pub async fn original(
    State(app): State<App>,
    Path((collection, id)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Result<Response> {
    let root = app.root.clone();
    let scope = collection.clone();
    let (file, len, mime) = app
        .run(
            &headers,
            Some(collection.clone()),
            Deferred,
            move |db, m| {
                if !m.original {
                    return Err(Error(StatusCode::FORBIDDEN));
                }
                let (digest, len, mime) = db
                    .query_row(
                        "SELECT sha256,bytes,mime FROM assets WHERE collection_id=? AND id=?",
                        [&collection, &id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, u64>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()?
                    .ok_or(NOT_FOUND)?;
                let path = family_core::object_path(&root, &collection, &digest)
                    .map_err(|_| UNAVAILABLE)?;
                if !path.is_file() {
                    return Err(UNAVAILABLE);
                }
                let file = std::fs::File::open(path).map_err(|_| UNAVAILABLE)?;
                let metadata = file.metadata().map_err(|_| UNAVAILABLE)?;
                if !metadata.is_file() || len == 0 || metadata.len() != len {
                    return Err(UNAVAILABLE);
                }
                Ok((file, len, mime))
            },
        )
        .await?;

    let mut response = Response::builder().header(header::ACCEPT_RANGES, "bytes");
    // Without a strong validator an If-Range request must fall back to the complete object.
    let (start, end) =
        if headers.contains_key(header::RANGE) && !headers.contains_key(header::IF_RANGE) {
            let Some((start, end)) = byte_range(&headers, len) else {
                return response
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                    .body(Body::empty())
                    .map_err(|_| UNAVAILABLE);
            };
            response = response
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
            (start, end)
        } else {
            (0, len - 1)
        };
    let size = end - start + 1;
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let mut file = File::from_std(file);
        if start != 0 {
            file.seek(SeekFrom::Start(start))
                .await
                .map_err(|_| UNAVAILABLE)?;
        }
        // An open file descriptor must not keep granting long downloads after revocation.
        let source = (file, size, 0_u64, Instant::now());
        Body::from_stream(stream::try_unfold(
            source,
            move |(mut file, remaining, mut sent, mut at)| {
                let app = app.clone();
                let headers = headers.clone();
                let scope = scope.clone();
                async move {
                    if remaining == 0 {
                        return Ok::<_, std::io::Error>(None);
                    }
                    if sent >= 1024 * 1024 || at.elapsed() >= Duration::from_secs(1) {
                        app.run(&headers, Some(scope), Deferred, |_, m| {
                            if m.original {
                                Ok(())
                            } else {
                                Err(NOT_FOUND)
                            }
                        })
                        .await
                        .map_err(|_| std::io::Error::from(std::io::ErrorKind::PermissionDenied))?;
                        sent = 0;
                        at = Instant::now();
                    }
                    let n = remaining.min(64 * 1024);
                    let mut data = vec![0; n as usize];
                    file.read_exact(&mut data).await?;
                    Ok(Some((data, (file, remaining - n, sent + n, at))))
                }
            },
        ))
    };
    response
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, size)
        .body(body)
        .map_err(|_| UNAVAILABLE)
}
