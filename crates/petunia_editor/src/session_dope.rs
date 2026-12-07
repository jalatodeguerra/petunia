//! Dope sheet, layers and onion skin calls of [`EditorSession`] (the wire side: ids and
//! enums arrive as strings). Kept apart from `session.rs`; the logic is in
//! [`crate::dopesheet`] and [`crate::layers`].

use petunia_core::id::{CelId, Id, parse_hex_id};
use petunia_core::skeleton::BlendMode;
use petunia_core::time::{TICKS_PER_MS, Ticks};

use crate::dopesheet::{CelChoice, RowId, SelectMode};
use crate::layers::LayerRef;
use crate::session::EditorSession;

fn layer_ref(row: &str) -> Result<LayerRef, String> {
    match RowId::parse(row)? {
        RowId::Layer(s) => Ok(LayerRef::Layer(s)),
        RowId::Group(g) => Ok(LayerRef::Group(g)),
        _ => Err(format!("{row:?} is not a layer or group")),
    }
}

pub fn parse_blend(s: &str) -> Option<BlendMode> {
    Some(match s.to_ascii_lowercase().as_str() {
        "normal" => BlendMode::Normal,
        "additive" => BlendMode::Additive,
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        _ => return None,
    })
}

impl EditorSession {
    /// An edit that must not run under an open modal operator or Properties gesture.
    fn dope_edit(&mut self, f: impl FnOnce(&mut crate::editor::Editor)) {
        self.end_gesture();
        if self.editor.modal.is_none() {
            f(&mut self.editor);
        }
    }

    /// `keys`: `(row id, time in ticks)`. `mode`: `"set"`, `"add"` or `"toggle"`.
    pub fn dope_select(&mut self, keys: &[(String, i64)], mode: &str) -> Result<(), String> {
        let mode =
            SelectMode::parse(mode).ok_or_else(|| format!("unknown select mode {mode:?}"))?;
        let picks = keys
            .iter()
            .map(|(r, t)| Ok((RowId::parse(r)?, Ticks(*t))))
            .collect::<Result<Vec<_>, String>>()?;
        self.editor.dope_select(&picks, mode);
        Ok(())
    }

    pub fn dope_select_all(&mut self) {
        self.editor.dope_select_all();
    }

    pub fn dope_clear_selection(&mut self) {
        self.editor.dope_clear_selection();
    }

    pub fn dope_move(&mut self, delta_frames: i64) {
        self.dope_edit(|e| e.dope_move_keys(delta_frames));
    }

    pub fn dope_duplicate(&mut self, delta_frames: i64) {
        self.dope_edit(|e| e.dope_duplicate_keys(delta_frames));
    }

    pub fn dope_delete(&mut self) {
        self.dope_edit(|e| e.dope_delete_keys());
    }

    /// `choice`: `"empty"`, `"copy"` (a new cel copied from the one shown) or a cel id.
    pub fn dope_set_cel(&mut self, layer: &str, frame: i64, choice: &str) -> Result<(), String> {
        let RowId::Layer(slot) = RowId::parse(layer)? else {
            return Err(format!("{layer:?} is not a layer"));
        };
        let choice = match choice {
            "empty" => CelChoice::Empty,
            "copy" => CelChoice::CopyOfHeld,
            id => CelChoice::Cel(CelId::from_raw(parse_hex_id(id)?)),
        };
        self.dope_edit(|e| e.dope_set_cel(slot, frame, choice));
        Ok(())
    }

    pub fn dope_unlink(&mut self) {
        self.dope_edit(|e| e.dope_unlink_cels());
    }

    /// Duration of the frame under the playhead, in milliseconds (6 ticks each).
    pub fn dope_frame_duration(&mut self, ms: f64) {
        if ms.is_finite() {
            let ticks = (ms * TICKS_PER_MS as f64).round() as i64;
            self.dope_edit(|e| e.dope_set_frame_duration(ticks));
        }
    }

    pub fn dope_add_frame(&mut self) {
        self.dope_edit(|e| e.dope_add_frame());
    }

