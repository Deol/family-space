//! 行为测试：只用 crate 内的公开样例与临时目录，不接触用户个人资料。

use family_core::Manifest;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn media() -> PathBuf {
    fixture("media")
}

fn codes(manifest: &Manifest) -> BTreeSet<String> {
    manifest.sources[0]
        .gaps
        .iter()
        .map(|g| g.code.clone())
        .collect()
}

fn has_gap(manifest: &Manifest, code: &str, key_part: &str) -> bool {
    manifest.sources[0]
        .gaps
        .iter()
        .any(|g| g.code == code && g.key.contains(key_part))
}

fn by_id<T, F>(items: &[T], id: F) -> BTreeMap<String, &T>
where
    F: Fn(&T) -> String,
{
    items.iter().map(|v| (id(v), v)).collect()
}

fn roundtrip(manifest: &Manifest) {
    let text = serde_json::to_string_pretty(manifest).unwrap();
    let decoded: family_core::Manifest = serde_json::from_str(&text).unwrap();
    assert_eq!(decoded.version, 1);
    assert_eq!(decoded.sources.len(), 1);
    assert_eq!(decoded.sources[0].source, "qbb");
}

#[test]
fn media_only_scan_is_honest_about_what_it_cannot_know() {
    let manifest = family_qbb::prepare(&media(), "sample-one", None).unwrap();
    roundtrip(&manifest);
    let source = &manifest.sources[0];
    assert_eq!(source.instance, "sample-one");
    assert_eq!(source.assets.len(), 4);
    assert_eq!(source.skipped, 1);
    assert!(source.records.is_empty());
    assert!(source.comments.is_empty());
    assert_eq!(source.expected.assets, None);
    assert_eq!(source.expected.records, None);
    assert_eq!(source.expected.comments, None);
    assert!(source.assets.iter().all(|a| a.id.starts_with("local-")));
    assert_eq!(
        source
            .assets
            .iter()
            .map(|a| a.id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        4
    );
    assert_eq!(
        source.assets.iter().filter(|a| a.kind == "video").count(),
        1
    );
    assert_eq!(
        source.assets.iter().filter(|a| a.kind == "audio").count(),
        1
    );
    assert_eq!(
        source
            .assets
            .iter()
            .filter(|a| a.day_hint.as_deref() == Some("2024-02-29"))
            .count(),
        3
    );
    assert_eq!(
        source
            .assets
            .iter()
            .filter(|a| a.day_hint.as_deref() == Some("2024-03-01"))
            .count(),
        1
    );
    assert!(source.assets.iter().any(|a| a.path.ends_with(".MOV")));
    let photo = source
        .assets
        .iter()
        .find(|a| a.path.ends_with("小宝/2024-02/2024-02-29-000001.jpg"))
        .unwrap();
    assert_eq!(photo.bytes, 7);
    assert_eq!(
        photo.sha256,
        "0b25c99eeaffc9bffd69ad6b668d291acc0cef7268cbe5281774da53fd6c2eda"
    );
    assert_eq!(photo.metadata["id_basis"], "relative_path");
    assert_eq!(photo.metadata["extension_original"], "jpg");
    assert_eq!(photo.captured_at, None);
    let codes = codes(&manifest);
    for expected in [
        "metadata_absent",
        "expected_unknown",
        "provisional_asset_id",
        "unclassified_file",
        "unclassified_files",
        "filename_date_hint",
    ] {
        assert!(codes.contains(expected), "缺少缺口 {expected}");
    }
    assert!(!codes.contains("count_mismatch"));
    let text = serde_json::to_string(&manifest).unwrap();
    assert!(!text.contains("/Users/"));
}

#[test]
fn same_day_same_tail_and_invalid_dates_are_never_identity_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (folder, body) in [("a", b"A"), ("b", b"B")] {
        let month = root.join(folder).join("2024-02");
        fs::create_dir_all(&month).unwrap();
        fs::write(month.join("2024-02-29-000001.jpg"), body).unwrap();
    }
    let bad = root.join("c").join("2025-02");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("2025-02-29-000001.mov"), b"C").unwrap();
    let manifest = family_qbb::prepare(root, "collision", None).unwrap();
    let source = &manifest.sources[0];
    assert_eq!(source.assets.len(), 3);
    assert_eq!(
        source
            .assets
            .iter()
            .map(|a| a.sha256.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        3
    );
    assert_eq!(
        source
            .assets
            .iter()
            .filter(|a| a.day_hint.is_some())
            .count(),
        2
    );
    let bad_asset = source
        .assets
        .iter()
        .find(|a| a.path.contains("2025-02"))
        .unwrap();
    assert_eq!(bad_asset.day_hint, None);
    assert!(source.records.is_empty() && source.comments.is_empty());
}

