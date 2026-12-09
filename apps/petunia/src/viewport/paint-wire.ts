// Decoder for the binary tile payload the paint commands return (layout in
// crates/petunia_editor/src/paint_wire.rs). Pixels never travel as JSON.

export const TILE_SIZE = 64;
export const TILE_BYTES = TILE_SIZE * TILE_SIZE * 4;
export const FLAG_DOC_CHANGED = 1;
export const FLAG_STATE_CHANGED = 2;
export const FLAG_FULL_IMAGE = 4;

export interface WireTile {
  x: number;
  y: number;
  /** RGBA8, straight alpha, row-major; null = a transparent tile. A view into the payload buffer. */
  data: Uint8Array | null;
}

export interface TilePayload {
  flags: number;
  /** Image id as 16 lowercase hex digits ("" when the payload names no image). */
  image: string;
  tiles: WireTile[];
}

const HEADER = 20;

/** 16 hex digits of a little-endian u64. */
function hexU64(view: DataView, at: number): string {
  const lo = view.getUint32(at, true);
  const hi = view.getUint32(at + 4, true);
  return hi.toString(16).padStart(8, "0") + lo.toString(16).padStart(8, "0");
}

/** Throws on a malformed payload. */
export function decodeTiles(buf: ArrayBuffer): TilePayload {
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);
  if (bytes.length < HEADER || bytes[0] !== 0x50 || bytes[1] !== 0x54 || bytes[2] !== 0x4c || bytes[3] !== 0x31) {
    throw new Error("not a tile payload");
  }
  const flags = bytes[4]!;
  const raw = hexU64(view, 8);
  const image = raw === "0000000000000000" ? "" : raw;
  const n = view.getUint32(16, true);
  const tiles: WireTile[] = [];
  let at = HEADER;
  for (let i = 0; i < n; i++) {
    if (bytes.length < at + 12) throw new Error("payload ends inside a tile header");
    const x = view.getInt32(at, true);
    const y = view.getInt32(at + 4, true);
    const kind = bytes[at + 8]!;
    at += 12;
    if (kind === 0) {
      tiles.push({ x, y, data: null });
    } else if (kind === 1) {
      if (bytes.length < at + TILE_BYTES) throw new Error("payload ends inside tile pixels");
      tiles.push({ x, y, data: bytes.subarray(at, at + TILE_BYTES) });
      at += TILE_BYTES;
    } else {
      throw new Error(`unknown tile kind ${kind}`);
    }
  }
  if (at !== bytes.length) throw new Error("trailing bytes after the last tile");
  return { flags, image, tiles };
}

/** Encode the same layout (used by tests to round-trip against hand-built payloads). */
export function encodeTiles(p: TilePayload): ArrayBuffer {
  const size = HEADER + p.tiles.reduce((n, t) => n + 12 + (t.data ? TILE_BYTES : 0), 0);
  const buf = new ArrayBuffer(size);
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);
  bytes.set([0x50, 0x54, 0x4c, 0x31, p.flags]);
  const id = p.image === "" ? "0000000000000000" : p.image;
  view.setUint32(8, parseInt(id.slice(8), 16), true);
  view.setUint32(12, parseInt(id.slice(0, 8), 16), true);
  view.setUint32(16, p.tiles.length, true);
  let at = HEADER;
  for (const t of p.tiles) {
    view.setInt32(at, t.x, true);
    view.setInt32(at + 4, t.y, true);
    bytes[at + 8] = t.data ? 1 : 0;
    at += 12;
    if (t.data) {
      bytes.set(t.data, at);
      at += TILE_BYTES;
    }
  }
  return buf;
}
