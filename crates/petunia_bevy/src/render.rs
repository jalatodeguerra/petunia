//! Rendering: one dynamic `Mesh2d` per slot, drawn with [`PetuniaMaterial`].
//!
//! Every frame, after transforms propagate, the pose is turned into [`DrawSlot`]s (core's
//! evaluate + `skin_slot_mesh`, pixel snapping per attachment) and written into each slot's
//! mesh, material and z. A slot is its own entity because blend mode, atlas page and clip mask are
//! per-draw state in Bevy 2D; draw order is the entities' z.

use std::collections::HashMap;

use bevy::asset::{AssetEventSystems, AssetPath, RenderAssetUsages, embedded_asset, embedded_path};
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers};
use bevy::image::ImageSampler;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::{
    AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, Extent3d,
    RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, TextureDimension,
    TextureFormat,
};
use bevy::shader::{ShaderDefVal, ShaderRef};
use bevy::sprite_render::{
    AlphaMode2d, Material2d, Material2dKey, Material2dPipeline, Material2dPlugin, MeshMaterial2d,
};
use bevy::transform::TransformSystems;
use petunia_core::skeleton::BlendMode;

use crate::PetuniaSystems;
use crate::asset::PetuniaRig;
use crate::clip::{Coverage, rasterize_coverage_into};
use crate::draw::{DrawSlot, build_draw_list_with, clip_groups_valid};
use crate::skeleton::PetuniaSkeleton;

/// WGSL source of the fragment shader (exposed so tests can validate it without a GPU).
pub const SHADER_SOURCE: &str = include_str!("petunia.wesl");

/// Draw order spans this much z in total, so a skeleton stays between its neighbours' z layers.
const Z_SPAN: f32 = 0.9;

/// Uniform data of [`PetuniaMaterial`]; mirrors `Params` in `petunia.wesl`.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct PetuniaParams {
    pub blend: u32,
    pub clip: u32,
    pub mask_origin: Vec2,
    pub mask_inv_size: Vec2,
    pub skel_row0: Vec4,
    pub skel_row1: Vec4,
}

/// Blend mode as a hashable pipeline key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PetuniaMaterialKey {
    pub blend: u32,
}

/// A texture region tinted by vertex colour, with Petunia's blend modes and an optional clip mask.
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
#[bind_group_data(PetuniaMaterialKey)]
pub struct PetuniaMaterial {
    #[uniform(0)]
    pub params: PetuniaParams,
    #[texture(1)]
    #[sampler(2)]
    pub texture: Option<Handle<Image>>,
    #[texture(3)]
    #[sampler(4)]
    pub mask: Option<Handle<Image>>,
}

impl From<&PetuniaMaterial> for PetuniaMaterialKey {
    fn from(m: &PetuniaMaterial) -> Self {
        PetuniaMaterialKey {
            blend: m.params.blend,
        }
    }
}

fn blend_code(mode: BlendMode) -> u32 {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Additive => 1,
        BlendMode::Multiply => 2,
        BlendMode::Screen => 3,
    }
}

/// Fixed-function blending for each mode. The fragment shader emits the matching operand
/// (see `petunia.wesl`), with `a` the slot alpha times texture alpha:
/// - normal: `rgb * a + dst * (1 - a)`
/// - additive: `rgb * a + dst`
/// - multiply: `dst * (1 - a + a * rgb)`
/// - screen: `rgb * a + dst * (1 - rgb * a)`
///
/// The alpha channel accumulates coverage (`a + dst_a * (1 - a)`), except multiply, which keeps it.
pub fn blend_state(code: u32) -> BlendState {
    let over_alpha = BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    };
    match code {
        1 => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::SrcAlpha,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: over_alpha,
        },
        2 => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::Dst,
                dst_factor: BlendFactor::Zero,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::Zero,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        },
        3 => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::OneMinusSrc,
                operation: BlendOperation::Add,
            },
            alpha: over_alpha,
        },
        _ => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::SrcAlpha,
                dst_factor: BlendFactor::OneMinusSrcAlpha,
                operation: BlendOperation::Add,
            },
            alpha: over_alpha,
        },
    }
}

