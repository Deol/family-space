use family_core::{init, open};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn load(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn migrate(root: &Path, verb: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_family-migrate"));
    cmd.arg("--root").arg(root).arg(verb);
    cmd
}

#[test]
fn recovery_across_equal_time_page_boundaries_then_idempotent_nas_import() {
    let temp = tempfile::tempdir().unwrap();
    let t = temp.path();
    let root = t.join("nas");
    init(&root).unwrap();
    let media = t.join("pc");
    fs::create_dir(&media).unwrap();
    let stamp = "2025-01-01T00:00:00.123456789+08:00";
    let entries:Vec<_>=(0..401).map(|index|json!({"actid":format!("r-{index}"),"actiTime":"1735660800123","des":"同一毫秒的两场演出","commentCount":if index==200{2}else{1},
        "commentList":[{"commentId":format!("c-{index}"),"uid":1,"content":"看呀👨‍👩‍👧‍👦","commentTime":stamp,"replyNum":if index==200{1}else{0}}]})).collect();
    let mut pages = String::new();
    for (from, to) in [(0, 200), (199, 399), (398, 401)] {
        let page = json!({"bid":"001","expected":{"assets":0,"records":401,"comments":402},"list":&entries[from..to],"hasMore":to<401});
        pages.push_str(&format!("{page}\n"));
    }
    let file = t.join("pages.jsonl");
    fs::write(&file, &pages).unwrap();
    let extra = t.join("reply.json");
    fs::write(&extra,json!({"bid":"001","page_kind":"replies","actid":"r-200","parentId":"c-200","total":1,"list":[{"commentId":"late","uid":2,"content":"🇨🇳❤️🤝🏽","commentTime":"1735660800789"}]}).to_string()).unwrap();
    let invoke = |dir: &str, more: bool| {
        let folder = t.join(dir);
        let mut cmd = migrate(&root, "history");
        cmd.args(["--instance", "space", "--bid", "001", "--input"])
            .arg(&media)
            .arg("--evidence")
            .arg(&file)
            .arg("--out")
            .arg(&folder)
            .arg("--apply");
        if more {
            cmd.arg("--evidence").arg(&extra);
        }
        let res = cmd.output().unwrap();
        assert!(
            res.status.success(),
            "{}",
            String::from_utf8_lossy(&res.stderr)
        );
        assert!(!String::from_utf8_lossy(&res.stdout).contains("同一毫秒"));
        assert_eq!(load(&folder.join("audit.json"))["storage_ok"], true);
        load(&folder.join("coverage.json"))
    };
    let first = invoke("first", false);
    assert_eq!(first["scope"], "incomplete");
    assert_eq!(first["differences"].as_array().unwrap().len(), 2);
    let next = invoke("second", true);
    assert_eq!(next["scope"], "matched_declared_counts");
    assert_eq!(next["duplicates"], 2);
    assert_eq!(next["linked"]["comments"], 402);
    assert_eq!(next["times"]["comments"]["instant"], 402);
    let replay = invoke("replay", true);
    assert_eq!(next, replay);
    let db = open(&root).unwrap();
    let (count,cid,state):(i64,String,String)=db.query_row("SELECT count(*),collection_id,state FROM comments JOIN collections ON collection_id=collections.id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!((count, state.as_str()), (402, "quarantined"));
    let (body,parent,time,nanos):(String,String,String,i64)=db.query_row("SELECT m.body,p.external_id,p.time_raw,p.created_nanos FROM comments m JOIN comments p ON m.parent_id=p.id WHERE m.external_id='late'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(
        (body.as_str(), parent.as_str(), time.as_str(), nanos),
        ("🇨🇳❤️🤝🏽", "c-200", stamp, 123456789)
    );
    let out = t.join("export");
    assert!(migrate(&root, "export")
        .args(["--collection", &cid, "--out"])
        .arg(&out)
        .output()
        .unwrap()
        .status
        .success());
    let back = load(&out.join("manifest.json"));
    let m = load(&t.join("second/manifest.json"));
    assert_eq!(
        back["sources"][0]["scope_hash"],
        m["sources"][0]["scope_hash"]
    );
    assert_eq!(
        back["sources"][0]["comments"].as_array().unwrap().len(),
        402
    );
    fs::write(
        &file,
        json!({"bid":"002","actid":"another","des":"不应进入前一个空间"}).to_string(),
    )
    .unwrap();
    let r = migrate(&root, "history")
        .args(["--instance", "space", "--bid", "002", "--input"])
        .arg(&media)
        .arg("--evidence")
        .arg(&file)
        .arg("--out")
        .arg(t.join("wrong"))
        .arg("--apply")
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert_eq!(
        db.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        401
    );
}

#[test]
fn database_download_map_binds_exact_items_but_never_imports_secrets_or_download_time() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("pc");
    fs::create_dir(&media).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/media/flower.mp4"),
        media.join("剪辑.mp4"),
    )
    .unwrap();
    let snapshot = t.path().join("read #1?.sqlite");
    let db = Connection::open(&snapshot).unwrap();
    db.execute_batch("CREATE TABLE TbActivity(bid INTEGER,actid INTEGER,local INTEGER,actiTime INTEGER,data TEXT);
      CREATE TABLE TbDownloadTask(task_id TEXT PRIMARY KEY,bid INTEGER,create_time INTEGER);
      CREATE TABLE TbDownloadFile(task_id TEXT,act_id INTEGER,item_id INTEGER,fid INTEGER,sort_index INTEGER,local_path TEXT,download_url TEXT);
      INSERT INTO TbDownloadTask VALUES ('t',1,1768888888888);
      INSERT INTO TbDownloadFile VALUES('t',3,66,7,0,'剪辑.mp4','excluded-sensitive-marker');
      INSERT INTO TbActivity VALUES(1,3,0,1735660800123,'{\"des\":\"👏\",\"itemList\":[{\"itemid\":66,\"data\":{\"fid\":7}}]}');").unwrap();
    drop(db);
    let root = t.path().join("root");
    init(&root).unwrap();
    let destination = t.path().join("result");
    let run = migrate(&root, "history")
        .args(["--instance", "one", "--input"])
        .arg(&media)
        .arg("--evidence")
        .arg(&snapshot)
        .arg("--out")
        .arg(&destination)
        .arg("--apply")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let m = load(&destination.join("manifest.json"));
    assert!(!m.to_string().contains("excluded-sensitive-marker"));
    assert!(!m.to_string().contains("1768888888888"));
    assert_eq!(m["sources"][0]["records"][0]["assets"], json!(["7"]));
    assert_eq!(m["sources"][0]["records"][0]["date"], "1735660800123");
    assert_eq!(load(&destination.join("coverage.json"))["scope"], "unknown");
}
