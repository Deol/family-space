use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

use family_core::{hash_bytes, object_path, open};
use rusqlite::params;
use serde_json::{json, Value};
use tempfile::TempDir;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HIDDEN: &str = "cccccccccccccccccccccccccccccccc";
const LIST: &str = "/v1/collections";
const DATA: &[u8] = b"0123456789";

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_family-server"));
    cmd.env("TOKIO_WORKER_THREADS", "2").arg("--root").arg(root);
    cmd
}

fn cli(root: &Path, args: &[&str]) -> Vec<u8> {
    let output = command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{} failed", args[0]);
    assert!(output.stderr.is_empty());
    output.stdout
}

struct Member {
    id: String,
    token_id: String,
    secret: String,
}

fn issue(root: &Path, name: &str, args: &[&str]) -> Member {
    let path = root.join(name);
    let mut flags = vec!["issue", "--out", path.to_str().unwrap()];
    flags.extend_from_slice(args);
    let output = cli(root, &flags);
    let secret = fs::read_to_string(&path).unwrap().trim().to_owned();
    assert_eq!(secret.len(), 64);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!String::from_utf8_lossy(&output).contains(&secret));
    let info: Value = serde_json::from_slice(&output).unwrap();
    Member {
        id: info["member_id"].as_str().unwrap().into(),
        token_id: info["token_id"].as_str().unwrap().into(),
        secret,
    }
}

fn fixture() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    cli(root.path(), &["init"]);
    let db = open(root.path()).unwrap();
    let digest = hash_bytes(DATA);
    for (collection, id, state) in [
        (A, "a", "published"),
        (B, "b", "published"),
        (HIDDEN, "c", "quarantined"),
    ] {
        db.execute(
            "INSERT INTO collections(id,source,instance,state,created_at) VALUES(?,'qbb',?,?,1)",
            params![collection, format!("private-{id}"), state],
        )
        .unwrap();
        db.execute("INSERT INTO records(id,collection_id,external_id,kind,text,date_raw,metadata,imported_at,fingerprint)
            VALUES(?,?,'private-key','post','合照 🌼','2019-11-12','private-data',1,'private-digest')",params![format!("r{id}"),collection]).unwrap();
        for index in [1, 0] {
            let asset = format!("{id}{index}");
            db.execute("INSERT INTO assets(id,collection_id,external_id,kind,filename,sha256,bytes,mime,imported_at,fingerprint)
                VALUES(?,?,?,'video','/private-location/file',?,10,'video/mp4',1,'private-digest')",params![asset,collection,asset,digest]).unwrap();
            db.execute(
                "INSERT INTO record_assets VALUES(?,?,?,?)",
                params![collection, format!("r{id}"), index, asset],
            )
            .unwrap();
        }
        db.execute("INSERT INTO comments(id,collection_id,origin,external_id,target_kind,target_id,author_id,body,created_at,imported_at,fingerprint)
             VALUES(?,?,'import','private-key','asset',?,'private-author','旧留言 👋',2,1,'private-digest')",
             params![format!("p{id}"),collection,format!("{id}0")]).unwrap();
        let path = object_path(root.path(), collection, &digest).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, DATA).unwrap();
    }
    root
}

