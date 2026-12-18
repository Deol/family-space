use family_core::{init, object_path, open, Manifest};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn exe(root: &Path, verb: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_family-migrate"));
    cmd.arg("--root").arg(root).arg(verb);
    cmd
}
fn app() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixture() -> Manifest {
    let mut data: Manifest = serde_json::from_slice(include_bytes!(
        "../../../preflight/examples/two-sources.json"
    ))
    .unwrap();
    let s = &mut data.sources[0];
    s.comments[1].id = "02026090100000000001000221".to_owned();
    s.comments[0].parent_id = Some(s.comments[1].id.clone());
    s.comments[0].time_raw = Some("1735660800123".into());
    s.comments[0].author_name = Some("外婆👵🏽".into());
    s.comments[0].body = "  👨‍👩‍👧‍👦👍🏽🏳️‍🌈🇨🇳👩🏾‍🚀🍊❤️🌸\r\n👶🏻1️⃣\u{200d} e\u{301} é 𠮷\t\0原文  ".into();
    s.comments[1].time_raw = Some("2024-12-31T23:59:59.999999999+08:00".into());
    s.comments[2].attachment_id = Some("003".into());
    s.comments[2].metadata =
        serde_json::json!({"reactions":[{"label":"[拥抱]", "native":"🤗"}],"emoji":"😄"});
    s.assets[0].captured_at = Some("2024-12-31 22:50:01".into());
    s.records[0].text = "📅🌵\n多图，中文和英文 🫶🏿".into();
    s.records[0].date = Some("20241231".into());
    data
}
fn invoke(cmd: &mut Command) -> String {
    let r = cmd.output().unwrap();
    assert!(
        r.status.success(),
        "{cmd:?} {:?}",
        String::from_utf8_lossy(&r.stderr)
    );
    String::from_utf8(r.stdout).unwrap()
}
fn import(root: &Path, manifest: &Path, input: &Path) -> Command {
    let mut cmd = exe(root, "import");
    cmd.arg("--manifest")
        .arg(manifest)
        .arg("--input")
        .arg(input);
    cmd
}
fn results(cmd: &mut Command) -> Vec<Value> {
    invoke(cmd)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn save(path: &Path, m: &Manifest) {
    fs::write(path, serde_json::to_vec_pretty(m).unwrap()).unwrap();
}

#[test]
fn qbb_json_and_csv_attachment_keys_resolve_to_audio_objects() {
    let fixtures = app().join("crates/family-qbb/tests/fixtures");
    for name in ["json/export.json", "csv"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("nas");
        init(&root).unwrap();
        let path = dir.path().join("inventory.json");
        let input = fixtures.join("media");
        invoke(
            exe(&root, "prepare")
                .arg("--metadata")
                .arg(fixtures.join(name))
                .arg("--input")
                .arg(&input)
                .args(["--instance", "one", "--out"])
                .arg(&path),
        );
        invoke(&mut import(&root, &path, &input));
        let db = open(&root).unwrap();
        let (id,kind,name):(String,String,String)=db.query_row("SELECT a.external_id,a.kind,c.body FROM comments c JOIN assets a ON a.id=c.attachment_id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(id, "file-90071992547409934");
        assert_eq!(kind, "audio");
        assert_eq!(name, "这一片是我切的 👍🏽");
    }
}

#[test]
fn unmatched_history_is_kept_offline_and_a_later_snapshot_can_resolve_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("nas");
    init(&root).unwrap();
    let input = tmp.path().join("in");
    fs::create_dir(&input).unwrap();
    let meta = tmp.path().join("notes.json");
    let comment = serde_json::json!({"id":"reply","target_kind":"record","target_id":"A","parent_id":"top","author_id":"u","body":"🫶🏽 谢谢","time_raw":"2024-10-17"});
    let mut data = serde_json::json!({"records":[{"actid":"A","des":"第一次 🎂","actiTime":1735660800123i64}],"comments":[comment]});
    let db = open(&root).unwrap();
    for round in 0..2 {
        if round == 1 {
            data["records"][0]["commentList"] = serde_json::json!([{"commentId":"top","uid":"v","body":"  原文 👨‍👩‍👧‍👦  ","emoji":"❤️", "commentTime":"2024-10-16"}]);
        }
        fs::write(&meta, serde_json::to_vec(&data).unwrap()).unwrap();
        let out = tmp.path().join(format!("manifest{round}.json"));
        invoke(
            exe(&root, "prepare")
                .arg("--metadata")
                .arg(&meta)
                .arg("--input")
                .arg(&input)
                .args(["--instance", "old", "--out"])
                .arg(&out),
        );
        invoke(&mut import(&root, &out, &input));
        assert_eq!(
            db.query_row("SELECT count(*) FROM pending_comments", [], |r| r
                .get::<_, i32>(0))
                .unwrap(),
            1 - round
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM comments", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            round * 2
        );
    }
    let (text,body,emoji):(String,String,String)=db.query_row("SELECT r.text,m.body,json_extract(m.metadata,'$.emoji') FROM records r JOIN comments m ON m.target_id=r.id WHERE m.external_id='top' AND r.recorded_at=1735660800 AND r.published_at IS NULL",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(
        (text.as_str(), body.as_str(), emoji.as_str()),
        ("第一次 🎂", "  原文 👨‍👩‍👧‍👦  ", "❤️")
    );
}

#[test]
fn unicode_large_ids_mixed_clocks_and_media_survive_two_databases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("nas");
    init(&root).unwrap();
    let source = fixture();
    let path = dir.path().join("data.json");
    save(&path, &source);
    let input = app().join("native/media");
    let first = results(&mut import(&root, &path, &input));
    let cid = first[0]["collection"].as_str().unwrap();
    assert_eq!(first[0]["state"], "quarantined");
    assert_eq!(first[0]["objects_copied"], 3);
    assert_eq!(first[1]["objects_copied"], 1);
    let second = results(&mut import(&root, &path, &input));
    for s in second {
        assert_eq!(s["objects_copied"], 0);
        assert_eq!(
            s["added"],
            serde_json::json!({"records":0,"comments":0,"assets":0})
        );
    }
    let audit = results(exe(&root, "audit").args(["--collection", cid]));
    assert_eq!(audit[0]["coverage"]["comments"]["status"], "unknown");
    assert_eq!(audit[0]["storage_ok"], true);
    assert!(!exe(&root, "publish")
        .args(["--collection", cid])
        .output()
        .unwrap()
        .status
        .success());
    let out = dir.path().join("out");
    invoke(
        exe(&root, "export")
            .args(["--collection", cid, "--out"])
            .arg(&out),
    );
    let next = dir.path().join("new");
    init(&next).unwrap();
    invoke(&mut import(&next, &out.join("manifest.json"), &out));
    for folder in [root, next] {
        let c = open(&folder).unwrap();
        let encoding: String = c.query_row("PRAGMA encoding", [], |r| r.get(0)).unwrap();
        assert_eq!(encoding, "UTF-8");
        let s = &source.sources[0];
        let actual=c.query_row("SELECT c.body,c.author_name,c.time_raw,c.created_at,c.created_nanos,p.external_id,p.created_nanos,p.time_offset_min FROM comments c JOIN comments p ON c.parent_id=p.id WHERE c.external_id='r'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,String>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?))).unwrap();
        assert_eq!(actual.0.as_bytes(), s.comments[0].body.as_bytes());
        assert_eq!(actual.1, "外婆👵🏽");
        assert_eq!(actual.2, "1735660800123");
        assert_eq!(actual.3, 1735660800);
        assert_eq!(actual.4, 123000000);
        assert_eq!(actual.5, s.comments[1].id);
        assert_eq!(actual.6, 999999999);
        assert_eq!(actual.7, 480);
        let t:String=c.query_row("SELECT text FROM records WHERE recorded_at IS NULL AND date_precision='day' AND date_raw='20241231'",[],|r|r.get(0)).unwrap();
        assert_eq!(t, s.records[0].text);
        let meta:String=c.query_row("SELECT m.metadata FROM comments m JOIN assets a ON a.id=m.attachment_id WHERE a.kind='audio' AND m.created_at IS NULL",[],|r|r.get(0)).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&meta).unwrap(),
            s.comments[2].metadata
        );
        let mut q=c.prepare("SELECT a.sha256,a.collection_id FROM record_assets ra JOIN assets a ON a.id=ra.asset_id JOIN collections c ON c.id=a.collection_id WHERE c.source='qbb' ORDER BY ra.position").unwrap();
        let paths = q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(paths.len(), 3);
        for ((sha, col), a) in paths.into_iter().zip(&s.assets) {
            assert_eq!(
                fs::read(object_path(&folder, &col, &sha).unwrap()).unwrap(),
                fs::read(input.join(&a.path)).unwrap()
            );
        }
    }
}