    pub fn dope_remove_frame(&mut self) {
        self.dope_edit(|e| e.dope_remove_frame());
    }

    /// `what`: `"hidden"`, `"locked"` (layers and groups), `"collapsed"` (groups) or `"expanded"` (bone rows).
    pub fn layer_toggle(&mut self, row: &str, what: &str) -> Result<(), String> {
        self.end_gesture();
        match (RowId::parse(row)?, what) {
            (RowId::Layer(s), "hidden") => self.editor.toggle_layer_hidden(LayerRef::Layer(s)),
            (RowId::Layer(s), "locked") => self.editor.toggle_layer_locked(LayerRef::Layer(s)),
            (RowId::Group(g), "hidden") => self.editor.toggle_layer_hidden(LayerRef::Group(g)),
            (RowId::Group(g), "locked") => self.editor.toggle_layer_locked(LayerRef::Group(g)),
            (RowId::Group(g), "collapsed") => self.editor.toggle_group_collapsed(g),
            (RowId::Bone(b), "expanded") => self.editor.toggle_bone_expanded(b),
            _ => return Err(format!("cannot toggle {what:?} on {row:?}")),
        }
        Ok(())
    }

    pub fn select_layer(&mut self, row: &str) -> Result<(), String> {
        match RowId::parse(row)? {
            RowId::Layer(s) => self.editor.select_layer(Some(s)),
            _ => self.editor.select_layer(None),
        }
        Ok(())
    }

    /// Opacity in percent (0 to 100).
    pub fn set_layer_opacity(&mut self, row: &str, percent: f64) -> Result<(), String> {
        let r = layer_ref(row)?;
        self.dope_edit(|e| e.set_layer_opacity(r, (percent / 100.0) as f32));
        Ok(())
    }

    pub fn set_layer_blend(&mut self, row: &str, blend: &str) -> Result<(), String> {
        let RowId::Layer(slot) = RowId::parse(row)? else {
            return Err("groups have no blend mode".into());
        };
        let b = parse_blend(blend).ok_or_else(|| format!("unknown blend mode {blend:?}"))?;
        self.dope_edit(|e| e.set_layer_blend(slot, b));
        Ok(())
    }

    pub fn rename_layer(&mut self, row: &str, name: &str) -> Result<(), String> {
        let r = layer_ref(row)?;
        self.dope_edit(|e| e.rename_layer(r, name));
        Ok(())
    }

    /// Move a layer or group into `parent` (a group row id, or `None` for the top level) at `index`.
    pub fn move_layer(
        &mut self,
        row: &str,
        parent: Option<&str>,
        index: u32,
    ) -> Result<(), String> {
        let r = layer_ref(row)?;
        let parent = match parent {
            None => None,
            Some(p) => match RowId::parse(p)? {
                RowId::Group(g) => Some(g),
                _ => return Err(format!("{p:?} is not a group")),
            },
        };
        self.dope_edit(|e| e.move_layer(r, parent, index));
        Ok(())
    }

    /// New group around `wrap` (a layer or group row id) or an empty one on top.
    pub fn new_group(&mut self, wrap: Option<&str>) -> Result<(), String> {
        let wrap = wrap.map(layer_ref).transpose()?;
        self.dope_edit(|e| {
            e.new_layer_group(wrap);
        });
        Ok(())
    }

    pub fn ungroup(&mut self, row: &str) -> Result<(), String> {
        let RowId::Group(g) = RowId::parse(row)? else {
            return Err(format!("{row:?} is not a group"));
        };
        self.dope_edit(|e| e.ungroup(g));
        Ok(())
    }

