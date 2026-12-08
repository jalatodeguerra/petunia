//! P2 authoring data in RON, and the schema v1 -> v2 migration.
mod common;
use common::*;
use petunia_core::doc::SCHEMA_VERSION;
use petunia_core::skeleton::Attachment;
use petunia_format::*;
use std::path::Path;

const P2_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/p2_project");
const HERO_V1_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/hero_project_v1"
);
const HERO_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hero_project");

#[test]
fn schema_version_is_2() {
    assert_eq!(SCHEMA_VERSION, 2);
    assert_eq!(migrate::CURRENT_SCHEMA_VERSION, 2);
    assert!(migrate::MIGRATIONS.iter().any(|m| m.from == 1));
}

#[test]
fn p2_data_round_trips_through_ron() {
    let doc = p2_doc();
    assert!(
        petunia_core::doc::check_document(&doc).is_empty(),
        "{:?}",
        petunia_core::doc::check_document(&doc)
    );
    let d1 = TempDir::new("p2a");
    let d2 = TempDir::new("p2b");
    write_p2_asset(d1.path());
    save_project(&doc, d1.path()).unwrap();
    let loaded = load_project_raw(d1.path()).unwrap();
    assert!(
        loaded.report.issues.is_empty(),
        "{:?}",
        loaded.report.issues
    );
    assert!(!loaded.report.migrated);
    assert_eq!(loaded.doc, doc, "lossless");
    // save -> load -> save is byte-identical
    write_p2_asset(d2.path());
    save_project(&loaded.doc, d2.path()).unwrap();
    assert_eq!(snapshot(d1.path()), snapshot(d2.path()));
    // The mesh, hitbox, events and clip flag really are in the files.
    let sk = snapshot(d1.path());
    let text = sk
        .iter()
        .find(|(k, _)| k.starts_with("skeletons/"))
        .map(|(_, v)| String::from_utf8(v.clone()).unwrap())
        .unwrap();
    for needle in [
        "Mesh(",
        "Hitbox(",
        "weights:",
        "bind:",
        "clip_to_below: true",
        "events:",
        "footstep",
    ] {
        assert!(text.contains(needle), "{needle} missing from\n{text}");
    }
    let clips: String = sk
        .iter()
        .filter(|(k, _)| k.starts_with("clips/"))
        .map(|(_, v)| String::from_utf8(v.clone()).unwrap())
        .collect();
    assert!(clips.contains("Deform("), "{clips}");
}

/// Run with `PETUNIA_REGEN_FIXTURE=1` to rewrite the committed fixture.
#[test]
fn p2_fixture_reproduces_byte_for_byte() {
    let dir = Path::new(P2_DIR);
    if std::env::var_os("PETUNIA_REGEN_FIXTURE").is_some() {
        let _ = std::fs::remove_dir_all(dir);
        write_p2_asset(dir);
        save_project(&p2_doc(), dir).unwrap();
    }
    let loaded = load_project_raw(dir).unwrap();
    assert!(
        loaded.report.issues.is_empty(),
        "{:?}",
        loaded.report.issues
    );
    assert_eq!(loaded.doc, p2_doc());
    let out = TempDir::new("p2_out");
    write_p2_asset(out.path());
    save_project(&loaded.doc, out.path()).unwrap();
    assert_eq!(snapshot(dir), snapshot(out.path()));
}

#[test]
fn v1_project_migrates_to_v2() {
    // The committed v1 fixture was written by the schema v1 build and is never regenerated.
    let v1 = Path::new(HERO_V1_DIR);
    let text = std::fs::read_to_string(v1.join("project.ron")).unwrap();
    assert!(text.contains("schema_version: 1"), "{text}");
    let skeleton_text = std::fs::read_dir(v1.join("skeletons"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .next()
        .unwrap();
    assert!(!skeleton_text.contains("clip_to_below"));
    assert!(!skeleton_text.contains("events:"));

    let loaded = load_project_raw(v1).unwrap();
    assert!(
        loaded
            .report
            .issues
            .iter()
            .all(|i| i.kind == LoadIssueKind::Migrated)
            || loaded.report.issues.is_empty(),
        "{:?}",
        loaded.report.issues
    );
    assert!(loaded.report.migrated);
    assert!(loaded.report.read_only.is_none());
    assert_eq!(loaded.doc.schema_version, SCHEMA_VERSION);
    // Same content as the code-built v1-era document.
    let mut expect = fixture_doc();
    expect.schema_version = SCHEMA_VERSION;
    assert_eq!(loaded.doc, expect);
    assert!(
        loaded
            .doc
            .skeletons
            .values()
            .all(|s| s.events.is_empty() && s.slots.values().all(|s| !s.clip_to_below))
    );

    // Saving writes v2, byte-identical to the committed v2 fixture.
    let out = TempDir::new("migrated");
    write_fixture_asset(out.path());
    save_project(&loaded.doc, out.path()).unwrap();
    assert_eq!(snapshot(out.path()), snapshot(Path::new(HERO_DIR)));
    let saved = std::fs::read_to_string(out.path().join("project.ron")).unwrap();
    assert!(saved.contains("schema_version: 2"));
}

#[test]
fn migration_step_is_registered_and_lossless() {
    let step = migrate::MIGRATIONS.iter().find(|m| m.from == 1).unwrap();
    let mut v: ron::Value = ron::de::from_str("(schema_version: 1, name: \"x\")").unwrap();
    let before = v.clone();
    (step.apply)(migrate::FileKind::Skeleton, &mut v).unwrap();
    assert_eq!(v, before);
}

#[test]
fn p2_attachments_survive_the_migration_framework_path() {
    // A file already at v2 never goes through the step; a mesh survives a plain load.
    let doc = p2_doc();
    let td = TempDir::new("p2c");
    write_p2_asset(td.path());
    save_project(&doc, td.path()).unwrap();
    let l = load_project_raw(td.path()).unwrap();
    let sk = l.doc.skeletons.values().next().unwrap();
    assert!(
        sk.skins
            .values()
            .flat_map(|s| s.attachments.values())
            .any(|a| matches!(a, Attachment::Mesh { weights, .. } if weights.len() == 4))
    );
}

#[test]
fn lossless_steps_parse_typed_and_never_run() {
    use petunia_format::migrate::*;
    #[derive(serde::Deserialize, Debug, PartialEq)]
    enum Kind {
        A,
    }
    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct T {
        #[allow(dead_code)]
        schema_version: u32,
        kind: Kind,
        #[serde(default)]
        extra: u8,
    }
    fn boom(_: FileKind, _: &mut ron::Value) -> Result<(), String> {
        Err("must not run".into())
    }
    let steps = [MigrationStep {
        from: 1,
        lossless: true,
        apply: boom,
    }];
    let v = parse_versioned::<T>(
        FileKind::Skeleton,
        "(schema_version: 1, kind: A)",
        2,
        &steps,
    )
    .unwrap();
    assert!(v.migrated && !v.newer);
    assert_eq!(v.value.kind, Kind::A);
    assert_eq!(v.value.extra, 0);
    // A non-lossless step goes through ron::Value, which cannot carry the enum.
    let steps = [MigrationStep {
        lossless: false,
        ..steps[0]
    }];
    assert!(
        parse_versioned::<T>(
            FileKind::Skeleton,
            "(schema_version: 1, kind: A)",
            2,
            &steps
        )
        .is_err()
    );
}
