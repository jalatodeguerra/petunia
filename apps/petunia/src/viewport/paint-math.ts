// Pure math for painting: pointer to cel pixel mapping and the local stroke preview. The preview
// only has to look right until Rust's authoritative tiles arrive, so it mirrors the Rust tools
// (Bresenham pencil, spacing and falloff of the soft brush) without pixel-perfect corner removal.
import type { CameraView } from "../api";
import { screenToWorld } from "./geometry";
import type { RasterBuffer } from "./raster-buffer";

/** `[a, b, c, d, tx, ty]`: x' = a x + c y + tx, y' = b x + d y + ty. */
export type Affine = readonly [number, number, number, number, number, number];
export type Rgba = readonly [number, number, number, number];

export function applyAffine(m: Affine, x: number, y: number): [number, number] {
  return [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
}

export function invertAffine(m: Affine): Affine | null {
  const det = m[0] * m[3] - m[1] * m[2];
  if (!Number.isFinite(det) || Math.abs(det) < 1e-12) return null;
  const a = m[3] / det;
  const b = -m[1] / det;
  const c = -m[2] / det;
  const d = m[0] / det;
  return [a, b, c, d, -(a * m[4] + c * m[5]), -(b * m[4] + d * m[5])];
}

/** Viewport pixel to fractional cel position (pixel `(i, j)` covers `[i, i + 1) x [j, j + 1)`). */
export function screenToCel(cam: CameraView, w: number, h: number, celToWorld: Affine, sx: number, sy: number): [number, number] | null {
  const inv = invertAffine(celToWorld);
  if (!inv) return null;
  const world = screenToWorld(cam, w, h, [sx, sy]);
  return applyAffine(inv, world[0], world[1]);
}

/** Bresenham line, both ends included. */
export function bresenham(x0: number, y0: number, x1: number, y1: number): Array<[number, number]> {
  const out: Array<[number, number]> = [];
  let x = x0;
  let y = y0;
  const dx = Math.abs(x1 - x0);
  const dy = -Math.abs(y1 - y0);
  const sx = x0 < x1 ? 1 : -1;
  const sy = y0 < y1 ? 1 : -1;
  let err = dx + dy;
  for (let i = 0; i < 1 << 20; i++) {
    out.push([x, y]);
    if (x === x1 && y === y1) break;
    const e2 = 2 * err;
    if (e2 >= dy) {
      err += dy;
      x += sx;
    }
    if (e2 <= dx) {
      err += dx;
      y += sy;
    }
  }
  return out;
}

export type PreviewTool = "pencil" | "eraser" | "brush";

export interface PreviewParams {
  tool: PreviewTool;
  /** Pencil and eraser size in pixels. */
  size: number;
  brushSize: number;
  hardness: number;
  opacity: number;
  pressure: boolean;
  color: Rgba;
}

/** Soft-brush coverage at distance `d` from the centre of a dab of `radius`. */
export function dabCoverage(d: number, radius: number, hardness: number, opacity: number): number {
  if (radius <= 0) return 0;
  const t = d / radius;
  if (t > 1) return 0;
  const h = Math.max(0, Math.min(1, hardness));
  if (t <= h) return opacity;
  const u = (t - h) / Math.max(1 - h, 1e-6);
  return (1 - u * u * (3 - 2 * u)) * opacity;
}

/** Applies stroke samples to a raster buffer as they arrive. */
export class StrokePreview {
  private last: { u: number; v: number; p: number } | null = null;
  private nextIn = 0;

  constructor(
    private readonly buf: RasterBuffer,
    private readonly params: PreviewParams,
  ) {}

  add(u: number, v: number, pressure: number): void {
    const p = this.params;
    if (!Number.isFinite(u) || !Number.isFinite(v)) return;
    if (p.tool === "brush") this.brush(u, v, pressure);
    else this.pencil(u, v);
    this.last = { u, v, p: pressure };
  }

  private pencil(u: number, v: number): void {
    const q: [number, number] = [Math.floor(u), Math.floor(v)];
    const from = this.last ? ([Math.floor(this.last.u), Math.floor(this.last.v)] as [number, number]) : q;
    const size = Math.max(1, Math.round(this.params.size));
    const off = Math.floor((size - 1) / 2);
    for (const [x, y] of bresenham(from[0], from[1], q[0], q[1])) {
      for (let dy = 0; dy < size; dy++) {
        for (let dx = 0; dx < size; dx++) {
          const px = x - off + dx;
          const py = y - off + dy;
          if (this.params.tool === "eraser") this.buf.erase(px, py, 1);
          else this.buf.blend(px, py, this.params.color, 1);
        }
      }
    }
  }

  private dab(u: number, v: number, pressure: number): void {
    const p = this.params;
    const pr = Math.max(0, Math.min(1, pressure));
    const sizeScale = p.pressure ? 1 + (pr - 1) * 0.8 : 1;
    const opScale = p.pressure ? 1 + (pr - 1) * 0.6 : 1;
    const radius = Math.max(0, p.brushSize * sizeScale * 0.5);
    const opacity = Math.max(0, Math.min(1, p.opacity * opScale));
    const x0 = Math.ceil(u - radius - 0.5);
    const x1 = Math.floor(u + radius - 0.5);
    const y0 = Math.ceil(v - radius - 0.5);
    const y1 = Math.floor(v + radius - 0.5);
    for (let y = y0; y <= y1; y++) {
      for (let x = x0; x <= x1; x++) {
        const c = dabCoverage(Math.hypot(x + 0.5 - u, y + 0.5 - v), radius, p.hardness, opacity);
        if (c > 0) this.buf.blend(x, y, p.color, c);
      }
    }
  }

  private step(pressure: number): number {
    const p = this.params;
    const sizeScale = p.pressure ? 1 + (Math.max(0, Math.min(1, pressure)) - 1) * 0.8 : 1;
    return Math.max(0.1 * p.brushSize * sizeScale, 0.1);
  }

  private brush(u: number, v: number, pressure: number): void {
    const last = this.last;
    if (!last) {
      this.dab(u, v, pressure);
      this.nextIn = this.step(pressure);
      return;
    }
    const len = Math.hypot(u - last.u, v - last.v);
    let d = this.nextIn;
    while (d <= len) {
      const t = len > 0 ? d / len : 1;
      const pr = last.p + (pressure - last.p) * t;
      this.dab(last.u + (u - last.u) * t, last.v + (v - last.v) * t, pr);
      d += this.step(pr);
    }
    this.nextIn = d - len;
  }
}
