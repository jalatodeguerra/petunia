mod common;
use common::*;
use petunia_core::doc::{Palette, PaletteEntry, TileCoord, TileData};
use petunia_format::{load_project_raw, save_project};

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, t) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &t);
        } else {
            std::fs::copy(&p, &t).unwrap();
        }
    }
}

#[test]
fn legacy_ron_images_load_and_are_replaced_by_pngs_on_save() {
    let src =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hero_project_v1");
    let td = TempDir::new("legacy_png");
    copy_dir(&src, td.path());
    let loaded = load_project_raw(td.path()).unwrap();
    assert!(
        !loaded.doc.images.is_empty(),
        "the v1 fixture has a drawn image"
    );
    save_project(&loaded.doc, td.path()).unwrap();
    let files = snapshot(td.path());
    assert!(
        !files
            .keys()
            .any(|k| k.starts_with("assets/images/") && k.ends_with(".ron")),
        "{:?}",
        files.keys().collect::<Vec<_>>()
    );
    assert!(
        files
            .keys()
            .any(|k| k.starts_with("assets/images/") && k.ends_with(".png"))
    );
    let again = load_project_raw(td.path()).unwrap();
    assert_eq!(again.doc.images, loaded.doc.images);
    assert!(again.report.issues.is_empty(), "{:?}", again.report.issues);
}

#[test]
fn drawn_cels_save_as_png_per_layer_and_reload_identically() {
    let mut doc = fixture_doc();
    let id = *doc.images.keys().next().expect("fixture has an image");
    let img = doc.images.get_mut(&id).unwrap();
    img.tiles.insert(
        TileCoord { x: -3, y: 2 },
        TileData(vec![200; TileData::BYTES]),
    );
    let td = TempDir::new("png_layer");
    save_fixture(&doc, td.path());
    let files = snapshot(td.path());
    let pngs: Vec<&String> = files
        .keys()
        .filter(|k| k.ends_with(".png") && k.contains("images/"))
        .collect();
    assert_eq!(pngs.len(), doc.images.len(), "{pngs:?}");
    assert!(
        pngs.iter().all(|p| p.matches('/').count() == 3),
        "<layer> folder: {pngs:?}"
    );
    let back = load_project_raw(td.path()).unwrap();
    assert_eq!(back.doc.images, doc.images);
    // Dropping an image removes its PNG (and the empty layer folder) on the next save.
    let mut less = back.doc.clone();
    less.images.remove(&id);
    save_project(&less, td.path()).unwrap();
    assert!(
        !snapshot(td.path())
            .keys()
            .any(|k| k.contains(&format!("{:016x}", petunia_core::id::Id::raw(id).get())))
    );
}

#[test]
fn palettes_round_trip_in_project_settings() {
    let mut doc = fixture_doc();
    doc.settings.palettes.push(Palette {
        name: "Sunset".into(),
        entries: vec![
            PaletteEntry {
                color: [255, 0, 0, 255],
                name: Some("red".into()),
            },
            PaletteEntry {
                color: [0, 0, 0, 128],
                name: None,
            },
        ],
    });
    let td = TempDir::new("palettes");
    save_fixture(&doc, td.path());
    let back = load_project_raw(td.path()).unwrap();
    assert_eq!(back.doc.settings.palettes, doc.settings.palettes);
}

fn project_with_image() -> (petunia_core::doc::Document, std::path::PathBuf, TempDir) {
    let doc = fixture_doc();
    let td = TempDir::new("png_dups");
    save_fixture(&doc, td.path());
    let png = snapshot(td.path())
        .keys()
        .find(|k| k.starts_with("assets/images/") && k.ends_with(".png"))
        .cloned()
        .expect("png");
    let path = td.path().join(&png);
    (doc, path, td)
}

#[test]
fn duplicate_png_ids_block_save_until_discarded() {
    let (doc, png, td) = project_with_image();
    let rel = png
        .strip_prefix(td.path())
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let dup_rel = "assets/images/other/copy.png".to_string();
    std::fs::create_dir_all(td.path().join("assets/images/other")).unwrap();
    std::fs::copy(&png, td.path().join(&dup_rel)).unwrap();
    let err = save_project(&doc, td.path()).unwrap_err().to_string();
    assert!(err.contains("duplicate"), "{err}");
    // Both files are still there; the user sets the extra one aside.
    assert!(png.exists() && td.path().join(&dup_rel).exists());
    let moved = petunia_format::discard_duplicate_file(td.path(), &dup_rel).unwrap();
    assert!(moved.ends_with(".png.discarded"), "{moved}");
    save_project(&doc, td.path()).unwrap();
    assert!(png.exists(), "{rel} kept");
}

