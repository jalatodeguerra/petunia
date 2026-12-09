//! Import, live reload, export, journal and autosave through `Editor` / `EditorSession`.
//! Aseprite fixtures come from the import crate's test encoder.

#[path = "../../petunia_import/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use petunia_editor::editor::Editor;
use petunia_editor::export::ExportKind;
use petunia_editor::io::{ImportKind, RecoveryKind, ReloadOutcome};
use petunia_editor::session::EditorSession;
use petunia_format::{ExportSettings, load_view_state};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Two layers, two frames, one tag.
fn hero(body_frame2: [u8; 4]) -> Vec<u8> {
    hero_with(body_frame2, false)
}

/// `extra_layer` adds a third layer (a structural change a reload must apply to the document).
fn hero_with(body_frame2: [u8; 4], extra_layer: bool) -> Vec<u8> {
    let mut e = Enc::new(4, 4);
    e.layers = vec![layer("bg", 0), layer("body", 0)];
    if extra_layer {
        e.layers.push(layer("hat", 0));
    }
    let mut f0 = vec![
        cel(0, CelKind::Raw, 4, 4, solid(4, 4, GREEN)),
        cel(1, CelKind::Raw, 4, 4, solid(4, 4, RED)),
    ];
    let mut f1 = vec![
        linked(0, 0),
        cel(1, CelKind::Raw, 4, 4, solid(4, 4, body_frame2)),
    ];
    if extra_layer {
        f0.push(cel(2, CelKind::Raw, 2, 2, solid(2, 2, BLUE)));
        f1.push(linked(2, 0));
    }
    e.frames = vec![
        EncFrame {
            duration: 100,
            cels: f0,
        },
        EncFrame {
            duration: 100,
            cels: f1,
        },
    ];
    e.tags = vec![("walk".into(), 0, 1, 0, 0)];
    e.encode()
}

fn write_hero(dir: &Path, color: [u8; 4]) -> PathBuf {
    let p = dir.join("hero.aseprite");
    fs::write(&p, hero(color)).unwrap();
    p
}

/// A saved project folder (demo skeleton) opened from disk.
fn titled(root: &Path) -> (Editor, PathBuf) {
    let dir = root.join("proj");
    fs::create_dir_all(&dir).unwrap();
    let mut ed = Editor::new_project();
    ed.save_to(&dir).unwrap();
    (Editor::open(&dir).unwrap(), dir)
}

fn undo_depth(ed: &mut Editor) -> usize {
    let mut n = 0;
    while ed.undo() {
        n += 1;
    }
    n
}

#[test]
fn import_into_a_saved_project_is_one_undo_step_and_copies_the_source() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, RED);

    let bones = ed.skeleton().unwrap().bones.len();
    let slots_before = ed.skeleton().unwrap().slots.len();
    let sum = ed.import_file(&src, ImportKind::Aseprite).unwrap();
    assert_eq!(sum.layers.len(), 2, "{sum:?}");
    assert_eq!(sum.clips, vec!["walk".to_string()]);
    assert_eq!(sum.source, "assets/source/hero.aseprite");
    assert_eq!(
        ed.skeleton().unwrap().bones.len(),
        bones,
        "layers go on existing bones"
    );
    assert_eq!(ed.skeleton().unwrap().slots.len(), slots_before + 2);

    // The copy and the cel PNGs are on disk, inside the project.
    assert!(dir.join("assets/source/hero.aseprite").is_file());
    let pngs: Vec<_> = ed
        .doc
        .assets
        .values()
        .filter(|a| a.path.starts_with("assets/images/"))
        .map(|a| dir.join(&a.path))
        .collect();
    assert!(pngs.len() >= 2, "{pngs:?}");
    assert!(pngs.iter().all(|p| p.is_file()));
    assert!(
        ed.message.starts_with("Imported hero.aseprite"),
        "{}",
        ed.message
    );

    // One undo step brings the document back; the files stay behind.
    let steps_after = undo_depth(&mut ed);
    assert_eq!(steps_after, 1, "import is exactly one undo step");
    assert_eq!(ed.skeleton().unwrap().slots.len(), slots_before);
    assert!(
        pngs.iter().all(|p| p.is_file()),
        "undo must not delete files"
    );
    assert!(ed.redo());
    assert_eq!(ed.skeleton().unwrap().slots.len(), slots_before + 2);
}

