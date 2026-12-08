//! `runtime_format::bin`: the compact binary encoding of the v2 runtime file (feature
//! `runtime-bin`).
//!
//! It carries exactly the data of [`v2::RuntimeFile`] (rig, clips, atlas, hot-reload IDs): decoding
//! produces that structure, which then goes through the same validation as JSON
//! ([`v2::from_runtime_file`]), so a rig loaded from either form is identical. Encoder and
//! decoder live together here (and not in `petunia_format`, which owns the authoring RON project
//! format and has no runtime types) so they cannot drift apart; `petunia_bake` calls the encoder.
//!
//! # Layout (all integers little-endian)
//!
//! ```text
//! header (16 bytes)
//!   magic        4   "PTNB"
//!   major        u16 binary major version (equals the runtime format major, 2)
//!   minor        u16 equals the runtime format minor the writer produced (2.2 -> 2)
//!   flags        u32 bit 0: ids section present; bit 1: bone_ids section present
//!   total_len    u32 length of the whole file in bytes, header included
//! sections, in strictly increasing tag order
//!   tag          u8
//!   len          u32 payload length
//!   payload      len bytes, consumed exactly
//! ```
//!
//! | tag | section | content |
//! |-----|---------|---------|
//! | 1 | strings | `count`, then per string `len` + UTF-8 bytes. Every other string is a `uvarint` index into this table |
//! | 2 | atlas | pages (path), regions (`page`, `rect[4]`, `rotated`, `trim_offset[2]` zigzag, `original_size[2]`) |
//! | 3 | rig | name, pixels per unit, bones, slots, attachments, draw order, constraints, events, masks, default skin, skins |
//! | 4 | clips | clips with all track kinds |
//! | 5 | ids | eight lists (bones, slots, attachments, constraints, skins, masks, events, clips): `count` + 8-byte IDs |
//! | 6 | bone ids | `count` + 8-byte IDs (the old bone-only table) |
//!
//! Sections 1 to 4 are required. Unknown tags of 32 or more are skipped (a later minor version
//! may add sections); other unknown tags are an error.
//!
//! Primitive encodings: `uvarint` is LEB128 (at most 10 bytes), signed values are zigzag
//! `uvarint`s, floats are IEEE-754 `f32` bits, indices are `uvarint`s, optional indices are
//! `uvarint(index + 1)` with 0 for none. A transform is a presence byte (bit per field in the
//! order x, y, rotation, scale x, scale y, shear x, shear y) followed by the fields that differ
//! from `0, 0, 0, 1, 1, 0, 0`. A key is `time` (zigzag), a meta byte (bits 0-1 curve, bit 2 in
//! handle, bit 3 out handle), the value, then the handles that are present.
//!
//! # Robustness
//!
//! [`decode_file`] never panics and never allocates more than the input justifies: every count is
//! checked against the bytes that remain (each element needs at least a known number of bytes)
//! and vectors grow as elements are actually read. Sizes, counts and indices that do not fit
//! their type, truncated sections, trailing bytes and invalid UTF-8 are errors.

use std::collections::BTreeMap;

use super::v1::{self, Curve, FormatError, bad};
use super::v2::{
    self, Atlas, AtlasPage, AtlasRegion, Attachment, AttachmentKind, AttachmentTrack, Blend, Bone,
    BoneTrack, CelTrack, Channel, ChannelTrack, Clip, ColorTrack, Constraint, DeformTrack, Event,
    EventDef, FlagsTrack, IdTable, Inherit, Key, MaskDef, RuntimeFile, ScalarTrack,
    SkinAttachmentDef, SkinDef, Slot, Xform,
};
use crate::runtime::{CompiledClip, CompiledRig};

pub const MAGIC: [u8; 4] = *b"PTNB";
/// Binary major version: the runtime format major it encodes.
pub const MAJOR: u16 = v2::MAJOR;
/// Binary minor version: the runtime format minor it encodes.
pub const MINOR: u16 = v2::MINOR;

const HEADER_LEN: usize = 16;
const SEC_STRINGS: u8 = 1;
const SEC_ATLAS: u8 = 2;
const SEC_RIG: u8 = 3;
const SEC_CLIPS: u8 = 4;
const SEC_IDS: u8 = 5;
const SEC_BONE_IDS: u8 = 6;
/// Section tags from here on are skippable extensions.
const SEC_SKIPPABLE: u8 = 32;
const FLAG_IDS: u32 = 1;
const FLAG_BONE_IDS: u32 = 2;

/// Vectors are never pre-sized past this many elements: corrupt counts must not buy memory.
const PREALLOC: usize = 256;

// ------------------------------------------------------------------ encoder

#[derive(Default)]
struct Strings {
    list: Vec<String>,
    index: BTreeMap<String, u32>,
}

struct Enc {
    b: Vec<u8>,
    strs: Strings,
}