#[test]
fn rejects_symlinks_empty_media_and_escaping_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside.jpg");
    fs::write(&outside, b"outside").unwrap();

    let empty_root = tmp.path().join("empty-root");
    fs::create_dir_all(&empty_root).unwrap();
    fs::write(empty_root.join("empty.jpg"), b"").unwrap();
    let err = family_qbb::prepare(&empty_root, "x", None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("空"), "{err}");

    let link_root = tmp.path().join("link-root");
    fs::create_dir_all(&link_root).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, link_root.join("alias.jpg")).unwrap();
        let err = family_qbb::prepare(&link_root, "x", None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("符号链接"), "{err}");
    }

    let meta = tmp.path().join("meta");
    fs::create_dir_all(&meta).unwrap();
    fs::write(meta.join("assets.csv"), "id,path\nfile-1,../outside.jpg\n").unwrap();
    let err = family_qbb::prepare(&media(), "x", Some(&meta))
        .unwrap_err()
        .to_string();
    assert!(err.contains("路径"), "{err}");

    #[cfg(unix)]
    {
        let alias = tmp.path().join("metadata-alias");
        std::os::unix::fs::symlink(&meta, &alias).unwrap();
        let err = family_qbb::prepare(&media(), "x", Some(&alias))
            .unwrap_err()
            .to_string();
        assert!(err.contains("符号链接"), "{err}");
    }

    assert!(family_qbb::prepare(&media(), "", None).is_err());
    assert!(family_qbb::prepare(&media(), "a/b", None).is_err());
}

#[test]
fn standardized_json_with_explicit_object_mapping() {
    let manifest =
        family_qbb::prepare(&media(), "sample-one", Some(&fixture("json/export.json"))).unwrap();
    roundtrip(&manifest);
    let source = &manifest.sources[0];
    assert_eq!(source.expected.assets, Some(4));
    assert_eq!(source.expected.records, Some(1));
    assert_eq!(source.expected.comments, Some(3));
    assert_eq!(source.assets.len(), 4);
    assert!(source.assets.iter().all(|a| !a.id.starts_with("local-")));
    let mapped = source
        .assets
        .iter()
        .find(|a| a.id == "file-90071992547409931")
        .unwrap();
    assert_eq!(mapped.metadata["id_basis"], "explicit");
    assert_eq!(mapped.metadata["item_ids"][0], "item-001");
    assert_eq!(mapped.author_name.as_deref(), Some("妈妈"));
    assert_eq!(
        mapped.captured_at.as_deref(),
        Some("2024-02-29T10:00:00+08:00")
    );

    let records = by_id(&source.records, |r| r.id.clone());
    assert_eq!(records.len(), 1);
    let record = records["123456789012345678901234567890"];
    assert_eq!(
        record.assets,
        vec![
            "file-90071992547409931".to_string(),
            "file-90071992547409932".to_string(),
            "file-90071992547409933".to_string()
        ]
    );
    assert_eq!(record.published_at.as_deref(), Some("1719835200000"));
    assert_eq!(
        record.metadata["time"]["published_at"]["unit"],
        "unix_ms_assumed"
    );
    assert_eq!(
        record.metadata["time"]["published_at"]["unix_s"],
        "1719835200"
    );
    assert_eq!(record.metadata["time"]["published_at"]["remainder_ms"], 0);
    assert_eq!(record.metadata["time"]["updated_at"]["timezone"], "unknown");
    assert_eq!(record.text, "周末小记 🧡");
    assert_eq!(record.metadata["reactions"][0]["emoji"], "❤️");

    let comments = by_id(&source.comments, |c| c.id.clone());
    assert_eq!(comments.len(), 3);
    assert_eq!(comments["c-1"].body, "这天真开心 😀");
    assert_eq!(comments["c-2"].parent_id.as_deref(), Some("c-1"));
    assert_eq!(comments["c-2"].target_kind, "record");
    assert_eq!(comments["c-2"].target_id, "123456789012345678901234567890");
    assert_eq!(comments["c-2"].body, "我也记得那天 [微笑]");
    assert_eq!(comments["c-3"].target_kind, "asset");
    assert_eq!(comments["c-3"].target_id, "file-90071992547409931");
    assert_eq!(comments["c-3"].body, "这一片是我切的 👍🏽");
    assert_eq!(comments["c-3"].at_ms, Some(1234));
    assert_eq!(
        comments["c-3"].attachment_id.as_deref(),
        Some("file-90071992547409934")
    );
    assert_eq!(comments["c-3"].metadata["source_attachment_id"], "att-1");
    assert_eq!(comments["c-3"].metadata["attachments"][0]["id"], "att-1");
    assert_eq!(comments["c-3"].metadata["attachments"][0]["kind"], "voice");

    let codes = codes(&manifest);
    for expected in [
        "unknown_json_field",
        "emoji_shortcode",
        "timestamp_unit_assumed",
        "timezone_unknown",
        "date_only",
        "reaction_not_native",
        "author_roster_not_native",
        "author_role_not_native",
        "filename_date_hint",
    ] {
        assert!(codes.contains(expected), "缺少缺口 {expected}");
    }
    assert!(!codes.contains("provisional_asset_id"));
    assert!(!codes.contains("count_mismatch"));
    assert!(has_gap(&manifest, "unknown_json_field", "downloadUrl"));
    let text = serde_json::to_string(&manifest).unwrap();
    assert!(!text.contains("Signature"));
    assert!(!text.contains("do-not-copy"));
    assert!(text.contains("file-90071992547409931"));
}

