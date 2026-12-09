//! End-to-end tests: call `run` directly against copies of the format fixtures.

use std::fs;
use std::path::{Path, PathBuf};

use petunia_bake::Image;
use petunia_core::runtime_format;
use petunia_format::load_project;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../petunia_format/tests/fixtures"
);

struct Out {
    code: u8,
    out: String,
    err: String,
}

fn cli(args: &[&str]) -> Out {
    let mut full = vec!["petunia-cli"];
    full.extend_from_slice(args);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = petunia_cli::run(full, &mut out, &mut err);
    Out {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            fs::copy(e.path(), dest).unwrap();
        }
    }
}

/// A real PNG with a few colours (the fixtures' image files are text placeholders).
fn art(w: u32, h: u32) -> Vec<u8> {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let c = if (x / 4 + y / 4) % 2 == 0 {
                [200, 40, 40, 255]
            } else {
                [40, 40, 200, 255]
            };
            img.set_pixel(x, y, c);
        }
    }
    img.to_png().unwrap()
}

/// Copy fixture `name` into a temp dir and give its placeholder PNGs real pixels.
fn project(name: &str) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(name);
    copy_dir(&Path::new(FIXTURES).join(name), &dir);
    for f in ["assets/hero.png", "assets/cloth.png"] {
        if dir.join(f).exists() {
            fs::write(dir.join(f), art(64, 64)).unwrap();
        }
    }
    (tmp, dir)
}

#[test]
fn check_ok_warning_and_strict() {
    let (_t, p2) = project("p2_project");
    let r = cli(&["check", s(&p2)]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("ok"));

    let (_t, hero) = project("hero_project");
    let r = cli(&["check", s(&hero)]);
    assert_eq!(r.code, 0, "a warning does not fail");
    assert!(r.err.contains("warning"), "{}", r.err);
    assert!(r.out.contains("1 fixable"), "{}", r.out);
    let r = cli(&["check", s(&hero), "--strict"]);
    assert_eq!(r.code, 1, "--strict fails on warnings");
}

#[test]
fn check_reports_errors_in_json_and_human() {
    let (_t, hero) = project("hero_project");
    fs::remove_file(hero.join("assets/hero.png")).unwrap();
    let r = cli(&["check", s(&hero), "--json"]);
    assert_eq!(r.code, 1);
    let v: serde_json::Value = serde_json::from_str(&r.out).expect("stdout is JSON");
    assert_eq!(v["ok"], false);
    assert!(v["errors"].as_u64().unwrap() >= 1);
    let problems = v["problems"].as_array().unwrap();
    assert!(problems.iter().any(|p| p["severity"] == "error"));

    let r = cli(&["check", s(&hero)]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("error:"), "{}", r.err);
    // --quiet hides the summary of a passing run but never an error.
    let r = cli(&["--quiet", "check", s(&hero)]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("error:"));
}

