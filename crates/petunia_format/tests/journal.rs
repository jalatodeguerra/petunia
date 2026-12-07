mod common;
use common::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_core::skeleton::*;
use petunia_format::journal::{JOURNAL_FORMAT_VERSION, JournalHeader};
use petunia_format::*;

fn raw() -> LoadOptions {
    LoadOptions { validate: false }
}

fn settings_cmd(name: &str) -> Command {
    Command::SetProjectSettings {
        settings: ProjectSettings {
            name: name.into(),
            ..ProjectSettings::default()
        },
    }
}

fn tiles_cmd() -> Command {
    let mut px = vec![0u8; TileData::BYTES];
    px[5] = 9;
    Command::SetTiles {
        image: ImageId::from_u64(0x1111_2222_3333_4444),
        tiles: vec![
            (TileCoord { x: 1, y: 1 }, Some(TileData(px))),
            (TileCoord { x: 0, y: 0 }, None),
        ],
    }
}

fn saved_project(tag: &str) -> TempDir {
    let td = TempDir::new(tag);
    save_fixture(&fixture_doc(), td.path());
    td
}

fn journal_len(dir: &std::path::Path) -> usize {
    std::fs::read(dir.join(".petunia/journal.log"))
        .unwrap()
        .len()
}

#[test]
fn records_round_trip_including_blobbed_tiles() {
    let td = saved_project("j_rt");
    let mut j = Journal::create(td.path()).unwrap();
    let cmds = [
        (RecordKind::Execute, settings_cmd("a")),
        (RecordKind::Undo, tiles_cmd()),
        (
            RecordKind::Redo,
            Command::Transaction {
                label: "t".into(),
                ops: vec![tiles_cmd(), settings_cmd("b")],
            },
        ),
    ];
    for (k, c) in &cmds {
        j.append(*k, c).unwrap();
    }
    assert_eq!(j.next_seq(), 4);
    // tile bytes live in a blob, not in the log
    assert!(journal_len(td.path()) < TileData::BYTES);
    assert_eq!(
        std::fs::read_dir(td.path().join(".petunia/blobs"))
            .unwrap()
            .count(),
        1
    );
    let r = read_journal(td.path()).unwrap().unwrap();
    assert!(r.dropped_tail.is_none());
    assert_eq!(r.records.len(), 3);
    for (rec, (k, c)) in r.records.iter().zip(&cmds) {
        assert_eq!(rec.kind, *k);
        assert_eq!(&rec.command, c);
    }
    assert_eq!(
        r.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

#[test]
fn torn_last_record_is_dropped() {
    let td = saved_project("j_torn");
    let mut j = Journal::create(td.path()).unwrap();
    j.append(RecordKind::Execute, &settings_cmd("one")).unwrap();
    j.append(RecordKind::Execute, &settings_cmd("two")).unwrap();
    let path = td.path().join(".petunia/journal.log");
    let full = std::fs::read(&path).unwrap();
    // Every possible truncation of the last record drops exactly it.
    let first_end = {
        let r = read_journal(td.path()).unwrap().unwrap();
        assert_eq!(r.records.len(), 2);
        let len1 = u32::from_le_bytes(full[32..36].try_into().unwrap()) as usize;
        32 + 4 + len1 + 8
    };
    for cut in first_end..full.len() {
        std::fs::write(&path, &full[..cut]).unwrap();
        let r = read_journal(td.path()).unwrap().unwrap();
        assert_eq!(r.records.len(), 1, "cut at {cut}");
        assert_eq!(r.records[0].command, settings_cmd("one"));
        assert_eq!(r.dropped_tail.is_some(), cut > first_end);
    }
    // A flipped byte in the last record fails its checksum.
    let mut bad = full.clone();
    let n = bad.len();
    bad[n - 12] ^= 0x55;
    std::fs::write(&path, &bad).unwrap();
    let r = read_journal(td.path()).unwrap().unwrap();
    assert_eq!(r.records.len(), 1);
    assert!(r.dropped_tail.unwrap().contains("checksum"));
}

#[test]
fn empty_journal_recovers_the_saved_document_and_torn_tail_warns() {
    let td = saved_project("j_empty");
    Journal::create(td.path()).unwrap();
    let rec = recover_with(td.path(), raw()).unwrap();
    assert_eq!(rec.replayed, 0);
    assert!(!rec.discarded);
    assert_eq!(rec.doc, fixture_doc());
    // garbage after the header is a torn tail: dropped, warned
    let path = td.path().join(".petunia/journal.log");
    let mut b = std::fs::read(&path).unwrap();
    b.extend_from_slice(&[7, 0, 0]);
    std::fs::write(&path, b).unwrap();
    let rec = recover_with(td.path(), raw()).unwrap();
    assert_eq!(rec.replayed, 0);
    assert!(rec.warnings.iter().any(|w| w.contains("tail")));
}

#[test]
fn hash_mismatch_is_refused() {
    let td = saved_project("j_hash");
    let mut j = Journal::create(td.path()).unwrap();
    j.append(RecordKind::Execute, &settings_cmd("x")).unwrap();
    // change a saved file behind the journal's back
    let p = td.path().join("project.ron");
    let t = std::fs::read_to_string(&p)
        .unwrap()
        .replace("Fixture Hero", "Edited Elsewhere");
    std::fs::write(&p, t).unwrap();
    match recover_with(td.path(), raw()) {
        Err(RecoveryError::HashMismatch { .. }) => {}
        other => panic!("expected HashMismatch, got {other:?}"),
    }
}

#[test]
fn schema_mismatch_is_discarded_with_warning() {
    let td = saved_project("j_schema");
    let hash = hash_project_files(td.path()).unwrap();
    let mut j = Journal::create_with_header(
        td.path(),
        JournalHeader {
            journal_version: JOURNAL_FORMAT_VERSION,
            schema_version: 0,
            base_hash: hash,
        },
    )
    .unwrap();
    j.append(RecordKind::Execute, &settings_cmd("x")).unwrap();
    let rec = recover_with(td.path(), raw()).unwrap();
    assert!(rec.discarded);
    assert_eq!(rec.replayed, 0);
    assert!(rec.warnings.iter().any(|w| w.contains("discarded")));
    assert_eq!(rec.doc, fixture_doc());
    // a wrong base hash AND wrong schema: schema wins (discard, not refuse)
    Journal::create_with_header(
        td.path(),
        JournalHeader {
            journal_version: JOURNAL_FORMAT_VERSION,
            schema_version: 7,
            base_hash: 1,
        },
    )
    .unwrap();
    assert!(recover_with(td.path(), raw()).unwrap().discarded);
}

#[test]
fn no_journal_and_bad_header() {
    let td = saved_project("j_none");
    assert!(matches!(
        recover_with(td.path(), raw()),
        Err(RecoveryError::NoJournal)
    ));
    std::fs::create_dir_all(td.path().join(".petunia")).unwrap();
    std::fs::write(
        td.path().join(".petunia/journal.log"),
        b"garbage that is long enough to cover a header!!",
    )
    .unwrap();
    assert!(matches!(
        recover_with(td.path(), raw()),
        Err(RecoveryError::BadHeader(_))
    ));
}

#[test]
fn saving_truncates_the_journal() {
    let td = saved_project("j_save");
    let mut j = Journal::create(td.path()).unwrap();
    j.append(RecordKind::Execute, &tiles_cmd()).unwrap();
    assert!(td.path().join(".petunia/blobs").exists());
    let report = save_project(&fixture_doc(), td.path()).unwrap();
    assert!(!td.path().join(".petunia/journal.log").exists());
    assert!(!td.path().join(".petunia/blobs").exists());
    j.reset().unwrap();
    assert_eq!(j.header().base_hash, report.project_hash);
    assert_eq!(j.next_seq(), 1);
    assert!(read_journal(td.path()).unwrap().unwrap().records.is_empty());
}

#[test]
fn missing_blob_drops_the_record() {
    let td = saved_project("j_blob");
    let mut j = Journal::create(td.path()).unwrap();
    j.append(RecordKind::Execute, &settings_cmd("ok")).unwrap();
    j.append(RecordKind::Execute, &tiles_cmd()).unwrap();
    std::fs::remove_dir_all(td.path().join(".petunia/blobs")).unwrap();
    let r = read_journal(td.path()).unwrap().unwrap();
    assert_eq!(r.records.len(), 1);
    assert!(r.dropped_tail.unwrap().contains("blob"));
}

#[test]
#[ignore = "needs Document::apply"]
fn replay_of_execute_undo_redo_equals_live_state() {
    let td = TempDir::new("j_replay");
    let mut doc = fixture_doc();
    save_fixture(&doc, td.path());
    let mut j = Journal::create(td.path()).unwrap();
    let sk = *doc.skeletons.keys().next().unwrap();
    let root = doc.skeletons[&sk].root_bone;
    let new_bone = BoneId::from_u64(0xb0b0);
    let add = Command::AddBone {
        skeleton: sk,
        id: new_bone,
        bone: Bone::new_2d("extra", Some(root), Transform2D::from_xy(3.0, 4.0), 2.0),
    };
    let a = doc.apply(add.clone()).unwrap();
    j.append(RecordKind::Execute, &add).unwrap();
    let rename = Command::RenameBone {
        skeleton: sk,
        bone: new_bone,
        name: "renamed".into(),
    };
    let b = doc.apply(rename.clone()).unwrap();
    j.append(RecordKind::Execute, &rename).unwrap();
    // undo the rename, then redo it
    doc.apply(b.inverse.clone()).unwrap();
    j.append(RecordKind::Undo, &b.inverse).unwrap();
    doc.apply(rename.clone()).unwrap();
    j.append(RecordKind::Redo, &rename).unwrap();
    let img = *doc.images.keys().next().unwrap();
    let t = Command::SetTiles {
        image: img,
        tiles: vec![(TileCoord { x: 5, y: 5 }, Some(TileData::transparent()))],
    };
    doc.apply(t.clone()).unwrap();
    j.append(RecordKind::Execute, &t).unwrap();
    let _ = a;
    let rec = recover_with(td.path(), raw()).unwrap();
    assert_eq!(rec.replayed, 5);
    assert_eq!(rec.last_seq, Some(5));
    assert_eq!(rec.doc, doc);
}
