// The graph editor: a canvas that draws the GraphView Rust returns (curves, keys, handles, grid,
// playhead, box select, menus) and forwards pointer, wheel and key events as panel actions.
// Zoom, pan, hit testing, selection, G with axis lock, T and V menus, and the handle rules are
// all in Rust (crates/petunia_editor/src/graph.rs).
import type { ViewModel } from "../api";
import { button, el } from "../dom";
import type { GraphView } from "../panel-types";
import { panel } from "./bus";
import { Coalescer, blurOnPointerLeave, graphKeyAction, graphWheelAmount, labelColor, pointerButton } from "./graph-logic";

const BG = "#1b1b1b";
const GRID = "#2a2a2a";
const GRID_MAJOR = "#3a3a3a";
const TEXT = "#9a9a9a";
const RULER = "#262626";

export class GraphPanel {
  readonly root = el("div", "graph-root");
  private readonly canvas = el("canvas", "graph-canvas");
  private readonly menu = el("div", "graph-menu");
  private readonly info = el("span", "dim small");
  private readonly only = button("tgl small", "Only selected", { title: "Show only the channels of the selected bones" });
  private ctx: CanvasRenderingContext2D | null = null;
  private view: GraphView | null = null;
  private size: [number, number] = [0, 0];
  private ro: ResizeObserver | null = null;
  private raf = 0;
  private dragging = false;
  private readonly moves = new Coalescer<{ x: number; y: number; shift: boolean; button: "left" | "middle" | "right" | "none" }>((m) =>
    panel({ type: "graph_pointer", phase: "move", button: m.button, x: m.x, y: m.y, shift: m.shift }),
  );
  private wheelAcc = { amount: 0, x: 0, y: 0, ctrl: false, shift: false, scheduled: false };

  constructor() {
    const bar = el("div", "graph-bar");
    const frame = button("sbtn wide", "Frame all", { title: "Fit the curves in the view (Home)" });
    frame.addEventListener("click", () => {
      void panel({ type: "graph_frame_all" });
      frame.blur();
    });
    this.only.addEventListener("click", () => {
      void panel({ type: "graph_only_selected", on: !this.view?.onlySelected });
      this.only.blur();
    });
    bar.append(
      this.only,
      frame,
      el("span", "dim small", "Wheel zoom · Ctrl wheel time · Shift wheel value · middle drag pan · G move (X, Y lock) · T interpolation · V handle type · A select all · X delete"),
      el("span", "grow"),
      this.info,
    );
    const stage = el("div", "graph-stage");
    stage.append(this.canvas, this.menu);
    this.menu.hidden = true;
    this.root.append(bar, stage);
    this.root.tabIndex = 0;
    this.attach(stage);
  }

  /** Put the panel into `body` and tell Rust the graph is open (so it builds the view). */
  mount(body: HTMLElement): void {
    body.className = "bottom-body";
    body.append(this.root);
    this.ctx = this.canvas.getContext("2d");
    this.ro?.disconnect();
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(this.canvas.parentElement!);
    void panel({ type: "graph_open", open: true });
    this.resize();
  }

  dispose(): void {
    this.ro?.disconnect();
    this.ro = null;
    cancelAnimationFrame(this.raf);
    this.raf = 0;
    void panel({ type: "graph_open", open: false });
  }

  update(v: ViewModel): void {
    this.view = v.panels.graph;
    this.only.classList.toggle("on", this.view.onlySelected);
    this.info.textContent = this.view.selected > 0 ? `${this.view.selected} selected` : "";
    this.renderMenu();
    this.schedule();
  }

  // ----- events -----

  private local(e: { clientX: number; clientY: number }): { x: number; y: number } {
    const r = this.canvas.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  }

