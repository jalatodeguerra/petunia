use glam::{Affine3A, Mat2, Mat3, Vec2, Vec3};
use petunia_core::adapter::*;
use petunia_core::math::*;

mod common;
use common::*;

fn local(rot: f32, sx: f32, sy: f32, shx: f32, shy: f32, x: f32, y: f32) -> Transform2D {
    Transform2D {
        x,
        y,
        rotation: rot,
        scale_x: sx,
        scale_y: sy,
        shear_x: shx,
        shear_y: shy,
    }
}

#[test]
fn local_matrix_matches_design_formula() {
    let tr = local(0.7, 2.0, 3.0, 0.2, -0.3, 5.0, -4.0);
    let m = tr.linear();
    let (th, sx, sy, a, b) = (0.7f32, 2.0f32, 3.0f32, 0.2f32, -0.3f32);
    assert_close(m.x_axis.x, sx * (th + a).cos(), 1e-6, "a");
    assert_close(m.x_axis.y, sx * (th + a).sin(), 1e-6, "c");
    assert_close(m.y_axis.x, -sy * (th + b).sin(), 1e-6, "b");
    assert_close(m.y_axis.y, sy * (th + b).cos(), 1e-6, "d");
    let aff = tr.to_affine();
    assert_eq!(aff.translation.x, 5.0);
    assert_eq!(aff.translation.y, -4.0);
    assert_eq!(aff.matrix3.z_axis.z, 1.0);
    // Reduces to R * S without shear.
    let plain = local(0.4, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0).linear();
    let rs = Mat2::from_angle(0.4) * Mat2::from_diagonal(Vec2::new(2.0, 3.0));
    assert!(
        (plain.x_axis - rs.x_axis).length() < 1e-6 && (plain.y_axis - rs.y_axis).length() < 1e-6
    );
}

#[test]
fn determinant_and_flip_including_shear_only() {
    let tr = local(0.3, 2.0, -1.5, 0.1, 0.4, 0.0, 0.0);
    assert_close(
        tr.determinant(),
        tr.linear().determinant(),
        1e-5,
        "det formula",
    );
    assert!(compose_root(&tr, Vec2::ONE).flipped);
    // Positive scales, but shear difference beyond 90 degrees reverses orientation.
    let shear_only = local(0.0, 1.0, 1.0, 0.0, 2.2, 0.0, 0.0);
    assert!(shear_only.scale_x > 0.0 && shear_only.scale_y > 0.0);
    assert!(compose_root(&shear_only, Vec2::ONE).flipped);
    assert!(!compose_root(&local(0.3, 1.0, 1.0, 0.0, 0.5, 0.0, 0.0), Vec2::ONE).flipped);
    // Instance flip alone flips.
    assert!(compose_root(&Transform2D::IDENTITY, Vec2::new(-1.0, 1.0)).flipped);
    assert!(!compose_root(&Transform2D::IDENTITY, Vec2::new(-1.0, -1.0)).flipped);
}

#[test]
fn decompose_round_trip_random() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut checked = 0;
    for _ in 0..5000 {
        let m = Mat2::from_cols(
            Vec2::new(rng.range(-3.0, 3.0), rng.range(-3.0, 3.0)),
            Vec2::new(rng.range(-3.0, 3.0), rng.range(-3.0, 3.0)),
        );
        if m.x_axis.length() < 0.05 || m.y_axis.length() < 0.05 {
            continue;
        }
        let d = decompose_2d(m);
        assert!(d.scale_x >= 0.0 && d.shear_x == 0.0);
        let back = d.linear();
        for (a, b) in [
            (back.x_axis.x, m.x_axis.x),
            (back.x_axis.y, m.x_axis.y),
            (back.y_axis.x, m.y_axis.x),
            (back.y_axis.y, m.y_axis.y),
        ] {
            assert!(approx(a, b, 1e-4), "{m:?} -> {d:?} -> {back:?}");
        }
        checked += 1;
    }
    assert!(checked > 4000);
    // Unsheared: scale_y = det / scale_x, reflection lands in scale_y.
    let m = local(0.5, 2.0, -3.0, 0.0, 0.0, 0.0, 0.0).linear();
    let d = decompose_2d(m);
    assert_close(d.scale_x, 2.0, 1e-5, "sx");
    assert_close(d.scale_y, -3.0, 1e-5, "sy");
    assert_close(d.shear_y, 0.0, 1e-4, "shear");
    // Degenerate inputs stay finite.
    assert!(decompose_2d(Mat2::ZERO).is_finite());
    assert!(decompose_2d(Mat2::from_cols(Vec2::ZERO, Vec2::new(0.0, 2.0))).is_finite());
    assert!(decompose_2d(Mat2::from_cols(Vec2::new(1.0, 0.0), Vec2::new(2.0, 0.0))).is_finite());
}

