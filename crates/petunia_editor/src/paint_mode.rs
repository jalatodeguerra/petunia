//! Paint mode: drawing on the selected layer's cel at the playhead.
//!
//! The frontend previews strokes itself and sends coalesced pointer samples (viewport pixels plus
//! pen pressure). Everything authoritative happens here: the cursor is mapped back through the
//! layer's bone transform to cel pixels, the tools of `petunia_paint` run on a [`StrokeSession`],
//! and the dirty tiles go back as a binary [`TilePayload`]. When the pointer is released the
//! stroke becomes one undo step: a `SetTiles`, or (on an empty cel) a new image, cel and key.
//!
//! Space conventions: a cel pixel `(u, v)` (Y down) sits at attachment-local
//! `(offset.x + u, -(offset.y + v))`; the world matrix is the slot bone's world pose times the
//! attachment's local transform. In pixel mode the matrix origin snaps half-up, like the renderer.
//!
//! Hotkeys (Aseprite-like; in Paint mode they win over the modal G / R / S):
//! `M` marquee, `Q` lasso, `V` move selection, `B` pencil, `P` soft brush, `E` eraser, `G` fill,
//! `L` line, `U` rectangle, `O` ellipse, `I` eyedropper (hold Alt for a momentary one), `X` swap
//! colours, `D` default colours, `[` `]` size, `Ctrl+D` or `Esc` deselect. Shift-click with the
//! pencil or eraser draws a line from the last point.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};

use glam::{Affine3A, IVec2, Vec2, Vec3};
use petunia_core::clip::{KeyValue, Keyframe, Track, TrackTarget};
use petunia_core::doc::{
    Command, Palette, PaletteEntry, RasterImage, TILE_SIZE, TileCoord, TileData,
};
use petunia_core::id::{AttachmentId, CelId, Id, ImageId, SlotId};
use petunia_core::math::Transform2D;
use petunia_core::skeleton::{Attachment, Cel, CelSource};
use petunia_core::time::Ticks;
use petunia_paint::{
    BrushEngine, BrushParams, ColorState, Connectivity, Falloff, FillMode, FillOptions, Ink,
    PencilStroke, PixelRect, RasterBrush, Rgba, Selection, StrokePoint, StrokeSession, ellipse,
    flood_fill, line, move_selection, rectangle,
};
use serde::{Deserialize, Serialize};

use crate::anim::EditorMode;
use crate::editor::Editor;
use crate::input::{InputEvent, Key, Mods};
use crate::paint_wire::{FLAG_DOC_CHANGED, FLAG_FULL_IMAGE, FLAG_STATE_CHANGED, TilePayload};

const TS: i32 = TILE_SIZE as i32;
static EMPTY_IMAGE: RasterImage = RasterImage {
    tiles: BTreeMap::new(),
};

static EPOCH: AtomicU32 = AtomicU32::new(1);

/// A process-wide counter: a new value means "drop cached pixel textures" (undo, redo, new or
/// opened project). Strokes themselves do not bump it, the frontend already has their pixels.
pub fn next_epoch() -> u32 {
    EPOCH.fetch_add(1, Ordering::Relaxed)
}

// ------------------------------------------------------------------------------------ tools

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaintTool {
    Marquee,
    Lasso,
    MoveSel,
    Pencil,
    Brush,
    Eraser,
    Fill,
    Line,
    Rect,
    Ellipse,
    Picker,
}

impl PaintTool {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "marquee" => Self::Marquee,
            "lasso" => Self::Lasso,
            "move_sel" => Self::MoveSel,
            "pencil" => Self::Pencil,
            "brush" => Self::Brush,
            "eraser" => Self::Eraser,
            "fill" => Self::Fill,
            "line" => Self::Line,
            "rect" => Self::Rect,
            "ellipse" => Self::Ellipse,
            "picker" => Self::Picker,
            _ => return None,
        })
    }

    /// The tool a hotkey selects.
    pub fn from_hotkey(c: char) -> Option<Self> {
        Some(match c {
            'm' => Self::Marquee,
            'q' => Self::Lasso,
            'v' => Self::MoveSel,
            'b' => Self::Pencil,
            'p' => Self::Brush,
            'e' => Self::Eraser,
            'g' => Self::Fill,
            'l' => Self::Line,
            'u' => Self::Rect,
            'o' => Self::Ellipse,
            'i' => Self::Picker,
            _ => return None,
        })
    }

    /// Tools that change pixels (and so need a cel to draw on).
    pub fn paints(self) -> bool {
        !matches!(self, Self::Marquee | Self::Lasso | Self::Picker)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaintOptions {
    /// Pencil, eraser and shape size in pixels.
    pub size: u32,
    pub pixel_perfect: bool,
    /// Soft brush diameter in pixels.
    pub brush_size: f32,
    /// `0` soft to `1` hard.
    pub hardness: f32,
    pub opacity: f32,
    /// The soft brush follows pen pressure (size and opacity).
    pub pressure: bool,
    pub fill_global: bool,
    pub fill_eight: bool,
    /// 0 to 255, per channel.
    pub fill_tolerance: u8,
    /// Rectangles and ellipses are filled.
    pub filled: bool,
}

impl Default for PaintOptions {
    fn default() -> Self {
        Self {
            size: 1,
            pixel_perfect: true,
            brush_size: 12.0,
            hardness: 0.3,
            opacity: 1.0,
            pressure: true,
            fill_global: false,
            fill_eight: false,
            fill_tolerance: 0,
            filled: false,
        }
    }
}

// ------------------------------------------------------------------------------------ state

enum Kind {
    Pencil(PencilStroke),
    Brush(BrushEngine),
    /// Redrawn from scratch on every sample (line, rectangle, ellipse).
    Shape {
        tool: PaintTool,
        from: IVec2,
        erase: bool,
    },
    MoveSel {
        from: IVec2,
        sel: Selection,
        copy: bool,
    },
    Marquee {
        from: IVec2,
    },
    Lasso(Vec<IVec2>),
    Picker,
    /// Fill ran when the stroke began.
    Fill,
}

/// Where a stroke's result goes when it ends.
#[derive(Clone, Debug)]
pub struct Plan {
    slot: SlotId,
    /// The layer's Sequence attachment; `None` when it has none yet.
    att: Option<AttachmentId>,
    new_att: Option<AttachmentId>,
    cel: Option<CelId>,
    new_cel: Option<CelId>,
    /// The existing image, or the image a new cel will own.
    image: ImageId,
    offset: Vec2,
    key_time: Ticks,
}

struct Stroke {
    kind: Kind,
    plan: Plan,
    session: StrokeSession,
    /// `Some` for a cel that does not exist yet: its pixels live only in the session.
    new_base: Option<RasterImage>,
    /// World to cel pixels.
    inverse: Affine3A,
    prev_selection: Selection,
    /// Previous sample's cel position (pixel-perfect corners reach one sample back).
    last_pos: Option<Vec2>,
    tool: PaintTool,
    /// Tiles whose content the frontend has not been sent yet.
    unsent: BTreeSet<TileCoord>,
    /// The colour a picker found.
    picked: Option<Rgba>,
}

pub struct PaintState {
    pub tool: PaintTool,
    pub opts: PaintOptions,
    pub colors: ColorState,
    /// Show and draw the active layer unrotated (translation of its bone only).
    pub setup_pose: bool,
    /// Pixel selection in cel pixels (empty = none).
    pub selection: Selection,
    /// Index into the project palettes.
    pub palette: usize,
    /// Changes when cached pixel textures must be dropped.
    pub epoch: u32,
    stroke: Option<Stroke>,
    /// Last drawn pixel, for Shift-click lines.
    last_pixel: Option<(SlotId, IVec2)>,
}

impl Default for PaintState {
    fn default() -> Self {
        Self {
            tool: PaintTool::Pencil,
            opts: PaintOptions::default(),
            colors: ColorState::default(),
            setup_pose: false,
            selection: Selection::empty(),
            palette: 0,
            epoch: next_epoch(),
            stroke: None,
            last_pixel: None,
        }
    }
}

impl PaintState {
    pub fn stroking(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn bump_epoch(&mut self) {
        self.epoch = next_epoch();
    }
}

// ------------------------------------------------------------------------------------ target

/// A resolved stroke target.
#[derive(Clone, Debug)]
pub struct Target {
    pub plan: Plan,
    /// Cel pixels (Y down) to world.
    pub matrix: Affine3A,
    /// The cel already has pixels of its own (drawn, not imported, not new).
    pub exists: bool,
}

/// What a stroke on the selected layer would do right now.
#[derive(Clone, Debug)]
pub enum Resolved {
    /// Draw on an existing or new cel.
    Ready(Target),
    /// The cel is imported art: drawing converts the layer to Petunia-drawn cels first.
    NeedsConvert(Target),
    Unavailable(String),
}

fn floor_px(p: Vec2) -> IVec2 {
    IVec2::new(p.x.floor() as i32, p.y.floor() as i32)
}

fn round_half_up(v: f32) -> f32 {
    (v + 0.5).floor()
}

fn id_hex<I: Id>(id: I) -> String {
    format!("{:016x}", id.raw().get())
}

/// World matrix of an attachment's local space, honouring "draw in setup pose" and pixel snap.
fn attachment_world(ed: &Editor, bone_world: Affine3A, local: &Transform2D) -> Affine3A {
    let mut m = if ed.paint.setup_pose {
        Affine3A::from_translation(Vec3::from(bone_world.translation))
    } else {
        bone_world * local.to_affine()
    };
    if ed.doc.settings.pixel_mode {
        m.translation.x = round_half_up(m.translation.x);
        m.translation.y = round_half_up(m.translation.y);
    }
    m
}

/// The matrix the viewport draws the active layer with in "draw in setup pose" (the bone's
/// translation only), or `None` when the layer keeps its pose.
pub fn layer_matrix_override(ed: &Editor, slot: SlotId, bone_world: Affine3A) -> Option<Affine3A> {
    (ed.mode == EditorMode::Paint && ed.paint.setup_pose && ed.dope.active_layer == Some(slot))
        .then(|| attachment_world(ed, bone_world, &Transform2D::IDENTITY))
}

/// Cel pixels (Y down) to world, given the attachment's world matrix and the cel offset.
fn cel_to_world(attachment: &Affine3A, offset: Vec2) -> Affine3A {
    // (u, v) -> attachment-local (offset.x + u, -(offset.y + v)).
    let to_local = Affine3A::from_cols(
        Vec3::new(1.0, 0.0, 0.0).into(),
        Vec3::new(0.0, -1.0, 0.0).into(),
        Vec3::new(0.0, 0.0, 1.0).into(),
        Vec3::new(offset.x, -offset.y, 0.0).into(),
    );
    *attachment * to_local
}

fn affine_row(a: &Affine3A) -> [f32; 6] {
    [
        a.matrix3.x_axis.x,
        a.matrix3.x_axis.y,
        a.matrix3.y_axis.x,
        a.matrix3.y_axis.y,
        a.translation.x,
        a.translation.y,
    ]
}

/// Reply to [`Editor::paint_begin`].
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginInfo {
    /// `"ok"`, `"convert"` (ask the user, then call `paint_convert`) or `"unavailable"`.
    pub status: &'static str,
    pub message: String,
    /// The image being drawn on (hex id). Not in the document yet when `created`.
    pub image: String,
    pub created: bool,
    /// Cel pixels to world, `[a, b, c, d, tx, ty]`.
    pub cel_to_world: [f32; 6],
    /// The tool that runs (Alt picks, Shift-click draws a line).
    pub tool: PaintTool,
}

impl BeginInfo {
    fn refused(status: &'static str, message: &str) -> Self {
        Self {
            status,
            message: message.into(),
            image: String::new(),
            created: false,
            cel_to_world: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            tool: PaintTool::Pencil,
        }
    }
}

// ------------------------------------------------------------------------------------ stroke engine

fn tile_of(p: IVec2) -> TileCoord {
    TileCoord {
        x: p.x.div_euclid(TS),
        y: p.y.div_euclid(TS),
    }
}

/// Tiles that overlap the pixel box `[min, max]`.
fn tiles_in(min: IVec2, max: IVec2) -> impl Iterator<Item = TileCoord> {
    let (a, b) = (tile_of(min), tile_of(max));
    (a.y..=b.y).flat_map(move |y| (a.x..=b.x).map(move |x| TileCoord { x, y }))
}

/// Smallest rectangle (tile aligned) covering the tiles of `img`, if any.
fn image_extent(img: &RasterImage) -> Option<PixelRect> {
    let mut it = img.tiles.keys();
    let first = it.next()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
    for c in it {
        x0 = x0.min(c.x);
        y0 = y0.min(c.y);
        x1 = x1.max(c.x);
        y1 = y1.max(c.y);
    }
    Some(PixelRect::new(
        x0 * TS,
        y0 * TS,
        ((x1 - x0 + 1) * TS) as u32,
        ((y1 - y0 + 1) * TS) as u32,
    ))
}

fn union_rect(a: PixelRect, b: PixelRect) -> PixelRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x as i64 + a.w as i64).max(b.x as i64 + b.w as i64);
    let y1 = (a.y as i64 + a.h as i64).max(b.y as i64 + b.h as i64);
    PixelRect::new(x0, y0, (x1 - x0 as i64) as u32, (y1 - y0 as i64) as u32)
}

