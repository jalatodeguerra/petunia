// Colour wheel maths (no DOM): HSV conversion, hex entry and the geometry of the hue ring with its
// saturation/value square. Colours are straight-alpha sRGB RGBA8, like the rest of Petunia.

export type Rgba = [number, number, number, number];
export interface Hsv {
  /** Degrees, 0 to 360 (exclusive). */
  h: number;
  /** 0 to 1. */
  s: number;
  /** 0 to 1. */
  v: number;
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

export function rgbToHsv(r: number, g: number, b: number): Hsv {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const max = Math.max(R, G, B);
  const min = Math.min(R, G, B);
  const d = max - min;
  let h = 0;
  if (d > 0) {
    if (max === R) h = ((G - B) / d) % 6;
    else if (max === G) h = (B - R) / d + 2;
    else h = (R - G) / d + 4;
    h *= 60;
    if (h < 0) h += 360;
  }
  return { h, s: max === 0 ? 0 : d / max, v: max };
}

export function hsvToRgb(c: Hsv): [number, number, number] {
  const h = ((c.h % 360) + 360) % 360;
  const s = clamp(c.s, 0, 1);
  const v = clamp(c.v, 0, 1);
  const k = (n: number) => (n + h / 60) % 6;
  const f = (n: number) => v - v * s * Math.max(0, Math.min(k(n), 4 - k(n), 1));
  return [Math.round(f(5) * 255), Math.round(f(3) * 255), Math.round(f(1) * 255)];
}

const hex2 = (n: number) => clamp(Math.round(n), 0, 255).toString(16).padStart(2, "0");

/** `#rrggbb`, or `#rrggbbaa` when the colour is not opaque. */
export function formatHex(c: readonly number[]): string {
  const a = c[3] ?? 255;
  return `#${hex2(c[0]!)}${hex2(c[1]!)}${hex2(c[2]!)}${a === 255 ? "" : hex2(a)}`;
}

/** `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA` (the `#` is optional); null when it is not a colour. */
export function parseHex(text: string): Rgba | null {
  const s = text.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]+$/.test(s)) return null;
  const n = (i: number, len: number) => parseInt(len === 1 ? s[i]! + s[i]! : s.slice(i, i + 2), 16);
  switch (s.length) {
    case 3:
    case 4:
      return [n(0, 1), n(1, 1), n(2, 1), s.length === 4 ? n(3, 1) : 255];
    case 6:
    case 8:
      return [n(0, 2), n(2, 2), n(4, 2), s.length === 8 ? n(6, 2) : 255];
    default:
      return null;
  }
}

/** Where the parts of the picker sit inside a square canvas of `size` CSS pixels. */
export interface WheelGeometry {
  size: number;
  cx: number;
  cy: number;
  outer: number;
  inner: number;
  /** Half the side of the saturation/value square. */
  half: number;
}

export function wheelGeometry(size: number, ringWidth = Math.max(10, size * 0.1)): WheelGeometry {
  const outer = size / 2 - 1;
  const inner = outer - ringWidth;
  // The square sits inside the inner circle with a small gap.
  const half = (inner - 4) / Math.SQRT2;
  return { size, cx: size / 2, cy: size / 2, outer, inner, half };
}

/** Hue (degrees, 0 = red at the top, clockwise) of the ring position at (x, y). */
export function hueAt(g: WheelGeometry, x: number, y: number): number {
  const a = (Math.atan2(x - g.cx, -(y - g.cy)) * 180) / Math.PI;
  return (a + 360) % 360;
}

/** Centre of the ring at `hue`. */
export function ringPoint(g: WheelGeometry, hue: number): [number, number] {
  const r = (g.outer + g.inner) / 2;
  const a = (hue * Math.PI) / 180;
  return [g.cx + Math.sin(a) * r, g.cy - Math.cos(a) * r];
}

/** Saturation (left to right) and value (bottom to top) of the square position at (x, y). */
export function svAt(g: WheelGeometry, x: number, y: number): { s: number; v: number } {
  return {
    s: clamp((x - (g.cx - g.half)) / (2 * g.half), 0, 1),
    v: clamp(1 - (y - (g.cy - g.half)) / (2 * g.half), 0, 1),
  };
}

export function svPoint(g: WheelGeometry, s: number, v: number): [number, number] {
  return [g.cx - g.half + s * 2 * g.half, g.cy - g.half + (1 - v) * 2 * g.half];
}

export type WheelPart = "ring" | "square" | null;

export function wheelHit(g: WheelGeometry, x: number, y: number): WheelPart {
  const d = Math.hypot(x - g.cx, y - g.cy);
  if (d <= g.outer + 1 && d >= g.inner) return "ring";
  if (Math.abs(x - g.cx) <= g.half && Math.abs(y - g.cy) <= g.half) return "square";
  return null;
}

/** Colour after dragging at (x, y) in `part`, starting from `from` (hue is kept for grays). */
export function dragWheel(g: WheelGeometry, part: Exclude<WheelPart, null>, from: Hsv, x: number, y: number): Hsv {
  return part === "ring" ? { ...from, h: hueAt(g, x, y) } : { ...from, ...svAt(g, x, y) };
}
