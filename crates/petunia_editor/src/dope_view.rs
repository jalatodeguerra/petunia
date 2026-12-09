//! The dope sheet part of the ViewModel: rows (layers in draw order under groups, then bones
//! and their channels), keys and cels per row, layer thumbnails (a source image and region,
//! never pixels) and the frame under the playhead.

use std::collections::{BTreeMap, BTreeSet};

use petunia_core::clip::{Track, TrackTarget};
use petunia_core::id::{BoneId, SlotId};
use petunia_core::skeleton::{Attachment, CelSource, LayerNode, Skeleton};
use petunia_core::time::Ticks;
use serde::Serialize;

use crate::anim::Channel;
use crate::animate::PoseFrame;
use crate::dopesheet::{KeyRef, RowId, key_at, ordered_cels, sequence_attachment, track_times};
use crate::editor::Editor;
use crate::layers::{group_slots, layer_flags};
use crate::view::bone_tree;

/// Where to find a layer's current drawing: an asset image and the region of it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ThumbView {
    /// Asset ID (the `petunia` URI scheme serves the PNG).
    pub image: String,
    /// `[u0, v0, u1, v1]` into the image, V from the top.
    pub uv: [f32; 4],
    /// Size of the region in pixels.
    pub w: u32,
    pub h: u32,
    /// Drawn cels: top-left of the region in cel pixels (`uv` is unused).
    pub raster: Option<[i32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DopeKeyView {
    /// Exact time in ticks.
    pub t: i64,
    pub sel: bool,
    /// `"key"` (a diamond) or `"cel"` (a cell with a hold bar).
    pub kind: &'static str,
    /// Cel key: the cel shown (`None` and `empty` for an empty cel).
    pub cel: Option<String>,
    pub label: String,
    pub empty: bool,
    /// Another key of the layer shows the same cel.
    pub linked: bool,
    /// Implied first cel of a layer with no cel keys; cannot be selected.
    pub synthetic: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CelItemView {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DopeRowView {
    /// `sum`, `g:<id>`, `l:<id>`, `b:<id>` or `c:<bone>:<channel>`.
    pub id: String,
    /// `"summary"`, `"group"`, `"layer"`, `"section"`, `"bone"` or `"channel"`.
    pub kind: &'static str,
    pub depth: u32,
    pub name: String,
    /// Layer: the bone it hangs on.
    pub detail: String,
    pub expandable: bool,
    pub expanded: bool,
    pub hidden: bool,
    /// Hidden through a group.
    pub hidden_inherited: bool,
    pub locked: bool,
    pub locked_inherited: bool,
    pub selected: bool,
    pub opacity: f32,
    pub blend: &'static str,
    pub thumb: Option<ThumbView>,
    pub keys: Vec<DopeKeyView>,
    /// The cels a frame can show on this layer (Sequence layers).
    pub cels: Vec<CelItemView>,
    pub can_key_cels: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DopeSheetView {
    pub has_clip: bool,
    pub frame_ticks: i64,
    pub duration: i64,
    pub rows: Vec<DopeRowView>,
    /// The frame under the playhead: `[start, end)` in ticks (frames are the spans between cel
    /// keys, or grid columns when no layer keys cels).
    pub frame_span: Option<[i64; 2]>,
    pub frame_ms: Option<f64>,
    pub selected_keys: usize,
    /// A selected key shows a cel another key shows too.
    pub can_unlink: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnionView {
    pub on: bool,
    pub before: u32,
    pub after: u32,
    pub opacity: f32,
}

fn blend_name(b: petunia_core::skeleton::BlendMode) -> &'static str {
    use petunia_core::skeleton::BlendMode::*;
    match b {
        Normal => "Normal",
        Additive => "Additive",
        Multiply => "Multiply",
        Screen => "Screen",
    }
}

/// The image region a layer shows in `frame`, for its thumbnail.
fn thumb_of(ed: &Editor, frame: &PoseFrame, slot: SlotId) -> Option<ThumbView> {
    let sk = ed.skeleton()?;
    let att_id = frame.attachment.get(&slot).copied().flatten()?;
    let (asset, region) = match sk.attachment(ed.view_skin(sk), slot, att_id)? {
        Attachment::Sprite { asset, region, .. } | Attachment::Mesh { asset, region, .. } => {
            (*asset, *region)
        }
        Attachment::Hitbox { .. } => return None,
        Attachment::Sequence { cels, .. } => {
            let cel = frame.cel.get(&slot).copied().flatten()?;
            match &cels.get(&cel)?.source {
                CelSource::Asset { asset, region, .. } => (*asset, *region),
                CelSource::Raster(img) => {
                    let (id, at, w, h) = crate::paint_mode::raster_thumb(ed, *img)?;
                    return Some(ThumbView {
                        image: format!("raster:{id}"),
                        uv: [0.0, 0.0, 1.0, 1.0],
                        w,
                        h,
                        raster: Some(at),
                    });
                }
            }
        }
    };
    let (iw, ih) = ed.images.size(&ed.doc, ed.path.as_deref(), asset)?;
    let [rx, ry, rw, rh] = region.unwrap_or([0, 0, iw, ih]);
    if rw == 0 || rh == 0 || rx.saturating_add(rw) > iw || ry.saturating_add(rh) > ih {
        return None;
    }
    Some(ThumbView {
        image: asset.to_string(),
        uv: [
            rx as f32 / iw as f32,
            ry as f32 / ih as f32,
            (rx + rw) as f32 / iw as f32,
            (ry + rh) as f32 / ih as f32,
        ],
        w: rw,
        h: rh,
        raster: None,
    })
}

struct Ctx<'a> {
    ed: &'a Editor,
    sk: &'a Skeleton,
    clip: &'a petunia_core::clip::AnimationClip,
    frame: &'a PoseFrame,
    flags: crate::layers::LayerFlags,
    rows: Vec<DopeRowView>,
    selection: &'a BTreeSet<KeyRef>,
}

impl Ctx<'_> {
    /// Diamond keys of the given tracks: one per distinct time, selected when every
    /// track key at that time is.
    fn summary_keys(&self, targets: &[TrackTarget]) -> Vec<DopeKeyView> {
        let mut by_time: BTreeMap<Ticks, (bool, bool)> = BTreeMap::new();
        for t in targets {
            let Some(track) = self.clip.tracks.get(t) else {
                continue;
            };
            for time in track_times(track) {
                let sel = self.selection.contains(&KeyRef {
                    target: t.clone(),
                    time,
                });
                let e = by_time.entry(time).or_insert((true, false));
                e.0 &= sel;
                e.1 = true;
            }
        }
        by_time
            .into_iter()
            .map(|(t, (sel, _))| DopeKeyView {
                t: t.0,
                sel,
                kind: "key",
                cel: None,
                label: String::new(),
                empty: false,
                linked: false,
                synthetic: false,
            })
            .collect()
    }

    fn layer_keys(&self, slot: SlotId) -> (Vec<DopeKeyView>, Vec<CelItemView>, bool) {
        let mut out: Vec<DopeKeyView> = Vec::new();
        let mut cels = Vec::new();
        let att = sequence_attachment(self.sk, slot);
        let cel_target = att.map(|a| TrackTarget::Cel(slot, a));
        let cel_keys = cel_target
            .as_ref()
            .and_then(|t| match self.clip.tracks.get(t) {
                Some(Track::Cel(k)) => Some(k),
                _ => None,
            });
        let mut label_of: BTreeMap<petunia_core::id::CelId, String> = BTreeMap::new();
        if let Some(att) = att {
            for (i, c) in ordered_cels(self.sk, slot, att, cel_keys)
                .into_iter()
                .enumerate()
            {
                label_of.insert(c, (i + 1).to_string());
                cels.push(CelItemView {
                    id: c.to_string(),
                    label: (i + 1).to_string(),
                });
            }
        }
        if let Some(keys) = cel_keys {
            for k in keys {
                let linked = k
                    .value
                    .is_some_and(|c| keys.iter().filter(|o| o.value == Some(c)).count() > 1);
                out.push(DopeKeyView {
                    t: k.time.0,
                    sel: self.selection.contains(&KeyRef {
                        target: cel_target.clone().expect("track exists"),
                        time: k.time,
                    }),
                    kind: "cel",
                    cel: k.value.map(|c| c.to_string()),
                    label: k
                        .value
                        .map(|c| label_of.get(&c).cloned().unwrap_or_else(|| "?".into()))
                        .unwrap_or_default(),
                    empty: k.value.is_none(),
                    linked,
                    synthetic: false,
                });
            }
        } else if self
            .sk
            .slots
            .get(&slot)
            .is_some_and(|s| s.default_attachment.is_some())
        {
            // No cel keys: the layer shows one drawing for the whole clip.
            let first = att.and_then(|a| ordered_cels(self.sk, slot, a, None).into_iter().next());
            out.push(DopeKeyView {
                t: 0,
                sel: false,
                kind: "cel",
                cel: first.map(|c| c.to_string()),
                label: first.map(|_| "1".to_string()).unwrap_or_default(),
                empty: false,
                linked: false,
                synthetic: true,
            });
        }
        // Colour and attachment keys of the layer show as diamonds where no cel key sits.
        let others: Vec<TrackTarget> = self
            .clip
            .tracks
            .keys()
            .filter(|t| t.slot() == Some(slot) && !matches!(t, TrackTarget::Cel(..)))
            .cloned()
            .collect();
        for k in self.summary_keys(&others) {
            if !out.iter().any(|o| o.t == k.t && !o.synthetic) {
                out.push(k);
            }
        }
        out.sort_by_key(|k| k.t);
        (out, cels, att.is_some())
    }

    #[allow(clippy::too_many_arguments)]
    fn push_layers(&mut self, nodes: &[LayerNode], depth: u32, levels: usize) {
        if levels > 64 {
            return;
        }
        let vs = &self.ed.view_state;
        // Front-most first: the top row draws in front.
        for node in nodes.iter().rev() {
            match *node {
                LayerNode::Layer(s) => {
                    let Some(slot) = self.sk.slots.get(&s) else {
                        continue;
                    };
                    let (keys, cels, can) = self.layer_keys(s);
                    let own_h = vs.hidden_slots.contains(&s);
                    let own_l = vs.locked_slots.contains(&s);
                    self.rows.push(DopeRowView {
                        id: RowId::Layer(s).format(),
                        kind: "layer",
                        depth,
                        name: slot.name.clone(),
                        detail: self
                            .sk
                            .bones
                            .get(&slot.bone)
                            .map(|b| b.name.clone())
                            .unwrap_or_default(),
                        expandable: false,
                        expanded: false,
                        hidden: own_h,
                        hidden_inherited: !own_h && self.flags.hidden.contains(&s),
                        locked: own_l,
                        locked_inherited: !own_l && self.flags.locked.contains(&s),
                        selected: self.ed.dope.active_layer == Some(s),
                        opacity: slot.color[3],
                        blend: blend_name(slot.blend_mode),
                        thumb: thumb_of(self.ed, self.frame, s),
                        keys,
                        cels,
                        can_key_cels: can,
                    });
                }
                LayerNode::Group(g) => {
                    let Some(group) = self.sk.layer_groups.get(&g) else {
                        continue;
                    };
                    let collapsed = vs.collapsed_layer_groups.contains(&g);
                    let targets: Vec<TrackTarget> = {
                        let inside: BTreeSet<SlotId> =
                            group_slots(self.sk, g).into_iter().collect();
                        self.clip
                            .tracks
                            .keys()
                            .filter(|t| t.slot().is_some_and(|s| inside.contains(&s)))
                            .cloned()
                            .collect()
                    };
                    let own_h = vs.hidden_layer_groups.contains(&g);
                    let own_l = vs.locked_layer_groups.contains(&g);
                    self.rows.push(DopeRowView {
                        id: RowId::Group(g).format(),
                        kind: "group",
                        depth,
                        name: group.name.clone(),
                        detail: String::new(),
                        expandable: true,
                        expanded: !collapsed,
                        hidden: own_h,
                        hidden_inherited: false,
                        locked: own_l,
                        locked_inherited: false,
                        selected: false,
                        opacity: group.opacity,
                        blend: "Normal",
                        thumb: None,
                        keys: self.summary_keys(&targets),
                        cels: Vec::new(),
                        can_key_cels: false,
                    });
                    if !collapsed {
                        let children = group.children.clone();
                        self.push_layers(&children, depth + 1, levels + 1);
                    }
                }
            }
        }
    }

    fn push_bones(&mut self) {
        let sk = self.sk;
        let tree = bone_tree(sk);
        let animated: BTreeSet<BoneId> = self
            .clip
            .tracks
            .keys()
            .filter_map(TrackTarget::bone)
            .collect();
        let mut stack = vec![(sk.root_bone, 0u32)];
        let mut order = Vec::new();
        while let Some((b, d)) = stack.pop() {
            order.push((b, d));
            if let Some(kids) = tree.get(&b) {
                for k in kids.iter().rev() {
                    stack.push((*k, d + 1));
                }
            }
        }
        let vs = &self.ed.view_state;
        for (b, depth) in order {
            let Some(bone) = sk.bones.get(&b) else {
                continue;
            };
            let selected = self.ed.selection.contains(b);
            if !animated.contains(&b) && !selected {
                continue;
            }
            let expanded = vs.expanded_timeline_bones.contains(&b);
            let channels: Vec<(Channel, TrackTarget)> = Channel::ALL
                .into_iter()
                .map(|c| (c, c.target(b)))
                .filter(|(_, t)| self.clip.tracks.contains_key(t))
                .collect();
            let targets: Vec<TrackTarget> = channels.iter().map(|(_, t)| t.clone()).collect();
            self.rows.push(DopeRowView {
                id: RowId::Bone(b).format(),
                kind: "bone",
                depth,
                name: bone.name.clone(),
                detail: String::new(),
                expandable: !channels.is_empty(),
                expanded: expanded && !channels.is_empty(),
                hidden: false,
                hidden_inherited: false,
                locked: false,
                locked_inherited: false,
                selected,
                opacity: 1.0,
                blend: "Normal",
                thumb: None,
                keys: self.summary_keys(&targets),
                cels: Vec::new(),
                can_key_cels: false,
            });
            if expanded {
                for (ch, t) in channels {
                    self.rows.push(DopeRowView {
                        id: RowId::Channel(b, ch).format(),
                        kind: "channel",
                        depth: depth + 1,
                        name: ch.name().replace('_', " "),
                        detail: String::new(),
                        expandable: false,
                        expanded: false,
                        hidden: false,
                        hidden_inherited: false,
                        locked: false,
                        locked_inherited: false,
                        selected: false,
                        opacity: 1.0,
                        blend: "Normal",
                        thumb: None,
                        keys: self.summary_keys(std::slice::from_ref(&t)),
                        cels: Vec::new(),
                        can_key_cels: false,
                    });
                }
            }
        }
    }
}

fn section(id: &str, name: &str) -> DopeRowView {
    DopeRowView {
        id: id.into(),
        kind: "section",
        depth: 0,
        name: name.into(),
        detail: String::new(),
        expandable: false,
        expanded: false,
        hidden: false,
        hidden_inherited: false,
        locked: false,
        locked_inherited: false,
        selected: false,
        opacity: 1.0,
        blend: "Normal",
        thumb: None,
        keys: Vec::new(),
        cels: Vec::new(),
        can_key_cels: false,
    }
}

/// The Events and Draw order rows: always listed, with the keys of their track.
fn special_row(
    ctx: &Ctx,
    id: &str,
    kind: &'static str,
    name: &str,
    target: TrackTarget,
) -> DopeRowView {
    let mut row = section(id, name);
    row.kind = kind;
    row.keys = ctx.summary_keys(std::slice::from_ref(&target));
    row
}

pub fn dope_view(ed: &Editor, frame: &PoseFrame) -> DopeSheetView {
    let mut view = DopeSheetView {
        has_clip: false,
        frame_ticks: ed.anim_frame_ticks(),
        duration: ed.clip_duration(),
        rows: Vec::new(),
        frame_span: None,
        frame_ms: None,
        selected_keys: 0,
        can_unlink: false,
    };
    let (Some(sk), Some((_, clip))) = (ed.skeleton(), ed.active_clip()) else {
        return view;
    };
    view.has_clip = true;
    let mut ctx = Ctx {
        ed,
        sk,
        clip,
        frame,
        flags: layer_flags(sk, &ed.view_state),
        rows: Vec::new(),
        selection: &ed.dope.keys,
    };
    let all: Vec<TrackTarget> = clip.tracks.keys().cloned().collect();
    let mut summary = section("sum", "Summary");
    summary.kind = "summary";
    summary.keys = ctx.summary_keys(&all);
    ctx.rows.push(summary);
    ctx.rows.push(special_row(
        &ctx,
        "ev",
        "events",
        "Events",
        TrackTarget::Events,
    ));
    ctx.rows.push(special_row(
        &ctx,
        "do",
        "draworder",
        "Draw order",
        TrackTarget::DrawOrder,
    ));
    ctx.push_layers(&sk.layers, 0, 0);
    ctx.rows.push(section("bones", "Bones"));
    ctx.push_bones();
    view.rows = ctx.rows;
    if let Some((s, e)) = ed.frame_span(ed.playhead_ticks()) {
        view.frame_span = Some([s.0, e.0]);
        view.frame_ms = Some((e.0 - s.0) as f64 / petunia_core::time::TICKS_PER_MS as f64);
    }
    let live: Vec<&KeyRef> = ed
        .dope
        .keys
        .iter()
        .filter(|k| {
            clip.tracks
                .get(&k.target)
                .is_some_and(|t| key_at(t, k.time).is_some())
        })
        .collect();
    view.selected_keys = live.len();
    view.can_unlink = live.iter().any(|k| {
        matches!(clip.tracks.get(&k.target), Some(Track::Cel(keys))
            if keys.iter().find(|x| x.time == k.time).and_then(|x| x.value)
                .is_some_and(|c| keys.iter().filter(|o| o.value == Some(c)).count() > 1))
    });
    view
}

pub fn onion_view(ed: &Editor) -> OnionView {
    let o = ed.dope.onion;
    OnionView {
        on: o.on,
        before: o.before,
        after: o.after,
        opacity: o.opacity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::EditorMode;
    use crate::dopesheet::{SelectMode, tests::cel_editor};
    use crate::layers::LayerRef;

    fn row<'a>(v: &'a DopeSheetView, name: &str) -> &'a DopeRowView {
        v.rows.iter().find(|r| r.name == name).unwrap()
    }

    #[test]
    fn rows_list_layers_front_first_then_bones() {
        let (e, _, _) = cel_editor();
        let v = dope_view(&e, &e.pose_frame());
        assert_eq!(v.rows[0].kind, "summary");
        // The Events and Draw order rows come right after the summary.
        assert_eq!(v.rows[1].kind, "events");
        assert_eq!(v.rows[1].id, "ev");
        assert_eq!(v.rows[2].kind, "draworder");
        assert_eq!(v.rows[3].kind, "group");
        assert_eq!(v.rows[3].name, "Character");
        // Front-most layer first: the mouth layer was added last, on top.
        assert_eq!(v.rows[4].name, "mouth");
        assert_eq!(v.rows[5].name, "eyes");
        assert_eq!(v.rows[4].depth, 1);
        let bones_at = v.rows.iter().position(|r| r.kind == "section").unwrap();
        assert!(
            v.rows[bones_at + 1..]
                .iter()
                .all(|r| r.kind == "bone" || r.kind == "channel")
        );
        // Only bones with keys (or selected) get rows.
        assert!(v.rows.iter().any(|r| r.kind == "bone" && r.name == "spine"));
        assert!(!v.rows.iter().any(|r| r.name == "foot_l"));
        assert_eq!(v.frame_ticks, 250);
    }

    #[test]
    fn cel_rows_report_cels_holds_and_links() {
        let (e, _, _) = cel_editor();
        let v = dope_view(&e, &e.pose_frame());
        let eyes = row(&v, "eyes");
        assert!(eyes.can_key_cels);
        assert_eq!(eyes.cels.len(), 3);
        assert_eq!(
            eyes.keys
                .iter()
                .map(|k| (k.t, k.label.as_str(), k.linked))
                .collect::<Vec<_>>(),
            vec![(0, "1", false), (750, "2", false), (1500, "3", false)]
        );
        let mouth = row(&v, "mouth");
        assert_eq!(mouth.keys.len(), 3);
        assert_eq!(mouth.keys[0].cel, mouth.keys[2].cel);
        assert!(mouth.keys[0].linked && mouth.keys[2].linked && !mouth.keys[1].linked);
        // A plain sprite layer: one implied cel held for the whole clip.
        let head = row(&v, "head");
        assert!(!head.can_key_cels);
        assert_eq!(head.keys.len(), 1);
        assert!(head.keys[0].synthetic);
        assert!(head.thumb.is_some());
    }

    #[test]
    fn thumbnails_follow_the_playhead() {
        let (mut e, ..) = cel_editor();
        let at = |e: &Editor| {
            let v = dope_view(e, &e.pose_frame());
            row(&v, "eyes").thumb.clone().unwrap().image
        };
        e.set_frame(0.0);
        let a = at(&e);
        e.set_frame(3.0);
        let b = at(&e);
        e.set_frame(2.0);
        assert_eq!(at(&e), a, "held until the next key");
        assert_ne!(a, b);
    }

    #[test]
    fn group_rows_summarise_their_layers_and_collapse() {
        let (mut e, ..) = cel_editor();
        let group = *e.skeleton().unwrap().layer_groups.keys().next().unwrap();
        let v = dope_view(&e, &e.pose_frame());
        let g = row(&v, "Character");
        let times: Vec<i64> = g.keys.iter().map(|k| k.t).collect();
        assert_eq!(
            times,
            vec![0, 750, 1000, 1500, 2000],
            "union of both layers' keys"
        );
        assert!(g.expanded);
        e.toggle_group_collapsed(group);
        let v = dope_view(&e, &e.pose_frame());
        assert!(!row(&v, "Character").expanded);
        assert!(
            !v.rows.iter().any(|r| r.name == "eyes"),
            "children hidden when collapsed"
        );
        assert!(!e.is_dirty());
    }

    #[test]
    fn selection_shows_on_keys_and_summaries() {
        let (mut e, slot, _) = cel_editor();
        e.dope_select(&[(RowId::Layer(slot), Ticks(750))], SelectMode::Set);
        let v = dope_view(&e, &e.pose_frame());
        assert_eq!(v.selected_keys, 1);
        assert!(row(&v, "eyes").keys.iter().any(|k| k.t == 750 && k.sel));
        assert!(!row(&v, "eyes").keys.iter().any(|k| k.t == 0 && k.sel));
        // The group summary at 750 is selected too (the only track key there).
        assert!(
            row(&v, "Character")
                .keys
                .iter()
                .any(|k| k.t == 750 && k.sel)
        );
        assert!(!v.can_unlink);
        let mouth = e
            .skeleton()
            .unwrap()
            .slots
            .iter()
            .find(|(_, s)| s.name == "mouth")
            .map(|(i, _)| *i)
            .unwrap();
        e.dope_select(&[(RowId::Layer(mouth), Ticks(0))], SelectMode::Set);
        assert!(dope_view(&e, &e.pose_frame()).can_unlink);
    }

    #[test]
    fn bone_rows_open_into_channels() {
        let (mut e, ..) = cel_editor();
        let spine = e
            .skeleton()
            .unwrap()
            .bones
            .iter()
            .find(|(_, b)| b.name == "spine")
            .map(|(i, _)| *i)
            .unwrap();
        let v = dope_view(&e, &e.pose_frame());
        let r = row(&v, "spine");
        assert!(r.expandable && !r.expanded);
        assert_eq!(
            r.keys.iter().map(|k| k.t).collect::<Vec<_>>(),
            vec![0, 3000, 6000]
        );
        e.toggle_bone_expanded(spine);
        let v = dope_view(&e, &e.pose_frame());
        assert!(row(&v, "spine").expanded);
        assert!(v.rows.iter().any(|r| r.kind == "channel" && r.name == "y"));
        e.dope_select(
            &[(RowId::Channel(spine, Channel::Y), Ticks(3000))],
            SelectMode::Set,
        );
        let v = dope_view(&e, &e.pose_frame());
        let ch = v.rows.iter().find(|r| r.kind == "channel").unwrap();
        assert!(ch.keys.iter().any(|k| k.t == 3000 && k.sel));
        assert!(row(&v, "spine").keys.iter().any(|k| k.t == 3000 && k.sel));
    }

    #[test]
    fn hidden_and_locked_flags_appear_on_rows() {
        let (mut e, slot, _) = cel_editor();
        let group = *e.skeleton().unwrap().layer_groups.keys().next().unwrap();
        e.toggle_layer_hidden(LayerRef::Layer(slot));
        e.toggle_layer_locked(LayerRef::Group(group));
        let v = dope_view(&e, &e.pose_frame());
        let eyes = row(&v, "eyes");
        assert!(eyes.hidden && !eyes.hidden_inherited);
        assert!(eyes.locked_inherited);
        assert!(row(&v, "Character").locked);
        assert!(!row(&v, "mouth").hidden);
    }

    #[test]
    fn view_without_a_clip_is_empty_and_serialises() {
        let mut e = Editor::new_project();
        let id = e.active_clip_id().unwrap();
        e.run_cmd(petunia_core::doc::Command::RemoveClip { id });
        let v = dope_view(&e, &e.pose_frame());
        assert!(!v.has_clip && v.rows.is_empty());
        e.set_mode(EditorMode::Setup);
        let json = serde_json::to_value(dope_view(&e, &e.pose_frame())).unwrap();
        assert_eq!(json["hasClip"], false);
    }
}
