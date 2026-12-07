//! Onion skinning: the evaluated pose at neighbouring frames, as sprites the viewport draws
//! tinted and faded behind the current pose. Computed only while the feature is on.

use petunia_core::time::Ticks;
use serde::Serialize;

use crate::anim::EditorMode;
use crate::animate::Evaluator;
use crate::editor::Editor;
use crate::sprites::{SpriteView, build_sprites};

/// One ghost: `offset` frames from the playhead (negative = before).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OnionFrame {
    pub offset: i32,
    pub sprites: Vec<SpriteView>,
}

/// Ghost frames for the current settings. Frames outside the clip are skipped (no wrapping).
pub fn onion_frames(ed: &Editor) -> Vec<OnionFrame> {
    let o = ed.dope.onion;
    if !o.on || ed.mode != EditorMode::Animate || ed.anim.playing {
        return Vec::new();
    }
    let (Some(sk), Some((_, clip))) = (ed.skeleton(), ed.active_clip()) else {
        return Vec::new();
    };
    let Some(ev) = Evaluator::new(sk, Some(clip), ed.flip_scale()) else {
        return Vec::new();
    };
    let ft = ed.anim_frame_ticks();
    let here = ed.frame();
    let duration = Ticks(ed.clip_duration());
    let mut out = Vec::new();
    // Farthest first, so nearer ghosts draw over farther ones.
    let offsets = (1..=o.before as i32)
        .rev()
        .map(|k| -k)
        .chain((1..=o.after as i32).rev());
    for offset in offsets {
        let t = (here + offset as i64) * ft;
        if t < 0 || t > duration.0 {
            continue;
        }
        let frame = ev.eval(sk, t as f64);
        out.push(OnionFrame {
            offset,
            sprites: build_sprites(ed, &frame),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn animating() -> Editor {
        let mut e = Editor::new_project();
        e.set_mode(EditorMode::Animate);
        e
    }

    #[test]
    fn off_by_default_and_outside_animate_mode() {
        let mut e = animating();
        assert!(onion_frames(&e).is_empty());
        e.set_onion(true, 2, 2, 0.4);
        assert!(!onion_frames(&e).is_empty());
        e.set_mode(EditorMode::Setup);
        assert!(onion_frames(&e).is_empty(), "no ghosts in Setup mode");
    }

    #[test]
    fn ghosts_cover_the_configured_frames_and_stop_at_the_clip_ends() {
        let mut e = animating();
        e.set_onion(true, 2, 3, 0.4);
        e.set_frame(1.0);
        let offs: Vec<i32> = onion_frames(&e).iter().map(|f| f.offset).collect();
        assert_eq!(offs, vec![-1, 3, 2, 1], "frame -1 is before the clip");
        e.set_frame(12.0);
        let offs: Vec<i32> = onion_frames(&e).iter().map(|f| f.offset).collect();
        assert_eq!(offs, vec![-2, -1, 3, 2, 1]);
        e.set_onion(true, 0, 0, 0.4);
        assert!(onion_frames(&e).is_empty());
    }

    #[test]
    fn ghosts_show_the_pose_at_their_own_frame() {
        let mut e = animating();
        e.set_onion(true, 0, 1, 0.4);
        e.set_frame(11.0);
        let ghost = &onion_frames(&e)[0];
        e.set_frame(12.0);
        let now = crate::sprites::build_sprites(&e, &e.pose_frame());
        assert_eq!(ghost.sprites.len(), now.len());
        assert_eq!(
            ghost.sprites.iter().map(|s| &s.slot).collect::<Vec<_>>(),
            now.iter().map(|s| &s.slot).collect::<Vec<_>>()
        );
        assert!(
            ghost
                .sprites
                .iter()
                .zip(&now)
                .all(|(a, b)| a.matrix == b.matrix),
            "ghost for frame 12 equals the frame-12 pose"
        );
    }

    #[test]
    fn hidden_layers_have_no_ghost() {
        let mut e = animating();
        e.set_onion(true, 1, 1, 0.4);
        let slot = *e.skeleton().unwrap().slots.keys().next().unwrap();
        let n = onion_frames(&e)[0].sprites.len();
        e.toggle_layer_hidden(crate::layers::LayerRef::Layer(slot));
        assert_eq!(onion_frames(&e)[0].sprites.len(), n - 1);
    }

    #[test]
    fn nothing_while_playing() {
        let mut e = animating();
        e.set_onion(true, 1, 1, 0.4);
        e.play();
        assert!(e.anim.playing);
        assert!(onion_frames(&e).is_empty());
    }
}