    pub fn set_onion(&mut self, on: bool, before: u32, after: u32, opacity: f64) {
        self.editor.set_onion(on, before, after, opacity as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::EditorMode;

    fn session() -> EditorSession {
        let mut s = EditorSession::new();
        s.set_mode(EditorMode::Animate);
        s
    }

    fn row_id(s: &EditorSession, name: &str) -> String {
        s.view()
            .dope
            .rows
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .id
            .clone()
    }

    #[test]
    fn wire_calls_edit_through_commands() {
        let mut s = session();
        let eyes = row_id(&s, "eyes");
        s.dope_select(&[(eyes.clone(), 750)], "set").unwrap();
        assert_eq!(s.view().dope.selected_keys, 1);
        s.dope_move(1);
        let v = s.view();
        let eyes_row = v.dope.rows.iter().find(|r| r.id == eyes).unwrap();
        assert!(eyes_row.keys.iter().any(|k| k.t == 1000));
        assert!(v.dirty);
        s.undo();
        assert!(!s.view().dirty);
        s.dope_set_cel(&eyes, 7, "empty").unwrap();
        let v = s.view();
        assert!(
            v.dope
                .rows
                .iter()
                .find(|r| r.id == eyes)
                .unwrap()
                .keys
                .iter()
                .any(|k| k.empty && k.t == 1750)
        );
        assert!(s.dope_set_cel(&eyes, 7, "zz").is_err());
        assert!(s.dope_select(&[(eyes, 0)], "wat").is_err());
    }

    #[test]
    fn layer_calls_cover_toggles_opacity_blend_rename_and_groups() {
        let mut s = session();
        let eyes = row_id(&s, "eyes");
        s.layer_toggle(&eyes, "hidden").unwrap();
        s.layer_toggle(&eyes, "locked").unwrap();
        let v = s.view();
        assert!(!v.dirty, "view state does not dirty the project");
        let r = v.dope.rows.iter().find(|r| r.id == eyes).unwrap();
        assert!(r.hidden && r.locked);
        assert!(
            v.sprites.iter().all(|sp| !eyes.ends_with(&sp.slot)),
            "hidden layer is not drawn"
        );
        s.set_layer_opacity(&eyes, 50.0).unwrap();
        s.set_layer_blend(&eyes, "Multiply").unwrap();
        s.rename_layer(&eyes, "lids").unwrap();
        let r = s
            .view()
            .dope
            .rows
            .iter()
            .find(|r| r.id == eyes)
            .unwrap()
            .clone();
        assert_eq!(
            (r.opacity, r.blend, r.name.as_str()),
            (0.5, "Multiply", "lids")
        );
        assert!(s.set_layer_blend(&eyes, "nope").is_err());
        s.new_group(Some(&eyes)).unwrap();
        let v = s.view();
        let g = v
            .dope
            .rows
            .iter()
            .find(|r| r.name == "Group 2")
            .unwrap()
            .clone();
        assert_eq!(g.kind, "group");
        s.ungroup(&g.id).unwrap();
        assert!(!s.view().dope.rows.iter().any(|r| r.name == "Group 2"));
        assert!(s.ungroup(&eyes).is_err());
    }

    #[test]
    fn open_gestures_block_dope_edits() {
        let mut s = session();
        let eyes = row_id(&s, "eyes");
        s.dope_select(&[(eyes, 0)], "set").unwrap();
        s.start_modal(crate::modal::Op::Grab);
        if s.editor.modal.is_some() {
            s.dope_delete();
            assert_eq!(
                s.view().dope.selected_keys,
                1,
                "nothing deleted during a modal"
            );
        }
    }

    #[test]
    fn onion_roundtrips_through_the_view() {
        let mut s = session();
        s.set_onion(true, 3, 1, 0.5);
        let v = s.view();
        assert!(v.onion.on && v.onion.before == 3 && v.onion.after == 1);
        assert!(!v.onion_frames.is_empty());
        assert!(!v.dirty);
    }

    #[test]
    fn frame_duration_wire_unit_is_milliseconds() {
        let mut s = session();
        s.set_frame(0.0);
        // The demo's first frame spans [0, 750) = 125 ms; make it 250 ms.
        assert_eq!(s.view().dope.frame_ms, Some(125.0));
        s.dope_frame_duration(250.0);
        let v = s.view();
        assert_eq!(v.dope.frame_span, Some([0, 1500]));
        s.dope_add_frame();
        assert!(s.view().dope.duration > 6000);
        s.dope_remove_frame();
    }
}