/// The area a flood fill may reach: the cel's tiles, plus the tile under the start pixel. The
/// plane is unbounded, so an empty cel fills one tile.
pub fn fill_bounds(img: &RasterImage, start: IVec2) -> PixelRect {
    let t = tile_of(start);
    let here = PixelRect::new(t.x * TS, t.y * TS, TS as u32, TS as u32);
    match image_extent(img) {
        Some(e) => union_rect(e, here),
        None => here,
    }
}

/// Settings for one stroke, copied out of the editor so the engine borrows nothing from it.
struct Env<'a> {
    images: &'a BTreeMap<ImageId, RasterImage>,
    opts: PaintOptions,
    fg: Rgba,
    mask: Option<&'a Selection>,
}

fn base_ref<'a>(
    images: &'a BTreeMap<ImageId, RasterImage>,
    new_base: &'a Option<RasterImage>,
    image: ImageId,
) -> &'a RasterImage {
    match new_base {
        Some(b) => b,
        None => images.get(&image).unwrap_or(&EMPTY_IMAGE),
    }
}

fn make_canvas<'a>(
    s: &'a mut StrokeSession,
    base: &'a RasterImage,
    mask: Option<&'a Selection>,
) -> petunia_paint::Canvas<'a> {
    let c = s.canvas(base);
    match mask {
        Some(m) => c.with_mask(m),
        None => c,
    }
}

fn brush_params(o: &PaintOptions) -> BrushParams {
    BrushParams {
        size: o.brush_size.max(1.0),
        spacing: 0.1,
        hardness: o.hardness.clamp(0.0, 1.0),
        falloff: Falloff::Smooth,
        opacity: o.opacity.clamp(0.0, 1.0),
        pressure_size: if o.pressure { 0.8 } else { 0.0 },
        pressure_opacity: if o.pressure { 0.6 } else { 0.0 },
        pressure_gamma: 1.0,
    }
}

/// Feed `samples` (cel positions and pressures) to the stroke's tool.
fn apply_samples(st: &mut Stroke, env: &Env<'_>, samples: &[(Vec2, f32)]) {
    let Stroke {
        kind,
        session,
        new_base,
        plan,
        last_pos,
        unsent,
        picked,
        ..
    } = st;
    let base = base_ref(env.images, new_base, plan.image);
    let Some(&(newest, _)) = samples.last() else {
        return;
    };
    let mut lo = floor_px(newest);
    let mut hi = lo;
    for (p, _) in samples {
        let q = floor_px(*p);
        lo = lo.min(q);
        hi = hi.max(q);
    }
    if let Some(p) = *last_pos {
        let q = floor_px(p);
        lo = lo.min(q);
        hi = hi.max(q);
    }
    *last_pos = Some(newest);
    match kind {
        Kind::Pencil(pencil) => {
            let pad = IVec2::splat(env.opts.size as i32 + 1);
            let mut c = make_canvas(session, base, env.mask);
            for (p, _) in samples {
                pencil.add_point(&mut c, floor_px(*p));
            }
            unsent.extend(tiles_in(lo - pad, hi + pad).filter(|t| touched(session, *t)));
        }
        Kind::Brush(engine) => {
            let pad = IVec2::splat(env.opts.brush_size.ceil() as i32 + 2);
            let mut c = make_canvas(session, base, env.mask);
            let mut rb = RasterBrush::new(&mut c, env.fg);
            for (p, pr) in samples {
                engine.add_point(&mut rb, StrokePoint::with_pressure(*p, *pr));
            }
            unsent.extend(tiles_in(lo - pad, hi + pad).filter(|t| touched(session, *t)));
        }
        Kind::Shape { tool, from, erase } => {
            let to = floor_px(newest);
            let before: Vec<TileCoord> = session.dirty_tiles().collect();
            *session = StrokeSession::new(plan.image);
            let ink = if *erase {
                Ink::Erase
            } else {
                Ink::Color(env.fg)
            };
            let size = env.opts.size;
            let mut c = make_canvas(session, base, env.mask);
            match tool {
                PaintTool::Rect => rectangle(&mut c, *from, to, ink, size, env.opts.filled),
                PaintTool::Ellipse => ellipse(&mut c, *from, to, ink, size, env.opts.filled),
                _ => line(&mut c, *from, to, ink, size),
            }
            unsent.extend(before);
            unsent.extend(session.dirty_tiles());
        }
        Kind::MoveSel { from, sel, copy } => {
            let delta = floor_px(newest) - *from;
            let before: Vec<TileCoord> = session.dirty_tiles().collect();
            *session = StrokeSession::new(plan.image);
            let mut c = session.canvas(base);
            move_selection(&mut c, sel, delta, *copy);
            unsent.extend(before);
            unsent.extend(session.dirty_tiles());
        }
        Kind::Marquee { .. } | Kind::Lasso(_) | Kind::Fill => {}
        Kind::Picker => {
            let q = floor_px(newest);
            let mut s = StrokeSession::new(plan.image);
            let c = s.canvas(base);
            *picked = Some(c.get(q.x, q.y));
        }
    }
}

fn touched(s: &StrokeSession, t: TileCoord) -> bool {
    s.dirty_tiles().any(|d| d == t)
}

/// Current content of a tile for the frontend (`None` = transparent).
fn tile_for_wire(s: &StrokeSession, base: &RasterImage, c: TileCoord) -> Option<TileData> {
    s.tile(base, c)
        .filter(|t| t.is_valid() && t.0.iter().any(|&b| b != 0))
        .cloned()
}