#[test]
fn common_actid_json_preserves_huge_ids_and_requires_path_evidence() {
    let manifest =
        family_qbb::prepare(&media(), "act", Some(&fixture("json/act-history.json"))).unwrap();
    roundtrip(&manifest);
    let source = &manifest.sources[0];
    let records = by_id(&source.records, |r| r.id.clone());
    assert_eq!(records.len(), 2);
    let first = records["123456789012345678901234567890"];
    assert_eq!(first.text, "带日期的记录 👶");
    assert_eq!(first.date.as_deref(), Some("1719835200000"));
    assert_eq!(first.published_at, None);
    assert_eq!(first.metadata["time_source"], "actiTime");
    assert_eq!(first.assets.len(), 2);
    assert!(first.assets.iter().all(|id| id.starts_with("local-")));
    let assets = by_id(&source.assets, |a| a.id.clone());
    assert!(assets[&first.assets[0]]
        .path
        .ends_with("小宝/2024-02/2024-02-29-000001.jpg"));
    assert_eq!(assets[&first.assets[0]].metadata["item_ids"][0], "item-001");
    let second = records["0000000000000000000000000000000001"];
    assert_eq!(second.published_at, None);
    assert_eq!(second.updated_at.as_deref(), Some("1719835200"));
    assert_eq!(second.metadata["time_source"], "updateTime");
    assert!(second.assets.is_empty());
    let text = serde_json::to_string(&manifest).unwrap();
    assert!(text.contains("123456789012345678901234567890"));
    assert!(!text.contains("1.2345678901234568e+29"));
    assert!(!text.contains("e+29"));
    let codes = codes(&manifest);
    for expected in [
        "item_without_path",
        "unknown_json_field",
        "time_fallback",
        "timestamp_unit_assumed",
        "provisional_asset_id",
        "expected_unknown",
    ] {
        assert!(codes.contains(expected), "缺少缺口 {expected}");
    }
    assert!(has_gap(&manifest, "unknown_json_field", "tail"));
    assert!(has_gap(
        &manifest,
        "time_fallback",
        "0000000000000000000000000000000001"
    ));
}

