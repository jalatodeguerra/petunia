#![allow(clippy::cloned_ref_to_slice_refs)]
mod common;
use common::*;

use petunia_bake::*;
use petunia_core::time::Ticks;

fn scene(f: &Fixture) -> Scene {
    Scene::new(&f.doc, f.sk, &f.images).unwrap()
}

fn render(f: &Fixture, id: petunia_core::id::ClipId, opts: &RenderOptions) -> RenderedClip {
    let s = scene(f);
    let c = s.compile_clip(&f.doc.clips[&id]).unwrap();
    render_clip(&s, &c, opts).unwrap()
}

/// Rebuild each frame from the sheet through the atlas and compare with what was rendered.
fn assert_sheet_reproduces(sheet: &SpriteSheet, clips: &[RenderedClip]) {
    let mut i = 0;
    for clip in clips {
        for fr in &clip.frames {
            let a = &sheet.atlas.frames[i];
            let mut img = Image::new(a.source_size.0, a.source_size.1);
            let part = sheet.image.crop(a.rect);
            img.blit(&part, a.sprite_source.x, a.sprite_source.y);
            assert_eq!(img, fr.image, "frame {} ({})", i, a.name);
            i += 1;
        }
    }
    assert_eq!(i, sheet.atlas.frames.len());
}

