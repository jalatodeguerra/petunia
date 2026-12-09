// The dope sheet: layers (draw order, under nested groups) and bones as rows, frames as columns.
// The left list is DOM (visibility, lock, thumbnail, name, blend, opacity, drag to reorder); the
// grid is one canvas (ruler, cells, keys, playhead) so zoom and pan stay cheap. All state lives in
// Rust: this module maps pixels to frames and rows (dopesheet-logic.ts) and forwards intent.
import type { DopeRowView, ThumbView, ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import { panel } from "./bus";
import { popup } from "./popup";
import { imageCache, type Bitmap } from "../viewport/imagecache";
import { rasterStore } from "../viewport/raster-store";
import {
  RULER_H,
  ROW_H,
  boxPicks,
  celColor,
  celSpans,
  clampDragFrames,
  clampScroll,
  columnAt,
  contentHeight,
  dragFrames,
  dropTarget,
  dropZone,
  fitAll,
  frameCenterX,
  frameToX,
  hitTest,
  keyFrame,
  makeView,
  normRect,
  panBy,
  rowTop,
  rulerStep,
  visibleFrames,
  zoomAt,
  type DropTarget,
  type Rect,
  type SheetView,
} from "./dopesheet-logic";
import { LatestSender, ScrubTracker } from "./timeline-logic";

export interface DopeActions {
  /** Scrub: the newest frame wins, one request in flight. */
  setFrame(frame: number): Promise<unknown>;
  select(keys: [string, number][], mode: "set" | "add" | "toggle"): void;
  selectAll(): void;
  clearSelection(): void;
  move(deltaFrames: number): void;
  duplicate(deltaFrames: number): void;
  deleteKeys(): void;
  setCel(layer: string, frame: number, choice: string): void;
  unlink(): void;
  frameDuration(ms: number): void;
  addFrame(): void;
  removeFrame(): void;
  toggle(row: string, what: "hidden" | "locked" | "collapsed" | "expanded"): void;
  selectLayer(row: string): void;
  setOpacity(row: string, percent: number): void;
  setBlend(row: string, blend: string): void;
  rename(row: string, name: string): void;
  moveLayer(row: string, parent: string | null, index: number): void;
  newGroup(wrap: string | null): void;
  ungroup(row: string): void;
  setOnion(on: boolean, before: number, after: number, opacity: number): void;
}

const BLENDS = ["Normal", "Additive", "Multiply", "Screen"];
const COL = {
  bg: "#1e1e1e",
  rowA: "#202020",
  rowB: "#232323",
  group: "#292929",
  summary: "#2c2c2c",
  grid: "#2b2b2b",
  gridMajor: "#353535",
  end: "rgba(0,0,0,.35)",
  cur: "rgba(79,143,234,.14)",
  playhead: "#4f8fea",
  key: "#f0b45a",
  keySel: "#fff2c4",
  keyEdge: "#5a3a10",
  ruler: "#2a2a2a",
  text: "#cfcfcf",
  dim: "#8d8d8d",
  box: "rgba(143,196,255,.9)",
};

type Drag =
  | { kind: "none" }
  | { kind: "scrub" }
  | { kind: "pan"; x: number; y: number }
  | { kind: "keys"; x: number; delta: number; copy: boolean; moved: boolean; pending: [string, number] | null; shift: boolean }
  | { kind: "box"; from: [number, number]; to: [number, number]; add: boolean }
  | { kind: "grab"; x: number; delta: number };

export class DopeSheet {
  private readonly root = el("div", "ds");
  private readonly bar = el("div", "ds-bar");
  private readonly corner = el("div", "ds-corner");
  private readonly leftScroll = el("div", "ds-left");
  private readonly leftInner = el("div", "ds-left-inner");
  private readonly canvas = el("canvas", "ds-canvas");
  private readonly wrap = el("div", "ds-grid");
  private readonly drop = el("div", "ds-drop");
  private readonly menu = el("div", "ds-menu");
  private ctx: CanvasRenderingContext2D | null = null;
  private readonly ro = new ResizeObserver(() => this.resize());
  private readonly scrub = new LatestSender<number>((f) => this.a.setFrame(f));
  private readonly tracker = new ScrubTracker();
  private v: ViewModel | null = null;
  private sheet: SheetView = makeView(600, 200, 24);
  private clipKey = "";
  private drag: Drag = { kind: "none" };
  private raf = 0;
  private cursor: [number, number] = [0, 0];
  private leftSig = "";
  private activeRow: string | null = null;
  private readonly thumbs = new Map<string, { canvas: HTMLCanvasElement; sig: string }>();
  private dragRow: { index: number; target: DropTarget | null; over: number; zone: string } | null = null;
  private unsubscribe: (() => void) | null = null;
  // toolbar fields
  private readonly frameMs = el("input", "field-box mono ds-ms");
  private readonly unlinkBtn = button("sbtn wide", "Unlink", { title: "Give the selected linked cels their own copy" });
  private readonly onionBtn = button("tgl small", "Onion skin", { title: "Show the poses before and after the playhead as tinted ghosts" });
  private readonly onionBefore = el("input", "field-box mono ds-n");
  private readonly onionAfter = el("input", "field-box mono ds-n");
  private readonly onionOpacity = el("input", "field-box mono ds-n");
  private readonly info = el("span", "dim small");

  constructor(private readonly a: DopeActions) {
    this.buildBar();
    this.corner.append(el("span", "dim small", "Layers"), el("span", "grow"));
    const grp = button("ibtn", "", { title: "New group around the selected layer (or an empty group)" });
    grp.append(icon("folderGroup", 13), el("span", "plus", "+"));
    grp.addEventListener("click", () => this.a.newGroup(this.activeRow && /^[lg]:/.test(this.activeRow) ? this.activeRow : null));
    const ungrp = button("ibtn", "", { title: "Ungroup the selected group" });
    ungrp.append(icon("folder", 13), el("span", "plus", "−"));
    ungrp.addEventListener("click", () => {
      if (this.activeRow?.startsWith("g:")) this.a.ungroup(this.activeRow);
    });
    this.corner.append(grp, ungrp);
    this.leftScroll.append(this.leftInner);
    this.leftScroll.addEventListener("wheel", (e) => this.onWheel(e, true), { passive: false });
    this.wrap.append(this.canvas, this.drop);
    const main = el("div", "ds-main");
    const left = el("div", "ds-leftcol");
    left.append(this.corner, this.leftScroll);
    main.append(left, this.wrap);
    this.root.append(this.bar, main, this.menu);
    this.root.tabIndex = 0;
    this.menu.hidden = true;
    this.drop.hidden = true;
    this.canvas.addEventListener("pointerdown", (e) => this.down(e));
    this.canvas.addEventListener("pointermove", (e) => this.move(e));
    this.canvas.addEventListener("pointerup", (e) => this.up(e));
    this.canvas.addEventListener("pointercancel", () => this.cancelDrag());
    this.canvas.addEventListener("wheel", (e) => this.onWheel(e, false), { passive: false });
    this.canvas.addEventListener("dblclick", (e) => this.dbl(e));
    this.canvas.addEventListener("contextmenu", (e) => this.context(e));
    this.root.addEventListener("keydown", (e) => this.key(e));
    window.addEventListener("pointerdown", (e) => {
      if (!this.menu.hidden && !this.menu.contains(e.target as Node)) this.menu.hidden = true;
    });
  }

  private buildBar(): void {
    const fieldNum = (inp: HTMLInputElement, min: number, max: number, step: number) => {
      inp.type = "number";
      inp.min = String(min);
      inp.max = String(max);
      inp.step = String(step);
      inp.addEventListener("keydown", (e) => {
        if (e.key === "Enter") inp.blur();
        e.stopPropagation();
      });
    };
    fieldNum(this.frameMs, 1, 10000, 1);
    this.frameMs.title = "Duration of the frame under the playhead, in milliseconds. Later keys shift to make room.";
    this.frameMs.addEventListener("change", () => {
      const n = Number(this.frameMs.value);
      if (Number.isFinite(n) && n > 0) this.a.frameDuration(n);
      this.frameMs.blur();
    });
    const add = button("sbtn", "", { title: "Add a frame after the one under the playhead" });
    add.append(icon("plus", 12));
    add.addEventListener("click", () => this.a.addFrame());
    const rem = button("sbtn", "", { title: "Remove the frame under the playhead and its keys" });
    rem.append(icon("trash", 12));
    rem.addEventListener("click", () => this.a.removeFrame());
    this.unlinkBtn.addEventListener("click", () => this.a.unlink());
    const dup = button("sbtn wide", "Duplicate", { title: "Duplicate the selected keys (Shift+D), then move them and click" });
    dup.addEventListener("click", () => this.startGrab());
    const del = button("sbtn wide", "Delete", { title: "Delete the selected keys (X)" });
    del.addEventListener("click", () => this.a.deleteKeys());
    this.onionBtn.prepend(icon("onion", 12));
    this.onionBtn.addEventListener("click", () => this.sendOnion(!this.v?.onion.on));
    fieldNum(this.onionBefore, 0, 8, 1);
    fieldNum(this.onionAfter, 0, 8, 1);
    fieldNum(this.onionOpacity, 5, 100, 5);
    for (const i of [this.onionBefore, this.onionAfter, this.onionOpacity]) {
      i.addEventListener("change", () => this.sendOnion(this.v?.onion.on ?? false));
    }
    this.onionBefore.title = "Frames before the playhead";
    this.onionAfter.title = "Frames after the playhead";
    this.onionOpacity.title = "Ghost opacity (%)";
    this.bar.append(
      el("span", "dim small", "Frame"),
      this.frameMs,
      el("span", "dim small", "ms"),
      add,
      rem,
      el("span", "vdiv"),
      dup,
      del,
      this.unlinkBtn,
      el("span", "vdiv"),
      this.onionBtn,
      this.onionBefore,
      el("span", "dim small", "← →"),
      this.onionAfter,
      this.onionOpacity,
      el("span", "dim small", "%"),
      el("span", "grow"),
      this.info,
    );
  }

  private sendOnion(on: boolean): void {
    const n = (i: HTMLInputElement, d: number) => (Number.isFinite(i.valueAsNumber) ? i.valueAsNumber : d);
    this.a.setOnion(on, n(this.onionBefore, 2), n(this.onionAfter, 2), n(this.onionOpacity, 35) / 100);
  }

  mount(body: HTMLElement): void {
    body.className = "bottom-body";
    body.append(this.root);
    this.ctx = this.canvas.getContext("2d");
    this.ro.disconnect();
    this.ro.observe(this.wrap);
    this.unsubscribe?.();
    this.unsubscribe = imageCache.onLoad(() => {
      for (const t of this.thumbs.values()) t.sig = "";
      if (this.v) this.updateThumbs(this.v);
    });
    this.leftSig = "";
    this.resize();
  }

  dispose(): void {
    this.ro.disconnect();
    this.unsubscribe?.();
    this.unsubscribe = null;
    cancelAnimationFrame(this.raf);
    this.raf = 0;
  }

  // ----- model -----

  private get end(): number {
    return this.v?.animation.end ?? 24;
  }
  private get rows(): DopeRowView[] {
    return this.v?.dope.rows ?? [];
  }
  private get ft(): number {
    return this.v?.dope.frameTicks ?? 250;
  }

  update(v: ViewModel): void {
    this.v = v;
    const d = v.dope;
    const clipKey = `${v.animation.clip ?? ""}`;
    if (clipKey !== this.clipKey) {
      this.clipKey = clipKey;
      this.sheet = fitAll(this.sheet, this.end);
    }
    // Follow the playhead while playing.
    if (v.animation.playing) {
      const [lo, hi] = [this.sheet.x0, this.sheet.x0 + this.sheet.width / this.sheet.ppf];
      const f = v.animation.frameF;
      if (f < lo || f > hi - 1) this.sheet = { ...this.sheet, x0: Math.max(-1, f - 2) };
    }
    if (document.activeElement !== this.frameMs) this.frameMs.value = d.frameMs !== null ? String(Number(d.frameMs.toFixed(1))) : "";
    this.unlinkBtn.disabled = !d.canUnlink;
    this.onionBtn.classList.toggle("on", v.onion.on);
    for (const [inp, val] of [
      [this.onionBefore, v.onion.before],
      [this.onionAfter, v.onion.after],
      [this.onionOpacity, Math.round(v.onion.opacity * 100)],
    ] as const) {
      if (document.activeElement !== inp) inp.value = String(val);
    }
    this.info.textContent = d.selectedKeys > 0 ? `${d.selectedKeys} selected` : d.hasClip ? "" : "No clip";
    this.buildLeft(v);
    this.updateThumbs(v);
    this.scheduleDraw();
  }

  // ----- left list -----

  private rowSig(r: DopeRowView): string {
    const x = this.v?.panels.layers[r.id];
    return [x ? `${x.clip}${x.clipBlocked ?? ""}${x.canUp}${x.canDown}` : "", this.v?.mode ?? "", this.v?.panels.events.defs.length ?? 0,r.id, r.kind, r.depth, r.name, r.detail, r.expandable, r.expanded, r.hidden, r.hiddenInherited, r.locked, r.lockedInherited, r.selected, r.opacity, r.blend, r.id === this.activeRow].join("|");
  }

  private buildLeft(v: ViewModel): void {
    const sig = v.dope.rows.map((r) => this.rowSig(r)).join("\n");
    if (sig === this.leftSig) return;
    // Do not rip an input out from under the user.
    if (this.leftInner.contains(document.activeElement) && document.activeElement instanceof HTMLInputElement) return;
    this.leftSig = sig;
    this.leftInner.replaceChildren();
    this.thumbs.clear();
    v.dope.rows.forEach((r, i) => this.leftInner.append(this.leftRow(r, i)));
    this.leftInner.style.height = `${contentHeight(v.dope.rows.length)}px`;
    this.syncScroll();
  }

  private leftRow(r: DopeRowView, index: number): HTMLElement {
    const row = el("div", `ds-lrow ${r.kind}${r.selected || r.id === this.activeRow ? " sel" : ""}${r.hidden || r.hiddenInherited ? " is-hidden" : ""}`);
    row.style.height = `${ROW_H}px`;
    row.dataset.index = String(index);
    if (r.kind === "section") {
      row.append(el("span", "strong dim small", r.name));
      return row;
    }
    if (r.kind === "summary") {
      row.append(el("span", "strong", r.name));
      return row;
    }
    const layerish = r.kind === "layer" || r.kind === "group";
    if (layerish) {
      const eye = button(`vis${r.hidden ? " off" : ""}${r.hiddenInherited ? " inh" : ""}`, "", { title: r.hidden ? "Show in the viewport" : "Hide in the viewport (only for you; not saved in the project)" });
      eye.append(icon("eye", 13));
      eye.addEventListener("click", (e) => {
        e.stopPropagation();
        this.a.toggle(r.id, "hidden");
      });
      const lock = button(`vis${r.locked ? " on" : " off"}${r.lockedInherited ? " inh" : ""}`, "", { title: r.locked ? "Unlock" : "Lock: refuses key and cel edits" });
      lock.append(icon("lock", 13));
      lock.addEventListener("click", (e) => {
        e.stopPropagation();
        this.a.toggle(r.id, "locked");
      });
      row.append(eye, lock);
    } else {
      row.append(el("span", "vis-sp"), el("span", "vis-sp"));
    }
    const ind = el("span", "indent");
    ind.style.width = `${r.depth * 12}px`;
    row.append(ind);
    if (r.expandable) {
      const ar = el("span", `arrow${r.expanded ? " open" : ""}`);
      ar.append(icon("chevronRight", 11));
      ar.addEventListener("click", (e) => {
        e.stopPropagation();
        this.a.toggle(r.id, r.kind === "group" ? "collapsed" : "expanded");
      });
      row.append(ar);
    } else {
      row.append(el("span", "arrow none"));
    }
    if (r.kind === "layer") {
      const c = el("canvas", "ds-thumb");
      c.width = 44;
      c.height = 44;
      this.thumbs.set(r.id, { canvas: c, sig: "" });
      row.append(c);
    } else if (r.kind === "group") {
      row.append(icon("folderGroup", 14, "folder"));
    } else if (r.kind === "bone") {
      row.append(icon("bone", 13, "bonei"));
    }
    const name = el("span", `lbl${r.kind === "group" || r.kind === "bone" || r.kind === "events" || r.kind === "draworder" ? " strong" : ""}`, r.name);
    row.append(name);
    if (r.kind === "events") this.eventsRowTools(row);
    if (r.kind === "draworder") name.title = "Keys of the layer order. In Animate mode with auto-key, the up and down arrows of a layer key it here.";
    if (layerish) {
      name.title = "Double-click to rename. Drag the row to reorder.";
      name.addEventListener("dblclick", (e) => {
        e.stopPropagation();
        this.startRename(r, name);
      });
      if (r.kind === "layer") {
        const sel = el("select", "ds-blend");
        for (const b of BLENDS) {
          const o = el("option", "", b);
          o.value = b;
          sel.append(o);
        }
        sel.value = r.blend;
        sel.title = "Blend mode";
        sel.addEventListener("change", () => {
          this.a.setBlend(r.id, sel.value);
          sel.blur();
        });
        sel.addEventListener("pointerdown", (e) => e.stopPropagation());
        row.append(sel);
        this.layerTools(row, r);
      }
      const op = el("input", "ds-op");
      op.type = "number";
      op.min = "0";
      op.max = "100";
      op.value = String(Math.round(r.opacity * 100));
      op.title = r.kind === "group" ? "Group opacity (%) applies to every layer inside" : "Layer opacity (%)";
      op.addEventListener("change", () => {
        const n = op.valueAsNumber;
        if (Number.isFinite(n)) this.a.setOpacity(r.id, n);
        op.blur();
      });
      op.addEventListener("keydown", (e) => {
        if (e.key === "Enter") op.blur();
        e.stopPropagation();
      });
      op.addEventListener("pointerdown", (e) => e.stopPropagation());
      row.append(op);
    }
    row.addEventListener("pointerdown", (e) => this.rowDown(e, r, index));
    return row;
  }

  /** Events row: the + adds an event key at the playhead (choose which event). */
  private eventsRowTools(row: HTMLElement): void {
    const add = button("ibtn", "", { title: "Add an event key at the playhead (Animate mode)" });
    add.append(icon("plus", 12));
    add.disabled = this.v?.mode !== "animate";
    add.addEventListener("click", (e) => {
      e.stopPropagation();
      const defs = this.v?.panels.events.defs ?? [];
      const r = add.getBoundingClientRect();
      popup(
        r.left,
        r.bottom + 2,
        "Add event key",
        defs.length > 0
          ? defs.map((d) => ({ label: d.name, hint: `${d.int} · ${Number(d.float.toFixed(2))}`, run: () => void panel({ type: "event_key_add", name: d.name }) }))
          : [{ label: "No events defined (Properties, Skeleton tab)", disabled: true }],
      );
    });
    row.append(add);
  }

  /** Layer rows: clip to the layer below, and move the layer up or down. */
  private layerTools(row: HTMLElement, r: DopeRowView): void {
    const x = this.v?.panels.layers[r.id];
    if (!x) return;
    const slot = r.id.slice(2);
    const animate = this.v?.mode === "animate";
    const clip = button(`ds-clip${x.clip ? " on" : ""}`, "", {
      title: x.clipBlocked ?? (x.clip ? "Clipped to the layer below (click to release)" : "Clip to the layer below: drawn only where it has alpha"),
      disabled: !x.clip && x.clipBlocked !== null,
    });
    clip.append(icon("clip", 12));
    clip.addEventListener("click", (e) => {
      e.stopPropagation();
      void panel({ type: "layer_clip", slot, on: !x.clip });
    });
    // A disabled button shows no tooltip in some webviews: the wrapper carries it too.
    const wrap = el("span", "ds-clipwrap");
    wrap.title = clip.title;
    wrap.append(clip);
    const move = (name: "up" | "down", delta: number, ok: boolean) => {
      const b = button("ds-mv", "", {
        title: animate ? `Key the layer ${name === "up" ? "forward" : "back"} in the draw order at the playhead (auto-key)` : `Move the layer ${name === "up" ? "forward" : "back"} in its group`,
        disabled: !ok,
      });
      b.append(icon(name, 11));
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        void panel({ type: "layer_reorder", slot, delta });
      });
      return b;
    };
    row.append(wrap, move("up", 1, x.canUp), move("down", -1, x.canDown));
  }

  private startRename(r: DopeRowView, label: HTMLElement): void {
    const inp = el("input", "ds-rename");
    inp.value = r.name;
    inp.spellcheck = false;
    label.replaceChildren(inp);
    inp.focus();
    inp.select();
    let done = false;
    const finish = (commit: boolean) => {
      if (done) return;
      done = true;
      const n = inp.value.trim();
      this.leftSig = "";
      if (commit && n && n !== r.name) this.a.rename(r.id, n);
      else if (this.v) this.buildLeft(this.v);
    };
    inp.addEventListener("keydown", (e) => {
      if (e.key === "Enter") finish(true);
      else if (e.key === "Escape") finish(false);
      e.stopPropagation();
    });
    inp.addEventListener("blur", () => finish(true));
  }

  private rowDown(e: PointerEvent, r: DopeRowView, index: number): void {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement;
    if (target.closest("button, select, input, .arrow")) return;
    this.activeRow = r.id;
    if (r.kind === "layer") this.a.selectLayer(r.id);
    else this.leftSig = "";
    if (r.kind !== "layer" && r.kind !== "group") {
      if (this.v) this.buildLeft(this.v);
      return;
    }
    // Drag to reorder: starts after a few pixels of movement.
    const startY = e.clientY;
    const host = this.leftScroll;
    let active = false;
    const move = (m: PointerEvent) => {
      if (!active && Math.abs(m.clientY - startY) < 4) return;
      active = true;
      const rect = host.getBoundingClientRect();
      const y = m.clientY - rect.top + host.scrollTop;
      const over = Math.min(this.rows.length - 1, Math.max(0, Math.floor(y / ROW_H)));
      const zone = dropZone(y - over * ROW_H, this.rows[over]!.kind);
      const t = dropTarget(this.rows, index, over, zone);
      this.dragRow = { index, target: t, over, zone };
      this.showDrop(over, zone, t !== null);
    };
    const up = () => {
      host.removeEventListener("pointermove", move);
      host.removeEventListener("pointerup", up);
      host.removeEventListener("pointercancel", up);
      this.drop.hidden = true;
      this.dropMark?.remove();
      const d = this.dragRow;
      this.dragRow = null;
      if (active && d?.target) this.a.moveLayer(r.id, d.target.parent, d.target.index);
    };
    host.setPointerCapture(e.pointerId);
    host.addEventListener("pointermove", move);
    host.addEventListener("pointerup", up);
    host.addEventListener("pointercancel", up);
  }

  private dropMark: HTMLElement | null = null;
  private showDrop(over: number, zone: string, ok: boolean): void {
    this.dropMark?.remove();
    const m = el("div", `ds-dropmark ${zone}${ok ? "" : " bad"}`);
    m.style.top = `${over * ROW_H}px`;
    this.dropMark = m;
    this.leftInner.append(m);
  }

  private updateThumbs(v: ViewModel): void {
    for (const r of v.dope.rows) {
      const t = this.thumbs.get(r.id);
      if (!t) continue;
      if (r.thumb?.raster) rasterStore.ensure(r.thumb.image.replace("raster:", ""), v.paint.epoch);
      const sig = r.thumb ? `${r.thumb.image}|${r.thumb.uv.join(",")}|${r.thumb.raster ?? ""}|${rasterStore.rev(r.thumb.image.replace("raster:", ""))}` : "";
      if (sig === t.sig) continue;
      const bmp = r.thumb ? imageCache.bitmap(r.thumb.image) : null;
      if (r.thumb && !bmp) continue; // retried when the image arrives
      t.sig = sig;
      drawThumb(t.canvas, r.thumb, bmp);
    }
  }

  private syncScroll(): void {
    this.leftScroll.scrollTop = this.sheet.scrollY;
  }

  // ----- geometry -----

  private resize(): void {
    const r = this.wrap.getBoundingClientRect();
    const w = Math.max(1, Math.floor(r.width));
    const h = Math.max(1, Math.floor(r.height));
    const dpr = window.devicePixelRatio || 1;
    this.canvas.width = Math.floor(w * dpr);
    this.canvas.height = Math.floor(h * dpr);
    this.canvas.style.width = `${w}px`;
    this.canvas.style.height = `${h}px`;
    const bodyH = Math.max(1, h - RULER_H);
    this.sheet = { ...this.sheet, width: w, height: bodyH, scrollY: clampScroll(this.sheet.scrollY, bodyH, this.rows.length) };
    if (this.clipKey === "" && this.v) this.sheet = fitAll(this.sheet, this.end);
    this.leftScroll.style.height = `${bodyH}px`;
    this.syncScroll();
    this.scheduleDraw();
  }

  private local(e: { clientX: number; clientY: number }): [number, number] {
    const r = this.canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  // ----- input -----

  private down(e: PointerEvent): void {
    this.root.focus({ preventScroll: true });
    this.menu.hidden = true;
    const [x, y] = this.local(e);
    this.cursor = [x, y];
    if (this.drag.kind === "grab") {
      // A click confirms the duplicate grab.
      if (e.button === 0) this.endGrab(true);
      else this.endGrab(false);
      return;
    }
    if (e.button === 1) {
      e.preventDefault();
      this.canvas.setPointerCapture(e.pointerId);
      this.drag = { kind: "pan", x: e.clientX, y: e.clientY };
      return;
    }
    if (e.button !== 0 || !this.v) return;
    this.canvas.setPointerCapture(e.pointerId);
    if (y < RULER_H) {
      this.drag = { kind: "scrub" };
      this.tracker.reset();
      this.scrubTo(x);
      return;
    }
    const hit = hitTest(this.rows, x, y - RULER_H, this.sheet, this.ft, this.end);
    const rowView = hit ? this.rows[hit.row] : undefined;
    if (rowView && (rowView.kind === "layer" || rowView.kind === "group")) {
      this.activeRow = rowView.id;
      if (rowView.kind === "layer") this.a.selectLayer(rowView.id);
    }
    if (hit && hit.key >= 0 && rowView) {
      const k = rowView.keys[hit.key]!;
      const pick: [string, number] = [rowView.id, k.t];
      if (e.shiftKey) {
        this.a.select([pick], "toggle");
        this.drag = { kind: "keys", x, delta: 0, copy: false, moved: false, pending: null, shift: true };
      } else if (k.sel) {
        // Dragging a selected key moves the whole selection; a plain click narrows to this key.
        this.drag = { kind: "keys", x, delta: 0, copy: false, moved: false, pending: pick, shift: false };
      } else {
        this.a.select([pick], "set");
        this.drag = { kind: "keys", x, delta: 0, copy: false, moved: false, pending: null, shift: false };
      }
      return;
    }
    this.drag = { kind: "box", from: [x, y], to: [x, y], add: e.shiftKey };
  }

  private move(e: PointerEvent): void {
    const [x, y] = this.local(e);
    this.cursor = [x, y];
    const d = this.drag;
    switch (d.kind) {
      case "scrub":
        this.scrubTo(x);
        break;
      case "pan":
        this.sheet = panBy(this.sheet, e.clientX - d.x, e.clientY - d.y, this.rows.length, this.end);
        this.drag = { ...d, x: e.clientX, y: e.clientY };
        this.syncScroll();
        this.scheduleDraw();
        break;
      case "keys": {
        const raw = dragFrames(x - d.x, this.sheet.ppf);
        const delta = clampDragFrames(raw, this.selectedKeys(), this.ft, this.v?.dope.duration ?? 0);
        if (delta !== d.delta || (!d.moved && Math.abs(x - d.x) > 3)) {
          this.drag = { ...d, delta, moved: d.moved || Math.abs(x - d.x) > 3 };
          this.scheduleDraw();
        }
        break;
      }
      case "box":
        this.drag = { ...d, to: [x, y] };
        this.scheduleDraw();
        break;
      case "grab": {
        const raw = dragFrames(x - d.x, this.sheet.ppf);
        const delta = clampDragFrames(raw, this.selectedKeys(), this.ft, this.v?.dope.duration ?? 0);
        if (delta !== d.delta) {
          this.drag = { ...d, delta };
          this.scheduleDraw();
        }
        break;
      }
      default:
        break;
    }
  }

  private up(e: PointerEvent): void {
    const d = this.drag;
    const [x] = this.local(e);
    if (d.kind === "grab") return;
    this.drag = { kind: "none" };
    if (d.kind === "keys") {
      if (d.moved && d.delta !== 0) this.a.move(d.delta);
      else if (d.pending && !d.moved) this.a.select([d.pending], "set");
    } else if (d.kind === "box") {
      const rect = normRect(d.from, d.to);
      const small = rect.x1 - rect.x0 < 3 && rect.y1 - rect.y0 < 3;
      if (small) {
        if (!d.add) this.a.clearSelection();
        // A click in the grid also moves the playhead to that column.
        if (e.button === 0 && !d.add) this.a.setFrame(columnAt(x, this.sheet, this.end));
      } else {
        this.a.select(boxPicks(this.rows, this.inBody(rect), this.sheet, this.ft), d.add ? "add" : "set");
      }
    }
    this.scheduleDraw();
  }

  private inBody(r: Rect): Rect {
    return { ...r, y0: r.y0 - RULER_H, y1: r.y1 - RULER_H };
  }

  private cancelDrag(): void {
    if (this.drag.kind === "grab") return;
    this.drag = { kind: "none" };
    this.scheduleDraw();
  }

  private scrubTo(x: number): void {
    const f = this.tracker.next(columnAt(x, this.sheet, this.end));
    if (f !== null) this.scrub.push(f);
  }

  private selectedKeys() {
    return this.rows.flatMap((r) => r.keys.filter((k) => k.sel));
  }

  private onWheel(e: WheelEvent, fromLeft: boolean): void {
    e.preventDefault();
    const dy = e.deltaMode === 1 ? e.deltaY * 20 : e.deltaY;
    if (e.ctrlKey && !fromLeft) {
      const x = this.local(e)[0];
      this.sheet = zoomAt(this.sheet, Math.pow(1.15, -dy / 100), x);
    } else {
      const tall = contentHeight(this.rows.length) > this.sheet.height;
      if (e.shiftKey || (!tall && !fromLeft)) {
        this.sheet = panBy(this.sheet, -dy * 0.6, 0, this.rows.length, this.end);
      } else {
        this.sheet = panBy(this.sheet, 0, -dy, this.rows.length, this.end);
        this.syncScroll();
      }
    }
    this.scheduleDraw();
  }

  private key(e: KeyboardEvent): void {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
    if (this.drag.kind === "grab") {
      if (e.key === "Escape") this.endGrab(false);
      else if (e.key === "Enter") this.endGrab(true);
      e.preventDefault();
      return;
    }
    const k = e.key;
    if (k === "Delete" || (k === "x" && !e.ctrlKey && !e.shiftKey)) this.a.deleteKeys();
    else if (k === "D" && e.shiftKey && !e.ctrlKey) this.startGrab();
    else if (k === "a" && !e.altKey && !e.ctrlKey) this.a.selectAll();
    else if (k === "a" && e.altKey) this.a.clearSelection();
    else if (k === "Home") {
      this.sheet = fitAll(this.sheet, this.end);
      this.scheduleDraw();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** Shift+D: the copies follow the pointer until a click confirms (Esc cancels). */
  private startGrab(): void {
    if (this.selectedKeys().length === 0) return;
    this.drag = { kind: "grab", x: this.cursor[0], delta: 0 };
    this.root.classList.add("grabbing");
    this.root.focus({ preventScroll: true });
    this.scheduleDraw();
  }

  private endGrab(commit: boolean): void {
    const d = this.drag;
    this.drag = { kind: "none" };
    this.root.classList.remove("grabbing");
    if (d.kind === "grab" && commit && d.delta !== 0) this.a.duplicate(d.delta);
    this.scheduleDraw();
  }

  private dbl(e: MouseEvent): void {
    const [x, y] = this.local(e);
    if (y < RULER_H) return;
    const hit = hitTest(this.rows, x, y - RULER_H, this.sheet, this.ft, this.end);
    if (!hit) return;
    const r = this.rows[hit.row]!;
    if (r.kind === "layer" && r.canKeyCels) this.celMenu(e.clientX, e.clientY, r, hit.frame);
  }

  private context(e: MouseEvent): void {
    e.preventDefault();
    const [x, y] = this.local(e);
    if (y < RULER_H) return;
    const hit = hitTest(this.rows, x, y - RULER_H, this.sheet, this.ft, this.end);
    if (!hit) return;
    const r = this.rows[hit.row]!;
    if (hit.key >= 0 && !r.keys[hit.key]!.sel) this.a.select([[r.id, r.keys[hit.key]!.t]], "set");
    this.celMenu(e.clientX, e.clientY, r, hit.frame);
  }

  private celMenu(cx: number, cy: number, r: DopeRowView, frame: number): void {
    const m = this.menu;
    m.replaceChildren();
    const item = (label: string, run: () => void, enabled = true) => {
      const b = button("ds-mi", label);
      b.disabled = !enabled;
      b.addEventListener("click", () => {
        m.hidden = true;
        run();
      });
      m.append(b);
    };
    if (r.kind === "layer" && r.canKeyCels) {
      m.append(el("div", "ds-mh", `Frame ${frame}: show`));
      for (const c of r.cels) {
        const used = r.keys.some((k) => k.cel === c.id);
        item(`Cel ${c.label}${used ? "  (linked)" : ""}`, () => this.a.setCel(r.id, frame, c.id));
      }
      item("Empty cel", () => this.a.setCel(r.id, frame, "empty"));
      item("New cel (copy of the one shown)", () => this.a.setCel(r.id, frame, "copy"));
      m.append(el("div", "ds-msep"));
    }
    const sel = this.v?.dope.selectedKeys ?? 0;
    item("Unlink selected cels", () => this.a.unlink(), this.v?.dope.canUnlink ?? false);
    item("Duplicate selected keys  (Shift+D)", () => this.startGrab(), sel > 0);
    item("Delete selected keys  (X)", () => this.a.deleteKeys(), sel > 0);
    m.hidden = false;
    const host = this.root.getBoundingClientRect();
    m.style.left = `${Math.min(cx - host.left, host.width - 260)}px`;
    m.style.top = `${Math.max(0, Math.min(cy - host.top, host.height - m.offsetHeight - 4))}px`;
  }

  // ----- drawing -----

  private scheduleDraw(): void {
    if (this.raf) return;
    this.raf = requestAnimationFrame(() => {
      this.raf = 0;
      this.draw();
    });
  }

  private draw(): void {
    const ctx = this.ctx;
    const v = this.v;
    if (!ctx || !v) return;
    const dpr = window.devicePixelRatio || 1;
    const W = this.sheet.width;
    const H = this.sheet.height + RULER_H;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);
    ctx.fillStyle = COL.bg;
    ctx.fillRect(0, 0, W, H);
    const s = this.sheet;
    const end = this.end;
    const ft = this.ft;
    const rows = this.rows;
    const [f0, f1] = visibleFrames(s, end + 4);
    ctx.save();
    ctx.beginPath();
    ctx.rect(0, RULER_H, W, s.height);
    ctx.clip();
    ctx.translate(0, RULER_H);
    // row backgrounds
    rows.forEach((r, i) => {
      const y = rowTop(i, s);
      if (y + ROW_H < 0 || y > s.height) return;
      ctx.fillStyle = r.kind === "summary" ? COL.summary : r.kind === "group" ? COL.group : r.kind === "section" ? "#191919" : i % 2 ? COL.rowB : COL.rowA;
      ctx.fillRect(0, y, W, ROW_H);
      if (r.selected || r.id === this.activeRow) {
        ctx.fillStyle = "rgba(61,111,176,.16)";
        ctx.fillRect(0, y, W, ROW_H);
      }
    });
    // clip end shading, current column, grid
    const endX = frameToX(end + 1, s);
    if (endX < W) {
      ctx.fillStyle = COL.end;
      ctx.fillRect(Math.max(0, endX), 0, W - Math.max(0, endX), s.height);
    }
    const cur = v.animation.frame;
    ctx.fillStyle = COL.cur;
    ctx.fillRect(frameToX(cur, s), 0, s.ppf, s.height);
    const step = s.ppf >= 8 ? 1 : rulerStep(s.ppf, 8);
    for (let f = f0; f <= f1 + 1; f++) {
      if (f % step !== 0 && s.ppf < 8) continue;
      const major = f % 5 === 0;
      ctx.fillStyle = major ? COL.gridMajor : COL.grid;
      ctx.fillRect(Math.round(frameToX(f, s)), 0, 1, s.height);
    }
    // row content
    const grab = this.drag.kind === "grab" ? this.drag.delta : this.drag.kind === "keys" && this.drag.moved ? this.drag.delta : 0;
    const copying = this.drag.kind === "grab";
    rows.forEach((r, i) => {
      const y = rowTop(i, s);
      if (y + ROW_H < 0 || y > s.height || r.kind === "section") return;
      ctx.fillStyle = "rgba(0,0,0,.35)";
      ctx.fillRect(0, y + ROW_H - 1, W, 1);
      if (r.kind === "layer") this.drawCels(ctx, r, y, end, ft, grab, copying);
      else this.drawDiamonds(ctx, r, y, ft, grab, copying);
    });
    // box select
    const d = this.drag;
    if (d.kind === "box") {
      const rc = normRect(d.from, d.to);
      ctx.restore();
      ctx.save();
      ctx.strokeStyle = COL.box;
      ctx.fillStyle = "rgba(143,196,255,.12)";
      ctx.lineWidth = 1;
      ctx.fillRect(rc.x0, rc.y0, rc.x1 - rc.x0, rc.y1 - rc.y0);
      ctx.strokeRect(rc.x0 + 0.5, rc.y0 + 0.5, rc.x1 - rc.x0, rc.y1 - rc.y0);
    }
    ctx.restore();
    // ruler
    this.drawRuler(ctx, W, f0, f1, v);
    // playhead line over the rows
    const px = Math.round(frameCenterX(v.animation.frameF, s));
    ctx.fillStyle = COL.playhead;
    ctx.fillRect(px - 1, RULER_H, 2, s.height);
  }

  private drawRuler(ctx: CanvasRenderingContext2D, W: number, f0: number, f1: number, v: ViewModel): void {
    const s = this.sheet;
    ctx.fillStyle = COL.ruler;
    ctx.fillRect(0, 0, W, RULER_H);
    ctx.fillStyle = "#1a1a1a";
    ctx.fillRect(0, RULER_H - 1, W, 1);
    const step = rulerStep(s.ppf);
    ctx.font = "10px Inter, system-ui, sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "alphabetic";
    for (let f = f0; f <= f1; f++) {
      const x = Math.round(frameCenterX(f, s));
      const major = f % step === 0;
      if (!major && s.ppf < 6) continue;
      ctx.fillStyle = major ? "#8a8a8a" : "#555";
      ctx.fillRect(x, RULER_H - (major ? 10 : 5), 1, major ? 9 : 4);
      if (major) {
        ctx.fillStyle = COL.text;
        ctx.fillText(String(f), x, RULER_H - 13);
      }
    }
    // playhead badge
    const px = frameCenterX(v.animation.frameF, s);
    const label = String(v.animation.frame);
    const bw = Math.max(26, label.length * 8 + 12);
    ctx.fillStyle = COL.playhead;
    ctx.beginPath();
    ctx.roundRect(px - bw / 2, 3, bw, 19, 4);
    ctx.fill();
    ctx.fillStyle = "#fff";
    ctx.font = "600 11px Inter, system-ui, sans-serif";
    ctx.fillText(label, px, 16);
  }

  private drawDiamonds(ctx: CanvasRenderingContext2D, r: DopeRowView, y: number, ft: number, grab: number, copying: boolean): void {
    const s = this.sheet;
    const size = r.kind === "channel" ? 3.5 : 4.5;
    for (const k of r.keys) {
      const f = keyFrame(k.t, ft);
      const x = frameCenterX(f, s);
      if (x < -10 || x > s.width + 10) continue;
      const shape = r.kind === "events" ? marker : diamond;
      shape(ctx, x, y + ROW_H / 2, size, k.sel, grab !== 0 && k.sel && !copying ? 0.35 : 1);
      if (grab !== 0 && k.sel) shape(ctx, frameCenterX(f + grab, s), y + ROW_H / 2, size, true, 0.8);
    }
  }

  private drawCels(ctx: CanvasRenderingContext2D, r: DopeRowView, y: number, end: number, ft: number, grab: number, copying: boolean): void {
    const s = this.sheet;
    const spans = celSpans(r.keys, ft, end);
    const dimmed = r.hidden || r.hiddenInherited;
    ctx.globalAlpha = dimmed ? 0.45 : 1;
    for (const sp of spans) {
      const k = sp.key;
      const x0 = frameToX(sp.from, s);
      const x1 = frameToX(sp.to, s);
      if (x1 < 0 || x0 > s.width) continue;
      const cw = Math.max(2, Math.min(s.ppf, x1 - x0));
      const moving = grab !== 0 && k.sel;
      ctx.globalAlpha = (dimmed ? 0.45 : 1) * (moving && !copying ? 0.4 : 1);
      this.cel(ctx, x0, y, cw, x1 - x0, k, r.locked || r.lockedInherited);
      if (moving) {
        ctx.globalAlpha = 0.8;
        this.cel(ctx, frameToX(sp.from + grab, s), y, cw, 0, k, false);
      }
    }
    ctx.globalAlpha = 1;
    // Non-cel keys on the layer (colour, attachment) as diamonds.
    for (const k of r.keys) {
      if (k.kind !== "key") continue;
      const f = keyFrame(k.t, ft);
      diamond(ctx, frameCenterX(f, s), y + ROW_H / 2, 3.5, k.sel, 1);
    }
  }

  /** One cel: a filled cell where it starts and a hold bar while it is held. */
  private cel(ctx: CanvasRenderingContext2D, x: number, y: number, cellW: number, spanW: number, k: DopeRowView["keys"][number], locked: boolean): void {
    const pad = 2;
    const top = y + pad;
    const h = ROW_H - 2 * pad - 1;
    const color = k.synthetic ? "#3a3a3a" : celColor(k.label || "0", k.sel);
    if (spanW > cellW + 1) {
      // hold bar
      ctx.fillStyle = k.empty ? "#2e2e2e" : shade(color);
      ctx.fillRect(x + cellW, y + ROW_H / 2 - 3, spanW - cellW - 1, 6);
    }
    if (k.empty) {
      ctx.strokeStyle = k.sel ? "#fff" : "#8a8a8a";
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.arc(x + cellW / 2, y + ROW_H / 2, Math.min(4, cellW / 2 - 1), 0, Math.PI * 2);
      ctx.stroke();
      return;
    }
    ctx.fillStyle = color;
    ctx.fillRect(x + 1, top, Math.max(1, cellW - 2), h);
    if (k.sel) {
      ctx.strokeStyle = COL.keySel;
      ctx.lineWidth = 1.5;
      ctx.strokeRect(x + 1.5, top + 0.5, Math.max(1, cellW - 3), h - 1);
    }
    if (k.linked) {
      // linked cel: a small chain mark in the corner
      ctx.fillStyle = "#fff";
      ctx.globalAlpha *= 0.9;
      ctx.beginPath();
      ctx.moveTo(x + cellW - 8, top + 1);
      ctx.lineTo(x + cellW - 1, top + 1);
      ctx.lineTo(x + cellW - 1, top + 8);
      ctx.closePath();
      ctx.fill();
      ctx.globalAlpha /= 0.9;
    }
    if (locked) {
      ctx.fillStyle = "rgba(0,0,0,.35)";
      ctx.fillRect(x + 1, top, Math.max(1, cellW - 2), h);
    }
    if (cellW >= 12 && k.label) {
      ctx.fillStyle = "#fff";
      ctx.font = "600 10px Inter, system-ui, sans-serif";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(k.label, x + cellW / 2, y + ROW_H / 2 + 0.5);
    }
  }
}

function shade(color: string): string {
  // The hold bar is the cell colour, darker.
  return color.replace(/(\d+)% (\d+)%\)$/, (_m, s, l) => `${Math.round(Number(s) * 0.7)}% ${Math.round(Number(l) * 0.7)}%)`);
}

