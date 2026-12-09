// What Paint mode adds to the viewport: the drawing of a cel that does not exist in the document yet
// (a stroke on an empty cel previews into its own texture) and the selection outline.
import * as THREE from "three";
import type { SpriteView, ViewModel } from "../api";
import { applyAffine, type Affine } from "./paint-math";
import { rasterStore } from "./raster-store";
import { SpriteLayer } from "./sprites";

/** A stroke that creates its cel: the viewport shows `image` with this matrix until the cel is committed. */
export interface PaintPreview {
  image: string;
  celToWorld: Affine;
}

const OVERLAY_Z = 0.6;

export class PaintOverlay {
  /** Added to the scene next to the bones (selection outline). */
  readonly group = new THREE.Group();
  /** Added next to the sprites, so pixel-perfect mode renders it the same way. */
  readonly sprites = new SpriteLayer();
  private lines: THREE.LineSegments[] = [];

  constructor() {
    this.group.position.z = OVERLAY_Z;
  }

  update(v: ViewModel, preview: PaintPreview | null, scale: number): void {
    this.sprites.update(preview && v.mode === "paint" ? [this.previewSprite(v, preview)].filter((s): s is SpriteView => s !== null) : [], {
      snap: v.pixelMode,
      renderBase: 50000,
    });
    this.clearLines();
    const sel = v.paint.selection;
    const target = v.paint.target;
    if (v.mode !== "paint" || !sel || !target || target.status === "unavailable") return;
    const m = target.celToWorld;
    const segs = sel.edges.length > 0 ? sel.edges : boundsEdges(sel.bounds);
    const pos: number[] = [];
    for (const [x0, y0, x1, y1] of segs) {
      const a = applyAffine(m, x0, y0);
      const b = applyAffine(m, x1, y1);
      pos.push(a[0], a[1], 0, b[0], b[1], 0);
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.Float32BufferAttribute(pos, 3));
    const under = new THREE.LineSegments(g, new THREE.LineBasicMaterial({ color: 0x000000, depthTest: false }));
    const ants = new THREE.LineSegments(
      g,
      new THREE.LineDashedMaterial({ color: 0xffffff, dashSize: 4 / scale, gapSize: 4 / scale, depthTest: false }),
    );
    ants.computeLineDistances();
    for (const l of [under, ants]) {
      l.renderOrder = 100000;
      this.group.add(l);
      this.lines.push(l);
    }
  }

  private previewSprite(v: ViewModel, p: PaintPreview): SpriteView | null {
    const buf = rasterStore.buffer(p.image);
    if (buf.empty) return null;
    // Sprites live in attachment space (y up, cel v = -y), so flip the cel-to-world matrix's y column;
    // the raster store's rect (origin 0) then covers the pixel box.
    const m = p.celToWorld;
    return {
      slot: "paint-preview",
      image: `raster:${p.image}`,
      matrix: [m[0], m[1], -m[2], -m[3], m[4], m[5]] as SpriteView["matrix"],
      rect: [buf.x0, -(buf.y0 + buf.height), buf.x0 + buf.width, -buf.y0],
      uv: [0, 0, 1, 1],
      opacity: 1,
      color: [1, 1, 1],
      blend: "normal",
      raster: { id: p.image, epoch: v.paint.epoch, origin: [0, 0] },
    };
  }

  private clearLines(): void {
    for (const l of this.lines) {
      this.group.remove(l);
      l.geometry.dispose();
      (l.material as THREE.Material).dispose();
    }
    this.lines = [];
  }

  dispose(): void {
    this.clearLines();
    this.sprites.dispose();
  }
}

/** The four sides of a `[x, y, w, h]` box as segments. */
export function boundsEdges(b: [number, number, number, number]): Array<[number, number, number, number]> {
  const [x, y, w, h] = b;
  return [
    [x, y, x + w, y],
    [x + w, y, x + w, y + h],
    [x + w, y + h, x, y + h],
    [x, y + h, x, y],
  ];
}