impl Material2d for PetuniaMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("petunia.wesl")).with_source("embedded"),
        )
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }

    fn specialize(
        _pipeline: &Material2dPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: Material2dKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(Some(target)) = descriptor
            .fragment
            .as_mut()
            .and_then(|f| f.targets.get_mut(0))
        {
            target.blend = Some(blend_state(key.bind_group_data.blend));
        }
        mark_srgb_output(descriptor);
        Ok(())
    }
}

/// Add the `SRGB_OUTPUT` shader def when the pass target stores sRGB-encoded values: Bevy sets
/// it itself for cameras with `CompositingSpace::Srgb`; this also covers a plain 8-bit UNORM
/// target (the pixel-perfect low-res target), whose bytes are the sRGB-encoded colour that
/// `petunia_bake` composites.
pub fn mark_srgb_output(descriptor: &mut RenderPipelineDescriptor) {
    let Some(fragment) = descriptor.fragment.as_mut() else {
        return;
    };
    let plain8 = matches!(
        fragment.targets.first(),
        Some(Some(t)) if matches!(t.format, TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm)
    );
    let has = fragment
        .shader_defs
        .iter()
        .any(|d| matches!(d, ShaderDefVal::Bool(n, true) if n == SRGB_OUTPUT_DEF));
    if plain8 && !has {
        fragment.shader_defs.push(SRGB_OUTPUT_DEF.into());
    }
}

/// Shader def selecting sRGB-encoded output (see `petunia.wesl`).
pub const SRGB_OUTPUT_DEF: &str = "SRGB_OUTPUT";

/// Draws [`PetuniaSkeleton`]s. Add it after `DefaultPlugins` (or any set that has the 2D render
/// plugins) and [`PetuniaPlugin`](crate::PetuniaPlugin).
pub struct PetuniaRenderPlugin;

impl Plugin for PetuniaRenderPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "petunia.wesl");
        app.add_plugins(Material2dPlugin::<PetuniaMaterial>::default());
        crate::pixel::build(app);
        app.add_systems(
            PostUpdate,
            (
                cleanup_visuals,
                spawn_visuals.after(AssetEventSystems),
                sync_layers,
                update_visuals,
            )
                .chain()
                .in_set(PetuniaSystems::Render)
                .after(TransformSystems::Propagate),
        );
    }
}

/// Texels per skeleton unit for clip masks (`1` = one per art pixel, like the baker).
#[derive(Component, Clone, Copy, Debug)]
pub struct ClipMaskScale(pub u32);

/// One slot's entity and its assets.
struct SlotVisual {
    entity: Entity,
    mesh: Handle<Mesh>,
    material: Handle<PetuniaMaterial>,
    /// Geometry last written to the mesh, to skip identical uploads.
    last: Option<DrawSlot>,
}

struct MaskCache {
    image: Handle<Image>,
    coverage: Coverage,
}

#[derive(Component)]
struct PetuniaVisuals {
    rig: AssetId<PetuniaRig>,
    slots: Vec<SlotVisual>,
    masks: HashMap<u16, MaskCache>,
    list: Vec<DrawSlot>,
}

#[derive(Component)]
struct SlotMarker;

fn empty_mesh() -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<[f32; 3]>::new());
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, Vec::<[f32; 2]>::new());
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, Vec::<[f32; 4]>::new());
    mesh.insert_indices(Indices::U32(Vec::new()));
    mesh
}

/// Despawn the slot entities of visuals whose skeleton component is gone.
fn cleanup_visuals(
    mut commands: Commands,
    orphans: Query<(Entity, &PetuniaVisuals), Without<PetuniaSkeleton>>,
) {
    for (entity, visuals) in &orphans {
        for s in &visuals.slots {
            commands.entity(s.entity).try_despawn();
        }
        commands.entity(entity).remove::<PetuniaVisuals>();
    }
}

type LayersChanged = (With<PetuniaSkeleton>, Changed<RenderLayers>);

