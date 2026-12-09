import * as THREE from "three";
import { PaintOverlay, type PaintPreview } from "./paint-overlay";
import { rasterStore } from "./raster-store";
import type { ViewModel } from "../api";
import { SPRITE_Z, SpriteLayer } from "./sprites";
import { imageCache } from "./imagecache";
import { MeshLayer, addMeshOverlay } from "./mesh";
import { pixelTarget } from "./pixel";
import { boneOutline, circlePoints, gridLines, orthoBounds, worldToScreen, type Vec2 } from "./geometry";

// Palette from the UI mockup: near-black canvas, faint grid, red X / green Y axes, light bones, orange selection.
const COL = {
  bg: 0x1a1a1a,
  minor: 0x242424,
  major: 0x2e2e2e,
  axisX: 0x5a2e2e,
  axisY: 0x3b5a2e,
  fill: { normal: 0xd9d9d9, selected: 0xf0b45a, active: 0xffb347 },
  edge: { normal: 0x111111, selected: 0xfff0d0, active: 0xffffff },
  joint: { normal: 0xd9d9d9, selected: 0xffb347, active: 0xffb347 },
  guide: 0xffb347,
};

/** Onion skin ghost tints: frames before the playhead are warm, frames after are cool. */
export const ONION_TINT = { before: [1.0, 0.42, 0.38], after: [0.38, 0.78, 0.55] } as const;

/** Opacity of the ghost `offset` frames away: the nearest is the strongest. */
export function ghostOpacity(base: number, offset: number, count: number): number {
  const k = Math.max(0, Math.abs(offset) - 1);
  return base * (1 - (0.65 * k) / Math.max(1, count));
}

/** three.js viewport. Renders on demand; scene content is rebuilt from the ViewModel. */
export class ViewportRenderer {
  readonly canvas: HTMLCanvasElement;
  private readonly renderer: THREE.WebGLRenderer;
  private readonly scene = new THREE.Scene();
  private readonly camera = new THREE.OrthographicCamera(-1, 1, 1, -1, -10, 10);
  private readonly content = new THREE.Group();
  /** Sprites (the pose and the onion ghosts). In pixel-perfect mode they render into `pixelRt`. */
  private readonly spriteRoot = new THREE.Group();
  private readonly sprites = new SpriteLayer();
  private readonly meshes = new MeshLayer();
  private readonly paintOverlay = new PaintOverlay();
  private paintPreview: PaintPreview | null = null;
  private readonly ghosts = new Map<number, SpriteLayer>();
  private readonly pixelScene = new THREE.Scene();
  private readonly pixelCam = new THREE.OrthographicCamera(-1, 1, 1, -1, -10, 10);
  private pixelRt: THREE.WebGLRenderTarget | null = null;
  private readonly pixelQuad: THREE.Mesh<THREE.PlaneGeometry, THREE.MeshBasicMaterial>;
  private readonly unsubscribe: () => void;
  private readonly labels: HTMLElement;
  private view: ViewModel | null = null;
  private width = 1;
  private height = 1;
  private raf = 0;

