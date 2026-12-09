// Colour panel of Paint mode: hue ring with a saturation/value square, alpha, hex, the foreground
// and background swatches (X swaps, D resets) and the recent colours.
import type { ViewModel } from "../api";
import { Memo, button, el } from "../dom";
import { paintApi, type Rgba } from "../paint-api";
import "./paint.css";
import { dragWheel, formatHex, hsvToRgb, parseHex, ringPoint, rgbToHsv, svPoint, wheelGeometry, wheelHit, type Hsv, type WheelGeometry, type WheelPart } from "./color-math";

const SIZE = 156;

const css = (c: readonly number[]) => `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${(c[3] ?? 255) / 255})`;

export class ColorPanel {
  readonly root = el("div", "color-panel");
  private readonly canvas = document.createElement("canvas");
  private readonly g: WheelGeometry = wheelGeometry(SIZE);
  private readonly fg = button("sw fg", "", { title: "Foreground colour (click to edit)" });
  private readonly bg = button("sw bg", "", { title: "Background colour (click to edit)" });
  private readonly swap = button("sbtn", "X", { title: "Swap foreground and background (X)" });
  private readonly reset = button("sbtn", "D", { title: "Default colours: black and white (D)" });
  private readonly hex = el("input", "chex mono");
  private readonly alpha = el("input", "calpha");
  private readonly alphaLabel = el("span", "mono dim", "255");
  private readonly recent = el("div", "recent");
  private readonly memo = new Memo();
  private hsv: Hsv = { h: 0, s: 0, v: 0 };
  private target: "fg" | "bg" = "fg";
  private colors: { fg: Rgba; bg: Rgba } = { fg: [0, 0, 0, 255], bg: [255, 255, 255, 255] };
  private dragging: Exclude<WheelPart, null> | null = null;
  private inflight = false;
  private queued: Rgba | null = null;
  private ring: HTMLCanvasElement | null = null;