#[test]
fn import_into_an_untitled_project_is_staged_until_the_first_save() {
    let tmp = tempfile::tempdir().unwrap();
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, RED);
    let mut ed = Editor::new_project();
    let sum = ed.import_file(&src, ImportKind::Aseprite).unwrap();
    assert_eq!(sum.layers.len(), 2);
    assert!(ed.path.is_none());
    // The sprite pixels are served from memory.
    let asset = ed
        .doc
        .assets
        .iter()
        .find(|(_, a)| a.path.starts_with("assets/images/"))
        .map(|(id, _)| *id)
        .unwrap();
    assert!(ed.images.png(&ed.doc, None, asset).is_some());
    let dir = tmp.path().join("saved");
    fs::create_dir_all(&dir).unwrap();
    ed.save_to(&dir).unwrap();
    assert!(dir.join("assets/source/hero.aseprite").is_file());
    for a in ed.doc.assets.values() {
        assert!(
            dir.join(&a.path).is_file(),
            "{} must be written by the first save",
            a.path
        );
    }
    // The saved project opens with the imported layers and no load problems.
    let reopened = Editor::open(&dir).unwrap();
    assert_eq!(
        reopened.skeleton().unwrap().slots.len(),
        ed.skeleton().unwrap().slots.len()
    );
    assert!(!reopened.message.contains("issue"), "{}", reopened.message);
}

#[test]
fn importing_into_a_new_project_creates_the_skeleton_from_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let src = write_hero(tmp.path(), RED);
    let mut s = EditorSession::new();
    let sum = s.import_file(&src, ImportKind::Aseprite, true).unwrap();
    assert_eq!(sum.layers.len(), 2);
    assert_eq!(s.editor.doc.settings.name, "hero");
    assert_eq!(s.editor.skeleton().unwrap().slots.len(), 2);
    assert!(
        s.editor.doc.skeletons.len() == 1,
        "no demo skeleton left behind"
    );
}

#[test]
fn bad_files_are_reported_and_leave_the_project_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("bad.aseprite");
    fs::write(&bad, b"not an aseprite file").unwrap();
    let mut ed = Editor::new_project();
    let before = ed.doc.clone();
    let err = ed.import_file(&bad, ImportKind::Aseprite).unwrap_err();
    assert!(err.contains("bad.aseprite"), "{err}");
    assert_eq!(ed.doc, before);
    assert!(!ed.is_dirty());
}

#[test]
fn reimport_after_the_source_changed_is_one_undo_step() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    let after_import = ed.doc.clone();
    let epoch = ed.image_epoch;
    let rel = "assets/source/hero.aseprite";

    // Nothing changed: no step, no epoch bump.
    assert_eq!(
        ed.reload_source(rel, false).unwrap(),
        ReloadOutcome::Unchanged
    );
    assert_eq!(ed.doc, after_import);
    assert_eq!(ed.image_epoch, epoch);

    // The artist adds a hat layer and saves.
    fs::write(&src, hero_with(BLUE, true)).unwrap();
    assert_eq!(
        ed.reload_source(rel, false).unwrap(),
        ReloadOutcome::Reloaded
    );
    assert!(ed.doc != after_import);
    assert!(
        ed.image_epoch != epoch,
        "the viewport must refetch textures"
    );
    assert!(
        ed.message.starts_with("Reload hero.aseprite"),
        "{}",
        ed.message
    );
    // The copy in the project follows the origin.
    assert_eq!(
        fs::read(dir.join(rel)).unwrap(),
        fs::read(&src).unwrap(),
        "the project's copy is updated"
    );
    // Exactly one step undoes the reload and returns to the imported state.
    assert!(ed.undo());
    assert_eq!(ed.doc, after_import);
    assert!(ed.redo());
}

