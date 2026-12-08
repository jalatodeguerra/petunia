mod common;
use common::*;
use petunia_core::doc::*;
use petunia_format::*;

fn only_file(dir: &std::path::Path, sub: &str) -> std::path::PathBuf {
    std::fs::read_dir(dir.join(sub))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}

fn names(dir: &std::path::Path, sub: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join(sub))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

#[test]
fn rename_merge_duplicate_keeps_both_files_and_save_refuses_until_resolved() {
    let td = TempDir::new("sv_dup");
    save_fixture(&fixture_doc(), td.path());
    let orig = only_file(td.path(), "skeletons");
    let text = std::fs::read_to_string(&orig).unwrap();
    let edited = text.replace("Hero Éclair", "Edited");
    assert_ne!(text, edited);
    let other = td.path().join("skeletons/aaa_renamed-1a2b3c4d.ron");
    std::fs::write(&other, &edited).unwrap();

    let l = load_project(td.path()).unwrap();
    assert!(l.report.has_kind(LoadIssueKind::DuplicateId));
    assert!(save_project(&l.doc, td.path()).is_err());
    assert!(l.save(td.path()).is_err());
    assert_eq!(names(td.path(), "skeletons").len(), 2);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), edited);

    // Resolve: set the loaded-first file aside; nothing is deleted.
    let kept = discard_duplicate_file(td.path(), "skeletons/aaa_renamed-1a2b3c4d.ron").unwrap();
    assert!(td.path().join(&kept).is_file());
    let l = load_project(td.path()).unwrap();
    assert!(!l.report.has_kind(LoadIssueKind::DuplicateId));
    save_project(&l.doc, td.path()).unwrap();
    assert!(td.path().join(&kept).is_file());
    assert_eq!(names(td.path(), "skeletons").len(), 2);
    // A non-duplicate cannot be discarded.
    assert!(discard_duplicate_file(td.path(), "skeletons/../project.ron").is_err());
}

#[test]
fn conflict_marker_project_ron_is_not_overwritten() {
    let td = TempDir::new("sv_conflict");
    save_fixture(&fixture_doc(), td.path());
    let p = td.path().join("project.ron");
    let bad = format!(
        "<<<<<<< HEAD\n{}\n=======\nx\n>>>>>>> b\n",
        std::fs::read_to_string(&p).unwrap()
    );
    std::fs::write(&p, &bad).unwrap();
    let l = load_project(td.path()).unwrap();
    assert!(l.report.read_only.is_some());
    assert!(l.save(td.path()).is_err());
    assert!(save_project(&l.doc, td.path()).is_err());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), bad);
}

#[test]
fn newer_schema_entity_file_is_not_rewritten_or_deleted() {
    let td = TempDir::new("sv_newer");
    let doc = fixture_doc();
    save_fixture(&doc, td.path());
    let f = only_file(td.path(), "skeletons");
    let text = std::fs::read_to_string(&f).unwrap();
    let newer = text.replacen("schema_version: 2", "schema_version: 99", 1);
    assert_ne!(text, newer);
    std::fs::write(&f, &newer).unwrap();
    let l = load_project(td.path()).unwrap();
    assert!(l.report.has_kind(LoadIssueKind::NewerSchema));
    assert!(l.save(td.path()).is_err());
    assert!(save_project(&l.doc, td.path()).is_err());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), newer);
    // Saving an empty doc must not delete it either (it still parses best-effort).
    let empty = Document::new(ProjectSettings::default());
    let _ = save_project(&empty, td.path());
    assert!(f.is_file());
}

#[test]
fn unparseable_entity_file_is_never_deleted() {
    let td = TempDir::new("sv_bad");
    save_fixture(&fixture_doc(), td.path());
    let junk = td.path().join("clips/junk.ron");
    std::fs::write(&junk, "<<<<<<< nope").unwrap();
    let l = load_project(td.path()).unwrap();
    save_project(&l.doc, td.path()).unwrap();
    assert!(junk.is_file());
}

#[test]
fn fresh_project_save_works_and_rename_removes_old_file() {
    let td = TempDir::new("sv_fresh");
    let doc = fixture_doc();
    let rep = save_project(&doc, td.path()).unwrap();
    assert!(!rep.written.is_empty());
    let mut l = load_project(td.path()).unwrap();
    assert!(l.report.read_only.is_none());
    for sk in l.doc.skeletons.values_mut() {
        sk.name = "Renamed".into();
    }
    let rep = l.save(td.path()).unwrap();
    assert_eq!(rep.removed.len(), 1);
    assert_eq!(names(td.path(), "skeletons").len(), 1);
    let again = load_project(td.path()).unwrap();
    assert!(!again.report.has_kind(LoadIssueKind::DuplicateId));
}