struct Server {
    child: Child,
    addr: SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Response {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Response {
    fn json(&self) -> Value {
        assert!((200..300).contains(&self.status), "HTTP {}", self.status);
        assert!(!String::from_utf8_lossy(&self.body).contains("private-"));
        serde_json::from_slice(&self.body).unwrap()
    }
}

impl Server {
    fn start(root: &Path) -> Self {
        let mut child = command(root)
            .args(["serve", "--bind", "127.0.0.1:0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Self {
            child,
            addr: line
                .trim()
                .strip_prefix("Listening on ")
                .unwrap()
                .parse()
                .unwrap(),
        }
    }

    fn request(&self, m: &Member, method: &str, path: &str, headers: &str, body: &str) -> Response {
        let mut stream = TcpStream::connect(self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream,"{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAuthorization: Bearer {}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",m.secret,body.len()).unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        let sep = bytes.windows(4).position(|b| b == b"\r\n\r\n").unwrap();
        let headers = String::from_utf8(bytes[..sep].to_vec())
            .unwrap()
            .to_ascii_lowercase();
        let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(headers.contains("cache-control: private, no-store"));
        Response {
            status,
            headers,
            body: bytes[sep + 4..].to_vec(),
        }
    }

    fn get(&self, m: &Member, path: &str) -> Response {
        self.request(m, "GET", path, "", "")
    }
    fn post(&self, m: &Member, path: &str, key: &str, body: &Value) -> Response {
        self.request(
            m,
            "POST",
            path,
            &format!("Idempotency-Key: {key}\r\n"),
            &body.to_string(),
        )
    }
}

#[test]
fn rotation_expiry_and_single_token_revocation() {
    let temp = fixture();
    let root = temp.path();
    let owner = issue(root, "first", &["--name", "A", "--role", "owner"]);
    let second = issue(root, "second", &["--member", &owner.id]);
    assert!(owner.secret != second.secret);
    let existing = root.join("first");
    let failed = command(root)
        .args(["issue", "--member", &owner.id, "--out"])
        .arg(&existing)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(fs::read_to_string(existing).unwrap().trim() == owner.secret);
    let db = open(root).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM auth_tokens", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(db
        .prepare("SELECT 1 FROM auth_tokens WHERE token_hash=?")
        .unwrap()
        .exists([hash_bytes(owner.secret.as_bytes())])
        .unwrap());
    let server = Server::start(root);
    assert_eq!(server.get(&owner, "/health").status, 200);
    assert_eq!(
        server.get(&owner, LIST).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    cli(root, &["revoke", "--token-id", &owner.token_id]);
    assert_eq!(server.get(&owner, LIST).status, 401);
    assert_eq!(server.get(&second, LIST).status, 200);
    db.execute(
        "UPDATE auth_tokens SET expires_at=? WHERE token_hash=?",
        params![family_core::now(), hash_bytes(second.secret.as_bytes())],
    )
    .unwrap();
    assert_eq!(server.get(&second, LIST).status, 401);
    let third = issue(root, "third", &["--member", &owner.id]);
    cli(root, &["revoke", "--member", &owner.id]);
    assert_eq!(server.get(&third, LIST).status, 401);
}

#[test]
fn publication_permissions_pagination_and_links() {
    let temp = fixture();
    let root = temp.path();
    let owner = issue(root, "owner", &["--name", "A", "--role", "owner"]);
    let reader = issue(root, "reader", &["--name", "B", "--role", "reader"]);
    let server = Server::start(root);
    let records = format!("{LIST}/{A}/records");
    let assets = format!("{LIST}/{A}/assets");
    assert_eq!(server.get(&reader, LIST).json()["items"], json!([]));
    assert_eq!(server.get(&reader, &records).status, 404);
    cli(root, &["grant", "--member", &reader.id, "--collection", A]);
    assert_eq!(
        server.get(&reader, &records).json()["items"][0]["text"],
        "合照 🌼"
    );
    let record = server.get(&reader, &format!("{records}/ra")).json();
    assert_eq!(record["date_raw"], "2019-11-12");
    assert!(record["recorded_at"].is_null());
    assert_eq!(
        server.get(&reader, &format!("{records}/ra/assets")).json()["items"],
        json!([{"position":0,"asset_id":"a0"},{"position":1,"asset_id":"a1"}])
    );
    assert_eq!(
        server.get(&reader, &format!("{assets}?limit=1")).json()["next_offset"],
        1
    );
    assert_eq!(
        server
            .get(&reader, &format!("{assets}?limit=1&offset=1"))
            .json()["items"][0]["id"],
        "a1"
    );
    assert_eq!(
        server.get(&reader, &format!("{assets}?limit=101")).status,
        400
    );
    assert_eq!(server.get(&reader, &format!("{assets}/b0")).status, 404);
    assert_eq!(
        server.get(&reader, &format!("{LIST}/{B}/assets/b0")).status,
        404
    );
    assert_eq!(
        server
            .post(
                &reader,
                &format!("{records}/ra/comments"),
                "one",
                &json!({"body":"hello"})
            )
            .status,
        403
    );
    assert_eq!(
        server
            .get(&owner, &format!("{LIST}/{HIDDEN}/assets"))
            .status,
        404
    );
    assert_eq!(
        server.get(&owner, &format!("{assets}/a0/original")).status,
        403
    );
    cli(root, &["revoke", "--member", &reader.id, "--collection", A]);
    assert_eq!(server.get(&reader, &records).status, 404);
}

#[test]
fn original_ranges_and_permission_downgrade() {
    let temp = fixture();
    let root = temp.path();
    let reader = issue(root, "reader", &["--name", "B", "--role", "reader"]);
    cli(
        root,
        &[
            "grant",
            "--member",
            &reader.id,
            "--collection",
            A,
            "--allow-original",
        ],
    );
    let server = Server::start(root);
    let url = format!("{LIST}/{A}/assets/a0/original");
    let head = server.request(&reader, "HEAD", &url, "", "");
    assert_eq!(head.status, 200);
    assert!(
        head.headers.contains("content-length: 10")
            && head.headers.contains("accept-ranges: bytes")
            && head.body.is_empty()
    );
    assert_eq!(server.get(&reader, &url).body, DATA);
    for (spec, expected) in [
        ("1-3", "123"),
        ("8-", "89"),
        ("-3", "789"),
        ("8-99", "89"),
        ("-100", "0123456789"),
    ] {
        let response = server.request(
            &reader,
            "GET",
            &url,
            &format!("Range: bytes={spec}\r\n"),
            "",
        );
        assert_eq!(response.status, 206);
        assert_eq!(response.body, expected.as_bytes());
        assert!(response
            .headers
            .contains(&format!("content-length: {}", expected.len())));
        if spec == "1-3" {
            assert!(response.headers.contains("content-range: bytes 1-3/10"));
        }
    }
    for spec in [
        "10-",
        "-0",
        "4-2",
        "1-2,4-5",
        "+2-3",
        "-",
        "0-1\r\nRange: bytes=3-4",
    ] {
        let response = server.request(
            &reader,
            "GET",
            &url,
            &format!("Range: bytes={spec}\r\n"),
            "",
        );
        assert_eq!(response.status, 416);
        assert!(response.headers.contains("content-range: bytes */10"));
    }
    assert_eq!(
        server
            .get(&reader, &format!("{LIST}/{A}/assets/b0/original"))
            .status,
        404
    );
    cli(root, &["grant", "--member", &reader.id, "--collection", A]);
    assert_eq!(server.get(&reader, &url).status, 403);
    assert_eq!(server.request(&reader, "HEAD", &url, "", "").status, 403);
}

#[test]
fn concurrent_replies_preserve_unicode_scope_and_identity_after_restart() {
    let temp = fixture();
    let root = temp.path();
    let m = issue(root, "member", &["--name", "阿姨", "--role", "commenter"]);
    cli(root, &["grant", "--member", &m.id, "--collection", A]);
    let server = Server::start(root);
    let path = format!("{LIST}/{A}/assets/a0/comments");
    let record = format!("{LIST}/{A}/records/ra/comments");
    assert_eq!(
        server.get(&m, &path).json()["items"][0]["body"],
        "旧留言 👋"
    );
    let body = json!({"body":"  你好 👨‍👩‍👧‍👦 e\u{301}\n🚀  ","parent_id":"pa","at_ms":31});
    assert_eq!(
        server
            .request(&m, "POST", &path, "", &body.to_string())
            .status,
        400
    );
    assert_eq!(
        server
            .post(&m, &record, "other", &json!({"body":"x","parent_id":"pa"}))
            .status,
        404
    );
    assert_eq!(
        server
            .post(&m, &path, "other", &json!({"body":"x","parent_id":"pb"}))
            .status,
        404
    );
    let post = || server.post(&m, &path, "same", &body);
    let (a, b) = thread::scope(|s| {
        let handle = s.spawn(post);
        (post(), handle.join().unwrap())
    });
    assert!(matches!((a.status, b.status), (200, 201) | (201, 200)));
    assert_eq!(a.json(), b.json());
    assert_eq!(a.json()["body"], body["body"]);
    assert_eq!(a.json()["parent_id"], "pa");
    assert_eq!(a.json()["at_ms"], 31);
    assert_eq!(
        server
            .post(&m, &path, "same", &json!({"body":"different"}))
            .status,
        409
    );
    assert_eq!(
        server
            .post(&m, &record, "same", &json!({"body":"x"}))
            .status,
        409
    );
    assert_eq!(
        server
            .post(&m, &record, "another", &json!({"body":"x"}))
            .status,
        201
    );
    drop(server);
    let server = Server::start(root);
    assert_eq!(server.post(&m, &path, "same", &body).json(), a.json());
    assert_eq!(
        server.get(&m, &path).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let db = open(root).unwrap();
    assert!(db.prepare("SELECT 1 FROM comments WHERE origin='native' AND author_id=? AND external_id<>id AND request_id='same'").unwrap().exists([&m.id]).unwrap());
    db.execute("UPDATE collections SET state='quarantined' WHERE id=?", [A])
        .unwrap();
    assert_eq!(server.get(&m, &path).status, 404);
    assert_eq!(server.post(&m, &path, "same", &body).status, 404);
}
