//! Error type shared by every baking entry point.

use petunia_core::id::{AssetId, ClipId, ImageId, SkeletonId};
use petunia_core::runtime::CompileError;
use petunia_core::runtime_format::v1::FormatError;

#[derive(Clone, PartialEq, Debug)]
pub enum BakeError {
    MissingSkeleton(SkeletonId),
    MissingClip(ClipId),
    /// The clip belongs to another skeleton.
    ClipSkeletonMismatch(ClipId),
    /// The image source could not supply this asset.
    MissingAsset(AssetId),
    /// A raster cel names an image that is not in `Document::images`.
    MissingRaster(ImageId),
    /// A sprite or cel region does not fit inside its image.
    BadRegion {
        asset: AssetId,
        region: [u32; 4],
        image: [u32; 2],
    },
    Compile(CompileError),
    Format(FormatError),
    /// Invalid option or input (zero scale, empty clip list, ...).
    Invalid(String),
    /// Output does not fit within the configured or format limits.
    TooLarge(String),
    Png(String),
    Gif(String),
    Io(String),
}

impl core::fmt::Display for BakeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BakeError::MissingSkeleton(id) => write!(f, "skeleton {id} not found"),
            BakeError::MissingClip(id) => write!(f, "clip {id} not found"),
            BakeError::ClipSkeletonMismatch(id) => {
                write!(f, "clip {id} belongs to another skeleton")
            }
            BakeError::MissingAsset(id) => write!(f, "image for asset {id} could not be loaded"),
            BakeError::MissingRaster(id) => write!(f, "raster image {id} not found"),
            BakeError::BadRegion {
                asset,
                region,
                image,
            } => write!(
                f,
                "region {region:?} of asset {asset} lies outside its {}x{} image",
                image[0], image[1]
            ),
            BakeError::Compile(e) => write!(f, "compile error: {e}"),
            BakeError::Format(e) => write!(f, "{e}"),
            BakeError::Invalid(m) => write!(f, "invalid input: {m}"),
            BakeError::TooLarge(m) => write!(f, "output too large: {m}"),
            BakeError::Png(m) => write!(f, "png error: {m}"),
            BakeError::Gif(m) => write!(f, "gif error: {m}"),
            BakeError::Io(m) => write!(f, "io error: {m}"),
        }
    }
}

impl std::error::Error for BakeError {}

impl From<CompileError> for BakeError {
    fn from(e: CompileError) -> Self {
        BakeError::Compile(e)
    }
}
impl From<FormatError> for BakeError {
    fn from(e: FormatError) -> Self {
        BakeError::Format(e)
    }
}
impl From<std::io::Error> for BakeError {
    fn from(e: std::io::Error) -> Self {
        BakeError::Io(e.to_string())
    }
}