const MODES: [InheritMode; 5] = [
    InheritMode::Normal,
    InheritMode::OnlyTranslation,
    InheritMode::NoRotationOrReflection,
    InheritMode::NoScale,
    InheritMode::NoScaleOrReflection,
];

fn chain(ss: Vec2, mode: InheritMode) -> (WorldBonePose, WorldBonePose, WorldBonePose) {
    let root = compose_root(&local(0.4, 1.0, 1.0, 0.0, 0.0, 3.0, 2.0), ss);
    let mid = compose_world(
        &root,
        &local(0.5, 2.0, 3.0, 0.1, 0.3, 4.0, -1.0),
        InheritMode::Normal,
        ss,
    );
    let leaf = compose_world(&mid, &local(0.2, 1.5, 0.5, 0.0, 0.1, 2.0, 1.0), mode, ss);
    (root, mid, leaf)
}

#[test]
fn inherit_mode_properties() {
    for ss in [
        Vec2::ONE,
        Vec2::new(-1.0, 1.0),
        Vec2::new(1.0, -1.0),
        Vec2::new(-1.0, -1.0),
    ] {
        let s = Mat2::from_diagonal(ss);
        let lc = local(0.2, 1.5, 0.5, 0.0, 0.1, 2.0, 1.0);
        let (_, mid, _) = chain(ss, InheritMode::Normal);
        let pl = linear_2d(&mid.affine);
        for mode in MODES {
            let m = inherited_linear(pl, mode, ss);
            let q = s.inverse() * pl; // parent without instance flip
            match mode {
                InheritMode::Normal => assert_eq!(m, pl),
                InheritMode::OnlyTranslation => {
                    assert!((m - s).abs_diff_eq(Mat2::ZERO, 1e-6), "{ss:?}")
                }
                InheritMode::NoRotationOrReflection => {
                    let k = s.inverse() * m;
                    assert!(k.x_axis.y.abs() < 1e-5, "x axis along world x");
                    assert!(k.x_axis.x > 0.0 && k.y_axis.y > 0.0, "no reflection left");
                    // Scale kept: |det| preserved.
                    assert_close(k.determinant(), q.determinant().abs(), 1e-4, "scale kept");
                }
                InheritMode::NoScale => {
                    let k = s.inverse() * m;
                    assert_close(k.x_axis.length(), 1.0, 1e-5, "unit x");
                    assert_close(k.y_axis.length(), 1.0, 1e-5, "unit y");
                    assert!(k.x_axis.dot(k.y_axis).abs() < 1e-5);
                    assert_eq!(
                        k.determinant() < 0.0,
                        q.determinant() < 0.0,
                        "reflection kept"
                    );
                }
                InheritMode::NoScaleOrReflection => {
                    let k = s.inverse() * m;
                    assert_close(k.determinant(), 1.0, 1e-5, "pure rotation");
                    assert_close(k.x_axis.length(), 1.0, 1e-5, "unit x");
                }
            }
            // World translation is always the parent affine applied to (x, y).
            let w = compose_world(&mid, &lc, mode, ss);
            let expect = mid.affine.transform_point3(Vec3::new(lc.x, lc.y, 0.0));
            assert_close(w.affine.translation.x, expect.x, 1e-5, "tx");
            assert_close(w.affine.translation.y, expect.y, 1e-5, "ty");
            assert_eq!(w.flipped, w.affine.matrix3.determinant() < 0.0);
            // Linear = inherited * local.
            let lin = linear_2d(&w.affine);
            let want = m * lc.linear();
            assert!(lin.abs_diff_eq(want, 1e-5));
        }
    }
}

