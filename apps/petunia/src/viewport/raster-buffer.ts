// CPU copy of one drawn image, kept in step with Rust's tiles. Pure data (no three.js), so it is
// unit-tested. The buffer covers the tile-aligned box of every tile seen so far and grows when a
// stroke reaches a new tile; the GPU texture is built from it by raster-store.ts.
import { TILE_SIZE, type WireTile } from "./paint-wire";

/** Longest side of a buffer (and so of its GPU texture), in pixels. */
export const MAX_SIDE = 8192;
/** Most pixels one buffer may hold (128 MiB of RGBA). A sparse image whose tile box is larger is not drawn. */
export const MAX_PIXELS = 8192 * 4096;
export const TOO_LARGE_MESSAGE = "This drawing spans too large an area to show; part of it is hidden. Move distant art closer together.";

export class RasterBuffer {
  /** Tiles were refused because the buffer would exceed MAX_SIDE / MAX_PIXELS. */
  limited = false;
  /** Pixel origin of the buffer in cel pixels (a multiple of the tile size). */
  x0 = 0;
  y0 = 0;
  width = 0;
  height = 0;
  data = new Uint8Array(0);
  /** Bumped on every change (thumbnails and textures compare it). */
  rev = 0;

  get empty(): boolean {
    return this.width === 0;
  }

  /** Whether a buffer of this size may be allocated. */
  static fits(w: number, h: number): boolean {
    return w <= MAX_SIDE && h <= MAX_SIDE && w * h <= MAX_PIXELS;
  }

  /** Make the buffer cover tile (tx, ty), reallocating if needed. Returns true if it grew; `null` when it would be too large. */
  private cover(tx: number, ty: number): boolean | null {
    const px = tx * TILE_SIZE;
    const py = ty * TILE_SIZE;
    if (this.empty) {
      this.x0 = px;
      this.y0 = py;
      this.width = TILE_SIZE;
      this.height = TILE_SIZE;
      this.data = new Uint8Array(TILE_SIZE * TILE_SIZE * 4);
      return true;
    }
    const nx0 = Math.min(this.x0, px);
    const ny0 = Math.min(this.y0, py);
    const nx1 = Math.max(this.x0 + this.width, px + TILE_SIZE);
    const ny1 = Math.max(this.y0 + this.height, py + TILE_SIZE);
    if (nx0 === this.x0 && ny0 === this.y0 && nx1 - nx0 === this.width && ny1 - ny0 === this.height) return false;
    const w = nx1 - nx0;
    const h = ny1 - ny0;
    if (!RasterBuffer.fits(w, h)) {
      this.limited = true;
      return null;
    }
    const next = new Uint8Array(w * h * 4);
    for (let row = 0; row < this.height; row++) {
      const src = row * this.width * 4;
      const dst = ((this.y0 - ny0 + row) * w + (this.x0 - nx0)) * 4;
      next.set(this.data.subarray(src, src + this.width * 4), dst);
    }
    this.x0 = nx0;
    this.y0 = ny0;
    this.width = w;
    this.height = h;
    this.data = next;
    return true;
  }

  /** Write one tile (null = transparent). Returns true when the buffer was reallocated. */
  setTile(tx: number, ty: number, tile: Uint8Array | null): boolean {
    if (tile === null && (this.empty || !this.covers(tx, ty))) return false;
    const grew = this.cover(tx, ty);
    if (grew === null) return false;
    const ox = tx * TILE_SIZE - this.x0;
    const oy = ty * TILE_SIZE - this.y0;
    for (let row = 0; row < TILE_SIZE; row++) {
      const dst = ((oy + row) * this.width + ox) * 4;
      if (tile) this.data.set(tile.subarray(row * TILE_SIZE * 4, (row + 1) * TILE_SIZE * 4), dst);
      else this.data.fill(0, dst, dst + TILE_SIZE * 4);
    }
    this.rev++;
    return grew;
  }

