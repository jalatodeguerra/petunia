//! Mesh generation from an image: alpha outline tracing (marching squares on the pixel
//! lattice), Douglas-Peucker simplification, interior grid points and a constrained Delaunay
//! triangulation. Pure geometry, no document access.
//!
//! Pixel space: origin top-left, Y down, pixel `(x, y)` covers `[x, x+1] x [y, y+1]`.
//! Only the largest connected outline is meshed (holes are filled, other islands ignored).
#![allow(
    clippy::chunks_exact_to_as_chunks,
    clippy::manual_is_multiple_of,
    clippy::collapsible_if,
    clippy::while_let_loop
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glam::Vec2;

/// The alpha channel of an image region.
#[derive(Clone, Debug, PartialEq)]
pub struct Alpha {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Alpha {
    /// Decode a PNG into its alpha channel (opaque when the image has none).
    pub fn from_png(bytes: &[u8]) -> Option<Alpha> {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().ok()?;
        let mut buf = vec![0u8; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let (w, h) = (info.width as usize, info.height as usize);
        let n = match info.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return None,
        };
        let has_alpha = matches!(
            info.color_type,
            png::ColorType::GrayscaleAlpha | png::ColorType::Rgba
        );
        let mut data = Vec::with_capacity(w * h);
        for px in buf[..w * h * n].chunks_exact(n) {
            data.push(if has_alpha { px[n - 1] } else { 255 });
        }
        Some(Alpha {
            w: w as u32,
            h: h as u32,
            data,
        })
    }

    /// The sub-rectangle `[x, y, w, h]`; `None` when it does not fit.
    pub fn crop(&self, r: [u32; 4]) -> Option<Alpha> {
        let [x, y, w, h] = r;
        if w == 0 || h == 0 || x.checked_add(w)? > self.w || y.checked_add(h)? > self.h {
            return None;
        }
        let mut data = Vec::with_capacity((w * h) as usize);
        for row in y..y + h {
            let s = (row * self.w + x) as usize;
            data.extend_from_slice(&self.data[s..s + w as usize]);
        }
        Some(Alpha { w, h, data })
    }

    fn solid(&self, x: i64, y: i64, thr: u8) -> bool {
        x >= 0
            && y >= 0
            && (x as u32) < self.w
            && (y as u32) < self.h
            && self.data[(y as u32 * self.w + x as u32) as usize] >= thr
    }
}

/// Knobs of [`generate`]; both sliders run `0..=1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GenParams {
    /// 0 = a coarse outline, 1 = follows every pixel step.
    pub detail: f32,
    /// 0 = no interior points, 1 = a dense grid.
    pub density: f32,
    /// Pixels with alpha at or above this count as solid.
    pub alpha_threshold: u8,
}

impl Default for GenParams {
    fn default() -> Self {
        Self {
            detail: 0.6,
            density: 0.4,
            alpha_threshold: 16,
        }
    }
}

/// Generated points in pixel space: the first `hull` form the outline polygon in order.
#[derive(Clone, Debug, PartialEq)]
pub struct GenPoints {
    pub points: Vec<Vec2>,
    pub hull: usize,
}

type P = (i32, i32);

/// Boundary loops of the solid pixels as closed lattice polylines (staircases). Solid pixels lie
/// on the right of every edge (Y down). Diagonal neighbours stay separate.
pub fn trace_loops(a: &Alpha, thr: u8) -> Vec<Vec<P>> {
    let mut out_edges: BTreeMap<P, Vec<P>> = BTreeMap::new();
    for y in 0..a.h as i64 {
        for x in 0..a.w as i64 {
            if !a.solid(x, y, thr) {
                continue;
            }
            let (xi, yi) = (x as i32, y as i32);
            if !a.solid(x, y - 1, thr) {
                out_edges.entry((xi, yi)).or_default().push((xi + 1, yi));
            }
            if !a.solid(x + 1, y, thr) {
                out_edges
                    .entry((xi + 1, yi))
                    .or_default()
                    .push((xi + 1, yi + 1));
            }
            if !a.solid(x, y + 1, thr) {
                out_edges
                    .entry((xi + 1, yi + 1))
                    .or_default()
                    .push((xi, yi + 1));
            }
            if !a.solid(x - 1, y, thr) {
                out_edges.entry((xi, yi + 1)).or_default().push((xi, yi));
            }
        }
    }
    let mut loops = Vec::new();
    while let Some((&start, _)) = out_edges.first_key_value() {
        let mut pts = vec![start];
        let mut cur = start;
        let mut dir: P = (0, 0);
        loop {
            let Some(cands) = out_edges.get_mut(&cur) else {
                break;
            };
            if cands.is_empty() {
                break;
            }
            // Prefer the right turn (towards the solid side), which keeps diagonals apart.
            let right = (-dir.1, dir.0);
            let best = (0..cands.len())
                .max_by_key(|&i| {
                    let c = (cands[i].0 - cur.0, cands[i].1 - cur.1);
                    c.0 * right.0 + c.1 * right.1
                })
                .unwrap_or(0);
            let next = cands.swap_remove(best);
            if cands.is_empty() {
                out_edges.remove(&cur); // keeps `first_key_value` O(log n) per loop
            }
            dir = (next.0 - cur.0, next.1 - cur.1);
            cur = next;
            if cur == start {
                break;
            }
            pts.push(cur);
        }
        if pts.len() >= 4 {
            loops.push(pts);
        }
    }
    loops
}