/// Keep the slot entities on the skeleton's render layers when they change later.
fn sync_layers(
    mut commands: Commands,
    changed: Query<(&PetuniaVisuals, &RenderLayers), LayersChanged>,
    mut removed: RemovedComponents<RenderLayers>,
    visuals: Query<(&PetuniaVisuals, Has<RenderLayers>), With<PetuniaSkeleton>>,
) {
    for (v, layers) in &changed {
        for s in &v.slots {
            commands.entity(s.entity).try_insert(layers.clone());
        }
    }
    for e in removed.read() {
        if let Ok((v, false)) = visuals.get(e) {
            for s in &v.slots {
                commands.entity(s.entity).remove::<RenderLayers>();
            }
        }
    }
}

type SpawnQuery<'a> = (
    Entity,
    &'a PetuniaSkeleton,
    Option<&'a PetuniaVisuals>,
    Option<&'a RenderLayers>,
    Option<&'a Children>,
);

#[allow(clippy::too_many_arguments)]
fn spawn_visuals(
    mut commands: Commands,
    rigs: Res<Assets<PetuniaRig>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PetuniaMaterial>>,
    skeletons: Query<SpawnQuery>,
    mut asset_events: MessageReader<AssetEvent<PetuniaRig>>,
    mut reloaded: Local<Vec<AssetId<PetuniaRig>>>,
) {
    // Hot reload: the asset id is unchanged, so the event is what says the slots are stale.
    reloaded.clear();
    for e in asset_events.read() {
        if let AssetEvent::Modified { id } = e {
            reloaded.push(*id);
        }
    }
    for (entity, sk, visuals, layers, children) in &skeletons {
        let Some(rig) = rigs.get(&sk.rig) else {
            continue;
        };
        let id = sk.rig.id();
        if visuals.is_some_and(|v| {
            v.rig == id && v.slots.len() == rig.rig.slots.len() && !reloaded.contains(&id)
        }) {
            continue;
        }
        if let (Some(old), Some(children)) = (visuals, children) {
            for s in &old.slots {
                if children.contains(&s.entity) {
                    commands.entity(s.entity).despawn();
                }
            }
        }
        let mut slots = Vec::with_capacity(rig.rig.slots.len());
        for _ in 0..rig.rig.slots.len() {
            let mesh = meshes.add(empty_mesh());
            let material = materials.add(PetuniaMaterial {
                params: PetuniaParams::default(),
                texture: None,
                mask: None,
            });
            let mut e = commands.spawn((
                SlotMarker,
                Mesh2d(mesh.clone()),
                MeshMaterial2d(material.clone()),
                Transform::default(),
                Visibility::Hidden,
                // The mesh changes every frame, so the bounds computed once would go stale.
                NoFrustumCulling,
                ChildOf(entity),
            ));
            if let Some(l) = layers {
                e.insert(l.clone());
            }
            slots.push(SlotVisual {
                entity: e.id(),
                mesh,
                material,
                last: None,
            });
        }
        commands.entity(entity).insert(PetuniaVisuals {
            rig: id,
            slots,
            masks: HashMap::new(),
            list: Vec::new(),
        });
    }
}

fn texel_alpha(image: &Image) -> Option<impl Fn(u32, u32) -> u8 + '_> {
    let data = image.data.as_ref()?;
    let w = image.width() as usize;
    let format = image.texture_descriptor.format;
    if !matches!(
        format,
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb
    ) {
        return None;
    }
    Some(move |x: u32, y: u32| {
        data.get((y as usize * w + x as usize) * 4 + 3)
            .copied()
            .unwrap_or(0)
    })
}

/// Buffers `update_visuals` reuses every frame.
#[derive(Default)]
struct Scratch {
    skin: Vec<glam::Vec2>,
    live_masks: Vec<u16>,
    clip_ok: Vec<bool>,
    shown: Vec<bool>,
    cov: Coverage,
}

