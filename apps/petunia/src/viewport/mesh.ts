// Skinned meshes and the mesh edit overlays in the three.js viewport. Rust skins every mesh on the CPU
// (the core's `skin_mesh`, the same code the runtimes use) and sends world-space vertex arrays, so this
// layer only uploads them: one textured triangle mesh per slot sampled with the shared nearest-filter
// textures. It lives in `spriteRoot`, so pixel-perfect mode renders meshes into the 1x target too.
import * as THREE from "three";
import type { ViewModel } from "../api";
import type { MeshGeom } from "../mesh-api";
import { imageCache } from "./imagecache";
import { blendingOf } from "./sprites";
import { circleWorld, heatColors, splitVertices, wireEdges } from "./mesh-logic";

interface Item {
  mesh: THREE.Mesh<THREE.BufferGeometry, THREE.MeshBasicMaterial>;
  verts: number;
  tris: number;
}

/** Textured meshes, back to front by `order`. */
export class MeshLayer {
  readonly group = new THREE.Group();
  private readonly items = new Map<string, Item>();

  constructor() {
    this.group.position.z = 0.05;
  }

  update(meshes: MeshGeom[], _snap: boolean): void {
    const seen = new Set<string>();
    for (const m of meshes) {
      const tex = imageCache.texture(m.image);
      if (!tex) continue;
      seen.add(m.slot);
      let item = this.items.get(m.slot);
      if (!item) {
        const mat = new THREE.MeshBasicMaterial({ transparent: true, depthWrite: false, side: THREE.DoubleSide });
        item = { mesh: new THREE.Mesh(new THREE.BufferGeometry(), mat), verts: -1, tris: -1 };
        item.mesh.frustumCulled = false;
        this.items.set(m.slot, item);
        this.group.add(item.mesh);
      }
      const g = item.mesh.geometry;
      const nv = m.positions.length / 2;
      const topologyChanged = item.verts !== nv || item.tris !== m.indices.length;
      if (topologyChanged) {
        item.verts = nv;
        item.tris = m.indices.length;
        g.setIndex(m.indices);
        g.setAttribute("uv", new THREE.Float32BufferAttribute(m.uvs, 2));
        g.setAttribute("position", new THREE.Float32BufferAttribute(xyz(m.positions, 0), 3));
      } else {
        const pos = g.getAttribute("position") as THREE.BufferAttribute;
        const arr = pos.array as Float32Array;
        for (let i = 0; i < nv; i++) {
          arr[i * 3] = m.positions[i * 2]!;
          arr[i * 3 + 1] = m.positions[i * 2 + 1]!;
        }
        pos.needsUpdate = true;
        const uv = g.getAttribute("uv") as THREE.BufferAttribute;
        (uv.array as Float32Array).set(m.uvs);
        uv.needsUpdate = true;
        const idx = g.getIndex();
        if (idx) {
          (idx.array as Uint16Array | Uint32Array).set(m.indices);
          idx.needsUpdate = true;
        }
      }
      g.computeBoundingSphere();
      const mat = item.mesh.material;
      if (mat.map !== tex) {
        mat.map = tex;
        mat.needsUpdate = true;
      }
      mat.color.setRGB(m.color[0], m.color[1], m.color[2], THREE.SRGBColorSpace);
      mat.opacity = m.opacity;
      const b = blendingOf(m.blend);
      if (mat.blending !== b.blending) {
        mat.blending = b.blending;
        if (b.custom) {
          mat.blendSrc = THREE.OneFactor;
          mat.blendDst = THREE.OneMinusSrcColorFactor;
        }
        mat.needsUpdate = true;
      }
      // Between sprite `order - 1` and `order` (sprites use renderOrder = their index).
      item.mesh.renderOrder = m.order - 0.5;
    }
    for (const [slot, item] of this.items) {
      if (seen.has(slot)) continue;
      this.group.remove(item.mesh);
      item.mesh.geometry.dispose();
      item.mesh.material.dispose();
      this.items.delete(slot);
    }
  }

  dispose(): void {
    for (const item of this.items.values()) {
      item.mesh.geometry.dispose();
      item.mesh.material.dispose();
    }
    this.items.clear();
  }
}

