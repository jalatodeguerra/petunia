//! `flatten`: write every drawn (raster) cel as a PNG, plus an `index.json` that says which cel
//! each file is and where its top-left pixel sits in the cel.

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Args;
use petunia_bake::Image;
use petunia_core::doc::Document;
use petunia_core::id::{Id, ImageId};
use petunia_core::skeleton::{Attachment, CelSource};
use petunia_format::slugify;
use petunia_paint::flatten;
use serde_json::json;

use crate::project::{self, write_file};
use crate::{CliError, Ctx, Result};

#[derive(Args, Debug)]
pub struct FlattenArgs {
    /// Project folder.
    pub project: PathBuf,
    /// Output folder (created if missing).
    #[arg(long)]
    pub out: PathBuf,
}

/// Which slot (and skeleton) first uses each raster image.
fn owners(doc: &Document) -> BTreeMap<ImageId, (String, String)> {
    let mut m = BTreeMap::new();
    for sk in doc.skeletons.values() {
        for skin in sk.skins.values() {
            for ((slot, _), att) in &skin.attachments {
                let Attachment::Sequence { cels, .. } = att else {
                    continue;
                };
                for cel in cels.values() {
                    if let CelSource::Raster(id) = &cel.source {
                        let slot_name = sk.slots.get(slot).map_or("layer", |s| s.name.as_str());
                        m.entry(*id)
                            .or_insert_with(|| (sk.name.clone(), slot_name.to_string()));
                    }
                }
            }
        }
    }
    m
}

pub fn run(ctx: &mut Ctx, args: &FlattenArgs) -> Result<u8> {
    let loaded = project::open(&args.project)?;
    if let Some(code) = project::gate(ctx, &loaded, &args.project) {
        return Ok(code);
    }
    let doc = &loaded.doc;
    let owners = owners(doc);
    let mut index = Vec::new();
    let mut skipped = 0usize;
    for (id, raster) in &doc.images {
        let Some(flat) = flatten(raster) else {
            ctx.detail(format!("skipping empty cel {}", id.short_hex()));
            skipped += 1;
            continue;
        };
        let (skeleton, slot) = owners
            .get(id)
            .cloned()
            .unwrap_or_else(|| (String::new(), "unused".into()));
        let file = format!("{}-{}.png", slugify(&slot), id.short_hex());
        let image = Image::from_rgba(flat.width, flat.height, flat.rgba)?;
        write_file(&args.out.join(&file), &image.to_png()?)?;
        ctx.detail(format!("wrote {file}"));
        index.push(json!({
            "file": file,
            "image": id.short_hex(),
            "skeleton": skeleton,
            "slot": slot,
            "offset": [flat.offset.x, flat.offset.y],
            "size": [flat.width, flat.height],
        }));
    }
    let text = serde_json::to_string_pretty(&json!({ "cels": index }))
        .map_err(|e| CliError::new(e.to_string()))?;
    write_file(&args.out.join("index.json"), text.as_bytes())?;
    ctx.info(format!(
        "flattened {} cel(s) to {}{}",
        index.len(),
        args.out.display(),
        if skipped > 0 {
            format!(" ({skipped} empty skipped)")
        } else {
            String::new()
        }
    ));
    Ok(0)
}
