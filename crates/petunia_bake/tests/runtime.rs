mod common;
use common::*;

use petunia_bake::*;
use petunia_core::id::SkinId;
use petunia_core::math::Transform2D;
use petunia_core::runtime::CompiledAttachmentKind;
use petunia_core::runtime_format::v2;
use petunia_core::skeleton::Skin;

const SKIN_GREEN: [u8; 4] = [10, 200, 30, 255];

/// Rebuild a region's original image from the exported page, as a runtime would.
fn region_pixels(ex: &RuntimeExport, i: usize) -> Image {
    let r = &ex.file.atlas.regions[i];
    let page = Image::from_png(&ex.pages[r.page as usize].bytes).unwrap();
    let mut img = Image::new(r.original_size[0], r.original_size[1]);
    let part = page.crop(Rect::new(
        r.rect[0] as i32,
        r.rect[1] as i32,
        r.rect[2],
        r.rect[3],
    ));
    img.blit(&part, r.trim_offset[0], r.trim_offset[1]);
    img
}

#[test]
fn runtime_json_round_trips_through_load_json() {
    let f = fixture();
    let ex = export_runtime(
        &f.doc,
        f.sk,
        None,
        &f.images,
        &RuntimeExportOptions {
            name: "hero".into(),
            include_bone_ids: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ex.json_path, "hero.json");
    assert_eq!(ex.pages.len(), 1);
    assert_eq!(ex.pages[0].path, "hero.atlas.png");
    assert_eq!(ex.file.atlas.pages[0].image_path, "hero.atlas.png");

    let (rig, clips) = v2::load_json(&ex.json).unwrap();
    assert_eq!(rig.name, "hero");
    assert_eq!(rig.bones.len(), 2);
    assert_eq!(rig.slots.len(), 3);
    let mut names: Vec<_> = clips.iter().map(|c| c.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["bob", "flip", "wave"]);
    assert_eq!(clips.len(), 3);

    // The loaded rig equals the compiled one (minus the id tables) and re-serialises identically.
    let scene = Scene::new(&f.doc, f.sk, &f.images).unwrap();
    assert_eq!(rig.bones, scene.rig.bones);
    assert_eq!(rig.draw_order, scene.rig.draw_order);
    let again = v2::to_json(&v2::parse_json(&ex.json).unwrap());
    assert_eq!(again, ex.json);
    assert_eq!(ex.file.bone_ids.as_ref().unwrap().len(), 2);
}

#[test]
fn every_region_can_be_recovered_from_the_atlas() {
    let f = fixture();
    let ex = export_runtime(&f.doc, f.sk, None, &f.images, &Default::default()).unwrap();
    let scene = Scene::new(&f.doc, f.sk, &f.images).unwrap();
    assert_eq!(ex.file.atlas.regions.len(), scene.regions.len());
    assert_eq!(scene.regions.len(), 5, "body, arm and three cels");
    for (i, r) in scene.regions.iter().enumerate() {
        assert_eq!(region_pixels(&ex, i), r.image, "region {i}");
    }
    // Every attachment region exists in the atlas.
    let (rig, _) = v2::load_json(&ex.json).unwrap();
    for a in &rig.attachments {
        match &a.kind {
            CompiledAttachmentKind::Sprite { region, .. } => {
                assert!((*region as usize) < ex.file.atlas.regions.len())
            }
            CompiledAttachmentKind::Sequence { cels } => {
                for c in cels {
                    assert!((c.region as usize) < ex.file.atlas.regions.len())
                }
            }
            CompiledAttachmentKind::Mesh(m) => {
                assert!((m.region as usize) < ex.file.atlas.regions.len())
            }
            CompiledAttachmentKind::Hitbox { .. } => {}
        }
    }
}

#[test]
fn clip_selection_trimming_and_dedupe() {
    let mut f = fixture();
    // Two sprites with identical pixels share one rectangle but keep separate regions.
    let twin = f.doc.assets.keys().copied().next().unwrap();
    let copy = f.images.0[&twin].clone();
    let other = f.doc.assets.keys().copied().nth(1).unwrap();
    f.images.insert(other, copy);
    // And a sprite with transparent borders gets trimmed.
    let mut bordered = Image::new(6, 6);
    bordered.blit(&Image::solid(2, 2, RED), 2, 3);
    f.images.insert(f.body_asset, bordered);

    let ex = export_runtime(
        &f.doc,
        f.sk,
        Some(&[f.wave]),
        &f.images,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(ex.file.clips.len(), 1);
    assert_eq!(ex.file.clips[0].name, "wave");
    let scene = Scene::new(&f.doc, f.sk, &f.images).unwrap();
    for (i, r) in scene.regions.iter().enumerate() {
        assert_eq!(region_pixels(&ex, i), r.image);
    }
    // The bordered body: stored 2x2, offset (2, 3), original 6x6.
    let body_region = match &scene.rig.attachments
        [scene.rig.slots[0].default_attachment.unwrap() as usize]
        .kind
    {
        CompiledAttachmentKind::Sprite { region, .. } => *region as usize,
        _ => unreachable!(),
    };
    let r = &ex.file.atlas.regions[body_region];
    assert_eq!((r.rect[2], r.rect[3]), (2, 2));
    assert_eq!(r.trim_offset, [2, 3]);
    assert_eq!(r.original_size, [6, 6]);
    assert!(!r.rotated);
    // Selecting a clip of another skeleton or an unknown clip fails.
    let ghost = petunia_core::id::ClipId::from_u64(77);
    assert!(matches!(
        export_runtime(&f.doc, f.sk, Some(&[ghost]), &f.images, &Default::default()),
        Err(BakeError::MissingClip(_))
    ));
}

#[test]
fn identical_images_share_a_rect_and_pages_split_at_the_limit() {
    let f = fixture();
    let ex = export_runtime(&f.doc, f.sk, None, &f.images, &Default::default()).unwrap();
    // Nothing here is identical (5 distinct colours): 5 distinct rects.
    let rects: std::collections::BTreeSet<_> = ex
        .file
        .atlas
        .regions
        .iter()
        .map(|r| (r.page, r.rect))
        .collect();
    assert_eq!(rects.len(), 5);

    let mut g = fixture();
    let a = g.doc.assets.keys().copied().next().unwrap();
    let b = g.doc.assets.keys().copied().nth(1).unwrap();
    let img = g.images.0[&a].clone();
    g.images.insert(b, img);
    let ex = export_runtime(&g.doc, g.sk, None, &g.images, &Default::default()).unwrap();
    let rects: std::collections::BTreeSet<_> = ex
        .file
        .atlas
        .regions
        .iter()
        .map(|r| (r.page, r.rect))
        .collect();
    assert_eq!(rects.len(), 4, "two equal images share a rectangle");

    // A tiny page limit forces several pages; every region still round-trips.
    let ex = export_runtime(
        &f.doc,
        f.sk,
        None,
        &f.images,
        &RuntimeExportOptions {
            max_page_size: 8,
            padding: 0,
            extrude: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(ex.pages.len() > 1);
    assert_eq!(ex.pages[1].path, "skeleton.atlas1.png");
    let scene = Scene::new(&f.doc, f.sk, &f.images).unwrap();
    for (i, r) in scene.regions.iter().enumerate() {
        assert_eq!(region_pixels(&ex, i), r.image, "region {i}");
    }
    v2::load_json(&ex.json).unwrap();
    // An image larger than a page is an error.
    assert!(matches!(
        export_runtime(
            &f.doc,
            f.sk,
            None,
            &f.images,
            &RuntimeExportOptions {
                max_page_size: 3,
                padding: 0,
                extrude: 0,
                ..Default::default()
            }
        ),
        Err(BakeError::TooLarge(_))
    ));
}

#[test]
fn export_is_deterministic_and_writes_files() {
    let f = fixture();
    let opts = RuntimeExportOptions::default();
    let a = export_runtime(&f.doc, f.sk, None, &f.images, &opts).unwrap();
    let b = export_runtime(&f.doc, f.sk, None, &f.images, &opts).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.json, b.json);
    let dir = std::env::temp_dir().join(format!("petunia_bake_export_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    a.write_to_dir(&dir).unwrap();
    let json = std::fs::read_to_string(dir.join("skeleton.json")).unwrap();
    assert_eq!(json, a.json);
    let png = std::fs::read(dir.join("skeleton.atlas.png")).unwrap();
    assert_eq!(png, a.pages[0].bytes);
    // Atomic writes leave no temporary files, and a second export replaces the first.
    a.write_to_dir(&dir).unwrap();
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(matches!(
        export_runtime(
            &f.doc,
            f.sk,
            None,
            &f.images,
            &RuntimeExportOptions {
                name: "../x".into(),
                ..Default::default()
            }
        ),
        Err(BakeError::Invalid(_))
    ));
}

#[test]
fn project_folder_round_trip_with_dir_images() {
    let f = fixture();
    let dir = std::env::temp_dir().join(format!("petunia_bake_project_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    for (id, a) in &f.doc.assets {
        std::fs::write(dir.join(&a.path), f.images.0[id].to_png().unwrap()).unwrap();
    }
    petunia_format::save_project(&f.doc, &dir).unwrap();
    let loaded = petunia_format::load_project(&dir).unwrap();
    let src = DirImages::new(&dir, &loaded.doc);
    let sk = *loaded.doc.skeletons.keys().next().unwrap();
    let from_disk = Scene::new(&loaded.doc, sk, &src).unwrap();
    let from_mem = Scene::new(&f.doc, f.sk, &f.images).unwrap();
    assert_eq!(from_disk.regions.len(), from_mem.regions.len());
    for (a, b) in from_disk.regions.iter().zip(&from_mem.regions) {
        assert_eq!(a.image, b.image);
    }
    // Paths that leave the folder are refused.
    let mut evil = loaded.doc.clone();
    let id = *evil.assets.keys().next().unwrap();
    evil.assets.get_mut(&id).unwrap().path = "../secret.png".into();
    assert!(DirImages::new(&dir, &evil).load(id).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn binary_export_loads_like_the_json_and_is_smaller() {
    use petunia_core::runtime_format::bin;
    let f = fixture();
    let export = |format| {
        export_runtime(
            &f.doc,
            f.sk,
            None,
            &f.images,
            &RuntimeExportOptions {
                name: "hero".into(),
                include_bone_ids: true,
                format,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let json_only = export(RuntimeFormat::Json);
    let bin_only = export(RuntimeFormat::Binary);
    let both = export(RuntimeFormat::Both);

    let paths = |e: &RuntimeExport| e.files().into_iter().map(|f| f.path).collect::<Vec<_>>();
    assert_eq!(paths(&json_only), ["hero.json", "hero.atlas.png"]);
    assert_eq!(paths(&bin_only), ["hero.bin", "hero.atlas.png"]);
    assert_eq!(paths(&both), ["hero.json", "hero.bin", "hero.atlas.png"]);
    // Same pages and deterministic bytes whichever format is asked for.
    assert_eq!(bin_only.pages, json_only.pages);
    assert_eq!(bin_only.binary, both.binary);

    let from_json = petunia_core::runtime_format::load_file_json(&both.json).unwrap();
    let from_bin = bin::load_bin(&both.binary).unwrap();
    assert_eq!(from_bin.rig, from_json.rig);
    assert_eq!(from_bin.clips, from_json.clips);
    assert_eq!(from_bin.atlas, from_json.atlas);
    assert_eq!(from_bin.ids, from_json.ids);
    // The ID table has the clips too, in export order.
    let ids = from_bin.ids.unwrap();
    assert_eq!(ids.clips.len(), 3);
    assert_eq!(ids.bones.len(), 2);
    assert_eq!(ids.slots.len(), 3);
    assert!(
        both.binary.len() * 3 < both.json.len(),
        "binary is much smaller"
    );
}

#[test]
fn write_to_dir_writes_only_the_chosen_formats() {
    let f = fixture();
    let dir = std::env::temp_dir().join(format!("petunia_bake_fmt_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ex = export_runtime(
        &f.doc,
        f.sk,
        None,
        &f.images,
        &RuntimeExportOptions {
            name: "hero".into(),
            format: RuntimeFormat::Binary,
            ..Default::default()
        },
    )
    .unwrap();
    ex.write_to_dir(&dir).unwrap();
    assert!(dir.join("hero.bin").exists());
    assert!(!dir.join("hero.json").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn non_default_skin_images_get_atlas_regions() {
    use petunia_core::id::{AssetId, SkinId};
    use petunia_core::math::Transform2D;
    use petunia_core::skeleton::{Attachment, Skin};
    let mut f = fixture();
    // A skin that swaps the body sprite for a new image, and adds an attachment of its own.
    let green: AssetId = f.ids.mint();
    f.images.insert(green, Image::solid(6, 4, SKIN_GREEN));
    let skin_id: SkinId = f.ids.mint();
    let body_att = {
        let sk = &f.doc.skeletons[&f.sk];
        let d = &sk.skins[&sk.default_skin];
        d.attachments
            .keys()
            .find(|(s, _)| *s == f.body_slot)
            .copied()
            .unwrap()
    };
    let mut skin = Skin {
        name: "green".into(),
        attachments: Default::default(),
    };
    skin.attachments.insert(
        body_att,
        Attachment::Sprite {
            asset: green,
            region: None,
            pivot: glam::Vec2::new(3.0, 2.0),
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    f.doc
        .skeletons
        .get_mut(&f.sk)
        .unwrap()
        .skins
        .insert(skin_id, skin);
    let ex = export_runtime(
        &f.doc,
        f.sk,
        None,
        &f.images,
        &RuntimeExportOptions {
            name: "hero".into(),
            trim: false,
            ..Default::default()
        },
    )
    .unwrap();
    let (rig, _) = v2::load_json(&ex.json).unwrap();
    assert_eq!(rig.skins.len(), 1);
    assert_eq!(rig.skins[0].name, "green");
    let CompiledAttachmentKind::Sprite { region, .. } = rig.skins[0].attachments[0].payload.kind
    else {
        panic!("sprite expected");
    };
    // The swapped-in image is in the atlas, and is the green one (6x4), not a placeholder.
    let r = &ex.file.atlas.regions[region as usize];
    assert_eq!(r.original_size, [6, 4]);
    assert_eq!(region_pixels(&ex, region as usize).pixel(0, 0), SKIN_GREEN);
}

/// Add `skin` to the fixture's skeleton and return the body placeholder and the skin's id.
fn add_skin(f: &mut Fixture, skin: Skin) {
    let id: SkinId = f.ids.mint();
    f.doc
        .skeletons
        .get_mut(&f.sk)
        .unwrap()
        .skins
        .insert(id, skin);
}

#[test]
fn skin_only_meshes_keep_their_whole_image() {
    use petunia_core::id::AssetId;
    use petunia_core::skeleton::Attachment;
    let mut f = fixture();
    // A transparent 10x10 image with one opaque pixel in the middle: trimming would crop it.
    let tex: AssetId = f.ids.mint();
    let mut img = Image::new(10, 10);
    img.set_pixel(5, 5, [200, 0, 0, 255]);
    f.images.insert(tex, img);
    let body_att = {
        let sk = &f.doc.skeletons[&f.sk];
        let d = &sk.skins[&sk.default_skin];
        d.attachments
            .keys()
            .find(|(s, _)| *s == f.body_slot)
            .copied()
            .unwrap()
    };
    let mut skin = Skin {
        name: "meshy".into(),
        attachments: Default::default(),
    };
    let v = |x: f32, y: f32| glam::Vec2::new(x, y);
    skin.attachments.insert(
        body_att,
        Attachment::Mesh {
            asset: tex,
            region: None,
            vertices: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0)],
            uvs: vec![v(0.0, 1.0), v(1.0, 1.0), v(1.0, 0.0), v(0.0, 0.0)],
            indices: vec![0, 1, 2, 0, 2, 3],
            hull: 4,
            weights: Vec::new(),
            bind: None,
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    add_skin(&mut f, skin);
    let ex = export_runtime(&f.doc, f.sk, None, &f.images, &Default::default()).unwrap();
    let (rig, _) = v2::load_json(&ex.json).unwrap();
    let CompiledAttachmentKind::Mesh(m) = &rig.skins[0].attachments[0].payload.kind else {
        panic!("skin payload is a mesh");
    };
    let r = &ex.file.atlas.regions[m.region as usize];
    assert_eq!(r.trim_offset, [0, 0], "a skin's mesh region is not trimmed");
    assert_eq!(r.rect[2..], [10, 10]);
}

#[test]
fn skin_raster_cels_fold_their_tile_origin_into_the_offset() {
    use petunia_core::doc::{RasterImage, TileCoord, TileData};
    use petunia_core::id::{CelId, ImageId};
    use petunia_core::skeleton::{Attachment, Cel, CelSource};
    let mut f = fixture();
    // Tile (-1, 0): paint its last column, so the raster content starts at x = -1.
    let mut tile = TileData::transparent();
    tile.0[(63 * 4)..(63 * 4 + 4)].copy_from_slice(&[9, 8, 7, 255]);
    let mut raster = RasterImage::default();
    raster.tiles.insert(TileCoord { x: -1, y: 0 }, tile);
    let img: ImageId = f.ids.mint();
    f.doc.images.insert(img, raster);
    let cid: CelId = f.ids.mint();
    let mut skin = Skin {
        name: "drawn".into(),
        attachments: Default::default(),
    };
    skin.attachments.insert(
        (f.cel_slot, f.cel_att),
        Attachment::Sequence {
            cels: [(
                cid,
                Cel {
                    source: CelSource::Raster(img),
                    offset: glam::Vec2::new(20.0, 3.0),
                },
            )]
            .into(),
            local_transform: Transform2D::IDENTITY,
            import: None,
        },
    );
    add_skin(&mut f, skin);
    let scene = Scene::new(&f.doc, f.sk, &f.images).unwrap();
    let ex = export_runtime(&f.doc, f.sk, None, &f.images, &Default::default()).unwrap();
    let (rig, _) = v2::load_json(&ex.json).unwrap();
    let CompiledAttachmentKind::Sequence { cels } = &rig.skins[0].attachments[0].payload.kind
    else {
        panic!("skin payload is a sequence");
    };
    // Canonical order: the default skin's three cels, then the skin's own.
    let cel = cels.last().unwrap();
    let origin = scene.regions[cel.region as usize].origin;
    assert_ne!(origin, (0, 0), "the tile origin is not zero");
    assert_eq!(
        cel.offset,
        glam::Vec2::new(20.0 + origin.0 as f32, 3.0 + origin.1 as f32)
    );
}
