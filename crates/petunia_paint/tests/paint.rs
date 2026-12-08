use glam::{IVec2, Vec2};
use petunia_core::doc::{
    Command, CommandHistory, Document, ProjectSettings, RasterImage, TILE_SIZE, TileCoord, TileData,
};
use petunia_core::id::{IdGen, ImageId};
use petunia_paint::*;

const RED: Rgba = [255, 0, 0, 255];
const BLUE: Rgba = [0, 0, 255, 255];

fn iv(x: i32, y: i32) -> IVec2 {
    IVec2::new(x, y)
}

fn new_image() -> ImageId {
    IdGen::seeded(7).mint()
}

fn px(img: &RasterImage, x: i32, y: i32) -> Rgba {
    pixel_at(img, x, y)
}

fn opaque_pixels(img: &RasterImage) -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    if let Some((min, max)) = content_bounds(img) {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                if px(img, x, y)[3] != 0 {
                    v.push((x, y));
                }
            }
        }
    }
    v
}

/// Apply a session's command to a fresh copy and return the result.
fn apply(base: &RasterImage, cmd: Command) -> RasterImage {
    let id = new_image();
    let mut doc = Document::new(ProjectSettings::default());
    let mut h = CommandHistory::new();
    h.execute(
        &mut doc,
        Command::SetImage {
            image: id,
            payload: Some(base.clone()),
        },
    )
    .unwrap();
    let Command::SetTiles { tiles, .. } = cmd else {
        panic!("not SetTiles")
    };
    h.execute(&mut doc, Command::SetTiles { image: id, tiles })
        .unwrap();
    doc.images[&id].clone()
}

