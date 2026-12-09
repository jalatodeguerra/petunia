#![allow(dead_code)]
//! The P2 gate character "Pip", authored through `petunia_core` commands.
//!
//! A small pixel-art adventurer with two swappable outfits ("casual" and "armor"):
//!
//! - bones: a three-bone spine chain (`spine1..3`), head, two arms, two two-bone legs, two IK
//!   foot targets, a three-bone cape/scarf chain and its target;
//! - weighted meshes with a deform track: the torso (`spine` weights, automatic) and the cape or
//!   scarf (spine plus cape chain, automatic), one mesh per outfit with the same topology;
//! - skins `casual` and `armor` swap every outfit slot (sprites and both meshes); the face is a
//!   cel sequence (open, half, closed eyes) blinking on a cel track;
//! - a shading layer clipped to the torso, a hitbox, a two-bone IK per leg, a FABRIK cape;
//! - `footstep` events, bone masks `upper` and `legs`, and the clips `walk` and `idle`.
//!
//! Everything is deterministic (seeded IDs, no clock, no RNG), so the committed project and the
//! committed runtime export are reproducible byte for byte.

use std::collections::BTreeMap;
use std::path::Path;

use glam::Vec2;
use petunia_bake::Image;
use petunia_core::clip::{AnimationClip, EventKey, KeyValue, Keyframe, TrackTarget};
use petunia_core::doc::{
    AssetRef, Command, CommandHistory, Document, Palette, PaletteEntry, ProjectSettings,
};
use petunia_core::id::*;
use petunia_core::math::Transform2D;
use petunia_core::skeleton::*;
use petunia_core::time::Ticks;
use petunia_weights::{AutoWeightOptions, MeshData, MeshRef, plan_auto_weights};

#[path = "gate_art.rs"]
pub mod art;
use art::Outfit;

/// Hip height above the feet, in pixels.
const HIP_Y: f32 = 16.0;
const WALK_MS: i64 = 800;
const IDLE_MS: i64 = 1200;
/// Where the walk's first heel strike falls, in the clip (ms): events fire there.
const STRIKE_MS: i64 = 100;
const STRIDE: f32 = 3.5;
const LIFT: f32 = 3.0;

/// The finished document plus the PNG files that go with it.
pub struct Gate {
    pub doc: Document,
    pub skeleton: SkeletonId,
    /// `(project-relative path, PNG bytes)`, sorted.
    pub pngs: Vec<(String, Vec<u8>)>,
}

impl Gate {
    /// Every file of the project folder: the RON files and the PNG assets.
    pub fn project_files(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = petunia_format::project::render_project(&self.doc)
            .expect("project renders")
            .into_iter()
            .map(|(p, s)| (p, s.into_bytes()))
            .collect();
        files.extend(self.pngs.iter().cloned());
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    }

