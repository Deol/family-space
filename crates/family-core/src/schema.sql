PRAGMA encoding = 'UTF-8';
CREATE TABLE instance (
    id TEXT PRIMARY KEY, created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE members (
    id TEXT PRIMARY KEY, name TEXT NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('owner','reader','commenter')),
    created_at INTEGER NOT NULL, revoked_at INTEGER
) STRICT;
CREATE TABLE auth_tokens (
    token_hash TEXT PRIMARY KEY, member_id TEXT NOT NULL REFERENCES members(id),
    created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, revoked_at INTEGER
) STRICT;
CREATE TABLE collections (
    id TEXT PRIMARY KEY CHECK(length(id)=32),
    source TEXT NOT NULL CHECK(source IN ('qbb','zspace','native')),
    instance TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'quarantined' CHECK(state IN ('quarantined','published')),
    policy_rev INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL,
    UNIQUE(source,instance)
) STRICT;
CREATE TABLE collection_grants (
    collection_id TEXT NOT NULL REFERENCES collections(id), member_id TEXT NOT NULL REFERENCES members(id),
    allow_original INTEGER NOT NULL DEFAULT 0 CHECK(allow_original IN (0,1)),
    PRIMARY KEY(collection_id,member_id)
) STRICT;
CREATE TABLE import_runs (
    id TEXT PRIMARY KEY, collection_id TEXT NOT NULL REFERENCES collections(id),
    manifest_hash TEXT NOT NULL, started_at INTEGER NOT NULL, finished_at INTEGER,
    state TEXT NOT NULL CHECK(state IN ('running','done','failed')),
    expected_json TEXT NOT NULL, skipped INTEGER NOT NULL, result_json TEXT,
    UNIQUE(collection_id,id)
) STRICT;
CREATE INDEX runs_by_source ON import_runs(collection_id,started_at);
CREATE TABLE import_gaps (
    run_id TEXT NOT NULL REFERENCES import_runs(id), ordinal INTEGER NOT NULL,
    code TEXT NOT NULL, entity TEXT NOT NULL, source_key TEXT NOT NULL, detail TEXT NOT NULL,
    PRIMARY KEY(run_id,ordinal)
) STRICT;
CREATE TABLE assets (
    id TEXT PRIMARY KEY, collection_id TEXT NOT NULL REFERENCES collections(id),
    external_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('photo','video','audio')),
    filename TEXT NOT NULL, sha256 TEXT NOT NULL CHECK(length(sha256)=64),
    bytes INTEGER NOT NULL CHECK(bytes>0), mime TEXT NOT NULL,
    day_hint TEXT, captured_at INTEGER, captured_nanos INTEGER,
    capture_raw TEXT, capture_precision TEXT NOT NULL DEFAULT 'unknown', capture_offset_min INTEGER,
    author_id TEXT, author_name TEXT, metadata TEXT NOT NULL DEFAULT 'null',
    run_id TEXT, imported_at INTEGER NOT NULL, fingerprint TEXT NOT NULL,
    UNIQUE(collection_id,id), UNIQUE(collection_id,external_id),
    FOREIGN KEY(collection_id,run_id) REFERENCES import_runs(collection_id,id)
) STRICT;
CREATE INDEX assets_by_time ON assets(collection_id,captured_at DESC,id);
CREATE INDEX assets_by_digest ON assets(collection_id,sha256);
CREATE TABLE records (
    id TEXT PRIMARY KEY, collection_id TEXT NOT NULL REFERENCES collections(id),
    external_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('post','posting','growth_day')),
    text TEXT NOT NULL, author_id TEXT, author_name TEXT,
    recorded_at INTEGER, recorded_nanos INTEGER, date_raw TEXT, date_precision TEXT NOT NULL DEFAULT 'unknown', date_offset_min INTEGER,
    published_at INTEGER, published_raw TEXT, updated_at INTEGER, updated_raw TEXT,
    metadata TEXT NOT NULL DEFAULT 'null', run_id TEXT, imported_at INTEGER NOT NULL, fingerprint TEXT NOT NULL,
    UNIQUE(collection_id,id), UNIQUE(collection_id,external_id),
    FOREIGN KEY(collection_id,run_id) REFERENCES import_runs(collection_id,id)
) STRICT;
CREATE INDEX records_by_time ON records(collection_id,recorded_at DESC,id);
CREATE TABLE record_assets (
    collection_id TEXT NOT NULL, record_id TEXT NOT NULL, position INTEGER NOT NULL CHECK(position>=0), asset_id TEXT NOT NULL,
    PRIMARY KEY(collection_id,record_id,position),
    FOREIGN KEY(collection_id,record_id) REFERENCES records(collection_id,id),
    FOREIGN KEY(collection_id,asset_id) REFERENCES assets(collection_id,id)
) STRICT;
CREATE INDEX record_assets_by_asset ON record_assets(collection_id,asset_id);
CREATE TABLE comments (
    id TEXT PRIMARY KEY, collection_id TEXT NOT NULL REFERENCES collections(id),
    origin TEXT NOT NULL CHECK(origin IN ('import','native')), external_id TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK(target_kind IN ('asset','record')), target_id TEXT NOT NULL,
    asset_target TEXT GENERATED ALWAYS AS (CASE WHEN target_kind='asset' THEN target_id END) VIRTUAL,
    record_target TEXT GENERATED ALWAYS AS (CASE WHEN target_kind='record' THEN target_id END) VIRTUAL,
    parent_id TEXT, author_id TEXT NOT NULL, author_name TEXT, body TEXT NOT NULL,
    created_at INTEGER, created_nanos INTEGER, time_raw TEXT,
    time_precision TEXT NOT NULL DEFAULT 'unknown', time_offset_min INTEGER,
    updated_at INTEGER, updated_raw TEXT, at_ms INTEGER CHECK(at_ms>=0), attachment_id TEXT,
    metadata TEXT NOT NULL DEFAULT 'null', run_id TEXT, imported_at INTEGER NOT NULL, fingerprint TEXT NOT NULL,
    request_id TEXT,
    UNIQUE(collection_id,origin,external_id), UNIQUE(collection_id,target_kind,target_id,id),
    UNIQUE(collection_id,author_id,request_id), CHECK(parent_id IS NULL OR parent_id<>id),
    FOREIGN KEY(collection_id,asset_target) REFERENCES assets(collection_id,id),
    FOREIGN KEY(collection_id,record_target) REFERENCES records(collection_id,id),
    FOREIGN KEY(collection_id,attachment_id) REFERENCES assets(collection_id,id),
    FOREIGN KEY(collection_id,target_kind,target_id,parent_id) REFERENCES comments(collection_id,target_kind,target_id,id),
    FOREIGN KEY(collection_id,run_id) REFERENCES import_runs(collection_id,id)
) STRICT;
CREATE INDEX comments_thread ON comments(collection_id,target_kind,target_id,created_at,created_nanos,id);
CREATE INDEX comments_parent ON comments(collection_id,parent_id);
-- No API reads this table. A later verified target may resolve a previously missing link.
CREATE TABLE pending_comments (
    collection_id TEXT NOT NULL, external_id TEXT NOT NULL, payload TEXT NOT NULL,
    run_id TEXT NOT NULL, PRIMARY KEY(collection_id,external_id),
    FOREIGN KEY(collection_id,run_id) REFERENCES import_runs(collection_id,id)
) STRICT;
CREATE TABLE audit_log (
    id INTEGER PRIMARY KEY, action TEXT NOT NULL, subject TEXT NOT NULL, at INTEGER NOT NULL
) STRICT;
PRAGMA user_version=1;
