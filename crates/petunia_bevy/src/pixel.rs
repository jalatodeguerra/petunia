//! Pixel-perfect mode: render the skeleton to a 1x low-res target and upscale it nearest-neighbour
//! by an integer factor.
//!
//! The same parity rule as the other runtimes applies: one texel of the target is one art pixel,
//! and each attachment origin is snapped to a whole pixel when the mesh is built
//! ([`PetuniaSkeleton::pixel_snap`]). Keep the skeleton entity (and the low-res camera) on whole
//! pixel positions and unscaled, otherwise the snapping is applied before an arbitrary offset.

use bevy::camera::{ClearColorConfig, ImageRenderTarget, RenderTarget, visibility::RenderLayers};
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;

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
    /// The sprite that shows `image` at `scale`x.
    pub canvas: Entity,
}

/// The low-res target texture: nearest-sampled, sRGB, cleared transparent.
pub fn target_image(size: UVec2) -> Image {
    let mut image = Image::new_target_texture(
        size.x.max(1),
        size.y.max(1),
        TextureFormat::Rgba8UnormSrgb,
        None,
    );
    image.sampler = ImageSampler::nearest();
    image
}

/// Spawn the two cameras and the canvas sprite for a pixel-perfect view.
///
/// Content on `settings.layer` renders into a `size` target through `low_res_camera`; the canvas
/// (layer 0, scaled by the integer `scale`) shows it through `screen_camera`. The canvas is drawn
/// in a layer of its own: nothing else on layer 0 is affected.
pub fn spawn_pixel_perfect(
    commands: &mut Commands,
    images: &mut Assets<Image>,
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
            Sprite {
                custom_size: Some((settings.size * settings.scale.max(1)).as_vec2()),
                ..Sprite::from_image(image.clone())
            },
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