#[test]
fn standardized_csv_directory_covers_relations_and_denominators() {
    let manifest = family_qbb::prepare(&media(), "csv", Some(&fixture("csv"))).unwrap();
    roundtrip(&manifest);
    let source = &manifest.sources[0];
    assert_eq!(source.assets.len(), 4);
    assert!(source.assets.iter().all(|a| !a.id.starts_with("local-")));
    let records = by_id(&source.records, |r| r.id.clone());
    let record = records["rec-csv-1"];
    assert_eq!(record.text, "周末小记 🧡");
    assert_eq!(record.assets.len(), 3);
    assert_eq!(record.assets[0], "file-90071992547409931");
    let comments = by_id(&source.comments, |c| c.id.clone());
    assert_eq!(comments.len(), 3);
    assert_eq!(comments["c-csv-3"].parent_id.as_deref(), Some("c-csv-1"));
    assert_eq!(comments["c-csv-2"].body, "这一片是我切的 👍🏽");
    assert_eq!(comments["c-csv-2"].at_ms, Some(1234));
    assert_eq!(
        comments["c-csv-2"].attachment_id.as_deref(),
        Some("file-90071992547409934")
    );
    assert_eq!(
        comments["c-csv-2"].metadata["attachments"][0]["path"],
        "亲宝宝/小宝/2024-03/2024-03-01-ABC123.m4a"
    );
    assert_eq!(comments["c-csv-1"].author_id, "u-0001");
    assert_eq!(comments["c-csv-3"].author_id, "u-0002");
    assert_eq!(record.metadata["reactions"][0]["emoji"], "❤️");
    let asset = source
        .assets
        .iter()
        .find(|a| a.id == "file-90071992547409931")
        .unwrap();
    assert_eq!(asset.metadata["reactions"][0]["emoji"], "👍");
    assert_eq!(asset.metadata["quality"], "platform_export");
    assert_eq!(source.expected.assets, Some(4));
    assert_eq!(source.expected.records, Some(1));
    assert_eq!(source.expected.comments, Some(2));
    assert!(has_gap(&manifest, "count_mismatch", "comments"));
    assert!(has_gap(&manifest, "unknown_csv_column", "authors:remark"));
    assert!(has_gap(&manifest, "unknown_metadata_file", "misc.csv"));
    assert!(has_gap(&manifest, "ambiguous_author_name", "妈妈"));
    let codes = codes(&manifest);
    for expected in [
        "emoji_shortcode",
        "timestamp_unit_assumed",
        "timezone_unknown",
        "date_only",
        "reaction_not_native",
        "author_roster_not_native",
        "author_role_not_native",
    ] {
        assert!(codes.contains(expected), "缺少缺口 {expected}");
    }
    assert!(!codes.contains("provisional_asset_id"));
    assert!(!codes.contains("metadata_absent"));
}

#[test]
fn huge_numeric_ids_never_go_through_f64() {
    let tmp = tempfile::tempdir().unwrap();
    let meta = tmp.path().join("huge.json");
    fs::write(
        &meta,
        r#"{"format":"family-qbb/1",
        "assets":[{"id":123456789012345678901234567890,"path":"亲宝宝/小宝/2024-02/2024-02-29-000001.jpg"}],
        "records":[{"id":99999999999999999999999999,"assets":["123456789012345678901234567890"]}],
        "comments":[{"id":8888888888888888888888888888,"target_kind":"asset","target_id":123456789012345678901234567890,"author_id":7777777777777777777777777,"body":"👍"}]}"#,
    )
    .unwrap();
    let manifest = family_qbb::prepare(&media(), "huge", Some(&meta)).unwrap();
    let source = &manifest.sources[0];
    let mapped = source
        .assets
        .iter()
        .find(|a| a.path.ends_with("小宝/2024-02/2024-02-29-000001.jpg"))
        .unwrap();
    assert_eq!(mapped.id, "123456789012345678901234567890");
    assert_eq!(source.records[0].id, "99999999999999999999999999");
    assert_eq!(source.comments[0].id, "8888888888888888888888888888");
    assert_eq!(
        source.comments[0].target_id,
        "123456789012345678901234567890"
    );
    assert_eq!(source.comments[0].author_id, "7777777777777777777777777");
    let text = serde_json::to_string(&manifest).unwrap();
    assert!(text.contains("123456789012345678901234567890"));
    assert!(text.contains("99999999999999999999999999"));
    assert!(text.contains("8888888888888888888888888888"));
    assert!(!text.contains("e+"));
    assert!(!text.contains(".0"));
}