fn shoelace(p: &[Vec2]) -> f32 {
    let mut s = 0.0;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        s += a.x * b.y - b.x * a.y;
    }
    s * 0.5
}

/// Drop points that lie on the segment between their neighbours.
fn drop_collinear(p: &[Vec2]) -> Vec<Vec2> {
    let n = p.len();
    (0..n)
        .filter(|&i| {
            let (a, b, c) = (p[(i + n - 1) % n], p[i], p[(i + 1) % n]);
            (b - a).perp_dot(c - b).abs() > 1e-6
        })
        .map(|i| p[i])
        .collect()
}

fn dp_open(pts: &[Vec2], eps: f32, keep: &mut [bool], lo: usize, hi: usize) {
    if hi <= lo + 1 {
        return;
    }
    let (a, b) = (pts[lo], pts[hi]);
    let ab = b - a;
    let len = ab.length();
    let mut worst = (0.0, lo);
    for (i, p) in pts.iter().enumerate().take(hi).skip(lo + 1) {
        let d = if len < 1e-9 {
            p.distance(a)
        } else {
            ab.perp_dot(*p - a).abs() / len
        };
        if d > worst.0 {
            worst = (d, i);
        }
    }
    if worst.0 > eps {
        keep[worst.1] = true;
        dp_open(pts, eps, keep, lo, worst.1);
        dp_open(pts, eps, keep, worst.1, hi);
    }
}

/// Douglas-Peucker on a closed polygon. Keeps at least a triangle when the input has one.
pub fn simplify_closed(pts: &[Vec2], eps: f32) -> Vec<Vec2> {
    let n = pts.len();
    if n <= 3 {
        return pts.to_vec();
    }
    // Anchor on the point farthest from point 0, so both halves are non-trivial.
    let far = (1..n)
        .max_by(|&i, &j| {
            pts[i]
                .distance_squared(pts[0])
                .total_cmp(&pts[j].distance_squared(pts[0]))
        })
        .unwrap_or(1);
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    dp_open(pts, eps, &mut keep, 0, far);
    // Second half: far .. n, closing back to 0.
    let mut tail: Vec<Vec2> = pts[far..].to_vec();
    tail.push(pts[0]);
    let mut keep_tail = vec![false; tail.len()];
    keep_tail[0] = true;
    let last = tail.len() - 1;
    keep_tail[last] = true;
    dp_open(&tail, eps, &mut keep_tail, 0, last);
    for (i, k) in keep_tail.iter().enumerate().take(last).skip(1) {
        if *k {
            keep[far + i] = true;
        }
    }
    pts.iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(p, _)| *p)
        .collect()
}

