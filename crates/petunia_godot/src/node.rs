//! `PetuniaSkeleton2D`: the Godot-facing node. All logic lives in the engine-independent modules.
//!
//! # Draw approach
//!
//! The draw plan (`draw::build_draw_plan`) is rendered with `RenderingServer` canvas items that
//! are children of the node's own canvas item, so they inherit its transform, modulate,
//! visibility, `z_index`, y-sort and canvas layer:
//!
//! - One item per run of consecutive unclipped slots, in draw order (`canvas_item_set_draw_index`).
//!   Sprites and cels are `canvas_item_add_texture_rect_region` under a per-quad transform,
//!   meshes are `canvas_item_add_triangle_array` with the skinned vertices and atlas UVs.
//! - One item per clip group, with `canvas_item_set_canvas_group_mode(CLIP_AND_DRAW)` (what
//!   `CanvasItem.clip_children = CLIP_CHILDREN_AND_DRAW` sets): the base slot is drawn on it and
//!   every clipping layer on a child item, so the layers are masked to the base's alpha and the
//!   draw order stays correct (a group is one z step). A group costs one offscreen buffer.
//!
//! Items are pooled and re-filled when the pose changes; they are freed when the node leaves
//! the tree. All slots share the node's material, so per-slot blend modes other than normal are
//! not applied.
//!
//! # Files
//!
//! `json_path` accepts the JSON export or the binary one (`.bin`). Add `*.json, *.bin` to the
//! export filter "Filters to export non-resource files" so exported games include them.

use godot::classes::canvas_item::{TextureFilter, TextureRepeat};
use godot::classes::rendering_server::{
    CanvasGroupMode, CanvasItemTextureFilter, CanvasItemTextureRepeat,
};
use godot::classes::resource_loader::CacheMode;
use godot::classes::{
    CanvasItem, FileAccess, INode2D, Node2D, RenderingServer, ResourceLoader, Texture2D,
};
use godot::prelude::*;

use crate::atlas::sibling_path;
use crate::convert::Xf2;
use crate::draw::{DrawPlan, DrawPrim, DrawUnit, bone_transform, build_draw_plan, unit_draw_index};
use crate::player::{Player, StepOutcome};

fn xf_to_godot(x: &Xf2) -> Transform2D {
    Transform2D::from_cols(
        Vector2::new(x.x[0], x.x[1]),
        Vector2::new(x.y[0], x.y[1]),
        Vector2::new(x.o[0], x.o[1]),
    )
}

/// Seconds between modification-time checks when `auto_reload` is on.
const RELOAD_POLL_SECONDS: f64 = 0.5;

/// Pooled `RenderingServer` canvas items (see the module docs).
#[derive(Default)]
struct Items {
    /// One per plan unit, children of the node's canvas item.
    units: Vec<Rid>,
    /// Clip layers, children of their group's unit item.
    layers: Vec<Rid>,
    /// The texture filter and repeat every pooled item currently has.
    style: Option<(CanvasItemTextureFilter, CanvasItemTextureRepeat)>,
}

