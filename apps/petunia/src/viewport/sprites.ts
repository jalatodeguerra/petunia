// Sprite quads for the viewport. The Rust ViewModel lists them back to front with a world matrix
// and a rect in attachment space; this layer keeps one mesh per slot, takes each image from the
// shared cache (raw PNG bytes from the `petunia` URI scheme, never base64 JSON) and samples it with
// NearestFilter. A layer can be tinted and faded (onion skin ghosts) and can snap every
// attachment origin to the art pixel grid (pixel-perfect mode).
import * as THREE from "three";
import type { SpriteView } from "../api";
import { imageCache } from "./imagecache";
import { snapMatrix } from "./pixel";

interface Item {
  mesh: THREE.Mesh<THREE.BufferGeometry, THREE.MeshBasicMaterial>;
  geomSig: string;
}

/** Sprites sit above the grid (z 0) and below the bones (z >= 0.1). */
export const SPRITE_Z = 0.05;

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

export interface LayerStyle {
  /** Replaces the sprite tint (onion ghosts). */
  tint?: [number, number, number];
  /** Multiplies every sprite's opacity. */
  opacity?: number;
  /** Mesh render order of the first sprite (ghosts draw before the pose). */
  renderBase?: number;
  /** Snap each attachment origin to the art pixel grid. */
  snap?: boolean;
}

/** Ghost sprites keep their silhouette and shading but lean toward the tint colour. */
const GHOST_MIX = 0.7;

export class SpriteLayer {
  readonly group = new THREE.Group();
  private readonly items = new Map<string, Item>();
  private readonly tintUniform = { value: new THREE.Color(1, 1, 1) };

  constructor() {
    this.group.position.z = SPRITE_Z;
  }

  update(sprites: SpriteView[], style: LayerStyle = {}): void {
    const seen = new Set<string>();
    const base = style.renderBase ?? 0;
    sprites.forEach((s, i) => {
      const tex = imageCache.texture(s.image);
      if (!tex) return;
      seen.add(s.slot);
      let item = this.items.get(s.slot);
      if (!item) {
        const mat = new THREE.MeshBasicMaterial({ transparent: true, depthWrite: false, side: THREE.DoubleSide });
        if (style.tint) this.makeGhost(mat);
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
      if (m.map !== tex) {
        m.map = tex;
        m.needsUpdate = true;
      }
      if (style.tint) {
        this.tintUniform.value.setRGB(style.tint[0], style.tint[1], style.tint[2], THREE.SRGBColorSpace);
        m.color.setRGB(1, 1, 1);
      } else {
        m.color.setRGB(s.color[0], s.color[1], s.color[2], THREE.SRGBColorSpace);
      }
      m.opacity = s.opacity * (style.opacity ?? 1);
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
      const [a, bb, cc, d, tx, ty] = style.snap ? snapMatrix(s.matrix) : s.matrix;
      mesh.matrix.set(a, cc, 0, tx, bb, d, 0, ty, 0, 0, 1, i * 1e-4, 0, 0, 0, 1);
      mesh.matrixWorldNeedsUpdate = true;
      mesh.renderOrder = base + i;
    });
    for (const [slot, item] of this.items) {
      if (seen.has(slot)) continue;
      this.group.remove(item.mesh);
      item.mesh.geometry.dispose();
      item.mesh.material.dispose();
      this.items.delete(slot);
    }
  }

  private makeGhost(mat: THREE.MeshBasicMaterial): void {
    const uniform = this.tintUniform;
    mat.onBeforeCompile = (shader) => {
      shader.uniforms.uGhostTint = uniform;
      shader.fragmentShader = shader.fragmentShader
        .replace("void main() {", "uniform vec3 uGhostTint;\nvoid main() {")
        .replace("#include <map_fragment>", `#include <map_fragment>\n  diffuseColor.rgb = mix(diffuseColor.rgb, uGhostTint, ${GHOST_MIX.toFixed(2)});`);
    };
    mat.customProgramCacheKey = () => "petunia-ghost";
  }

  dispose(): void {
    for (const item of this.items.values()) {
      item.mesh.geometry.dispose();
      item.mesh.material.dispose();
    }
    this.items.clear();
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