#[test]
fn changed_pixels_rewrite_only_the_changed_png() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    let snapshot = |ed: &Editor| -> Vec<(String, Vec<u8>)> {
        ed.doc
            .assets
            .values()
            .filter(|a| a.path.starts_with("assets/images/"))
            .map(|a| (a.path.clone(), fs::read(dir.join(&a.path)).unwrap()))
            .collect()
    };
    let before = snapshot(&ed);
    write_hero(&ext, [10, 20, 30, 255]);
    ed.reload_source("assets/source/hero.aseprite", false)
        .unwrap();
    let after = snapshot(&ed);
    let changed = before
        .iter()
        .filter(|(p, b)| {
            after
                .iter()
                .find(|(q, _)| q == p)
                .is_none_or(|(_, a)| a != b)
        })
        .count();
    assert_eq!(changed, 1, "only the repainted cel changes");
}

#[test]
fn reload_is_deferred_while_a_gesture_is_open_and_paused_sources_are_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    let rel = "assets/source/hero.aseprite";
    write_hero(&ext, RED);
    ed.begin_edit("test");
    assert_eq!(
        ed.reload_source(rel, false).unwrap(),
        ReloadOutcome::Deferred
    );
    ed.end_edit();
    ed.set_source_paused(rel, true).unwrap();
    // Paused: a focus re-scan and the pump leave it alone.
    ed.rescan_sources();
    let now = ed.io.now_ms();
    let before = ed.doc.clone();
    ed.poll_background(now + 10_000);
    assert_eq!(ed.doc, before);
    // Resumed: the change comes in.
    ed.set_source_paused(rel, false).unwrap();
    // A late watcher event for the RED write can land in this poll and push the debounce
    // deadline back to `t`; the next poll, a debounce period later, must then reload.
    let t = ed.io.now_ms() + 10_000;
    assert!(ed.poll_background(t) || ed.poll_background(t + 1_000));
    assert!(ed.doc != before);
}

#[test]
fn the_watcher_picks_up_a_replace_style_save() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    let before = ed.doc.clone();
    // Aseprite-style atomic save: write a temp file, rename it over the original.
    let tmpf = ext.join("hero.aseprite.tmp");
    fs::write(&tmpf, hero_with(BLUE, true)).unwrap();
    fs::rename(&tmpf, &src).unwrap();
    let mut reloaded = false;
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let now = ed.io.now_ms();
        if ed.poll_background(now) && ed.doc != before {
            reloaded = true;
            break;
        }
    }
    assert!(
        reloaded,
        "live reload must follow rename-over saves: {}",
        ed.message
    );
    assert!(ed.message.starts_with("Reload hero.aseprite"));
}

#[test]
fn a_broken_save_is_reported_once_and_the_next_good_one_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    let rel = "assets/source/hero.aseprite";
    let before = ed.doc.clone();
    fs::write(&src, b"half written").unwrap();
    assert!(ed.reload_source(rel, false).is_err());
    assert_eq!(ed.doc, before, "a failed reload changes nothing");
    write_hero(&ext, RED);
    assert_eq!(
        ed.reload_source(rel, false).unwrap(),
        ReloadOutcome::Reloaded
    );
}

#[test]
fn undone_imports_do_not_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    assert!(ed.undo());
    write_hero(&ext, RED);
    assert_eq!(
        ed.reload_source("assets/source/hero.aseprite", false)
            .unwrap(),
        ReloadOutcome::Skipped
    );
    assert!(
        ed.sources_view().is_empty(),
        "an undone import is not listed"
    );
}

#[test]
fn importing_the_same_file_twice_reloads_instead_of_duplicating() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    let slots = ed.skeleton().unwrap().slots.len();
    let again = ed.import_file(&src, ImportKind::Aseprite).unwrap();
    assert!(again.reloaded);
    assert_eq!(ed.skeleton().unwrap().slots.len(), slots);
}

