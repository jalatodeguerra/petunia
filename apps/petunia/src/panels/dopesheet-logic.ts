// Pure dope sheet maths (no DOM): frame <-> x with zoom and pan, row layout, hit testing, box
// select, cel hold spans and layer drop targets. Unit-tested in dopesheet-logic.test.ts.
//
// Frame f is the column [f, f + 1) of the sheet; marks (key diamonds, the playhead, ruler labels)
// sit at the column centre, cel cells start at the column's left edge. Keys carry exact ticks, so a
// key can sit between columns (Aseprite's variable frame durations): its position is `t / frameTicks`.
import type { DopeKeyView, DopeRowView } from "../api";

export const ROW_H = 26;
export const RULER_H = 26;
export const MIN_PPF = 2;
export const MAX_PPF = 120;
/** Half the size of a key diamond's hit area, in pixels. */
export const KEY_HIT = 7;

/** The horizontal and vertical window onto the sheet. */
export interface SheetView {
  /** Frame at the left edge of the canvas (fractional). */
  x0: number;
  /** Pixels per frame. */
  ppf: number;
  /** Vertical scroll in pixels (0 = first row at the top). */
  scrollY: number;
  /** Canvas size in pixels (rows area, below the ruler). */
  width: number;
  height: number;
}

export function makeView(width: number, height: number, end: number): SheetView {
  return fitAll({ x0: 0, ppf: 12, scrollY: 0, width, height }, end);
}

/** Show frames 0..end across the width. */
export function fitAll(v: SheetView, end: number): SheetView {
  const ppf = clampPpf((Math.max(1, v.width) - 24) / Math.max(1, end + 1));
  return { ...v, ppf, x0: -12 / ppf };
}

export function clampPpf(ppf: number): number {
  return Math.min(MAX_PPF, Math.max(MIN_PPF, ppf));
}

/** Left edge of column `frame` (also where a cel cell starts). */
export function frameToX(frame: number, v: SheetView): number {
  return (frame - v.x0) * v.ppf;
}

/** Centre of column `frame`: where key diamonds, the playhead and ruler labels sit. */
export function frameCenterX(frame: number, v: SheetView): number {
  return frameToX(frame, v) + v.ppf / 2;
}

/** The fractional frame at pixel `x`. */
export function xToFrameF(x: number, v: SheetView): number {
  return x / v.ppf + v.x0;
}

/** The column under pixel `x`, clamped to 0..end. */
export function columnAt(x: number, v: SheetView, end: number): number {
  return Math.min(end, Math.max(0, Math.floor(xToFrameF(x, v))));
}

/** Zoom by `factor` keeping the frame under `cursorX` fixed. */
export function zoomAt(v: SheetView, factor: number, cursorX: number): SheetView {
  const ppf = clampPpf(v.ppf * factor);
  const f = xToFrameF(cursorX, v);
  return { ...v, ppf, x0: f - cursorX / ppf };
}

/** Pan by `dx` pixels (content follows the pointer) and `dy` pixels of vertical scroll. */
export function panBy(v: SheetView, dx: number, dy: number, rowCount: number, end: number): SheetView {
  const x0 = v.x0 - dx / v.ppf;
  const span = v.width / v.ppf;
  // Keep a little of the clip in view at either end.
  const lo = -span + 2;
  const hi = end + 1 - 2;
  return {
    ...v,
    x0: Math.min(hi, Math.max(lo, x0)),
    scrollY: clampScroll(v.scrollY - dy, v.height, rowCount),
  };
}

export function contentHeight(rowCount: number): number {
  return rowCount * ROW_H;
}

export function clampScroll(y: number, height: number, rowCount: number): number {
  return Math.max(0, Math.min(y, Math.max(0, contentHeight(rowCount) - height)));
}

/** Top of row `i` in canvas coordinates (below the ruler). */
export function rowTop(i: number, v: SheetView): number {
  return i * ROW_H - v.scrollY;
}

/** The row at canvas y (below the ruler), or -1. */
export function rowAt(y: number, v: SheetView, rowCount: number): number {
  const i = Math.floor((y + v.scrollY) / ROW_H);
  return i >= 0 && i < rowCount ? i : -1;
}

