//! Pure, ID-free description of how an Aseprite file maps onto layers, cels and clips.
//! Shared by first import and reimport so both see exactly the same structure.

use std::collections::BTreeMap;
use std::sync::Arc;

use petunia_core::clip::*;
use petunia_core::skeleton::BlendMode;
use petunia_core::time::{TICKS_PER_MS, Ticks};

use crate::ase::*;

#[derive(Debug)]
pub(crate) struct Plan {
    pub nodes: Vec<PlanNode>,
    pub clips: Vec<PlanClip>,
    pub warnings: Vec<String>,
    /// Paths of layers and groups hidden in the file (view state, not document data).
    pub hidden: Vec<Vec<String>>,
}

#[derive(Debug)]
pub(crate) struct PlanNode {
    /// Group and layer names from the top; unique among siblings.
    pub path: Vec<String>,
    /// Index into `Plan::nodes` of the parent group.
    pub parent: Option<usize>,
    pub kind: PlanKind,
}

#[derive(Debug)]
pub(crate) enum PlanKind {
    Group { opacity: f32 },
    Layer(LayerPlan),
}

#[derive(Debug)]
pub(crate) struct LayerPlan {
    pub opacity: f32,
    pub blend: BlendMode,
    /// The file clips this layer to the layer below. The importer sets `Slot::clip_to_below`
    /// only where core allows it (see `import::has_clip_base`).
    pub clip_to_below: bool,
    /// Distinct drawings, ordered by first frame.
    pub cels: Vec<CelGroup>,
    /// Per source frame: index into `cels`, or `None` for an empty cel.
    pub frame_cel: Vec<Option<usize>>,
}

#[derive(Debug)]
pub(crate) struct CelGroup {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    /// Source frames showing this drawing (ascending).
    pub frames: Vec<u32>,
}

impl CelGroup {
    pub fn first_frame(&self) -> u32 {
        self.frames[0]
    }
}

#[derive(Debug)]
pub(crate) struct PlanClip {
    pub name: String,
    pub looping: bool,
    pub fps_hint: f32,
    /// Source frame played at each step, with direction baked in.
    pub frames: Vec<u32>,
    /// Start tick of each step.
    pub starts: Vec<Ticks>,
    pub duration: Ticks,
}

impl Plan {
    /// Paths of layers the file clips to the layer below.
    pub fn clipped(&self) -> Vec<Vec<String>> {
        self.nodes
            .iter()
            .filter(|n| matches!(&n.kind, PlanKind::Layer(l) if l.clip_to_below))
            .map(|n| n.path.clone())
            .collect()
    }
}

pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub(crate) fn blend_from_ase(mode: u16) -> Option<BlendMode> {
    match mode {
        0 => Some(BlendMode::Normal),
        1 => Some(BlendMode::Multiply),
        2 => Some(BlendMode::Screen),
        16 => Some(BlendMode::Additive),
        _ => None,
    }
}

/// One layer or group of a source file, in file order (back to front, groups first).
pub(crate) struct LayerSrc {
    pub name: String,
    pub is_group: bool,
    pub child_level: u16,
    pub visible: bool,
    pub opacity: f32,
    /// `None` when the source blend mode has no equivalent (`blend_desc` names it).
    pub blend: Option<BlendMode>,
    pub blend_desc: String,
    /// The source has a blend mode other than normal (or pass-through).
    pub has_blend: bool,
    pub clip: bool,
}

pub(crate) struct Nodes {
    pub nodes: Vec<PlanNode>,
    pub warnings: Vec<String>,
    pub hidden: Vec<Vec<String>>,
    /// Source layer index -> node index, for image layers.
    pub layer_node: BTreeMap<usize, usize>,
}