  covers(tx: number, ty: number): boolean {
    const px = tx * TILE_SIZE;
    const py = ty * TILE_SIZE;
    return px >= this.x0 && py >= this.y0 && px + TILE_SIZE <= this.x0 + this.width && py + TILE_SIZE <= this.y0 + this.height;
  }

  /** Apply a payload: a full image replaces everything, a patch only touches its tiles. */
  apply(tiles: WireTile[], full: boolean): boolean {
    let grew = false;
    if (full) {
      this.x0 = this.y0 = this.width = this.height = 0;
      this.data = new Uint8Array(0);
      this.limited = false;
      grew = true;
      // Allocate once for the whole box instead of growing tile by tile.
      const live = tiles.filter((t) => t.data !== null);
      if (live.length > 0) {
        const xs = live.map((t) => t.x);
        const ys = live.map((t) => t.y);
        const [ax, bx] = [Math.min(...xs), Math.max(...xs)];
        const [ay, by] = [Math.min(...ys), Math.max(...ys)];
        const w = (bx - ax + 1) * TILE_SIZE;
        const h = (by - ay + 1) * TILE_SIZE;
        if (!RasterBuffer.fits(w, h)) {
          // Too sparse to hold as one texture: show nothing rather than allocate the whole box.
          this.limited = true;
          this.rev++;
          return true;
        }
        this.x0 = ax * TILE_SIZE;
        this.y0 = ay * TILE_SIZE;
        this.width = w;
        this.height = h;
        this.data = new Uint8Array(w * h * 4);
      }
    }
    for (const t of tiles) grew = this.setTile(t.x, t.y, t.data) || grew;
    this.rev++;
    return grew;
  }

  /** RGBA of the pixel at cel position (x, y); transparent outside the buffer. */
  pixel(x: number, y: number): [number, number, number, number] {
    const bx = x - this.x0;
    const by = y - this.y0;
    if (bx < 0 || by < 0 || bx >= this.width || by >= this.height) return [0, 0, 0, 0];
    const i = (by * this.width + bx) * 4;
    return [this.data[i]!, this.data[i + 1]!, this.data[i + 2]!, this.data[i + 3]!];
  }

  /** Write a pixel (growing the buffer to its tile if needed). Used by the local stroke preview. */
  put(x: number, y: number, rgba: readonly [number, number, number, number]): void {
    const tx = Math.floor(x / TILE_SIZE);
    const ty = Math.floor(y / TILE_SIZE);
    if (!this.covers(tx, ty)) {
      if (rgba[3] === 0) return;
      if (this.cover(tx, ty) === null) return;
    }
    const i = ((y - this.y0) * this.width + (x - this.x0)) * 4;
    this.data[i] = rgba[0];
    this.data[i + 1] = rgba[1];
    this.data[i + 2] = rgba[2];
    this.data[i + 3] = rgba[3];
    this.rev++;
  }

  /** Source-over of straight-alpha `rgba` scaled by `cover` (0..1) onto the pixel. */
  blend(x: number, y: number, rgba: readonly [number, number, number, number], cover = 1): void {
    const sa = (rgba[3] / 255) * Math.max(0, Math.min(1, cover));
    if (sa <= 0) return;
    const d = this.pixel(x, y);
    const da = d[3] / 255;
    const oa = sa + da * (1 - sa);
    const c = (s: number, dv: number) => Math.round((s * sa + dv * da * (1 - sa)) / oa);
    this.put(x, y, [c(rgba[0], d[0]), c(rgba[1], d[1]), c(rgba[2], d[2]), Math.round(oa * 255)]);
  }

  /** Reduce the pixel's alpha by `amount` (0..1). */
  erase(x: number, y: number, amount = 1): void {
    const d = this.pixel(x, y);
    if (d[3] === 0) return;
    const a = Math.round(d[3] * (1 - Math.max(0, Math.min(1, amount))));
    this.put(x, y, a === 0 ? [0, 0, 0, 0] : [d[0], d[1], d[2], a]);
  }
}
