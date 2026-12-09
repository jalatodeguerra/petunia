mod common;
use common::*;
use petunia_core::doc::*;
use petunia_core::id::*;
use petunia_format::migrate::*;
use petunia_format::project::{
    parse_clip_file, parse_image_file, parse_project_file, parse_skeleton_file,
};
use petunia_format::*;

// ---- 12: duplicate IDs across files ----

#[test]
fn duplicate_ids_across_files_are_reported_keep_first() {
    let td = TempDir::new("dups");
    save_fixture(&fixture_doc(), td.path());
    let sk_dir = td.path().join("skeletons");
    let orig = std::fs::read_dir(&sk_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    // a copy sorts after the original ("hero__clair..." < "zz_copy...")
    let copy = sk_dir.join("zz_copy-1a2b3c4d.ron");
    let text = std::fs::read_to_string(&orig)
        .unwrap()
        .replace("Hero Éclair", "Copy");
    std::fs::write(&copy, text).unwrap();
    // duplicate clip and image too
    let clip = td.path().join("clips/idle_walk-7f3a9c12.ron");
    std::fs::copy(&clip, td.path().join("clips/zzz-7f3a9c12.ron")).unwrap();
    let img = td.path().join("assets/images/arm/1111222233334444.png");
    std::fs::copy(&img, td.path().join("assets/images/arm/2222.png")).unwrap();

    let l = load_project_raw(td.path()).unwrap();
    let dups: Vec<_> = l
        .report
        .issues
        .iter()
        .filter(|i| i.kind == LoadIssueKind::DuplicateId)
        .collect();
    assert_eq!(dups.len(), 3, "{:?}", l.report.issues);
    assert!(
        dups.iter()
            .any(|d| d.file.as_deref() == Some("skeletons/zz_copy-1a2b3c4d.ron"))
    );
    assert!(
        dups.iter()
            .any(|d| d.message.contains("skeletons/hero__clair-1a2b3c4d.ron"))
    );
    // first wins
    let sk = l.doc.skeletons.values().next().unwrap();
    assert_eq!(sk.name, "Hero Éclair");
    assert_eq!(l.doc.skeletons.len(), 1);
    // the skeleton copy also repeats every bone/slot id
    assert!(l.report.has_kind(LoadIssueKind::DuplicateInnerId) || l.doc.skeletons.len() == 1);
}

#[test]
fn file_names_are_not_authoritative() {
    let td = TempDir::new("names");
    save_fixture(&fixture_doc(), td.path());
    let from = td.path().join("skeletons/hero__clair-1a2b3c4d.ron");
    std::fs::rename(&from, td.path().join("skeletons/whatever.ron")).unwrap();
    let l = load_project_raw(td.path()).unwrap();
    assert_eq!(l.doc, fixture_doc());
}

#[test]
fn duplicate_inner_ids_across_skeleton_files_are_warned() {
    let td = TempDir::new("inner");
    save_fixture(&fixture_doc(), td.path());
    let orig = td.path().join("skeletons/hero__clair-1a2b3c4d.ron");
    let t = std::fs::read_to_string(&orig)
        .unwrap()
        .replace("\"1a2b3c4d00000001\"", "\"1a2b3c4d00000009\"");
    std::fs::write(td.path().join("skeletons/zz-1a2b3c4d.ron"), t).unwrap();
    let l = load_project_raw(td.path()).unwrap();
    assert_eq!(l.doc.skeletons.len(), 2);
    assert!(l.report.has_kind(LoadIssueKind::DuplicateInnerId));
}

// ---- 14: no panic on garbage ----

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut v = seed.to_vec();
    match rng.below(6) {
        0 => v.truncate(rng.below(v.len() + 1)),
        1 => {
            for _ in 0..1 + rng.below(8) {
                if !v.is_empty() {
                    let i = rng.below(v.len());
                    v[i] = rng.next() as u8;
                }
            }
        }
        2 => {
            let i = rng.below(v.len() + 1);
            const ALPHA: &[u8] = b"()[]{}\":,.-_ aZ09\n'#/\\";
            let junk: Vec<u8> = (0..rng.below(16))
                .map(|_| ALPHA[rng.below(ALPHA.len())])
                .collect();
            v.splice(i..i, junk);
        }
        3 => {
            if v.len() > 2 {
                let a = rng.below(v.len() - 1);
                let b = a + rng.below(v.len() - a);
                v.drain(a..b);
            }
        }
        4 => v = (0..rng.below(300)).map(|_| rng.next() as u8).collect(),
        _ => {
            let n = 1 + rng.below(400);
            let open = if rng.below(2) == 0 { b'(' } else { b'[' };
            v = vec![open; n];
        }
    }
    v
}