#[test]
fn skeleton_scale_mirrors_whole_character_in_every_mode() {
    let ss = Vec2::new(-1.0, 1.0);
    let s = Mat2::from_diagonal(ss);
    for mode in MODES {
        let (r1, m1, l1) = chain(Vec2::ONE, mode);
        let (r2, m2, l2) = chain(ss, mode);
        for (a, b) in [(r1, r2), (m1, m2), (l1, l2)] {
            let want = s * linear_2d(&a.affine);
            assert!(linear_2d(&b.affine).abs_diff_eq(want, 1e-4), "{mode:?}");
            let wt = s * translation_2d(&a.affine);
            assert!((translation_2d(&b.affine) - wt).length() < 1e-4, "{mode:?}");
            assert_ne!(a.flipped, b.flipped);
        }
    }
}

#[test]
fn world_to_local_inverts_compose_per_mode() {
    let mut rng = Rng(99);
    for ss in [Vec2::ONE, Vec2::new(-1.0, 1.0)] {
        for mode in MODES {
            for _ in 0..200 {
                let parent_local = local(
                    rng.range(-3.0, 3.0),
                    rng.range(0.4, 2.5),
                    rng.range(-2.5, -0.4).abs()
                        * if rng.range(0.0, 1.0) < 0.5 { -1.0 } else { 1.0 },
                    rng.range(-0.3, 0.3),
                    rng.range(-0.3, 0.3),
                    rng.range(-9.0, 9.0),
                    rng.range(-9.0, 9.0),
                );
                let parent_root = compose_root(&parent_local, ss);
                let parent = compose_world(
                    &parent_root,
                    &local(
                        rng.range(-3.0, 3.0),
                        rng.range(0.4, 2.0),
                        rng.range(0.4, 2.0),
                        0.1,
                        0.2,
                        1.0,
                        2.0,
                    ),
                    InheritMode::Normal,
                    ss,
                );
                let child = local(
                    rng.range(-3.0, 3.0),
                    rng.range(0.3, 2.5),
                    rng.range(0.3, 2.5) * if rng.range(0.0, 1.0) < 0.5 { -1.0 } else { 1.0 },
                    rng.range(-0.4, 0.4),
                    rng.range(-0.4, 0.4),
                    rng.range(-9.0, 9.0),
                    rng.range(-9.0, 9.0),
                );
                let w = compose_world(&parent, &child, mode, ss);
                let back = world_to_local(&parent, &w.affine, mode, ss).expect("invertible");
                let w2 = compose_world(&parent, &back, mode, ss);
                assert_affine_close(&w.affine, &w2.affine, 2e-4, &format!("{mode:?} {ss:?}"));
                assert_eq!(w.flipped, w2.flipped);
            }
        }
    }
    // Root inverse.
    let ss = Vec2::new(-1.0, 1.0);
    let w = compose_root(&local(0.3, 2.0, -1.0, 0.1, 0.2, 5.0, 6.0), ss);
    let back = world_to_local_root(&w.affine, ss).unwrap();
    assert_affine_close(&w.affine, &compose_root(&back, ss).affine, 1e-4, "root");
    // Degenerate parent is refused.
    let degenerate = WorldBonePose::from_affine(Affine3A::from_scale(Vec3::new(0.0, 1.0, 1.0)));
    assert!(
        world_to_local(
            &degenerate,
            &Affine3A::IDENTITY,
            InheritMode::Normal,
            Vec2::ONE
        )
        .is_none()
    );
}