/// The node's texture filter and repeat with `PARENT_NODE` resolved up the tree, in the
/// `RenderingServer` enums. The bare items do not inherit them from the node, so pixel art would
/// otherwise be drawn with the viewport default (usually linear). Nearest when no ancestor sets
/// a filter, like the node's own default.
fn resolved_style(node: &Gd<Node2D>) -> (CanvasItemTextureFilter, CanvasItemTextureRepeat) {
    let mut filter = None;
    let mut repeat = None;
    let mut cur: Option<Gd<CanvasItem>> = Some(node.clone().upcast());
    while let Some(c) = cur {
        if filter.is_none() && c.get_texture_filter() != TextureFilter::PARENT_NODE {
            filter = Some(c.get_texture_filter());
        }
        if repeat.is_none() && c.get_texture_repeat() != TextureRepeat::PARENT_NODE {
            repeat = Some(c.get_texture_repeat());
        }
        if filter.is_some() && repeat.is_some() {
            break;
        }
        cur = c.get_parent().and_then(|p| p.try_cast::<CanvasItem>().ok());
    }
    let f = match filter.unwrap_or(TextureFilter::NEAREST) {
        TextureFilter::LINEAR => CanvasItemTextureFilter::LINEAR,
        TextureFilter::NEAREST_WITH_MIPMAPS => CanvasItemTextureFilter::NEAREST_WITH_MIPMAPS,
        TextureFilter::LINEAR_WITH_MIPMAPS => CanvasItemTextureFilter::LINEAR_WITH_MIPMAPS,
        TextureFilter::NEAREST_WITH_MIPMAPS_ANISOTROPIC => {
            CanvasItemTextureFilter::NEAREST_WITH_MIPMAPS_ANISOTROPIC
        }
        TextureFilter::LINEAR_WITH_MIPMAPS_ANISOTROPIC => {
            CanvasItemTextureFilter::LINEAR_WITH_MIPMAPS_ANISOTROPIC
        }
        _ => CanvasItemTextureFilter::NEAREST,
    };
    let r = match repeat.unwrap_or(TextureRepeat::DISABLED) {
        TextureRepeat::ENABLED => CanvasItemTextureRepeat::ENABLED,
        TextureRepeat::MIRROR => CanvasItemTextureRepeat::MIRROR,
        _ => CanvasItemTextureRepeat::DISABLED,
    };
    (f, r)
}

#[derive(GodotClass)]
#[class(init, tool, base=Node2D)]
pub struct PetuniaSkeleton2D {
    /// Runtime export: the `.json` or the compact `.bin`; atlas pages are read from the same
    /// folder.
    #[export(file = "*.json,*.bin")]
    #[var(set = set_json_path)]
    json_path: GString,
    /// Animation to play (at start when `autoplay` is on, or whenever it changes at runtime).
    #[export]
    #[var(set = set_animation)]
    animation: GString,
    /// Skin shown: a skin name from the file, or empty for the default skin.
    #[export]
    #[var(set = set_skin)]
    skin: GString,
    #[export]
    #[init(val = true)]
    autoplay: bool,
    /// Playback speed multiplier; negative plays backwards.
    #[export]
    #[init(val = 1.0)]
    #[var(set = set_speed)]
    speed: f32,
    #[export]
    #[init(val = true)]
    #[var(set = set_looping)]
    looping: bool,
    /// Mirror the whole skeleton horizontally (instance `skeleton_scale.x = -1`).
    #[export]
    #[var(set = set_flip_h)]
    flip_h: bool,
    #[export]
    #[var(set = set_flip_v)]
    flip_v: bool,
    /// Round each attachment origin to a whole pixel (never the bones).
    #[export]
    #[init(val = true)]
    #[var(set = set_pixel_snap)]
    pixel_snap: bool,
    /// Reload the file (keeping the playing state) when it changes on disk.
    #[export]
    auto_reload: bool,

    player: Option<Player>,
    textures: Vec<Gd<Texture2D>>,
    plan: DrawPlan,
    items: Items,
    skins: Vec<String>,
    file_time: u64,
    /// Modification time of a file that failed to reload, so a broken export logs once, not on
    /// every poll.
    failed_time: u64,
    poll: f64,
    base: Base<Node2D>,
}

#[godot_api]
impl INode2D for PetuniaSkeleton2D {
    fn ready(&mut self) {
        if self.base().get_texture_filter() == TextureFilter::PARENT_NODE {
            self.base_mut().set_texture_filter(TextureFilter::NEAREST);
        }
        self.load();
        self.start_initial();
    }

    fn exit_tree(&mut self) {
        self.free_items();
    }

    fn process(&mut self, delta: f64) {
        if self.auto_reload {
            self.poll += delta;
            if self.poll >= RELOAD_POLL_SECONDS {
                self.poll = 0.0;
                self.poll_file();
            }
        }
        if godot::classes::Engine::singleton().is_editor_hint() {
            return;
        }
        let Some(p) = self.player.as_mut() else {
            return;
        };
        if !p.is_playing() {
            return;
        }
        let out = p.advance(delta);
        self.emit(out);
        self.base_mut().queue_redraw();
    }

    fn draw(&mut self) {
        let Some(p) = self.player.as_ref() else {
            self.clear_items(0, 0);
            return;
        };
        let mut plan = std::mem::take(&mut self.plan);
        build_draw_plan(&p.rig, &p.pose, &p.atlas, self.pixel_snap, &mut plan);
        self.render(&plan);
        self.plan = plan;
    }
}

