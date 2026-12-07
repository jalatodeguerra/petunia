// Pure world<->screen math and bone geometry. No three.js imports so it is unit-testable.
import type { CameraView } from "../api";

export type Vec2 = [number, number];

/** Matches Rust `Camera2D::world_to_screen`: world Y-up, screen Y-down. */
export function worldToScreen(cam: CameraView, w: number, h: number, p: Vec2): Vec2 {
  return [w / 2 + (p[0] - cam.centerX) * cam.scale, h / 2 - (p[1] - cam.centerY) * cam.scale];
}

export function screenToWorld(cam: CameraView, w: number, h: number, p: Vec2): Vec2 {
  return [cam.centerX + (p[0] - w / 2) / cam.scale, cam.centerY - (p[1] - h / 2) / cam.scale];
}

export interface OrthoBounds {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

/** Orthographic frustum in world units for an element of w x h CSS px. */
export function orthoBounds(cam: CameraView, w: number, h: number): OrthoBounds {
  const hw = w / 2 / cam.scale;
  const hh = h / 2 / cam.scale;
  return {
    left: cam.centerX - hw,
    right: cam.centerX + hw,
    top: cam.centerY + hh,
    bottom: cam.centerY - hh,
  };
}

/** Tapered bone quad (head, shoulder+, tail, shoulder-) in WORLD units; [] if shorter than 1 px. */
export function boneOutline(head: Vec2, tail: Vec2, scale: number): Vec2[] {
  const dx = tail[0] - head[0];
  const dy = tail[1] - head[1];
  const len = Math.hypot(dx, dy);
  const lenPx = len * scale;
  if (lenPx < 1) return [];
  const dir: Vec2 = [dx / len, dy / len];
  const n: Vec2 = [-dir[1], dir[0]];
  const wPx = Math.min(10, Math.max(3, lenPx * 0.14));
  const w = wPx / scale;
  const mid: Vec2 = [head[0] + dx * 0.18, head[1] + dy * 0.18];
  return [
    head,
    [mid[0] + n[0] * w, mid[1] + n[1] * w],
    tail,
    [mid[0] - n[0] * w, mid[1] - n[1] * w],
  ];
}

export interface GridLine {
  a: Vec2;
  b: Vec2;
  kind: "minor" | "major" | "axisX" | "axisY";
}

/** Grid lines covering the visible world rectangle (capped like the old egui shell). */
export function gridLines(cam: CameraView, w: number, h: number, step: number): GridLine[] {
  if (!(step > 0)) return [];
  const bnd = orthoBounds(cam, w, h);
  const major = step * 5;
  const isMajor = (v: number) => {
    const f = Math.abs(v / major) % 1;
    return f < 1e-4 || f > 1 - 1e-4;
  };
  const out: GridLine[] = [];
  const i0 = Math.floor(bnd.left / step);
  const i1 = Math.min(Math.ceil(bnd.right / step), i0 + 400);
  for (let i = i0; i <= i1; i++) {
    const x = i * step;
    out.push({ a: [x, bnd.bottom], b: [x, bnd.top], kind: isMajor(x) ? "major" : "minor" });
  }
  const j0 = Math.floor(bnd.bottom / step);
  const j1 = Math.min(Math.ceil(bnd.top / step), j0 + 400);
  for (let j = j0; j <= j1; j++) {
    const y = j * step;
    out.push({ a: [bnd.left, y], b: [bnd.right, y], kind: isMajor(y) ? "major" : "minor" });
  }
  out.push({ a: [bnd.left, 0], b: [bnd.right, 0], kind: "axisX" });
  out.push({ a: [0, bnd.bottom], b: [0, bnd.top], kind: "axisY" });
  return out;
}

/** Closed polygon approximating a circle of `radiusPx` screen px around `center` (world). */
export function circlePoints(center: Vec2, radiusPx: number, scale: number, segments = 24): Vec2[] {
  const r = radiusPx / scale;
  const pts: Vec2[] = [];
  for (let i = 0; i < segments; i++) {
    const t = (i / segments) * Math.PI * 2;
    pts.push([center[0] + Math.cos(t) * r, center[1] + Math.sin(t) * r]);
  }
  return pts;
}
