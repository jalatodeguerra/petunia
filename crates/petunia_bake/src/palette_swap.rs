//! Palette swap and quantization on baked images and sheets (feature `paint`).

use petunia_paint::{ColorMapping, Palette, quantize_rgba, swap_colors_rgba, swap_palette_rgba};

use crate::image::Image;
use crate::sheet::SpriteSheet;

impl Image {
    /// Replace pixels equal to entry `i` of `from` with entry `i` of `to`.
    pub fn swap_palette(&mut self, from: &Palette, to: &Palette) {
        swap_palette_rgba(&mut self.data, from, to);
    }

    /// Replace exact colour matches.
    pub fn swap_colors(&mut self, mappings: &[ColorMapping]) {
        swap_colors_rgba(&mut self.data, mappings);
    }

    /// Snap every pixel to the nearest colour of `palette` (alpha is kept).
    pub fn quantize(&mut self, palette: &Palette) {
        quantize_rgba(&mut self.data, palette);
    }
}

impl SpriteSheet {
    /// Palette-swap the sheet image. The atlas is unchanged (only colours move).
    pub fn swap_palette(&mut self, from: &Palette, to: &Palette) {
        self.image.swap_palette(from, to);
    }

    /// A recoloured copy of the sheet image, for exporting a variant next to the original.
    pub fn swapped_image(&self, from: &Palette, to: &Palette) -> Image {
        let mut img = self.image.clone();
        img.swap_palette(from, to);
        img
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{RenderedClip, RenderedFrame, WorldRect};
    use crate::sheet::{Layout, SheetOptions, pack_sheet};
    use petunia_core::time::Ticks;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn swap_on_image_and_sheet() {
        let from = Palette::from_colors("a", &[RED, [0, 255, 0, 255]]);
        let to = Palette::from_colors("b", &[BLUE, [255, 255, 0, 255]]);
        let mut img = Image::solid(2, 2, RED);
        img.swap_palette(&from, &to);
        assert_eq!(img, Image::solid(2, 2, BLUE));

        let clip = RenderedClip {
            name: "idle".into(),
            looping: true,
            frames: vec![RenderedFrame {
                image: Image::solid(4, 4, RED),
                start: Ticks(0),
                end: Ticks::from_ms(100),
            }],
            bounds: WorldRect {
                left: 0,
                top: 4,
                width: 4,
                height: 4,
            },
            scale: 1,
        };
        let opts = SheetOptions {
            layout: Layout::Packed,
            ..Default::default()
        };
        let sheet = pack_sheet(&[clip], &opts).unwrap();
        let swapped = sheet.swapped_image(&from, &to);
        assert_eq!(sheet.image.pixel(0, 0), RED);
        assert_eq!(swapped.pixel(0, 0), BLUE);
        let mut sheet = sheet;
        sheet.swap_palette(&from, &to);
        assert_eq!(sheet.image, swapped);
    }
}