/// The selection a marquee or lasso stroke currently describes.
fn shape_selection(kind: &Kind, to: IVec2) -> Option<Selection> {
    match kind {
        Kind::Marquee { from } => Some(Selection::rect(PixelRect::from_corners(*from, to))),
        Kind::Lasso(pts) => Selection::lasso(pts),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------ editor API

impl Editor {
    /// Resolve the stroke target: the selected layer's cel at the playhead.
    pub fn paint_resolve(&self) -> Resolved {
        if self.mode != EditorMode::Paint {
            return Resolved::Unavailable("Switch to Paint mode".into());
        }
        let Some(sk) = self.skeleton() else {
            return Resolved::Unavailable("No skeleton".into());
        };
        let pick = "Select a layer in the timeline to draw on";
        let Some(slot_id) = self.dope.active_layer else {
            return Resolved::Unavailable(pick.into());
        };
        let Some(slot) = sk.slots.get(&slot_id) else {
            return Resolved::Unavailable(pick.into());
        };
        if crate::layers::layer_flags(sk, &self.view_state)
            .locked
            .contains(&slot_id)
        {
            return Resolved::Unavailable("The layer is locked".into());
        }
        let frame = self.pose_frame();
        let Some(bone) = frame.world.get(&slot.bone) else {
            return Resolved::Unavailable("The layer's bone has no pose".into());
        };
        let mut plan = Plan {
            slot: slot_id,
            att: None,
            new_att: None,
            cel: None,
            new_cel: None,
            image: ImageId::from_raw(std::num::NonZeroU64::MIN),
            offset: Vec2::ZERO,
            key_time: self.paint_key_time(slot_id),
        };
        let mut local = Transform2D::IDENTITY;
        let mut needs_convert = false;
        let mut exists = false;
        let current = slot.default_attachment.and_then(|a| {
            sk.attachment(self.edit_skin_of(sk), slot_id, a)
                .map(|att| (a, att))
        });
        match current {
            None => {}
            Some((_, Attachment::Mesh { .. } | Attachment::Hitbox { .. })) => {
                return Resolved::Unavailable("Meshes and hitboxes cannot be painted".into());
            }
            Some((
                att_id,
                Attachment::Sprite {
                    pivot,
                    local_transform,
                    ..
                },
            )) => {
                plan.att = Some(att_id);
                local = *local_transform;
                plan.offset = Vec2::new(-pivot.x, -pivot.y);
                needs_convert = true;
            }
            Some((
                att_id,
                Attachment::Sequence {
                    cels,
                    local_transform,
                    ..
                },
            )) => {
                plan.att = Some(att_id);
                local = *local_transform;
                let cel = frame
                    .cel
                    .get(&slot_id)
                    .copied()
                    .flatten()
                    .filter(|c| cels.contains_key(c));
                if let Some(c) = cel {
                    plan.cel = Some(c);
                    plan.offset = cels[&c].offset;
                    match cels[&c].source {
                        CelSource::Raster(img) => {
                            plan.image = img;
                            exists = true;
                        }
                        CelSource::Asset { .. } => needs_convert = true,
                    }
                }
            }
        }
        let attachment = attachment_world(self, bone.affine, &local);
        let target = Target {
            matrix: cel_to_world(&attachment, plan.offset),
            plan,
            exists,
        };
        if needs_convert {
            Resolved::NeedsConvert(target)
        } else {
            Resolved::Ready(target)
        }
    }

    /// Time of the cel key a new drawing gets: the key already inside the playhead's frame, else
    /// the start of the frame.
    fn paint_key_time(&self, slot: SlotId) -> Ticks {
        let ft = self.anim_frame_ticks();
        let start = self.frame() * ft;
        let att = self
            .skeleton()
            .and_then(|sk| sk.slots.get(&slot))
            .and_then(|s| s.default_attachment);
        if let (Some(att), Some((_, clip))) = (att, self.active_clip())
            && let Some(Track::Cel(keys)) = clip.tracks.get(&TrackTarget::Cel(slot, att))
            && let Some(k) = keys
                .iter()
                .find(|k| k.time.0 >= start && k.time.0 < start + ft)
        {
            return k.time;
        }
        Ticks(start)
    }

    fn screen_to_cel(&self, inverse: &Affine3A, screen: Vec2) -> Vec2 {
        let w = self.cursor_world(screen);
        let p = inverse.transform_point3(Vec3::new(w.x, w.y, 0.0));
        Vec2::new(p.x, p.y)
    }

    /// [`Self::paint_begin`] for callers without `glam` (the shell).
    pub fn paint_begin_at(
        &mut self,
        x: f32,
        y: f32,
        pressure: f32,
        shift: bool,
        alt: bool,
        ctrl: bool,
    ) -> BeginInfo {
        self.paint_begin(Vec2::new(x, y), pressure, Mods { ctrl, shift, alt })
    }

    /// Start a stroke at a viewport position. A refusal leaves the document untouched.
    pub fn paint_begin(&mut self, screen: Vec2, pressure: f32, mods: Mods) -> BeginInfo {
        self.paint.stroke = None;
        if self.modal.is_some() || self.mesh_busy() || self.history.in_transaction() {
            return BeginInfo::refused("unavailable", "Finish the current operation first");
        }
        let mut tool = if mods.alt {
            PaintTool::Picker
        } else {
            self.paint.tool
        };
        let (target, convert) = match self.paint_resolve() {
            Resolved::Unavailable(m) => return BeginInfo::refused("unavailable", &m),
            Resolved::NeedsConvert(t) => (t, true),
            Resolved::Ready(t) => (t, false),
        };
        if convert && tool.paints() {
            return BeginInfo::refused(
                "convert",
                "This layer holds imported art. Drawing on it converts the layer to Petunia-drawn cels and ends live reload for it.",
            );
        }
        if tool == PaintTool::Eraser && !target.exists && !convert {
            return BeginInfo::refused("unavailable", "There is nothing to erase on an empty cel");
        }
        if tool == PaintTool::MoveSel && self.paint.selection.is_empty() {
            return BeginInfo::refused("unavailable", "Select an area to move first");
        }
        let det = target
            .matrix
            .matrix3
            .x_axis
            .truncate()
            .perp_dot(target.matrix.matrix3.y_axis.truncate());
        if !det.is_finite() || det.abs() < 1e-9 {
            return BeginInfo::refused(
                "unavailable",
                "This layer is scaled to nothing, so it cannot be painted",
            );
        }
        let inverse = target.matrix.inverse();
        let pos = self.screen_to_cel(&inverse, screen);
        let px = floor_px(pos);
        let mut plan = target.plan.clone();
        let created = tool.paints() && !target.exists;
        if !target.exists {
            plan.image = self.ids.mint();
        }
        if created {
            if plan.att.is_none() {
                plan.new_att = Some(self.ids.mint());
            }
            plan.new_cel = Some(self.ids.mint());
        }
        let erase = tool == PaintTool::Eraser;
        let shift_line = mods.shift
            && matches!(tool, PaintTool::Pencil | PaintTool::Eraser)
            && self.paint.last_pixel.is_some_and(|(s, _)| s == plan.slot);
        let kind = if shift_line {
            tool = PaintTool::Line;
            Kind::Shape {
                tool: PaintTool::Line,
                from: self.paint.last_pixel.map_or(px, |l| l.1),
                erase,
            }
        } else {
            match tool {
                PaintTool::Pencil | PaintTool::Eraser => Kind::Pencil(PencilStroke::new(
                    if erase {
                        Ink::Erase
                    } else {
                        Ink::Color(self.paint.colors.foreground)
                    },
                    self.paint.opts.size,
                    self.paint.opts.pixel_perfect,
                )),
                PaintTool::Brush => Kind::Brush(BrushEngine::new(brush_params(&self.paint.opts))),
                PaintTool::Line | PaintTool::Rect | PaintTool::Ellipse => Kind::Shape {
                    tool,
                    from: px,
                    erase: false,
                },
                PaintTool::MoveSel => Kind::MoveSel {
                    from: px,
                    sel: self.paint.selection.clone(),
                    copy: mods.alt,
                },
                PaintTool::Marquee => Kind::Marquee { from: px },
                PaintTool::Lasso => Kind::Lasso(vec![px]),
                PaintTool::Picker => Kind::Picker,
                PaintTool::Fill => Kind::Fill,
            }
        };
        let info = BeginInfo {
            status: "ok",
            message: String::new(),
            image: id_hex(plan.image),
            created,
            cel_to_world: affine_row(&target.matrix),
            tool,
        };
        let mut st = Stroke {
            kind,
            plan,
            session: StrokeSession::new(ImageId::from_raw(std::num::NonZeroU64::MIN)),
            new_base: (!target.exists).then(RasterImage::default),
            inverse,
            prev_selection: self.paint.selection.clone(),
            last_pos: None,
            tool,
            unsent: BTreeSet::new(),
            picked: None,
        };
        st.session = StrokeSession::new(st.plan.image);
        if matches!(st.kind, Kind::Fill) {
            self.paint_fill(&mut st, px);
        } else {
            self.paint_run(&mut st, &[(pos, pressure)]);
        }
        self.paint.stroke = Some(st);
        info
    }

    fn paint_fill(&mut self, st: &mut Stroke, start: IVec2) {
        let o = self.paint.opts;
        let sel = (!self.paint.selection.is_empty()).then(|| self.paint.selection.clone());
        let base = base_ref(&self.doc.images, &st.new_base, st.plan.image);
        let bounds = fill_bounds(base, start);
        let mut c = make_canvas(&mut st.session, base, sel.as_ref());
        let mut opts = FillOptions::new(bounds);
        opts.mode = if o.fill_global {
            FillMode::Global
        } else {
            FillMode::Contiguous
        };
        opts.connectivity = if o.fill_eight {
            Connectivity::Eight
        } else {
            Connectivity::Four
        };
        opts.tolerance = o.fill_tolerance;
        flood_fill(&mut c, start, self.paint.colors.foreground, &opts);
        st.unsent.extend(st.session.dirty_tiles());
    }

    /// Feed samples to the running stroke and keep the selection preview in step.
    fn paint_run(&mut self, st: &mut Stroke, cel_samples: &[(Vec2, f32)]) {
        let Some(&(last, _)) = cel_samples.last() else {
            return;
        };
        let mask = (!self.paint.selection.is_empty() && !matches!(st.kind, Kind::MoveSel { .. }))
            .then_some(&self.paint.selection);
        let env = Env {
            images: &self.doc.images,
            opts: self.paint.opts,
            fg: self.paint.colors.foreground,
            mask,
        };
        let px = floor_px(last);
        if let Kind::Lasso(pts) = &mut st.kind {
            for (p, _) in cel_samples {
                let q = floor_px(*p);
                if pts.last() != Some(&q) {
                    pts.push(q);
                }
            }
        }
        apply_samples(st, &env, cel_samples);
        if let Some(sel) = shape_selection(&st.kind, px) {
            self.paint.selection = sel;
        }
        if let Some(c) = st.picked {
            self.paint.colors.foreground = c;
        }
    }

    /// Drain the stroke's unsent tiles into a payload.
    fn paint_payload(&self, st: &mut Stroke, flags: u8) -> TilePayload {
        let base = base_ref(&self.doc.images, &st.new_base, st.plan.image);
        let tiles = std::mem::take(&mut st.unsent)
            .into_iter()
            .map(|c| (c, tile_for_wire(&st.session, base, c)))
            .collect();
        TilePayload::new(flags, st.plan.image.raw().get(), tiles)
    }

    /// More pointer samples for the running stroke: `(viewport x, y, pressure)`.
    pub fn paint_points(&mut self, samples: &[[f32; 3]]) -> TilePayload {
        let Some(mut st) = self.paint.stroke.take() else {
            return TilePayload::flags_only(0);
        };
        let cel: Vec<(Vec2, f32)> = samples
            .iter()
            .map(|s| {
                (
                    self.screen_to_cel(&st.inverse, Vec2::new(s[0], s[1])),
                    s[2].clamp(0.0, 1.0),
                )
            })
            .collect();
        self.paint_run(&mut st, &cel);
        let mut flags = 0;
        if st.picked.is_some() || matches!(st.kind, Kind::Marquee { .. } | Kind::Lasso(_)) {
            flags |= FLAG_STATE_CHANGED;
        }
        let p = self.paint_payload(&mut st, flags);
        self.paint.stroke = Some(st);
        p
    }

    /// Finish the stroke at the last position: one undo step when it changed pixels.
    pub fn paint_end(&mut self, last: Option<[f32; 3]>) -> TilePayload {
        let Some(mut st) = self.paint.stroke.take() else {
            return TilePayload::flags_only(0);
        };
        if let Some(s) = last {
            let cel = [(
                self.screen_to_cel(&st.inverse, Vec2::new(s[0], s[1])),
                s[2].clamp(0.0, 1.0),
            )];
            self.paint_run(&mut st, &cel);
        }
        let mut flags = FLAG_STATE_CHANGED;
        match &st.kind {
            Kind::Marquee { from } => {
                // A click without a drag clears the selection, like Aseprite.
                if st.last_pos.map(floor_px).is_none_or(|p| p == *from)
                    && self.paint.selection.bounds().w <= 1
                    && self.paint.selection.bounds().h <= 1
                {
                    self.paint.selection = Selection::empty();
                }
            }
            Kind::Picker => {
                if let Some(c) = st.picked {
                    self.paint.colors.set_foreground(c);
                }
            }
            Kind::MoveSel { from, sel, .. } => {
                if let Some(p) = st.last_pos {
                    self.paint.selection = sel.translated(floor_px(p) - *from);
                }
            }
            _ => {}
        }
        // Every touched tile goes out once more with its final content.
        st.unsent.extend(st.session.dirty_tiles());
        let payload = self.paint_payload(&mut st, 0);
        let changed = self.paint_commit(st);
        if changed {
            flags |= FLAG_DOC_CHANGED;
        }
        TilePayload::new(flags, payload.image, payload.tiles)
    }

    /// Abandon the running stroke: tiles go back to the document's pixels.
    pub fn paint_cancel(&mut self) -> TilePayload {
        let Some(st) = self.paint.stroke.take() else {
            return TilePayload::flags_only(0);
        };
        self.paint.selection = st.prev_selection.clone();
        let tiles = st
            .session
            .before_tiles()
            .into_iter()
            .map(|(c, t)| (c, t.filter(|t| t.0.iter().any(|&b| b != 0))))
            .collect();
        TilePayload::new(FLAG_STATE_CHANGED, st.plan.image.raw().get(), tiles)
    }

    /// Turn the finished stroke into commands. `true` when the document changed.
    fn paint_commit(&mut self, st: Stroke) -> bool {
        let Stroke {
            kind,
            plan,
            session,
            new_base,
            last_pos,
            tool,
            ..
        } = st;
        if !tool.paints() && !matches!(kind, Kind::Fill) {
            return false;
        }
        let skeleton = self.skeleton;
        let mut cmds: Vec<Command> = Vec::new();
        if new_base.is_some() {
            // A cel that did not exist: image, cel and key in one step.
            let tiles: BTreeMap<TileCoord, TileData> = session
                .after_tiles()
                .into_iter()
                .filter_map(|(c, t)| t.map(|t| (c, t)))
                .collect();
            if tiles.is_empty() {
                return false;
            }
            let Some(sk) = self.skeleton() else {
                return false;
            };
            let skin = self.edit_skin_of(sk);
            let att = match (plan.att, plan.new_att) {
                (Some(a), _) => a,
                (None, Some(a)) => {
                    cmds.push(Command::SetAttachment {
                        skeleton,
                        skin,
                        slot: plan.slot,
                        attachment: a,
                        payload: Some(Attachment::Sequence {
                            cels: BTreeMap::new(),
                            local_transform: Transform2D::IDENTITY,
                            import: None,
                        }),
                    });
                    cmds.push(Command::SetSlotDefaultAttachment {
                        skeleton,
                        slot: plan.slot,
                        attachment: Some(a),
                    });
                    a
                }
                (None, None) => return false,
            };
            let Some(cel) = plan.new_cel else {
                return false;
            };
            cmds.push(Command::SetImage {
                image: plan.image,
                payload: Some(RasterImage { tiles }),
            });
            cmds.push(Command::SetCel {
                skeleton,
                skin,
                slot: plan.slot,
                attachment: att,
                cel,
                payload: Some(Cel {
                    source: CelSource::Raster(plan.image),
                    offset: plan.offset,
                }),
            });
            if let Some(clip) = self.active_clip_id() {
                cmds.push(Command::SetKeyframe {
                    clip,
                    target: TrackTarget::Cel(plan.slot, att),
                    key: KeyValue::Cel(Keyframe::stepped(plan.key_time, Some(cel))),
                });
            }
        } else if let Some(cmd) = session.finish() {
            cmds.push(cmd);
        }
        if cmds.is_empty() {
            return false;
        }
        if self.run_transaction_ok("Draw", cmds) {
            self.paint.colors.push_recent(self.paint.colors.foreground);
            if let Some(p) = last_pos
                && matches!(kind, Kind::Pencil(_) | Kind::Shape { .. } | Kind::Brush(_))
            {
                self.paint.last_pixel = Some((plan.slot, floor_px(p)));
            }
            true
        } else {
            self.paint.bump_epoch();
            false
        }
    }

    /// The whole pixel content of an image as a full-image payload (the frontend fetches this when
    /// it has no texture, or after undo, redo or open).
    pub fn paint_image_payload(&self, image: ImageId) -> TilePayload {
        let tiles = self
            .doc
            .images
            .get(&image)
            .map(|img| {
                img.tiles
                    .iter()
                    .map(|(c, t)| {
                        (
                            *c,
                            (t.is_valid() && t.0.iter().any(|&b| b != 0)).then(|| t.clone()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        TilePayload::new(FLAG_FULL_IMAGE, image.raw().get(), tiles)
    }

    // ----- imported art -----

    /// Replace the selected layer's imported pictures by Petunia-drawn cels. The layer stops
    /// following its source file. One undo step.
    pub fn paint_convert(&mut self) -> Result<(), String> {
        let Resolved::NeedsConvert(t) = self.paint_resolve() else {
            return Err("this layer has nothing to convert".into());
        };
        let slot = t.plan.slot;
        let Some(att_id) = t.plan.att else {
            return Err("the layer has no image".into());
        };
        let skeleton = self.skeleton;
        let sk = self.skeleton().ok_or("no skeleton")?;
        let skin = self.edit_skin_of(sk);
        let current = sk
            .attachment(skin, slot, att_id)
            .ok_or("the layer's image is missing")?
            .clone();
        let mut cmds: Vec<Command> = Vec::new();
        let new_att = match current {
            Attachment::Sprite {
                asset,
                region,
                pivot,
                local_transform,
                ..
            } => {
                let img = self.raster_from_asset(asset, region)?;
                let (image, cel): (ImageId, CelId) = (self.ids.mint(), self.ids.mint());
                cmds.push(Command::SetImage {
                    image,
                    payload: Some(img),
                });
                if let Some(clip) = self.active_clip_id() {
                    cmds.push(Command::SetKeyframe {
                        clip,
                        target: TrackTarget::Cel(slot, att_id),
                        key: KeyValue::Cel(Keyframe::stepped(Ticks(0), Some(cel))),
                    });
                }
                Attachment::Sequence {
                    cels: BTreeMap::from([(
                        cel,
                        Cel {
                            source: CelSource::Raster(image),
                            offset: Vec2::new(-pivot.x, -pivot.y),
                        },
                    )]),
                    local_transform,
                    import: None,
                }
            }
            Attachment::Sequence {
                cels,
                local_transform,
                ..
            } => {
                let mut out = BTreeMap::new();
                for (id, cel) in cels {
                    match cel.source {
                        CelSource::Asset { asset, region, .. } => {
                            let img = self.raster_from_asset(asset, region)?;
                            let image: ImageId = self.ids.mint();
                            cmds.push(Command::SetImage {
                                image,
                                payload: Some(img),
                            });
                            out.insert(
                                id,
                                Cel {
                                    source: CelSource::Raster(image),
                                    offset: cel.offset,
                                },
                            );
                        }
                        CelSource::Raster(_) => {
                            out.insert(id, cel);
                        }
                    }
                }
                Attachment::Sequence {
                    cels: out,
                    local_transform,
                    import: None,
                }
            }
            _ => return Err("this layer cannot be converted".into()),
        };
        cmds.push(Command::SetAttachment {
            skeleton,
            skin,
            slot,
            attachment: att_id,
            payload: Some(new_att),
        });
        self.message.clear();
        if !self.run_transaction("Convert layer to drawn cels", cmds) {
            return Err(self.message.clone());
        }
        self.paint.bump_epoch();
        self.message = "Layer converted to Petunia-drawn cels; live reload ended for it".into();
        Ok(())
    }

    /// The pixels of an imported image (or a region of it) as tiles at the origin.
    fn raster_from_asset(
        &self,
        asset: petunia_core::id::AssetId,
        region: Option<[u32; 4]>,
    ) -> Result<RasterImage, String> {
        let png = self
            .images
            .png(&self.doc, self.path.as_deref(), asset)
            .ok_or("the image file is missing")?;
        let img = petunia_import::decode_png(&png).map_err(|e| e.to_string())?;
        let [rx, ry, rw, rh] = region.unwrap_or([0, 0, img.width, img.height]);
        if rx.saturating_add(rw) > img.width || ry.saturating_add(rh) > img.height {
            return Err("the image region is outside the image".into());
        }
        let mut px = Vec::with_capacity(rw as usize * rh as usize * 4);
        for y in ry..ry + rh {
            let s = (y as usize * img.width as usize + rx as usize) * 4;
            px.extend_from_slice(&img.pixels[s..s + rw as usize * 4]);
        }
        petunia_paint::from_rgba(rw, rh, &px, IVec2::ZERO).ok_or_else(|| "bad image size".into())
    }
}

// ------------------------------------------------------------------------------------ options and colours

impl Editor {
    pub fn paint_set_tool(&mut self, tool: PaintTool) {
        if self.paint.stroke.is_none() {
            self.paint.tool = tool;
        }
    }

    /// Set one option by its wire name (`size`, `pixelPerfect`, `brushSize`, `hardness`,
    /// `opacity`, `pressure`, `fillGlobal`, `fillEight`, `fillTolerance`, `filled`,
    /// `setupPose`). Booleans are `0` or `1`.
    pub fn paint_set_option(&mut self, key: &str, v: f64) -> Result<(), String> {
        if !v.is_finite() {
            return Err("not a number".into());
        }
        let o = &mut self.paint.opts;
        let on = v >= 0.5;
        match key {
            "size" => o.size = (v.round() as i64).clamp(1, 64) as u32,
            "pixelPerfect" => o.pixel_perfect = on,
            "brushSize" => o.brush_size = (v as f32).clamp(1.0, 256.0),
            "hardness" => o.hardness = (v as f32).clamp(0.0, 1.0),
            "opacity" => o.opacity = (v as f32).clamp(0.0, 1.0),
            "pressure" => o.pressure = on,
            "fillGlobal" => o.fill_global = on,
            "fillEight" => o.fill_eight = on,
            "fillTolerance" => o.fill_tolerance = (v.round() as i64).clamp(0, 255) as u8,
            "filled" => o.filled = on,
            "setupPose" => self.paint.setup_pose = on,
            other => return Err(format!("unknown paint option {other:?}")),
        }
        Ok(())
    }

    /// Change the active tool's size one step (`[` and `]`).
    pub fn paint_size_step(&mut self, delta: i32) {
        let o = &mut self.paint.opts;
        if self.paint.tool == PaintTool::Brush {
            let s = (o.brush_size as i32 + delta * (1 + o.brush_size as i32 / 12)).clamp(1, 256);
            o.brush_size = s as f32;
        } else {
            o.size = (o.size as i32 + delta).clamp(1, 64) as u32;
        }
    }

    /// `which`: `"fg"` or `"bg"`. Dragging on the wheel does not flood the recent list.
    pub fn paint_set_color(&mut self, which: &str, c: Rgba, remember: bool) -> Result<(), String> {
        let cs = &mut self.paint.colors;
        match which {
            "fg" => cs.foreground = c,
            "bg" => cs.background = c,
            other => return Err(format!("unknown colour slot {other:?}")),
        }
        if remember {
            cs.push_recent(c);
        }
        Ok(())
    }

    pub fn paint_swap_colors(&mut self) {
        self.paint.colors.swap();
    }

    pub fn paint_default_colors(&mut self) {
        self.paint.colors.foreground = [0, 0, 0, 255];
        self.paint.colors.background = [255, 255, 255, 255];
    }

    pub fn paint_deselect(&mut self) {
        if self.paint.stroke.is_none() {
            self.paint.selection = Selection::empty();
        }
    }

    // ----- palettes (project data, undoable) -----

    fn palettes_edit(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Vec<Palette>) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.modal.is_some() || self.mesh_busy() || self.history.in_transaction() {
            return Err("Finish the current operation first".into());
        }
        let mut settings = self.doc.settings.clone();
        f(&mut settings.palettes)?;
        if settings == self.doc.settings {
            return Ok(());
        }
        if !self.run_transaction_ok(label, vec![Command::SetProjectSettings { settings }]) {
            return Err(self.message.clone());
        }
        Ok(())
    }

    pub fn palette_select(&mut self, index: usize) {
        if index < self.doc.settings.palettes.len() {
            self.paint.palette = index;
        }
    }

    /// New palette; `colors` seeds it (for example the recent colours). It becomes the active one.
    pub fn palette_new(&mut self, name: &str, colors: &[Rgba]) -> Result<(), String> {
        let name = if name.trim().is_empty() {
            format!("Palette {}", self.doc.settings.palettes.len() + 1)
        } else {
            name.trim().to_string()
        };
        self.palette_add(Palette {
            name,
            entries: colors
                .iter()
                .map(|c| PaletteEntry {
                    color: *c,
                    name: None,
                })
                .collect(),
        })
    }

    pub fn palette_add(&mut self, p: Palette) -> Result<(), String> {
        let n = self.doc.settings.palettes.len();
        self.palettes_edit("Add palette", |v| {
            v.push(p);
            Ok(())
        })?;
        self.paint.palette = n;
        Ok(())
    }

    pub fn palette_remove(&mut self, index: usize) -> Result<(), String> {
        self.palettes_edit("Remove palette", |v| {
            if index >= v.len() {
                return Err("no such palette".into());
            }
            v.remove(index);
            Ok(())
        })?;
        self.paint.palette = self
            .paint
            .palette
            .min(self.doc.settings.palettes.len().saturating_sub(1));
        Ok(())
    }

    pub fn palette_rename(&mut self, index: usize, name: &str) -> Result<(), String> {
        let name = name.trim().to_string();
        self.palettes_edit("Rename palette", |v| {
            v.get_mut(index).ok_or("no such palette")?.name = name;
            Ok(())
        })
    }

    pub fn palette_add_color(&mut self, index: usize, c: Rgba) -> Result<(), String> {
        self.palettes_edit("Add palette colour", |v| {
            let p = v.get_mut(index).ok_or("no such palette")?;
            if p.entries.len() >= crate::palette_io::MAX_COLORS {
                return Err("the palette is full".into());
            }
            p.entries.push(PaletteEntry {
                color: c,
                name: None,
            });
            Ok(())
        })
    }

    pub fn palette_remove_color(&mut self, index: usize, color: usize) -> Result<(), String> {
        self.palettes_edit("Remove palette colour", |v| {
            let p = v.get_mut(index).ok_or("no such palette")?;
            if color >= p.entries.len() {
                return Err("no such colour".into());
            }
            p.entries.remove(color);
            Ok(())
        })
    }

    /// Make palette entry `color` the foreground colour (or the background with `background`).
    pub fn palette_pick(&mut self, index: usize, color: usize, background: bool) {
        let Some(c) = self
            .doc
            .settings
            .palettes
            .get(index)
            .and_then(|p| p.entries.get(color))
            .map(|e| e.color)
        else {
            return;
        };
        let _ = self.paint_set_color(if background { "bg" } else { "fg" }, c, true);
    }

    /// Load a palette file's text (`.gpl` or `.json`) as a new project palette.
    pub fn palette_import(&mut self, path: &str, text: &str) -> Result<(), String> {
        let stem = std::path::Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Palette");
        let p = crate::palette_io::read_palette(path, text, stem)?;
        if p.entries.is_empty() {
            return Err("the file has no colours".into());
        }
        self.palette_add(p)
    }

    /// The text of palette `index` in the format `path`'s extension names.
    pub fn palette_export(&self, index: usize, path: &str) -> Result<String, String> {
        let p = self
            .doc
            .settings
            .palettes
            .get(index)
            .ok_or("no such palette")?;
        crate::palette_io::write_palette(path, p)
    }
}

// ------------------------------------------------------------------------------------ input routing

/// Parse a wire image id (16 lowercase hex digits).
pub fn parse_image_id(hex: &str) -> Result<ImageId, String> {
    petunia_core::id::parse_hex_id(hex).map(ImageId::from_raw)
}

/// What the paint mode does with a DOM event before the generic router sees it. `true` = handled,
/// the router must not see it (so `G`, `R`, `S` never start a modal operator while painting, and
/// left clicks never select bones: strokes arrive through the paint commands).
pub fn route_event(ed: &mut Editor, ev: &InputEvent, text_focus: bool, in_viewport: bool) -> bool {
    if ed.mode != EditorMode::Paint {
        return false;
    }
    match *ev {
        InputEvent::Key { key, mods } => {
            if text_focus {
                return false;
            }
            match key {
                Key::Char(c) if mods.ctrl => {
                    if c == 'd' && !mods.shift {
                        ed.paint_deselect();
                        return true;
                    }
                    false
                }
                Key::Char(_) if mods.alt && !mods.ctrl => {
                    // Alt is the momentary eyedropper; Alt+letter does nothing else here.
                    true
                }
                Key::Char(c) => {
                    if !in_viewport {
                        return false;
                    }
                    match c {
                        'x' => ed.paint_swap_colors(),
                        'd' => ed.paint_default_colors(),
                        other => {
                            if let Some(t) = PaintTool::from_hotkey(other) {
                                ed.paint_set_tool(t);
                            }
                        }
                    }
                    true
                }
                Key::Escape if in_viewport => {
                    ed.paint_deselect();
                    true
                }
                Key::Home => false,
                _ => false,
            }
        }
        InputEvent::Text(c) => {
            if text_focus || !in_viewport {
                return false;
            }
            match c {
                '[' => ed.paint_size_step(-1),
                ']' => ed.paint_size_step(1),
                _ => return false,
            }
            true
        }
        InputEvent::Button {
            button: crate::input::Button::Left,
            ..
        } => in_viewport || ed.paint.stroking(),
        _ => false,
    }
}

// ------------------------------------------------------------------------------------ view

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteView {
    pub name: String,
    pub colors: Vec<Rgba>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetView {
    pub slot: String,
    /// `"ready"`, `"convert"` or `"unavailable"`.
    pub status: &'static str,
    pub message: String,
    /// The drawn image of the cel at the playhead (hex id), if it has one.
    pub image: Option<String>,
    /// Cel pixels to world, `[a, b, c, d, tx, ty]`.
    pub cel_to_world: [f32; 6],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionView {
    /// `[x, y, w, h]` in cel pixels.
    pub bounds: [i32; 4],
    /// Outline segments `[x0, y0, x1, y1]` in cel pixel corners (empty for huge selections: the
    /// frontend then draws the bounds).
    pub edges: Vec<[i32; 4]>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaintView {
    pub tool: PaintTool,
    pub options: PaintOptions,
    pub foreground: Rgba,
    pub background: Rgba,
    pub recent: Vec<Rgba>,
    pub setup_pose: bool,
    pub target: Option<TargetView>,
    pub selection: Option<SelectionView>,
    pub palettes: Vec<PaletteView>,
    pub palette: usize,
    /// Cached pixel textures are stale when this changes.
    pub epoch: u32,
}

/// Outline of a selection as unit-edge runs, or empty when there would be too many.
pub fn selection_edges(sel: &Selection) -> Vec<[i32; 4]> {
    const MAX: usize = 4000;
    let b = sel.bounds();
    let mut out: Vec<[i32; 4]> = Vec::new();
    // Horizontal edges between row y-1 and y, merged along x; then vertical edges.
    for y in b.y..=b.y + b.h as i32 {
        let mut run: Option<i32> = None;
        for x in b.x..=b.x + b.w as i32 {
            let edge = x < b.x + b.w as i32 && sel.contains(x, y) != sel.contains(x, y - 1);
            match (edge, run) {
                (true, None) => run = Some(x),
                (false, Some(s)) => {
                    out.push([s, y, x, y]);
                    run = None;
                }
                _ => {}
            }
        }
        if out.len() > MAX {
            return Vec::new();
        }
    }
    for x in b.x..=b.x + b.w as i32 {
        let mut run: Option<i32> = None;
        for y in b.y..=b.y + b.h as i32 {
            let edge = y < b.y + b.h as i32 && sel.contains(x, y) != sel.contains(x - 1, y);
            match (edge, run) {
                (true, None) => run = Some(y),
                (false, Some(s)) => {
                    out.push([x, s, x, y]);
                    run = None;
                }
                _ => {}
            }
        }
        if out.len() > MAX {
            return Vec::new();
        }
    }
    out
}

/// What the Paint panels need. Cheap outside Paint mode.
pub fn paint_view(ed: &Editor) -> PaintView {
    let paint = &ed.paint;
    let target = (ed.mode == EditorMode::Paint).then(|| match ed.paint_resolve() {
        r @ (Resolved::Ready(_) | Resolved::NeedsConvert(_)) => {
            let convert = matches!(r, Resolved::NeedsConvert(_));
            let (Resolved::Ready(t) | Resolved::NeedsConvert(t)) = r else {
                unreachable!()
            };
            TargetView {
                slot: id_hex(t.plan.slot),
                status: if convert { "convert" } else { "ready" },
                message: String::new(),
                image: t.exists.then(|| id_hex(t.plan.image)),
                cel_to_world: affine_row(&t.matrix),
            }
        }
        Resolved::Unavailable(m) => TargetView {
            slot: String::new(),
            status: "unavailable",
            message: m,
            image: None,
            cel_to_world: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        },
    });
    let selection = (!paint.selection.is_empty()).then(|| {
        let b = paint.selection.bounds();
        SelectionView {
            bounds: [b.x, b.y, b.w as i32, b.h as i32],
            edges: selection_edges(&paint.selection),
        }
    });
    PaintView {
        tool: paint.tool,
        options: paint.opts,
        foreground: paint.colors.foreground,
        background: paint.colors.background,
        recent: paint.colors.recent.clone(),
        setup_pose: paint.setup_pose,
        target,
        selection,
        palettes: ed
            .doc
            .settings
            .palettes
            .iter()
            .map(|p| PaletteView {
                name: p.name.clone(),
                colors: p.entries.iter().map(|e| e.color).collect(),
            })
            .collect(),
        palette: paint.palette,
        epoch: paint.epoch,
    }
}

/// The viewport sprite of a drawn cel (`None` while the image has no pixels).
#[allow(clippy::too_many_arguments)]
pub fn raster_sprite_view(
    ed: &Editor,
    image: ImageId,
    offset: Vec2,
    slot: String,
    matrix: [f32; 6],
    opacity: f32,
    color: [f32; 3],
    blend: &'static str,
) -> Option<crate::sprites::SpriteView> {
    let ext = image_extent(ed.doc.images.get(&image)?)?;
    let (x0, y0) = (ext.x as f32, ext.y as f32);
    let (x1, y1) = (x0 + ext.w as f32, y0 + ext.h as f32);
    let id = id_hex(image);
    Some(crate::sprites::SpriteView {
        slot,
        image: format!("raster:{id}"),
        matrix,
        rect: [
            offset.x + x0,
            -(offset.y + y1),
            offset.x + x1,
            -(offset.y + y0),
        ],
        uv: [0.0, 0.0, 1.0, 1.0],
        opacity,
        color,
        blend,
        clip_base: None,
        raster: Some(crate::sprites::RasterSprite {
            id,
            epoch: ed.paint.epoch,
            origin: [offset.x, -offset.y],
        }),
    })
}

/// A layer thumbnail's region of a drawn cel: tight content bounds in cel pixels.
pub fn raster_thumb(ed: &Editor, image: ImageId) -> Option<(String, [i32; 2], u32, u32)> {
    let img = ed.doc.images.get(&image)?;
    let (min, max) = petunia_paint::content_bounds(img)?;
    Some((
        id_hex(image),
        [min.x, min.y],
        (max.x - min.x + 1) as u32,
        (max.y - min.y + 1) as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Button, InputEvent, Key};
    use petunia_core::skeleton::Slot;

    fn mods() -> Mods {
        Mods::default()
    }

    /// Paint mode on the demo project with an empty layer "scratch" on the root bone selected.
    fn paint_editor() -> (Editor, SlotId) {
        let mut e = Editor::new_project();
        let skeleton = e.skeleton;
        let root = e.skeleton().unwrap().root_bone;
        let slot: SlotId = e.ids.mint();
        e.doc
            .apply(Command::AddSlot {
                skeleton,
                id: slot,
                slot: Slot::new("scratch", root),
                parent: None,
                index: 0,
            })
            .unwrap();
        e.set_mode(EditorMode::Paint);
        e.select_layer(Some(slot));
        e.paint_set_option("pixelPerfect", 0.0).unwrap();
        (e, slot)
    }

    fn ready(e: &Editor) -> Target {
        match e.paint_resolve() {
            Resolved::Ready(t) => t,
            other => panic!("not ready: {other:?}"),
        }
    }

    /// Viewport position of the centre of cel pixel `(u, v)` for the layer's current target.
    fn screen_of(e: &Editor, u: i32, v: i32) -> Vec2 {
        let t = match e.paint_resolve() {
            Resolved::Ready(t) | Resolved::NeedsConvert(t) => t,
            other => panic!("{other:?}"),
        };
        let w = t
            .matrix
            .transform_point3(Vec3::new(u as f32 + 0.5, v as f32 + 0.5, 0.0));
        e.camera.world_to_screen(Vec2::new(w.x, w.y), e.view.center)
    }

    fn stroke(e: &mut Editor, cels: &[(i32, i32)]) -> TilePayload {
        let s: Vec<Vec2> = cels.iter().map(|&(u, v)| screen_of(e, u, v)).collect();
        let info = e.paint_begin(s[0], 1.0, mods());
        assert_eq!(info.status, "ok", "{}", info.message);
        let rest: Vec<[f32; 3]> = s[1..].iter().map(|p| [p.x, p.y, 1.0]).collect();
        if !rest.is_empty() {
            e.paint_points(&rest);
        }
        e.paint_end(None)
    }

    fn image_of(e: &Editor, slot: SlotId) -> (ImageId, &RasterImage) {
        let sk = e.skeleton().unwrap();
        let att = sk.slots[&slot].default_attachment.expect("attachment");
        let Some(Attachment::Sequence { cels, .. }) = sk.attachment(sk.default_skin, slot, att)
        else {
            panic!("not a sequence")
        };
        let CelSource::Raster(img) = cels.values().next().expect("a cel").source else {
            panic!("not raster")
        };
        (img, &e.doc.images[&img])
    }

    fn px(img: &RasterImage, x: i32, y: i32) -> [u8; 4] {
        petunia_paint::pixel_at(img, x, y)
    }

    #[test]
    fn a_degenerate_layer_matrix_refuses_painting() {
        let (mut e, _) = paint_editor();
        let s = screen_of(&e, 2, 2);
        let root = e.skeleton().unwrap().root_bone;
        let mut t = Transform2D::IDENTITY;
        t.scale_x = 0.0;
        e.set_rest(root, t);
        let info = e.paint_begin(s, 1.0, mods());
        assert_eq!(info.status, "unavailable", "{}", info.message);
        assert!(!e.paint.stroking());
    }

    #[test]
    fn undo_and_redo_are_refused_while_a_stroke_runs() {
        let (mut e, slot) = paint_editor();
        stroke(&mut e, &[(1, 1), (2, 1)]);
        let before = e.doc.clone();
        let s = screen_of(&e, 6, 6);
        assert_eq!(e.paint_begin(s, 1.0, mods()).status, "ok");
        assert!(e.paint.stroking());
        assert!(!e.undo(), "undo refused mid-stroke");
        assert!(!e.redo(), "redo refused mid-stroke");
        assert_eq!(e.doc, before);
        e.paint_end(None);
        assert!(e.undo(), "undo works again after the stroke");
        let _ = slot;
    }

    #[test]
    fn paint_begin_refuses_during_a_modal_or_open_transaction() {
        let (mut e, _) = paint_editor();
        let s = screen_of(&e, 2, 2);
        e.history.begin_transaction("something else");
        let info = e.paint_begin(s, 1.0, mods());
        assert_eq!(info.status, "unavailable");
        assert!(!e.paint.stroking());
        e.history.commit_transaction();
        assert_eq!(e.paint_begin(s, 1.0, mods()).status, "ok");
        e.paint_cancel();
    }

    #[test]
    fn first_stroke_on_an_empty_cel_creates_image_cel_and_key_in_one_undo_step() {
        let (mut e, slot) = paint_editor();
        e.paint_set_color("fg", [200, 10, 20, 255], false).unwrap();
        let depth = e.history.undo_len();
        let payload = stroke(&mut e, &[(3, 4), (4, 4), (5, 4)]);
        assert_ne!(payload.flags & FLAG_DOC_CHANGED, 0);
        assert_eq!(e.history.undo_len(), depth + 1, "one undo step");
        let (img, pixels) = image_of(&e, slot);
        assert_eq!(px(pixels, 4, 4), [200, 10, 20, 255]);
        assert_eq!(payload.image, img.raw().get());
        assert!(!payload.tiles.is_empty());
        // The cel is keyed at the playhead.
        let sk = e.skeleton().unwrap();
        let att = sk.slots[&slot].default_attachment.unwrap();
        let (_, clip) = e.active_clip().unwrap();
        assert!(matches!(
            clip.tracks.get(&TrackTarget::Cel(slot, att)),
            Some(Track::Cel(k)) if k.len() == 1
        ));
        // One undo removes cel, image and key; redo brings them back.
        assert!(e.undo());
        assert!(e.doc.images.is_empty());
        assert!(
            e.skeleton().unwrap().slots[&slot]
                .default_attachment
                .is_none()
        );
        assert!(e.redo());
        assert_eq!(px(image_of(&e, slot).1, 5, 4), [200, 10, 20, 255]);
    }

    #[test]
    fn later_strokes_edit_the_same_cel_with_set_tiles() {
        let (mut e, slot) = paint_editor();
        stroke(&mut e, &[(1, 1), (2, 1)]);
        let (img, _) = image_of(&e, slot);
        let depth = e.history.undo_len();
        e.paint_set_color("fg", [0, 255, 0, 255], false).unwrap();
        stroke(&mut e, &[(10, 10), (11, 10)]);
        assert_eq!(e.history.undo_len(), depth + 1);
        assert_eq!(image_of(&e, slot).0, img, "same image");
        assert_eq!(px(image_of(&e, slot).1, 11, 10), [0, 255, 0, 255]);
        assert!(e.undo());
        assert_eq!(px(image_of(&e, slot).1, 11, 10), [0; 4]);
        assert_ne!(
            px(image_of(&e, slot).1, 1, 1),
            [0; 4],
            "the first stroke stays"
        );
    }

    #[test]
    fn imported_cels_need_conversion_and_drawing_ends_live_reload() {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Paint);
        let sk = e.skeleton().unwrap();
        // "head" is an imported sprite (the demo's generated PNG).
        let head = *sk.slots.iter().find(|(_, s)| s.name == "head").unwrap().0;
        e.select_layer(Some(head));
        let c = e.view.center;
        let info = e.paint_begin(c, 1.0, mods());
        assert_eq!(info.status, "convert", "{}", info.message);
        assert!(e.paint.stroke.is_none(), "nothing was drawn");
        assert!(e.doc.images.is_empty());
        let depth = e.history.undo_len();
        e.paint_convert().unwrap();
        assert_eq!(
            e.history.undo_len(),
            depth + 1,
            "conversion is one undo step"
        );
        assert_eq!(e.doc.images.len(), 1);
        let sk = e.skeleton().unwrap();
        let att = sk.slots[&head].default_attachment.unwrap();
        match sk.attachment(sk.default_skin, head, att).unwrap() {
            Attachment::Sequence { cels, import, .. } => {
                assert!(import.is_none(), "live reload ended");
                assert!(
                    cels.values()
                        .all(|c| matches!(c.source, CelSource::Raster(_)))
                );
            }
            other => panic!("{other:?}"),
        }
        let info = e.paint_begin(c, 1.0, mods());
        assert_eq!(info.status, "ok");
        e.paint_end(None);
        // The converted art is the same picture: the head's outline colour is in the tiles.
        let (_, img) = image_of(&e, head);
        assert!(petunia_paint::content_bounds(img).is_some());
        // Undo restores the imported sprite.
        e.undo();
        e.undo();
        assert!(e.doc.images.is_empty());
        assert!(matches!(
            e.skeleton()
                .unwrap()
                .attachment(e.skeleton().unwrap().default_skin, head, att),
            Some(Attachment::Sprite { .. })
        ));
    }

    #[test]
    fn imported_sequence_layers_convert_all_their_cels() {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Paint);
        let sk = e.skeleton().unwrap();
        let eyes = sk
            .slots
            .iter()
            .find(|(id, _)| {
                sk.slots[*id].default_attachment.is_some_and(|a| {
                    matches!(
                        sk.attachment(sk.default_skin, **id, a),
                        Some(Attachment::Sequence { .. })
                    )
                })
            })
            .map(|(id, _)| *id)
            .expect("the demo has frame-by-frame layers");
        e.select_layer(Some(eyes));
        let assets_before = match e.skeleton().unwrap().attachment(
            e.skeleton().unwrap().default_skin,
            eyes,
            e.skeleton().unwrap().slots[&eyes]
                .default_attachment
                .unwrap(),
        ) {
            Some(Attachment::Sequence { cels, .. }) => cels.len(),
            _ => 0,
        };
        assert_eq!(e.paint_begin(e.view.center, 1.0, mods()).status, "convert");
        e.paint_convert().unwrap();
        assert_eq!(e.doc.images.len(), assets_before, "one image per cel");
    }

    #[test]
    fn the_brush_maps_through_a_rotated_bone_onto_the_right_pixels() {
        let (mut e, slot) = paint_editor();
        let root = e.skeleton().unwrap().root_bone;
        // The demo root is rotated a quarter turn at (0, -60). Make it a less friendly angle.
        e.set_rest(
            root,
            Transform2D {
                x: 30.0,
                y: -12.0,
                rotation: 0.6,
                ..Transform2D::IDENTITY
            },
        );
        let t = ready(&e);
        // Independent expectation: cel pixel (u, v) is bone-local (u, -v), rotated and moved.
        let (s, c) = (0.6f32.sin(), 0.6f32.cos());
        let want = |u: f32, v: f32| {
            let (lx, ly) = (u, -v);
            Vec2::new(30.0 + c * lx - s * ly, -12.0 + s * lx + c * ly)
        };
        for (u, v) in [(0.0, 0.0), (7.5, 3.5), (-4.5, 9.5)] {
            let got = t.matrix.transform_point3(Vec3::new(u, v, 0.0));
            assert!(
                (Vec2::new(got.x, got.y) - want(u, v)).length() < 1e-3,
                "{u},{v}"
            );
        }
        stroke(&mut e, &[(5, 3), (6, 3), (7, 3), (7, 4)]);
        let (_, img) = image_of(&e, slot);
        for p in [(5, 3), (6, 3), (7, 3), (7, 4)] {
            assert_ne!(px(img, p.0, p.1)[3], 0, "{p:?}");
        }
        let lit = (-8..16)
            .flat_map(|y| (-8..16).map(move |x| (x, y)))
            .filter(|&(x, y)| px(img, x, y)[3] != 0)
            .count();
        assert_eq!(lit, 4, "only the stroked pixels");
    }

    #[test]
    fn draw_in_setup_pose_shows_the_layer_unrotated() {
        let (mut e, slot) = paint_editor();
        stroke(&mut e, &[(2, 2), (3, 2)]);
        let sprites = |e: &Editor| crate::sprites::build_sprites(e, &e.pose_frame());
        let before = sprites(&e)
            .into_iter()
            .find(|s| s.slot == slot.to_string())
            .unwrap();
        // The demo root is rotated 90 degrees, so the matrix is not axis aligned.
        assert!(before.matrix[1].abs() > 0.5, "{:?}", before.matrix);
        e.paint_set_option("setupPose", 1.0).unwrap();
        let after = sprites(&e)
            .into_iter()
            .find(|s| s.slot == slot.to_string())
            .unwrap();
        assert_eq!(&after.matrix[..4], &[1.0, 0.0, 0.0, 1.0]);
        // Strokes now map through the unrotated matrix.
        let t = ready(&e);
        assert_eq!(&affine_row(&t.matrix)[..4], &[1.0, 0.0, 0.0, -1.0]);
        e.paint_set_option("setupPose", 0.0).unwrap();
    }

    #[test]
    fn pixel_mode_snaps_the_target_origin_half_up() {
        let (mut e, _) = paint_editor();
        e.set_pixel_mode(true);
        let root = e.skeleton().unwrap().root_bone;
        e.set_rest(
            root,
            Transform2D {
                x: 0.5,
                y: -0.5,
                ..Transform2D::IDENTITY
            },
        );
        e.paint_set_option("setupPose", 1.0).unwrap();
        let m = affine_row(&ready(&e).matrix);
        assert_eq!((m[4], m[5]), (1.0, 0.0));
    }

    #[test]
    fn fill_stays_inside_the_cel_bounds_and_the_selection() {
        let (mut e, slot) = paint_editor();
        // A box outline, then a fill inside it.
        e.paint_set_tool(PaintTool::Rect);
        stroke(&mut e, &[(10, 10), (20, 20)]);
        e.paint_set_tool(PaintTool::Fill);
        e.paint_set_color("fg", [0, 0, 255, 255], false).unwrap();
        stroke(&mut e, &[(15, 15)]);
        let (_, img) = image_of(&e, slot);
        assert_eq!(px(img, 15, 15), [0, 0, 255, 255]);
        assert_eq!(px(img, 11, 19), [0, 0, 255, 255]);
        assert_eq!(px(img, 25, 25), [0; 4], "the outline holds the fill");
        // Open area: the fill is bounded by the tiles of the cel (here the one tile), not the plane.
        let bounds = fill_bounds(img, IVec2::new(30, 30));
        assert_eq!((bounds.x, bounds.y, bounds.w, bounds.h), (0, 0, 64, 64));
        let far = fill_bounds(img, IVec2::new(1000, -5));
        assert!(far.contains(30, 30) && far.contains(1000, -5));
        e.paint_set_color("fg", [255, 255, 0, 255], false).unwrap();
        stroke(&mut e, &[(40, 40)]);
        let (_, img) = image_of(&e, slot);
        assert_eq!(px(img, 63, 63), [255, 255, 0, 255]);
        assert_eq!(px(img, 64, 0), [0; 4], "never past the cel's tiles");
        assert_eq!(px(img, 0, 64), [0; 4]);
    }

    #[test]
    fn selections_clip_every_tool_and_move_selection_moves_pixels() {
        let (mut e, slot) = paint_editor();
        stroke(&mut e, &[(0, 0)]); // make the cel exist
        e.paint_set_tool(PaintTool::Marquee);
        stroke(&mut e, &[(10, 10), (19, 19)]);
        assert_eq!(e.paint.selection.bounds(), PixelRect::new(10, 10, 10, 10));
        e.paint_set_tool(PaintTool::Pencil);
        e.paint_set_color("fg", [255, 0, 0, 255], false).unwrap();
        stroke(&mut e, &[(5, 15), (25, 15)]);
        let (_, img) = image_of(&e, slot);
        assert_eq!(px(img, 12, 15), [255, 0, 0, 255]);
        assert_eq!(px(img, 5, 15), [0; 4], "outside the selection");
        assert_eq!(px(img, 25, 15), [0; 4]);
        // Move the selected pixels 20 to the right.
        e.paint_set_tool(PaintTool::MoveSel);
        stroke(&mut e, &[(12, 12), (32, 12)]);
        let (_, img) = image_of(&e, slot);
        assert_eq!(px(img, 12, 15), [0; 4], "source cleared");
        assert_eq!(px(img, 32, 15), [255, 0, 0, 255]);
        assert_eq!(e.paint.selection.bounds(), PixelRect::new(30, 10, 10, 10));
        // Lasso and deselect.
        e.paint_set_tool(PaintTool::Lasso);
        stroke(&mut e, &[(0, 0), (8, 0), (8, 8), (0, 8)]);
        assert!(!e.paint.selection.is_empty());
        e.paint_deselect();
        assert!(e.paint.selection.is_empty());
    }

    #[test]
    fn eyedropper_and_alt_pick_the_colour_under_the_cursor() {
        let (mut e, _) = paint_editor();
        e.paint_set_color("fg", [9, 8, 7, 255], false).unwrap();
        stroke(&mut e, &[(4, 4)]);
        e.paint_set_color("fg", [1, 1, 1, 255], false).unwrap();
        let s = screen_of(&e, 4, 4);
        let info = e.paint_begin(
            s,
            1.0,
            Mods {
                alt: true,
                ..Mods::default()
            },
        );
        assert_eq!(info.tool, PaintTool::Picker);
        e.paint_end(None);
        assert_eq!(e.paint.colors.foreground, [9, 8, 7, 255]);
    }

    #[test]
    fn locked_layers_and_a_missing_layer_refuse_strokes() {
        let (mut e, slot) = paint_editor();
        e.toggle_layer_locked(crate::layers::LayerRef::Layer(slot));
        assert_eq!(
            e.paint_begin(e.view.center, 1.0, mods()).status,
            "unavailable"
        );
        e.toggle_layer_locked(crate::layers::LayerRef::Layer(slot));
        e.select_layer(None);
        assert_eq!(
            e.paint_begin(e.view.center, 1.0, mods()).status,
            "unavailable"
        );
    }

    #[test]
    fn eraser_needs_a_cel_and_removes_pixels() {
        let (mut e, slot) = paint_editor();
        e.paint_set_tool(PaintTool::Eraser);
        assert_eq!(
            e.paint_begin(e.view.center, 1.0, mods()).status,
            "unavailable"
        );
        e.paint_set_tool(PaintTool::Pencil);
        stroke(&mut e, &[(3, 3), (4, 3)]);
        e.paint_set_tool(PaintTool::Eraser);
        stroke(&mut e, &[(3, 3)]);
        let (_, img) = image_of(&e, slot);
        assert_eq!(px(img, 3, 3), [0; 4]);
        assert_ne!(px(img, 4, 3)[3], 0);
    }

    #[test]
    fn soft_brush_with_pressure_paints_a_gradient() {
        let (mut e, slot) = paint_editor();
        e.paint_set_tool(PaintTool::Brush);
        e.paint_set_option("brushSize", 20.0).unwrap();
        e.paint_set_option("hardness", 0.0).unwrap();
        let a = screen_of(&e, 30, 30);
        e.paint_begin(a, 1.0, mods());
        let b = screen_of(&e, 36, 30);
        e.paint_points(&[[b.x, b.y, 0.2]]);
        e.paint_end(None);
        let (_, img) = image_of(&e, slot);
        let centre = px(img, 30, 30)[3];
        let edge = px(img, 38, 30)[3];
        assert!(centre > edge && edge > 0, "{centre} {edge}");
        assert!(centre > 200);
    }

    #[test]
    fn shape_previews_return_the_tiles_they_leave_behind_and_cancel_restores() {
        let (mut e, slot) = paint_editor();
        stroke(&mut e, &[(1, 1)]);
        e.paint_set_tool(PaintTool::Line);
        let a = screen_of(&e, 2, 2);
        e.paint_begin(a, 1.0, mods());
        let far = screen_of(&e, 150, 2);
        let p = e.paint_points(&[[far.x, far.y, 1.0]]);
        assert!(p.tiles.len() >= 3, "{} tiles", p.tiles.len());
        let near = screen_of(&e, 10, 2);
        let p = e.paint_points(&[[near.x, near.y, 1.0]]);
        let cleared = p
            .tiles
            .iter()
            .filter(|(c, t)| c.x >= 1 && t.is_none())
            .count();
        assert!(cleared >= 1, "tiles the shorter line left are sent cleared");
        let depth = e.history.undo_len();
        let cancel = e.paint_cancel();
        assert!(!cancel.tiles.is_empty());
        let base = &e.doc.images[&image_of(&e, slot).0];
        for (c, t) in &cancel.tiles {
            assert_eq!(
                t.as_ref(),
                base.tiles.get(c),
                "cancel sends the document's tiles"
            );
        }
        assert_eq!(e.history.undo_len(), depth, "cancel changes nothing");
        assert_eq!(px(image_of(&e, slot).1, 5, 2), [0; 4]);
    }

    #[test]
    fn hotkeys_route_to_tools_and_never_start_modal_operators() {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Paint);
        let key = |c: char| InputEvent::Key {
            key: Key::Char(c),
            mods: mods(),
        };
        assert!(route_event(&mut e, &key('g'), false, true));
        assert_eq!(e.paint.tool, PaintTool::Fill);
        assert!(
            route_event(&mut e, &key('r'), false, true),
            "R is swallowed"
        );
        assert!(e.modal.is_none());
        for (c, t) in [
            ('b', PaintTool::Pencil),
            ('e', PaintTool::Eraser),
            ('l', PaintTool::Line),
            ('i', PaintTool::Picker),
            ('m', PaintTool::Marquee),
        ] {
            route_event(&mut e, &key(c), false, true);
            assert_eq!(e.paint.tool, t);
        }
        // Text fields keep their keys; clicks over the viewport are strokes, not bone picks.
        assert!(!route_event(&mut e, &key('g'), true, true));
        let click = InputEvent::Button {
            button: Button::Left,
            pressed: true,
            pos: Vec2::ZERO,
            mods: mods(),
        };
        assert!(route_event(&mut e, &click, false, true));
        assert!(!route_event(&mut e, &click, false, false));
        e.set_mode(EditorMode::Setup);
        assert!(
            !route_event(&mut e, &key('g'), false, true),
            "only Paint mode intercepts"
        );
        // x swaps, [ ] resize.
        e.set_mode(EditorMode::Paint);
        e.paint.colors.foreground = [1, 2, 3, 255];
        route_event(&mut e, &key('x'), false, true);
        assert_eq!(e.paint.colors.background, [1, 2, 3, 255]);
        route_event(&mut e, &InputEvent::Text(']'), false, true);
        assert_eq!(e.paint.opts.size, 2);
    }

    #[test]
    fn palettes_are_project_data_with_undo() {
        let (mut e, _) = paint_editor();
        e.palette_new("Warm", &[[255, 0, 0, 255]]).unwrap();
        e.palette_add_color(0, [0, 255, 0, 255]).unwrap();
        assert_eq!(e.doc.settings.palettes[0].entries.len(), 2);
        e.palette_pick(0, 1, false);
        assert_eq!(e.paint.colors.foreground, [0, 255, 0, 255]);
        e.palette_remove_color(0, 0).unwrap();
        assert_eq!(e.doc.settings.palettes[0].entries.len(), 1);
        assert!(e.undo());
        assert_eq!(e.doc.settings.palettes[0].entries.len(), 2);
        let text = e.palette_export(0, "x.gpl").unwrap();
        e.palette_import("copy.gpl", &text).unwrap();
        assert_eq!(e.doc.settings.palettes.len(), 2);
        assert!(e.palette_import("bad.gpl", "nope").is_err());
        assert!(e.palette_remove(5).is_err());
    }

    #[test]
    fn drawn_cels_survive_save_and_reload() {
        let (mut e, slot) = paint_editor();
        e.paint_set_color("fg", [12, 34, 56, 255], false).unwrap();
        stroke(&mut e, &[(70, -5), (71, -5), (72, -6)]);
        let dir = tempfile::tempdir().unwrap();
        e.save_to(dir.path()).unwrap();
        let pngs: Vec<_> = walk(dir.path(), "assets/images");
        assert_eq!(pngs.len(), 1, "{pngs:?}");
        assert!(pngs[0].starts_with("assets/images/scratch/") && pngs[0].ends_with(".png"));
        let back = Editor::open(dir.path()).unwrap();
        assert_eq!(back.doc.images, e.doc.images);
        let mut back = back;
        back.set_mode(EditorMode::Paint);
        back.select_layer(Some(slot));
        assert_eq!(px(image_of(&back, slot).1, 71, -5), [12, 34, 56, 255]);
    }

    fn walk(dir: &std::path::Path, rel: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir.join(rel)) {
            for e in rd.flatten() {
                let name = format!("{rel}/{}", e.file_name().to_string_lossy());
                if e.file_type().unwrap().is_dir() {
                    out.extend(walk(dir, &name));
                } else {
                    out.push(name);
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn onion_skin_and_thumbnails_show_drawn_cels() {
        let (mut e, slot) = paint_editor();
        e.set_onion(true, 1, 1, 0.4);
        stroke(&mut e, &[(3, 3), (4, 3)]);
        let sprites = crate::sprites::build_sprites(&e, &e.pose_frame());
        let drawn = sprites
            .iter()
            .find(|s| s.slot == slot.to_string())
            .expect("sprite");
        let r = drawn.raster.as_ref().expect("raster sprite");
        assert_eq!(drawn.image, format!("raster:{}", r.id));
        assert_eq!(drawn.rect[2] - drawn.rect[0], 64.0);
        let v = crate::view::build_view(&e);
        let row = v
            .dope
            .rows
            .iter()
            .find(|r| r.id.ends_with(&slot.to_string()))
            .expect("row");
        let thumb = row.thumb.as_ref().expect("thumbnail of the drawn cel");
        assert_eq!(thumb.raster, Some([3, 3]));
        assert_eq!((thumb.w, thumb.h), (2, 1));
        // Ghost frames reuse the same sprite builder, so drawn cels appear in them too.
        e.set_frame(1.0);
        let ghosts = crate::onion::onion_frames(&e);
        assert!(!ghosts.is_empty());
    }
}
