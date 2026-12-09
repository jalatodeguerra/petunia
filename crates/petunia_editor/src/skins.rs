//! Skins: the list, the preview skin (view state), "edit in skin" routing of attachment edits,
//! and the per-slot listing of which skins override a placeholder.
//!
//! A skin holds payloads for `(slot, attachment)` placeholders; a missing payload falls back to
//! the default skin. The preview skin only changes what the viewport and the layer thumbnails
//! draw. With "edit in skin" on, attachment edits go to the preview skin's own payload instead
//! of the default skin's (see [`Editor::set_attachment_payload`]).

use petunia_core::doc::Command;
use petunia_core::id::{AttachmentId, Id, SkinId, SlotId};
use petunia_core::skeleton::{Attachment, Skeleton, Skin};
use serde::Serialize;

use crate::editor::Editor;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinItem {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub preview: bool,
    /// Payloads this skin holds itself.
    pub payloads: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceholderItem {
    pub attachment: String,
    pub label: String,
    /// Names of the skins that hold their own payload (the default skin included).
    pub skins: Vec<String>,
    /// The edit skin holds its own payload for this placeholder.
    pub overridden_here: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotSkinItem {
    pub slot: String,
    pub name: String,
    pub placeholders: Vec<PlaceholderItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinsView {
    pub skins: Vec<SkinItem>,
    pub preview: Option<String>,
    pub edit_in_skin: bool,
    /// Name of the skin attachment edits go to.
    pub edit_skin: String,
    pub slots: Vec<SlotSkinItem>,
}

fn kind_label(a: &Attachment) -> &'static str {
    match a {
        Attachment::Sprite { .. } => "Sprite",
        Attachment::Sequence { .. } => "Cels",
        Attachment::Mesh { .. } => "Mesh",
        Attachment::Hitbox { .. } => "Hitbox",
    }
}

impl Editor {
    fn skin_exists(&self, id: SkinId) -> bool {
        self.skeleton().is_some_and(|s| s.skins.contains_key(&id))
    }

    /// The skin the viewport draws: the preview skin when it exists, else the default skin.
    pub fn view_skin(&self, sk: &Skeleton) -> SkinId {
        self.panels
            .preview_skin
            .filter(|s| sk.skins.contains_key(s))
            .unwrap_or(sk.default_skin)
    }

    /// The skin attachment edits go to: the preview skin with "edit in skin" on, else the
    /// default skin.
    pub fn edit_skin(&self) -> Option<SkinId> {
        Some(self.edit_skin_of(self.skeleton()?))
    }

    /// [`Self::edit_skin`] for a skeleton the caller already borrows. Attachment edits read
    /// their target through this skin (falling back to the default skin's payload) and write
    /// back to it, so a read and the write that follows always agree.
    pub fn edit_skin_of(&self, sk: &Skeleton) -> SkinId {
        if self.panels.edit_in_skin {
            self.view_skin(sk)
        } else {
            sk.default_skin
        }
    }

    /// Write an attachment payload where the editor currently edits: the active skin with
    /// "edit in skin" on, the default skin otherwise. One undo step.
    pub fn set_attachment_payload(
        &mut self,
        slot: SlotId,
        attachment: AttachmentId,
        payload: Attachment,
    ) {
        let Some(skin) = self.edit_skin() else { return };
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetAttachment {
            skeleton,
            skin,
            slot,
            attachment,
            payload: Some(payload),
        });
    }

    pub fn skin_set_preview(&mut self, skin: Option<SkinId>) {
        match skin {
            Some(s) if !self.skin_exists(s) => {}
            Some(s) if self.skeleton().is_some_and(|k| k.default_skin == s) => {
                self.panels.preview_skin = None
            }
            other => self.panels.preview_skin = other,
        }
        if self.panels.preview_skin.is_none() {
            self.panels.edit_in_skin = false;
        }
    }

    pub fn skin_set_edit_in(&mut self, on: bool) {
        if on && self.panels.preview_skin.is_none() {
            self.message =
                "Choose a skin to edit in first (the default skin is always edited directly)"
                    .into();
            return;
        }
        self.panels.edit_in_skin = on;
    }

    pub fn skin_add(&mut self) -> Option<SkinId> {
        let sk = self.skeleton()?;
        let mut n = sk.skins.len();
        let name = loop {
            let cand = format!("skin{n}");
            if sk.skins.values().all(|s| s.name != cand) {
                break cand;
            }
            n += 1;
        };
        let id: SkinId = self.ids.mint();
        let skeleton = self.skeleton;
        self.run_cmd(Command::AddSkin {
            skeleton,
            id,
            skin: Skin {
                name,
                attachments: Default::default(),
            },
        });
        if self.skin_exists(id) {
            self.panels.preview_skin = Some(id);
            Some(id)
        } else {
            None
        }
    }

    pub fn skin_rename(&mut self, id: SkinId, name: &str) {
        let name = name.trim();
        let Some(sk) = self.skeleton() else { return };
        let Some(skin) = sk.skins.get(&id) else {
            return;
        };
        if name.is_empty() || skin.name == name {
            return;
        }
        if sk.skins.iter().any(|(i, s)| *i != id && s.name == name) {
            self.message = format!("A skin called {name:?} already exists");
            return;
        }
        let mut renamed = skin.clone();
        renamed.name = name.to_string();
        let skeleton = self.skeleton;
        self.run_cmd(Command::RestoreSkin {
            skeleton,
            id,
            skin: Some(renamed),
        });
    }

    pub fn skin_remove(&mut self, id: SkinId) {
        let skeleton = self.skeleton;
        if self.skeleton().is_some_and(|s| s.default_skin == id) {
            self.message = "The default skin cannot be removed".into();
            return;
        }
        self.run_cmd(Command::RemoveSkin { skeleton, skin: id });
        if !self.skin_exists(id) && self.panels.preview_skin == Some(id) {
            self.panels.preview_skin = None;
            self.panels.edit_in_skin = false;
        }
    }

    /// Give the edit skin its own payload for a placeholder (a copy of what shows now), or
    /// drop that override so the default skin's payload shows again. The default skin's own
    /// payloads are not removed here.
    pub fn skin_set_override(&mut self, slot: SlotId, attachment: AttachmentId, on: bool) {
        let Some(skin) = self.edit_skin() else { return };
        let Some(sk) = self.skeleton() else { return };
        if skin == sk.default_skin {
            self.message = "Pick a skin other than the default to override attachments".into();
            return;
        }
        let payload = if on {
            match sk.attachment(skin, slot, attachment) {
                Some(a) => Some(a.clone()),
                None => return,
            }
        } else {
            None
        };
        let skeleton = self.skeleton;
        self.run_cmd(Command::SetAttachment {
            skeleton,
            skin,
            slot,
            attachment,
            payload,
        });
    }

    pub fn skins_view(&self) -> SkinsView {
        let Some(sk) = self.skeleton() else {
            return SkinsView {
                skins: Vec::new(),
                preview: None,
                edit_in_skin: false,
                edit_skin: String::new(),
                slots: Vec::new(),
            };
        };
        let view = self.view_skin(sk);
        let edit = self.edit_skin().unwrap_or(sk.default_skin);
        let mut skins: Vec<SkinItem> = sk
            .skins
            .iter()
            .map(|(id, s)| SkinItem {
                id: id.to_string(),
                name: s.name.clone(),
                is_default: *id == sk.default_skin,
                preview: *id == view,
                payloads: s.attachments.len(),
            })
            .collect();
        skins.sort_by_key(|s| (!s.is_default, s.name.clone()));
        let mut slots = Vec::new();
        for node in sk.flatten_layers().into_iter().rev() {
            let (slot_id, _) = node;
            let Some(slot) = sk.slots.get(&slot_id) else {
                continue;
            };
            let mut placeholders: Vec<PlaceholderItem> = Vec::new();
            let mut ids: Vec<AttachmentId> = sk
                .skins
                .values()
                .flat_map(|s| {
                    s.attachments
                        .keys()
                        .filter(|(s, _)| *s == slot_id)
                        .map(|(_, a)| *a)
                })
                .collect();
            ids.sort();
            ids.dedup();
            for a in ids {
                let holders: Vec<&Skin> = sk
                    .skins
                    .values()
                    .filter(|s| s.attachments.contains_key(&(slot_id, a)))
                    .collect();
                let label = holders
                    .first()
                    .and_then(|s| s.attachments.get(&(slot_id, a)))
                    .map_or("?", kind_label);
                placeholders.push(PlaceholderItem {
                    attachment: a.to_string(),
                    label: format!(
                        "{label} {}{}",
                        a.short_hex(),
                        if slot.default_attachment == Some(a) {
                            " (default)"
                        } else {
                            ""
                        }
                    ),
                    skins: holders.iter().map(|s| s.name.clone()).collect(),
                    overridden_here: edit != sk.default_skin
                        && sk
                            .skins
                            .get(&edit)
                            .is_some_and(|s| s.attachments.contains_key(&(slot_id, a))),
                });
            }
            slots.push(SlotSkinItem {
                slot: slot_id.to_string(),
                name: slot.name.clone(),
                placeholders,
            });
        }
        SkinsView {
            skins,
            preview: self
                .panels
                .preview_skin
                .filter(|s| sk.skins.contains_key(s))
                .map(|s| s.to_string()),
            edit_in_skin: self.panels.edit_in_skin && self.panels.preview_skin.is_some(),
            edit_skin: sk
                .skins
                .get(&edit)
                .map_or_else(String::new, |s| s.name.clone()),
            slots,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_placeholder(e: &Editor) -> (SlotId, AttachmentId) {
        let sk = e.skeleton().unwrap();
        sk.skins[&sk.default_skin]
            .attachments
            .keys()
            .next()
            .copied()
            .expect("the demo has attachments")
    }

    #[test]
    fn add_rename_remove_and_preview() {
        let mut e = Editor::new_project();
        let id = e.skin_add().unwrap();
        assert_eq!(e.panels.preview_skin, Some(id));
        e.skin_rename(id, "Winter");
        assert_eq!(e.skeleton().unwrap().skins[&id].name, "Winter");
        // Names stay unique.
        let other = e.skin_add().unwrap();
        e.skin_rename(other, "Winter");
        assert_ne!(e.skeleton().unwrap().skins[&other].name, "Winter");
        e.skin_remove(id);
        assert!(!e.skeleton().unwrap().skins.contains_key(&id));
        assert_eq!(e.panels.preview_skin, Some(other));
        // The default skin stays.
        let d = e.skeleton().unwrap().default_skin;
        e.skin_remove(d);
        assert!(e.skeleton().unwrap().skins.contains_key(&d));
        e.history.undo(&mut e.doc);
        e.history.undo(&mut e.doc);
    }

    #[test]
    fn edit_in_skin_routes_payload_edits_to_the_active_skin() {
        let mut e = Editor::new_project();
        let (slot, att) = first_placeholder(&e);
        let default = e.skeleton().unwrap().default_skin;
        let original = e.skeleton().unwrap().skins[&default].attachments[&(slot, att)].clone();
        let mut changed = original.clone();
        if let Attachment::Sprite { pivot, .. } = &mut changed {
            pivot.x += 3.0;
        }
        // Off: the default skin changes.
        e.set_attachment_payload(slot, att, changed.clone());
        assert_eq!(
            e.skeleton().unwrap().skins[&default].attachments[&(slot, att)],
            changed
        );
        e.history.undo(&mut e.doc);
        // On, with a skin: only the skin gets a payload.
        let skin = e.skin_add().unwrap();
        e.skin_set_edit_in(true);
        e.set_attachment_payload(slot, att, changed.clone());
        let sk = e.skeleton().unwrap();
        assert_eq!(sk.skins[&default].attachments[&(slot, att)], original);
        assert_eq!(sk.skins[&skin].attachments[&(slot, att)], changed);
        // The view lists which skins override the placeholder.
        let v = e.skins_view();
        let slot_item = v.slots.iter().find(|s| s.slot == slot.to_string()).unwrap();
        let ph = slot_item
            .placeholders
            .iter()
            .find(|p| p.attachment == att.to_string())
            .unwrap();
        assert_eq!(ph.skins.len(), 2);
        assert!(ph.overridden_here);
        // Clearing the override falls back to the default payload.
        e.skin_set_override(slot, att, false);
        let sk = e.skeleton().unwrap();
        assert_eq!(sk.attachment(skin, slot, att), Some(&original));
    }

    #[test]
    fn edit_in_skin_needs_a_non_default_preview_skin() {
        let mut e = Editor::new_project();
        e.skin_set_edit_in(true);
        assert!(!e.panels.edit_in_skin);
        let skin = e.skin_add().unwrap();
        e.skin_set_edit_in(true);
        assert!(e.panels.edit_in_skin);
        // Previewing the default skin switches editing back to it.
        let d = e.skeleton().unwrap().default_skin;
        e.skin_set_preview(Some(d));
        assert!(!e.panels.edit_in_skin);
        assert_eq!(e.edit_skin(), Some(d));
        // A removed preview skin falls back to the default.
        e.skin_set_preview(Some(skin));
        e.skin_remove(skin);
        assert_eq!(e.view_skin(e.skeleton().unwrap()), d);
    }

    #[test]
    fn override_copies_the_visible_payload_into_the_skin() {
        let mut e = Editor::new_project();
        let (slot, att) = first_placeholder(&e);
        let skin = e.skin_add().unwrap();
        e.skin_set_edit_in(true);
        e.skin_set_override(slot, att, true);
        let sk = e.skeleton().unwrap();
        assert_eq!(
            sk.skins[&skin].attachments[&(slot, att)],
            sk.skins[&sk.default_skin].attachments[&(slot, att)]
        );
        // One undo step per override.
        e.history.undo(&mut e.doc);
        assert!(e.skeleton().unwrap().skins[&skin].attachments.is_empty());
    }
}