#[test]
fn save_only_removes_canonical_unreferenced_image_pngs() {
    let (mut doc, png, td) = project_with_image();
    let bytes = std::fs::read(&png).unwrap();
    // Same id, non-canonical name, referenced by an asset: both block as duplicates, so test
    // with an id the document no longer has instead.
    let mut less = doc.clone();
    let id = *less.images.keys().next().unwrap();
    less.images.remove(&id);
    // 1. a non-canonical file name holding an image id is never deleted.
    let odd = td.path().join("assets/images/arm/renamed.png");
    std::fs::rename(&png, &odd).unwrap();
    save_project(&less, td.path()).unwrap();
    assert!(odd.exists(), "non-canonical path survives");
    // 2. a canonical one referenced by an asset survives, an unreferenced one goes.
    let canon = td.path().join(format!(
        "assets/images/arm/{:016x}.png",
        petunia_core::id::Id::raw(id).get()
    ));
    std::fs::write(&canon, &bytes).unwrap();
    std::fs::remove_file(&odd).unwrap();
    let asset = doc.assets.keys().next().copied();
    if let Some(a) = asset {
        doc.assets.get_mut(&a).unwrap().path = format!(
            "assets/images/arm/{:016x}.png",
            petunia_core::id::Id::raw(id).get()
        );
        let mut keep = less.clone();
        keep.assets = doc.assets.clone();
        save_project(&keep, td.path()).unwrap();
        assert!(canon.exists(), "referenced file kept");
    }
    let mut none = less.clone();
    none.assets.clear();
    save_project(&none, td.path()).unwrap();
    assert!(!canon.exists(), "canonical unreferenced removed");
}

#[test]
fn png_wins_over_legacy_ron_and_hash_ignores_foreign_pngs() {
    let (doc, png, td) = project_with_image();
    let id = *doc.images.keys().next().unwrap();
    // A legacy RON with the same id next to the PNG.
    let src =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hero_project_v1");
    let ron = std::fs::read_dir(src.join("assets/images"))
        .unwrap()
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "ron"))
        .map(|e| e.path());
    if let Some(ron) = ron {
        let text = std::fs::read_to_string(ron).unwrap();
        let hex = format!("{:016x}", petunia_core::id::Id::raw(id).get());
        std::fs::write(td.path().join("assets/images/legacy.ron"), {
            // keep only if the id lines up; otherwise the png/ron do not clash at all
            text.replace("1111222233334444", &hex)
        })
        .unwrap();
        let l = load_project_raw(td.path()).unwrap();
        assert!(
            !l.report
                .issues
                .iter()
                .any(|i| i.kind == petunia_format::LoadIssueKind::DuplicateId),
            "{:?}",
            l.report.issues
        );
        assert_eq!(l.doc.images, doc.images);
    }
    // User art next to our PNGs does not change the project hash.
    let h1 = petunia_format::hash_project_files(td.path()).unwrap();
    let mut art = Vec::new();
    {
        let mut e = png::Encoder::new(&mut art, 1, 1);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()
            .unwrap()
            .write_image_data(&[1, 2, 3, 4])
            .unwrap();
    }
    std::fs::write(td.path().join("assets/images/art.png"), art).unwrap();
    assert_eq!(h1, petunia_format::hash_project_files(td.path()).unwrap());
    let _ = png;
}

fn corrupt_pixels(path: &std::path::Path) {
    let mut bytes = std::fs::read(path).unwrap();
    // The header and text chunks stay intact; damage the compressed pixel stream.
    let at = bytes.len() - 40;
    for b in &mut bytes[at..at + 12] {
        *b ^= 0xA5;
    }
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn png_with_bad_pixels_is_reported_on_load_and_kept_on_save() {
    let (_doc, png, td) = project_with_image();
    corrupt_pixels(&png);
    let l = load_project_raw(td.path()).unwrap();
    assert!(
        l.report
            .issues
            .iter()
            .any(|i| i.kind == petunia_format::LoadIssueKind::BadTile),
        "{:?}",
        l.report.issues
    );
    assert!(l.doc.images.is_empty() || l.doc.images.len() < _doc.images.len());
    let before = std::fs::read(&png).unwrap();
    let report = save_project(&l.doc, td.path()).unwrap();
    assert!(png.exists(), "damaged PNG kept: {:?}", report.removed);
    assert_eq!(std::fs::read(&png).unwrap(), before);
    // Its bytes are part of the project hash.
    let h1 = petunia_format::hash_project_files(td.path()).unwrap();
    corrupt_pixels(&png);
    assert_ne!(h1, petunia_format::hash_project_files(td.path()).unwrap());
}

#[test]
fn an_image_that_cannot_be_encoded_fails_alone_and_keeps_its_file() {
    let (mut doc, png, td) = project_with_image();
    let id = *doc.images.keys().next().unwrap();
    let before = std::fs::read(&png).unwrap();
    doc.images.get_mut(&id).unwrap().tiles.insert(
        TileCoord {
            x: i32::MAX / 2,
            y: 0,
        },
        TileData::transparent(),
    );
    let report = save_project(&doc, td.path()).unwrap();
    assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
    assert!(report.problems[0].contains("not saved"));
    assert_eq!(std::fs::read(&png).unwrap(), before, "old file untouched");
}

#[test]
fn saving_sets_aside_a_non_standard_copy_of_the_same_image() {
    let (doc, png, td) = project_with_image();
    let odd = td.path().join("assets/images/arm/renamed.png");
    std::fs::rename(&png, &odd).unwrap();
    let l = load_project_raw(td.path()).unwrap();
    assert_eq!(l.doc.images, doc.images);
    save_project(&l.doc, td.path()).unwrap();
    assert!(png.exists() && !odd.exists());
    assert!(
        td.path()
            .join("assets/images/arm/renamed.png.discarded")
            .exists()
    );
    // A second save is not refused as a duplicate.
    save_project(&l.doc, td.path()).unwrap();
}