#[test]
fn rejected_batch_resumes_after_bad_file_and_cannot_publish_damage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("nas");
    init(&root).unwrap();
    let mut source = fixture();
    source.sources.truncate(1);
    let path = dir.path().join("m.json");
    let input = app().join("native/media");
    let hash = source.sources[0].assets[2].sha256.clone();
    source.sources[0].assets[2].sha256 = "a".repeat(64);
    save(&path, &source);
    assert!(!import(&root, &path, &input)
        .output()
        .unwrap()
        .status
        .success());
    let c = open(&root).unwrap();
    assert_eq!(
        c.query_row("SELECT count(*) FROM assets", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    source.sources[0].assets[2].sha256 = hash;
    save(&path, &source);
    let result = results(&mut import(&root, &path, &input));
    assert_eq!(result[0]["objects_copied"], 1);
    let cid = result[0]["collection"].as_str().unwrap();
    source.sources[0].comments[0].body = "不应覆盖".into();
    save(&path, &source);
    assert!(!import(&root, &path, &input)
        .output()
        .unwrap()
        .status
        .success());
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM comments WHERE body='不应覆盖'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    fs::write(
        object_path(&root, cid, &source.sources[0].assets[0].sha256).unwrap(),
        b"broken",
    )
    .unwrap();
    assert!(!exe(&root, "audit")
        .args(["--collection", cid])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!exe(&root, "publish")
        .args(["--collection", cid, "--accept-incomplete"])
        .output()
        .unwrap()
        .status
        .success());
    fs::write(root.join("media/.family-volume"), b"wrong").unwrap();
    assert!(open(&root).is_err());
    assert!(init(&root).is_err());
}

#[test]
fn different_thread_cycle_and_missing_parent_never_create_history() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("nas");
    init(&root).unwrap();
    let path = dir.path().join("m.json");
    let input = app().join("native/media");
    for parent in ["p", "missing", "r"] {
        let mut source = fixture();
        source.sources[0].comments[0].parent_id = Some(parent.into());
        save(&path, &source);
        assert!(!import(&root, &path, &input)
            .output()
            .unwrap()
            .status
            .success());
        let c = open(&root).unwrap();
        assert_eq!(
            c.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
