//! Atlas lookup: region index to page pixels, trim and original size.

use petunia_core::runtime_format::v1;

/// One packed image. `rect` is in page pixels (origin top-left, Y down).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Region {
    pub page: usize,
    /// `[x, y, w, h]` of the stored (trimmed) pixels on the page.
    pub rect: [u32; 4],
    /// Offset of the stored rect inside the original, untrimmed image.
    pub trim: [i32; 2],
    pub original: [u32; 2],
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Atlas {
    /// Page image paths, relative to the JSON file.
    pub pages: Vec<String>,
    pub regions: Vec<Region>,
}

impl Atlas {
    /// Rotated regions are not produced by `petunia_bake` and are rejected rather than drawn wrong.
    pub fn from_v1(a: &v1::Atlas) -> Result<Atlas, String> {
        let mut regions = Vec::with_capacity(a.regions.len());
        for (i, r) in a.regions.iter().enumerate() {
            if r.rotated {
                return Err(format!("atlas region {i} is rotated, which is unsupported"));
            }
            regions.push(Region {
                page: r.page as usize,
                rect: r.rect,
                trim: r.trim_offset,
                original: r.original_size,
            });
        }
        Ok(Atlas {
            pages: a.pages.iter().map(|p| p.image_path.clone()).collect(),
            regions,
        })
    }

    pub fn region(&self, index: u32) -> Option<&Region> {
        self.regions.get(index as usize)
    }
}

/// Join a file name onto the folder of `json_path` (`res://` or plain paths, `/` separated).
pub fn sibling_path(json_path: &str, file: &str) -> String {
    match json_path.rfind('/') {
        Some(i) => format!("{}/{}", &json_path[..i], file),
        None => file.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_paths() {
        assert_eq!(
            sibling_path("res://demo/hero.json", "hero.atlas.png"),
            "res://demo/hero.atlas.png"
        );
        assert_eq!(sibling_path("hero.json", "a.png"), "a.png");
        assert_eq!(sibling_path("res://hero.json", "a.png"), "res://a.png");
    }

    #[test]
    fn rejects_rotated() {
        let a = v1::Atlas {
            pages: vec![v1::AtlasPage {
                image_path: "p.png".into(),
            }],
            regions: vec![v1::AtlasRegion {
                page: 0,
                rect: [0, 0, 1, 1],
                rotated: true,
                trim_offset: [0, 0],
                original_size: [1, 1],
            }],
        };
        assert!(Atlas::from_v1(&a).is_err());
    }
}