  constructor(private readonly run: (p: Promise<ViewModel>) => void) {
    const dpr = Math.max(1, Math.round(window.devicePixelRatio || 1));
    this.canvas.width = SIZE * dpr;
    this.canvas.height = SIZE * dpr;
    this.canvas.style.width = `${SIZE}px`;
    this.canvas.style.height = `${SIZE}px`;
    this.canvas.className = "wheel";
    this.canvas.dataset.dpr = String(dpr);
    this.alpha.type = "range";
    this.alpha.min = "0";
    this.alpha.max = "255";
    this.alpha.title = "Alpha";
    this.hex.type = "text";
    this.hex.spellcheck = false;
    this.hex.title = "Hex colour: #rrggbb or #rrggbbaa";

    const sw = el("div", "swatches");
    const pair = el("div", "swpair");
    pair.append(this.bg, this.fg);
    const btns = el("div", "swbtns");
    btns.append(this.swap, this.reset);
    sw.append(pair, btns);

    const alphaRow = el("div", "crow");
    alphaRow.append(el("span", "dim clabel", "Alpha"), this.alpha, this.alphaLabel);
    const hexRow = el("div", "crow");
    hexRow.append(el("span", "dim clabel", "Hex"), this.hex);
    this.root.append(this.canvas, sw, alphaRow, hexRow, el("div", "dim clabel", "Recent"), this.recent);

    this.canvas.addEventListener("pointerdown", (e) => this.down(e));
    this.canvas.addEventListener("pointermove", (e) => this.move(e));
    this.canvas.addEventListener("pointerup", (e) => this.up(e));
    this.canvas.addEventListener("pointercancel", (e) => this.up(e));
    this.fg.addEventListener("click", () => this.edit("fg"));
    this.bg.addEventListener("click", () => this.edit("bg"));
    this.swap.addEventListener("click", () => this.run(paintApi.swapColors()));
    this.reset.addEventListener("click", () => this.run(paintApi.defaultColors()));
    this.alpha.addEventListener("input", () => {
      const c = this.current();
      this.commit([c[0], c[1], c[2], Number(this.alpha.value)], false);
    });
    this.alpha.addEventListener("change", () => this.commit(this.current(), true));
    this.hex.addEventListener("change", () => {
      const c = parseHex(this.hex.value);
      if (c) {
        this.hsv = rgbToHsv(c[0], c[1], c[2]);
        this.commit(c, true);
      } else this.hex.value = formatHex(this.current());
    });
    this.hex.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter") this.hex.blur();
    });
  }

  private current(): Rgba {
    return this.colors[this.target];
  }

  private edit(which: "fg" | "bg"): void {
    this.target = which;
    const c = this.current();
    this.hsv = rgbToHsv(c[0], c[1], c[2]);
    this.paint();
    this.fields();
  }

  update(v: ViewModel): void {
    const p = v.paint;
    this.colors = { fg: p.foreground, bg: p.background };
    if (!this.dragging) {
      const c = this.current();
      // Keep hue and saturation of grey and black colours while they are edited.
      const shown = hsvToRgb(this.hsv);
      if (shown[0] !== c[0] || shown[1] !== c[1] || shown[2] !== c[2]) this.hsv = rgbToHsv(c[0], c[1], c[2]);
    }
    if (this.memo.changed(JSON.stringify([p.foreground, p.background, p.recent, this.target, this.hsv, this.dragging]))) {
      this.paint();
      this.fields();
      this.renderRecent(p.recent);
    }
  }

  private fields(): void {
    const c = this.current();
    this.fg.style.setProperty("--c", css(this.colors.fg));
    this.bg.style.setProperty("--c", css(this.colors.bg));
    this.fg.classList.toggle("on", this.target === "fg");
    this.bg.classList.toggle("on", this.target === "bg");
    if (document.activeElement !== this.hex) this.hex.value = formatHex(c);
    this.alpha.value = String(c[3]);
    this.alphaLabel.textContent = String(c[3]);
  }

  private renderRecent(list: Rgba[]): void {
    this.recent.replaceChildren();
    for (const c of list) {
      const b = button("sw small", "", { title: `${formatHex(c)} (click: foreground, Shift-click: background)` });
      b.style.setProperty("--c", css(c));
      b.addEventListener("click", (e) => this.run(paintApi.setColor(e.shiftKey ? "bg" : "fg", c, true)));
      this.recent.append(b);
    }
    if (list.length === 0) this.recent.append(el("span", "dim", "Colours you draw with show up here."));
  }

  // ---- wheel ----

  private at(e: PointerEvent): [number, number] {
    const r = this.canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  private down(e: PointerEvent): void {
    const [x, y] = this.at(e);
    const part = wheelHit(this.g, x, y);
    if (!part) return;
    e.preventDefault();
    this.canvas.setPointerCapture(e.pointerId);
    this.dragging = part;
    this.drag(x, y);
  }

  private move(e: PointerEvent): void {
    if (!this.dragging) return;
    const [x, y] = this.at(e);
    this.drag(x, y);
  }

  private up(e: PointerEvent): void {
    if (!this.dragging) return;
    this.canvas.releasePointerCapture?.(e.pointerId);
    const [x, y] = this.at(e);
    this.drag(x, y);
    this.dragging = null;
    this.commit(this.current(), true);
  }

  private drag(x: number, y: number): void {
    if (!this.dragging) return;
    this.hsv = dragWheel(this.g, this.dragging, this.hsv, x, y);
    const [r, g, b] = hsvToRgb(this.hsv);
    this.commit([r, g, b, this.current()[3]], false);
  }

  /** Show the colour at once; send it with one request in flight (only the newest while busy). */
  private commit(c: Rgba, remember: boolean): void {
    this.colors[this.target] = c;
    this.paint();
    this.fields();
    this.queued = c;
    if (remember) this.queuedRemember = true;
    this.pump();
  }
  private queuedRemember = false;

  private pump(): void {
    if (this.inflight || !this.queued) return;
    const c = this.queued;
    const remember = this.queuedRemember && this.dragging === null;
    this.queued = null;
    if (remember) this.queuedRemember = false;
    this.inflight = true;
    const p = paintApi.setColor(this.target, c, remember);
    void p
      .then((v) => {
        // Mid-drag answers would only move the picker back; the final one lands.
        if (!this.dragging && !this.queued) this.run(Promise.resolve(v));
      })
      .catch((e) => console.error(e))
      .finally(() => {
        this.inflight = false;
        this.pump();
      });
  }

  // ---- drawing ----

  private paint(): void {
    const ctx = this.canvas.getContext("2d");
    if (!ctx) return;
    const dpr = Number(this.canvas.dataset.dpr ?? 1);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, SIZE, SIZE);
    ctx.drawImage(this.ringImage(), 0, 0, SIZE, SIZE);
    const g = this.g;
    // Saturation/value square for the current hue: white to hue left to right, then to black downwards.
    const side = Math.round(g.half * 2);
    const x0 = Math.round(g.cx - g.half);
    const y0 = Math.round(g.cy - g.half);
    const hue = `hsl(${this.hsv.h}, 100%, 50%)`;
    const h = ctx.createLinearGradient(x0, 0, x0 + side, 0);
    h.addColorStop(0, "#fff");
    h.addColorStop(1, hue);
    ctx.fillStyle = h;
    ctx.fillRect(x0, y0, side, side);
    const v = ctx.createLinearGradient(0, y0, 0, y0 + side);
    v.addColorStop(0, "rgba(0,0,0,0)");
    v.addColorStop(1, "#000");
    ctx.fillStyle = v;
    ctx.fillRect(x0, y0, side, side);
    const marker = (px: number, py: number) => {
      ctx.beginPath();
      ctx.arc(px, py, 5, 0, Math.PI * 2);
      ctx.strokeStyle = "#000";
      ctx.lineWidth = 3;
      ctx.stroke();
      ctx.strokeStyle = "#fff";
      ctx.lineWidth = 1.5;
      ctx.stroke();
    };
    marker(...ringPoint(g, this.hsv.h));
    marker(...svPoint(g, this.hsv.s, this.hsv.v));
  }

  private ringImage(): HTMLCanvasElement {
    if (this.ring) return this.ring;
    const c = document.createElement("canvas");
    c.width = SIZE;
    c.height = SIZE;
    const ctx = c.getContext("2d");
    if (ctx) {
      const img = ctx.createImageData(SIZE, SIZE);
      const g = this.g;
      for (let y = 0; y < SIZE; y++) {
        for (let x = 0; x < SIZE; x++) {
          const d = Math.hypot(x + 0.5 - g.cx, y + 0.5 - g.cy);
          if (d > g.outer || d < g.inner) continue;
          const h = ((Math.atan2(x + 0.5 - g.cx, -(y + 0.5 - g.cy)) * 180) / Math.PI + 360) % 360;
          const [r, gg, b] = hsvToRgb({ h, s: 1, v: 1 });
          const i = (y * SIZE + x) * 4;
          // Soft outer and inner edge.
          const a = Math.min(1, g.outer - d + 0.5, d - g.inner + 0.5);
          img.data.set([r, gg, b, Math.round(255 * Math.max(0, a))], i);
        }
      }
      ctx.putImageData(img, 0, 0);
    }
    this.ring = c;
    return c;
  }
}