#[test]
fn source_links_survive_reopening() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    ed.set_source_paused("assets/source/hero.aseprite", true)
        .unwrap();
    ed.save().unwrap();
    let reopened = Editor::open(&dir).unwrap();
    let v = reopened.sources_view();
    assert_eq!(v.len(), 1);
    assert!(!v[0].live, "the pause flag is per-user view state");
    assert!(
        Path::new(&v[0].origin).ends_with("ext/hero.aseprite"),
        "{}",
        v[0].origin
    );
}

#[test]
fn save_as_copies_the_project_files_along() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    ed.import_file(&write_hero(&ext, BLUE), ImportKind::Aseprite)
        .unwrap();
    let other = tmp.path().join("copy");
    fs::create_dir_all(&other).unwrap();
    ed.save_to(&other).unwrap();
    for a in ed.doc.assets.values() {
        assert!(other.join(&a.path).is_file(), "{}", a.path);
    }
}

// ----- export -----

fn imported_with_clip(tmp: &Path) -> Editor {
    let ext = tmp.join("ext");
    fs::create_dir_all(&ext).unwrap();
    let mut ed = Editor::blank_project();
    ed.doc.settings.name = "Hero Walk".into();
    ed.import_file(&write_hero(&ext, BLUE), ImportKind::Aseprite)
        .unwrap();
    ed
}

#[test]
fn export_sheet_writes_png_and_json_and_remembers_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ed = imported_with_clip(tmp.path());
    let dest = tmp.path().join("out/hero.png");
    let settings = ExportSettings {
        scale: 2,
        padding: 2,
        ..ExportSettings::default()
    };
    let job = ed
        .prepare_export(ExportKind::Sheet, settings.clone(), &dest)
        .unwrap();
    let r = job.run().unwrap();
    ed.finish_export(&Ok(r.clone()));
    assert!(dest.is_file());
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dest.with_extension("json")).unwrap()).unwrap();
    assert!(
        json["frames"].as_object().is_some_and(|f| !f.is_empty()),
        "{json}"
    );
    assert!(ed.message.contains("Exported sprite sheet"));
    // Frames are 4x4 scaled by 2.
    let sheet = png::Decoder::new(std::io::Cursor::new(fs::read(&dest).unwrap()))
        .read_info()
        .unwrap();
    assert!(sheet.info().width >= 8);
    assert_eq!(ed.io.export.scale, 2);
    assert!(ed.io.export.last_dir.ends_with("out"));
}

#[test]
fn export_settings_are_per_project_view_state_not_document() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    ed.import_file(
        &{
            let ext = tmp.path().join("ext");
            fs::create_dir_all(&ext).unwrap();
            write_hero(&ext, BLUE)
        },
        ImportKind::Aseprite,
    )
    .unwrap();
    let settings = ExportSettings {
        layout: "grid".into(),
        columns: 3,
        trim: false,
        ..ExportSettings::default()
    };
    ed.prepare_export(ExportKind::Sheet, settings, &tmp.path().join("s.png"))
        .unwrap();
    let (vs, warn) = load_view_state(&dir);
    assert!(warn.is_none());
    assert_eq!(vs.export.layout, "grid");
    assert_eq!(vs.export.columns, 3);
    // Not in the shared files.
    ed.save().unwrap();
    assert!(
        !fs::read_to_string(dir.join("project.ron"))
            .unwrap()
            .contains("grid")
    );
    assert_eq!(Editor::open(&dir).unwrap().io.export.layout, "grid");
}

#[test]
fn export_gif_writes_one_file_per_clip() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ed = imported_with_clip(tmp.path());
    let dest = tmp.path().join("gifs");
    let job = ed
        .prepare_export(ExportKind::Gif, ExportSettings::default(), &dest)
        .unwrap();
    let r = job.run().unwrap();
    assert_eq!(r.files.len(), 1);
    assert!(r.files[0].ends_with("hero_walk-walk.gif"), "{:?}", r.files);
    assert_eq!(&fs::read(&r.files[0]).unwrap()[..3], b"GIF");
}

