mod common;
use common::*;
use petunia_format::*;
use std::path::Path;

#[test]
fn tuple_and_enum_map_keys_round_trip_in_ron() {
    // (SlotId, AttachmentId) and TrackTarget keys are in the fixture; the
    // round trip below only passes if ron handles both.
    let doc = fixture_doc();
    let td = TempDir::new("keys");
    save_fixture(&doc, td.path());
    let loaded = load_project_raw(td.path()).unwrap();
    assert!(
        loaded.report.issues.is_empty(),
        "{:?}",
        loaded.report.issues
    );
    let (a, b) = (&doc.skeletons, &loaded.doc.skeletons);
    assert_eq!(a.len(), b.len());
    for (id, sk) in a {
        assert_eq!(sk.skins, b[id].skins, "tuple-keyed skin maps");
    }
    assert_eq!(doc.clips.len(), loaded.doc.clips.len());
}

#[test]
fn save_load_save_is_byte_identical_and_lossless() {
    let doc = fixture_doc();
    let d1 = TempDir::new("a");
    let d2 = TempDir::new("b");
    save_fixture(&doc, d1.path());
    let loaded = load_project_raw(d1.path()).unwrap();
    assert!(
        loaded.report.issues.is_empty(),
        "{:?}",
        loaded.report.issues
    );
    assert!(loaded.report.read_only.is_none());
    write_fixture_asset(d2.path());
    save_project(&loaded.doc, d2.path()).unwrap();
    let (s1, s2) = (snapshot(d1.path()), snapshot(d2.path()));
    assert_eq!(s1.keys().collect::<Vec<_>>(), s2.keys().collect::<Vec<_>>());
    for (k, v) in &s1 {
        assert_eq!(v, &s2[k], "{k} differs");
    }
    // layout
    let names: Vec<&str> = s1.keys().map(String::as_str).collect();
    assert!(names.contains(&"project.ron"));
    assert!(
        names.contains(&"skeletons/hero__clair-1a2b3c4d.ron"),
        "{names:?}"
    );
    assert!(names.contains(&"clips/idle_walk-7f3a9c12.ron"), "{names:?}");
    assert!(names.contains(&"clips/unnamed-7f3a9c12.ron"), "{names:?}");
    assert!(
        names.contains(&"assets/images/arm/1111222233334444.png"),
        "{names:?}"
    );
    // trailing newline, no negative zeros, strings untouched
    for (k, v) in s1.iter().filter(|(k, _)| k.ends_with(".ron")) {
        let t = String::from_utf8(v.clone()).unwrap();
        assert!(t.ends_with("}\n") || t.ends_with(")\n"), "{k}");
        assert!(!t.ends_with("\n\n"));
        assert!(
            !t.contains("-0.0,") && !t.contains("-0.0)"),
            "{k} has negative zero"
        );
    }
    let clip = String::from_utf8(s1["clips/idle_walk-7f3a9c12.ron"].clone()).unwrap();
    assert!(
        clip.contains("a \\\"q\\\" -0.0\\nz"),
        "string content must survive: {clip}"
    );
    // pixel data survives
    assert_eq!(loaded.doc.images, doc.images);
    assert_eq!(loaded.doc.skeletons, doc.skeletons);
    assert_eq!(loaded.doc.clips, doc.clips);
}

#[test]
fn negative_zero_canonicalisation_skips_strings() {
    use petunia_format::ron_io::canonicalize_negative_zero as c;
    assert_eq!(
        c("(a: -0.0, b: \"-0.0\", c: -0.05, d: [-0.0])"),
        "(a: 0.0, b: \"-0.0\", c: -0.05, d: [0.0])"
    );
    assert_eq!(c(r#""esc \" -0.0" -0.0"#), r#""esc \" -0.0" 0.0"#);
    assert_eq!(c("x-0.0 -0.0e1 1-0.0"), "x-0.0 -0.0e1 1-0.0");
}

#[test]
fn stale_files_removed_and_unchanged_files_left_alone() {
    let mut doc = fixture_doc();
    let td = TempDir::new("stale");
    write_fixture_asset(td.path());
    let r1 = save_project(&doc, td.path()).unwrap();
    assert!(r1.written.len() == 5);
    let r2 = save_project(&doc, td.path()).unwrap();
    assert!(r2.written.is_empty() && r2.removed.is_empty());
    assert_eq!(r1.project_hash, r2.project_hash);
    // rename the skeleton: old file must go away
    let id = *doc.skeletons.keys().next().unwrap();
    doc.skeletons.get_mut(&id).unwrap().name = "Renamed".into();
    let r3 = save_project(&doc, td.path()).unwrap();
    assert_eq!(
        r3.removed,
        vec!["skeletons/hero__clair-1a2b3c4d.ron".to_string()]
    );
    assert!(td.path().join("skeletons/renamed-1a2b3c4d.ron").is_file());
    // a damaged file we cannot parse is never deleted
    std::fs::write(td.path().join("clips/broken.ron"), "((((").unwrap();
    save_project(&doc, td.path()).unwrap();
    assert!(td.path().join("clips/broken.ron").is_file());
}

#[test]
fn newer_schema_opens_read_only_and_cannot_be_saved() {
    let doc = fixture_doc();
    let td = TempDir::new("newer");
    save_project(&doc, td.path()).unwrap();
    let p = td.path().join("project.ron");
    let t =
        std::fs::read_to_string(&p)
            .unwrap()
            .replacen("schema_version: 2", "schema_version: 99", 1);
    std::fs::write(&p, t).unwrap();
    let l = load_project_raw(td.path()).unwrap();
    assert!(l.report.read_only.is_some());
    assert!(l.report.has_kind(LoadIssueKind::NewerSchema));
    assert_eq!(l.doc.schema_version, 99);
    assert!(save_project(&l.doc, td.path()).is_err());
}

#[test]
fn damaged_project_ron_opens_with_defaults_read_only() {
    let td = TempDir::new("noproj");
    std::fs::create_dir_all(td.path().join("skeletons")).unwrap();
    let l = load_project_raw(td.path()).unwrap();
    assert!(l.report.read_only.is_some());
    assert!(l.report.has_kind(LoadIssueKind::Io));
    assert!(load_project_raw(Path::new("/definitely/not/here")).is_err());
}

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hero_project");

/// Run with `PETUNIA_REGEN_FIXTURE=1` to rewrite the committed fixture.
#[test]
fn committed_fixture_reproduces_byte_for_byte() {
    let dir = Path::new(FIXTURE_DIR);
    if std::env::var_os("PETUNIA_REGEN_FIXTURE").is_some() {
        let _ = std::fs::remove_dir_all(dir);
        save_fixture(&fixture_doc(), dir);
    }
    let loaded = load_project_raw(dir).unwrap();
    assert!(
        loaded.report.issues.is_empty(),
        "{:?}",
        loaded.report.issues
    );
    let out = TempDir::new("fixture_out");
    write_fixture_asset(out.path());
    save_project(&loaded.doc, out.path()).unwrap();
    let (a, b) = (snapshot(dir), snapshot(out.path()));
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    for (k, v) in &a {
        assert_eq!(v, &b[k], "{k} differs from committed fixture");
    }
    // and the code-built document still serialises to the committed bytes
    let out2 = TempDir::new("fixture_out2");
    save_fixture(&fixture_doc(), out2.path());
    assert_eq!(a, snapshot(out2.path()));
}
