import { describe, expect, it } from "vitest";
import { dragWheel, formatHex, hsvToRgb, hueAt, parseHex, ringPoint, rgbToHsv, svAt, svPoint, wheelGeometry, wheelHit } from "./color-math";

describe("hsv", () => {
  it("round trips every 5th rgb value", () => {
    for (let r = 0; r < 256; r += 5) {
      for (let g = 0; g < 256; g += 5) {
        for (let b = 0; b < 256; b += 5) {
          expect(hsvToRgb(rgbToHsv(r, g, b))).toEqual([r, g, b]);
        }
      }
    }
  });

  it("knows the primaries and keeps hue for grays", () => {
    expect(rgbToHsv(255, 0, 0)).toEqual({ h: 0, s: 1, v: 1 });
    expect(rgbToHsv(0, 255, 0).h).toBeCloseTo(120);
    expect(rgbToHsv(0, 0, 255).h).toBeCloseTo(240);
    expect(rgbToHsv(128, 128, 128)).toMatchObject({ s: 0 });
    expect(hsvToRgb({ h: 360, s: 1, v: 1 })).toEqual([255, 0, 0]);
    expect(hsvToRgb({ h: -120, s: 1, v: 1 })).toEqual([0, 0, 255]);
  });
});

describe("hex", () => {
  it("formats opaque and translucent colours", () => {
    expect(formatHex([255, 128, 0, 255])).toBe("#ff8000");
    expect(formatHex([1, 2, 3, 4])).toBe("#01020304");
  });
  it("parses the four forms and rejects the rest", () => {
    expect(parseHex("#f80")).toEqual([255, 136, 0, 255]);
    expect(parseHex("f80a")).toEqual([255, 136, 0, 170]);
    expect(parseHex(" #FF8000 ")).toEqual([255, 128, 0, 255]);
    expect(parseHex("#ff800080")).toEqual([255, 128, 0, 128]);
    for (const bad of ["", "#12", "#12345", "zzzzzz", "#1234567"]) expect(parseHex(bad)).toBeNull();
  });
});

describe("wheel geometry", () => {
  const g = wheelGeometry(200);
  it("hue runs clockwise from the top", () => {
    expect(hueAt(g, g.cx, 0)).toBeCloseTo(0);
    expect(hueAt(g, g.size, g.cy)).toBeCloseTo(90);
    expect(hueAt(g, g.cx, g.size)).toBeCloseTo(180);
    expect(hueAt(g, 0, g.cy)).toBeCloseTo(270);
  });
  it("ring points map back to their hue", () => {
    for (const h of [0, 33, 90, 200, 359]) {
      const [x, y] = ringPoint(g, h);
      expect(hueAt(g, x, y)).toBeCloseTo(h, 5);
      expect(wheelHit(g, x, y)).toBe("ring");
    }
  });
  it("the square maps saturation right and value up, clamped at the edges", () => {
    expect(svAt(g, g.cx - g.half, g.cy + g.half)).toEqual({ s: 0, v: 0 });
    expect(svAt(g, g.cx + g.half, g.cy - g.half)).toEqual({ s: 1, v: 1 });
    expect(svAt(g, -50, 999)).toEqual({ s: 0, v: 0 });
    const [x, y] = svPoint(g, 0.25, 0.75);
    const back = svAt(g, x, y);
    expect(back.s).toBeCloseTo(0.25);
    expect(back.v).toBeCloseTo(0.75);
    expect(wheelHit(g, x, y)).toBe("square");
    expect(wheelHit(g, 0, 0)).toBeNull();
  });
  it("the square fits inside the ring", () => {
    expect(Math.hypot(g.half, g.half)).toBeLessThan(g.inner);
  });
  it("dragging the ring keeps s and v; the square keeps the hue", () => {
    const start = { h: 10, s: 0.5, v: 0.5 };
    expect(dragWheel(g, "ring", start, g.size, g.cy)).toMatchObject({ s: 0.5, v: 0.5 });
    expect(dragWheel(g, "square", start, g.cx, g.cy).h).toBe(10);
  });
});