#[godot_api]
impl PetuniaSkeleton2D {
    /// `name`, `int`, `float`, `string` of the event key.
    #[signal]
    fn animation_event(name: GString, int_value: i32, float_value: f32, string_value: GString);

    /// A non-looping animation reached its end. Emitted for the clip on track 0.
    #[signal]
    fn animation_finished(name: GString);

    /// A non-looping animation on a mix track reached its end.
    #[signal]
    fn track_finished(track: i32, name: GString);

    /// The file was reloaded; `by_id` says whether the stable IDs (not names) matched the state.
    #[signal]
    fn reloaded(by_id: bool);

    #[func]
    fn set_json_path(&mut self, path: GString) {
        self.json_path = path;
        if self.base().is_node_ready() {
            self.load();
            self.start_initial();
        }
    }

    #[func]
    fn set_animation(&mut self, name: GString) {
        self.animation = name.clone();
        if self.base().is_node_ready() && !name.is_empty() {
            self.play(name);
        }
    }

    /// Show a skin by name (empty or the default skin's name for the default). An unknown name
    /// logs a warning and keeps the current skin; `set_skins` reports it as a result instead.
    #[func]
    fn set_skin(&mut self, name: GString) {
        let n = name.to_string();
        if n.is_empty() {
            self.apply_skins(Vec::new());
        } else {
            self.apply_skins(vec![n]);
        }
    }

    /// Show several skins layered over the default one, later names winning. Returns false (and
    /// changes nothing) if a name is unknown.
    #[func]
    fn set_skins(&mut self, names: PackedStringArray) -> bool {
        let list: Vec<String> = names.as_slice().iter().map(|n| n.to_string()).collect();
        self.apply_skins(list)
    }

    /// Skins in the file, the default skin first.
    #[func]
    fn get_skin_names(&self) -> PackedStringArray {
        names_to_packed(self.player.as_ref().map(Player::skin_names))
    }

    /// Skins currently layered over the default one.
    #[func]
    fn get_active_skins(&self) -> PackedStringArray {
        names_to_packed(self.player.as_ref().map(Player::active_skins))
    }

    #[func]
    fn set_speed(&mut self, speed: f32) {
        self.speed = speed;
        if let Some(p) = self.player.as_mut() {
            p.speed = speed as f64;
        }
    }