#[test]
fn credentials_and_signed_urls_are_redacted_with_gaps() {
    let manifest =
        family_qbb::prepare(&media(), "sec", Some(&fixture("json/sensitive.json"))).unwrap();
    let text = serde_json::to_string(&manifest).unwrap();
    for secret in [
        "SECRET123",
        "ABCDEFG",
        "SECRETTOKEN",
        "ZZZ",
        "Signature=abcdef",
        "X-Amz-Signature",
    ] {
        assert!(!text.contains(secret), "清单泄露了 {secret}");
    }
    assert!(text.contains("[redacted]"));
    assert!(text.contains("😀"));
    assert!(has_gap(&manifest, "sensitive_value_redacted", ""));
    assert!(has_gap(&manifest, "unknown_json_field", "downloadUrl"));
}

#[test]
fn unknown_or_unprocessable_data_is_explicit() {
    let tmp = tempfile::tempdir().unwrap();
    let doc = |name: &str, body: &str| {
        let path = tmp.path().join(name);
        fs::write(&path, body).unwrap();
        path
    };
    let err = family_qbb::prepare(
        &media(),
        "x",
        Some(&doc("unknown.json", r#"{"something": 1}"#)),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("顶层结构"), "{err}");

    let err = family_qbb::prepare(
        &media(),
        "x",
        Some(&doc("format.json", r#"{"format":"other/9","records":[]}"#)),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("format"), "{err}");

    let err = family_qbb::prepare(
        &media(),
        "x",
        Some(&doc("ambig.json", r#"{"records":[{"id":"a","ID":"b"}]}"#)),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("大小写歧义"), "{err}");

    let bad_utf8 = tmp.path().join("bad.csv");
    fs::write(&bad_utf8, [0xffu8, 0xfe, b'a']).unwrap();
    let meta_dir = tmp.path().join("dir");
    fs::create_dir_all(&meta_dir).unwrap();
    fs::copy(&bad_utf8, meta_dir.join("records.csv")).unwrap();
    let err = family_qbb::prepare(&media(), "x", Some(&meta_dir))
        .unwrap_err()
        .to_string();
    assert!(err.contains("UTF-8"), "{err}");
    fs::remove_dir_all(&meta_dir).unwrap();

    // 坏摘要必须停止，而不是放行错误映射。
    fs::create_dir_all(&meta_dir).unwrap();
    fs::write(
        meta_dir.join("assets.csv"),
        "id,path,sha256\nfile-1,亲宝宝/小宝/2024-02/2024-02-29-000001.jpg,deadbeef\n",
    )
    .unwrap();
    let err = family_qbb::prepare(&media(), "x", Some(&meta_dir))
        .unwrap_err()
        .to_string();
    assert!(err.contains("sha256"), "{err}");

    // 缺目标、缺父项分别留缺口并排除，不静默改成顶层。
    let orphan = doc(
        "orphan.json",
        r#"{"records":[{"id":"r1"}],"comments":[
        {"id":"c1","target_kind":"record","target_id":"missing","author_id":"u","body":"x"},
        {"id":"c2","target_kind":"record","target_id":"r1","parent_id":"nope","author_id":"u","body":"y"},
        {"id":"c3","target_kind":"record","target_id":"r1","author_id":"u","body":"😀"}]}"#,
    );
    let manifest = family_qbb::prepare(&media(), "x", Some(&orphan)).unwrap();
    assert_eq!(manifest.sources[0].comments.len(), 1);
    assert_eq!(manifest.sources[0].comments[0].id, "c3");
    assert!(has_gap(&manifest, "unmatched_comment_target", "c1"));
    assert!(has_gap(&manifest, "missing_parent_comment", "c2"));

    let cycle = doc(
        "cycle.json",
        r#"{"records":[{"id":"r1"}],"comments":[
        {"id":"c1","target_kind":"record","target_id":"r1","parent_id":"c2","author_id":"u","body":"x"},
        {"id":"c2","target_kind":"record","target_id":"r1","parent_id":"c1","author_id":"u","body":"y"}]}"#,
    );
    assert!(family_qbb::prepare(&media(), "x", Some(&cycle)).is_err());

    let cross = doc(
        "cross.json",
        r#"{"records":[{"id":"r1"},{"id":"r2"}],"comments":[
        {"id":"c1","target_kind":"record","target_id":"r1","author_id":"u","body":"x"},
        {"id":"c2","target_kind":"record","target_id":"r2","parent_id":"c1","author_id":"u","body":"y"}]}"#,
    );
    let err = family_qbb::prepare(&media(), "x", Some(&cross))
        .unwrap_err()
        .to_string();
    assert!(err.contains("跨讨论") || err.contains("目标"), "{err}");

    // 缺少作者代号只给该行独有的占位，同名不合并。
    let missing_author = doc(
        "author.json",
        r#"{"records":[{"id":"r1"}],"comments":[
        {"id":"c1","target_kind":"record","target_id":"r1","author_name":"妈妈","body":"a"},
        {"id":"c2","target_kind":"record","target_id":"r1","author_name":"妈妈","body":"b"}]}"#,
    );
    let manifest = family_qbb::prepare(&media(), "x", Some(&missing_author)).unwrap();
    let ids: BTreeSet<_> = manifest.sources[0]
        .comments
        .iter()
        .map(|c| c.author_id.clone())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|id| id.starts_with("unresolved-author-")));
    assert!(has_gap(&manifest, "author_id_missing", "c1"));
}