impl Enc {
    fn u8(&mut self, v: u8) {
        self.b.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.b.push(v as u8);
    }
    fn uv(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.b.push((v as u8 & 0x7f) | 0x80);
            v >>= 7;
        }
        self.b.push(v as u8);
    }
    fn iv(&mut self, v: i64) {
        self.uv(((v << 1) ^ (v >> 63)) as u64);
    }
    fn f32(&mut self, v: f32) {
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    fn f2(&mut self, v: &[f32; 2]) {
        v.iter().for_each(|c| self.f32(*c));
    }
    fn len(&mut self, n: usize) {
        self.uv(n as u64);
    }
    fn opt(&mut self, v: Option<u16>) {
        self.uv(v.map_or(0, |v| v as u64 + 1));
    }
    fn str(&mut self, s: &str) {
        let next = self.strs.list.len() as u32;
        let i = *self.strs.index.entry(s.to_string()).or_insert(next);
        if i == next {
            self.strs.list.push(s.to_string());
        }
        self.uv(i as u64);
    }
    fn u16s(&mut self, v: &[u16]) {
        self.len(v.len());
        v.iter().for_each(|i| self.uv(*i as u64));
    }
    fn section(&mut self, f: impl FnOnce(&mut Enc)) -> Vec<u8> {
        let saved = std::mem::take(&mut self.b);
        f(self);
        std::mem::replace(&mut self.b, saved)
    }

    fn xform(&mut self, t: &Xform) {
        let fields = [
            t.x, t.y, t.rotation, t.scale_x, t.scale_y, t.shear_x, t.shear_y,
        ];
        let defaults = [0.0f32, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0];
        let mut mask = 0u8;
        for (i, (f, d)) in fields.iter().zip(&defaults).enumerate() {
            if f.to_bits() != d.to_bits() {
                mask |= 1 << i;
            }
        }
        self.u8(mask);
        for (i, f) in fields.iter().enumerate() {
            if mask & (1 << i) != 0 {
                self.f32(*f);
            }
        }
    }

    fn key<T>(&mut self, k: &Key<T>, value: impl FnOnce(&mut Enc, &T)) {
        self.iv(k.time);
        let curve = match k.curve {
            Curve::Stepped => 0u8,
            Curve::Linear => 1,
            Curve::Bezier => 2,
        };
        self.u8(curve | (k.in_handle.is_some() as u8) << 2 | (k.out_handle.is_some() as u8) << 3);
        value(self, &k.value);
        for h in [&k.in_handle, &k.out_handle].into_iter().flatten() {
            self.f2(h);
        }
    }

    fn keys<T>(&mut self, keys: &[Key<T>], mut value: impl FnMut(&mut Enc, &T)) {
        self.len(keys.len());
        for k in keys {
            self.key(k, &mut value);
        }
    }

    fn mesh_kind(&mut self, kind: &AttachmentKind) {
        match kind {
            AttachmentKind::Sprite { region, pivot } => {
                self.u8(0);
                self.uv(*region as u64);
                self.f2(pivot);
            }
            AttachmentKind::Sequence { cels } => {
                self.u8(1);
                self.len(cels.len());
                for c in cels {
                    self.uv(c.region as u64);
                    self.f2(&c.offset);
                }
            }
            AttachmentKind::Mesh {
                region,
                vertices,
                uvs,
                indices,
                hull,
                bind_bones,
                bind_mats,
                weights,
            } => {
                self.u8(2);
                self.uv(*region as u64);
                self.len(vertices.len());
                vertices.iter().for_each(|v| self.f2(v));
                self.len(uvs.len());
                uvs.iter().for_each(|v| self.f2(v));
                self.len(indices.len());
                indices.iter().for_each(|i| self.uv(*i as u64));
                self.uv(*hull as u64);
                self.u16s(bind_bones);
                self.len(bind_mats.len());
                bind_mats.iter().flatten().for_each(|f| self.f32(*f));
                self.len(weights.len());
                for w in weights {
                    self.len(w.len());
                    for (b, x) in w {
                        self.uv(*b as u64);
                        self.f32(*x);
                    }
                }
            }
            AttachmentKind::Hitbox { name, points } => {
                self.u8(3);
                self.str(name);
                self.len(points.len());
                points.iter().for_each(|p| self.f2(p));
            }
        }
    }

    fn constraint(&mut self, c: &Constraint) {
        match c {
            Constraint::TwoBoneIk {
                name,
                parent,
                child,
                target,
                mix,
                softness,
                bend_positive,
                compress,
                stretch,
            } => {
                self.u8(0);
                self.str(name);
                for b in [parent, child, target] {
                    self.uv(*b as u64);
                }
                self.f32(*mix);
                self.f32(*softness);
                self.u8(*bend_positive as u8 | (*compress as u8) << 1 | (*stretch as u8) << 2);
            }
            Constraint::Fabrik {
                name,
                chain,
                target,
                iterations,
                tolerance,
                mix,
                stretch,
            } => {
                self.u8(1);
                self.str(name);
                self.u16s(chain);
                self.uv(*target as u64);
                self.uv(*iterations as u64);
                self.f32(*tolerance);
                self.f32(*mix);
                self.bool(*stretch);
            }
            Constraint::Transform {
                name,
                bones,
                target,
                mix,
                offset,
                local,
            } => {
                self.u8(2);
                self.str(name);
                self.u16s(bones);
                self.uv(*target as u64);
                mix.iter().chain(offset).for_each(|f| self.f32(*f));
                self.bool(*local);
            }
        }
    }

    fn rig(&mut self, r: &v2::Rig) {
        self.str(&r.name);
        self.f32(r.pixels_per_unit);
        self.len(r.bones.len());
        for b in &r.bones {
            self.str(&b.name);
            self.opt(b.parent);
            self.xform(&b.rest);
            self.f32(b.length);
            self.u8(inherit_tag(b.inherit));
        }
        self.len(r.slots.len());
        for s in &r.slots {
            self.str(&s.name);
            self.uv(s.bone as u64);
            self.opt(s.default_attachment);
            s.color.iter().for_each(|c| self.f32(*c));
            self.u8(blend_tag(s.blend));
            self.f32(s.group_alpha);
            self.bool(s.clip);
            self.opt(s.clip_base);
        }
        self.len(r.attachments.len());
        for a in &r.attachments {
            self.uv(a.slot as u64);
            self.xform(&a.transform);
            self.mesh_kind(&a.kind);
        }
        self.u16s(&r.draw_order);
        self.len(r.constraints.len());
        r.constraints.iter().for_each(|c| self.constraint(c));
        self.len(r.events.len());
        for e in &r.events {
            self.str(&e.name);
            self.iv(e.int as i64);
            self.f32(e.float);
            self.str(&e.string);
        }
        self.len(r.masks.len());
        for m in &r.masks {
            self.str(&m.name);
            self.u16s(&m.bones);
        }
        self.str(&r.default_skin);
        self.len(r.skins.len());
        for s in &r.skins {
            self.str(&s.name);
            self.len(s.attachments.len());
            for a in &s.attachments {
                self.uv(a.attachment as u64);
                self.xform(&a.transform);
                self.mesh_kind(&a.kind);
            }
        }
    }

    fn clip(&mut self, c: &Clip) {
        self.str(&c.name);
        self.iv(c.duration);
        self.bool(c.looping);
        self.len(c.bone_tracks.len());
        for t in &c.bone_tracks {
            self.uv(t.bone as u64);
            self.u8(bone_channel_tag(t.channel));
            self.keys(&t.keys, |e, v| e.f32(*v));
        }
        self.len(c.attachment_tracks.len());
        for t in &c.attachment_tracks {
            self.uv(t.slot as u64);
            self.keys(&t.keys, |e, v| e.opt(*v));
        }
        self.len(c.color_tracks.len());
        for t in &c.color_tracks {
            self.uv(t.slot as u64);
            self.keys(&t.keys, |e, v| v.iter().for_each(|c| e.f32(*c)));
        }
        self.len(c.cel_tracks.len());
        for t in &c.cel_tracks {
            self.uv(t.slot as u64);
            self.uv(t.attachment as u64);
            self.keys(&t.keys, |e, v| e.iv(*v as i64));
        }
        self.len(c.deform_tracks.len());
        for t in &c.deform_tracks {
            self.uv(t.slot as u64);
            self.uv(t.attachment as u64);
            self.keys(&t.keys, |e, v| {
                e.len(v.len());
                v.iter().for_each(|p| e.f2(p));
            });
        }
        for tracks in [&c.ik_mix_tracks, &c.ik_softness_tracks] {
            self.len(tracks.len());
            for t in tracks {
                self.uv(t.constraint as u64);
                self.keys(&t.keys, |e, v| e.f32(*v));
            }
        }
        self.len(c.ik_flags_tracks.len());
        for t in &c.ik_flags_tracks {
            self.uv(t.constraint as u64);
            self.keys(&t.keys, |e, v| {
                e.u8(v.bend_positive as u8 | (v.compress as u8) << 1 | (v.stretch as u8) << 2)
            });
        }
        self.len(c.constraint_channel_tracks.len());
        for t in &c.constraint_channel_tracks {
            self.uv(t.constraint as u64);
            self.u8(channel_tag(t.channel));
            self.keys(&t.keys, |e, v| e.f32(*v));
        }
        self.keys(&c.draw_order, |e, v| {
            e.len(v.len());
            for [slot, offset] in v {
                e.iv(*slot as i64);
                e.iv(*offset as i64);
            }
        });
        self.len(c.events.len());
        for ev in &c.events {
            self.iv(ev.time);
            self.str(&ev.name);
            self.iv(ev.int as i64);
            self.f32(ev.float);
            self.str(&ev.string);
        }
    }

    fn atlas(&mut self, a: &Atlas) {
        self.len(a.pages.len());
        a.pages.iter().for_each(|p| self.str(&p.image_path));
        self.len(a.regions.len());
        for r in &a.regions {
            self.uv(r.page as u64);
            r.rect.iter().for_each(|v| self.uv(*v as u64));
            self.bool(r.rotated);
            r.trim_offset.iter().for_each(|v| self.iv(*v as i64));
            r.original_size.iter().for_each(|v| self.uv(*v as u64));
        }
    }
}

