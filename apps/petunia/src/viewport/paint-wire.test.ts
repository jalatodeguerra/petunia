import { describe, expect, it } from "vitest";
import { FLAG_DOC_CHANGED, FLAG_FULL_IMAGE, TILE_BYTES, decodeTiles, encodeTiles } from "./paint-wire";

function tile(seed: number): Uint8Array {
  return Uint8Array.from({ length: TILE_BYTES }, (_, i) => (i + seed) & 255);
}

describe("tile payload", () => {
  it("round trips ids above 2^53, negative tile coordinates and transparent tiles", () => {
    const p = {
      flags: FLAG_DOC_CHANGED | FLAG_FULL_IMAGE,
      image: "deadbeef01234567",
      tiles: [
        { x: -3, y: 7, data: tile(1) },
        { x: 0, y: -1, data: null },
        { x: 2147483647, y: -2147483648, data: tile(9) },
      ],
    };
    const back = decodeTiles(encodeTiles(p));
    expect(back.flags).toBe(5);
    expect(back.image).toBe("deadbeef01234567");
    expect(back.tiles.map((t) => [t.x, t.y, t.data === null])).toEqual([
      [-3, 7, false],
      [0, -1, true],
      [2147483647, -2147483648, false],
    ]);
    expect(Array.from(back.tiles[0]!.data!.subarray(0, 4))).toEqual([1, 2, 3, 4]);
    expect(back.tiles[2]!.data![0]).toBe(9);
  });

  it("decodes what the Rust encoder produces (fixed bytes)", () => {
    // PTL1, flags 2, image 0x0102030405060708, one transparent tile at (1, -2).
    const bytes = [
      0x50, 0x54, 0x4c, 0x31, 2, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1, 1, 0, 0, 0, 1, 0, 0, 0, 254, 255, 255, 255, 0, 0, 0, 0,
    ];
    const p = decodeTiles(new Uint8Array(bytes).buffer);
    expect(p).toEqual({ flags: 2, image: "0102030405060708", tiles: [{ x: 1, y: -2, data: null }] });
  });

  it("reports an empty image as an empty id and rejects damaged payloads", () => {
    expect(decodeTiles(encodeTiles({ flags: 0, image: "", tiles: [] })).image).toBe("");
    const good = new Uint8Array(encodeTiles({ flags: 0, image: "0000000000000001", tiles: [{ x: 0, y: 0, data: tile(0) }] }));
    expect(() => decodeTiles(good.slice(0, good.length - 1).buffer)).toThrow();
    expect(() => decodeTiles(new Uint8Array(24).buffer)).toThrow();
    const bad = good.slice();
    bad[28] = 7;
    expect(() => decodeTiles(bad.buffer)).toThrow();
    const longer = new Uint8Array(good.length + 1);
    longer.set(good);
    expect(() => decodeTiles(longer.buffer)).toThrow();
  });
});