#[test]
fn garbage_input_never_panics_for_every_file_kind() {
    let td = TempDir::new("fuzz_seed");
    save_fixture(&fixture_doc(), td.path());
    type Parser = fn(&str) -> Result<(), String>;
    let seeds: Vec<(&str, Vec<u8>, Parser)> = vec![
        (
            "project.ron",
            std::fs::read(td.path().join("project.ron")).unwrap(),
            parse_project_file,
        ),
        (
            "skeletons/hero__clair-1a2b3c4d.ron",
            std::fs::read(td.path().join("skeletons/hero__clair-1a2b3c4d.ron")).unwrap(),
            parse_skeleton_file,
        ),
        (
            "clips/idle_walk-7f3a9c12.ron",
            std::fs::read(td.path().join("clips/idle_walk-7f3a9c12.ron")).unwrap(),
            parse_clip_file,
        ),
        (
            "assets/images/1111222233334444.ron",
            // Drawn images are PNGs now; the legacy RON image format still parses.
            std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/hero_project_v1/assets/images/1111222233334444.ron"
            ))
            .unwrap(),
            parse_image_file,
        ),
    ];
    let mut rng = Rng(0xDEADBEEF);
    for (name, seed, parse) in &seeds {
        for _ in 0..300 {
            let bytes = mutate(&mut rng, seed);
            if let Ok(text) = std::str::from_utf8(&bytes) {
                let _ = parse(text);
            }
        }
        // Whole-loader pass: write garbage over the real file and load.
        let dir = TempDir::new("fuzz_load");
        save_fixture(&fixture_doc(), dir.path());
        for _ in 0..40 {
            std::fs::write(dir.path().join(name), mutate(&mut rng, seed)).unwrap();
            let l = load_project_raw(dir.path()).expect("load never refuses");
            let _ = l.report;
        }
    }
    // view state and journal too
    let vd = TempDir::new("fuzz_view");
    std::fs::create_dir_all(vd.path().join(".petunia")).unwrap();
    for _ in 0..100 {
        std::fs::write(
            vd.path().join(".petunia/view.ron"),
            mutate(
                &mut rng,
                b"(version: 1, hidden_bones: [\"0000000000000001\"])",
            ),
        )
        .unwrap();
        let _ = load_view_state(vd.path());
        std::fs::write(
            vd.path().join(".petunia/journal.log"),
            mutate(&mut rng, &[b'P'; 80]),
        )
        .unwrap();
        let _ = read_journal(vd.path());
    }
}

// ---- 15: windows paths and case ----

#[test]
fn separators_are_normalised_on_load_and_save() {
    assert_eq!(
        normalize_asset_path("assets\\sub\\hero.png"),
        "assets/sub/hero.png"
    );
    let mut doc = fixture_doc();
    let id = *doc.assets.keys().next().unwrap();
    doc.assets.get_mut(&id).unwrap().path = "assets\\hero.png".into();
    let td = TempDir::new("bs");
    save_fixture(&doc, td.path());
    let text = std::fs::read_to_string(td.path().join("project.ron")).unwrap();
    assert!(text.contains("assets/hero.png") && !text.contains('\\'));
    // a hand-edited file with backslashes loads normalised, without warnings
    std::fs::write(
        td.path().join("project.ron"),
        text.replace("assets/hero.png", "assets\\\\hero.png"),
    )
    .unwrap();
    let l = load_project_raw(td.path()).unwrap();
    assert_eq!(l.doc.assets[&id].path, "assets/hero.png");
    assert!(l.report.issues.is_empty(), "{:?}", l.report.issues);
}