#[allow(clippy::too_many_arguments)]
fn update_visuals(
    rigs: Res<Assets<PetuniaRig>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PetuniaMaterial>>,
    mut skeletons: Query<(
        &PetuniaSkeleton,
        &GlobalTransform,
        Option<&ClipMaskScale>,
        &mut PetuniaVisuals,
    )>,
    mut slot_q: Query<(&mut Transform, &mut Visibility), With<SlotMarker>>,
    mut scratch: Local<Scratch>,
) {
    let sc = &mut *scratch;
    for (sk, global, mask_scale, mut visuals) in &mut skeletons {
        let Some(rig) = rigs.get(&sk.rig) else {
            continue;
        };
        let Some(pose) = sk.pose() else {
            continue;
        };
        if visuals.rig != sk.rig.id()
            || visuals.slots.len() != rig.rig.slots.len()
            // A hot-reloaded rig whose pose has not been rebuilt yet.
            || pose.local.len() != rig.rig.bones.len()
            || pose.attachments.len() != rig.rig.slots.len()
        {
            continue;
        }
        let pages = rig.pages.as_slice();
        let page_size = |p: usize| -> Option<[u32; 2]> {
            let img = images.get(pages.get(p)?)?;
            Some([img.width(), img.height()])
        };
        let v = &mut *visuals;
        build_draw_list_with(
            sk.effective_rig(rig),
            pose,
            &rig.atlas,
            sk.pixel_snap,
            &page_size,
            &mut v.list,
            &mut sc.skin,
        );

        // A clipping slot draws only where its base drew, and only if it directly follows the
        // base (or other clipping slots of the same base) in the draw order, like the baker.
        clip_groups_valid(&v.list, &mut sc.clip_ok);

        // Clip masks: one per base that has clipping layers drawn this frame.
        sc.live_masks.clear();
        for (i, d) in v.list.iter().enumerate() {
            let Some(base) = d.clip_base else { continue };
            if !sc.clip_ok[i] || sc.live_masks.contains(&base) {
                continue;
            }
            sc.live_masks.push(base);
            let Some(bd) = v
                .list
                .iter()
                .find(|b| b.slot == base && b.clip_base.is_none())
            else {
                v.masks.remove(&base);
                continue;
            };
            let covered = pages
                .get(bd.page)
                .and_then(|h| images.get(h))
                .is_some_and(|img| {
                    let Some(alpha) = texel_alpha(img) else {
                        warn_once!(
                            "petunia: clipping needs CPU-readable Rgba8 atlas pages, but page {} of rig {:?} is {:?}{}; clipped layers stay hidden",
                            bd.page,
                            rig.rig.name,
                            img.texture_descriptor.format,
                            if img.data.is_none() { " without CPU data" } else { "" },
                        );
                        return false;
                    };
                    rasterize_coverage_into(
                        bd,
                        [img.width(), img.height()],
                        &alpha,
                        mask_scale.map_or(1, |s| s.0),
                        &mut sc.cov,
                    )
                });
            if !covered {
                v.masks.remove(&base);
                continue;
            }
            match v.masks.get_mut(&base) {
                Some(cache) if cache.coverage == sc.cov => {}
                Some(cache) => {
                    cache.coverage.clone_from(&sc.cov);
                    if let Some(mut img) = images.get_mut(&cache.image) {
                        update_mask_image(&mut img, &cache.coverage);
                    }
                }
                None => {
                    let image = images.add(mask_image(&sc.cov));
                    v.masks.insert(
                        base,
                        MaskCache {
                            image,
                            coverage: sc.cov.clone(),
                        },
                    );
                }
            }
        }
        v.masks.retain(|b, _| sc.live_masks.contains(b));

        let inv = global.affine().inverse();
        let row0 = Vec4::new(inv.x_axis.x, inv.y_axis.x, inv.translation.x, 0.0);
        let row1 = Vec4::new(inv.x_axis.y, inv.y_axis.y, inv.translation.y, 0.0);

        let n = v.list.len().max(1) as f32;
        sc.shown.clear();
        sc.shown.resize(v.slots.len(), false);
        for (rank, item) in v.list.iter().enumerate() {
            let si = item.slot as usize;
            let Some(vis) = v.slots.get_mut(si) else {
                continue;
            };
            // A clipping layer needs its base's mask; without one it draws nothing.
            let mask = match item.clip_base {
                Some(b) => match v.masks.get(&b).filter(|_| sc.clip_ok[rank]) {
                    Some(m) => Some(m),
                    None => continue,
                },
                None => None,
            };
            let Some(texture) = pages.get(item.page).cloned() else {
                continue;
            };
            if vis.last.as_ref() != Some(item) {
                if let Some(mut mesh) = meshes.get_mut(&vis.mesh) {
                    write_mesh(&mut mesh, item);
                }
                match &mut vis.last {
                    Some(last) => last.clone_from(item),
                    last => *last = Some(item.clone()),
                }
            }
            let mut params = PetuniaParams {
                blend: blend_code(item.blend),
                clip: 0,
                ..Default::default()
            };
            if let Some(m) = mask {
                let c = &m.coverage;
                let s = c.scale as f32;
                params.clip = 1;
                params.mask_origin = Vec2::new(c.left, c.top);
                params.mask_inv_size = Vec2::new(s / c.width as f32, s / c.height as f32);
                params.skel_row0 = row0;
                params.skel_row1 = row1;
            }
            let mask_handle = mask.map(|m| m.image.clone());
            let differs = materials.get(&vis.material).is_none_or(|cur| {
                cur.params != params
                    || cur.texture.as_ref() != Some(&texture)
                    || cur.mask != mask_handle
            });
            if differs && let Some(mut cur) = materials.get_mut(&vis.material) {
                cur.params = params;
                cur.texture = Some(texture);
                cur.mask = mask_handle;
            }
            if let Ok((mut tf, mut visibility)) = slot_q.get_mut(vis.entity) {
                tf.translation = Vec3::new(0.0, 0.0, Z_SPAN * (rank as f32 + 1.0) / (n + 1.0));
                if *visibility != Visibility::Inherited {
                    *visibility = Visibility::Inherited;
                }
                sc.shown[si] = true;
            }
        }
        for (si, vis) in v.slots.iter().enumerate() {
            if !sc.shown[si]
                && let Ok((_, mut visibility)) = slot_q.get_mut(vis.entity)
                && *visibility != Visibility::Hidden
            {
                *visibility = Visibility::Hidden;
            }
        }
    }
}