#[test]
fn hardening_rejects_empty_files_and_sensitive_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("empty.txt"), b"").unwrap();
    let err = family_qbb::prepare(&root, "x", None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("空文件"), "{err}");
    fs::remove_file(root.join("empty.txt")).unwrap();

    fs::write(root.join("x?token=SECRET.jpg"), b"data").unwrap();
    let err = family_qbb::prepare(&root, "x", None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("凭据"), "{err}");
    fs::remove_file(root.join("x?token=SECRET.jpg")).unwrap();

    let meta = tmp.path().join("meta");
    fs::create_dir_all(&meta).unwrap();
    fs::write(meta.join("records.csv"), "").unwrap();
    let err = family_qbb::prepare(&media(), "x", Some(&meta))
        .unwrap_err()
        .to_string();
    assert!(err.contains("空 CSV"), "{err}");
    fs::write(
        meta.join("assets.csv"),
        "id,path\nfile-1,亲宝宝/小宝/2024-02/2024-02-29-000001.jpg\n",
    )
    .unwrap();
    fs::write(meta.join("records.csv"), "id,text\nr1,ok\n").unwrap();
    fs::write(
        meta.join("comments.csv"),
        "id,target_kind,target_id,author_id,body\nfile-1,record,r1,u,ok\n",
    )
    .unwrap();
    let ok = family_qbb::prepare(&media(), "x", Some(&meta)).unwrap();
    assert_eq!(ok.sources[0].comments.len(), 1);
    fs::write(
        meta.join("assets.csv"),
        "id,path\nfile-1,../x?token=SECRET.jpg\n",
    )
    .unwrap();
    let err = family_qbb::prepare(&media(), "x", Some(&meta))
        .unwrap_err()
        .to_string();
    assert!(err.contains("路径") || err.contains("凭据"), "{err}");
}

#[test]
fn unknown_times_and_bad_offsets_are_gaps_not_invented_values() {
    let tmp = tempfile::tempdir().unwrap();
    let doc = tmp.path().join("times.json");
    fs::write(
        &doc,
        r#"{"records":[{"id":"r1","date":"二〇二四年","published_at":""}],
        "comments":[{"id":"c1","target_kind":"record","target_id":"r1","author_id":"u","body":"ok","time_raw":"二〇二四年","at_ms":"nope"}]}"#,
    )
    .unwrap();
    let manifest = family_qbb::prepare(&media(), "x", Some(&doc)).unwrap();
    let source = &manifest.sources[0];
    assert_eq!(source.records[0].date.as_deref(), Some("二〇二四年"));
    assert_eq!(source.records[0].published_at.as_deref(), Some(""));
    assert_eq!(source.comments[0].time_raw.as_deref(), Some("二〇二四年"));
    assert_eq!(source.comments[0].at_ms, None);
    assert!(has_gap(&manifest, "time_precision_unknown", "r1"));
    assert!(has_gap(&manifest, "time_precision_unknown", "c1"));
    assert!(has_gap(&manifest, "at_ms_invalid", "c1"));
}

#[test]
fn repeated_prepare_is_deterministic() {
    let first = family_qbb::prepare(&media(), "csv", Some(&fixture("csv"))).unwrap();
    let second = family_qbb::prepare(&media(), "csv", Some(&fixture("csv"))).unwrap();
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap()
    );
}