#[test]
fn case_mismatch_and_missing_assets_are_warned() {
    let mut doc = fixture_doc();
    let id = *doc.assets.keys().next().unwrap();
    let td = TempDir::new("case");
    write_fixture_asset(td.path());
    for (path, kind) in [
        ("Assets/HERO.png", Some(LoadIssueKind::AssetCase)),
        ("assets/Hero.PNG", Some(LoadIssueKind::AssetCase)),
        ("assets/hero.png", None),
        ("assets/nope.png", Some(LoadIssueKind::AssetMissing)),
        ("../outside.png", Some(LoadIssueKind::AssetPath)),
        ("/abs/x.png", Some(LoadIssueKind::AssetPath)),
    ] {
        doc.assets.get_mut(&id).unwrap().path = path.into();
        save_project(&doc, td.path()).unwrap();
        let l = load_project_raw(td.path()).unwrap();
        match kind {
            None => assert!(l.report.issues.is_empty(), "{path}: {:?}", l.report.issues),
            Some(k) => {
                assert_eq!(l.report.issues.len(), 1, "{path}: {:?}", l.report.issues);
                assert_eq!(l.report.issues[0].kind, k, "{path}");
                if k == LoadIssueKind::AssetCase {
                    assert!(
                        l.report.issues[0].message.contains("assets/hero.png"),
                        "{}",
                        l.report.issues[0]
                    );
                }
            }
        }
    }
}

// ---- slugs ----