function diamond(ctx: CanvasRenderingContext2D, x: number, y: number, r: number, selected: boolean, alpha: number): void {
  ctx.globalAlpha = alpha;
  ctx.beginPath();
  ctx.moveTo(x, y - r);
  ctx.lineTo(x + r, y);
  ctx.lineTo(x, y + r);
  ctx.lineTo(x - r, y);
  ctx.closePath();
  ctx.fillStyle = selected ? COL.keySel : COL.key;
  ctx.fill();
  ctx.strokeStyle = selected ? "#a0701a" : COL.keyEdge;
  ctx.lineWidth = 1;
  ctx.stroke();
  ctx.globalAlpha = 1;
}

/** An event key: a flag on a pole, so events read differently from pose keys. */
function marker(ctx: CanvasRenderingContext2D, x: number, y: number, r: number, selected: boolean, alpha: number): void {
  ctx.globalAlpha = alpha;
  ctx.fillStyle = selected ? "#ffe9a8" : "#e0566a";
  ctx.strokeStyle = selected ? "#a0701a" : "#4a1a22";
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(x - r, y - r - 3);
  ctx.lineTo(x + r + 2, y - 1);
  ctx.lineTo(x - r, y + 1);
  ctx.closePath();
  ctx.fill();
  ctx.stroke();
  ctx.beginPath();
  ctx.moveTo(x - r + 0.5, y - r - 3);
  ctx.lineTo(x - r + 0.5, y + r + 3);
  ctx.strokeStyle = selected ? "#ffe9a8" : "#c8c8c8";
  ctx.stroke();
  ctx.globalAlpha = 1;
}

