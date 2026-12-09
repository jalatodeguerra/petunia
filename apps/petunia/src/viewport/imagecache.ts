// One loader and cache for the sprite images (PNG bytes from the `petunia` URI scheme). The viewport
// builds one GPU texture per image from it and the layers list draws thumbnails from the same
// ImageBitmap, so each image is fetched and decoded once. Editor-side cache only, never saved.
import { convertFileSrc } from "@tauri-apps/api/core";
import * as THREE from "three";
import { rasterStore, type RasterCanvas } from "./raster-store";

interface Entry {
  bitmap: ImageBitmap | null;
  texture: THREE.Texture | null;
  /** Failed or not an image: nothing is drawn and the load is not retried until the epoch changes. */
  failed: boolean;
}

/** Something a thumbnail can be drawn from: a decoded PNG or the canvas copy of a drawn cel. */
export type Bitmap = ImageBitmap | RasterCanvas;

export class ImageCache {
  private readonly entries = new Map<string, Entry>();
  private readonly listeners = new Set<() => void>();
  private epoch = -1;

  constructor() {
    // Drawn cels settle (a stroke ends, undo): thumbnails drawn from them refresh like a loaded image.
    rasterStore.onChange(() => {
      for (const l of this.listeners) l();
    });
  }

  /** The webview drops everything when the set of image files may have changed. */
  setEpoch(epoch: number): void {
    if (epoch === this.epoch) return;
    this.epoch = epoch;
    for (const e of this.entries.values()) e.texture?.dispose();
    this.entries.clear();
  }

  /** Called whenever an image finishes loading. Returns an unsubscribe function. */
  onLoad(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private entry(image: string): Entry {
    let e = this.entries.get(image);
    if (e) return e;
    e = { bitmap: null, texture: null, failed: false };
    this.entries.set(image, e);
    const entry = e;
    const url = `${convertFileSrc(image, "petunia")}?e=${this.epoch}`;
    void fetch(url)
      .then((r) => (r.ok ? r.blob() : Promise.reject(new Error(`HTTP ${r.status}`))))
      // Straight alpha, no colour conversion: the pixels are the art.
      .then((b) => createImageBitmap(b, { premultiplyAlpha: "none", colorSpaceConversion: "none" }))
      .then((bmp) => {
        if (this.entries.get(image) !== entry) {
          bmp.close();
          return;
        }
        entry.bitmap = bmp;
        for (const l of this.listeners) l();
      })
      .catch((err) => {
        entry.failed = true;
        console.warn(`image ${image} failed to load`, err);
      });
    return e;
  }

  /** The decoded image, or null while it loads (or if it failed). */
  bitmap(image: string): Bitmap | null {
    if (image.startsWith("raster:")) return rasterStore.canvas(image.slice(7));
    return this.entry(image).bitmap;
  }

  /** The nearest-filtered GPU texture of an image (shared by every sprite layer). */
  texture(image: string): THREE.Texture | null {
    const e = this.entry(image);
    if (e.texture) return e.texture;
    if (!e.bitmap) return null;
    const t = new THREE.Texture(e.bitmap);
    t.flipY = false; // ImageBitmap cannot be flipped; V runs from the top of the image
    t.magFilter = THREE.NearestFilter;
    t.minFilter = THREE.NearestFilter;
    t.generateMipmaps = false;
    t.colorSpace = THREE.SRGBColorSpace;
    t.premultiplyAlpha = false;
    t.needsUpdate = true;
    e.texture = t;
    return t;
  }
}

export const imageCache = new ImageCache();
