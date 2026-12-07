// Sprite quads for the viewport. The Rust ViewModel lists them back to front with a world matrix
// and a rect in attachment space; this layer keeps one mesh per slot, loads each image once from
// the `petunia` URI scheme (raw PNG bytes, never base64 JSON) and samples it with NearestFilter.
import { convertFileSrc } from "@tauri-apps/api/core";
import * as THREE from "three";
import type { SpriteView } from "../api";

interface Entry {
  texture: THREE.Texture | null;
  /** Failed or not an image: draw nothing and do not retry until the epoch changes. */
  failed: boolean;
}

interface Item {
  mesh: THREE.Mesh<THREE.BufferGeometry, THREE.MeshBasicMaterial>;
  geomSig: string;
}

/** Sprites sit above the grid (z 0) and below the bones (z >= 0.1). */
const SPRITE_Z = 0.05;

export function blendingOf(b: SpriteView["blend"]): { blending: THREE.Blending; custom?: boolean } {
  switch (b) {
    case "additive":
      return { blending: THREE.AdditiveBlending };
    case "multiply":
      return { blending: THREE.MultiplyBlending };
    case "screen":
      return { blending: THREE.CustomBlending, custom: true };
    default:
      return { blending: THREE.NormalBlending };
  }
}

export class SpriteLayer {
  readonly group = new THREE.Group();
  private readonly textures = new Map<string, Entry>();
  private readonly items = new Map<string, Item>();
  private epoch = -1;

  /** `onLoad` is called when a texture arrives, so the renderer can draw again. */
  constructor(private readonly onLoad: () => void) {
    this.group.position.z = SPRITE_Z;
  }

  update(sprites: SpriteView[], epoch: number): void {
    if (epoch !== this.epoch) {
      this.epoch = epoch;
      for (const e of this.textures.values()) e.texture?.dispose();
      this.textures.clear();
    }
    const seen = new Set<string>();
    sprites.forEach((s, i) => {
      const tex = this.texture(s.image);
      if (!tex?.texture) return;
      seen.add(s.slot);
      let item = this.items.get(s.slot);
      if (!item) {
        const mat = new THREE.MeshBasicMaterial({ transparent: true, depthWrite: false, side: THREE.DoubleSide });
        item = { mesh: new THREE.Mesh(new THREE.BufferGeometry(), mat), geomSig: "" };
        item.mesh.matrixAutoUpdate = false;
        item.mesh.frustumCulled = false;
        this.items.set(s.slot, item);
        this.group.add(item.mesh);
      }
      const { mesh } = item;
      const sig = `${s.rect.join(",")}|${s.uv.join(",")}`;
      if (sig !== item.geomSig) {
        item.geomSig = sig;
        mesh.geometry.dispose();
        mesh.geometry = quad(s.rect, s.uv);
      }
      const m = mesh.material;
      if (m.map !== tex.texture) {
        m.map = tex.texture;
        m.needsUpdate = true;
      }
      m.color.setRGB(s.color[0], s.color[1], s.color[2], THREE.SRGBColorSpace);
      m.opacity = s.opacity;
      const b = blendingOf(s.blend);
      if (m.blending !== b.blending) {
        m.blending = b.blending;
        if (b.custom) {
          // Screen: 1 - (1 - src)(1 - dst).
          m.blendSrc = THREE.OneFactor;
          m.blendDst = THREE.OneMinusSrcColorFactor;
        }
        m.needsUpdate = true;
      }
      const [a, bb, c, d, tx, ty] = s.matrix;
      mesh.matrix.set(a, c, 0, tx, bb, d, 0, ty, 0, 0, 1, i * 1e-4, 0, 0, 0, 1);
      mesh.matrixWorldNeedsUpdate = true;
      mesh.renderOrder = i;
    });
    for (const [slot, item] of this.items) {
      if (seen.has(slot)) continue;
      this.group.remove(item.mesh);
      item.mesh.geometry.dispose();
      item.mesh.material.dispose();
      this.items.delete(slot);
    }
  }

  private texture(image: string): Entry | null {
    let e = this.textures.get(image);
    if (e) return e.failed ? null : e;
    e = { texture: null, failed: false };
    this.textures.set(image, e);
    const entry = e;
    const url = `${convertFileSrc(image, "petunia")}?e=${this.epoch}`;
    void fetch(url)
      .then((r) => (r.ok ? r.blob() : Promise.reject(new Error(`HTTP ${r.status}`))))
      // Straight alpha, no colour conversion: the pixels are the art.
      .then((b) => createImageBitmap(b, { premultiplyAlpha: "none", colorSpaceConversion: "none" }))
      .then((bmp) => {
        if (this.textures.get(image) !== entry) {
          bmp.close();
          return;
        }
        const t = new THREE.Texture(bmp);
        t.flipY = false; // ImageBitmap cannot be flipped; V runs from the top of the image
        t.magFilter = THREE.NearestFilter;
        t.minFilter = THREE.NearestFilter;
        t.generateMipmaps = false;
        t.colorSpace = THREE.SRGBColorSpace;
        t.premultiplyAlpha = false;
        t.needsUpdate = true;
        entry.texture = t;
        this.onLoad();
      })
      .catch((err) => {
        entry.failed = true;
        console.warn(`image ${image} failed to load`, err);
      });
    return e.failed ? null : e;
  }

  dispose(): void {
    for (const item of this.items.values()) {
      item.mesh.geometry.dispose();
      item.mesh.material.dispose();
    }
    this.items.clear();
    for (const e of this.textures.values()) e.texture?.dispose();
    this.textures.clear();
  }
}

/** A quad from `rect` = [left, bottom, right, top] with `uv` = [u0, v0, u1, v1], V from the image top. */
export function quad(rect: SpriteView["rect"], uv: SpriteView["uv"]): THREE.BufferGeometry {
  const [x0, y0, x1, y1] = rect;
  const [u0, v0, u1, v1] = uv;
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute([x0, y0, 0, x1, y0, 0, x1, y1, 0, x0, y1, 0], 3));
  // The bottom edge of the quad is the bottom of the image region (larger V).
  g.setAttribute("uv", new THREE.Float32BufferAttribute([u0, v1, u1, v1, u1, v0, u0, v0], 2));
  g.setIndex([0, 1, 2, 0, 2, 3]);
  return g;
}
