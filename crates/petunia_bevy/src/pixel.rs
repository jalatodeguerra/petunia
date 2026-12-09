//! Pixel-perfect mode: render the skeleton to a 1x low-res target and upscale it nearest-neighbour
//! by an integer factor.
//!
//! The same parity rule as the other runtimes applies: one texel of the target is one art pixel,
//! and each attachment origin is snapped to a whole pixel when the mesh is built
//! ([`PetuniaSkeleton::pixel_snap`]). Keep the skeleton entity (and the low-res camera) on whole
//! pixel positions and unscaled, otherwise the snapping is applied before an arbitrary offset.
//!
//! # Colour
//!
//! The target is a plain `Rgba8Unorm` texture that holds premultiplied, sRGB-encoded colour:
//! the slot shader writes sRGB-encoded values for such targets (`SRGB_OUTPUT`), so the blend
//! modes composite in sRGB space like `petunia_bake`. The canvas is drawn with
//! [`CanvasMaterial`], which un-premultiplies, decodes to linear light for the (sRGB) screen
//! and blends premultiplied (`One, OneMinusSrcAlpha`), so semi-transparent pixels keep their
//! colour instead of being darkened a second time.

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::camera::{ClearColorConfig, ImageRenderTarget, RenderTarget, visibility::RenderLayers};
use bevy::image::ImageSampler;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::{
    AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, RenderPipelineDescriptor,
    SpecializedMeshPipelineError, TextureFormat,
};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{
    AlphaMode2d, Material2d, Material2dKey, Material2dPipeline, Material2dPlugin, MeshMaterial2d,
};

use crate::render::mark_srgb_output;

/// WGSL source of the canvas shader (exposed so tests can validate it without a GPU).
pub const CANVAS_SHADER_SOURCE: &str = include_str!("canvas.wesl");

/// Shows the low-res target on screen: premultiplied colour in, premultiplied blend out.
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct CanvasMaterial {
    #[texture(0)]
    #[sampler(1)]
    pub texture: Handle<Image>,
}

/// The canvas blend: the target holds premultiplied colour, so the source factor is `One`.
pub fn canvas_blend_state() -> BlendState {
    let over = BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    };
    BlendState {
        color: over,
        alpha: over,
    }
}

impl Material2d for CanvasMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("canvas.wesl")).with_source("embedded"),
        )
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }

    fn specialize(
        _pipeline: &Material2dPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: Material2dKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(Some(target)) = descriptor
            .fragment
            .as_mut()
            .and_then(|f| f.targets.get_mut(0))
        {
            target.blend = Some(canvas_blend_state());
        }
        mark_srgb_output(descriptor);
        Ok(())
    }
}

/// Register the canvas material and its shader (called by `PetuniaRenderPlugin`).
pub(crate) fn build(app: &mut App) {
    embedded_asset!(app, "canvas.wesl");
    app.add_plugins(Material2dPlugin::<CanvasMaterial>::default());
}

/// Settings of a pixel-perfect view.
#[derive(Clone, Debug)]
pub struct PixelPerfect {
    /// Size of the low-res target in art pixels.
    pub size: UVec2,
    /// Integer upscale factor of the canvas on screen.
    pub scale: u32,
    /// Render layer that holds the content drawn into the low-res target. Give skeletons (and
    /// anything else for the low-res pass) `RenderLayers::layer(layer)`.
    pub layer: usize,
    /// Background of the low-res target (transparent by default, so the canvas composites).
    pub clear: Color,
}

impl PixelPerfect {
    pub fn new(size: UVec2, scale: u32) -> Self {
        Self {
            size,
            scale,
            layer: 1,
            clear: Color::NONE,
        }
    }

    pub fn layers(&self) -> RenderLayers {
        RenderLayers::layer(self.layer)
    }
}

/// Entities created by [`spawn_pixel_perfect`].
#[derive(Clone, Debug)]
pub struct PixelPerfectView {
    /// The low-res render target.
    pub image: Handle<Image>,
    /// Camera that draws `settings.layer` into `image` (at the world origin; move it by whole
    /// pixels to scroll).
    pub low_res_camera: Entity,
    /// Camera that shows the upscaled canvas on screen.
    pub screen_camera: Entity,
    /// The mesh that shows `image` at `scale`x (a [`CanvasMaterial`] quad).
    pub canvas: Entity,
}

/// The low-res target texture: nearest-sampled `Rgba8Unorm` holding premultiplied sRGB-encoded
/// colour, cleared transparent.
pub fn target_image(size: UVec2) -> Image {
    let mut image = Image::new_target_texture(
        size.x.max(1),
        size.y.max(1),
        TextureFormat::Rgba8Unorm,
        None,
    );
    image.sampler = ImageSampler::nearest();
    image
}

/// Spawn the two cameras and the canvas quad for a pixel-perfect view.
///
/// Content on `settings.layer` renders into a `size` target through `low_res_camera`; the canvas
/// (layer 0, scaled by the integer `scale`) shows it through `screen_camera`. The canvas is drawn
/// in a layer of its own: nothing else on layer 0 is affected.
pub fn spawn_pixel_perfect(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    meshes: &mut Assets<Mesh>,
    canvases: &mut Assets<CanvasMaterial>,
    settings: &PixelPerfect,
) -> PixelPerfectView {
    let image = images.add(target_image(settings.size));
    let low_res_camera = commands
        .spawn((
            Name::new("petunia low-res camera"),
            Camera2d,
            Camera {
                order: -1,
                clear_color: ClearColorConfig::Custom(settings.clear),
                ..default()
            },
            RenderTarget::Image(ImageRenderTarget::from(image.clone())),
            // Anti-aliased triangle edges would blur the pixel grid.
            Msaa::Off,
            settings.layers(),
        ))
        .id();
    let canvas_layer = RenderLayers::layer(0);
    let canvas = commands
        .spawn((
            Name::new("petunia canvas"),
            Mesh2d(meshes.add(Rectangle::from_size(
                (settings.size * settings.scale.max(1)).as_vec2(),
            ))),
            MeshMaterial2d(canvases.add(CanvasMaterial {
                texture: image.clone(),
            })),
            canvas_layer.clone(),
        ))
        .id();
    let screen_camera = commands
        .spawn((
            Name::new("petunia screen camera"),
            Camera2d,
            Camera {
                order: 0,
                ..default()
            },
            canvas_layer,
        ))
        .id();
    PixelPerfectView {
        image,
        low_res_camera,
        screen_camera,
        canvas,
    }
}
