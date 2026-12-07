// Pixel-perfect mode maths (no three.js): the low-resolution target that covers the viewport in
// whole art pixels, and the attachment snap that matches `petunia_bake`'s renderer.
import type { CameraView, SpriteView } from "../api";
import { orthoBounds } from "./geometry";

/** Round half up, like `round_half_up` in crates/petunia_bake/src/render.rs. */
export function roundHalfUp(v: number): number {
  return Math.floor(v + 0.5);
}

/**
 * Snap an attachment's world origin (the matrix translation) to the art pixel grid. Only the
 * attachment origin moves, never bone positions, so child bones do not jitter by a pixel.
 */
export function snapMatrix(m: SpriteView["matrix"]): SpriteView["matrix"] {
  return [m[0], m[1], m[2], m[3], roundHalfUp(m[4]), roundHalfUp(m[5])];
}

/** Pixel mode needs a whole-number zoom of at least 1 screen pixel per art pixel. */
export function isIntegerZoom(scale: number): boolean {
  return scale >= 1 && Math.abs(scale - Math.round(scale)) < 1e-3;
}

export interface PixelTarget {
  /** World-space rectangle (whole art pixels) the target covers, Y up. */
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  /** Size of the 1x render target in art pixels. */
  width: number;
  height: number;
  /** Integer screen pixels per art pixel. */
  zoom: number;
}

/** The smallest whole-pixel world rectangle that covers a viewport of w x h CSS pixels. */
export function pixelTarget(cam: CameraView, w: number, h: number): PixelTarget | null {
  if (!isIntegerZoom(cam.scale)) return null;
  const b = orthoBounds(cam, w, h);
  const x0 = Math.floor(b.left);
  const x1 = Math.ceil(b.right);
  const y0 = Math.floor(b.bottom);
  const y1 = Math.ceil(b.top);
  return { x0, y0, x1, y1, width: x1 - x0, height: y1 - y0, zoom: Math.round(cam.scale) };
}
