//! `PetuniaSkeleton2D`: the Godot-facing node. All logic lives in the engine-independent modules.
//!
//! # Draw approach
//!
//! The node draws every slot attachment itself, in draw order, on its own canvas item with
//! `draw_set_transform_matrix` + `draw_texture_rect_region`. The alternative, one
//! `RenderingServer` canvas item per slot, would need item creation and per-frame transform
//! updates for every slot, plus manual visibility, z-order and cleanup. The single-item path
//! keeps the skeleton one canvas item that inherits modulate, visibility, `z_index`, y-sort and
//! canvas layers, and the draw commands are retained by Godot between redraws. The cost is that
//! all slots share one material, so per-slot blend modes other than normal are not applied.

use godot::classes::canvas_item::TextureFilter;
use godot::classes::{INode2D, Node2D, ResourceLoader, Texture2D};
use godot::global::Error;
use godot::prelude::*;

use crate::atlas::sibling_path;
use crate::convert::Xf2;
use crate::draw::{DrawQuad, bone_transform, build_draw_list};
use crate::player::{Player, StepOutcome};

fn xf_to_godot(x: &Xf2) -> Transform2D {
    Transform2D::from_cols(
        Vector2::new(x.x[0], x.x[1]),
        Vector2::new(x.y[0], x.y[1]),
        Vector2::new(x.o[0], x.o[1]),
    )
}

#[derive(GodotClass)]
#[class(init, tool, base=Node2D)]
pub struct PetuniaSkeleton2D {
    /// Runtime export (`.json`); atlas pages are read from the same folder.
    #[export(file = "*.json")]
    #[var(set = set_json_path)]
    json_path: GString,
    /// Animation to play (at start when `autoplay` is on, or whenever it changes at runtime).
    #[export]
    #[var(set = set_animation)]
    animation: GString,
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

    player: Option<Player>,
    textures: Vec<Gd<Texture2D>>,
    quads: Vec<DrawQuad>,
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

    fn process(&mut self, delta: f64) {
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
            return;
        };
        build_draw_list(&p.rig, &p.pose, &p.atlas, self.pixel_snap, &mut self.quads);
        let quads = std::mem::take(&mut self.quads);
        for q in &quads {
            let Some(tex) = self.textures.get(q.page) else {
                continue;
            };
            let tex = tex.clone();
            let mut base = self.base_mut();
            base.draw_set_transform_matrix(xf_to_godot(&q.xf));
            base.draw_texture_rect_region_ex(
                &tex,
                Rect2::new(
                    Vector2::new(q.dst[0], q.dst[1]),
                    Vector2::new(q.dst[2], q.dst[3]),
                ),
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
        self.quads = quads;
        self.base_mut()
            .draw_set_transform_matrix(Transform2D::IDENTITY);
    }
}

#[godot_api]
impl PetuniaSkeleton2D {
    /// `name`, `int`, `float`, `string` of the event key.
    #[signal]
    fn animation_event(name: GString, int_value: i32, float_value: f32, string_value: GString);

    /// A non-looping animation reached its end.
    #[signal]
    fn animation_finished(name: GString);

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

    /// Start `name` from the beginning. Returns false if there is no such animation.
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

    /// Stop and return to the setup pose.
    #[func]
    fn stop(&mut self) {
        if let Some(p) = self.player.as_mut() {
            p.stop();
        }
        self.base_mut().queue_redraw();
    }

    /// Jump to a time in the current animation without firing events.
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

    /// Playhead of the current animation, in seconds.
    #[func]
    fn get_time(&self) -> f64 {
        self.player.as_ref().map_or(0.0, Player::time)
    }

    #[func]
    fn get_animation_names(&self) -> PackedStringArray {
        self.player
            .as_ref()
            .map(|p| {
                p.animation_names()
                    .iter()
                    .map(|n| GString::from(n.as_str()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Length of the current animation in seconds.
    #[func]
    fn get_animation_duration(&self) -> f64 {
        self.player.as_ref().map_or(0.0, Player::duration)
    }

    #[func]
    fn get_bone_names(&self) -> PackedStringArray {
        self.player
            .as_ref()
            .map(|p| {
                p.rig
                    .bones
                    .iter()
                    .map(|b| GString::from(b.name.as_str()))
                    .collect()
            })
            .unwrap_or_default()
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

    /// Reload the JSON and atlas pages (after re-exporting).
    #[func]
    fn reload(&mut self) {
        self.load();
        self.start_initial();
    }
}

impl PetuniaSkeleton2D {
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
        if let Some(name) = out.finished {
            self.signals()
                .animation_finished()
                .emit(&GString::from(name.as_str()));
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
                self.set_looping(self.looping);
                self.set_speed(self.speed);
                self.apply_flip();
            }
            Err(e) => godot_error!("PetuniaSkeleton2D: cannot load '{path}': {e}"),
        }
        self.base_mut().queue_redraw();
    }

    fn try_load(&self, path: &str) -> Result<(Player, Vec<Gd<Texture2D>>), String> {
        let text = godot::classes::FileAccess::get_file_as_string(path);
        if text.is_empty() {
            return Err(format!(
                "file is missing or empty ({:?})",
                Error::ERR_FILE_NOT_FOUND
            ));
        }
        let player = Player::from_json(&text.to_string())?;
        let mut textures = Vec::with_capacity(player.atlas.pages.len());
        for page in &player.atlas.pages {
            let p = sibling_path(path, page);
            let tex = ResourceLoader::singleton()
                .load(&p)
                .and_then(|r| r.try_cast::<Texture2D>().ok())
                .ok_or_else(|| format!("cannot load atlas page '{p}'"))?;
            textures.push(tex);
        }
        Ok((player, textures))
    }
}