/** Position of a key in (fractional) frames. */
export function keyFrame(t: number, frameTicks: number): number {
  return t / Math.max(1, frameTicks);
}

export interface Hit {
  row: number;
  /** Index into the row's keys, or -1 for empty space. */
  key: number;
  /** The column under the pointer. */
  frame: number;
}

/** What is under canvas point (x, y): a key mark or only a cell. */
export function hitTest(rows: DopeRowView[], x: number, y: number, v: SheetView, frameTicks: number, end: number): Hit | null {
  const row = rowAt(y, v, rows.length);
  if (row < 0) return null;
  const frame = columnAt(x, v, end);
  const r = rows[row]!;
  let best = -1;
  let bestD = Infinity;
  r.keys.forEach((k, i) => {
    if (k.synthetic) return;
    const f = keyFrame(k.t, frameTicks);
    // Diamonds are hit around their centre; a cel cell is hit over its first column.
    const [x0, x1] =
      k.kind === "cel" ? [frameToX(f, v), frameToX(f, v) + Math.max(v.ppf, 2 * KEY_HIT)] : [frameCenterX(f, v) - KEY_HIT, frameCenterX(f, v) + KEY_HIT];
    if (x >= x0 && x <= x1) {
      const d = Math.abs(x - (x0 + x1) / 2);
      if (d < bestD) {
        bestD = d;
        best = i;
      }
    }
  });
  return { row, key: best, frame };
}

export interface Rect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export function normRect(a: [number, number], b: [number, number]): Rect {
  return { x0: Math.min(a[0], b[0]), y0: Math.min(a[1], b[1]), x1: Math.max(a[0], b[0]), y1: Math.max(a[1], b[1]) };
}

/** Keys whose mark lies inside `rect` (canvas coordinates), as `[row id, ticks]` picks. */
export function boxPicks(rows: DopeRowView[], rect: Rect, v: SheetView, frameTicks: number): [string, number][] {
  const out: [string, number][] = [];
  rows.forEach((r, i) => {
    const top = rowTop(i, v);
    if (top + ROW_H < rect.y0 || top > rect.y1) return;
    for (const k of r.keys) {
      if (k.synthetic) continue;
      const f = keyFrame(k.t, frameTicks);
      const cx = k.kind === "cel" ? frameToX(f, v) + v.ppf / 2 : frameCenterX(f, v);
      if (cx >= rect.x0 && cx <= rect.x1) out.push([r.id, k.t]);
    }
  });
  return out;
}

/** Whole frames a drag of `dx` pixels moves keys by. */
export function dragFrames(dx: number, ppf: number): number {
  return ppf > 0 ? Math.round(dx / ppf) : 0;
}

/** Clamp a drag so the selected keys stay within the clip (mirrors the Rust clamp). */
export function clampDragFrames(delta: number, selected: DopeKeyView[], frameTicks: number, duration: number): number {
  if (selected.length === 0) return 0;
  let lo = Infinity;
  let hi = -Infinity;
  for (const k of selected) {
    lo = Math.min(lo, k.t);
    hi = Math.max(hi, k.t);
  }
  const minFrames = Math.ceil(-lo / frameTicks);
  const maxFrames = Math.floor((duration - hi) / frameTicks);
  return Math.max(minFrames, Math.min(maxFrames, delta));
}

export interface CelSpan {
  key: DopeKeyView;
  /** Frames: start of the cell and where the hold ends (the next cel key or the clip end). */
  from: number;
  to: number;
}

/** Cells of a layer row: each cel key holds until the next cel key (or the end of the clip). */
export function celSpans(keys: DopeKeyView[], frameTicks: number, end: number): CelSpan[] {
  const cels = keys.filter((k) => k.kind === "cel").sort((a, b) => a.t - b.t);
  return cels.map((k, i) => ({
    key: k,
    from: keyFrame(k.t, frameTicks),
    to: i + 1 < cels.length ? keyFrame(cels[i + 1]!.t, frameTicks) : end + 1,
  }));
}