#[test]
fn export_runtime_writes_json_and_atlas_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ed = imported_with_clip(tmp.path());
    let dest = tmp.path().join("godot");
    let job = ed
        .prepare_export(ExportKind::Runtime, ExportSettings::default(), &dest)
        .unwrap();
    let r = job.run().unwrap();
    assert!(
        r.files
            .iter()
            .any(|f| f.extension().is_some_and(|e| e == "json"))
    );
    assert!(
        r.files
            .iter()
            .any(|f| f.extension().is_some_and(|e| e == "png"))
    );
    for f in &r.files {
        assert!(f.is_file(), "{f:?}");
    }
    let json: serde_json::Value = serde_json::from_slice(
        &fs::read(
            r.files
                .iter()
                .find(|f| f.extension().is_some_and(|e| e == "json"))
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(json.is_object());
}

#[test]
fn export_errors_are_surfaced_not_panics() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ed = Editor::new_project();
    let bad = ExportSettings {
        scale: 0,
        ..ExportSettings::default()
    };
    assert!(
        ed.prepare_export(ExportKind::Sheet, bad, &tmp.path().join("a.png"))
            .is_err()
    );
    // No skeleton: refused up front.
    assert!(
        Editor::blank_project()
            .prepare_export(
                ExportKind::Sheet,
                ExportSettings::default(),
                &tmp.path().join("b.png")
            )
            .is_err()
    );
    // A skeleton without clips: the export itself reports it.
    ed.doc.clips.clear();
    let job = ed
        .prepare_export(
            ExportKind::Sheet,
            ExportSettings::default(),
            &tmp.path().join("a.png"),
        )
        .unwrap();
    let res = job.run();
    ed.finish_export(&res);
    assert!(res.is_err());
    assert!(ed.message.starts_with("Export failed"), "{}", ed.message);
}

// ----- journal -----

fn edit(ed: &mut Editor) -> usize {
    ed.add_bone();
    ed.skeleton().unwrap().bones.len()
}

#[test]
fn journal_is_written_debounced_and_recovered_on_open() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let n = edit(&mut ed);
    let t0 = ed.io.now_ms();
    // Too early: nothing on disk yet.
    ed.poll_background(t0);
    assert!(!dir.join(".petunia/journal.log").exists());
    ed.poll_background(t0 + 5_000);
    assert!(
        dir.join(".petunia/journal.log").is_file(),
        "debounced flush writes it"
    );
    drop(ed); // "crash": no save, no retire

    let mut again = Editor::open(&dir).unwrap();
    let offer = again.recovery_view().expect("a journal is offered");
    assert_eq!(offer.kind, RecoveryKind::Journal);
    assert!(offer.can_recover, "{offer:?}");
    assert_eq!(
        again.skeleton().map_or(0, |s| s.bones.len()),
        n - 1,
        "nothing applied yet"
    );
    again.accept_recovery().unwrap();
    assert_eq!(again.skeleton().unwrap().bones.len(), n);
    assert!(again.is_dirty(), "recovered changes are unsaved");
    // One undo step removes the whole recovery.
    assert!(again.undo());
    assert_eq!(again.skeleton().unwrap().bones.len(), n - 1);
    assert!(again.redo());
    // The journal keeps covering the recovered state: crash again, recover again.
    drop(again);
    let mut third = Editor::open(&dir).unwrap();
    assert!(third.recovery_view().is_some());
    third.accept_recovery().unwrap();
    assert_eq!(third.skeleton().unwrap().bones.len(), n);
}

#[test]
fn journal_records_undo_and_redo() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let n0 = ed.skeleton().unwrap().bones.len();
    edit(&mut ed);
    edit(&mut ed);
    assert!(ed.undo());
    ed.flush_now();
    drop(ed);
    let mut again = Editor::open(&dir).unwrap();
    again.accept_recovery().unwrap();
    assert_eq!(again.skeleton().unwrap().bones.len(), n0 + 1);
}