    /// Write [`Gate::project_files`] into `dir`.
    pub fn write_project(&self, dir: &Path) {
        for (rel, bytes) in self.project_files() {
            let path = dir.join(&rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
}

/// The `petunia-cli export` options the committed demo assets were made with.
pub fn export_opts() -> petunia_cli::export::ExportOpts {
    petunia_cli::export::ExportOpts {
        skeleton: None,
        clips: Vec::new(),
        format: petunia_cli::export::Format::Both,
        scale: 1,
        pixel_perfect: true,
        name: Some("gate".into()),
        bone_ids: true,
    }
}

// --------------------------------------------------------------------- authoring

struct Author {
    doc: Document,
    hist: CommandHistory,
    ids: IdGen,
    sk: SkeletonId,
    pngs: Vec<(String, Vec<u8>)>,
}

impl Author {
    fn run(&mut self, cmd: Command) {
        let what = format!("{cmd:?}");
        self.hist
            .execute(&mut self.doc, cmd)
            .unwrap_or_else(|e| panic!("gate command failed: {e}: {:.300}", what));
    }

    fn skeleton(&self) -> &Skeleton {
        &self.doc.skeletons[&self.sk]
    }

    fn bone(&mut self, name: &str, parent: BoneId, x: f32, y: f32, deg: f32, len: f32) -> BoneId {
        let id: BoneId = self.ids.mint();
        let rest = Transform2D {
            rotation: deg.to_radians(),
            ..Transform2D::from_xy(x, y)
        };
        self.run(Command::AddBone {
            skeleton: self.sk,
            id,
            bone: Bone::new_2d(name, Some(parent), rest, len),
        });
        id
    }

    fn asset(&mut self, name: &str, img: &Image) -> AssetId {
        let id: AssetId = self.ids.mint();
        let path = format!("assets/{name}.png");
        self.run(Command::SetAsset {
            id,
            asset: Some(AssetRef { path: path.clone() }),
        });
        self.pngs.push((path, img.to_png().expect("png")));
        id
    }

    fn slot(&mut self, name: &str, bone: BoneId) -> (SlotId, AttachmentId) {
        let (id, att): (SlotId, AttachmentId) = (self.ids.mint(), self.ids.mint());
        let mut slot = Slot::new(name, bone);
        slot.default_attachment = Some(att);
        let index = self.skeleton().layers.len() as u32;
        self.run(Command::AddSlot {
            skeleton: self.sk,
            id,
            slot,
            parent: None,
            index,
        });
        (id, att)
    }

    fn skin(&mut self, name: &str) -> SkinId {
        let id: SkinId = self.ids.mint();
        self.run(Command::AddSkin {
            skeleton: self.sk,
            id,
            skin: Skin {
                name: name.into(),
                attachments: BTreeMap::new(),
            },
        });
        id
    }

    fn put(&mut self, skin: SkinId, slot: SlotId, att: AttachmentId, payload: Attachment) {
        self.run(Command::SetAttachment {
            skeleton: self.sk,
            skin,
            slot,
            attachment: att,
            payload: Some(payload),
        });
    }

    /// Upright sprite hung on a bone: `deg` turns the art so it stands up despite the bone's
    /// own rotation.
    fn sprite(&mut self, name: &str, img: &Image, pivot: (f32, f32), deg: f32) -> Attachment {
        let asset = self.asset(name, img);
        Attachment::Sprite {
            asset,
            region: None,
            pivot: Vec2::new(pivot.0, pivot.1),
            local_transform: Transform2D {
                rotation: deg.to_radians(),
                ..Transform2D::IDENTITY
            },
            import: None,
        }
    }

    fn mesh(&mut self, name: &str, img: &Image, grid: &Grid) -> Attachment {
        let asset = self.asset(name, img);
        Attachment::Mesh {
            asset,
            region: None,
            vertices: grid.vertices.clone(),
            uvs: grid.uvs.clone(),
            indices: grid.indices.clone(),
            hull: grid.hull,
            weights: Vec::new(),
            bind: None,
            local_transform: Transform2D::IDENTITY,
            import: None,
        }
    }

    /// Automatic weights over `bones`, snapped to sixteenths so the committed project does not
    /// depend on the last bits of the solver.
    fn auto_weights(&mut self, skin: SkinId, slot: SlotId, att: AttachmentId, bones: &[BoneId]) {
        let mesh = MeshRef {
            skeleton: self.sk,
            skin,
            slot,
            attachment: att,
        };
        let exclude = self
            .skeleton()
            .bones
            .keys()
            .filter(|b| !bones.contains(b))
            .copied()
            .collect();
        let opts = AutoWeightOptions {
            exclude_bones: exclude,
            ..AutoWeightOptions::default()
        };
        let plan = plan_auto_weights(&self.doc, mesh, &opts).expect("auto weights");
        let mut changes = Vec::new();
        collect_weights(plan.command.as_ref().expect("weights"), &mut changes);
        assert!(plan.fallback.is_empty(), "every vertex is reached");
        let changes = changes
            .into_iter()
            .map(|(v, w)| (v, snap_weights(&w)))
            .collect();
        let data = MeshData::read(&self.doc, mesh).expect("mesh");
        let cmd = data.weights_command(&self.doc, "Automatic weights", changes);
        self.run(cmd);
    }
}

fn collect_weights(cmd: &Command, out: &mut Vec<(u32, VertexWeights)>) {
    match cmd {
        Command::SetWeights { changes, .. } => out.extend(changes.iter().cloned()),
        Command::Transaction { ops, .. } => ops.iter().for_each(|o| collect_weights(o, out)),
        _ => {}
    }
}

/// Round to multiples of 1/16 (largest weight takes the remainder).
fn snap_weights(w: &VertexWeights) -> VertexWeights {
    let mut steps: Vec<(BoneId, i32)> =
        w.0.iter()
            .map(|(b, x)| (*b, (x * 16.0).round() as i32))
            .collect();
    let sum: i32 = steps.iter().map(|(_, s)| s).sum();
    if let Some(top) = steps.iter_mut().max_by_key(|(_, s)| *s) {
        top.1 += 16 - sum;
    }
    VertexWeights(
        steps
            .into_iter()
            .filter(|(_, s)| *s > 0)
            .map(|(b, s)| (b, s as f32 / 16.0))
            .collect(),
    )
}

// --------------------------------------------------------------------- mesh grids

/// A regular grid mesh with the outline vertices first (`hull`), vertices in attachment-local
/// units (the slot bone is `hip`, so world position minus the hip).
struct Grid {
    vertices: Vec<Vec2>,
    uvs: Vec<Vec2>,
    indices: Vec<u32>,
    hull: u32,
    /// `(column, row)` of each vertex; row 0 is the top edge.
    cr: Vec<(u32, u32)>,
    rows: u32,
}

fn grid(x0: f32, y0: f32, x1: f32, y1: f32, cols: u32, rows: u32) -> Grid {
    // Outline walk: top edge left to right, right edge down, bottom edge right to left, left
    // edge up; then the interior.
    let mut order: Vec<(u32, u32)> = Vec::new();
    for c in 0..=cols {
        order.push((c, 0));
    }
    for r in 1..=rows {
        order.push((cols, r));
    }
    for c in (0..cols).rev() {
        order.push((c, rows));
    }
    for r in (1..rows).rev() {
        order.push((0, r));
    }
    let hull = order.len() as u32;
    for r in 1..rows {
        for c in 1..cols {
            order.push((c, r));
        }
    }
    let index_of = |c: u32, r: u32| order.iter().position(|v| *v == (c, r)).unwrap() as u32;
    let (w, h) = (x1 - x0, y1 - y0);
    let vertices = order
        .iter()
        .map(|&(c, r)| {
            Vec2::new(
                x0 + w * c as f32 / cols as f32,
                y1 - h * r as f32 / rows as f32,
            )
        })
        .collect();
    let uvs = order
        .iter()
        .map(|&(c, r)| Vec2::new(c as f32 / cols as f32, r as f32 / rows as f32))
        .collect();
    let mut indices = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let (a, b) = (index_of(c, r), index_of(c + 1, r));
            let (d, e) = (index_of(c, r + 1), index_of(c + 1, r + 1));
            // Counter-clockwise in Y-up space.
            indices.extend([a, d, e, a, e, b]);
        }
    }
    Grid {
        vertices,
        uvs,
        indices,
        hull,
        cr: order,
        rows,
    }
}

// --------------------------------------------------------------------- the build

pub fn build() -> Gate {
    let mut ids = IdGen::seeded(0x9a7e);
    let root: BoneId = ids.mint();
    let default_skin: SkinId = ids.mint();
    let sk: SkeletonId = ids.mint();
    let doc = Document::new(ProjectSettings {
        name: "p2 gate".into(),
        pixel_mode: true,
        default_fps: 12.0,
        ..ProjectSettings::default()
    });
    let mut a = Author {
        hist: CommandHistory::new(),
        ids,
        sk,
        pngs: Vec::new(),
        doc,
    };
    let mut skeleton = Skeleton::new_2d("pip", root, default_skin);
    skeleton.pixels_per_unit = 1.0;
    a.run(Command::AddSkeleton { id: sk, skeleton });

    palette(&mut a);

    // ---- bones
    let hip = a.bone("hip", root, 0.0, HIP_Y, 0.0, 3.0);
    let spine1 = a.bone("spine1", hip, 0.0, 0.0, 90.0, 4.0);
    let spine2 = a.bone("spine2", spine1, 4.0, 0.0, 0.0, 4.0);
    let spine3 = a.bone("spine3", spine2, 4.0, 0.0, 0.0, 4.0);
    let head = a.bone("head", spine3, 4.0, 0.0, 0.0, 10.0);
    // Arms hang from the shoulders (the spine's local +y is world -x).
    let arm_back = a.bone("arm_back", spine3, 2.0, 1.0, -180.0, 8.0);
    let arm_front = a.bone("arm_front", spine3, 2.0, -1.0, -180.0, 8.0);
    // Legs: thigh and shin, driven by IK towards the foot bones on the ground.
    let thigh_back = a.bone("thigh_back", hip, -1.0, 0.0, -90.0, 7.0);
    let shin_back = a.bone("shin_back", thigh_back, 7.0, 0.0, 0.0, 7.0);
    let thigh_front = a.bone("thigh_front", hip, 1.0, 0.0, -90.0, 7.0);
    let shin_front = a.bone("shin_front", thigh_front, 7.0, 0.0, 0.0, 7.0);
    let foot_back = a.bone("foot_back", root, -1.5, 3.0, 0.0, 4.0);
    let foot_front = a.bone("foot_front", root, 1.5, 3.0, 0.0, 4.0);
    // Cape and scarf chain, hanging from the neck, pulled by a target on the hip.
    let cape1 = a.bone("cape1", spine3, 3.0, 5.0, -180.0, 5.0);
    let cape2 = a.bone("cape2", cape1, 5.0, 0.0, 0.0, 5.0);
    let cape3 = a.bone("cape3", cape2, 5.0, 0.0, 0.0, 5.0);
    let cape_target = a.bone("cape_target", hip, -5.0, -4.0, 0.0, 1.0);

    // ---- events
    let footstep: EventId = a.ids.mint();
    a.run(Command::AddEvent {
        skeleton: sk,
        id: footstep,
        def: EventDef {
            name: "footstep".into(),
            int: 0,
            float: 0.5,
            string: "front".into(),
        },
    });

    // ---- skins
    let casual = a.skin("casual");
    let armor = a.skin("armor");
    let outfits = [
        (casual, "casual", Outfit::Casual),
        (armor, "armor", Outfit::Armor),
    ];

    // ---- slots, bottom to top
    let (cape_slot, cape_att) = a.slot("cape", hip);
    let (arm_back_slot, arm_back_att) = a.slot("arm_back", arm_back);
    let (foot_back_slot, foot_back_att) = a.slot("foot_back", foot_back);
    let (shin_back_slot, shin_back_att) = a.slot("shin_back", shin_back);
    let (thigh_back_slot, thigh_back_att) = a.slot("thigh_back", thigh_back);
    let (torso_slot, torso_att) = a.slot("torso", hip);
    let (shade_slot, shade_att) = a.slot("torso_shade", spine2);
    let (head_slot, head_att) = a.slot("head", head);
    let (face_slot, face_att) = a.slot("face", head);
    let (gear_slot, gear_att) = a.slot("head_gear", head);
    let (foot_front_slot, foot_front_att) = a.slot("foot_front", foot_front);
    let (shin_front_slot, shin_front_att) = a.slot("shin_front", shin_front);
    let (thigh_front_slot, thigh_front_att) = a.slot("thigh_front", thigh_front);
    let (arm_front_slot, arm_front_att) = a.slot("arm_front", arm_front);
    let (hurt_slot, hurt_att) = a.slot("hurtbox", hip);

    // The far limbs are a little darker, which reads as depth.
    for slot in [
        arm_back_slot,
        foot_back_slot,
        shin_back_slot,
        thigh_back_slot,
    ] {
        a.run(Command::SetSlotColor {
            skeleton: sk,
            slot,
            color: [0.74, 0.74, 0.84, 1.0],
        });
    }
    a.run(Command::SetSlotClip {
        skeleton: sk,
        slot: shade_slot,
        clip_to_below: true,
    });

    // ---- default-skin parts (shared by both outfits)
    let spr = a.sprite("head", &art::head(), art::HEAD_PIVOT, -90.0);
    a.put(default_skin, head_slot, head_att, spr);
    let spr = a.sprite("torso_shade", &art::shade(), (6.0, 8.0), -90.0);
    a.put(default_skin, shade_slot, shade_att, spr);
    a.put(
        default_skin,
        hurt_slot,
        hurt_att,
        Attachment::Hitbox {
            name: "body".into(),
            points: vec![
                Vec2::new(-5.0, -3.0),
                Vec2::new(5.0, -3.0),
                Vec2::new(5.0, 22.0),
                Vec2::new(-5.0, 22.0),
            ],
            import: None,
        },
    );

    // Face: a cel sequence on the head, cels in `CelId` order (open, half, closed).
    let mut cel_ids: Vec<CelId> = (0..3).map(|_| a.ids.mint()).collect();
    cel_ids.sort();
    let mut cels = BTreeMap::new();
    for (i, id) in cel_ids.iter().enumerate() {
        let asset = a.asset(&format!("face{i}"), &art::face(i as u32));
        cels.insert(
            *id,
            Cel {
                source: CelSource::Asset {
                    asset,
                    region: None,
                    frame: Some(i as u32),
                },
                offset: Vec2::new(-art::HEAD_PIVOT.0, -art::HEAD_PIVOT.1),
            },
        );
    }
    a.put(
        default_skin,
        face_slot,
        face_att,
        Attachment::Sequence {
            cels,
            local_transform: Transform2D {
                rotation: (-90.0f32).to_radians(),
                ..Transform2D::IDENTITY
            },
            import: None,
        },
    );

    // ---- outfits
    let torso_grid = grid(-5.0, 0.0, 5.0, 12.0, 2, 6);
    let cape_grids = [
        // Scarf tail (casual) and full cape (armor): same topology, different size.
        grid(-9.0, 1.0, -2.0, 12.0, 2, 5),
        grid(-10.0, -4.0, 0.0, 11.0, 2, 5),
    ];
    for (i, (skin, tag, outfit)) in outfits.into_iter().enumerate() {
        let m = a.mesh(&format!("{tag}_torso"), &art::torso(outfit), &torso_grid);
        a.put(skin, torso_slot, torso_att, m);
        a.auto_weights(skin, torso_slot, torso_att, &[hip, spine1, spine2, spine3]);
        let m = a.mesh(&format!("{tag}_cape"), &art::cape(outfit), &cape_grids[i]);
        a.put(skin, cape_slot, cape_att, m);
        a.auto_weights(skin, cape_slot, cape_att, &[spine3, cape1, cape2, cape3]);

        for (slot, att, name, img, pivot) in [
            (
                arm_back_slot,
                arm_back_att,
                "arm_back",
                art::arm(outfit),
                (3.0, 2.0),
            ),
            (
                arm_front_slot,
                arm_front_att,
                "arm_front",
                art::arm(outfit),
                (3.0, 2.0),
            ),
            (
                thigh_back_slot,
                thigh_back_att,
                "thigh_back",
                art::thigh(outfit),
                (3.0, 2.0),
            ),
            (
                thigh_front_slot,
                thigh_front_att,
                "thigh_front",
                art::thigh(outfit),
                (3.0, 2.0),
            ),
            (
                shin_back_slot,
                shin_back_att,
                "shin_back",
                art::shin(outfit),
                (3.0, 2.0),
            ),
            (
                shin_front_slot,
                shin_front_att,
                "shin_front",
                art::shin(outfit),
                (3.0, 2.0),
            ),
        ] {
            let spr = a.sprite(&format!("{tag}_{name}"), &img, pivot, 90.0);
            a.put(skin, slot, att, spr);
        }
        for (slot, att, name) in [
            (foot_back_slot, foot_back_att, "foot_back"),
            (foot_front_slot, foot_front_att, "foot_front"),
        ] {
            let spr = a.sprite(
                &format!("{tag}_{name}"),
                &art::foot(outfit),
                (3.0, 3.0),
                0.0,
            );
            a.put(skin, slot, att, spr);
        }
        let spr = a.sprite(
            &format!("{tag}_head_gear"),
            &art::head_gear(outfit),
            art::GEAR_PIVOT,
            -90.0,
        );
        a.put(skin, gear_slot, gear_att, spr);
    }

    // ---- constraints
    let constraint = |a: &mut Author, c: Constraint| {
        let id: ConstraintId = a.ids.mint();
        a.run(Command::AddConstraint {
            skeleton: sk,
            id,
            constraint: c,
        });
        id
    };
    let leg_ik = |name: &str, parent, child, target| Constraint::TwoBoneIk {
        name: name.into(),
        parent_bone: parent,
        child_bone: child,
        target_bone: target,
        mix: 1.0,
        softness: 0.0,
        bend_positive: BEND_POSITIVE,
        compress: false,
        stretch: false,
    };
    constraint(
        &mut a,
        leg_ik("leg_back_ik", thigh_back, shin_back, foot_back),
    );
    constraint(
        &mut a,
        leg_ik("leg_front_ik", thigh_front, shin_front, foot_front),
    );
    constraint(
        &mut a,
        Constraint::Fabrik {
            name: "cape_fabrik".into(),
            chain: vec![cape1, cape2, cape3],
            target_bone: cape_target,
            iterations: 8,
            tolerance: 0.01,
            mix: 1.0,
            stretch: false,
        },
    );

    // ---- bone masks
    let mask_upper: BoneMaskId = a.ids.mint();
    a.run(Command::AddBoneMask {
        skeleton: sk,
        id: mask_upper,
        mask: BoneMask::new("upper", [spine1, cape_target]).with_descendants(),
    });
    let mask_legs: BoneMaskId = a.ids.mint();
    a.run(Command::AddBoneMask {
        skeleton: sk,
        id: mask_legs,
        mask: BoneMask::new("legs", [thigh_back, thigh_front, foot_back, foot_front])
            .with_descendants(),
    });

    // ---- clips
    let bones = Bones {
        hip,
        spine1,
        spine2,
        spine3,
        head,
        arm_back,
        arm_front,
        foot_back,
        foot_front,
        cape_target,
    };
    let rig = ClipRig {
        torso: (torso_slot, torso_att, torso_grid),
        cape: (cape_slot, cape_att, cape_grids),
        face: (face_slot, face_att, cel_ids),
    };
    walk_clip(&mut a, &bones, &rig);
    idle_clip(&mut a, &bones, &rig);

    Gate {
        doc: a.doc,
        skeleton: sk,
        pngs: {
            let mut p = a.pngs;
            p.sort_by(|x, y| x.0.cmp(&y.0));
            p
        },
    }
}

/// IK bend direction that sends the knees forwards (towards +x) for legs that point down;
/// found with the `--preview` sheets of `gen_gate`.
const BEND_POSITIVE: bool = false;

fn palette(a: &mut Author) {
    let entry = |name: &str, color: [u8; 4]| PaletteEntry {
        color,
        name: Some(name.into()),
    };
    let mut settings = a.doc.settings.clone();
    settings.palettes.push(Palette {
        name: "Pip".into(),
        entries: vec![
            entry("outline", art::OUT),
            entry("skin", art::SKIN),
            entry("skin shade", art::SKIN_SH),
            entry("hair", art::HAIR),
            entry("mustard", art::MUSTARD),
            entry("teal", art::TEAL),
            entry("leather", art::LEATHER),
            entry("coral", art::CORAL),
            entry("steel", art::STEEL),
            entry("steel light", art::STEEL_HI),
            entry("steel dark", art::STEEL_SH),
            entry("gold", art::GOLD),
            entry("cape", art::CAPE),
        ],
    });
    a.run(Command::SetProjectSettings { settings });
}

// --------------------------------------------------------------------- animation

struct Bones {
    hip: BoneId,
    spine1: BoneId,
    spine2: BoneId,
    spine3: BoneId,
    head: BoneId,
    arm_back: BoneId,
    arm_front: BoneId,
    foot_back: BoneId,
    foot_front: BoneId,
    cape_target: BoneId,
}

struct ClipRig {
    torso: (SlotId, AttachmentId, Grid),
    cape: (SlotId, AttachmentId, [Grid; 2]),
    face: (SlotId, AttachmentId, Vec<CelId>),
}

use std::f32::consts::{PI, TAU};

/// `f` sampled every `step` ms over `0..=duration` (the last key repeats the first, so the loop
/// closes).
fn sample(duration: i64, step: i64, f: impl Fn(f32) -> f32) -> Vec<(i64, f32)> {
    (0..=duration / step)
        .map(|i| {
            let ms = i * step;
            (ms, f(ms as f32 / duration as f32))
        })
        .collect()
}

fn scalar(a: &mut Author, clip: ClipId, target: TrackTarget, keys: &[(i64, f32)]) {
    for (ms, v) in keys {
        a.run(Command::SetKeyframe {
            clip,
            target: target.clone(),
            key: KeyValue::Scalar(Keyframe::linear(Ticks::from_ms(*ms), *v)),
        });
    }
}

fn new_clip(a: &mut Author, name: &str, ms: i64) -> ClipId {
    let id: ClipId = a.ids.mint();
    a.run(Command::AddClip {
        id,
        clip: AnimationClip::new(name, a.sk, Ticks::from_ms(ms), 12.0),
    });
    id
}

/// Foot offset from its rest position at `phase` (0 = heel strike), as `(dx, dy, rotation)`.
fn foot_path(phase: f32) -> (f32, f32, f32) {
    let phase = phase.rem_euclid(1.0);
    if phase < 0.5 {
        // Stance: the foot slides back; the heel comes up near the end.
        let u = phase / 0.5;
        let rot = if u < 0.7 {
            0.22 * (1.0 - u / 0.7)
        } else {
            -0.45 * (u - 0.7) / 0.3
        };
        (STRIDE * (1.0 - 2.0 * u), 0.0, rot)
    } else {
        // Swing: lift and reach.
        let u = (phase - 0.5) / 0.5;
        (
            -STRIDE + 2.0 * STRIDE * u,
            LIFT * libm::sinf(PI * u),
            -0.45 + 0.67 * u,
        )
    }
}

fn blink(a: &mut Author, clip: ClipId, rig: &ClipRig, at_ms: i64) {
    let (slot, att, cels) = &rig.face;
    // Eyes open, then half, closed, half, open again.
    for (ms, cel) in [
        (0, 0),
        (at_ms, 1),
        (at_ms + 40, 2),
        (at_ms + 80, 1),
        (at_ms + 120, 0),
    ] {
        a.run(Command::SetKeyframe {
            clip,
            target: TrackTarget::Cel(*slot, *att),
            key: KeyValue::Cel(Keyframe::stepped(Ticks::from_ms(ms), Some(cels[cel]))),
        });
    }
}

/// Breathing and flutter offsets for the two deformed meshes. `breath` is 0..1, `flutter` is a
/// phase in radians, `strength` scales the cape.
fn deform_keys(
    a: &mut Author,
    clip: ClipId,
    rig: &ClipRig,
    times: &[i64],
    breath: impl Fn(i64) -> f32,
    flutter: impl Fn(i64) -> f32,
    strength: f32,
) {
    let (torso_slot, torso_att, torso) = &rig.torso;
    let (cape_slot, cape_att, capes) = &rig.cape;
    for &ms in times {
        let b = breath(ms);
        let offsets = torso
            .cr
            .iter()
            .map(|&(c, r)| {
                // Row 0 is the top (chest): the chest rises and pushes forward, the hem stays.
                let k = 1.0 - r as f32 / torso.rows as f32;
                let k = k * k;
                let dx = if c == 2 {
                    0.8
                } else if c == 1 {
                    0.4
                } else {
                    -0.3
                };
                Vec2::new(dx * k * b, 0.7 * k * b)
            })
            .collect::<Vec<_>>();
        a.run(Command::SetKeyframe {
            clip,
            target: TrackTarget::Deform(*torso_slot, *torso_att),
            key: KeyValue::Deform(Keyframe::linear(Ticks::from_ms(ms), offsets)),
        });
        // The same offsets drive either outfit's cape, which has the same topology.
        let grid = &capes[0];
        let theta = flutter(ms);
        let offsets = grid
            .cr
            .iter()
            .map(|&(_, r)| {
                let amp = [0.0, 0.3, 0.7, 1.1, 1.5, 1.9][r as usize] * strength;
                Vec2::new(amp * libm::sinf(theta - 0.9 * r as f32), 0.0)
            })
            .collect::<Vec<_>>();
        a.run(Command::SetKeyframe {
            clip,
            target: TrackTarget::Deform(*cape_slot, *cape_att),
            key: KeyValue::Deform(Keyframe::linear(Ticks::from_ms(ms), offsets)),
        });
    }
}

fn walk_clip(a: &mut Author, b: &Bones, rig: &ClipRig) {
    let clip = new_clip(a, "walk", WALK_MS);
    // Phase of the front foot: 0 at the first heel strike.
    let front = |p: f32| p - STRIKE_MS as f32 / WALK_MS as f32;
    for (bone, shift) in [(b.foot_front, 0.0), (b.foot_back, 0.5)] {
        let at = move |p: f32| foot_path(front(p) + shift);
        scalar(
            a,
            clip,
            TrackTarget::BoneX(bone),
            &sample(WALK_MS, 50, |p| at(p).0),
        );
        scalar(
            a,
            clip,
            TrackTarget::BoneY(bone),
            &sample(WALK_MS, 50, |p| at(p).1),
        );
        scalar(
            a,
            clip,
            TrackTarget::BoneRotation(bone),
            &sample(WALK_MS, 50, |p| at(p).2),
        );
    }
    let tau = TAU;
    scalar(
        a,
        clip,
        TrackTarget::BoneY(b.hip),
        &sample(WALK_MS, 50, |p| {
            -0.5 - 0.5 * libm::cosf(2.0 * tau * front(p))
        }),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.spine1),
        &sample(WALK_MS, 50, |p| {
            -0.07 + 0.02 * libm::sinf(2.0 * tau * front(p))
        }),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.spine2),
        &sample(WALK_MS, 50, |p| 0.05 * libm::cosf(tau * front(p))),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.spine3),
        &sample(WALK_MS, 50, |p| -0.05 * libm::cosf(tau * front(p))),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.head),
        &sample(WALK_MS, 50, |p| {
            0.06 + 0.03 * libm::cosf(2.0 * tau * front(p) + 1.0)
        }),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.arm_front),
        &sample(WALK_MS, 50, |p| -0.6 * libm::cosf(tau * front(p))),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.arm_back),
        &sample(WALK_MS, 50, |p| 0.6 * libm::cosf(tau * front(p))),
    );
    // The cape target trails the body.
    scalar(
        a,
        clip,
        TrackTarget::BoneX(b.cape_target),
        &sample(WALK_MS, 50, |p| {
            -2.2 - 0.9 * libm::cosf(2.0 * tau * front(p) - 0.6)
        }),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneY(b.cape_target),
        &sample(WALK_MS, 50, |p| {
            1.2 + 0.9 * libm::sinf(2.0 * tau * front(p))
        }),
    );
    let times: Vec<i64> = (0..=WALK_MS / 100).map(|i| i * 100).collect();
    deform_keys(
        a,
        clip,
        rig,
        &times,
        |ms| 0.5 - 0.5 * libm::cosf(2.0 * tau * front(ms as f32 / WALK_MS as f32)),
        |ms| 2.0 * tau * ms as f32 / WALK_MS as f32,
        1.0,
    );
    // Blink once per step cycle, and the two footstep events.
    blink(a, clip, rig, 540);
    for (ms, side, n) in [
        (STRIKE_MS, "front", 0),
        (STRIKE_MS + WALK_MS / 2, "back", 1),
    ] {
        a.run(Command::SetKeyframe {
            clip,
            target: TrackTarget::Events,
            key: KeyValue::Events(Keyframe::stepped(
                Ticks::from_ms(ms),
                EventKey {
                    name: "footstep".into(),
                    int: n,
                    float_bits: 0.5f32.to_bits(),
                    string: side.into(),
                },
            )),
        });
    }
}

