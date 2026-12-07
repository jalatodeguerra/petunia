import * as THREE from "three";
import type { ViewModel } from "../api";
import { SpriteLayer } from "./sprites";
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

/** three.js viewport. Renders on demand; scene content is rebuilt from the ViewModel. */
export class ViewportRenderer {
  readonly canvas: HTMLCanvasElement;
  private readonly renderer: THREE.WebGLRenderer;
  private readonly scene = new THREE.Scene();
  private readonly camera = new THREE.OrthographicCamera(-1, 1, 1, -1, -10, 10);
  private readonly content = new THREE.Group();
  private readonly sprites = new SpriteLayer(() => this.requestRender());
  private readonly labels: HTMLElement;
  private view: ViewModel | null = null;
  private width = 1;
  private height = 1;
  private raf = 0;

  constructor(private readonly host: HTMLElement) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true });
    this.renderer.setPixelRatio(window.devicePixelRatio);
    this.renderer.setClearColor(COL.bg);
    this.canvas = this.renderer.domElement;
    this.canvas.className = "vp-canvas";
    this.labels = document.createElement("div");
    this.labels.className = "vp-labels";
    host.append(this.canvas, this.labels);
    this.scene.add(this.content, this.sprites.group);
    this.camera.position.z = 5;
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
    this.sprites.update(v.sprites, v.imageEpoch);
    this.rebuild(v);
    this.renderer.render(this.scene, this.camera);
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
      for (const bone of v.bones) {
        if (bone.selected !== pass) continue;
        this.addBone(bone.head, bone.tail, bone.selected, bone.active, s, z);
        z += 0.01;
        if (bone.selected) this.addLabel(bone.name, bone.head);
      }
    }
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
    this.sprites.dispose();
    this.renderer.dispose();
    this.canvas.remove();
    this.labels.remove();
    void this.host;
  }
}