#[test]
fn discarding_removes_the_journal() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let n0 = ed.skeleton().unwrap().bones.len();
    edit(&mut ed);
    ed.flush_now();
    drop(ed);
    let mut again = Editor::open(&dir).unwrap();
    again.discard_recovery(false).unwrap();
    assert!(!dir.join(".petunia/journal.log").exists());
    assert_eq!(again.skeleton().unwrap().bones.len(), n0);
    assert!(again.recovery_view().is_none());
    assert!(Editor::open(&dir).unwrap().recovery_view().is_none());
}

#[test]
fn saving_clears_the_journal() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    edit(&mut ed);
    ed.flush_now();
    assert!(dir.join(".petunia/journal.log").is_file());
    ed.save().unwrap();
    assert!(!dir.join(".petunia/journal.log").exists());
    // And journaling starts over on top of the new files.
    edit(&mut ed);
    ed.flush_now();
    drop(ed);
    let again = Editor::open(&dir).unwrap();
    assert!(again.recovery_view().is_some_and(|r| r.can_recover));
}

#[test]
fn a_journal_whose_base_does_not_match_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    edit(&mut ed);
    ed.flush_now();
    drop(ed);
    // Someone changes the saved files behind the journal's back (another editor, git).
    let project = dir.join("project.ron");
    let mut text = fs::read_to_string(&project).unwrap();
    text.push_str("\n// edited by another tool\n");
    fs::write(&project, text).unwrap();
    let mut again = Editor::open(&dir).unwrap();
    let offer = again.recovery_view().expect("still offered, but refused");
    assert!(!offer.can_recover, "{offer:?}");
    assert!(again.accept_recovery().is_err());
    let before = again.doc.clone();
    assert!(
        again.discard_recovery(true).is_ok(),
        "the user may keep the file"
    );
    assert_eq!(again.doc, before, "refusing changes nothing");
    assert!(dir.join(".petunia/journal.log").is_file());
    edit(&mut again);
    again.flush_now();
    assert!(
        read_first_bytes_unchanged(&dir),
        "a kept journal is never overwritten this session"
    );
}

fn read_first_bytes_unchanged(dir: &Path) -> bool {
    petunia_format::read_journal(dir)
        .ok()
        .flatten()
        .is_some_and(|j| j.records.len() == 1)
}

// ----- untitled autosave -----

#[test]
fn untitled_projects_are_snapshotted_and_recoverable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("autosave");
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let mut s = EditorSession::new();
    s.set_autosave_root(root.clone());
    s.import_file(&write_hero(&ext, BLUE), ImportKind::Aseprite, false)
        .unwrap();
    s.add_bone();
    let slots = s.editor.skeleton().unwrap().slots.len();
    let bones = s.editor.skeleton().unwrap().bones.len();
    // Not before the debounce, then written.
    let t = s.editor.io.now_ms();
    s.editor.poll_background(t);
    s.editor.poll_background(t + 60_000);
    drop(s); // crash

    let mut fresh = EditorSession::new();
    fresh.set_autosave_root(root.clone());
    fresh.check_startup_recovery();
    let offer = fresh
        .editor
        .recovery_view()
        .expect("startup offers the snapshot");
    assert_eq!(offer.kind, RecoveryKind::Untitled);
    fresh.resolve_recovery(true, false).unwrap();
    assert!(fresh.editor.path.is_none(), "recovered work is untitled");
    assert!(fresh.editor.is_dirty());
    assert_eq!(fresh.editor.skeleton().unwrap().slots.len(), slots);
    assert_eq!(fresh.editor.skeleton().unwrap().bones.len(), bones);
    // The imported sprites came back (as staged files) and the old snapshot is gone.
    let asset = fresh
        .editor
        .doc
        .assets
        .iter()
        .find(|(_, a)| a.path.starts_with("assets/images/"))
        .map(|(id, _)| *id)
        .unwrap();
    assert!(
        fresh
            .editor
            .images
            .png(&fresh.editor.doc, None, asset)
            .is_some()
    );
    let t = fresh.editor.io.now_ms();
    fresh.editor.poll_background(t + 60_000);
    // Only this session's new snapshot remains, and discarding offers nothing further.
    let left = Editor::scan_snapshots(&root, fresh.editor.io.snapshot_dir().as_deref());
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn discarding_an_untitled_snapshot_deletes_it_and_a_clean_start_offers_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("autosave");
    let mut s = EditorSession::new();
    s.set_autosave_root(root.clone());
    s.add_bone();
    let t = s.editor.io.now_ms();
    s.editor.poll_background(t + 60_000);
    drop(s);
    let mut fresh = EditorSession::new();
    fresh.set_autosave_root(root.clone());
    fresh.check_startup_recovery();
    assert!(fresh.editor.recovery_view().is_some());
    fresh.resolve_recovery(false, false).unwrap();
    assert!(fresh.editor.recovery_view().is_none());
    let mut again = EditorSession::new();
    again.set_autosave_root(root);
    again.check_startup_recovery();
    assert!(again.editor.recovery_view().is_none());
}