/// Whether `p` is inside the polygon (even-odd rule).
pub fn point_in_polygon(p: Vec2, poly: &[Vec2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_to_polygon(p: Vec2, poly: &[Vec2]) -> f32 {
    let n = poly.len();
    (0..n)
        .map(|i| crate::picking::point_segment_distance(p, poly[i], poly[(i + 1) % n]))
        .fold(f32::MAX, f32::min)
}

/// Trace, simplify and fill: the outline and interior points of the image's largest shape.
/// `None` when the image has no solid pixels.
pub fn generate(a: &Alpha, p: &GenParams) -> Option<GenPoints> {
    let loops = trace_loops(a, p.alpha_threshold);
    let best = loops.into_iter().max_by(|x, y| {
        let ax = shoelace(
            &x.iter()
                .map(|q| Vec2::new(q.0 as f32, q.1 as f32))
                .collect::<Vec<_>>(),
        );
        let ay = shoelace(
            &y.iter()
                .map(|q| Vec2::new(q.0 as f32, q.1 as f32))
                .collect::<Vec<_>>(),
        );
        ax.abs().total_cmp(&ay.abs())
    })?;
    let raw: Vec<Vec2> = best
        .iter()
        .map(|q| Vec2::new(q.0 as f32, q.1 as f32))
        .collect();
    let raw = drop_collinear(&raw);
    let size = a.w.max(a.h) as f32;
    let detail = p.detail.clamp(0.0, 1.0);
    let eps = 0.45 + (1.0 - detail) * 0.06 * size;
    let mut hull = simplify_closed(&raw, eps);
    if hull.len() < 3 || shoelace(&hull).abs() < 1.0 {
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for q in &raw {
            lo = lo.min(*q);
            hi = hi.max(*q);
        }
        hull = vec![lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)];
    }
    let density = p.density.clamp(0.0, 1.0);
    let cells = (density * 14.0).round();
    let mut interior = Vec::new();
    if cells >= 1.0 {
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for q in &hull {
            lo = lo.min(*q);
            hi = hi.max(*q);
        }
        let spacing = ((hi - lo).max_element() / cells).max(3.0);
        // Long outline edges get extra points so no triangle spans half the sprite.
        let mut dense = Vec::new();
        for i in 0..hull.len() {
            let (s, e) = (hull[i], hull[(i + 1) % hull.len()]);
            dense.push(s);
            let parts = (s.distance(e) / (spacing * 1.6)).ceil() as usize;
            for k in 1..parts {
                dense.push(s.lerp(e, k as f32 / parts as f32));
            }
        }
        hull = dense;
        let mut y = lo.y + spacing * 0.5;
        let mut row = 0;
        while y < hi.y {
            // Offset every other row: closer to equilateral triangles.
            let mut x = lo.x + spacing * if row % 2 == 0 { 0.5 } else { 1.0 };
            while x < hi.x {
                let q = Vec2::new(x, y);
                let px = (q.x.floor() as i64, q.y.floor() as i64);
                if point_in_polygon(q, &hull)
                    && dist_to_polygon(q, &hull) >= spacing * 0.55
                    && a.solid(px.0, px.1, p.alpha_threshold)
                {
                    interior.push(q);
                }
                x += spacing;
            }
            y += spacing * 0.866;
            row += 1;
        }
    }
    let n_hull = hull.len();
    let mut points = hull;
    points.extend(interior);
    Some(GenPoints {
        points,
        hull: n_hull,
    })
}

/// Reverse `pts[..hull]` when it winds clockwise (Y up), so the outline is counter-clockwise.
/// Returns true if it was reversed.
pub fn orient_hull_ccw(pts: &mut [Vec2], hull: usize) -> bool {
    if hull >= 3 && shoelace(&pts[..hull]) < 0.0 {
        pts[..hull].reverse();
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------- triangulation

type Tri = [usize; 3];

fn orient(a: Vec2, b: Vec2, c: Vec2) -> f64 {
    let (ax, ay) = (f64::from(a.x), f64::from(a.y));
    (f64::from(b.x) - ax) * (f64::from(c.y) - ay) - (f64::from(b.y) - ay) * (f64::from(c.x) - ax)
}

fn in_circle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    // a, b, c counter-clockwise.
    let (adx, ady) = (a[0] - d[0], a[1] - d[1]);
    let (bdx, bdy) = (b[0] - d[0], b[1] - d[1]);
    let (cdx, cdy) = (c[0] - d[0], c[1] - d[1]);
    let det = (adx * adx + ady * ady) * (bdx * cdy - cdx * bdy)
        - (bdx * bdx + bdy * bdy) * (adx * cdy - cdx * ady)
        + (cdx * cdx + cdy * cdy) * (adx * bdy - bdx * ady);
    det > 1e-9
}

fn bowyer_watson(pts: &[Vec2]) -> Vec<Tri> {
    let n = pts.len();
    let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
    for q in pts {
        lo = lo.min(*q);
        hi = hi.max(*q);
    }
    let c = (lo + hi) * 0.5;
    let r = (hi - lo).max_element().max(1.0) * 20.0;
    let mut all: Vec<[f64; 2]> = pts
        .iter()
        .map(|p| [f64::from(p.x), f64::from(p.y)])
        .collect();
    all.push([f64::from(c.x) - f64::from(r), f64::from(c.y) - f64::from(r)]);
    all.push([f64::from(c.x) + f64::from(r), f64::from(c.y) - f64::from(r)]);
    all.push([f64::from(c.x), f64::from(c.y) + f64::from(r)]);
    let mut tris: Vec<Tri> = vec![[n, n + 1, n + 2]];
    for (pi, p) in all.iter().enumerate().take(n) {
        let bad: Vec<usize> = tris
            .iter()
            .enumerate()
            .filter(|(_, t)| in_circle(all[t[0]], all[t[1]], all[t[2]], *p))
            .map(|(i, _)| i)
            .collect();
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for &bi in &bad {
            let t = tris[bi];
            for k in 0..3 {
                edges.push((t[k], t[(k + 1) % 3]));
            }
        }
        let boundary: Vec<(usize, usize)> = edges
            .iter()
            .copied()
            .filter(|&(u, v)| !edges.contains(&(v, u)))
            .collect();
        let badset: BTreeSet<usize> = bad.into_iter().collect();
        let mut kept: Vec<Tri> = tris
            .iter()
            .enumerate()
            .filter(|(i, _)| !badset.contains(i))
            .map(|(_, t)| *t)
            .collect();
        for (u, v) in boundary {
            kept.push([u, v, pi]);
        }
        tris = kept;
    }
    tris.retain(|t| t.iter().all(|&i| i < n));
    tris
}

fn seg_cross(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    let (o1, o2) = (orient(a, b, c), orient(a, b, d));
    let (o3, o4) = (orient(c, d, a), orient(c, d, b));
    o1 * o2 < 0.0 && o3 * o4 < 0.0
}

fn has_edge(tris: &[Tri], a: usize, b: usize) -> bool {
    tris.iter().any(|t| {
        (0..3).any(|k| {
            let (u, v) = (t[k], t[(k + 1) % 3]);
            (u == a && v == b) || (u == b && v == a)
        })
    })
}

/// Force the edge `a-b` into the triangulation by flipping the edges that cross it (Sloan).
fn recover_edge(tris: &mut [Tri], pts: &[Vec2], a: usize, b: usize) -> Result<(), String> {
    if has_edge(tris, a, b) {
        return Ok(());
    }
    let crossing = |tris: &[Tri]| -> VecDeque<(usize, usize)> {
        let mut set = BTreeSet::new();
        for t in tris {
            for k in 0..3 {
                let (u, v) = (t[k], t[(k + 1) % 3]);
                if u == a || u == b || v == a || v == b {
                    continue;
                }
                if seg_cross(pts[a], pts[b], pts[u], pts[v]) {
                    set.insert((u.min(v), u.max(v)));
                }
            }
        }
        set.into_iter().collect()
    };
    let mut queue = crossing(tris);
    let mut guard = 0usize;
    while let Some((u, v)) = queue.pop_front() {
        guard += 1;
        if guard > 20_000 + tris.len() * 50 {
            return Err("could not recover an outline edge".into());
        }
        // The two triangles on this edge.
        let mut found: Vec<(usize, usize)> = Vec::new(); // (triangle, apex)
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let (x, y, z) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                if (x == u && y == v) || (x == v && y == u) {
                    found.push((ti, z));
                }
            }
        }
        if found.len() != 2 {
            continue;
        }
        let (t1, p) = found[0];
        let (t2, q) = found[1];
        // Convex quad iff pq crosses uv.
        if !seg_cross(pts[p], pts[q], pts[u], pts[v]) {
            queue.push_back((u, v));
            continue;
        }
        let mut n1: Tri = [p, q, u];
        let mut n2: Tri = [q, p, v];
        for t in [&mut n1, &mut n2] {
            if orient(pts[t[0]], pts[t[1]], pts[t[2]]) < 0.0 {
                t.swap(1, 2);
            }
        }
        tris[t1] = n1;
        tris[t2] = n2;
        if seg_cross(pts[a], pts[b], pts[p], pts[q]) {
            queue.push_back((p.min(q), p.max(q)));
        }
    }
    if has_edge(tris, a, b) {
        Ok(())
    } else {
        Err("outline edge missing after recovery".into())
    }
}

