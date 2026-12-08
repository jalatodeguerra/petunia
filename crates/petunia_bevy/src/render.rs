//! Rendering: one dynamic `Mesh2d` per slot, drawn with [`PetuniaMaterial`].
//!
//! Every frame, after transforms propagate, the pose is turned into [`DrawSlot`]s (core's
//! evaluate + `skin_slot_mesh`, pixel snapping per attachment) and written into each slot's
//! mesh, material and z. A slot is its own entity because blend mode, atlas page and clip mask are
//! per-draw state in Bevy 2D; draw order is the entities' z.

use std::collections::HashMap;

use bevy::asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path};
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers};
use bevy::image::ImageSampler;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::{
    AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, Extent3d,
    RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, TextureDimension,
    TextureFormat,
};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{
    AlphaMode2d, Material2d, Material2dKey, Material2dPipeline, Material2dPlugin, MeshMaterial2d,
};
use bevy::transform::TransformSystems;
use petunia_core::skeleton::BlendMode;

use crate::PetuniaSystems;
use crate::asset::PetuniaRig;
use crate::clip::{Coverage, rasterize_coverage};
use crate::draw::{DrawSlot, build_draw_list};
use crate::skeleton::PetuniaSkeleton;

/// WGSL source of the fragment shader (exposed so tests can validate it without a GPU).
pub const SHADER_SOURCE: &str = include_str!("petunia.wgsl");

/// Draw order spans this much z in total, so a skeleton stays between its neighbours' z layers.
const Z_SPAN: f32 = 0.9;

/// Uniform data of [`PetuniaMaterial`]; mirrors `Params` in `petunia.wgsl`.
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
/// (see `petunia.wgsl`), with `a` the slot alpha times texture alpha:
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
            AssetPath::from_path_buf(embedded_path!("petunia.wgsl")).with_source("embedded"),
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
        Ok(())
    }
}

/// Draws [`PetuniaSkeleton`]s. Add it after `DefaultPlugins` (or any set that has the 2D render
/// plugins) and [`PetuniaPlugin`](crate::PetuniaPlugin).
pub struct PetuniaRenderPlugin;

impl Plugin for PetuniaRenderPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "petunia.wgsl");
        app.add_plugins(Material2dPlugin::<PetuniaMaterial>::default())
            .add_systems(
                PostUpdate,
                (spawn_visuals, update_visuals)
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

type SpawnQuery<'a> = (
    Entity,
    &'a PetuniaSkeleton,
    Option<&'a PetuniaVisuals>,
    Option<&'a RenderLayers>,
    Option<&'a Children>,
);

fn spawn_visuals(
    mut commands: Commands,
    rigs: Res<Assets<PetuniaRig>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PetuniaMaterial>>,
    skeletons: Query<SpawnQuery>,
) {
    for (entity, sk, visuals, layers, children) in &skeletons {
        let Some(rig) = rigs.get(&sk.rig) else {
            continue;
        };
        let id = sk.rig.id();
        if visuals.is_some_and(|v| v.rig == id) {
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
) {
    for (sk, global, mask_scale, mut visuals) in &mut skeletons {
        let Some(rig) = rigs.get(&sk.rig) else {
            continue;
        };
        let Some(pose) = sk.pose() else {
            continue;
        };
        if visuals.rig != sk.rig.id() || visuals.slots.len() != rig.rig.slots.len() {
            continue;
        }
        let pages = rig.pages_for(sk.skin());
        let page_size = |p: usize| -> Option<[u32; 2]> {
            let img = images.get(pages.get(p)?)?;
            Some([img.width(), img.height()])
        };
        let v = &mut *visuals;
        build_draw_list(
            &rig.rig,
            pose,
            &rig.atlas,
            sk.pixel_snap,
            &page_size,
            &mut v.list,
        );

        // Clip masks: one per base that has clipping layers drawn this frame.
        let bases: Vec<u16> = v.list.iter().filter_map(|d| d.clip_base).collect();
        let mut live_masks: Vec<u16> = Vec::new();
        for base in bases {
            if live_masks.contains(&base) {
                continue;
            }
            live_masks.push(base);
            let Some(bd) = v.list.iter().find(|d| d.slot == base) else {
                v.masks.remove(&base);
                continue;
            };
            let covered = pages
                .get(bd.page)
                .and_then(|h| images.get(h))
                .and_then(|img| {
                    let alpha = texel_alpha(img)?;
                    rasterize_coverage(
                        bd,
                        [img.width(), img.height()],
                        &alpha,
                        mask_scale.map_or(1, |s| s.0),
                    )
                });
            match covered {
                None => {
                    v.masks.remove(&base);
                }
                Some(cov) => match v.masks.get_mut(&base) {
                    Some(cache) if cache.coverage == cov => {}
                    Some(cache) => {
                        if let Some(mut img) = images.get_mut(&cache.image) {
                            *img = mask_image(&cov);
                        }
                        cache.coverage = cov;
                    }
                    None => {
                        let image = images.add(mask_image(&cov));
                        v.masks.insert(
                            base,
                            MaskCache {
                                image,
                                coverage: cov,
                            },
                        );
                    }
                },
            }
        }
        v.masks.retain(|b, _| live_masks.contains(b));

        let inv = global.affine().inverse();
        let row0 = Vec4::new(inv.x_axis.x, inv.y_axis.x, inv.translation.x, 0.0);
        let row1 = Vec4::new(inv.x_axis.y, inv.y_axis.y, inv.translation.y, 0.0);

        let n = v.list.len().max(1) as f32;
        let mut shown = vec![false; v.slots.len()];
        for (rank, item) in v.list.iter().enumerate() {
            let si = item.slot as usize;
            let Some(vis) = v.slots.get_mut(si) else {
                continue;
            };
            // A clipping layer needs its base's mask; without one it draws nothing.
            let mask = match item.clip_base {
                Some(b) => match v.masks.get(&b) {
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
                vis.last = Some(item.clone());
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
                shown[si] = true;
            }
        }
        for (si, vis) in v.slots.iter().enumerate() {
            if !shown[si]
                && let Ok((_, mut visibility)) = slot_q.get_mut(vis.entity)
                && *visibility != Visibility::Hidden
            {
                *visibility = Visibility::Hidden;
            }
        }
    }
}

fn write_mesh(mesh: &mut Mesh, d: &DrawSlot) {
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        d.positions
            .iter()
            .map(|p| [p.x, p.y, 0.0])
            .collect::<Vec<_>>(),
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        d.uvs.iter().map(|u| [u.x, u.y]).collect::<Vec<_>>(),
    );
    // Straight-alpha sRGB tint, used as-is by the shader.
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![d.color; d.positions.len()]);
    mesh.insert_indices(Indices::U32(d.indices.clone()));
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