#[test]
fn saving_or_quitting_clears_the_untitled_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("autosave");
    let mut s = EditorSession::new();
    s.set_autosave_root(root.clone());
    s.add_bone();
    let t = s.editor.io.now_ms();
    s.editor.poll_background(t + 60_000);
    let snap = s.editor.io.snapshot_dir().unwrap();
    assert!(snap.join("project.ron").is_file());
    let dir = tmp.path().join("saved");
    fs::create_dir_all(&dir).unwrap();
    s.editor.save_to(&dir).unwrap();
    assert!(!snap.exists(), "a saved project needs no snapshot");

    let mut q = EditorSession::new();
    q.set_autosave_root(root);
    q.add_bone();
    let t = q.editor.io.now_ms();
    q.editor.poll_background(t + 60_000);
    let snap = q.editor.io.snapshot_dir().unwrap();
    assert!(snap.exists());
    q.discard_recovery_data();
    assert!(
        !snap.exists(),
        "quitting without saving is a decision, not a crash"
    );
}

/// Not a test: writes a small walk-cycle `.aseprite` for manual checks.
/// `PETUNIA_SAMPLE_OUT=/tmp/walk.aseprite PETUNIA_SAMPLE_TINT=1 cargo test -p petunia_editor --test io -- --ignored sample`
#[test]
#[ignore]
fn sample_walk_cycle() {
    let Ok(out) = std::env::var("PETUNIA_SAMPLE_OUT") else {
        return;
    };
    let tint: u8 = std::env::var("PETUNIA_SAMPLE_TINT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let rect = |w: u16, h: u16, x0: u16, y0: u16, rw: u16, rh: u16, c: [u8; 4]| {
        let mut px = vec![0u8; w as usize * h as usize * 4];
        for y in y0..y0 + rh {
            for x in x0..x0 + rw {
                let i = (y as usize * w as usize + x as usize) * 4;
                px[i..i + 4].copy_from_slice(&c);
            }
        }
        px
    };
    let mut e = Enc::new(24, 32);
    e.layers = vec![layer("legs", 0), layer("body", 0), layer("head", 0)];
    let body_c = [(200u8).saturating_sub(tint * 60), 80 + tint * 80, 70, 255];
    let mut frames = Vec::new();
    for f in 0..4u16 {
        let bob = if f % 2 == 1 { 1 } else { 0 };
        let spread = [0u16, 3, 0, 3][f as usize];
        let mut legs = rect(24, 32, 7 + spread, 22, 4, 9, [60, 60, 90, 255]);
        let other = rect(24, 32, 13 - spread, 22, 4, 9, [40, 40, 70, 255]);
        for i in (0..legs.len()).step_by(4) {
            if other[i + 3] != 0 {
                legs[i..i + 4].copy_from_slice(&other[i..i + 4]);
            }
        }
        frames.push(EncFrame {
            duration: 120,
            cels: vec![
                cel(0, CelKind::Raw, 24, 32, legs),
                cel(
                    1,
                    CelKind::Raw,
                    24,
                    32,
                    rect(24, 32, 6, 10 + bob, 12, 12, body_c),
                ),
                cel(
                    2,
                    CelKind::Raw,
                    24,
                    32,
                    rect(24, 32, 8, 2 + bob, 8, 8, [240, 200, 160, 255]),
                ),
            ],
        });
    }
    e.frames = frames;
    e.tags = vec![("walk".into(), 0, 3, 0, 0)];
    fs::write(out, e.encode()).unwrap();
}