fn hex_ids(list: &[String]) -> Vec<u64> {
    // A well-formed table (checked on load) only; a malformed ID of a hand-built file becomes 0,
    // which the decoder then rejects.
    list.iter()
        .map(|s| v2::id_from_hex(s).unwrap_or(0))
        .collect()
}

/// Encode a runtime file. The result decodes ([`decode_file`]) to an equal file.
///
/// # Panics
///
/// If the encoding would not fit the 32-bit lengths of the format (4 GiB).
pub fn encode_file(f: &RuntimeFile) -> Vec<u8> {
    let mut e = Enc {
        b: Vec::new(),
        strs: Strings::default(),
    };
    // Strings are interned while the other sections are written, then written first.
    let atlas = e.section(|e| e.atlas(&f.atlas));
    let rig = e.section(|e| e.rig(&f.rig));
    let clips = e.section(|e| {
        e.len(f.clips.len());
        f.clips.iter().for_each(|c| e.clip(c));
    });
    let strings = e.section(|e| {
        let list = std::mem::take(&mut e.strs.list);
        e.len(list.len());
        for s in &list {
            e.len(s.len());
            e.b.extend_from_slice(s.as_bytes());
        }
    });
    let ids = f.ids.as_ref().map(|t| {
        e.section(|e| {
            for list in [
                &t.bones,
                &t.slots,
                &t.attachments,
                &t.constraints,
                &t.skins,
                &t.masks,
                &t.events,
                &t.clips,
            ] {
                let ids = hex_ids(list);
                e.len(ids.len());
                ids.iter()
                    .for_each(|i| e.b.extend_from_slice(&i.to_le_bytes()));
            }
        })
    });
    let bone_ids = f.bone_ids.as_ref().map(|l| {
        e.section(|e| {
            let ids = hex_ids(l);
            e.len(ids.len());
            ids.iter()
                .for_each(|i| e.b.extend_from_slice(&i.to_le_bytes()));
        })
    });
    let mut flags = 0u32;
    if ids.is_some() {
        flags |= FLAG_IDS;
    }
    if bone_ids.is_some() {
        flags |= FLAG_BONE_IDS;
    }
    let sections: Vec<(u8, Vec<u8>)> = [
        Some((SEC_STRINGS, strings)),
        Some((SEC_ATLAS, atlas)),
        Some((SEC_RIG, rig)),
        Some((SEC_CLIPS, clips)),
        ids.map(|b| (SEC_IDS, b)),
        bone_ids.map(|b| (SEC_BONE_IDS, b)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let total = HEADER_LEN + sections.iter().map(|(_, b)| 5 + b.len()).sum::<usize>();
    let total32 = u32::try_from(total).expect("runtime binary fits in 4 GiB");
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&f.format_version.0.to_le_bytes());
    out.extend_from_slice(&f.format_version.1.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&total32.to_le_bytes());
    for (tag, body) in &sections {
        out.push(*tag);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
    }
    out
}

/// Encode a compiled rig and clips (the binary counterpart of [`v2::to_runtime_file`]).
pub fn encode(rig: &CompiledRig, clips: &[CompiledClip], atlas: Atlas, with_ids: bool) -> Vec<u8> {
    encode_file(&v2::to_runtime_file(rig, clips, atlas, with_ids))
}

/// Like [`encode`], with the clips' stable IDs (see [`v2::to_runtime_file_with_clip_ids`]).
pub fn encode_with_clip_ids(
    rig: &CompiledRig,
    clips: &[CompiledClip],
    clip_ids: &[u64],
    atlas: Atlas,
    with_ids: bool,
) -> Vec<u8> {
    encode_file(&v2::to_runtime_file_with_clip_ids(
        rig, clips, clip_ids, atlas, with_ids,
    ))
}

// ------------------------------------------------------------------ enum tags

fn inherit_tag(i: Inherit) -> u8 {
    match i {
        Inherit::Normal => 0,
        Inherit::OnlyTranslation => 1,
        Inherit::NoRotationOrReflection => 2,
        Inherit::NoScale => 3,
        Inherit::NoScaleOrReflection => 4,
    }
}
fn inherit_from_tag(t: u8) -> Result<Inherit, FormatError> {
    Ok(match t {
        0 => Inherit::Normal,
        1 => Inherit::OnlyTranslation,
        2 => Inherit::NoRotationOrReflection,
        3 => Inherit::NoScale,
        4 => Inherit::NoScaleOrReflection,
        _ => return bad("binary: unknown inherit mode"),
    })
}
fn blend_tag(b: Blend) -> u8 {
    match b {
        Blend::Normal => 0,
        Blend::Additive => 1,
        Blend::Multiply => 2,
        Blend::Screen => 3,
    }
}
fn blend_from_tag(t: u8) -> Result<Blend, FormatError> {
    Ok(match t {
        0 => Blend::Normal,
        1 => Blend::Additive,
        2 => Blend::Multiply,
        3 => Blend::Screen,
        _ => return bad("binary: unknown blend mode"),
    })
}
fn bone_channel_tag(c: v1::Channel) -> u8 {
    match c {
        v1::Channel::X => 0,
        v1::Channel::Y => 1,
        v1::Channel::Rotation => 2,
        v1::Channel::ScaleX => 3,
        v1::Channel::ScaleY => 4,
        v1::Channel::ShearX => 5,
        v1::Channel::ShearY => 6,
    }
}
fn bone_channel_from_tag(t: u8) -> Result<v1::Channel, FormatError> {
    Ok(match t {
        0 => v1::Channel::X,
        1 => v1::Channel::Y,
        2 => v1::Channel::Rotation,
        3 => v1::Channel::ScaleX,
        4 => v1::Channel::ScaleY,
        5 => v1::Channel::ShearX,
        6 => v1::Channel::ShearY,
        _ => return bad("binary: unknown bone channel"),
    })
}
fn channel_tag(c: Channel) -> u8 {
    match c {
        Channel::Mix => 0,
        Channel::Rotate => 1,
        Channel::X => 2,
        Channel::Y => 3,
        Channel::ScaleX => 4,
        Channel::ScaleY => 5,
        Channel::ShearY => 6,
    }
}
fn channel_from_tag(t: u8) -> Result<Channel, FormatError> {
    Ok(match t {
        0 => Channel::Mix,
        1 => Channel::Rotate,
        2 => Channel::X,
        3 => Channel::Y,
        4 => Channel::ScaleX,
        5 => Channel::ScaleY,
        6 => Channel::ShearY,
        _ => return bad("binary: unknown constraint channel"),
    })
}

// ------------------------------------------------------------------ decoder

/// A cursor over one section. Every read is bounds-checked.
struct Rd<'a> {
    b: &'a [u8],
    strs: &'a [String],
}

