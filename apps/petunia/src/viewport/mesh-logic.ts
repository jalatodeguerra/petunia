// Pure helpers of the mesh viewport layer (no three.js, unit-tested in mesh-logic.test.ts).
import type { MeshOverlay } from "../mesh-api";

export type Rgb = [number, number, number];

/** Weight heatmap like Blender's weight paint: 0 blue, 0.25 cyan, 0.5 green, 0.75 yellow, 1 red. */
export function heatColor(w: number): Rgb {
  const t = Number.isFinite(w) ? Math.min(1, Math.max(0, w)) : 0;
  const stops: Rgb[] = [
    [0, 0, 1],
    [0, 1, 1],
    [0, 1, 0],
    [1, 1, 0],
    [1, 0, 0],
  ];
  const f = t * 4;
  const i = Math.min(3, Math.floor(f));
  const k = f - i;
  const a = stops[i]!;
  const b = stops[i + 1]!;
  return [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k];
}

/** Flat per-vertex RGB for a heat array. */
export function heatColors(heat: readonly number[]): number[] {
  const out: number[] = [];
  for (const w of heat) out.push(...heatColor(w));
  return out;
}

/** Unique triangle edges as index pairs, marking which ones are outline edges (both ends in `hull`, consecutive). */
export function wireEdges(indices: readonly number[], hull: number): { edges: number[]; hullEdges: number[] } {
  const seen = new Set<number>();
  const edges: number[] = [];
  const hullEdges: number[] = [];
  const n = indices.length;
  const isHull = (a: number, b: number) => hull >= 3 && a < hull && b < hull && ((a + 1) % hull === b || (b + 1) % hull === a);
  for (let t = 0; t + 2 < n; t += 3) {
    for (let k = 0; k < 3; k++) {
      const a = indices[t + k]!;
      const b = indices[t + ((k + 1) % 3)]!;
      const lo = Math.min(a, b);
      const hi = Math.max(a, b);
      const key = lo * 65536 + hi;
      if (seen.has(key)) continue;
      seen.add(key);
      (isHull(a, b) ? hullEdges : edges).push(a, b);
    }
  }
  return { edges, hullEdges };
}

/** Closed circle polyline of `r` world units. */
export function circleWorld(cx: number, cy: number, r: number, segments = 40): number[] {
  const out: number[] = [];
  for (let i = 0; i < segments; i++) {
    const t = (i / segments) * Math.PI * 2;
    out.push(cx + Math.cos(t) * r, cy + Math.sin(t) * r);
  }
  return out;
}

/** Vertex positions of an overlay split into selected and unselected flat arrays. */
export function splitVertices(o: Pick<MeshOverlay, "positions" | "selected">): { plain: number[]; selected: number[] } {
  const sel = new Set(o.selected);
  const plain: number[] = [];
  const selected: number[] = [];
  for (let i = 0; i * 2 + 1 < o.positions.length; i++) {
    (sel.has(i) ? selected : plain).push(o.positions[i * 2]!, o.positions[i * 2 + 1]!);
  }
  return { plain, selected };
}

/** Pen pressure for a Pointer Event: the pen's pressure, 1 for a mouse or touch. */
export function pressureOf(e: { pointerType: string; pressure: number }): number {
  if (e.pointerType !== "pen") return 1;
  const p = e.pressure;
  return Number.isFinite(p) ? Math.min(1, Math.max(0, p)) : 1;
}