  private attach(stage: HTMLElement): void {
    const c = this.canvas;
    c.addEventListener("pointerdown", (e) => {
      const b = pointerButton(e.button);
      if (!b) return;
      e.preventDefault();
      this.root.focus({ preventScroll: true });
      c.setPointerCapture(e.pointerId);
      this.dragging = true;
      const p = this.local(e);
      void panel({ type: "graph_pointer", phase: "down", button: b, x: p.x, y: p.y, shift: e.shiftKey });
    });
    c.addEventListener("pointermove", (e) => {
      const p = this.local(e);
      const b = !this.dragging ? "none" : e.buttons & 4 ? "middle" : "left";
      this.moves.push({ x: p.x, y: p.y, shift: e.shiftKey, button: b });
    });
    const up = (e: PointerEvent) => {
      const b = pointerButton(e.button);
      if (!b || !this.dragging) return;
      this.dragging = false;
      const p = this.local(e);
      this.moves.clear();
      // The final position first, so the operator ends where the pointer is.
      void panel({ type: "graph_pointer", phase: "move", button: b, x: p.x, y: p.y, shift: e.shiftKey });
      void panel({ type: "graph_pointer", phase: "up", button: b, x: p.x, y: p.y, shift: e.shiftKey });
    };
    c.addEventListener("pointerup", up);
    c.addEventListener("pointercancel", up);
    c.addEventListener("pointerleave", () => {
      if (!this.dragging) void panel({ type: "graph_pointer_leave" });
      if (blurOnPointerLeave(this.dragging, this.view?.modal ?? null) && document.activeElement === this.root) this.root.blur();
    });
    c.addEventListener("contextmenu", (e) => e.preventDefault());
    c.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const p = this.local(e);
        const a = this.wheelAcc;
        a.amount += graphWheelAmount(e.deltaY, e.deltaMode);
        Object.assign(a, { x: p.x, y: p.y, ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey });
        if (!a.scheduled) {
          a.scheduled = true;
          requestAnimationFrame(() => {
            a.scheduled = false;
            const amount = a.amount;
            a.amount = 0;
            if (amount !== 0) void panel({ type: "graph_wheel", x: a.x, y: a.y, amount, ctrl: a.ctrl, shift: a.shift });
          });
        }
      },
      { passive: false },
    );
    // Keys go to the graph while the pointer is over it (like Blender), unless typing.
    stage.addEventListener("pointerenter", () => {
      const t = document.activeElement;
      if (!(t instanceof HTMLInputElement || t instanceof HTMLSelectElement || t instanceof HTMLTextAreaElement)) this.root.focus({ preventScroll: true });
    });
    this.root.addEventListener("keydown", (e) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
      const a = graphKeyAction(e);
      if (!a) return;
      e.preventDefault();
      e.stopPropagation();
      void panel(a);
    });
  }

  private resize(): void {
    const host = this.canvas.parentElement;
    if (!host) return;
    const r = host.getBoundingClientRect();
    const w = Math.max(1, Math.round(r.width));
    const h = Math.max(1, Math.round(r.height));
    if (w === this.size[0] && h === this.size[1]) return;
    this.size = [w, h];
    const dpr = window.devicePixelRatio || 1;
    this.canvas.width = Math.round(w * dpr);
    this.canvas.height = Math.round(h * dpr);
    this.canvas.style.width = `${w}px`;
    this.canvas.style.height = `${h}px`;
    void panel({ type: "graph_resize", width: w, height: h });
    this.schedule();
  }

  private renderMenu(): void {
    const m = this.view?.menu;
    this.menu.hidden = !m;
    if (!m) {
      this.menu.replaceChildren();
      return;
    }
    this.menu.replaceChildren(el("div", "popup-title", m.title));
    m.items.forEach((it, i) => {
      const b = button(`popup-item${it.active ? " active" : ""}`, it.label);
      b.addEventListener("pointerdown", (e) => e.stopPropagation());
      b.addEventListener("click", () => void panel({ type: "graph_menu", index: i }));
      this.menu.append(b);
    });
    this.menu.style.left = `${Math.min(m.x, Math.max(0, this.size[0] - 150))}px`;
    this.menu.style.top = `${Math.min(m.y, Math.max(0, this.size[1] - 160))}px`;
  }

  // ----- drawing -----

  private schedule(): void {
    if (this.raf) return;
    this.raf = requestAnimationFrame(() => {
      this.raf = 0;
      this.draw();
    });
  }

  private draw(): void {
    const ctx = this.ctx;
    const v = this.view;
    if (!ctx || !v) return;
    const [w, h] = this.size;
    const dpr = window.devicePixelRatio || 1;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = BG;
    ctx.fillRect(0, 0, w, h);
    ctx.font = "10px Inter, system-ui, sans-serif";
    ctx.textBaseline = "middle";
    // grid
    for (const g of v.gridY) {
      ctx.strokeStyle = g.major ? "#4a4a4a" : GRID;
      ctx.beginPath();
      ctx.moveTo(v.gutter, Math.round(g.px) + 0.5);
      ctx.lineTo(w, Math.round(g.px) + 0.5);
      ctx.stroke();
    }
    for (const g of v.gridX) {
      ctx.strokeStyle = g.major ? GRID_MAJOR : GRID;
      ctx.beginPath();
      ctx.moveTo(Math.round(g.px) + 0.5, v.rulerH);
      ctx.lineTo(Math.round(g.px) + 0.5, h);
      ctx.stroke();
    }
    // curves
    ctx.save();
    ctx.beginPath();
    ctx.rect(v.gutter, v.rulerH, w - v.gutter, h - v.rulerH);
    ctx.clip();
    for (const c of v.curves) {
      ctx.strokeStyle = c.color;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      c.points.forEach(([x, y], i) => (i === 0 ? ctx.moveTo(x, y) : ctx.lineTo(x, y)));
      ctx.stroke();
      ctx.lineWidth = 1;
      for (const k of c.keys) {
        for (const hd of [k.in, k.out]) {
          if (!hd) continue;
          ctx.strokeStyle = hd.sel ? "#ffd27a" : "#8a8a8a";
          ctx.beginPath();
          ctx.moveTo(k.x, k.y);
          ctx.lineTo(hd.x, hd.y);
          ctx.stroke();
          ctx.fillStyle = hd.sel ? "#ffd27a" : "#1b1b1b";
          ctx.strokeStyle = hd.kind === "free" ? "#e96a6a" : hd.kind === "vector" ? "#6ae9a3" : hd.kind === "aligned" ? "#d38be8" : "#e8d36a";
          ctx.beginPath();
          ctx.arc(hd.x, hd.y, 3.2, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        }
      }
      for (const k of c.keys) {
        ctx.fillStyle = k.sel ? "#fff2c4" : c.color;
        ctx.strokeStyle = k.sel ? "#ff9d2e" : "#111";
        ctx.lineWidth = k.sel ? 2 : 1;
        ctx.beginPath();
        ctx.rect(k.x - 3.5, k.y - 3.5, 7, 7);
        ctx.fill();
        ctx.stroke();
      }
    }
    ctx.restore();
    // value labels
    ctx.fillStyle = BG;
    ctx.fillRect(0, v.rulerH, v.gutter, h - v.rulerH);
    ctx.fillStyle = TEXT;
    ctx.textAlign = "right";
    for (const g of v.gridY) ctx.fillText(g.label, v.gutter - 6, g.px);
    // ruler
    ctx.fillStyle = RULER;
    ctx.fillRect(0, 0, w, v.rulerH);
    ctx.fillStyle = TEXT;
    ctx.textAlign = "center";
    for (const g of v.gridX) ctx.fillText(g.label, g.px, v.rulerH / 2);
    // playhead
    if (v.playheadX >= v.gutter && v.playheadX <= w) {
      ctx.strokeStyle = "#4f8fea";
      ctx.beginPath();
      ctx.moveTo(Math.round(v.playheadX) + 0.5, 0);
      ctx.lineTo(Math.round(v.playheadX) + 0.5, h);
      ctx.stroke();
      ctx.fillStyle = "#4f8fea";
      ctx.fillRect(v.playheadX - 4, 0, 8, 5);
    }
    // legend
    ctx.textAlign = "left";
    let ly = v.rulerH + 10;
    for (const c of v.curves) {
      ctx.fillStyle = c.color;
      ctx.fillRect(v.gutter + 8, ly - 4, 8, 8);
      ctx.fillStyle = "#cfcfcf";
      ctx.fillText(c.label, v.gutter + 22, ly);
      ly += 14;
      if (ly > h - 10) break;
    }
    if (v.boxSelect) {
      const [x0, y0, x1, y1] = v.boxSelect;
      ctx.fillStyle = "rgba(79,143,234,.12)";
      ctx.strokeStyle = "#4f8fea";
      ctx.fillRect(x0, y0, x1 - x0, y1 - y0);
      ctx.strokeRect(x0 + 0.5, y0 + 0.5, x1 - x0, y1 - y0);
    }
    if (v.modal) {
      ctx.font = "600 11px Inter, system-ui, sans-serif";
      const tw = ctx.measureText(v.modal).width + 16;
      ctx.fillStyle = "#4f8fea";
      ctx.fillRect(v.gutter + 8, h - 26, tw, 18);
      ctx.fillStyle = labelColor("#4f8fea");
      ctx.fillText(v.modal, v.gutter + 16, h - 17);
    }
    if (v.empty) {
      ctx.font = "12px Inter, system-ui, sans-serif";
      ctx.fillStyle = "#7a7a7a";
      ctx.textAlign = "center";
      ctx.fillText(v.empty, (w + v.gutter) / 2, h / 2);
    }
  }
}
