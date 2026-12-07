import { describe, expect, it } from "vitest";
import type { CameraView } from "../api";
import { isIntegerZoom, pixelTarget, roundHalfUp, snapMatrix } from "./pixel";

const cam = (centerX: number, centerY: number, scale: number): CameraView => ({ centerX, centerY, scale });

describe("snapping", () => {
  it("rounds half up like the baker", () => {
    expect([0.5, 1.5, 2.49, -0.5, -1.5, -0.51, 3].map(roundHalfUp)).toEqual([1, 2, 2, 0, -1, -1, 3]);
  });

  it("snaps only the translation of an attachment matrix", () => {
    expect(snapMatrix([0.6, 0.8, -0.8, 0.6, 10.5, -3.49])).toEqual([0.6, 0.8, -0.8, 0.6, 11, -3]);
  });

  it("is stable: snapping twice changes nothing", () => {
    const once = snapMatrix([1, 0, 0, 1, 2.3, 7.7]);
    expect(snapMatrix(once)).toEqual(once);
  });
});

describe("pixel target", () => {
  it("needs a whole-number zoom of at least 1", () => {
    expect(isIntegerZoom(3)).toBe(true);
    expect(isIntegerZoom(3.0004)).toBe(true);
    expect(isIntegerZoom(2.5)).toBe(false);
    expect(isIntegerZoom(0.5)).toBe(false);
    expect(pixelTarget(cam(0, 0, 2.5), 100, 100)).toBeNull();
  });

  it("covers the viewport in whole art pixels", () => {
    const t = pixelTarget(cam(0, 0, 4), 100, 60)!;
    // 100 / 4 = 25 art pixels wide centred on 0: [-12.5, 12.5] -> [-13, 13]
    expect([t.x0, t.x1, t.width]).toEqual([-13, 13, 26]);
    expect([t.y0, t.y1, t.height]).toEqual([-8, 8, 16]);
    expect(t.zoom).toBe(4);
  });

  it("the target contains the whole view and is at most one pixel larger on each side", () => {
    for (const [cx, cy, s] of [[0.3, -7.9, 3], [100.5, 50.25, 7], [-4, 4, 1]] as const) {
      const t = pixelTarget(cam(cx, cy, s), 801, 603)!;
      expect(t.x0).toBeLessThanOrEqual(cx - 801 / 2 / s);
      expect(t.x1).toBeGreaterThanOrEqual(cx + 801 / 2 / s);
      expect(t.width * s - 801).toBeLessThan(2 * s);
      expect(Number.isInteger(t.x0) && Number.isInteger(t.y1)).toBe(true);
    }
  });
});