fn trunc<T>() -> Result<T, FormatError> {
    bad("binary: truncated data")
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], FormatError> {
        if n > self.b.len() {
            return trunc();
        }
        let (head, tail) = self.b.split_at(n);
        self.b = tail;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, FormatError> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, FormatError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => bad("binary: invalid boolean"),
        }
    }
    fn uv(&mut self) -> Result<u64, FormatError> {
        let mut v = 0u64;
        for i in 0..10 {
            let byte = self.u8()?;
            if i == 9 && byte > 1 {
                return bad("binary: varint overflows 64 bits");
            }
            v |= ((byte & 0x7f) as u64) << (7 * i);
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        bad("binary: varint is too long")
    }
    fn iv(&mut self) -> Result<i64, FormatError> {
        let v = self.uv()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }
    fn u16(&mut self) -> Result<u16, FormatError> {
        u16::try_from(self.uv()?).or_else(|_| bad("binary: index does not fit 16 bits"))
    }
    fn u32(&mut self) -> Result<u32, FormatError> {
        u32::try_from(self.uv()?).or_else(|_| bad("binary: value does not fit 32 bits"))
    }
    fn i32(&mut self) -> Result<i32, FormatError> {
        i32::try_from(self.iv()?).or_else(|_| bad("binary: value does not fit 32 bits"))
    }
    fn f32(&mut self) -> Result<f32, FormatError> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f2(&mut self) -> Result<[f32; 2], FormatError> {
        Ok([self.f32()?, self.f32()?])
    }
    fn opt(&mut self) -> Result<Option<u16>, FormatError> {
        match self.uv()? {
            0 => Ok(None),
            v => u16::try_from(v - 1)
                .map(Some)
                .or_else(|_| bad("binary: index does not fit 16 bits")),
        }
    }
    /// A element count, checked against the bytes left: each element takes at least `min_bytes`.
    fn count(&mut self, min_bytes: usize) -> Result<usize, FormatError> {
        let n = self.uv()?;
        let fits = usize::try_from(n).ok().filter(|n| {
            n.checked_mul(min_bytes.max(1))
                .is_some_and(|b| b <= self.b.len())
        });
        match fits {
            Some(n) => Ok(n),
            None => bad("binary: element count exceeds the remaining data"),
        }
    }
    fn str(&mut self) -> Result<String, FormatError> {
        let i = self.uv()?;
        match usize::try_from(i).ok().and_then(|i| self.strs.get(i)) {
            Some(s) => Ok(s.clone()),
            None => bad("binary: string index out of range"),
        }
    }
    /// Read `n` elements; the vector grows with the data actually read.
    fn list<T>(
        &mut self,
        min_bytes: usize,
        mut item: impl FnMut(&mut Self) -> Result<T, FormatError>,
    ) -> Result<Vec<T>, FormatError> {
        let n = self.count(min_bytes)?;
        let mut v = Vec::with_capacity(n.min(PREALLOC));
        for _ in 0..n {
            v.push(item(self)?);
        }
        Ok(v)
    }
    fn u16s(&mut self) -> Result<Vec<u16>, FormatError> {
        self.list(1, Rd::u16)
    }
    fn done(&self) -> Result<(), FormatError> {
        if self.b.is_empty() {
            Ok(())
        } else {
            bad("binary: trailing bytes in a section")
        }
    }

    fn xform(&mut self) -> Result<Xform, FormatError> {
        let mask = self.u8()?;
        if mask & 0x80 != 0 {
            return bad("binary: invalid transform mask");
        }
        let mut f = [0.0f32, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0];
        for (i, v) in f.iter_mut().enumerate() {
            if mask & (1 << i) != 0 {
                *v = self.f32()?;
            }
        }
        Ok(Xform {
            x: f[0],
            y: f[1],
            rotation: f[2],
            scale_x: f[3],
            scale_y: f[4],
            shear_x: f[5],
            shear_y: f[6],
        })
    }

    fn key<T>(
        &mut self,
        value: &mut impl FnMut(&mut Self) -> Result<T, FormatError>,
    ) -> Result<Key<T>, FormatError> {
        let time = self.iv()?;
        let meta = self.u8()?;
        let curve = match meta & 3 {
            0 => Curve::Stepped,
            1 => Curve::Linear,
            2 => Curve::Bezier,
            _ => return bad("binary: unknown curve"),
        };
        if meta & 0xf0 != 0 {
            return bad("binary: invalid key flags");
        }
        let value = value(self)?;
        let in_handle = if meta & 4 != 0 {
            Some(self.f2()?)
        } else {
            None
        };
        let out_handle = if meta & 8 != 0 {
            Some(self.f2()?)
        } else {
            None
        };
        Ok(Key {
            time,
            value,
            curve,
            in_handle,
            out_handle,
        })
    }

    /// `value_min` is the fewest bytes a value takes.
    fn keys<T>(
        &mut self,
        value_min: usize,
        mut value: impl FnMut(&mut Self) -> Result<T, FormatError>,
    ) -> Result<Vec<Key<T>>, FormatError> {
        let n = self.count(2 + value_min)?;
        let mut v = Vec::with_capacity(n.min(PREALLOC));
        for _ in 0..n {
            v.push(self.key(&mut value)?);
        }
        Ok(v)
    }

    fn kind(&mut self) -> Result<AttachmentKind, FormatError> {
        Ok(match self.u8()? {
            0 => AttachmentKind::Sprite {
                region: self.u32()?,
                pivot: self.f2()?,
            },
            1 => AttachmentKind::Sequence {
                cels: self.list(9, |r| {
                    Ok(v1::Cel {
                        region: r.u32()?,
                        offset: r.f2()?,
                    })
                })?,
            },
            2 => {
                let region = self.u32()?;
                let vertices = self.list(8, Rd::f2)?;
                let uvs = self.list(8, Rd::f2)?;
                let indices = self.list(1, Rd::u32)?;
                let hull = self.u32()?;
                let bind_bones = self.u16s()?;
                let bind_mats = self.list(24, |r| {
                    let mut m = [0.0f32; 6];
                    for c in &mut m {
                        *c = r.f32()?;
                    }
                    Ok(m)
                })?;
                let weights = self.list(1, |r| r.list(5, |r| Ok((r.u16()?, r.f32()?))))?;
                AttachmentKind::Mesh {
                    region,
                    vertices,
                    uvs,
                    indices,
                    hull,
                    bind_bones,
                    bind_mats,
                    weights,
                }
            }
            3 => AttachmentKind::Hitbox {
                name: self.str()?,
                points: self.list(8, Rd::f2)?,
            },
            _ => return bad("binary: unknown attachment kind"),
        })
    }

    fn constraint(&mut self) -> Result<Constraint, FormatError> {
        Ok(match self.u8()? {
            0 => {
                let name = self.str()?;
                let (parent, child, target) = (self.u16()?, self.u16()?, self.u16()?);
                let (mix, softness) = (self.f32()?, self.f32()?);
                let f = self.u8()?;
                if f & !7 != 0 {
                    return bad("binary: invalid constraint flags");
                }
                Constraint::TwoBoneIk {
                    name,
                    parent,
                    child,
                    target,
                    mix,
                    softness,
                    bend_positive: f & 1 != 0,
                    compress: f & 2 != 0,
                    stretch: f & 4 != 0,
                }
            }
            1 => Constraint::Fabrik {
                name: self.str()?,
                chain: self.u16s()?,
                target: self.u16()?,
                iterations: self.u32()?,
                tolerance: self.f32()?,
                mix: self.f32()?,
                stretch: self.bool()?,
            },
            2 => {
                let name = self.str()?;
                let bones = self.u16s()?;
                let target = self.u16()?;
                let mut mix = [0.0f32; 6];
                let mut offset = [0.0f32; 6];
                for v in mix.iter_mut().chain(offset.iter_mut()) {
                    *v = self.f32()?;
                }
                Constraint::Transform {
                    name,
                    bones,
                    target,
                    mix,
                    offset,
                    local: self.bool()?,
                }
            }
            _ => return bad("binary: unknown constraint kind"),
        })
    }

    fn rig(&mut self) -> Result<v2::Rig, FormatError> {
        let name = self.str()?;
        let pixels_per_unit = self.f32()?;
        let bones = self.list(8, |r| {
            Ok(Bone {
                name: r.str()?,
                parent: r.opt()?,
                rest: r.xform()?,
                length: r.f32()?,
                inherit: inherit_from_tag(r.u8()?)?,
            })
        })?;
        let slots = self.list(24, |r| {
            let name = r.str()?;
            let bone = r.u16()?;
            let default_attachment = r.opt()?;
            let mut color = [0.0f32; 4];
            for c in &mut color {
                *c = r.f32()?;
            }
            Ok(Slot {
                name,
                bone,
                default_attachment,
                color,
                blend: blend_from_tag(r.u8()?)?,
                group_alpha: r.f32()?,
                clip: r.bool()?,
                clip_base: r.opt()?,
            })
        })?;
        let attachments = self.list(3, |r| {
            Ok(Attachment {
                slot: r.u16()?,
                transform: r.xform()?,
                kind: r.kind()?,
            })
        })?;
        let draw_order = self.u16s()?;
        let constraints = self.list(5, Rd::constraint)?;
        let events = self.list(7, |r| {
            Ok(EventDef {
                name: r.str()?,
                int: r.i32()?,
                float: r.f32()?,
                string: r.str()?,
            })
        })?;
        let masks = self.list(2, |r| {
            Ok(MaskDef {
                name: r.str()?,
                bones: r.u16s()?,
            })
        })?;
        let default_skin = self.str()?;
        let skins = self.list(2, |r| {
            Ok(SkinDef {
                name: r.str()?,
                attachments: r.list(3, |r| {
                    Ok(SkinAttachmentDef {
                        attachment: r.u16()?,
                        transform: r.xform()?,
                        kind: r.kind()?,
                    })
                })?,
            })
        })?;
        Ok(v2::Rig {
            name,
            pixels_per_unit,
            bones,
            slots,
            attachments,
            draw_order,
            constraints,
            events,
            masks,
            default_skin,
            skins,
        })
    }

    fn clip(&mut self) -> Result<Clip, FormatError> {
        let name = self.str()?;
        let duration = self.iv()?;
        let looping = self.bool()?;
        let bone_tracks = self.list(3, |r| {
            Ok(BoneTrack {
                bone: r.u16()?,
                channel: bone_channel_from_tag(r.u8()?)?,
                keys: r.keys(4, Rd::f32)?,
            })
        })?;
        let attachment_tracks = self.list(2, |r| {
            Ok(AttachmentTrack {
                slot: r.u16()?,
                keys: r.keys(1, Rd::opt)?,
            })
        })?;
        let color_tracks = self.list(2, |r| {
            Ok(ColorTrack {
                slot: r.u16()?,
                keys: r.keys(16, |r| {
                    let mut c = [0.0f32; 4];
                    for v in &mut c {
                        *v = r.f32()?;
                    }
                    Ok(c)
                })?,
            })
        })?;
        let cel_tracks = self.list(3, |r| {
            Ok(CelTrack {
                slot: r.u16()?,
                attachment: r.u16()?,
                keys: r.keys(1, Rd::i32)?,
            })
        })?;
        let deform_tracks = self.list(3, |r| {
            Ok(DeformTrack {
                slot: r.u16()?,
                attachment: r.u16()?,
                keys: r.keys(1, |r| r.list(8, Rd::f2))?,
            })
        })?;
        let mut scalar = || -> Result<Vec<ScalarTrack>, FormatError> {
            self.list(2, |r| {
                Ok(ScalarTrack {
                    constraint: r.u16()?,
                    keys: r.keys(4, Rd::f32)?,
                })
            })
        };
        let ik_mix_tracks = scalar()?;
        let ik_softness_tracks = scalar()?;
        let ik_flags_tracks = self.list(2, |r| {
            Ok(FlagsTrack {
                constraint: r.u16()?,
                keys: r.keys(1, |r| {
                    let f = r.u8()?;
                    if f & !7 != 0 {
                        return bad("binary: invalid constraint flags");
                    }
                    Ok(v1::Flags {
                        bend_positive: f & 1 != 0,
                        compress: f & 2 != 0,
                        stretch: f & 4 != 0,
                    })
                })?,
            })
        })?;
        let constraint_channel_tracks = self.list(3, |r| {
            Ok(ChannelTrack {
                constraint: r.u16()?,
                channel: channel_from_tag(r.u8()?)?,
                keys: r.keys(4, Rd::f32)?,
            })
        })?;
        let draw_order = self.keys(1, |r| r.list(2, |r| Ok([r.i32()?, r.i32()?])))?;
        let events = self.list(8, |r| {
            Ok(Event {
                time: r.iv()?,
                name: r.str()?,
                int: r.i32()?,
                float: r.f32()?,
                string: r.str()?,
            })
        })?;
        Ok(Clip {
            name,
            duration,
            looping,
            bone_tracks,
            attachment_tracks,
            color_tracks,
            cel_tracks,
            deform_tracks,
            ik_mix_tracks,
            ik_softness_tracks,
            ik_flags_tracks,
            constraint_channel_tracks,
            draw_order,
            events,
        })
    }

    fn atlas(&mut self) -> Result<Atlas, FormatError> {
        let pages = self.list(1, |r| {
            Ok(AtlasPage {
                image_path: r.str()?,
            })
        })?;
        let regions = self.list(10, |r| {
            let page = r.u32()?;
            let rect = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
            let rotated = r.bool()?;
            let trim_offset = [r.i32()?, r.i32()?];
            let original_size = [r.u32()?, r.u32()?];
            Ok(AtlasRegion {
                page,
                rect,
                rotated,
                trim_offset,
                original_size,
            })
        })?;
        Ok(Atlas { pages, regions })
    }

    fn ids(&mut self) -> Result<Vec<String>, FormatError> {
        self.list(8, |r| {
            let b = r.take(8)?;
            let v = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            if v == 0 {
                return bad("binary: an ID is zero");
            }
            Ok(v2::id_to_hex(v))
        })
    }
}

