import { describe, expect, it } from "vitest";
import { circleWorld, heatColor, heatColors, pressureOf, splitVertices, wireEdges } from "./mesh-logic";

describe("heatColor", () => {
  it("runs blue, cyan, green, yellow, red", () => {
    expect(heatColor(0)).toEqual([0, 0, 1]);
    expect(heatColor(0.25)).toEqual([0, 1, 1]);
    expect(heatColor(0.5)).toEqual([0, 1, 0]);
    expect(heatColor(0.75)).toEqual([1, 1, 0]);
    expect(heatColor(1)).toEqual([1, 0, 0]);
  });
  it("clamps and survives bad input", () => {
    expect(heatColor(-3)).toEqual([0, 0, 1]);
    expect(heatColor(9)).toEqual([1, 0, 0]);
    expect(heatColor(NaN)).toEqual([0, 0, 1]);
    const mid = heatColor(0.125);
    expect(mid[0]).toBe(0);
    expect(mid[1]).toBeCloseTo(0.5);
    expect(mid[2]).toBe(1);
  });
  it("makes three numbers per weight", () => {
    expect(heatColors([0, 1, 0.5])).toHaveLength(9);
  });
});

describe("wireEdges", () => {
  it("lists each edge once and splits out the outline", () => {
    // A square outline 0-1-2-3 with a diagonal.
    const idx = [0, 1, 2, 0, 2, 3];
    const { edges, hullEdges } = wireEdges(idx, 4);
    expect(hullEdges.length / 2).toBe(4);
    expect(edges).toEqual([2, 0]);
  });
  it("treats everything as interior when there is no outline", () => {
    const { edges, hullEdges } = wireEdges([0, 1, 2], 0);
    expect(hullEdges).toEqual([]);
    expect(edges.length).toBe(6);
  });
});

describe("splitVertices", () => {
  it("separates selected points", () => {
    const r = splitVertices({ positions: [0, 0, 1, 1, 2, 2], selected: [1] });
    expect(r.selected).toEqual([1, 1]);
    expect(r.plain).toEqual([0, 0, 2, 2]);
  });
});

describe("circleWorld", () => {
  it("makes a closed ring of the given radius", () => {
    const c = circleWorld(10, 5, 3, 8);
    expect(c).toHaveLength(16);
    expect(c[0]).toBeCloseTo(13);
    expect(c[1]).toBeCloseTo(5);
    for (let i = 0; i < c.length; i += 2) expect(Math.hypot(c[i]! - 10, c[i + 1]! - 5)).toBeCloseTo(3);
  });
});

describe("pressureOf", () => {
  it("uses the pen pressure and 1 for a mouse", () => {
    expect(pressureOf({ pointerType: "pen", pressure: 0.3 })).toBe(0.3);
    expect(pressureOf({ pointerType: "mouse", pressure: 0.5 })).toBe(1);
    expect(pressureOf({ pointerType: "pen", pressure: 4 })).toBe(1);
    expect(pressureOf({ pointerType: "pen", pressure: NaN })).toBe(1);
  });
});
