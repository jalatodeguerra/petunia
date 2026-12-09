import { describe, expect, it } from "vitest";
import { TILE_BYTES, TILE_SIZE } from "./paint-wire";
import { RasterBuffer } from "./raster-buffer";

const solid = (r: number, g = 0, b = 0, a = 255): Uint8Array => {
  const t = new Uint8Array(TILE_BYTES);
  for (let i = 0; i < TILE_BYTES; i += 4) t.set([r, g, b, a], i);
  return t;
};

describe("RasterBuffer", () => {
  it("covers the tile box and keeps old pixels when it grows to negative tiles", () => {
    const b = new RasterBuffer();
    expect(b.empty).toBe(true);
    b.setTile(0, 0, solid(10));
    b.setTile(-2, 1, solid(20));
    expect([b.x0, b.y0, b.width, b.height]).toEqual([-2 * TILE_SIZE, 0, 3 * TILE_SIZE, 2 * TILE_SIZE]);
    expect(b.pixel(5, 5)).toEqual([10, 0, 0, 255]);
    expect(b.pixel(-2 * TILE_SIZE + 3, TILE_SIZE + 3)).toEqual([20, 0, 0, 255]);
    expect(b.pixel(-1, 0)).toEqual([0, 0, 0, 0]);
    expect(b.pixel(1000, 1000)).toEqual([0, 0, 0, 0]);
  });

  it("clears a tile and ignores clearing a tile it never had", () => {
    const b = new RasterBuffer();
    expect(b.setTile(5, 5, null)).toBe(false);
    expect(b.empty).toBe(true);
    b.setTile(0, 0, solid(1));
    b.setTile(0, 0, null);
    expect(b.pixel(3, 3)).toEqual([0, 0, 0, 0]);
  });

  it("a full payload replaces the content; a patch keeps the rest", () => {
    const b = new RasterBuffer();
    b.apply([{ x: 0, y: 0, data: solid(1) }, { x: 1, y: 0, data: solid(2) }], true);
    b.apply([{ x: 1, y: 0, data: solid(9) }], false);
    expect(b.pixel(1, 1)[0]).toBe(1);
    expect(b.pixel(TILE_SIZE + 1, 1)[0]).toBe(9);
    b.apply([{ x: 4, y: 4, data: solid(7) }], true);
    expect(b.pixel(1, 1)).toEqual([0, 0, 0, 0]);
    expect([b.x0, b.y0, b.width]).toEqual([4 * TILE_SIZE, 4 * TILE_SIZE, TILE_SIZE]);
  });

  it("previews pixels: put, blend over and erase", () => {
    const b = new RasterBuffer();
    b.put(70, -3, [255, 0, 0, 255]);
    expect(b.pixel(70, -3)).toEqual([255, 0, 0, 255]);
    b.blend(70, -3, [0, 0, 255, 255], 0.5);
    const p = b.pixel(70, -3);
    expect(p[3]).toBe(255);
    expect(p[0]).toBeGreaterThan(100);
    expect(p[2]).toBeGreaterThan(100);
    b.erase(70, -3, 1);
    expect(b.pixel(70, -3)).toEqual([0, 0, 0, 0]);
    const before = b.rev;
    b.erase(5000, 5000);
    expect(b.rev).toBe(before);
  });

  it("revision changes with every edit", () => {
    const b = new RasterBuffer();
    const r0 = b.rev;
    b.setTile(0, 0, solid(1));
    expect(b.rev).toBeGreaterThan(r0);
  });

  it("refuses a bounding box far larger than it can hold instead of allocating it", () => {
    const b = new RasterBuffer();
    b.setTile(0, 0, solid(7));
    expect(b.setTile(1000, 1000, solid(9))).toBe(false);
    expect(b.limited).toBe(true);
    expect(b.width).toBe(TILE_SIZE);
    expect(b.pixel(3, 3)).toEqual([7, 0, 0, 255]);
    // A full payload of two far-apart tiles allocates nothing.
    const full = new RasterBuffer();
    full.apply(
      [
        { x: 0, y: 0, data: solid(1) },
        { x: 4000, y: 4000, data: solid(2) },
      ],
      true,
    );
    expect(full.limited).toBe(true);
    expect(full.data.length).toBe(0);
    expect(full.empty).toBe(true);
    // put() far away is dropped, too.
    b.put(300000, 300000, [1, 2, 3, 255]);
    expect(b.width).toBe(TILE_SIZE);
    expect(b.data.length).toBe(TILE_SIZE * TILE_SIZE * 4);
  });
});