/// Build the group/layer tree with unique sibling names, hidden list and blend warnings.
pub(crate) fn build_nodes(layers: &[LayerSrc], mut warnings: Vec<String>) -> Nodes {
    let mut hidden = Vec::new();
    let mut nodes: Vec<PlanNode> = Vec::new();
    // Stack of (child_level of the group, node index).
    let mut stack: Vec<(u16, usize)> = Vec::new();
    // Sibling name counters, keyed by parent node.
    let mut used: BTreeMap<Option<usize>, BTreeMap<String, u32>> = BTreeMap::new();
    let mut layer_node: BTreeMap<usize, usize> = BTreeMap::new();

    for (li, l) in layers.iter().enumerate() {
        while let Some(&(lvl, _)) = stack.last() {
            if lvl >= l.child_level {
                stack.pop();
            } else {
                break;
            }
        }
        let parent = stack.last().map(|s| s.1);
        let counter = used.entry(parent).or_default().entry(l.name.clone());
        let n = counter.or_insert(0);
        *n += 1;
        let name = if *n == 1 {
            l.name.clone()
        } else {
            warnings.push(format!(
                "duplicate layer name {:?} renamed to {:?}",
                l.name,
                format!("{} ({})", l.name, n)
            ));
            format!("{} ({})", l.name, n)
        };
        let mut path = parent.map(|p| nodes[p].path.clone()).unwrap_or_default();
        path.push(name);
        if !l.visible {
            hidden.push(path.clone());
        }
        let blend = match l.blend {
            Some(b) => b,
            None => {
                if !l.is_group {
                    warnings.push(format!(
                        "{:?}: blend mode {} is not supported, imported as normal",
                        path.join("/"),
                        l.blend_desc
                    ));
                }
                BlendMode::Normal
            }
        };
        let idx = nodes.len();
        let kind = if l.is_group {
            if l.has_blend {
                warnings.push(format!(
                    "group {:?} has blend mode {}; groups have no blend mode, ignored",
                    path.join("/"),
                    l.blend_desc
                ));
            }
            stack.push((l.child_level, idx));
            PlanKind::Group { opacity: l.opacity }
        } else {
            layer_node.insert(li, idx);
            PlanKind::Layer(LayerPlan {
                opacity: l.opacity,
                blend,
                clip_to_below: l.clip,
                cels: Vec::new(),
                frame_cel: Vec::new(),
            })
        };
        nodes.push(PlanNode { path, parent, kind });
    }
    Nodes {
        nodes,
        warnings,
        hidden,
        layer_node,
    }
}

pub(crate) fn plan(file: &AsepriteFile, clip_fallback_name: &str, default_fps: f32) -> Plan {
    let srcs: Vec<LayerSrc> = file
        .layers
        .iter()
        .map(|l| {
            let b = blend_from_ase(l.blend_mode);
            LayerSrc {
                name: l.name.clone(),
                is_group: l.kind == LayerKind::Group,
                child_level: l.child_level,
                visible: l.visible,
                opacity: l.opacity as f32 / 255.0,
                blend: b,
                blend_desc: l.blend_mode.to_string(),
                has_blend: l.blend_mode != 0,
                clip: false,
            }
        })
        .collect();
    let Nodes {
        mut nodes,
        mut warnings,
        hidden,
        layer_node,
    } = build_nodes(&srcs, file.warnings.clone());
    for &ni in layer_node.values() {
        if let PlanKind::Layer(lp) = &mut nodes[ni].kind {
            lp.frame_cel = vec![None; file.frames.len()];
        }
    }

    // Cel grouping.
    for (li, &ni) in &layer_node {
        let PlanKind::Layer(lp) = &mut nodes[ni].kind else {
            continue;
        };
        let mut index: BTreeMap<(i32, i32, u32, u32, u64), Vec<usize>> = BTreeMap::new();
        for (fi, f) in file.frames.iter().enumerate() {
            let Some(c) = f.cels.get(li) else { continue };
            let key = (c.x, c.y, c.width, c.height, fnv1a(&c.rgba));
            let found = index
                .get(&key)
                .and_then(|v| v.iter().copied().find(|&g| lp.cels[g].rgba == c.rgba));
            let g = match found {
                Some(g) => g,
                None => {
                    lp.cels.push(CelGroup {
                        x: c.x,
                        y: c.y,
                        width: c.width,
                        height: c.height,
                        rgba: c.rgba.clone(),
                        frames: Vec::new(),
                    });
                    let g = lp.cels.len() - 1;
                    index.entry(key).or_default().push(g);
                    g
                }
            };
            lp.cels[g].frames.push(fi as u32);
            lp.frame_cel[fi] = Some(g);
        }
    }
    for (li, l) in file.layers.iter().enumerate() {
        if l.kind == LayerKind::Group && file.frames.iter().any(|f| f.cels.contains_key(&li)) {
            warnings.push(format!("group layer {:?} has cels; ignored", l.name));
        }
    }

    // Durations.
    let mut zero = false;
    let dur: Vec<i64> = file
        .frames
        .iter()
        .map(|f| {
            if f.duration_ms == 0 {
                zero = true;
                1
            } else {
                f.duration_ms as i64
            }
        })
        .collect();
    if zero {
        warnings.push("frames with a zero duration were given 1 ms".into());
    }
    let uniform = dur
        .first()
        .filter(|d| dur.iter().all(|x| x == *d))
        .map(|d| 1000.0 / *d as f32);
    let fps = uniform.unwrap_or(default_fps);

    let mut clips = Vec::new();
    let nframes = file.frames.len() as u32;
    let mk = |name: String, frames: Vec<u32>, looping: bool| {
        let mut starts = Vec::with_capacity(frames.len());
        let mut t = 0i64;
        for &f in &frames {
            starts.push(Ticks(t));
            t += dur[f as usize] * TICKS_PER_MS;
        }
        PlanClip {
            name,
            looping,
            fps_hint: fps,
            frames,
            starts,
            duration: Ticks(t),
        }
    };
    if nframes > 0 {
        if file.tags.is_empty() {
            clips.push(mk(
                clip_fallback_name.to_string(),
                (0..nframes).collect(),
                true,
            ));
        }
        let mut names: BTreeMap<String, u32> = BTreeMap::new();
        for t in &file.tags {
            let (from, to) = (t.from as u32, t.to as u32);
            if from > to || from >= nframes {
                warnings.push(format!("tag {:?} has a bad frame range, skipped", t.name));
                continue;
            }
            let to = to.min(nframes - 1);
            let fwd: Vec<u32> = (from..=to).collect();
            let rev: Vec<u32> = fwd.iter().rev().copied().collect();
            // Ping-pong omits both end frames on the way back so loops do not stutter.
            let back = |v: &[u32]| -> Vec<u32> {
                if v.len() > 2 {
                    v[1..v.len() - 1].iter().rev().copied().collect()
                } else {
                    Vec::new()
                }
            };
            let frames = match t.direction {
                TagDirection::Forward => fwd,
                TagDirection::Reverse => rev,
                TagDirection::PingPong => {
                    let mut v = fwd.clone();
                    v.extend(back(&fwd));
                    v
                }
                TagDirection::PingPongReverse => {
                    let mut v = rev.clone();
                    v.extend(back(&rev));
                    v
                }
            };
            let n = names.entry(t.name.clone()).or_insert(0);
            *n += 1;
            let name = if *n == 1 {
                t.name.clone()
            } else {
                format!("{} ({})", t.name, n)
            };
            if t.repeat > 1 {
                warnings.push(format!(
                    "tag {:?} repeats {} times; imported as a loop",
                    t.name, t.repeat
                ));
            }
            clips.push(mk(name, frames, t.repeat != 1));
        }
    }
    Plan {
        nodes,
        clips,
        warnings,
        hidden,
    }
}