/// Parse a binary runtime file into its transfer structure (no semantic validation: pass the
/// result to [`v2::from_runtime_file`], or use [`load_bin`]).
pub fn decode_file(bytes: &[u8]) -> Result<RuntimeFile, FormatError> {
    if bytes.len() < HEADER_LEN {
        return trunc();
    }
    if bytes[..4] != MAGIC {
        return bad("binary: bad magic (not a Petunia runtime binary)");
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at =
        |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let (major, minor) = (u16_at(4), u16_at(6));
    if major != MAJOR {
        return Err(FormatError::UnsupportedMajor {
            found: major,
            supported: MAJOR,
        });
    }
    let flags = u32_at(8);
    if flags & !(FLAG_IDS | FLAG_BONE_IDS) != 0 {
        return bad("binary: unknown header flags");
    }
    if u32_at(12) as usize != bytes.len() {
        return bad("binary: length in the header does not match the data");
    }
    let mut rest = &bytes[HEADER_LEN..];
    let mut strings: Option<Vec<String>> = None;
    let mut atlas = None;
    let mut rig = None;
    let mut clips = None;
    let mut ids = None;
    let mut bone_ids = None;
    let mut last_tag = 0u8;
    while !rest.is_empty() {
        if rest.len() < 5 {
            return trunc();
        }
        let tag = rest[0];
        let len = u32::from_le_bytes([rest[1], rest[2], rest[3], rest[4]]) as usize;
        rest = &rest[5..];
        if len > rest.len() {
            return bad("binary: section length exceeds the data");
        }
        let (body, tail) = rest.split_at(len);
        rest = tail;
        if tag <= last_tag {
            return bad("binary: sections out of order or repeated");
        }
        last_tag = tag;
        if tag >= SEC_SKIPPABLE {
            continue;
        }
        if tag == SEC_STRINGS {
            let mut r = Rd { b: body, strs: &[] };
            let n = r.count(1)?;
            let mut list = Vec::with_capacity(n.min(PREALLOC));
            for _ in 0..n {
                let l = r.count(1)?;
                let s = std::str::from_utf8(r.take(l)?)
                    .or_else(|_| bad("binary: string is not valid UTF-8"))?;
                list.push(s.to_string());
            }
            r.done()?;
            strings = Some(list);
            continue;
        }
        let Some(strs) = strings.as_deref() else {
            return bad("binary: the string table must come first");
        };
        let mut r = Rd { b: body, strs };
        match tag {
            SEC_ATLAS => atlas = Some(r.atlas()?),
            SEC_RIG => rig = Some(r.rig()?),
            SEC_CLIPS => clips = Some(r.list(10, Rd::clip)?),
            SEC_IDS => {
                ids = Some(IdTable {
                    bones: r.ids()?,
                    slots: r.ids()?,
                    attachments: r.ids()?,
                    constraints: r.ids()?,
                    skins: r.ids()?,
                    masks: r.ids()?,
                    events: r.ids()?,
                    clips: r.ids()?,
                })
            }
            SEC_BONE_IDS => bone_ids = Some(r.ids()?),
            _ => return bad("binary: unknown section"),
        }
        r.done()?;
    }
    if ids.is_some() != (flags & FLAG_IDS != 0)
        || bone_ids.is_some() != (flags & FLAG_BONE_IDS != 0)
    {
        return bad("binary: header flags do not match the sections");
    }
    let (Some(atlas), Some(rig), Some(clips)) = (atlas, rig, clips) else {
        return bad("binary: a required section is missing");
    };
    Ok(RuntimeFile {
        format_version: (major, minor),
        rig,
        clips,
        atlas,
        bone_ids,
        ids,
    })
}

/// Decode and validate a binary runtime file.
pub fn load_bin(bytes: &[u8]) -> Result<super::Loaded, FormatError> {
    let f = decode_file(bytes)?;
    let (rig, clips) = v2::from_runtime_file(&f)?;
    Ok(super::Loaded {
        rig,
        clips,
        atlas: f.atlas,
        bone_ids: f.bone_ids,
        ids: f.ids,
        major: MAJOR,
    })
}

/// True if `bytes` starts with the binary magic (to pick between JSON and binary loaders).
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC)
}