#[test]
fn a_snapshot_of_a_running_session_is_not_offered_to_another_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("autosave");
    let mut live = EditorSession::new();
    live.set_autosave_root(root.clone());
    live.add_bone();
    let t = live.editor.io.now_ms();
    live.editor.poll_background(t + 60_000);
    assert!(
        root.read_dir().unwrap().next().is_some(),
        "a snapshot exists"
    );
    assert!(
        Editor::scan_snapshots(&root, None).is_empty(),
        "a live session owns its snapshot"
    );
    drop(live); // the process died: the OS released the lock
    assert_eq!(Editor::scan_snapshots(&root, None).len(), 1);
}

#[test]
fn a_source_changed_while_the_project_was_closed_reloads_on_open() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = write_hero(&ext, BLUE);
    ed.import_file(&src, ImportKind::Aseprite).unwrap();
    ed.save().unwrap();
    drop(ed);
    fs::write(&src, hero_with(BLUE, true)).unwrap(); // edited in Aseprite meanwhile
    let mut again = Editor::open(&dir).unwrap();
    let slots = again.skeleton().unwrap().slots.len();
    let now = again.io.now_ms();
    assert!(again.poll_background(now + 1_000));
    assert_eq!(
        again.skeleton().unwrap().slots.len(),
        slots + 1,
        "the new layer came in"
    );
    assert!(again.message.starts_with("Reload hero.aseprite"));
    // Once saved, opening it again finds the file up to date and leaves it alone.
    again.save().unwrap();
    drop(again);
    let mut third = Editor::open(&dir).unwrap();
    let now = third.io.now_ms();
    assert!(!third.poll_background(now + 1_000));
    assert!(!third.is_dirty());
}

fn psd_hero(body: [u8; 4]) -> Vec<u8> {
    use common::psd::*;
    let mut e = PsdEnc::new(4, 4);
    e.recs = vec![
        pixel("bg", 0, 0, 4, 4, GREEN),
        pixel("body", 1, 1, 2, 2, body),
    ];
    e.encode()
}

#[test]
fn psd_imports_and_live_reloads_like_aseprite() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut ed, _dir) = titled(tmp.path());
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&ext).unwrap();
    let src = ext.join("hero.psd");
    fs::write(&src, psd_hero(RED)).unwrap();
    assert_eq!(ImportKind::from_path("a/Hero.PSD"), Some(ImportKind::Psd));
    assert_eq!(ImportKind::parse("psd"), Some(ImportKind::Psd));

    let slots_before = ed.skeleton().unwrap().slots.len();
    let sum = ed.import_file(&src, ImportKind::Psd).unwrap();
    assert_eq!(sum.layers.len(), 2, "{sum:?}");
    assert_eq!(sum.source, "assets/source/hero.psd");
    assert_eq!(ed.skeleton().unwrap().slots.len(), slots_before + 2);

    fs::write(&src, psd_hero(BLUE)).unwrap();
    let rel = "assets/source/hero.psd";
    assert_eq!(
        ed.reload_source(rel, false).unwrap(),
        ReloadOutcome::Reloaded
    );
    assert_eq!(ed.skeleton().unwrap().slots.len(), slots_before + 2);
    assert_eq!(
        ed.reload_source(rel, false).unwrap(),
        ReloadOutcome::Unchanged
    );
}
