use family_qbb::history::collect;
use rusqlite::{params, Connection};
use serde_json::json;
use std::fs;

#[test]
fn sqlite_activity_and_overlapping_export_pages_recover_distinct_clocks() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("pc");
    fs::create_dir(&media).unwrap();
    let path = t.path().join("snapshot.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE TbActivity(id INTEGER PRIMARY KEY, bid INTEGER, actid INTEGER, local INTEGER, type INTEGER, actiTime LONG, data TEXT, photo INTEGER, video INTEGER, audio INTEGER);
        CREATE TABLE TbLocalComment(id INTEGER, data TEXT);
        INSERT INTO TbActivity VALUES(2,222,42,0,0,0,'other family',0,0,0);
        INSERT INTO TbActivity VALUES(3,111,55,3,0,0,'unsent',0,0,0);").unwrap();
    let body = "  𠮷 👩🏽‍🚀🏳️‍🌈\r\n家人👨‍👩‍👧‍👦 e\u{301}";
    let root = json!({"commentId":"000000000000000999","uid":"01","content":body,"commentTime":"2023-05-02T00:00:00.123456789+08:00","replyNum":1});
    let record = json!({"bid":111,"actId":42,"des":"草地🌸","createTime":1682870410123_i64,"updateTime":1682870480789_i64,"commentList":[root],"commentCount":2});
    db.execute(
        "INSERT INTO TbActivity VALUES(1,111,42,0,0,1682870400123,?,0,0,0)",
        params![record.to_string()],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert!(family_qbb::history::unique_space(std::slice::from_ref(&path)).is_err());
    let page = t.path().join("later.jsonl");
    let reply = json!({"commentId":"123456789012345678901234567890","parentId":"000000000000000999","uid":"2","content":"真好 👍🏽","createTime":"1682956800007"});
    let data = json!({"bid":"111","actid":"42","commentList":[root,reply],"commentCount":2});
    fs::write(&page, format!("{data}\n{data}\n")).unwrap();
    let result = collect(&media, "one", "111", &[page.clone(), path.clone()]).unwrap();
    let source = &result.manifest.sources[0];
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(source.records.len(), 1);
    assert_eq!(source.comments.len(), 2);
    let r = &source.records[0];
    assert_eq!(r.text, "草地🌸");
    assert_eq!(r.date.as_deref(), Some("1682870400123"));
    assert_eq!(r.published_at.as_deref(), Some("1682870410123"));
    assert_eq!(r.updated_at.as_deref(), Some("1682870480789"));
    assert_eq!(source.comments[0].body, body);
    assert_eq!(
        source.comments[0].time_raw.as_deref(),
        Some("2023-05-02T00:00:00.123456789+08:00")
    );
    assert_eq!(
        source.comments[1].parent_id.as_deref(),
        Some("000000000000000999")
    );
    assert!(source.expected.comments.is_none());
    assert_eq!(result.report["scope"], "unknown");
    assert_eq!(result.report["duplicates"], 3);
    assert_eq!(result.report["pending"], 0);
    assert_eq!(result.report["local_excluded"], 1);
    let serialized = serde_json::to_string(&result.manifest).unwrap();
    assert!(!serialized.contains("other family") && !serialized.contains("unsent"));
    let reverse = collect(&media, "one", "111", &[path, page]).unwrap();
    assert_eq!(
        serialized,
        serde_json::to_string(&reverse.manifest).unwrap()
    );
}

#[test]
fn no_cross_family_or_partial_page_success_and_no_inferred_parent() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("pc");
    fs::create_dir(&media).unwrap();
    let p = t.path().join("history.json");
    let mut data = json!({"bid":"one","expected":{"assets":0,"comments":1,"records":1},"records":[{"actid":"r","actiTime":"2025-07-19T08:00:00+08:00","commentCount":2,"commentList":[{"commentId":"c","content":"YES","uid":"a","commentTime":"2025-07-19","hasReplyMore":true,"replyNum":1}]}]});
    fs::write(&p, data.to_string()).unwrap();
    let collect_now = || collect(&media, "one", "one", std::slice::from_ref(&p));
    let a = collect_now().unwrap();
    assert_eq!(a.report["scope"], "incomplete");
    assert_eq!(a.report["times"]["comments"]["day"], 1);
    assert_eq!(a.report["times"]["records"]["instant"], 1);
    let gaps = &a.manifest.sources[0].gaps;
    assert!(gaps.iter().any(|g| g.code == "reply_count_mismatch"));
    assert!(gaps.iter().any(|g| g.code == "more_replies"));
    data["records"][0]["commentList"][0]["bid"] = json!("another");
    fs::write(&p, data.to_string()).unwrap();
    assert!(collect_now().is_err());
    data["records"][0]["commentList"][0]
        .as_object_mut()
        .unwrap()
        .remove("bid");
    data["records"][0]["commentList"][0]["replyId"] = json!("ambiguous");
    fs::write(&p, data.to_string()).unwrap();
    assert!(collect_now().is_err());
}

#[test]
fn pc_data_string_needs_hash_or_path_evidence_and_verified_counts() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("pc");
    fs::create_dir_all(media.join("2025-04")).unwrap();
    let p = t.path().join("page.json");
    let name = "2025-04/2025-04-12-988777.jpg";
    fs::write(media.join(name), b"photo").unwrap();
    let inner =
        json!({"fid":"10988777","status":1,"url":"https://example.invalid/a.jpg?private=discard"});
    let mut data = json!({"bid":"111","expected":{"records":1,"comments":1,"assets":1},"records":[{"actid":"r","actiTime":1744416000123_i64,"itemList":[{"itemid":"001","data":inner.to_string()}],"commentCount":1,"comments":[{"commentid":"c","content":"🎂","commentTime":"1744416000456","uid":42}]}]});
    fs::write(&p, data.to_string()).unwrap();
    let read = || collect(&media, "one", "111", std::slice::from_ref(&p)).unwrap();
    let a = read();
    assert!(a.manifest.sources[0].records[0].assets.is_empty());
    assert!(a.manifest.sources[0].assets.is_empty());
    assert_eq!(a.report["unbound_files"], 1);
    assert_eq!(a.report["scope"], "incomplete");
    assert!(!serde_json::to_string(&a.manifest)
        .unwrap()
        .contains("private=discard"));
    data["records"][0]["itemList"][0]["sha256"] = json!(family_core::hash_bytes(b"photo"));
    fs::write(&p, data.to_string()).unwrap();
    let b = read();
    assert_eq!(b.manifest.sources[0].records[0].assets, ["10988777"]);
    assert_eq!(b.report["scope"], "matched_declared_counts");
    assert_eq!(b.report["unbound_files"], 0);
}

#[test]
fn sqlite_incomplete_snapshots_and_incompatible_layouts_are_never_empty_success() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("media");
    fs::create_dir(&media).unwrap();
    let path = t.path().join("data.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE accounts(id);CREATE VIEW TbActivity AS SELECT 'do not export' AS data, 1 AS actid, '000' AS bid FROM accounts;").unwrap();
    drop(db);
    let verify = || collect(&media, "one", "111", std::slice::from_ref(&path));
    assert!(verify().is_err());
    fs::write(
        t.path().join("data.sqlite-wal"),
        b"not a consistent snapshot",
    )
    .unwrap();
    assert!(verify().err().unwrap().to_string().contains("WAL"));
}