    #[func]
    fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
        if let Some(p) = self.player.as_mut() {
            p.set_looping(looping);
        }
    }

    #[func]
    fn set_flip_h(&mut self, flip: bool) {
        self.flip_h = flip;
        self.apply_flip();
    }

    #[func]
    fn set_flip_v(&mut self, flip: bool) {
        self.flip_v = flip;
        self.apply_flip();
    }

    #[func]
    fn set_pixel_snap(&mut self, snap: bool) {
        self.pixel_snap = snap;
        self.base_mut().queue_redraw();
    }

    /// Start `name` from the beginning on track 0. Returns false if there is no such animation.
    #[func]
    fn play(&mut self, name: GString) -> bool {
        let Some(p) = self.player.as_mut() else {
            return false;
        };
        let ok = p.play(&name.to_string());
        if !ok {
            godot_warn!("PetuniaSkeleton2D: no animation named '{name}'");
        }
        self.base_mut().queue_redraw();
        ok
    }

    /// Start `name` on a mix track (`0..8`; track 0 is what `play` uses). `weight` is 0 to 1.
    /// `mask` names a bone mask from the file (see `get_mask_names`): the track then only drives
    /// the bones below the mask's bones, their slots and constraints; empty = the whole
    /// skeleton. `additive` adds the clip's offsets on top of the tracks below. Returns false
    /// (with a warning) for an unknown track, animation or mask.
    #[func]
    fn play_track(
        &mut self,
        track: i32,
        name: GString,
        #[opt(default = 1.0)] weight: f32,
        #[opt(default = "")] mask: GString,
        #[opt(default = false)] additive: bool,
    ) -> bool {
        let Some(p) = self.player.as_mut() else {
            return false;
        };
        let (n, m) = (name.to_string(), mask.to_string());
        let r = usize::try_from(track)
            .map_err(|_| format!("track {track} is out of range"))
            .and_then(|t| p.play_track(t, &n, Some(&m), weight, additive));
        if let Err(e) = &r {
            godot_warn!("PetuniaSkeleton2D: {e}");
        }
        self.base_mut().queue_redraw();
        r.is_ok()
    }

    /// Remove a mix track.
    #[func]
    fn clear_track(&mut self, track: i32) {
        if let (Some(p), Ok(t)) = (self.player.as_mut(), usize::try_from(track)) {
            p.clear_track(t);
        }
        self.base_mut().queue_redraw();
    }

    #[func]
    fn set_track_weight(&mut self, track: i32, weight: f32) -> bool {
        let ok = match (self.player.as_mut(), usize::try_from(track)) {
            (Some(p), Ok(t)) => p.set_track_weight(t, weight),
            _ => false,
        };
        self.base_mut().queue_redraw();
        ok
    }

    /// Names of the bone masks in the file.
    #[func]
    fn get_mask_names(&self) -> PackedStringArray {
        names_to_packed(self.player.as_ref().map(Player::mask_names))
    }

    /// Stop every track and return to the setup pose.
    #[func]
    fn stop(&mut self) {
        if let Some(p) = self.player.as_mut() {
            p.stop();
        }
        self.base_mut().queue_redraw();
    }

    /// Jump to a time in the current animations without firing events.
    #[func]
    fn seek(&mut self, seconds: f64) {
        if let Some(p) = self.player.as_mut() {
            p.seek(seconds);
        }
        self.base_mut().queue_redraw();
    }

    #[func]
    fn is_playing(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_playing)
    }

    /// Playhead of the animation on track 0, in seconds.
    #[func]
    fn get_time(&self) -> f64 {
        self.player.as_ref().map_or(0.0, Player::time)
    }

    #[func]
    fn get_animation_names(&self) -> PackedStringArray {
        names_to_packed(self.player.as_ref().map(Player::animation_names))
    }

    /// Length of the animation on track 0 in seconds.
    #[func]
    fn get_animation_duration(&self) -> f64 {
        self.player.as_ref().map_or(0.0, Player::duration)
    }

    #[func]
    fn get_bone_names(&self) -> PackedStringArray {
        names_to_packed(
            self.player
                .as_ref()
                .map(|p| p.rig.bones.iter().map(|b| b.name.clone()).collect()),
        )
    }

    /// World transform of a bone in this node's local space (Godot axes), for attaching nodes
    /// such as weapons. Identity if the bone does not exist. Read-only.
    #[func]
    fn get_bone_transform(&self, name: GString) -> Transform2D {
        self.player
            .as_ref()
            .and_then(|p| {
                let i = p.rig.bone_index(&name.to_string())?;
                bone_transform(&p.pose, i as usize)
            })
            .map(|x| xf_to_godot(&x))
            .unwrap_or(Transform2D::IDENTITY)
    }

    /// Names of the hitboxes of the rig (for the shown skin).
    #[func]
    fn get_hitbox_names(&self) -> PackedStringArray {
        names_to_packed(self.player.as_ref().map(Player::hitbox_names))
    }

    /// The polygon of hitbox `name` in the current pose, in this node's local space with Godot
    /// axes (Y down), ready for `Geometry2D` or a `CollisionPolygon2D`. Empty if there is no
    /// such hitbox. Add `global_transform` to get world coordinates. Several slots may have a
    /// hitbox of the same name: `slot` (a slot name; empty = any) picks the one on that slot,
    /// otherwise the first is returned.
    #[func]
    fn get_hitbox_polygon(
        &self,
        name: GString,
        #[opt(default = "")] slot: GString,
    ) -> PackedVector2Array {
        let slot = slot.to_string();
        self.player
            .as_ref()
            .and_then(|p| p.hitbox_in(&slot, &name.to_string()))
            .map(|pts| pts.iter().map(|p| Vector2::new(p[0], p[1])).collect())
            .unwrap_or_default()
    }

    /// Reload the file and atlas pages (after re-exporting), keeping the playing animations,
    /// playheads, mix tracks, masks, skins and flip: tracks and skins are matched by their stable
    /// IDs (names for older files). If the file cannot be read the running state is kept.
    #[func]
    fn reload(&mut self) -> bool {
        if self.player.is_none() {
            self.load();
            self.start_initial();
            return self.player.is_some();
        }
        let path = self.json_path.to_string();
        let bytes = match read_bytes(&path) {
            Ok(b) => b,
            Err(e) => {
                godot_error!("PetuniaSkeleton2D: cannot reload '{path}': {e}");
                return false;
            }
        };
        let result = match self.player.as_mut() {
            Some(p) => p.reload(&bytes),
            None => return false,
        };
        let report = match result {
            Ok(r) => r,
            Err(e) => {
                godot_error!("PetuniaSkeleton2D: cannot reload '{path}': {e}");
                return false;
            }
        };
        self.file_time = FileAccess::get_modified_time(&self.json_path);
        self.reload_textures(&path);
        for t in &report.dropped_tracks {
            godot_warn!("PetuniaSkeleton2D: track {t} dropped on reload: its animation is gone");
        }
        for s in &report.dropped_skins {
            godot_warn!("PetuniaSkeleton2D: skin '{s}' is gone after reload");
        }
        self.base_mut().queue_redraw();
        self.signals().reloaded().emit(report.by_id);
        true
    }
}