function xyz(flat: ArrayLike<number>, z: number): number[] {
  const out: number[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) out.push(flat[i]!, flat[i + 1]!, z);
  return out;
}

const COL = {
  wire: 0x8f949c,
  hull: 0x5bc0ff,
  vertex: 0xe6e6e6,
  selected: 0xffb347,
  hitbox: 0xff5d8f,
  hitboxActive: 0xffd24a,
  draw: 0x62e0a1,
  brush: 0xffffff,
};

function lines(group: THREE.Group, segs: number[], color: number, _z: number, opacity = 1): void {
  if (segs.length === 0) return;
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute(segs, 3));
  group.add(new THREE.LineSegments(g, new THREE.LineBasicMaterial({ color, transparent: opacity < 1, opacity })));
}

function loop(group: THREE.Group, flat: number[], color: number, z: number, closed = true): void {
  if (flat.length < 4) return;
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute(xyz(flat, z), 3));
  const mat = new THREE.LineBasicMaterial({ color });
  group.add(closed ? new THREE.LineLoop(g, mat) : new THREE.Line(g, mat));
}

function points(group: THREE.Group, flat: number[], color: number, z: number, sizePx: number): void {
  if (flat.length === 0) return;
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute(xyz(flat, z), 3));
  group.add(
    new THREE.Points(
      g,
      new THREE.PointsMaterial({ color, size: sizePx * window.devicePixelRatio, sizeAttenuation: false }),
    ),
  );
}

/** Wireframe, vertices, heatmap, hitboxes and gestures. Added to the (per-render) content group above the sprites. */
export function addMeshOverlay(group: THREE.Group, v: ViewModel): void {
  const { overlay, hitboxes, ui } = v.mesh;
  const z = 0.06;
  if (overlay) {
    const pos = overlay.positions;
    if (overlay.heat && overlay.heat.length * 2 === pos.length) {
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.Float32BufferAttribute(xyz(pos, z), 3));
      g.setAttribute("color", new THREE.Float32BufferAttribute(heatColors(overlay.heat), 3));
      g.setIndex(overlay.indices);
      const mat = new THREE.MeshBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.85, side: THREE.DoubleSide, depthWrite: false });
      mat.color.setRGB(1, 1, 1);
      const m = new THREE.Mesh(g, mat);
      m.renderOrder = 1e5;
      group.add(m);
    }
    const { edges, hullEdges } = wireEdges(overlay.indices, overlay.hull);
    const seg = (pairs: number[]): number[] => {
      const out: number[] = [];
      for (let i = 0; i < pairs.length; i++) {
        const k = pairs[i]!;
        out.push(pos[k * 2]!, pos[k * 2 + 1]!, z + 0.001);
      }
      return out;
    };
    lines(group, seg(edges), COL.wire, z, overlay.heat ? 0.45 : 0.85);
    lines(group, seg(hullEdges), COL.hull, z, 1);
    if (!overlay.heat) {
      const { plain, selected } = splitVertices(overlay);
      points(group, plain, COL.vertex, z + 0.002, 6);
      points(group, selected, COL.selected, z + 0.003, 8);
    }
  }
  for (const h of hitboxes) {
    loop(group, h.points, h.active ? COL.hitboxActive : COL.hitbox, 0.08);
    if (h.active) {
      const sel = new Set(h.selected);
      const plain: number[] = [];
      const picked: number[] = [];
      for (let i = 0; i * 2 + 1 < h.points.length; i++) (sel.has(i) ? picked : plain).push(h.points[i * 2]!, h.points[i * 2 + 1]!);
      points(group, plain, COL.vertex, 0.082, 6);
      points(group, picked, COL.selected, 0.083, 8);
    }
  }
  if (ui.drawing !== null && ui.drawPoints.length >= 2) {
    loop(group, ui.drawPoints, COL.draw, 0.085, false);
    points(group, ui.drawPoints, COL.draw, 0.086, 7);
  }
  if (ui.boxSelect) {
    const [x0, y0, x1, y1] = ui.boxSelect;
    loop(group, [x0, y0, x1, y0, x1, y1, x0, y1], COL.selected, 0.09);
  }
  if (ui.cursor) {
    const [cx, cy, r] = ui.cursor;
    loop(group, circleWorld(cx, cy, r), COL.brush, 0.095);
  }
}