/** Draw a layer's current cel into its small canvas, scaled to fit with nearest filtering. */
export function drawThumb(c: HTMLCanvasElement, t: ThumbView | null, bmp: Bitmap | null): void {
  const g = c.getContext("2d");
  if (!g) return;
  g.clearRect(0, 0, c.width, c.height);
  // checker background so transparent cels read
  for (let y = 0; y < c.height; y += 8) {
    for (let x = 0; x < c.width; x += 8) {
      g.fillStyle = (x + y) % 16 === 0 ? "#2f2f2f" : "#383838";
      g.fillRect(x, y, 8, 8);
    }
  }
  if (!t || !bmp) return;
  // Drawn cels give the region in cel pixels; the canvas copy knows which cel pixel is its top-left.
  const origin = "origin" in bmp ? bmp.origin : undefined;
  const sx = t.raster && origin ? t.raster[0] - origin[0] : t.uv[0] * bmp.width;
  const sy = t.raster && origin ? t.raster[1] - origin[1] : t.uv[1] * bmp.height;
  const k = Math.min(c.width / t.w, c.height / t.h);
  const scale = k >= 1 ? Math.floor(k) : k;
  const dw = t.w * scale;
  const dh = t.h * scale;
  g.imageSmoothingEnabled = false;
  g.drawImage(bmp, sx, sy, t.w, t.h, Math.round((c.width - dw) / 2), Math.round((c.height - dh) / 2), dw, dh);
}