fn names_to_packed(names: Option<Vec<String>>) -> PackedStringArray {
    names
        .unwrap_or_default()
        .iter()
        .map(|n| GString::from(n.as_str()))
        .collect()
}

fn read_bytes(path: &str) -> Result<Vec<u8>, String> {
    let bytes = FileAccess::get_file_as_bytes(path);
    if bytes.is_empty() {
        return Err("file is missing or empty".into());
    }
    Ok(bytes.to_vec())
}

impl PetuniaSkeleton2D {
    /// Show `names` layered over the default skin. With a file loaded an unknown name changes
    /// nothing (neither the shown skins nor the `skin` property) and returns false. Without one
    /// the names are remembered and checked on load (see `load`).
    fn apply_skins(&mut self, names: Vec<String>) -> bool {
        if let Some(p) = self.player.as_mut() {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            if !p.set_skins(&refs) {
                godot_warn!(
                    "PetuniaSkeleton2D: unknown skin in {names:?}; keeping the current skins"
                );
                return false;
            }
            self.base_mut().queue_redraw();
        }
        self.skin = GString::from(names.join(",").as_str());
        self.skins = names;
        true
    }

    fn apply_flip(&mut self) {
        let (h, v) = (self.flip_h, self.flip_v);
        if let Some(p) = self.player.as_mut() {
            p.set_flip(h, v);
        }
        self.base_mut().queue_redraw();
    }

    fn emit(&mut self, out: StepOutcome) {
        for e in out.events {
            self.signals().animation_event().emit(
                &GString::from(e.name.as_str()),
                e.int,
                e.float,
                &GString::from(e.string.as_str()),
            );
        }
        for (track, name) in out.track_finished {
            let name = GString::from(name.as_str());
            if track == 0 {
                self.signals().animation_finished().emit(&name);
            } else {
                self.signals().track_finished().emit(track as i32, &name);
            }
        }
    }

    /// Autoplay at runtime; in the editor show the first pose of `animation` without playing.
    fn start_initial(&mut self) {
        let name = self.animation.to_string();
        if name.is_empty() || self.player.is_none() {
            return;
        }
        let editor = godot::classes::Engine::singleton().is_editor_hint();
        if editor || self.autoplay {
            let p = self.player.as_mut().unwrap();
            if p.play(&name) && editor {
                p.seek(0.0);
            }
        }
        if editor && let Some(p) = self.player.as_mut() {
            p.pause();
        }
        self.base_mut().queue_redraw();
    }

    fn poll_file(&mut self) {
        if self.json_path.is_empty() || self.player.is_none() {
            return;
        }
        let t = FileAccess::get_modified_time(&self.json_path);
        if t != 0 && t != self.file_time && t != self.failed_time && !self.reload() {
            self.failed_time = t;
        }
    }