impl LayerPlan {
    /// Keys of the clip's cel track for this layer, given the cel id of each cel group.
    /// `None` when the layer has no drawing at all (no track is needed).
    pub fn track(&self, clip: &PlanClip, cel_ids: &[petunia_core::id::CelId]) -> Option<Track> {
        if self.cels.is_empty() {
            return None;
        }
        let keys = clip
            .frames
            .iter()
            .zip(&clip.starts)
            .map(|(&f, &t)| Keyframe::stepped(t, self.frame_cel[f as usize].map(|g| cel_ids[g])))
            .collect();
        Some(Track::Cel(keys))
    }
}

/// Plan for a Photoshop file: the same tree as an Aseprite import, and one 100 ms frame.
pub(crate) fn plan_psd(file: &crate::psd::PsdFile, clip_fallback_name: &str, fps: f32) -> Plan {
    use crate::psd::PsdLayerKind;
    let srcs: Vec<LayerSrc> = file
        .layers
        .iter()
        .map(|l| {
            let b = blend_from_psd(&l.blend_key);
            LayerSrc {
                name: l.name.clone(),
                is_group: l.kind == PsdLayerKind::Group,
                child_level: l.depth,
                visible: l.visible,
                opacity: l.opacity as f32 / 255.0,
                blend: b,
                blend_desc: format!("{:?}", l.blend_key.trim_end()),
                has_blend: !matches!(l.blend_key.as_str(), "norm" | "pass"),
                clip: l.clipping && l.kind == PsdLayerKind::Pixel,
            }
        })
        .collect();
    let Nodes {
        mut nodes,
        mut warnings,
        hidden,
        layer_node,
    } = build_nodes(&srcs, file.warnings.clone());
    for (li, &ni) in &layer_node {
        let src = &file.layers[*li];
        let PlanKind::Layer(lp) = &mut nodes[ni].kind else {
            continue;
        };
        match &src.rgba {
            Some(rgba) => {
                lp.cels.push(CelGroup {
                    x: src.x,
                    y: src.y,
                    width: src.width,
                    height: src.height,
                    rgba: rgba.clone(),
                    frames: vec![0],
                });
                lp.frame_cel = vec![Some(0)];
            }
            None => lp.frame_cel = vec![None],
        }
    }
    for l in &file.layers {
        if l.clipping && l.kind == PsdLayerKind::Group {
            warnings.push(format!(
                "group {:?} is clipped to the layer below; group clipping is ignored",
                l.name
            ));
        }
    }
    let dur = 100 * TICKS_PER_MS;
    Plan {
        nodes,
        clips: vec![PlanClip {
            name: clip_fallback_name.to_string(),
            looping: true,
            fps_hint: fps,
            frames: vec![0],
            starts: vec![Ticks(0)],
            duration: Ticks(dur),
        }],
        warnings,
        hidden,
    }
}

pub(crate) fn blend_from_psd(key: &str) -> Option<BlendMode> {
    match key {
        "norm" | "pass" => Some(BlendMode::Normal),
        "mul " => Some(BlendMode::Multiply),
        "scrn" => Some(BlendMode::Screen),
        // Linear dodge (add) is Photoshop's name for additive.
        "lddg" => Some(BlendMode::Additive),
        _ => None,
    }
}