#[test]
fn grid_sheet_rects_durations_and_tags() {
    let f = fixture();
    let wave = render(&f, f.wave, &RenderOptions::default());
    let opts = SheetOptions {
        layout: Layout::Grid {
            columns: Some(2),
            rows: None,
        },
        padding: 0,
        ..Default::default()
    };
    let sheet = pack_sheet(&[wave.clone()], &opts).unwrap();
    assert_eq!((sheet.image.width, sheet.image.height), (32, 24));
    let rects: Vec<_> = sheet
        .atlas
        .frames
        .iter()
        .map(|f| (f.rect.x, f.rect.y, f.rect.w, f.rect.h))
        .collect();
    assert_eq!(
        rects,
        vec![
            (0, 0, 16, 12),
            (16, 0, 16, 12),
            (0, 12, 16, 12),
            (16, 12, 16, 12)
        ]
    );
    assert!(
        sheet
            .atlas
            .frames
            .iter()
            .all(|f| f.duration_ms == 250 && !f.trimmed)
    );
    assert_eq!(
        sheet.atlas.tags,
        vec![FrameTag {
            name: "wave".into(),
            from: 0,
            to: 3,
            looping: true
        }]
    );
    assert_sheet_reproduces(&sheet, &[wave]);
    // Rows option and the default near-square grid.
    let w2 = render(&f, f.wave, &RenderOptions::default());
    let by_rows = pack_sheet(
        &[w2.clone()],
        &SheetOptions {
            layout: Layout::Grid {
                columns: None,
                rows: Some(1),
            },
            padding: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((by_rows.image.width, by_rows.image.height), (64, 12));
    let square = pack_sheet(
        &[w2],
        &SheetOptions {
            layout: Layout::Grid {
                columns: None,
                rows: None,
            },
            padding: 2,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((square.image.width, square.image.height), (34, 26));
}

#[test]
fn packed_sheet_trims_and_dedupes_identical_frames() {
    let f = fixture();
    let bob = render(&f, f.bob, &RenderOptions::default());
    let sheet = pack_sheet(&[bob.clone()], &SheetOptions::default()).unwrap();
    let fr = &sheet.atlas.frames;
    assert_eq!(fr.len(), 4);
    // Frames 0/2 and 1/3 are identical.
    assert_eq!(fr[0].rect, fr[2].rect);
    assert_eq!(fr[1].rect, fr[3].rect);
    assert_ne!(fr[0].rect, fr[1].rect);
    assert!(
        fr[0].trimmed,
        "frame 0 has empty rows where the arm is raised in frame 1"
    );
    assert!(!fr[1].trimmed, "frame 1 fills the union box");
    assert!(fr.iter().all(|f| f.duration_ms == 250));
    // Trimming left only the content: sprite_source is inside the 16x14 frame.
    let (w, h) = bob.frame_size();
    assert!(fr[0].rect.w <= w && fr[0].rect.h <= h);
    assert_eq!(fr[0].source_size, (w, h));
    assert_sheet_reproduces(&sheet, &[bob.clone()]);
    // Without dedupe the rects are all distinct and the sheet is not smaller.
    let no = pack_sheet(
        &[bob],
        &SheetOptions {
            dedupe: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_ne!(no.atlas.frames[0].rect, no.atlas.frames[2].rect);
    assert!(no.image.width * no.image.height >= sheet.image.width * sheet.image.height);
}

#[test]
fn several_clips_share_one_sheet_with_frame_tags() {
    let f = fixture();
    let wave = render(&f, f.wave, &RenderOptions::default());
    let flip = render(
        &f,
        f.flip,
        &RenderOptions {
            sampling: Sampling::DiscreteKeys,
            ..Default::default()
        },
    );
    let clips = [wave, flip];
    let sheet = pack_sheet(&clips, &SheetOptions::default()).unwrap();
    assert_eq!(sheet.atlas.frames.len(), 7);
    let tags: Vec<_> = sheet
        .atlas
        .tags
        .iter()
        .map(|t| (t.name.as_str(), t.from, t.to))
        .collect();
    assert_eq!(tags, vec![("wave", 0, 3), ("flip", 4, 6)]);
    let d: Vec<u32> = sheet.atlas.frames.iter().map(|f| f.duration_ms).collect();
    assert_eq!(d, vec![250, 250, 250, 250, 250, 500, 250]);
    assert_eq!(sheet.atlas.frames[4].name, "flip 0");
    assert_sheet_reproduces(&sheet, &clips);
    // The pivot is the world origin as a fraction of the source frame.
    let (ox, oy) = clips[0].origin_px();
    let (w, h) = clips[0].frame_size();
    assert_eq!(
        sheet.atlas.frames[0].pivot,
        (ox as f64 / w as f64, oy as f64 / h as f64)
    );
}

#[test]
fn padding_and_extrude_keep_frames_apart_and_replicate_edges() {
    let f = fixture();
    let wave = render(&f, f.wave, &RenderOptions::default());
    let sheet = pack_sheet(
        &[wave.clone()],
        &SheetOptions {
            padding: 3,
            extrude: 1,
            border: 2,
            ..Default::default()
        },
    )
    .unwrap();
    let fr = &sheet.atlas.frames;
    for (i, a) in fr.iter().enumerate() {
        // Edge pixel replicated one pixel outwards on each side.
        let (x, y) = (a.rect.x as u32, a.rect.y as u32);
        assert_eq!(
            sheet.image.pixel(x - 1, y),
            sheet.image.pixel(x, y),
            "left extrude of frame {i}"
        );
        let (r, b) = (x + a.rect.w - 1, y + a.rect.h - 1);
        assert_eq!(sheet.image.pixel(r + 1, b), sheet.image.pixel(r, b));
        assert_eq!(sheet.image.pixel(r, b + 1), sheet.image.pixel(r, b));
        for (j, o) in fr.iter().enumerate().skip(i + 1) {
            // Rects plus their extrude ring and padding never overlap.
            let sep_x = a.rect.x + a.rect.w as i32 + 5 <= o.rect.x
                || o.rect.x + o.rect.w as i32 + 5 <= a.rect.x;
            let sep_y = a.rect.y + a.rect.h as i32 + 5 <= o.rect.y
                || o.rect.y + o.rect.h as i32 + 5 <= a.rect.y;
            assert!(sep_x || sep_y, "frames {i} and {j} too close");
        }
        assert!(a.rect.x >= 3 && a.rect.y >= 3, "border 2 + extrude 1");
    }
    assert_sheet_reproduces(&sheet, &[wave]);
}

#[test]
fn power_of_two_and_size_limit() {
    let f = fixture();
    let wave = render(&f, f.wave, &RenderOptions::default());
    let p = pack_sheet(
        &[wave.clone()],
        &SheetOptions {
            power_of_two: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(p.image.width.is_power_of_two() && p.image.height.is_power_of_two());
    let err = pack_sheet(
        &[wave],
        &SheetOptions {
            max_size: Some(8),
            ..Default::default()
        },
    );
    assert!(matches!(err, Err(BakeError::TooLarge(_))));
}

#[test]
fn atlas_json_has_the_aseprite_shapes_and_keeps_order() {
    let f = fixture();
    let wave = render(&f, f.wave, &RenderOptions::default());
    let flip = render(
        &f,
        f.flip,
        &RenderOptions {
            sampling: Sampling::DiscreteKeys,
            ..Default::default()
        },
    );
    // Eleven-plus frames would reorder under alphabetical keys ("w 10" < "w 2").
    let mut many = wave.clone();
    many.frames = (0..12).map(|_| wave.frames[0].clone()).collect();
    for (i, fr) in many.frames.iter_mut().enumerate() {
        fr.start = Ticks::from_ms(i as i64 * 10);
        fr.end = Ticks::from_ms(i as i64 * 10 + 10);
    }
    let sheet = pack_sheet(
        &[many, flip],
        &SheetOptions {
            image_name: "hero.png".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let hash = sheet.atlas.to_json_hash();
    let v: serde_json::Value = serde_json::from_str(&hash).unwrap();
    let pos = |k: &str| hash.find(&format!("\"{k}\": {{")).unwrap();
    assert!(
        pos("wave 2") < pos("wave 10"),
        "insertion order, not alphabetical"
    );
    assert!(pos("wave 11") < pos("flip 0"));
    let f0 = &v["frames"]["wave 0"];
    assert_eq!(f0["duration"], 10);
    assert_eq!(f0["rotated"], false);
    assert!(f0["frame"]["w"].is_u64() && f0["sourceSize"]["h"].is_u64());
    assert!(f0["spriteSourceSize"].is_object() && f0["pivot"]["x"].is_f64());
    assert_eq!(v["meta"]["image"], "hero.png");
    assert_eq!(v["meta"]["size"]["w"], sheet.image.width);
    assert_eq!(v["meta"]["frameTags"][1]["name"], "flip");
    assert_eq!(v["meta"]["frameTags"][1]["from"], 12);
    assert_eq!(v["meta"]["frameTags"][1]["direction"], "forward");

    let arr: serde_json::Value = serde_json::from_str(&sheet.atlas.to_json_array()).unwrap();
    let a = arr["frames"].as_array().unwrap();
    assert_eq!(a.len(), 15);
    assert_eq!(a[12]["filename"], "flip 0");
    assert_eq!(a[13]["duration"], 500);
}

#[test]
fn sheet_output_is_byte_identical_across_runs() {
    let f = fixture();
    let make = || {
        let wave = render(&f, f.wave, &RenderOptions::default());
        let bob = render(&f, f.bob, &RenderOptions::default());
        let s = pack_sheet(&[wave, bob], &SheetOptions::default()).unwrap();
        (
            s.image.to_png().unwrap(),
            s.atlas.to_json_hash(),
            s.atlas.to_json_array(),
        )
    };
    assert_eq!(make(), make());
    let (png, ..) = make();
    let back = Image::from_png(&png).unwrap();
    let s = pack_sheet(
        &[
            render(&f, f.wave, &RenderOptions::default()),
            render(&f, f.bob, &RenderOptions::default()),
        ],
        &SheetOptions::default(),
    )
    .unwrap();
    assert_eq!(back, s.image);
}

// ------------------------------------------------------------------ GIF

fn decode(bytes: &[u8]) -> (Vec<gif::Frame<'static>>, (u16, u16), Option<Vec<u8>>) {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    let mut d = opts.read_info(std::io::Cursor::new(bytes)).unwrap();
    let size = (d.width(), d.height());
    let pal = d.global_palette().map(|p| p.to_vec());
    let mut frames = Vec::new();
    while let Some(fr) = d.read_next_frame().unwrap() {
        frames.push(fr.clone());
    }
    (frames, size, pal)
}

#[test]
fn gif_has_one_frame_per_frame_with_exact_palette_and_delays() {
    let f = fixture();
    let wave = render(&f, f.wave, &RenderOptions::default());
    let bytes = encode_gif(&wave, &GifOptions::default()).unwrap();
    assert_eq!(&bytes[..6], b"GIF89a");
    let (frames, size, pal) = decode(&bytes);
    assert_eq!(size, (16, 12));
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|f| f.delay == 25));
    // Exact palette: red, blue, green plus transparent. Colours are sorted, transparent last.
    let pal = pal.unwrap();
    let rgb: Vec<[u8; 3]> = pal.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
    assert_eq!(&rgb[..3], &[[0, 0, 255], [0, 255, 0], [255, 0, 0]]);
    let t = frames[0].transparent.expect("transparency used");
    assert_eq!(t, 3);
    // Decode frame 0 and compare pixel by pixel against the render.
    for (fr, src) in frames.iter().zip(&wave.frames) {
        for y in 0..12u32 {
            for x in 0..16u32 {
                let idx = fr.buffer[(y * 16 + x) as usize];
                let px = src.image.pixel(x, y);
                if px[3] == 0 {
                    assert_eq!(idx, t);
                } else {
                    let c = &pal[idx as usize * 3..idx as usize * 3 + 3];
                    assert_eq!(c, &px[..3]);
                }
            }
        }
    }
}

fn clip_of_frames(images: Vec<Image>, ticks: &[(i64, i64)]) -> RenderedClip {
    RenderedClip {
        name: "t".into(),
        looping: true,
        frames: images
            .into_iter()
            .zip(ticks)
            .map(|(image, (s, e))| RenderedFrame {
                image,
                start: Ticks(*s),
                end: Ticks(*e),
            })
            .collect(),
        bounds: WorldRect {
            left: 0,
            top: 2,
            width: 2,
            height: 2,
        },
        scale: 1,
    }
}

#[test]
fn gif_delays_accumulate_rounding_error() {
    // 30 frames of 1/30 s (200 ticks = 3.33 cs): total must be exactly 100 cs.
    let imgs: Vec<Image> = (0..30)
        .map(|i| Image::solid(2, 2, [i as u8, 0, 0, 255]))
        .collect();
    let ticks: Vec<(i64, i64)> = (0..30).map(|i| (i * 200, i * 200 + 200)).collect();
    let bytes = encode_gif(&clip_of_frames(imgs, &ticks), &GifOptions::default()).unwrap();
    let (frames, ..) = decode(&bytes);
    let d: Vec<u16> = frames.iter().map(|f| f.delay).collect();
    assert_eq!(d.len(), 30);
    assert_eq!(d.iter().map(|&x| x as u32).sum::<u32>(), 100);
    assert!(d.iter().all(|&x| x == 3 || x == 4));
    // Uneven Aseprite-style durations: 83 ms, 17 ms -> 8 cs, 2 cs.
    let imgs = vec![Image::solid(2, 2, RED), Image::solid(2, 2, BLUE)];
    let ticks = [(0, 83 * 6), (83 * 6, 100 * 6)];
    let (frames, ..) =
        decode(&encode_gif(&clip_of_frames(imgs, &ticks), &GifOptions::default()).unwrap());
    assert_eq!(
        frames.iter().map(|f| f.delay).collect::<Vec<_>>(),
        vec![8, 2]
    );
}

#[test]
fn gif_quantises_when_there_are_more_than_256_colours() {
    let mut img = Image::new(32, 32);
    for y in 0..32u32 {
        for x in 0..32u32 {
            img.set_pixel(
                x,
                y,
                [(x * 8) as u8, (y * 8) as u8, ((x + y) * 4) as u8, 255],
            );
        }
    }
    let clip = clip_of_frames(vec![img.clone()], &[(0, 600)]);
    let clip = RenderedClip {
        bounds: WorldRect {
            left: 0,
            top: 32,
            width: 32,
            height: 32,
        },
        ..clip
    };
    let a = encode_gif(&clip, &GifOptions::default()).unwrap();
    let b = encode_gif(&clip, &GifOptions::default()).unwrap();
    assert_eq!(a, b, "deterministic");
    let (frames, _, pal) = decode(&a);
    let pal = pal.unwrap();
    assert_eq!(pal.len() / 3, 256);
    assert_eq!(frames.len(), 1);
    // Every pixel is close to its original colour.
    let mut worst = 0i32;
    for y in 0..32u32 {
        for x in 0..32u32 {
            let i = frames[0].buffer[(y * 32 + x) as usize] as usize;
            let p = img.pixel(x, y);
            for c in 0..3 {
                worst = worst.max((pal[i * 3 + c] as i32 - p[c] as i32).abs());
            }
        }
    }
    assert!(worst <= 24, "worst channel error {worst}");
}

#[test]
fn gif_output_is_byte_identical_across_runs_and_scales() {
    let f = fixture();
    let opts = RenderOptions {
        scale: 2,
        ..Default::default()
    };
    let a = encode_gif(&render(&f, f.wave, &opts), &GifOptions::default()).unwrap();
    let b = encode_gif(&render(&f, f.wave, &opts), &GifOptions::default()).unwrap();
    assert_eq!(a, b);
    let (_, size, _) = decode(&a);
    assert_eq!(size, (32, 24));
}