#[test]
fn wrap_angle_range() {
    for k in -20..20 {
        let a = k as f32 * 0.9;
        let w = wrap_angle(a);
        assert!(w > -core::f32::consts::PI - 1e-6 && w <= core::f32::consts::PI + 1e-6);
        assert!(((w - a) / core::f32::consts::TAU).round().abs() >= 0.0);
        assert!(((w.sin() - a.sin()).abs()) < 1e-4);
    }
}

// ---------------------------------------------------------------- adapters (test 11)

const TARGETS: [Target; 5] = [
    Target::Bevy,
    Target::Godot2D,
    Target::Godot3D,
    Target::Unity3D,
    Target::Unity2D,
];

#[test]
fn conjugation_preserves_composition_and_flip() {
    let ss = Vec2::ONE;
    let a = compose_root(&local(0.4, 1.3, -0.8, 0.1, 0.2, 3.0, -2.0), ss);
    let b = compose_world(
        &a,
        &local(-0.9, 0.7, 1.2, 0.0, 0.3, 1.0, 4.0),
        InheritMode::Normal,
        ss,
    );
    for target in TARGETS {
        let f = target.axis_matrix();
        assert_eq!(f * f, Mat3::IDENTITY, "F is its own inverse");
        let ca = conjugate_pose(&a, f);
        let cb = conjugate_pose(&b, f);
        assert_eq!(ca.flipped, a.flipped, "{target:?}");
        assert_eq!(cb.flipped, b.flipped, "{target:?}");
        assert_eq!(cb.affine.matrix3.determinant() < 0.0, b.flipped);
        // F*(A*B)*F == (F*A*F)*(F*B*F), taking B as expressed in A's frame.
        let a_b = a.affine
            * Affine3A::from_mat3_translation(b.affine.matrix3.into(), b.affine.translation.into());
        let lhs = conjugate(&a_b, f);
        let rhs = conjugate(&a.affine, f)
            * conjugate(
                &Affine3A::from_mat3_translation(
                    b.affine.matrix3.into(),
                    b.affine.translation.into(),
                ),
                f,
            );
        assert_affine_close(&lhs, &rhs, 1e-5, &format!("{target:?}"));
        // t' = F t
        let ft = f * Vec3::from(a.affine.translation);
        assert!((Vec3::from(ca.affine.translation) - ft).length() < 1e-6);
    }
}

#[test]
fn godot_2d_closed_form_matches_matrix_conjugation() {
    let f = Target::Godot2D.axis_matrix();
    let mut rng = Rng(5);
    for _ in 0..200 {
        let tr = local(
            rng.range(-3.0, 3.0),
            rng.range(0.3, 2.0),
            rng.range(0.3, 2.0) * if rng.range(0.0, 1.0) < 0.3 { -1.0 } else { 1.0 },
            rng.range(-0.5, 0.5),
            rng.range(-0.5, 0.5),
            rng.range(-9.0, 9.0),
            rng.range(-9.0, 9.0),
        );
        let conj = conjugate(&tr.to_affine(), f);
        let closed = godot_2d_params(&tr).to_affine();
        assert_affine_close(&conj, &closed, 1e-4, "closed form");
        let g = godot_2d_params(&tr);
        assert_eq!(
            (g.y, g.rotation, g.shear_x, g.shear_y),
            (-tr.y, -tr.rotation, -tr.shear_x, -tr.shear_y)
        );
        assert_eq!((g.scale_x, g.scale_y), (tr.scale_x, tr.scale_y));
    }
}

#[test]
fn spine_to_godot_transform() {
    let g = spine_to_godot_transform2d(&local(0.5, 2.0, 3.0, 0.1, 0.4, 7.0, 8.0));
    assert_close(g.rotation, 0.6, 1e-6, "rotation");
    assert_close(g.skew, 0.3, 1e-6, "skew");
    assert_eq!(g.scale, Vec2::new(2.0, 3.0));
    assert_eq!(g.origin, Vec2::new(7.0, 8.0));
}
