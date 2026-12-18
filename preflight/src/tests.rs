use super::*;

fn sample() -> Manifest {
    serde_json::from_str(include_str!("../examples/two-sources.json")).unwrap()
}

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../native/media"))
}

#[test]
fn replay_keeps_sources_separate_and_does_not_invent_coverage() {
    let r = verify(root(), &sample()).unwrap();
    assert_eq!(r["staged"], 10);
    assert_eq!(r["replay_added"], 0);
    assert_eq!(r["published"], 0);
    assert_eq!(r["sources"][0]["comments"][1], "unknown");
    assert_eq!(r["sources"][0]["unknown_comment_time"], 1);
    assert_eq!(r["sources"][1]["comments"][1], "count_match");
    let mut doc = sample();
    doc.sources[0].expected.comments = Some(12);
    assert_eq!(
        verify(root(), &doc).unwrap()["sources"][0]["comments"][1],
        "count_mismatch"
    );
}

#[test]
fn replies_may_arrive_before_parents_but_cannot_loop_or_cross_threads() {
    for parent in ["missing", "r", "p"] {
        let mut doc = sample();
        doc.sources[0].comments[0].parent_id = Some(parent.to_string());
        assert!(verify(root(), &doc).is_err());
    }
    let mut doc = sample();
    doc.sources[0].comments[1].parent_id = Some("r".into());
    assert!(verify(root(), &doc).is_err());
    let mut doc = sample();
    doc.sources[1].records[0].assets.push("002".into());
    assert!(verify(root(), &doc).is_err());
}

#[test]
fn a_bad_digest_aborts_the_whole_transaction() {
    let mut doc = sample();
    doc.sources[1].assets[0].sha256.clear();
    let mut db = Connection::open_in_memory().unwrap();
    assert!(stage(&mut db, root(), &doc).is_err());
    assert_eq!(stage(&mut db, root(), &sample()).unwrap(), 10);
    let mut doc = sample();
    doc.sources[1].comments[0].body.push('!');
    assert!(stage(&mut db, root(), &doc).is_err());
    assert_eq!(stage(&mut db, root(), &sample()).unwrap(), 0);
}

#[test]
fn filenames_only_supply_hints_and_colliding_tails_stay_separate() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut s = sample().sources.remove(0);
    s.assets.clear();
    for folder in ["a", "b"] {
        let month = dir.join(folder).join("2024-02");
        fs::create_dir_all(&month).unwrap();
        fs::write(month.join("2024-02-29-000001.jpg"), folder).unwrap();
    }
    inventory(dir, dir, &mut s).unwrap();
    assert_eq!(s.assets.len(), 2);
    assert_ne!(s.assets[0].id, s.assets[1].id);
    assert_eq!(s.assets[0].day_hint.as_deref(), Some("2024-02-29"));
    assert_eq!(day_hint(Path::new("2025-02/2025-02-29-000001.mov")), None);
    assert_eq!(day_hint(Path::new("2024-01/2024-02-29-000001.mov")), None);
}

#[test]
fn refuses_paths_outside_the_readonly_root() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(file_in(tmp.path(), Path::new("../outside.jpg")).is_err());
    assert!(file_in(tmp.path(), &root().join("flower.mp4")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root(), tmp.path().join("alias")).unwrap();
        assert!(file_in(tmp.path(), Path::new("alias/flower.mp4")).is_err());
    }
}