fn idle_clip(a: &mut Author, b: &Bones, rig: &ClipRig) {
    let clip = new_clip(a, "idle", IDLE_MS);
    let tau = TAU;
    let breath = |p: f32| 0.5 - 0.5 * libm::cosf(tau * p);
    scalar(
        a,
        clip,
        TrackTarget::BoneY(b.hip),
        &sample(IDLE_MS, 100, |p| -breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.spine2),
        &sample(IDLE_MS, 100, |p| 0.035 * breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.spine3),
        &sample(IDLE_MS, 100, |p| -0.03 * breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.head),
        &sample(IDLE_MS, 100, |p| 0.04 * breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.arm_front),
        &sample(IDLE_MS, 100, |p| -0.07 * breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneRotation(b.arm_back),
        &sample(IDLE_MS, 100, |p| 0.05 * breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneX(b.cape_target),
        &sample(IDLE_MS, 100, |p| -1.2 * breath(p)),
    );
    scalar(
        a,
        clip,
        TrackTarget::BoneY(b.cape_target),
        &sample(IDLE_MS, 100, |p| 0.6 * libm::sinf(tau * p)),
    );
    let times: Vec<i64> = (0..=IDLE_MS / 100).map(|i| i * 100).collect();
    deform_keys(
        a,
        clip,
        rig,
        &times,
        |ms| breath(ms as f32 / IDLE_MS as f32),
        |ms| tau * ms as f32 / IDLE_MS as f32,
        0.35,
    );
    blink(a, clip, rig, 900);
}