/// Write `d` into the mesh's attribute buffers in place (no reallocation once they have grown).
fn write_mesh(mesh: &mut Mesh, d: &DrawSlot) {
    let n = d.positions.len();
    match mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(v)) => {
            v.clear();
            v.extend(d.positions.iter().map(|p| [p.x, p.y, 0.0]));
        }
        _ => mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            d.positions
                .iter()
                .map(|p| [p.x, p.y, 0.0])
                .collect::<Vec<_>>(),
        ),
    }
    match mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(v)) => {
            v.clear();
            v.extend(d.uvs.iter().map(|u| [u.x, u.y]));
        }
        _ => mesh.insert_attribute(
            Mesh::ATTRIBUTE_UV_0,
            d.uvs.iter().map(|u| [u.x, u.y]).collect::<Vec<_>>(),
        ),
    }
    // Straight-alpha sRGB tint, used as-is by the shader.
    match mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(v)) => {
            v.clear();
            v.resize(n, d.color);
        }
        _ => mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![d.color; n]),
    }
    match mesh.indices_mut() {
        Some(Indices::U32(v)) => {
            v.clear();
            v.extend_from_slice(&d.indices);
        }
        _ => mesh.insert_indices(Indices::U32(d.indices.clone())),
    }
}

fn mask_image(c: &Coverage) -> Image {
    let mut img = Image::new(
        Extent3d {
            width: c.width,
            height: c.height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        c.data.clone(),
        TextureFormat::R8Unorm,
        RenderAssetUsages::default(),
    );
    img.sampler = ImageSampler::nearest();
    img
}

/// Overwrite a mask image with new coverage, reusing its buffer when the size is unchanged.
fn update_mask_image(img: &mut Image, c: &Coverage) {
    match &mut img.data {
        Some(data)
            if img.texture_descriptor.size.width == c.width
                && img.texture_descriptor.size.height == c.height =>
        {
            data.clear();
            data.extend_from_slice(&c.data);
        }
        _ => *img = mask_image(c),
    }
}
