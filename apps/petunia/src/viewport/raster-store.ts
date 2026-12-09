// Pixel textures of drawn cels. Rust owns the pixels (tiles in the document); the webview keeps one
// RGBA buffer and one nearest-filtered texture per image, patched by the binary tile payloads the
// paint commands return. A stroke draws straight into the buffer for instant feedback; Rust's
// tiles for the same area replace it a moment later.
import * as THREE from "three";
import { paintApi } from "../paint-api";
import { FLAG_FULL_IMAGE, TILE_SIZE, type TilePayload } from "./paint-wire";
import { RasterBuffer, TOO_LARGE_MESSAGE } from "./raster-buffer";

interface Entry {
  buf: RasterBuffer;
  texture: THREE.DataTexture | null;
  texW: number;
  texH: number;
  texRev: number;
  /** The cache epoch the pixels belong to (stale ones are refetched). */
  epoch: number;
  wanted: number;
  fetching: boolean;
  thumb: HTMLCanvasElement | null;
  thumbRev: number;
}

/** A drawn image as a canvas whose top-left pixel is cel pixel `origin` (for thumbnails). */
export interface RasterCanvas extends HTMLCanvasElement {
  origin?: [number, number];
}

export class RasterStore {
  private readonly images = new Map<string, Entry>();
  private readonly listeners = new Set<() => void>();
  private readonly pixelListeners = new Set<() => void>();

  /** Called when pixels settled (a stroke ended, an image arrived): thumbnails refresh. */
  onChange(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private notice: ((message: string) => void) | null = null;
  private noticed = new Set<string>();

  /** Receives a message when an image is too spread out to show completely (once per image). */
  onNotice(fn: ((message: string) => void) | null): void {
    this.notice = fn;
  }

  private checkLimit(id: string, e: Entry): void {
    if (e.buf.limited && !this.noticed.has(id)) {
      this.noticed.add(id);
      this.notice?.(TOO_LARGE_MESSAGE);
    }
  }

  /** Called on every pixel change, also while a stroke streams in: the viewport redraws. */
  onPixels(fn: () => void): () => void {
    this.pixelListeners.add(fn);
    return () => this.pixelListeners.delete(fn);
  }

  notify(): void {
    for (const l of this.listeners) l();
    this.touch();
  }

  touch(): void {
    for (const l of this.pixelListeners) l();
  }

  private entry(id: string): Entry {
    let e = this.images.get(id);
    if (!e) {
      e = { buf: new RasterBuffer(), texture: null, texW: 0, texH: 0, texRev: -1, epoch: -1, wanted: -1, fetching: false, thumb: null, thumbRev: -1 };
      this.images.set(id, e);
    }
    return e;
  }

  /** The CPU buffer of an image (created empty), for the stroke preview. */
  buffer(id: string): RasterBuffer {
    return this.entry(id).buf;
  }

  /** Make sure the pixels of `id` are the current ones; fetches the whole image when stale. */
  ensure(id: string, epoch: number): void {
    const e = this.entry(id);
    e.wanted = epoch;
    if (e.epoch === epoch || e.fetching) return;
    e.fetching = true;
    const asked = epoch;
    void paintApi
      .image(id)
      .then((p) => {
        e.epoch = asked;
        e.buf.apply(p.tiles, true);
        this.checkLimit(id, e);
        this.notify();
      })
      .catch((err) => console.warn(`image ${id} failed to load`, err))
      .finally(() => {
        e.fetching = false;
        // The epoch may have moved on while the request was in flight.
        if (e.epoch !== e.wanted && e.wanted !== asked) this.ensure(id, e.wanted);
      });
  }

  /** The image is a stroke's own (not fetched): pixels start empty and are current. */
  adopt(id: string, epoch: number): void {
    const e = this.entry(id);
    e.epoch = epoch;
  }

  /** Apply the tiles of a payload. `notify` is false while a stroke streams in. */
  apply(p: TilePayload, notify = true): void {
    if (p.image === "") return;
    const e = this.entry(p.image);
    e.buf.apply(p.tiles, (p.flags & FLAG_FULL_IMAGE) !== 0);
    this.checkLimit(p.image, e);
    if (notify) this.notify();
    else this.touch();
  }

  has(id: string): boolean {
    const e = this.images.get(id);
    return !!e && !e.buf.empty;
  }

  rev(id: string): number {
    return this.images.get(id)?.buf.rev ?? 0;
  }

  /** Quad of the image's tile box in attachment space: `[left, bottom, right, top]`. */
  rect(id: string, origin: [number, number]): [number, number, number, number] | null {
    const b = this.images.get(id)?.buf;
    if (!b || b.empty) return null;
    // Cel (u, v), v down, sits at (origin.x + u, origin.y - v).
    return [origin[0] + b.x0, origin[1] - (b.y0 + b.height), origin[0] + b.x0 + b.width, origin[1] - b.y0];
  }

  /** The nearest-filtered texture, re-uploaded when the buffer changed. */
  texture(id: string): THREE.Texture | null {
    const e = this.images.get(id);
    if (!e || e.buf.empty) return null;
    const b = e.buf;
    if (!e.texture || e.texW !== b.width || e.texH !== b.height) {
      e.texture?.dispose();
      const t = new THREE.DataTexture(b.data, b.width, b.height, THREE.RGBAFormat, THREE.UnsignedByteType);
      t.magFilter = THREE.NearestFilter;
      t.minFilter = THREE.NearestFilter;
      t.generateMipmaps = false;
      t.colorSpace = THREE.SRGBColorSpace;
      t.premultiplyAlpha = false;
      t.flipY = false; // row 0 is the top of the image, like the PNG textures
      e.texture = t;
      e.texW = b.width;
      e.texH = b.height;
      e.texRev = -1;
    }
    if (e.texRev !== b.rev) {
      e.texture.image.data = b.data;
      e.texture.needsUpdate = true;
      e.texRev = b.rev;
    }
    return e.texture;
  }

  /** A canvas copy of the pixels for the layers list thumbnails (null while empty). */
  canvas(id: string): RasterCanvas | null {
    const e = this.images.get(id);
    if (!e || e.buf.empty) return null;
    const b = e.buf;
    let c = e.thumb;
    if (!c || c.width !== b.width || c.height !== b.height) {
      c = document.createElement("canvas");
      c.width = b.width;
      c.height = b.height;
      e.thumb = c;
      e.thumbRev = -1;
    }
    if (e.thumbRev !== b.rev) {
      const g = c.getContext("2d");
      if (g) g.putImageData(new ImageData(new Uint8ClampedArray(b.data.buffer.slice(0) as ArrayBuffer), b.width, b.height), 0, 0);
      e.thumbRev = b.rev;
    }
    (c as RasterCanvas).origin = [b.x0, b.y0];
    return c as RasterCanvas;
  }

  dispose(): void {
    for (const e of this.images.values()) e.texture?.dispose();
    this.images.clear();
  }
}

export const rasterStore = new RasterStore();
export { TILE_SIZE };