    fn load(&mut self) {
        self.player = None;
        self.textures.clear();
        let path = self.json_path.to_string();
        if path.is_empty() {
            self.base_mut().queue_redraw();
            return;
        }
        match self.try_load(&path) {
            Ok((player, textures)) => {
                self.player = Some(player);
                self.textures = textures;
                self.file_time = FileAccess::get_modified_time(&self.json_path);
                self.set_looping(self.looping);
                self.set_speed(self.speed);
                // Names set before the file was there: keep the ones it has, warn once.
                let known = self
                    .player
                    .as_ref()
                    .map(Player::skin_names)
                    .unwrap_or_default();
                let (keep, gone): (Vec<String>, Vec<String>) = self
                    .skins_from_property()
                    .into_iter()
                    .partition(|n| known.contains(n));
                if !gone.is_empty() {
                    godot_warn!("PetuniaSkeleton2D: '{path}' has no skin {gone:?}; ignoring");
                }
                self.apply_skins(keep);
                self.apply_flip();
            }
            Err(e) => godot_error!("PetuniaSkeleton2D: cannot load '{path}': {e}"),
        }
        self.base_mut().queue_redraw();
    }

    /// `skin` is one name, or a comma separated list set by `set_skins`.
    fn skins_from_property(&self) -> Vec<String> {
        self.skin
            .to_string()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }

    fn try_load(&self, path: &str) -> Result<(Player, Vec<Gd<Texture2D>>), String> {
        let bytes = read_bytes(path)?;
        let player = Player::from_bytes(&bytes)?;
        let textures = load_pages(path, &player.atlas.pages, CacheMode::REUSE)?;
        Ok((player, textures))
    }

    fn reload_textures(&mut self, path: &str) {
        let Some(p) = self.player.as_ref() else {
            return;
        };
        // Re-read the pages: the export usually rewrote them too.
        match load_pages(path, &p.atlas.pages, CacheMode::IGNORE) {
            Ok(t) => self.textures = t,
            Err(e) => godot_error!("PetuniaSkeleton2D: {e}"),
        }
    }

    // ------------------------------------------------------------ rendering

    /// A new pooled item with the node's texture style and material.
    fn new_item(&self) -> Rid {
        let mut rs = RenderingServer::singleton();
        let rid = rs.canvas_item_create();
        // Draw with the node's material (and so its shader) like its own drawing would.
        rs.canvas_item_set_use_parent_material(rid, true);
        if let Some((f, r)) = self.items.style {
            rs.canvas_item_set_default_texture_filter(rid, f);
            rs.canvas_item_set_default_texture_repeat(rid, r);
        }
        rid
    }

    fn unit_item(&mut self, i: usize) -> Rid {
        while self.items.units.len() <= i {
            let rid = self.new_item();
            self.items.units.push(rid);
        }
        self.items.units[i]
    }

    fn layer_item(&mut self, i: usize) -> Rid {
        while self.items.layers.len() <= i {
            let rid = self.new_item();
            self.items.layers.push(rid);
        }
        self.items.layers[i]
    }

    /// Re-resolve the node's texture filter and repeat and push them to the pooled items when
    /// they changed (new items take them on creation).
    fn sync_style(&mut self) {
        let style = resolved_style(&self.base().clone().upcast());
        if self.items.style == Some(style) {
            return;
        }
        self.items.style = Some(style);
        let mut rs = RenderingServer::singleton();
        for rid in self.items.units.iter().chain(&self.items.layers) {
            rs.canvas_item_set_default_texture_filter(*rid, style.0);
            rs.canvas_item_set_default_texture_repeat(*rid, style.1);
        }
    }

    /// Empty the pooled items from `units`/`layers` on (they stay allocated for reuse).
    fn clear_items(&mut self, units: usize, layers: usize) {
        let mut rs = RenderingServer::singleton();
        for rid in self.items.units.iter().skip(units) {
            rs.canvas_item_clear(*rid);
            rs.canvas_item_set_canvas_group_mode(*rid, CanvasGroupMode::DISABLED);
        }
        for rid in self.items.layers.iter().skip(layers) {
            rs.canvas_item_clear(*rid);
        }
    }

    fn free_items(&mut self) {
        let mut rs = RenderingServer::singleton();
        for rid in self
            .items
            .units
            .drain(..)
            .chain(self.items.layers.drain(..))
        {
            rs.free_rid(rid);
        }
    }

