//! Deterministic shelf packing shared by sprite sheets and runtime atlases.

use crate::error::BakeError;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Placement {
    pub page: usize,
    pub x: u32,
    pub y: u32,
}

/// Item order for shelf packing: tallest first, then widest, then input order.
fn order(sizes: &[(u32, u32)]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..sizes.len()).collect();
    idx.sort_by(|&a, &b| {
        sizes[b]
            .1
            .cmp(&sizes[a].1)
            .then(sizes[b].0.cmp(&sizes[a].0))
            .then(a.cmp(&b))
    });
    idx
}

/// One page of unlimited height: returns placements and the used `(width, height)`.
fn shelf_single(sizes: &[(u32, u32)], page_w: u32) -> (Vec<Placement>, (u32, u32)) {
    let mut out = vec![
        Placement {
            page: 0,
            x: 0,
            y: 0
        };
        sizes.len()
    ];
    let (mut x, mut y, mut shelf_h, mut used_w) = (0u32, 0u32, 0u32, 0u32);
    for i in order(sizes) {
        let (w, h) = sizes[i];
        if x > 0 && x + w > page_w {
            y += shelf_h;
            x = 0;
            shelf_h = 0;
        }
        out[i] = Placement { page: 0, x, y };
        x += w;
        shelf_h = shelf_h.max(h);
        used_w = used_w.max(x);
    }
    (out, (used_w, y + shelf_h))
}

fn round_dim(v: u32, pow2: bool) -> u32 {
    if pow2 {
        v.max(1).next_power_of_two()
    } else {
        v
    }
}

/// Best single page: tries several page widths and keeps the smallest area (ties: smaller
/// longest side, then narrower). `trailing` is padding included in every item that the final
/// page does not need on its right/bottom edge; `border` is added on all four sides.
/// Returns `None` when no width fits within `max`.
#[allow(clippy::type_complexity)]
pub fn pack_single_page(
    sizes: &[(u32, u32)],
    trailing: u32,
    border: u32,
    pow2: bool,
    max: Option<u32>,
) -> Option<(Vec<Placement>, (u32, u32))> {
    if sizes.is_empty() {
        let d = round_dim(2 * border, pow2).max(1);
        return Some((Vec::new(), (d, d)));
    }
    let widest = sizes.iter().map(|s| s.0).max().unwrap_or(1);
    let area: u64 = sizes.iter().map(|s| s.0 as u64 * s.1 as u64).sum();
    let lo = widest.max((area as f64).sqrt().ceil() as u32);
    let cap = max.map(|m| m.saturating_sub(2 * border).saturating_add(trailing));
    let step = (lo / 8).max(1);
    let mut best: Option<(u64, u32, u32, Vec<Placement>, (u32, u32))> = None;
    for k in 0..=16u32 {
        let mut w = lo + k * step;
        if let Some(c) = cap {
            if w > c {
                if k > 0 {
                    break;
                }
                w = c;
            }
        }
        if w < widest {
            continue;
        }
        let (pl, (uw, uh)) = shelf_single(sizes, w);
        let fw = round_dim(uw - trailing + 2 * border, pow2);
        let fh = round_dim(uh - trailing + 2 * border, pow2);
        if max.is_some_and(|m| fw > m || fh > m) {
            continue;
        }
        let key = (fw as u64 * fh as u64, fw.max(fh), fw);
        if best.as_ref().is_none_or(|b| key < (b.0, b.1, b.2)) {
            best = Some((key.0, key.1, key.2, pl, (fw, fh)));
        }
    }
    best.map(|(_, _, _, pl, dims)| (pl, dims))
}

/// Multi-page shelf packing into pages of at most `page` x `page`. Every item gets `border`
/// added around the page, and `trailing` is trimmed from the used size. Returns placements and
/// the final size of each page.
#[allow(clippy::type_complexity)]
pub fn pack_pages(
    sizes: &[(u32, u32)],
    trailing: u32,
    border: u32,
    pow2: bool,
    page: u32,
) -> Result<(Vec<Placement>, Vec<(u32, u32)>), BakeError> {
    let inner = page.saturating_sub(2 * border).saturating_add(trailing);
    if let Some(s) = sizes.iter().find(|s| s.0 > inner || s.1 > inner) {
        return Err(BakeError::TooLarge(format!(
            "an image of {}x{} does not fit a {page}x{page} page",
            s.0.saturating_sub(trailing),
            s.1.saturating_sub(trailing)
        )));
    }
    let mut out = vec![
        Placement {
            page: 0,
            x: 0,
            y: 0
        };
        sizes.len()
    ];
    let mut dims: Vec<(u32, u32)> = Vec::new();
    let (mut pg, mut x, mut y, mut shelf_h, mut used_w) = (0usize, 0u32, 0u32, 0u32, 0u32);
    let mut any = false;
    for i in order(sizes) {
        let (w, h) = sizes[i];
        if x > 0 && x + w > inner {
            y += shelf_h;
            x = 0;
            shelf_h = 0;
        }
        if y + h > inner {
            dims.push((used_w, y + shelf_h));
            pg += 1;
            x = 0;
            y = 0;
            shelf_h = 0;
            used_w = 0;
        }
        out[i] = Placement { page: pg, x, y };
        any = true;
        x += w;
        shelf_h = shelf_h.max(h);
        used_w = used_w.max(x);
    }
    if any {
        dims.push((used_w, y + shelf_h));
    }
    let dims = dims
        .into_iter()
        .map(|(w, h)| {
            (
                round_dim(w - trailing + 2 * border, pow2).min(page.next_power_of_two().max(page)),
                round_dim(h - trailing + 2 * border, pow2).min(page.next_power_of_two().max(page)),
            )
        })
        .collect();
    Ok((out, dims))
}