#[test]
fn check_fix_applies_repairs_and_saves() {
    let (_t, hero) = project("hero_project");
    assert_eq!(cli(&["check", s(&hero), "--strict"]).code, 1);
    let r = cli(&["check", s(&hero), "--strict", "--fix"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("fixed 1"), "{}", r.out);
    // Persisted: a plain strict check passes now.
    assert_eq!(cli(&["check", s(&hero), "--strict"]).code, 0);
    let v: serde_json::Value =
        serde_json::from_str(&cli(&["check", s(&hero), "--json"]).out).unwrap();
    assert_eq!(v["warnings"], 0);
}

#[test]
fn usage_and_io_errors_exit_two() {
    assert_eq!(cli(&[]).code, 2);
    assert_eq!(cli(&["frobnicate"]).code, 2);
    let r = cli(&["check", "/definitely/not/here"]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("not a project folder"));
    assert_eq!(cli(&["--quiet", "--verbose", "check", "x"]).code, 2);
    let r = cli(&["--help"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("petunia-cli"));
}

#[test]
fn export_json_loads_with_the_runtime_format() {
    let (t, hero) = project("hero_project");
    let out = t.path().join("out");
    let r = cli(&["export", s(&hero), "--out", s(&out), "--clips", "Idle/Walk"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let json = out.join("fixture_hero.json");
    assert!(
        json.is_file(),
        "{:?}",
        fs::read_dir(&out).unwrap().collect::<Vec<_>>()
    );
    let text = fs::read_to_string(&json).unwrap();
    let (rig, clips) = runtime_format::load_json(&text).expect("runtime JSON loads");
    assert!(!rig.bones.is_empty());
    assert_eq!(clips.len(), 1);
    let page = out.join("fixture_hero.atlas.png");
    assert!(Image::from_png(&fs::read(page).unwrap()).is_ok());

    // Options: name, scale, pixel-perfect.
    let r = cli(&[
        "export",
        s(&hero),
        "--out",
        s(&out),
        "--name",
        "custom",
        "--scale",
        "2",
        "--pixel-perfect",
        "--bone-ids",
    ]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let text = fs::read_to_string(out.join("custom.json")).unwrap();
    let (rig2, _) = runtime_format::load_json(&text).unwrap();
    assert_eq!(rig2.pixels_per_unit, rig.pixels_per_unit * 2.0);
}

#[test]
fn export_bin_writes_a_loadable_binary_only() {
    let (t, hero) = project("hero_project");
    let out = t.path().join("out");
    let r = cli(&[
        "export",
        s(&hero),
        "--out",
        s(&out),
        "--format",
        "bin",
        "--clips",
        "Idle/Walk",
    ]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(!out.join("fixture_hero.json").exists(), "no JSON for bin");
    let bytes = fs::read(out.join("fixture_hero.bin")).unwrap();
    assert!(runtime_format::bin::is_binary(&bytes));
    let loaded = runtime_format::bin::load_bin(&bytes).expect("binary loads");
    assert!(!loaded.rig.bones.is_empty());
    assert_eq!(loaded.clips.len(), 1);
    let page = out.join("fixture_hero.atlas.png");
    assert!(Image::from_png(&fs::read(page).unwrap()).is_ok());
}

#[test]
fn export_both_writes_json_and_bin_with_the_same_rig() {
    let (t, hero) = project("hero_project");
    let out = t.path().join("out");
    let r = cli(&[
        "export",
        s(&hero),
        "--out",
        s(&out),
        "--format",
        "both",
        "--name",
        "both",
        "--clips",
        "Idle/Walk",
    ]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let text = fs::read_to_string(out.join("both.json")).unwrap();
    let (json_rig, json_clips) = runtime_format::load_json(&text).expect("JSON loads");
    let bytes = fs::read(out.join("both.bin")).unwrap();
    let bin = runtime_format::bin::load_bin(&bytes).expect("binary loads");
    assert_eq!(bin.rig.bones.len(), json_rig.bones.len());
    assert_eq!(bin.rig.pixels_per_unit, json_rig.pixels_per_unit);
    assert_eq!(bin.clips.len(), json_clips.len());
    assert!(out.join("both.atlas.png").is_file());
}

#[test]
fn export_rejects_unknown_clip_and_broken_projects() {
    let (t, hero) = project("hero_project");
    let out = t.path().join("out");
    let r = cli(&["export", s(&hero), "--out", s(&out), "--clips", "nope"]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("no clip named"), "{}", r.err);

    fs::remove_file(hero.join("assets/hero.png")).unwrap();
    let r = cli(&["export", s(&hero), "--out", s(&out)]);
    assert_eq!(r.code, 1, "validation errors stop the export");
}

#[test]
fn sheet_writes_png_and_atlas() {
    let (t, p2) = project("hero_project");
    let png = t.path().join("sheets/walk.png");
    let r = cli(&[
        "sheet",
        s(&p2),
        "--clip",
        "Idle/Walk",
        "--out",
        s(&png),
        "--padding",
        "2",
        "--fps",
        "8",
    ]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let img = Image::from_png(&fs::read(&png).unwrap()).unwrap();
    assert!(img.width > 0 && img.height > 0);
    let atlas: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(png.with_extension("json")).unwrap()).unwrap();
    assert!(atlas["frames"].is_object() || atlas["frames"].is_array());
    assert!(
        atlas["meta"]["image"]
            .as_str()
            .unwrap()
            .ends_with("walk.png")
    );
}

#[test]
fn sheet_rotsprite_and_palette_swap() {
    let (t, p2) = project("hero_project");
    let plain = t.path().join("plain.png");
    let rot = t.path().join("rot.png");
    let swapped = t.path().join("swapped.png");
    assert_eq!(
        cli(&[
            "sheet",
            s(&p2),
            "--clip",
            "Idle/Walk",
            "--out",
            s(&plain),
            "--no-trim"
        ])
        .code,
        0
    );
    let r = cli(&[
        "sheet",
        s(&p2),
        "--clip",
        "Idle/Walk",
        "--out",
        s(&rot),
        "--no-trim",
        "--rotsprite",
        "90",
    ]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let (a, b) = (
        Image::from_png(&fs::read(&plain).unwrap()).unwrap(),
        Image::from_png(&fs::read(&rot).unwrap()).unwrap(),
    );
    assert_ne!(a, b);

    let pal = |name: &str, c: [u8; 4]| {
        let p = t.path().join(name);
        fs::write(
            &p,
            serde_json::json!({"name": name, "entries": [{"color": c}]}).to_string(),
        )
        .unwrap();
        p
    };
    let from = pal("from.json", [200, 40, 40, 255]);
    let to = pal("to.json", [0, 255, 0, 255]);
    let r = cli(&[
        "sheet",
        s(&p2),
        "--clip",
        "Idle/Walk",
        "--out",
        s(&swapped),
        "--no-trim",
        "--palette-swap",
        s(&from),
        s(&to),
    ]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let sw = Image::from_png(&fs::read(&swapped).unwrap()).unwrap();
    assert_ne!(sw, a);
    assert!(
        sw.data.chunks(4).any(|p| p == [0, 255, 0, 255]),
        "swapped colour present"
    );
    assert!(
        !sw.data.chunks(4).any(|p| p == [200, 40, 40, 255]),
        "old colour gone"
    );
}

#[test]
fn gif_decodes() {
    let (t, p2) = project("hero_project");
    let out = t.path().join("walk.gif");
    let r = cli(&["gif", s(&p2), "--clip", "Idle/Walk", "--out", s(&out)]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let bytes = fs::read(&out).unwrap();
    assert!(bytes.starts_with(b"GIF8"));
    let mut dec = gif::DecodeOptions::new()
        .read_info(bytes.as_slice())
        .unwrap();
    let mut frames = 0;
    while dec.read_next_frame().unwrap().is_some() {
        frames += 1;
    }
    assert!(frames >= 1);
    // Unknown clip: usage error.
    let r = cli(&["gif", s(&p2), "--clip", "nope", "--out", s(&out)]);
    assert_eq!(r.code, 2);
}

#[test]
fn flatten_writes_drawn_cels() {
    let (t, hero) = project("hero_project");
    let out = t.path().join("cels");
    let r = cli(&["flatten", s(&hero), "--out", s(&out)]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let index: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out.join("index.json")).unwrap()).unwrap();
    let cels = index["cels"].as_array().unwrap();
    assert_eq!(cels.len(), 1, "{index}");
    let file = cels[0]["file"].as_str().unwrap();
    let img = Image::from_png(&fs::read(out.join(file)).unwrap()).unwrap();
    assert_eq!(
        [img.width, img.height],
        [
            cels[0]["size"][0].as_u64().unwrap() as u32,
            cels[0]["size"][1].as_u64().unwrap() as u32
        ]
    );
}

#[test]
fn import_png_then_reimport_picks_up_changes() {
    let (t, p2) = project("p2_project");
    let before = load_project(&p2).unwrap().doc;
    let src = t.path().join("ext/badge.png");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    fs::write(&src, art(8, 8)).unwrap();

    let r = cli(&["import", s(&p2), s(&src), "--origin", "center"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let after = load_project(&p2).unwrap();
    assert!(
        after.report.validation.is_empty(),
        "{:?}",
        after.report.validation
    );
    assert!(
        after
            .doc
            .assets
            .values()
            .any(|a| a.path == "assets/source/badge.png")
    );
    assert!(after.doc.assets.len() > before.assets.len());
    let sk = after.doc.skeletons.values().next().unwrap();
    assert!(sk.slots.len() > before.skeletons.values().next().unwrap().slots.len());
    assert_eq!(
        fs::read(p2.join("assets/source/badge.png")).unwrap(),
        art(8, 8)
    );

    // Importing the same file again refreshes instead of duplicating.
    let slots = sk.slots.len();
    let r = cli(&["import", s(&p2), s(&src)]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("already imported"), "{}", r.out);
    assert_eq!(
        load_project(&p2)
            .unwrap()
            .doc
            .skeletons
            .values()
            .next()
            .unwrap()
            .slots
            .len(),
        slots
    );

    // The external file changes; reimport copies it into the project.
    fs::write(&src, art(16, 16)).unwrap();
    let r = cli(&["reimport", s(&p2)]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(
        fs::read(p2.join("assets/source/badge.png")).unwrap(),
        art(16, 16)
    );
    assert_eq!(cli(&["check", s(&p2)]).code, 0);

    // Bad input.
    let txt = t.path().join("x.txt");
    fs::write(&txt, "x").unwrap();
    assert_eq!(cli(&["import", s(&p2), s(&txt)]).code, 2);
    assert_eq!(cli(&["import", s(&p2), "/no/such.png"]).code, 2);
}

#[test]
fn reimport_without_sources_is_a_no_op() {
    let (_t, p2) = project("p2_project");
    let r = cli(&["reimport", s(&p2)]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("no linked sources"));
}

#[test]
fn watch_once_exports_without_watching() {
    let (t, p2) = project("p2_project");
    let out = t.path().join("live");
    let r = cli(&["watch", s(&p2), "--out", s(&out), "--once"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        out.join("p2_fixture.json").is_file(),
        "{:?}",
        fs::read_dir(&out).unwrap().collect::<Vec<_>>()
    );
}

fn open_journal(dir: &Path) {
    // The editor's crash-recovery journal; dropped, but the file stays.
    petunia_format::Journal::create(dir).unwrap();
    assert!(petunia_format::read_journal(dir).unwrap().is_some());
}

const JOURNAL_REFUSAL: &str = "close the editor or pass --force";

#[test]
fn check_fix_keeps_the_journal_and_force_overrides() {
    let (_t, hero) = project("hero_project");
    open_journal(&hero);
    let r = cli(&["check", s(&hero), "--fix"]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.err.contains(JOURNAL_REFUSAL), "{}", r.err);
    assert!(
        petunia_format::read_journal(&hero).unwrap().is_some(),
        "journal survived"
    );
    assert_eq!(cli(&["check", s(&hero), "--strict"]).code, 1, "not fixed");
    let r = cli(&["check", s(&hero), "--fix", "--force"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("fixed 1 problem"), "{}", r.out);
}

#[test]
fn import_and_reimport_refuse_while_a_journal_exists() {
    let (t, p2) = project("p2_project");
    let src = t.path().join("ext/badge.png");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    fs::write(&src, art(8, 8)).unwrap();
    open_journal(&p2);
    let r = cli(&["import", s(&p2), s(&src)]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.err.contains(JOURNAL_REFUSAL), "{}", r.err);
    assert!(!p2.join("assets/source/badge.png").exists());
    assert!(petunia_format::read_journal(&p2).unwrap().is_some());

    let r = cli(&["import", s(&p2), s(&src), "--force"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    open_journal(&p2);
    fs::write(&src, art(16, 16)).unwrap();
    let r = cli(&["reimport", s(&p2)]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.err.contains(JOURNAL_REFUSAL), "{}", r.err);
    assert_eq!(
        fs::read(p2.join("assets/source/badge.png")).unwrap(),
        art(8, 8),
        "nothing copied"
    );
    assert!(petunia_format::read_journal(&p2).unwrap().is_some());
    assert_eq!(cli(&["reimport", s(&p2), "--force"]).code, 0);
}

#[test]
fn watch_does_not_refresh_sources_while_a_journal_exists() {
    let (t, p2) = project("p2_project");
    let src = t.path().join("ext/badge.png");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    fs::write(&src, art(8, 8)).unwrap();
    assert_eq!(cli(&["import", s(&p2), s(&src)]).code, 0);
    fs::write(&src, art(16, 16)).unwrap();
    open_journal(&p2);
    let out = t.path().join("live");
    let r = cli(&["watch", s(&p2), "--out", s(&out), "--once"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("exporting the project as it is on disk"));
    assert!(out.join("p2_fixture.json").is_file());
    assert_eq!(
        fs::read(p2.join("assets/source/badge.png")).unwrap(),
        art(8, 8)
    );
    assert!(petunia_format::read_journal(&p2).unwrap().is_some());
}

#[test]
fn saving_is_refused_when_a_file_failed_to_load() {
    let (t, p2) = project("p2_project");
    let clip = fs::read_dir(p2.join("clips"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    fs::write(clip.path(), "not ron at all {{{").unwrap();
    let src = t.path().join("badge.png");
    fs::write(&src, art(8, 8)).unwrap();
    let r = cli(&["import", s(&p2), s(&src)]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.err.contains("could not be loaded"), "{}", r.err);
    assert!(!p2.join("assets/source/badge.png").exists());
}

#[test]
fn watch_once_exit_codes_follow_the_cycle() {
    let (t, p2) = project("p2_project");
    let out = t.path().join("live");
    let r = cli(&[
        "watch",
        s(&p2),
        "--out",
        s(&out),
        "--once",
        "--skeleton",
        "nope",
    ]);
    assert_eq!(r.code, 2, "export failure: {}{}", r.out, r.err);
    let clip = fs::read_dir(p2.join("clips"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    fs::write(clip.path(), "broken {{{").unwrap();
    let r = cli(&["watch", s(&p2), "--out", s(&out), "--once"]);
    assert_eq!(r.code, 1, "invalid project: {}{}", r.out, r.err);
}

#[test]
fn out_may_not_contain_the_project() {
    let (t, p2) = project("p2_project");
    for out in [
        p2.clone(),
        t.path().to_path_buf(),
        p2.join("..").join("p2_project"),
    ] {
        let r = cli(&["export", s(&p2), "--out", s(&out)]);
        assert_eq!(r.code, 2, "{out:?}: {}{}", r.out, r.err);
        assert!(r.err.contains("--out"), "{}", r.err);
        let r = cli(&["watch", s(&p2), "--out", s(&out), "--once"]);
        assert_eq!(r.code, 2, "{out:?}: {}{}", r.out, r.err);
    }
    // A new folder inside the project is fine.
    let r = cli(&["export", s(&p2), "--out", s(&p2.join("build/new"))]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
}

#[test]
fn import_into_a_named_skeleton() {
    let (t, p2) = project("p2_project");
    let src = t.path().join("badge.png");
    fs::write(&src, art(8, 8)).unwrap();
    let r = cli(&["import", s(&p2), s(&src), "--skeleton", "nope"]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    let name = load_project(&p2)
        .unwrap()
        .doc
        .skeletons
        .values()
        .next()
        .unwrap()
        .name
        .clone();
    let r = cli(&["import", s(&p2), s(&src), "--skeleton", &name]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
}