  constructor(private readonly host: HTMLElement) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, stencil: true });
    this.renderer.setPixelRatio(window.devicePixelRatio);
    this.renderer.setClearColor(COL.bg);
    this.canvas = this.renderer.domElement;
    this.canvas.className = "vp-canvas";
    this.labels = document.createElement("div");
    this.labels.className = "vp-labels";
    host.append(this.canvas, this.labels);
    this.spriteRoot.add(this.sprites.group, this.meshes.group, this.paintOverlay.sprites.group);
    this.scene.add(this.content, this.spriteRoot, this.paintOverlay.group);
    this.camera.position.z = 5;
    this.pixelCam.position.z = 5;
    // The 1x target holds premultiplied colour (blended over transparent black), so it composes with
    // premultiplied alpha. Nearest filtering upscales it by the integer zoom.
    this.pixelQuad = new THREE.Mesh(
      new THREE.PlaneGeometry(1, 1),
      new THREE.MeshBasicMaterial({ transparent: true, premultipliedAlpha: true, depthWrite: false }),
    );
    this.pixelQuad.position.z = SPRITE_Z;
    this.pixelQuad.visible = false;
    this.scene.add(this.pixelQuad);
    const offLoad = imageCache.onLoad(() => this.requestRender());
    const offPixels = rasterStore.onPixels(() => this.requestRender());
    this.unsubscribe = () => {
      offLoad();
      offPixels();
    };
  }

  /** Paint mode: a cel that is being created is previewed from the raster store until the document has it. */
  setPaintPreview(p: PaintPreview | null): void {
    this.paintPreview = p;
    this.requestRender();
  }

  get size(): [number, number] {
    return [this.width, this.height];
  }

  resize(w: number, h: number): void {
    this.width = Math.max(1, w);
    this.height = Math.max(1, h);
    this.renderer.setSize(this.width, this.height, false);
    this.canvas.style.width = `${this.width}px`;
    this.canvas.style.height = `${this.height}px`;
    this.requestRender();
  }

  setView(view: ViewModel): void {
    this.view = view;
    this.requestRender();
  }

  /** Coalesce multiple changes in a frame into one render. */
  requestRender(): void {
    if (this.raf) return;
    this.raf = requestAnimationFrame(() => {
      this.raf = 0;
      this.render();
    });
  }

  render(): void {
    const v = this.view;
    if (!v) return;
    const { camera: cam } = v;
    const b = orthoBounds(cam, this.width, this.height);
    this.camera.left = b.left;
    this.camera.right = b.right;
    this.camera.top = b.top;
    this.camera.bottom = b.bottom;
    this.camera.updateProjectionMatrix();
    imageCache.setEpoch(v.imageEpoch);
    this.updateSprites(v);
    this.paintOverlay.update(v, this.paintPreview, cam.scale);
    this.rebuild(v);
    const target = v.pixelMode ? pixelTarget(v.camera, this.width, this.height) : null;
    // In pixel-perfect mode the sprites render 1:1 into a target; otherwise straight into the scene.
    this.spriteRoot.removeFromParent();
    (target ? this.pixelScene : this.scene).add(this.spriteRoot);
    if (target) this.renderPixelTarget(target);
    this.pixelQuad.visible = target !== null;
    this.renderer.render(this.scene, this.camera);
  }

  private updateSprites(v: ViewModel): void {
    const snap = v.pixelMode;
    this.sprites.update(v.sprites, { snap, renderBase: 0 });
    this.meshes.update(v.mesh.meshes, snap);
    // Ghosts: the list is farthest first, and they draw behind the pose.
    const live = new Set<number>();
    v.onionFrames.forEach((f, i) => {
      live.add(f.offset);
      let layer = this.ghosts.get(f.offset);
      if (!layer) {
        layer = new SpriteLayer();
        this.ghosts.set(f.offset, layer);
        this.spriteRoot.add(layer.group);
      }
      const count = f.offset < 0 ? v.onion.before : v.onion.after;
      layer.update(f.sprites, {
        snap,
        tint: [...(f.offset < 0 ? ONION_TINT.before : ONION_TINT.after)],
        opacity: ghostOpacity(v.onion.opacity, f.offset, count),
        renderBase: -100000 + i * 1000,
      });
    });
    for (const [offset, layer] of this.ghosts) {
      if (live.has(offset)) continue;
      this.spriteRoot.remove(layer.group);
      layer.dispose();
      this.ghosts.delete(offset);
    }
  }

  /** Pixel-perfect mode: draw the sprites 1:1 into a render target of whole art pixels and show it
   *  upscaled with nearest filtering. Bones, grid and labels stay at screen resolution. */
  private renderPixelTarget(t: NonNullable<ReturnType<typeof pixelTarget>>): void {
    if (!this.pixelRt || this.pixelRt.width !== t.width || this.pixelRt.height !== t.height) {
      this.pixelRt?.dispose();
      this.pixelRt = new THREE.WebGLRenderTarget(t.width, t.height, {
        minFilter: THREE.NearestFilter,
        magFilter: THREE.NearestFilter,
        // Clipped layers test a stencil mask of their base layer (a stencil needs a depth buffer).
        depthBuffer: true,
        stencilBuffer: true,
        colorSpace: THREE.SRGBColorSpace,
      });
      this.pixelQuad.material.map = this.pixelRt.texture;
      this.pixelQuad.material.needsUpdate = true;
    }
    const c = this.pixelCam;
    c.left = t.x0;
    c.right = t.x1;
    c.top = t.y1;
    c.bottom = t.y0;
    c.updateProjectionMatrix();
    this.pixelQuad.position.set((t.x0 + t.x1) / 2, (t.y0 + t.y1) / 2, SPRITE_Z);
    this.pixelQuad.scale.set(t.width, t.height, 1);
    const r = this.renderer;
    r.setRenderTarget(this.pixelRt);
    r.setClearAlpha(0);
    r.clear();
    r.render(this.pixelScene, c);
    r.setRenderTarget(null);
    r.setClearAlpha(1);
  }

  private clearContent(): void {
    for (const child of [...this.content.children]) {
      this.content.remove(child);
      child.traverse((o) => {
        const g = (o as THREE.Mesh).geometry as THREE.BufferGeometry | undefined;
        g?.dispose();
        const m = (o as THREE.Mesh).material as THREE.Material | undefined;
        m?.dispose();
      });
    }
    this.labels.replaceChildren();
  }

  private rebuild(v: ViewModel): void {
    this.clearContent();
    const s = v.camera.scale;
    this.addGrid(v);
    // Unselected first so selection stays on top; z orders the passes.
    let z = 0.1;
    for (const pass of [false, true]) {
      for (const bone of v.mode === "paint" ? [] : v.bones) {
        if (bone.selected !== pass) continue;
        this.addBone(bone.head, bone.tail, bone.selected, bone.active, s, z);
        z += 0.01;
        if (bone.selected) this.addLabel(bone.name, bone.head);
      }
    }
    addMeshOverlay(this.content, v);
    if (v.modal) this.addGuide(v.modal.pivot, v.modal.cursor, s);
  }

  private addGrid(v: ViewModel): void {
    const lines = gridLines(v.camera, this.width, this.height, v.gridStep);
    const pos: number[] = [];
    const col: number[] = [];
    const c = new THREE.Color();
    const order = { minor: 0, major: 1, axisX: 2, axisY: 2 } as const;
    for (const l of [...lines].sort((a, b) => order[a.kind] - order[b.kind])) {
      c.setHex(COL[l.kind]);
      pos.push(l.a[0], l.a[1], 0, l.b[0], l.b[1], 0);
      col.push(c.r, c.g, c.b, c.r, c.g, c.b);
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.Float32BufferAttribute(pos, 3));
    g.setAttribute("color", new THREE.Float32BufferAttribute(col, 3));
    this.content.add(new THREE.LineSegments(g, new THREE.LineBasicMaterial({ vertexColors: true })));
  }

  private addBone(head: Vec2, tail: Vec2, selected: boolean, active: boolean, scale: number, z: number): void {
    const k = selected ? (active ? "active" : "selected") : "normal";
    const outline = boneOutline(head, tail, scale);
    if (outline.length === 0) {
      this.addPoly(circlePoints(head, 5, scale, 16), COL.fill[k], z, true);
    } else {
      this.addPoly(outline, COL.fill[k], z, true);
      this.addLoop(outline, COL.edge[k], z + 0.001);
    }
    // Joint dot at the head: bone colour with a dark ring, like the mockup.
    const dot = circlePoints(head, 4.5, scale, 20);
    this.addPoly(dot, COL.joint[k], z + 0.002, true);
    this.addLoop(dot, 0x111111, z + 0.003);
  }

  private addPoly(pts: Vec2[], color: number, z: number, _fill = true): void {
    const shape: number[] = [];
    // Fan triangulation (outlines are convex).
    const verts: number[] = [];
    for (const p of pts) verts.push(p[0], p[1], z);
    for (let i = 1; i + 1 < pts.length; i++) shape.push(0, i, i + 1);
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.Float32BufferAttribute(verts, 3));
    g.setIndex(shape);
    this.content.add(
      new THREE.Mesh(g, new THREE.MeshBasicMaterial({ color, side: THREE.DoubleSide })),
    );
  }

  private addLoop(pts: Vec2[], color: number, z: number, opacity = 1): void {
    const verts: number[] = [];
    for (const p of pts) verts.push(p[0], p[1], z);
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.Float32BufferAttribute(verts, 3));
    this.content.add(
      new THREE.LineLoop(g, new THREE.LineBasicMaterial({ color, transparent: opacity < 1, opacity })),
    );
  }

  private addGuide(pivot: Vec2, cursor: Vec2, scale: number): void {
    const z = 1;
    this.addLoop(circlePoints(pivot, 5, scale, 32), COL.guide, z, 0.8);
    const g = new THREE.BufferGeometry();
    g.setAttribute(
      "position",
      new THREE.Float32BufferAttribute([pivot[0], pivot[1], z, cursor[0], cursor[1], z], 3),
    );
    this.content.add(
      new THREE.Line(g, new THREE.LineBasicMaterial({ color: COL.guide, transparent: true, opacity: 0.8 })),
    );
  }

  private addLabel(text: string, head: Vec2): void {
    if (!this.view) return;
    const [sx, sy] = worldToScreen(this.view.camera, this.width, this.height, head);
    const el = document.createElement("div");
    el.className = "vp-label";
    el.textContent = text;
    el.style.transform = `translate(${Math.round(sx + 6)}px, ${Math.round(sy - 6)}px) translateY(-100%)`;
    this.labels.append(el);
  }

  dispose(): void {
    cancelAnimationFrame(this.raf);
    this.clearContent();
    this.unsubscribe();
    this.sprites.dispose();
    this.meshes.dispose();
    this.paintOverlay.dispose();
    for (const g of this.ghosts.values()) g.dispose();
    this.ghosts.clear();
    this.pixelRt?.dispose();
    this.pixelQuad.geometry.dispose();
    this.pixelQuad.material.dispose();
    this.renderer.dispose();
    this.canvas.remove();
    this.labels.remove();
    void this.host;
  }
}
