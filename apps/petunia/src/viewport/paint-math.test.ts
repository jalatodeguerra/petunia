import { describe, expect, it } from "vitest";
import type { CameraView } from "../api";
import { RasterBuffer } from "./raster-buffer";
import { StrokePreview, applyAffine, bresenham, dabCoverage, invertAffine, screenToCel, type Affine } from "./paint-math";

const cam: CameraView = { centerX: 10, centerY: -4, scale: 4 };

describe("pointer to cel mapping", () => {
  it("inverts a rotated, translated cel matrix", () => {
    // 90 degrees: cel (u, v) -> world (-v + 5, u + 2)
    const m: Affine = [0, 1, -1, 0, 5, 2];
    const inv = invertAffine(m)!;
    const [x, y] = applyAffine(m, 7, 3);
    expect(applyAffine(inv, x, y)).toEqual([7, 3]);
    expect(invertAffine([0, 0, 0, 0, 1, 1])).toBeNull();
  });

  it("maps a viewport pixel through camera and bone matrix like Rust", () => {
    // Identity bone, cel pixels Y down: (u, v) -> (u, -v).
    const celToWorld: Affine = [1, 0, 0, -1, 0, 0];
    // The viewport centre (200, 100) is the camera centre (10, -4) = cel (10, 4).
    const [u, v] = screenToCel(cam, 400, 200, celToWorld, 200, 100)!;
    expect(u).toBeCloseTo(10);
    expect(v).toBeCloseTo(4);
    // One art pixel right and down on screen is +1/4 cel pixel per screen pixel.
    const [u2, v2] = screenToCel(cam, 400, 200, celToWorld, 204, 104)!;
    expect(u2 - u).toBeCloseTo(1);
    expect(v2 - v).toBeCloseTo(1);
  });
});

describe("stroke preview", () => {
  const red = [255, 0, 0, 255] as const;
  it("bresenham includes both ends and is 8-connected", () => {
    const pts = bresenham(0, 0, 5, 2);
    expect(pts[0]).toEqual([0, 0]);
    expect(pts[pts.length - 1]).toEqual([5, 2]);
    for (let i = 1; i < pts.length; i++) {
      expect(Math.abs(pts[i]![0] - pts[i - 1]![0])).toBeLessThanOrEqual(1);
      expect(Math.abs(pts[i]![1] - pts[i - 1]![1])).toBeLessThanOrEqual(1);
    }
  });

  it("pencil draws a connected line and the eraser removes it", () => {
    const b = new RasterBuffer();
    const base = { size: 1, brushSize: 8, hardness: 1, opacity: 1, pressure: false, color: red };
    const pen = new StrokePreview(b, { ...base, tool: "pencil" });
    pen.add(1.5, 1.5, 1);
    pen.add(6.2, 1.9, 1);
    for (let x = 1; x <= 6; x++) expect(b.pixel(x, 1)[3]).toBe(255);
    const er = new StrokePreview(b, { ...base, tool: "eraser" });
    er.add(3.5, 1.5, 1);
    expect(b.pixel(3, 1)[3]).toBe(0);
    expect(b.pixel(4, 1)[3]).toBe(255);
  });

  it("a thick pencil is centred on the pointer", () => {
    const b = new RasterBuffer();
    new StrokePreview(b, { tool: "pencil", size: 3, brushSize: 1, hardness: 1, opacity: 1, pressure: false, color: red }).add(10.5, 10.5, 1);
    expect(b.pixel(9, 9)[3]).toBe(255);
    expect(b.pixel(11, 11)[3]).toBe(255);
    expect(b.pixel(12, 12)[3]).toBe(0);
  });

  it("the soft brush fades to the edge and pressure shrinks and thins it", () => {
    expect(dabCoverage(0, 10, 0, 1)).toBe(1);
    expect(dabCoverage(5, 10, 0, 1)).toBeCloseTo(0.5);
    expect(dabCoverage(10.5, 10, 0, 1)).toBe(0);
    const params = { tool: "brush", size: 1, brushSize: 20, hardness: 0, opacity: 1, pressure: true, color: red } as const;
    const full = new RasterBuffer();
    new StrokePreview(full, params).add(30.5, 30.5, 1);
    const light = new RasterBuffer();
    new StrokePreview(light, params).add(30.5, 30.5, 0.1);
    expect(full.pixel(30, 30)[3]).toBeGreaterThan(light.pixel(30, 30)[3]);
    expect(full.pixel(38, 30)[3]).toBeGreaterThan(0);
    expect(light.pixel(38, 30)[3]).toBe(0);
  });

  it("brush spacing fills a gap between samples", () => {
    const b = new RasterBuffer();
    const s = new StrokePreview(b, { tool: "brush", size: 1, brushSize: 6, hardness: 1, opacity: 1, pressure: false, color: red });
    s.add(10.5, 10.5, 1);
    s.add(40.5, 10.5, 1);
    for (const x of [12, 20, 28, 36]) expect(b.pixel(x, 10)[3]).toBe(255);
  });
});