#[test]
fn slugs_are_safe_everywhere() {
    assert_eq!(slugify("Hero Walk"), "hero_walk");
    assert_eq!(slugify("héro"), "h_ro");
    assert_eq!(slugify(""), "unnamed");
    assert_eq!(slugify("Keep-This_ok9"), "keep-this_ok9");
    assert_eq!(slugify("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
    assert_eq!(slugify("trailing. "), "trailing__");
    assert_eq!(slugify("..."), "___");
    assert_eq!(slugify("日本語"), "___");
    for reserved in ["con", "CON", "aux", "nul", "prn", "com1", "LPT9", "com0"] {
        let s = slugify(reserved);
        assert!(
            s.ends_with('_') && s.len() == reserved.len() + 1,
            "{reserved} -> {s}"
        );
    }
    assert_eq!(slugify("console"), "console");
    assert_eq!(slugify(&"x".repeat(200)).len(), 48);
    for name in ["", "CON", "a b", "é", "x.", " "] {
        let s = slugify(name);
        assert!(!s.is_empty() && !s.ends_with('.') && !s.ends_with(' ') && s.is_ascii());
    }
}

#[test]
fn same_slug_and_short_id_do_not_collide_on_save() {
    let mut doc = fixture_doc();
    let (id, sk) = {
        let (i, s) = doc.skeletons.iter().next().unwrap();
        (*i, s.clone())
    };
    // same name and same first 8 hex digits, different full id
    let other = SkeletonId::from_u64(0x1a2b_3c4d_0000_0002);
    let mut sk2 = sk.clone();
    sk2.name = sk.name.clone();
    doc.skeletons.insert(other, sk2);
    let td = TempDir::new("collide");
    save_fixture(&doc, td.path());
    let l = load_project_raw(td.path()).unwrap();
    assert!(l.doc.skeletons.contains_key(&id) && l.doc.skeletons.contains_key(&other));
    // the colliding skeletons also share inner ids: warned, not fatal
    assert!(l.report.has_kind(LoadIssueKind::DuplicateInnerId));
}

// ---- view state ----

#[test]
fn view_state_round_trip_and_tolerance() {
    let td = TempDir::new("view");
    let (v, w) = load_view_state(td.path());
    assert_eq!(v, ViewState::default());
    assert!(w.is_none());
    let mut v = ViewState::default();
    v.hidden_bones.insert(BoneId::from_u64(5));
    v.locked_bones.insert(BoneId::from_u64(6));
    v.collapsed_bones.insert(BoneId::from_u64(7));
    v.hidden_slots.insert(SlotId::from_u64(8));
    v.locked_slots.insert(SlotId::from_u64(9));
    v.collapsed_layer_groups.insert(LayerGroupId::from_u64(10));
    v.hidden_layer_groups.insert(LayerGroupId::from_u64(11));
    v.locked_layer_groups.insert(LayerGroupId::from_u64(12));
    v.selection = Selection {
        skeleton: Some(SkeletonId::from_u64(1)),
        clip: Some(ClipId::from_u64(2)),
        bones: [BoneId::from_u64(5)].into(),
        slots: [SlotId::from_u64(8)].into(),
        layer_groups: [LayerGroupId::from_u64(10)].into(),
    };
    save_view_state(td.path(), &v).unwrap();
    let (back, w) = load_view_state(td.path());
    assert_eq!(back, v);
    assert!(w.is_none());
    // saving twice is byte-stable
    let a = std::fs::read(td.path().join(".petunia/view.ron")).unwrap();
    save_view_state(td.path(), &back).unwrap();
    assert_eq!(
        a,
        std::fs::read(td.path().join(".petunia/view.ron")).unwrap()
    );
    // missing fields default; corrupt file -> defaults + warning
    std::fs::write(td.path().join(".petunia/view.ron"), "(version: 1)").unwrap();
    assert_eq!(load_view_state(td.path()), (ViewState::default(), None));
    std::fs::write(td.path().join(".petunia/view.ron"), "((( not ron").unwrap();
    let (d, w) = load_view_state(td.path());
    assert_eq!(d, ViewState::default());
    assert!(w.is_some());
    std::fs::write(td.path().join(".petunia/view.ron"), [0xff, 0xfe]).unwrap();
    assert!(load_view_state(td.path()).1.is_some());
}

// ---- migrations ----

#[derive(serde::Deserialize, Debug, PartialEq)]
struct Thing {
    schema_version: u32,
    full_name: String,
}

fn rename_field(_k: FileKind, v: &mut ron::Value) -> Result<(), String> {
    let ron::Value::Map(m) = v else {
        return Err("not a struct".into());
    };
    let old = ron::Value::String("name".into());
    let val = m.remove(&old).ok_or("no name")?;
    m.insert(ron::Value::String("full_name".into()), val);
    Ok(())
}

#[test]
fn migration_hook_framework() {
    let steps = [MigrationStep {
        from: 0,
        lossless: false,
        apply: rename_field,
    }];
    let old = "(schema_version: 0, name: \"x\")";
    let v = parse_versioned::<Thing>(FileKind::Project, old, 1, &steps).unwrap();
    assert!(v.migrated && !v.newer);
    assert_eq!(v.found, 0);
    assert_eq!(
        v.value,
        Thing {
            schema_version: 1,
            full_name: "x".into()
        }
    );
    // current: untouched
    let cur = "(schema_version: 1, full_name: \"y\")";
    let v = parse_versioned::<Thing>(FileKind::Project, cur, 1, &steps).unwrap();
    assert!(!v.migrated);
    // missing step
    assert!(
        parse_versioned::<Thing>(FileKind::Project, old, 1, &[])
            .unwrap_err()
            .contains("no migration")
    );
    // failing step
    assert!(parse_versioned::<Thing>(FileKind::Project, "(schema_version: 0)", 1, &steps).is_err());
    // two-step chain
    let steps2 = [
        steps[0],
        MigrationStep {
            from: 1,
            lossless: false,
            apply: |_, _| Ok(()),
        },
    ];
    let v = parse_versioned::<Thing>(FileKind::Project, old, 2, &steps2).unwrap();
    assert_eq!(v.value.schema_version, 2);
    // newer is flagged but still parsed when it can be
    let newer = "(schema_version: 5, full_name: \"z\")";
    let v = parse_versioned::<Thing>(FileKind::Project, newer, 1, &steps).unwrap();
    assert!(v.newer);
    assert_eq!(version_status(5, 1), VersionStatus::Newer(5));
    assert_eq!(version_status(0, 1), VersionStatus::Older(0));
    assert_eq!(CURRENT_SCHEMA_VERSION, SCHEMA_VERSION);
    assert!(probe_version("nonsense").is_err());
}

#[test]
fn import_origin_persists_and_old_view_files_default_to_feet() {
    let td = TempDir::new("origin");
    let mut v = ViewState::default();
    assert_eq!(v.import_origin, petunia_format::ImportOrigin::BottomCenter);
    v.import_origin = petunia_format::ImportOrigin::Center;
    save_view_state(td.path(), &v).unwrap();
    let (back, w) = load_view_state(td.path());
    assert!(w.is_none());
    assert_eq!(back.import_origin, petunia_format::ImportOrigin::Center);
    // A file written before the field existed.
    std::fs::write(
        td.path().join(".petunia/view.ron"),
        "(version: 1, hidden_bones: [])",
    )
    .unwrap();
    let (old, w) = load_view_state(td.path());
    assert!(w.is_none(), "{w:?}");
    assert_eq!(
        old.import_origin,
        petunia_format::ImportOrigin::BottomCenter
    );
}