/// Triangulate the polygon `pts[..hull]` with the remaining points inside it. Triangles are
/// counter-clockwise (in the space of `pts`) and lie inside the polygon; every outline edge is
/// an edge of the result.
pub fn triangulate(pts: &[Vec2], hull: usize) -> Result<Vec<u32>, String> {
    if hull < 3 || hull > pts.len() {
        return Err("the outline needs at least 3 points".into());
    }
    if pts.iter().any(|p| !p.is_finite()) {
        return Err("non-finite point".into());
    }
    let mut tris = bowyer_watson(pts);
    for i in 0..hull {
        recover_edge(&mut tris, pts, i, (i + 1) % hull)?;
    }
    let poly = &pts[..hull];
    let mut out = Vec::new();
    for t in &tris {
        let (a, b, c) = (pts[t[0]], pts[t[1]], pts[t[2]]);
        let centroid = (a + b + c) / 3.0;
        if !point_in_polygon(centroid, poly) {
            continue;
        }
        let o = orient(a, b, c);
        if o.abs() < 1e-9 {
            continue;
        }
        if o > 0.0 {
            out.extend([t[0] as u32, t[1] as u32, t[2] as u32]);
        } else {
            out.extend([t[0] as u32, t[2] as u32, t[1] as u32]);
        }
    }
    if out.is_empty() {
        return Err("no triangles inside the outline".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn disc(n: u32, r: f32) -> Alpha {
        let mut data = vec![0u8; (n * n) as usize];
        let c = n as f32 / 2.0;
        for y in 0..n {
            for x in 0..n {
                let d = Vec2::new(x as f32 + 0.5 - c, y as f32 + 0.5 - c).length();
                if d <= r {
                    data[(y * n + x) as usize] = 255;
                }
            }
        }
        Alpha { w: n, h: n, data }
    }

    #[test]
    fn tracing_a_checkerboard_is_not_quadratic() {
        let n = 400u32;
        let data = (0..n * n)
            .map(|i| if (i % n + i / n) % 2 == 0 { 255 } else { 0 })
            .collect();
        let a = Alpha { w: n, h: n, data };
        let t = std::time::Instant::now();
        let loops = trace_loops(&a, 16);
        assert_eq!(
            loops.len(),
            (n * n / 2) as usize,
            "one loop per solid pixel"
        );
        assert!(t.elapsed().as_secs() < 5, "took {:?}", t.elapsed());
    }

    fn check_valid(g: &GenPoints, idx: &[u32]) {
        let pts = &g.points;
        assert_eq!(idx.len() % 3, 0);
        assert!(!idx.is_empty());
        let hull = &pts[..g.hull];
        for t in idx.chunks_exact(3) {
            let (a, b, c) = (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
            assert!(orient(a, b, c).abs() > 1e-6, "degenerate triangle");
            let cen = (a + b + c) / 3.0;
            assert!(point_in_polygon(cen, hull), "centroid outside outline");
        }
        for p in &pts[g.hull..] {
            assert!(point_in_polygon(*p, hull), "interior point outside");
        }
        // Every outline edge is used by exactly one triangle.
        for i in 0..g.hull {
            let (a, b) = (i as u32, ((i + 1) % g.hull) as u32);
            let uses = idx
                .chunks_exact(3)
                .filter(|t| {
                    (0..3).any(|k| {
                        let (u, v) = (t[k], t[(k + 1) % 3]);
                        (u == a && v == b) || (u == b && v == a)
                    })
                })
                .count();
            assert_eq!(uses, 1, "outline edge {i}");
        }
        // Area of the triangles = area of the outline (no overlap, no holes).
        let tri_area: f32 = idx
            .chunks_exact(3)
            .map(|t| {
                orient(pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]).abs() as f32
                    / 2.0
            })
            .sum();
        assert!((tri_area - shoelace(hull).abs()).abs() < 1e-2 * tri_area.max(1.0));
    }

    #[test]
    fn traces_a_disc_and_triangulates_inside() {
        let a = disc(32, 13.0);
        for density in [0.0, 0.4, 1.0] {
            for detail in [0.0, 0.5, 1.0] {
                let g = generate(
                    &a,
                    &GenParams {
                        detail,
                        density,
                        alpha_threshold: 16,
                    },
                )
                .unwrap();
                let mut pts = g.points.clone();
                orient_hull_ccw(&mut pts, g.hull);
                let g2 = GenPoints {
                    points: pts,
                    hull: g.hull,
                };
                let idx = triangulate(&g2.points, g2.hull).unwrap();
                check_valid(&g2, &idx);
                // Every point stays within the image.
                assert!(
                    g2.points
                        .iter()
                        .all(|p| p.x >= 0.0 && p.y >= 0.0 && p.x <= 32.0 && p.y <= 32.0)
                );
            }
        }
    }

    #[test]
    fn detail_controls_outline_size_and_density_adds_points() {
        let a = disc(40, 17.0);
        let coarse = generate(
            &a,
            &GenParams {
                detail: 0.0,
                density: 0.0,
                alpha_threshold: 16,
            },
        )
        .unwrap();
        let fine = generate(
            &a,
            &GenParams {
                detail: 1.0,
                density: 0.0,
                alpha_threshold: 16,
            },
        )
        .unwrap();
        assert!(fine.hull > coarse.hull);
        assert_eq!(coarse.points.len(), coarse.hull);
        let dense = generate(
            &a,
            &GenParams {
                detail: 0.5,
                density: 1.0,
                alpha_threshold: 16,
            },
        )
        .unwrap();
        assert!(dense.points.len() > dense.hull);
    }

    #[test]
    fn concave_shape_with_hole_and_island() {
        // An L shape, a hole inside it and a separate island.
        let n = 24u32;
        let mut data = vec![0u8; (n * n) as usize];
        let mut put = |x0: u32, y0: u32, x1: u32, y1: u32, v: u8| {
            for y in y0..y1 {
                for x in x0..x1 {
                    data[(y * n + x) as usize] = v;
                }
            }
        };
        put(2, 2, 10, 20, 255);
        put(2, 12, 20, 20, 255);
        put(4, 14, 6, 16, 0);
        put(18, 2, 22, 5, 255);
        let a = Alpha { w: n, h: n, data };
        let g = generate(
            &a,
            &GenParams {
                detail: 1.0,
                density: 0.5,
                alpha_threshold: 16,
            },
        )
        .unwrap();
        let mut pts = g.points.clone();
        orient_hull_ccw(&mut pts, g.hull);
        let g2 = GenPoints {
            points: pts,
            hull: g.hull,
        };
        let idx = triangulate(&g2.points, g2.hull).unwrap();
        check_valid(&g2, &idx);
        // The island is not part of the mesh; the L is not convex but still covered.
        assert!(g2.points.iter().all(|p| !(p.x > 17.0 && p.y < 6.0)));
    }

    #[test]
    fn empty_image_has_no_mesh() {
        let a = Alpha {
            w: 4,
            h: 4,
            data: vec![0; 16],
        };
        assert!(generate(&a, &GenParams::default()).is_none());
    }

    #[test]
    fn diagonal_pixels_do_not_merge_loops() {
        let a = Alpha {
            w: 2,
            h: 2,
            data: vec![255, 0, 0, 255],
        };
        assert_eq!(trace_loops(&a, 16).len(), 2);
    }

    #[test]
    fn png_alpha_decodes_and_crops() {
        let mut px = vec![0u8; 4 * 4 * 4];
        for y in 1..3usize {
            for x in 1..3usize {
                px[(y * 4 + x) * 4 + 3] = 255;
            }
        }
        let png = crate::images::encode_png(4, 4, &px);
        let a = Alpha::from_png(&png).unwrap();
        assert_eq!((a.w, a.h), (4, 4));
        assert_eq!(a.data.iter().filter(|v| **v == 255).count(), 4);
        let c = a.crop([1, 1, 2, 2]).unwrap();
        assert!(c.data.iter().all(|v| *v == 255));
        assert!(a.crop([3, 3, 2, 2]).is_none());
        assert!(Alpha::from_png(b"nope").is_none());
    }

    #[test]
    fn triangulation_recovers_a_non_delaunay_outline() {
        // A thin, long comb-like polygon whose outline edges are not Delaunay edges.
        let hull = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(30.0, 0.0),
            Vec2::new(30.0, 10.0),
            Vec2::new(20.0, 2.0),
            Vec2::new(10.0, 10.0),
            Vec2::new(0.0, 2.0),
        ];
        let idx = triangulate(&hull, hull.len()).unwrap();
        let g = GenPoints {
            points: hull.clone(),
            hull: hull.len(),
        };
        check_valid(&g, &idx);
        assert!(triangulate(&hull, 2).is_err());
    }
}