    fn render(&mut self, plan: &DrawPlan) {
        let mut rs = RenderingServer::singleton();
        let parent = self.base().get_canvas_item();
        let mut layers_used = 0;
        self.sync_style();
        let n = plan.units.len();
        for (index, unit) in plan.units.iter().enumerate() {
            let item = self.unit_item(index);
            rs.canvas_item_set_parent(item, parent);
            // Negative: the items stay below the node's own child CanvasItems (indices 0..).
            rs.canvas_item_set_draw_index(item, unit_draw_index(index, n));
            rs.canvas_item_clear(item);
            match unit {
                DrawUnit::Run(prims) => {
                    rs.canvas_item_set_canvas_group_mode(item, CanvasGroupMode::DISABLED);
                    for p in prims {
                        add_prim(&mut rs, item, &self.textures, p);
                    }
                }
                DrawUnit::Group { base, layers } => {
                    // The base is drawn on the group item; its alpha masks the child items.
                    rs.canvas_item_set_canvas_group_mode(item, CanvasGroupMode::CLIP_AND_DRAW);
                    add_prim(&mut rs, item, &self.textures, base);
                    for (j, layer) in layers.iter().enumerate() {
                        let child = self.layer_item(layers_used);
                        layers_used += 1;
                        rs.canvas_item_set_parent(child, item);
                        rs.canvas_item_set_draw_index(child, j as i32);
                        rs.canvas_item_clear(child);
                        add_prim(&mut rs, child, &self.textures, layer);
                    }
                }
            }
        }
        self.clear_items(plan.units.len(), layers_used);
    }
}

fn load_pages(
    json_path: &str,
    pages: &[String],
    cache: CacheMode,
) -> Result<Vec<Gd<Texture2D>>, String> {
    let mut textures = Vec::with_capacity(pages.len());
    for page in pages {
        let p = sibling_path(json_path, page);
        let tex = ResourceLoader::singleton()
            .load_ex(&p)
            .cache_mode(cache)
            .done()
            .and_then(|r| r.try_cast::<Texture2D>().ok())
            .ok_or_else(|| format!("cannot load atlas page '{p}'"))?;
        textures.push(tex);
    }
    Ok(textures)
}

/// Append one primitive to a canvas item.
fn add_prim(rs: &mut Gd<RenderingServer>, item: Rid, textures: &[Gd<Texture2D>], prim: &DrawPrim) {
    let Some(tex) = textures.get(prim.page()) else {
        return;
    };
    let tex_rid = tex.get_rid();
    match prim {
        DrawPrim::Quad(q) => {
            rs.canvas_item_add_set_transform(item, xf_to_godot(&q.xf));
            rs.canvas_item_add_texture_rect_region_ex(
                item,
                Rect2::new(
                    Vector2::new(q.dst[0], q.dst[1]),
                    Vector2::new(q.dst[2], q.dst[3]),
                ),
                tex_rid,
                Rect2::new(
                    Vector2::new(q.src[0], q.src[1]),
                    Vector2::new(q.src[2], q.src[3]),
                ),
            )
            .modulate(Color::from_rgba(
                q.color[0], q.color[1], q.color[2], q.color[3],
            ))
            .done();
        }
        DrawPrim::Mesh(m) => {
            if m.points.is_empty() || m.indices.is_empty() {
                return;
            }
            let size = tex.get_size();
            let points: PackedVector2Array =
                m.points.iter().map(|p| Vector2::new(p[0], p[1])).collect();
            let uvs: PackedVector2Array = m
                .uvs
                .iter()
                .map(|u| Vector2::new(u[0] / size.x, u[1] / size.y))
                .collect();
            let color = Color::from_rgba(m.color[0], m.color[1], m.color[2], m.color[3]);
            let colors: PackedColorArray = m.points.iter().map(|_| color).collect();
            let indices: PackedInt32Array = m.indices.iter().copied().collect();
            // Vertices are already in node space.
            rs.canvas_item_add_set_transform(item, Transform2D::IDENTITY);
            rs.canvas_item_add_triangle_array_ex(item, &indices, &points, &colors)
                .uvs(&uvs)
                .texture(tex_rid)
                .done();
        }
    }
}