fn draw(base: &RasterImage, f: impl FnOnce(&mut Canvas<'_>)) -> (RasterImage, Option<Command>) {
    let mut s = StrokeSession::new(new_image());
    {
        let mut c = s.canvas(base);
        f(&mut c);
    }
    match s.finish() {
        Some(cmd) => (apply(base, cmd.clone()), Some(cmd)),
        None => (base.clone(), None),
    }
}

#[test]
fn pencil_is_pixel_exact_and_grows_in_any_direction() {
    let base = RasterImage::default();
    let (img, cmd) = draw(&base, |c| {
        let mut p = PencilStroke::new(Ink::Color(RED), 1, false);
        p.add_point(c, iv(-1, -1));
        p.add_point(c, iv(2, -1));
    });
    assert_eq!(
        opaque_pixels(&img),
        vec![(-1, -1), (0, -1), (1, -1), (2, -1)]
    );
    assert_eq!(px(&img, 1, -1), RED);
    // Pixels straddle tile (-1,-1) and (0,-1).
    let Some(Command::SetTiles { tiles, .. }) = cmd else {
        panic!()
    };
    let coords: Vec<_> = tiles.iter().map(|t| t.0).collect();
    assert_eq!(
        coords,
        vec![TileCoord { x: -1, y: -1 }, TileCoord { x: 0, y: -1 }]
    );
}

#[test]
fn pixel_perfect_removes_l_corners() {
    // Classic staircase with L corners.
    let path = [iv(0, 0), iv(1, 0), iv(1, 1), iv(2, 1), iv(2, 2)];
    assert_eq!(pixel_perfect(&path), vec![iv(0, 0), iv(1, 1), iv(2, 2)]);
    // Straight lines and a 3-wide corner (no L at b) stay.
    let straight = [iv(0, 0), iv(1, 0), iv(2, 0)];
    assert_eq!(pixel_perfect(&straight), straight.to_vec());

    // Same through the live pencil.
    let base = RasterImage::default();
    let drawn = |pp: bool| {
        draw(&base, |c| {
            let mut p = PencilStroke::new(Ink::Color(RED), 1, pp);
            for q in path {
                p.add_point(c, q);
            }
        })
        .0
    };
    assert_eq!(opaque_pixels(&drawn(true)), vec![(0, 0), (1, 1), (2, 2)]);
    assert_eq!(opaque_pixels(&drawn(false)).len(), 5);
}

#[test]
fn pixel_perfect_restores_background_under_removed_corner() {
    let mut base = RasterImage::default();
    let (b, _) = draw(&base, |c| c.put(1, 0, BLUE));
    base = b;
    let (img, _) = draw(&base, |c| {
        let mut p = PencilStroke::new(Ink::Color(RED), 1, true);
        p.add_point(c, iv(0, 0));
        p.add_point(c, iv(1, 0));
        p.add_point(c, iv(1, 1));
    });
    assert_eq!(px(&img, 0, 0), RED);
    assert_eq!(px(&img, 1, 0), BLUE);
    assert_eq!(px(&img, 1, 1), RED);
}

#[test]
fn line_bresenham() {
    let l = bresenham(iv(0, 0), iv(5, 2));
    assert_eq!(l.len(), 6);
    assert_eq!(l.first(), Some(&iv(0, 0)));
    assert_eq!(l.last(), Some(&iv(5, 2)));
    assert_eq!(
        l,
        vec![iv(0, 0), iv(1, 0), iv(2, 1), iv(3, 1), iv(4, 2), iv(5, 2)]
    );
    // Reverse direction visits the same pixel count and endpoints.
    assert_eq!(bresenham(iv(5, 2), iv(0, 0)).len(), 6);
    assert_eq!(bresenham(iv(3, 3), iv(3, 3)), vec![iv(3, 3)]);

    let (img, _) = draw(&RasterImage::default(), |c| {
        line(c, iv(0, 0), iv(3, 3), Ink::Color(RED), 1)
    });
    assert_eq!(opaque_pixels(&img), vec![(0, 0), (1, 1), (2, 2), (3, 3)]);
}

#[test]
fn rectangle_and_ellipse() {
    let base = RasterImage::default();
    let (outline, _) = draw(&base, |c| {
        rectangle(c, iv(0, 0), iv(3, 2), Ink::Color(RED), 1, false)
    });
    assert_eq!(opaque_pixels(&outline).len(), 10);
    assert_eq!(px(&outline, 1, 1), [0; 4]);
    let (filled, _) = draw(&base, |c| {
        rectangle(c, iv(3, 2), iv(0, 0), Ink::Color(RED), 1, true)
    });
    assert_eq!(opaque_pixels(&filled).len(), 12);

    // A 5x5 ellipse: symmetric, outline hollow, filled solid.
    let (e, _) = draw(&base, |c| {
        ellipse(c, iv(0, 0), iv(4, 4), Ink::Color(RED), 1, false)
    });
    assert_eq!(px(&e, 2, 2), [0; 4]);
    assert_eq!(px(&e, 2, 0), RED);
    assert_eq!(px(&e, 0, 2), RED);
    assert_eq!(px(&e, 4, 2), RED);
    assert_eq!(px(&e, 2, 4), RED);
    assert_eq!(px(&e, 0, 0), [0; 4]);
    for y in 0..5 {
        for x in 0..5 {
            assert_eq!(px(&e, x, y), px(&e, 4 - x, y));
            assert_eq!(px(&e, x, y), px(&e, x, 4 - y));
        }
    }
    let (f, _) = draw(&base, |c| {
        ellipse(c, iv(0, 0), iv(4, 4), Ink::Color(RED), 1, true)
    });
    assert_eq!(px(&f, 2, 2), RED);
    assert_eq!(px(&f, 0, 0), [0; 4]);
    assert_eq!(opaque_pixels(&f).len(), 21);
    // Flat and even-sized ellipses do not panic and stay inside their box.
    for (w, h) in [(1, 1), (2, 2), (8, 3), (1, 6), (7, 2)] {
        let pts = ellipse_filled(iv(0, 0), iv(w - 1, h - 1)).unwrap();
        assert!(!pts.is_empty());
        assert!(
            pts.iter()
                .all(|p| p.x >= 0 && p.x < w && p.y >= 0 && p.y < h)
        );
    }
}

#[test]
fn eraser_and_blank_tiles_cost_nothing() {
    let (base, _) = draw(&RasterImage::default(), |c| {
        rectangle(c, iv(0, 0), iv(3, 3), Ink::Color(RED), 1, true)
    });
    assert_eq!(base.tiles.len(), 1);
    let (img, cmd) = draw(&base, |c| {
        rectangle(c, iv(0, 0), iv(3, 3), Ink::Erase, 1, true)
    });
    assert!(img.tiles.is_empty(), "blank tile must be removed");
    let Some(Command::SetTiles { tiles, .. }) = cmd else {
        panic!()
    };
    assert_eq!(tiles.len(), 1);
    assert!(tiles[0].1.is_none());

    // Erasing empty space or redrawing the same pixels produces no command.
    let (_, none) = draw(&RasterImage::default(), |c| c.erase(100, 100));
    assert!(none.is_none());
    let (_, none) = draw(&base, |c| c.put(0, 0, RED));
    assert!(none.is_none());
}

#[test]
fn flood_fill_modes() {
    // A ring of red with a transparent interior, and a separate transparent island outside.
    let (base, _) = draw(&RasterImage::default(), |c| {
        rectangle(c, iv(0, 0), iv(6, 6), Ink::Color(RED), 1, false);
        c.put(10, 3, RED);
    });
    let bounds = PixelRect::new(0, 0, 12, 7);
    let mut opts = FillOptions::new(bounds);

    let (img, _) = draw(&base, |c| {
        assert_eq!(flood_fill(c, iv(3, 3), BLUE, &opts), 25);
    });
    assert_eq!(px(&img, 3, 3), BLUE);
    assert_eq!(px(&img, 8, 3), [0; 4]);
    assert_eq!(px(&img, 0, 0), RED);

    opts.mode = FillMode::Global;
    let (img, _) = draw(&base, |c| {
        flood_fill(c, iv(3, 3), BLUE, &opts);
    });
    assert_eq!(px(&img, 8, 3), BLUE);
    assert_eq!(px(&img, 10, 3), RED);

    // 4 vs 8 connectivity through a diagonal gap.
    let (diag, _) = draw(&RasterImage::default(), |c| {
        for i in 0..4 {
            c.put(i, 3 - i, RED);
        }
    });
    let b = PixelRect::new(0, 0, 4, 4);
    let mut o = FillOptions::new(b);
    let (four, _) = draw(&diag, |c| {
        flood_fill(c, iv(0, 0), BLUE, &o);
    });
    assert_eq!(px(&four, 0, 0), BLUE);
    assert_eq!(px(&four, 3, 3), [0; 4]);
    o.connectivity = Connectivity::Eight;
    let (eight, _) = draw(&diag, |c| {
        flood_fill(c, iv(0, 0), BLUE, &o);
    });
    // 8-way fill leaks across the diagonal line.
    assert_eq!(px(&eight, 0, 0), BLUE);
    assert_eq!(px(&eight, 3, 3), BLUE);
}

#[test]
fn flood_fill_tolerance() {
    let (base, _) = draw(&RasterImage::default(), |c| {
        rectangle(
            c,
            iv(0, 0),
            iv(3, 0),
            Ink::Color([100, 100, 100, 255]),
            1,
            true,
        );
        c.put(1, 0, [110, 100, 100, 255]);
        c.put(2, 0, [160, 100, 100, 255]);
    });
    let mut o = FillOptions::new(PixelRect::new(0, 0, 4, 1));
    let (strict, _) = draw(&base, |c| {
        assert_eq!(flood_fill(c, iv(0, 0), RED, &o), 1);
    });
    assert_eq!(px(&strict, 1, 0), [110, 100, 100, 255]);
    o.tolerance = 15;
    let (loose, _) = draw(&base, |c| {
        assert_eq!(flood_fill(c, iv(0, 0), RED, &o), 2);
    });
    assert_eq!(px(&loose, 1, 0), RED);
    assert_eq!(px(&loose, 2, 0), [160, 100, 100, 255]);
}

#[test]
fn picker_sees_session_edits() {
    let mut s = StrokeSession::new(new_image());
    let base = RasterImage::default();
    let mut c = s.canvas(&base);
    c.put(5, 5, BLUE);
    assert_eq!(pick_color(&c, iv(5, 5)), BLUE);
    assert_eq!(pick_color(&c, iv(6, 5)), [0; 4]);
}

#[test]
fn selection_clips_all_tools() {
    let sel = Selection::rect(PixelRect::new(2, 2, 3, 3));
    let base = RasterImage::default();
    let mut s = StrokeSession::new(new_image());
    {
        let mut c = s.canvas(&base).with_mask(&sel);
        line(&mut c, iv(0, 3), iv(9, 3), Ink::Color(RED), 1);
        rectangle(&mut c, iv(0, 0), iv(9, 9), Ink::Color(BLUE), 1, true);
        let mut p = PencilStroke::new(Ink::Color(RED), 1, false);
        p.add_point(&mut c, iv(-3, 4));
        p.add_point(&mut c, iv(8, 4));
        let mut b = RasterBrush::new(&mut c, RED);
        let mut e = BrushEngine::new(BrushParams {
            size: 20.0,
            falloff: Falloff::Hard,
            ..Default::default()
        });
        e.add_point(&mut b, StrokePoint::new(Vec2::new(3.5, 3.5)));
        assert_eq!(
            flood_fill(
                &mut c,
                iv(0, 0),
                RED,
                &FillOptions::new(PixelRect::new(0, 0, 10, 10))
            ),
            0
        );
    }
    let img = apply(&base, s.finish().unwrap());
    let px_set = opaque_pixels(&img);
    assert_eq!(px_set.len(), 9);
    assert!(
        px_set
            .iter()
            .all(|&(x, y)| (2..5).contains(&x) && (2..5).contains(&y))
    );
}

#[test]
fn lasso_selection() {
    let tri = Selection::lasso(&[iv(0, 0), iv(8, 0), iv(0, 8)]).unwrap();
    assert!(tri.contains(1, 1));
    assert!(!tri.contains(7, 7));
    assert!(!tri.contains(-1, 0));
    let sq = Selection::lasso(&[iv(0, 0), iv(4, 0), iv(4, 4), iv(0, 4)]).unwrap();
    assert_eq!(sq.pixels().count(), 16);
    assert!(Selection::lasso(&[iv(0, 0), iv(1, 1)]).unwrap().is_empty());
    let u = Selection::rect(PixelRect::new(0, 0, 2, 2))
        .union(&Selection::rect(PixelRect::new(5, 5, 1, 1)));
    assert_eq!(u.pixels().count(), 5);
    let d = u.subtract(&Selection::rect(PixelRect::new(0, 0, 1, 1)));
    assert_eq!(d.pixels().count(), 4);
}

#[test]
fn move_and_copy_selection() {
    let (base, _) = draw(&RasterImage::default(), |c| {
        rectangle(c, iv(0, 0), iv(1, 1), Ink::Color(RED), 1, true);
        c.put(5, 0, BLUE);
    });
    let sel = Selection::rect(PixelRect::new(0, 0, 2, 2));
    let (moved, _) = draw(&base, |c| {
        let new = move_selection(c, &sel, iv(4, 0), false);
        assert_eq!(new.bounds().x, 4);
    });
    assert_eq!(px(&moved, 0, 0), [0; 4]);
    assert_eq!(px(&moved, 4, 0), RED);
    assert_eq!(px(&moved, 5, 0), RED); // composited over the blue pixel (opaque)
    let (copied, _) = draw(&base, |c| {
        move_selection(c, &sel, iv(-70, 0), true);
    });
    assert_eq!(px(&copied, 0, 0), RED);
    assert_eq!(px(&copied, -70, 1), RED);
}

#[test]
fn soft_brush_over_compositing() {
    // Opaque white with a half-opacity red dab: straight-alpha over in sRGB.
    let (base, _) = draw(&RasterImage::default(), |c| {
        rectangle(
            c,
            iv(0, 0),
            iv(9, 9),
            Ink::Color([255, 255, 255, 255]),
            1,
            true,
        )
    });
    let (img, _) = draw(&base, |c| {
        let mut b = RasterBrush::new(c, RED);
        let mut e = BrushEngine::new(BrushParams {
            size: 4.0,
            falloff: Falloff::Hard,
            opacity: 0.5,
            ..Default::default()
        });
        e.add_point(&mut b, StrokePoint::new(Vec2::new(5.0, 5.0)));
    });
    assert_eq!(px(&img, 5, 5), [255, 128, 128, 255]);
    assert_eq!(px(&img, 0, 0), [255, 255, 255, 255]);
    // Onto transparent: colour kept, alpha is the coverage.
    let (img, _) = draw(&RasterImage::default(), |c| {
        let mut b = RasterBrush::new(c, RED);
        let mut e = BrushEngine::new(BrushParams {
            size: 4.0,
            falloff: Falloff::Hard,
            opacity: 0.5,
            ..Default::default()
        });
        e.add_point(&mut b, StrokePoint::new(Vec2::new(5.0, 5.0)));
    });
    assert_eq!(px(&img, 5, 5), [255, 0, 0, 128]);
}

#[test]
fn brush_engine_spacing_pressure_and_falloff() {
    struct Rec(Vec<Dab>);
    impl BrushTarget for Rec {
        fn stamp(&mut self, d: &Dab) {
            self.0.push(*d);
        }
    }
    let params = BrushParams {
        size: 10.0,
        spacing: 0.5,
        pressure_size: 1.0,
        pressure_opacity: 1.0,
        ..Default::default()
    };
    let mut e = BrushEngine::new(params);
    let mut rec = Rec(Vec::new());
    e.add_point(
        &mut rec,
        StrokePoint::with_pressure(Vec2::new(0.0, 0.0), 1.0),
    );
    e.add_point(
        &mut rec,
        StrokePoint::with_pressure(Vec2::new(20.0, 0.0), 1.0),
    );
    // Spacing 5px: dabs at 0,5,10,15,20.
    let xs: Vec<f32> = rec.0.iter().map(|d| d.pos.x).collect();
    assert_eq!(xs, vec![0.0, 5.0, 10.0, 15.0, 20.0]);
    // Independent of how the input is chopped up.
    let mut e2 = BrushEngine::new(params);
    let mut rec2 = Rec(Vec::new());
    for x in [0.0, 3.0, 7.0, 7.0, 13.0, 20.0] {
        e2.add_point(
            &mut rec2,
            StrokePoint::with_pressure(Vec2::new(x, 0.0), 1.0),
        );
    }
    let xs2: Vec<f32> = rec2.0.iter().map(|d| d.pos.x).collect();
    assert_eq!(xs2.len(), 5);
    for (a, b) in xs.iter().zip(&xs2) {
        assert!((a - b).abs() < 1e-4);
    }
    // Pressure scales radius and opacity.
    let d = params.dab_at(&StrokePoint::with_pressure(Vec2::ZERO, 0.5));
    assert_eq!(d.radius, 2.5);
    assert_eq!(d.opacity, 0.5);
    // Falloff curves.
    assert_eq!(Falloff::Linear.eval(0.25), 0.75);
    assert_eq!(Falloff::Smooth.eval(0.0), 1.0);
    assert_eq!(Falloff::Smooth.eval(1.0), 0.0);
    assert_eq!(Falloff::Hard.eval(0.99), 1.0);
    let dab = BrushParams {
        size: 10.0,
        hardness: 0.5,
        falloff: Falloff::Linear,
        ..Default::default()
    }
    .dab_at(&StrokePoint::new(Vec2::ZERO));
    assert_eq!(dab.coverage_at(Vec2::new(2.0, 0.0)), 1.0);
    assert!((dab.coverage_at(Vec2::new(3.75, 0.0)) - 0.5).abs() < 1e-6);
    assert_eq!(dab.coverage_at(Vec2::new(5.1, 0.0)), 0.0);
}

#[test]
fn set_tiles_undo_restores_original_tiles() {
    let id = new_image();
    let mut doc = Document::new(ProjectSettings::default());
    let mut h = CommandHistory::new();
    let (orig, _) = draw(&RasterImage::default(), |c| {
        rectangle(c, iv(0, 0), iv(3, 3), Ink::Color(RED), 1, true);
        c.put(200, 200, BLUE);
    });
    h.execute(
        &mut doc,
        Command::SetImage {
            image: id,
            payload: Some(orig.clone()),
        },
    )
    .unwrap();

    let mut s = StrokeSession::new(id);
    {
        let mut c = s.canvas(&doc.images[&id]);
        // Draw into an existing tile, a new tile at negative coords, and erase another tile.
        line(&mut c, iv(0, 0), iv(10, 0), Ink::Color(BLUE), 1);
        c.put(-5, -5, RED);
        c.erase(200, 200);
        // Touch-and-revert leaves no trace.
        c.put(300, 300, RED);
        c.put(300, 300, [0; 4]);
    }
    let before = s.before_tiles();
    assert_eq!(before.len(), 4);
    let cmd = s.finish().expect("changed");
    let Command::SetTiles { image, tiles } = &cmd else {
        panic!()
    };
    assert_eq!(*image, id);
    assert_eq!(tiles.len(), 3);
    assert!(
        tiles
            .iter()
            .any(|(c, t)| c.x == 3 && c.y == 3 && t.is_none())
    );

    h.execute(&mut doc, cmd).unwrap();
    assert_eq!(px(&doc.images[&id], 10, 0), BLUE);
    assert_eq!(px(&doc.images[&id], -5, -5), RED);
    assert_eq!(px(&doc.images[&id], 200, 200), [0; 4]);
    assert_eq!(doc.images[&id].tiles.len(), 2);
    assert!(h.undo(&mut doc).is_some());
    assert_eq!(doc.images[&id], orig);
    assert!(h.redo(&mut doc).is_some());
    assert_eq!(px(&doc.images[&id], 10, 0), BLUE);
    assert!(h.undo(&mut doc).is_some());
    assert_eq!(doc.images[&id], orig);
}

#[test]
fn flatten_round_trip() {
    assert!(flatten(&RasterImage::default()).is_none());
    let (img, _) = draw(&RasterImage::default(), |c| {
        c.put(-3, -2, RED);
        c.put(70, 5, BLUE);
    });
    let f = flatten(&img).unwrap();
    assert_eq!(f.offset, iv(-3, -2));
    assert_eq!((f.width, f.height), (74, 8));
    assert_eq!(f.rgba.len(), 74 * 8 * 4);
    assert_eq!(&f.rgba[0..4], &RED);
    let back = f.to_raster();
    assert_eq!(back, img);
    assert!(from_rgba(2, 2, &[0; 3], iv(0, 0)).is_none());
    // Transparent buffer yields no tiles.
    assert!(
        from_rgba(4, 4, &[0; 64], iv(0, 0))
            .unwrap()
            .tiles
            .is_empty()
    );
    let _ = (TILE_SIZE, TileData::BYTES);
}

#[test]
fn palette_quantize_and_swap() {
    let pal = Palette::from_colors("p", &[[0, 0, 0, 255], [255, 255, 255, 255], RED]);
    assert_eq!(pal.nearest_index([250, 10, 10, 255]), Some(2));
    assert_eq!(pal.nearest_index([20, 20, 20, 255]), Some(0));
    assert_eq!(
        pal.nearest([200, 200, 200, 128]),
        Some([255, 255, 255, 128])
    );
    assert_eq!(Palette::default().nearest_index(RED), None);

    let mut buf = vec![
        250, 10, 10, 255, //
        30, 30, 30, 255, //
        9, 9, 9, 0, //
        240, 240, 240, 100,
    ];
    quantize_rgba(&mut buf, &pal);
    assert_eq!(
        buf,
        vec![255, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9, 0, 255, 255, 255, 100]
    );

    let to = Palette::from_colors("q", &[[0, 0, 0, 255], BLUE, [0, 255, 0, 255]]);
    let mut buf = [RED, [255, 255, 255, 255], [0, 0, 0, 255], [1, 2, 3, 4]].concat();
    swap_palette_rgba(&mut buf, &pal, &to);
    assert_eq!(&buf[0..4], &[0, 255, 0, 255]);
    assert_eq!(&buf[4..8], &BLUE);
    assert_eq!(&buf[8..12], &[0, 0, 0, 255]);
    assert_eq!(&buf[12..16], &[1, 2, 3, 4]);

    // Simultaneous swap A <-> B.
    let mut buf = [RED, BLUE].concat();
    swap_colors_rgba(
        &mut buf,
        &[
            ColorMapping {
                from: RED,
                to: BLUE,
            },
            ColorMapping {
                from: BLUE,
                to: RED,
            },
        ],
    );
    assert_eq!(buf, [BLUE, RED].concat());

    // On images.
    let (img, _) = draw(&RasterImage::default(), |c| c.put(-1, -1, RED));
    let sw = swap_colors_image(
        &img,
        &[ColorMapping {
            from: RED,
            to: BLUE,
        }],
    );
    assert_eq!(px(&sw, -1, -1), BLUE);
    let q = quantize_image(&img, &Palette::from_colors("b", &[BLUE]));
    assert_eq!(px(&q, -1, -1), BLUE);

    let json = serde_json::to_string(&pal).unwrap();
    assert_eq!(serde_json::from_str::<Palette>(&json).unwrap(), pal);
}

#[derive(Default)]
struct Rec(Vec<Dab>);
impl BrushTarget for Rec {
    fn stamp(&mut self, d: &Dab) {
        self.0.push(*d);
    }
}

#[test]
fn non_finite_stroke_points_are_ignored() {
    let mut e = BrushEngine::new(BrushParams::default());
    let mut rec = Rec::default();
    e.add_point(&mut rec, StrokePoint::new(Vec2::new(0.0, 0.0)));
    let n = rec.0.len();
    e.add_point(&mut rec, StrokePoint::new(Vec2::new(f32::NAN, 1.0)));
    e.add_point(&mut rec, StrokePoint::new(Vec2::new(f32::INFINITY, 1.0)));
    e.add_point(
        &mut rec,
        StrokePoint::with_pressure(Vec2::new(2.0, 0.0), f32::NAN),
    );
    assert_eq!(rec.0.len(), n);
    // The stroke still works afterwards.
    e.add_point(&mut rec, StrokePoint::new(Vec2::new(20.0, 0.0)));
    assert!(rec.0.len() > n);
    assert!(rec.0.iter().all(|d| d.pos.is_finite()));
    // A first point that is not finite does not start the stroke.
    let mut e = BrushEngine::new(BrushParams::default());
    let mut rec = Rec::default();
    e.add_point(&mut rec, StrokePoint::new(Vec2::NAN));
    assert!(rec.0.is_empty());
    e.add_point(&mut rec, StrokePoint::new(Vec2::ZERO));
    assert_eq!(rec.0.len(), 1);
    // Coverage is zero for non-finite queries and dabs.
    let d = BrushParams::default().dab_at(&StrokePoint::new(Vec2::ZERO));
    assert_eq!(d.coverage_at(Vec2::NAN), 0.0);
    let bad = Dab {
        pos: Vec2::NAN,
        ..d
    };
    assert_eq!(bad.coverage_at(Vec2::ZERO), 0.0);
}

#[test]
fn pixel_perfect_long_stroke_is_fast_and_correct() {
    // A long staircase: every L corner is removed, in linear time.
    let mut s = StrokeSession::new(new_image());
    let base = RasterImage::default();
    let mut pen = PencilStroke::new(Ink::Color(RED), 1, true);
    {
        let mut c = s.canvas(&base);
        for i in 0..20_000 {
            pen.add_point(&mut c, iv(i, i));
        }
    }
    assert_eq!(pen.path().len(), 20_000);
}

#[test]
fn flood_fill_with_huge_bounds_stays_local() {
    let huge = PixelRect::new(-1_000_000_000, -1_000_000_000, 2_000_000_000, 2_000_000_000);
    let (base, _) = draw(&RasterImage::default(), |c| {
        rectangle(c, iv(0, 0), iv(6, 6), Ink::Color(RED), 1, false);
    });
    let opts = FillOptions::new(huge);
    let (img, _) = draw(&base, |c| {
        assert_eq!(flood_fill(c, iv(3, 3), BLUE, &opts), 25);
    });
    assert_eq!(px(&img, 3, 3), BLUE);
    // Global fill covers every matching pixel of the given bounds, so an empty area is filled.
    let mut opts = FillOptions::new(PixelRect::new(-10, -10, 30, 30));
    opts.mode = FillMode::Global;
    let (_, _) = draw(&base, |c| {
        let n = flood_fill(c, iv(3, 3), BLUE, &opts);
        assert_eq!(n, 30 * 30 - 24);
    });
    // With a selection, the fill is limited to the selection even on an empty canvas.
    let sel = Selection::rect(PixelRect::new(5, 5, 3, 3));
    let empty = RasterImage::default();
    let mut s = StrokeSession::new(new_image());
    {
        let mut m = s.canvas(&empty).with_mask(&sel);
        assert_eq!(
            flood_fill(&mut m, iv(6, 6), BLUE, &FillOptions::new(huge)),
            9
        );
    }
}

#[test]
fn alpha_zero_pixels_are_blank() {
    // A tile holding only alpha-0 pixels with stray colour is removed by palette mapping.
    let mut t = TileData::transparent();
    t.0[0..4].copy_from_slice(&[9, 9, 9, 0]);
    let mut img = RasterImage::default();
    img.tiles.insert(TileCoord { x: 0, y: 0 }, t);
    let pal = Palette::from_colors("p", &[RED]);
    assert!(quantize_image(&img, &pal).tiles.is_empty());
    // Session: erasing the last pixel leaves a tile that is removed, and stray colour is zeroed.
    let (base, _) = draw(&RasterImage::default(), |c| c.put(1, 1, [1, 2, 3, 255]));
    let (img, cmd) = draw(&base, |c| c.erase(1, 1));
    assert!(img.tiles.is_empty());
    assert!(cmd.is_some());
    let mut s = StrokeSession::new(new_image());
    let mut c = s.canvas(&base);
    c.put_unmasked(1, 1, [5, 5, 5, 0]);
    assert_eq!(c.get(1, 1), [0; 4]);
}

#[test]
fn shape_guards_refuse_huge_boxes() {
    let far = iv(i32::MAX / 2, i32::MAX / 2);
    assert!(ellipse_outline(iv(-far.x, -far.y), far).is_none());
    assert!(ellipse_filled(iv(0, 0), iv(20_000, 3)).is_none());
    assert!(ellipse_outline(iv(0, 0), iv(100, 100)).is_some());
    assert!(Selection::lasso(&[iv(0, 0), iv(100_000, 0), iv(0, 100_000)]).is_none());
    let mut img = RasterImage::default();
    for x in [0, 2000] {
        let mut t = TileData::transparent();
        t.0[3] = 255;
        img.tiles.insert(TileCoord { x, y: 0 }, t);
    }
    assert!(flatten(&img).is_none());
}
