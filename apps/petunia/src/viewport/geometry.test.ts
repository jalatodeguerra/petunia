import { describe, expect, it } from "vitest";
import { boneOutline, circlePoints, gridLines, orthoBounds, screenToWorld, worldToScreen } from "./geometry";

const cam = { centerX: 10, centerY: -4, scale: 2 };

describe("world<->screen", () => {
  it("matches the contract formula incl. Y flip", () => {
    const [sx, sy] = worldToScreen(cam, 800, 600, [13, -1]);
    expect(sx).toBe(400 + (13 - 10) * 2);
    expect(sy).toBe(300 - (-1 - -4) * 2);
  });
  it("center maps to element center", () => {
    expect(worldToScreen(cam, 800, 600, [10, -4])).toEqual([400, 300]);
  });
  it("round trips", () => {
    const p = screenToWorld(cam, 800, 600, worldToScreen(cam, 800, 600, [3.5, 7.25]));
    expect(p[0]).toBeCloseTo(3.5);
    expect(p[1]).toBeCloseTo(7.25);
  });
  it("ortho bounds agree with worldToScreen corners", () => {
    const b = orthoBounds(cam, 800, 600);
    expect(worldToScreen(cam, 800, 600, [b.left, b.top])).toEqual([0, 0]);
    expect(worldToScreen(cam, 800, 600, [b.right, b.bottom])).toEqual([800, 600]);
  });
});

describe("boneOutline", () => {
  it("is empty for sub-pixel bones", () => {
    expect(boneOutline([0, 0], [0.1, 0], 2)).toEqual([]);
  });
  it("tapers: shoulder at 18% with clamped width in px", () => {
    // length 100 world, scale 1 => 100 px, w = clamp(14, 3, 10) = 10
    const o = boneOutline([0, 0], [100, 0], 1);
    expect(o[0]).toEqual([0, 0]);
    expect(o[2]).toEqual([100, 0]);
    expect(o[1]![0]).toBeCloseTo(18);
    expect(o[1]![1]).toBeCloseTo(10);
    expect(o[3]![1]).toBeCloseTo(-10);
  });
  it("width converts px to world via 1/scale and clamps low", () => {
    // 10 world * 2 = 20 px => 0.14*20 = 2.8 -> clamped to 3 px => 1.5 world
    const o = boneOutline([0, 0], [0, 10], 2);
    expect(Math.abs(o[1]![0])).toBeCloseTo(1.5);
    expect(o[1]![1]).toBeCloseTo(1.8);
  });
});

describe("gridLines", () => {
  it("includes axes and marks majors every 5 steps", () => {
    const g = gridLines({ centerX: 0, centerY: 0, scale: 10 }, 100, 100, 1);
    expect(g.filter((l) => l.kind === "axisX")).toHaveLength(1);
    expect(g.filter((l) => l.kind === "axisY")).toHaveLength(1);
    const vx = g.find((l) => l.kind === "major" && l.a[0] === 5);
    expect(vx).toBeDefined();
    expect(g.find((l) => l.kind === "minor" && l.a[0] === 3)).toBeDefined();
  });
  it("returns nothing for a bad step", () => {
    expect(gridLines(cam, 100, 100, 0)).toEqual([]);
  });
});

describe("circlePoints", () => {
  it("has radius radiusPx/scale", () => {
    const pts = circlePoints([1, 1], 5, 2, 8);
    expect(pts).toHaveLength(8);
    expect(Math.hypot(pts[0]![0] - 1, pts[0]![1] - 1)).toBeCloseTo(2.5);
  });
});