/** A stable fill colour per cel label (hue spread by the golden angle), as an HSL string. */
export function celColor(label: string, selected: boolean): string {
  const n = Number.parseInt(label, 10);
  const hue = Number.isFinite(n) ? (n * 137.508) % 360 : 0;
  return `hsl(${hue.toFixed(0)} ${selected ? 62 : 38}% ${selected ? 56 : 40}%)`;
}

/** Ruler steps: a label every `step` frames so labels are at least `minPx` apart. */
export function rulerStep(ppf: number, minPx = 38): number {
  const nice = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000];
  return nice.find((n) => n * ppf >= minPx) ?? 1000;
}

/** Frame range (inclusive) visible in the canvas. */
export function visibleFrames(v: SheetView, end: number): [number, number] {
  return [Math.max(0, Math.floor(v.x0)), Math.min(end, Math.ceil(v.x0 + v.width / v.ppf))];
}

// ----- layer drag and drop -----

export type DropZone = "above" | "into" | "below";

export interface DropTarget {
  /** Group row id, or null for the top level. */
  parent: string | null;
  /** Index in the parent's back-to-front child list (after the dragged node is removed). */
  index: number;
}

/** Large enough to mean "front-most" for any group; Rust clamps it to the child count. */
export const FRONT = 1_000_000;

const isLayerRow = (r: DopeRowView) => r.kind === "layer" || r.kind === "group";

/** Which zone of a row the pointer is in: bands for groups, halves for layers. */
export function dropZone(yInRow: number, kind: DopeRowView["kind"]): DropZone {
  const f = yInRow / ROW_H;
  if (kind === "group") return f < 0.3 ? "above" : f > 0.7 ? "below" : "into";
  return f < 0.5 ? "above" : "below";
}

/** Index of the end (exclusive) of the block that starts at row `i` (the row and its children). */
export function blockEnd(rows: DopeRowView[], i: number): number {
  const d = rows[i]!.depth;
  let j = i + 1;
  while (j < rows.length && rows[j]!.depth > d && isLayerRow(rows[j]!)) j++;
  return j;
}

/** The layer rows are the rows up to the "Bones" section; the parent group of row `i`, or null. */
export function parentOf(rows: DopeRowView[], i: number): number {
  const d = rows[i]!.depth;
  if (d === 0) return -1;
  for (let j = i - 1; j >= 0; j--) {
    if (rows[j]!.kind === "group" && rows[j]!.depth === d - 1) return j;
  }
  return -1;
}

/**
 * Where dropping row `drag` on `over` in `zone` puts it, or null when that is not allowed
 * (not a layer row, or into itself). Rows are front-most first, storage is back to front.
 */
export function dropTarget(rows: DopeRowView[], drag: number, over: number, zone: DropZone): DropTarget | null {
  const d = rows[drag];
  const o = rows[over];
  if (!d || !o || !isLayerRow(d) || !isLayerRow(o)) return null;
  // Not into itself or its own children.
  if (over >= drag && over < blockEnd(rows, drag)) return null;
  if (zone === "into" && o.kind === "group") return { parent: o.id, index: FRONT };
  if (zone === "below" && o.kind === "group" && o.expanded && blockEnd(rows, over) > over + 1) {
    // Just below an open group is its first (front-most) child slot.
    return { parent: o.id, index: FRONT };
  }
  const pRow = parentOf(rows, over);
  const parent = pRow >= 0 ? rows[pRow]!.id : null;
  // Siblings of `over` in UI order (front-most first), without the dragged block.
  const siblings: number[] = [];
  const firstLayer = rows.findIndex(isLayerRow);
  const start = pRow >= 0 ? pRow + 1 : firstLayer;
  const afterLayers = rows.findIndex((r, i) => i >= firstLayer && !isLayerRow(r));
  const limit = pRow >= 0 ? blockEnd(rows, pRow) : afterLayers < 0 ? rows.length : afterLayers;
  for (let j = start; j >= 0 && j < limit; ) {
    if (rows[j]!.depth === o.depth) siblings.push(j);
    j = blockEnd(rows, j);
  }
  const rest = siblings.filter((s) => s !== drag);
  const at = rest.indexOf(over);
  if (at < 0) return null;
  const gap = zone === "above" ? at : at + 1;
  return { parent, index: rest.length - gap };
}
