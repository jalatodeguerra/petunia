// Tool options of Paint mode, shown in the mode bar: the settings of the active tool plus the
// "draw in setup pose" toggle.
import type { ViewModel } from "../api";
import { button, el } from "../dom";
import { paintApi, type PaintOptions, type PaintToolName } from "../paint-api";
import "./paint.css";

type Key = keyof PaintOptions | "setupPose";

interface Control {
  root: HTMLElement;
  /** Tools this control applies to. */
  tools: readonly PaintToolName[] | "all";
  set(v: ViewModel): void;
}

export class PaintOptionsBar {
  private readonly controls: Control[] = [];

  constructor(
    readonly root: HTMLElement,
    private readonly run: (p: Promise<ViewModel>) => void,
  ) {
    root.classList.add("paint-opts");
    const send = (key: Key, value: number) => this.run(paintApi.setOption(key, value));

    this.number("Size", "size", 1, 64, 1, ["pencil", "eraser", "line", "rect", "ellipse"], send, "Pencil, eraser and shape size in pixels ([ and ])");
    this.check("Pixel-perfect", "pixelPerfect", ["pencil", "eraser"], send, "Remove L-shaped corners from freehand lines");
    this.number("Brush", "brushSize", 1, 128, 1, ["brush"], send, "Soft brush diameter in pixels ([ and ])");
    this.number("Hardness", "hardness", 0, 100, 5, ["brush"], send, "Soft brush hardness (percent)", 100);
    this.number("Opacity", "opacity", 1, 100, 5, ["brush"], send, "Soft brush opacity (percent)", 100);
    this.check("Pressure", "pressure", ["brush"], send, "Pen pressure changes size and opacity");
    this.check("Global", "fillGlobal", ["fill"], send, "Fill every matching pixel, not only the connected area");
    this.check("8-way", "fillEight", ["fill"], send, "Connect diagonal neighbours");
    this.number("Tolerance", "fillTolerance", 0, 255, 1, ["fill"], send, "How far a colour may differ and still be filled");
    this.check("Filled", "filled", ["rect", "ellipse"], send, "Fill the shape instead of outlining it");
    this.check("Draw in setup pose", "setupPose", "all", send, "Show the layer unrotated and draw on it there");
    const desel = button("sbtn", "Deselect", { title: "Clear the selection (Ctrl+D or Esc)" });
    desel.addEventListener("click", () => {
      this.run(paintApi.deselect());
      desel.blur();
    });
    this.root.append(desel);
  }

  private add(c: Control): void {
    this.controls.push(c);
    this.root.append(c.root);
  }

  private number(label: string, key: keyof PaintOptions, min: number, max: number, step: number, tools: readonly PaintToolName[], send: (k: Key, v: number) => void, title: string, scale = 1): void {
    const root = el("label", "opt");
    root.title = title;
    const input = el("input", "optnum");
    input.type = "number";
    input.min = String(min);
    input.max = String(max);
    input.step = String(step);
    root.append(el("span", "dim", label), input);
    const commit = () => {
      const n = Number(input.value);
      if (Number.isFinite(n)) send(key, Math.min(max, Math.max(min, n)) / scale);
    };
    input.addEventListener("change", commit);
    input.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter" || e.key === "Escape") input.blur();
    });
    this.add({
      root,
      tools,
      set: (v) => {
        if (document.activeElement !== input) input.value = String(Math.round(Number(v.paint.options[key]) * scale));
      },
    });
  }

  private check(label: string, key: Key, tools: readonly PaintToolName[] | "all", send: (k: Key, v: number) => void, title: string): void {
    const b = button("tgl", label, { title });
    b.addEventListener("click", () => {
      send(key, b.classList.contains("on") ? 0 : 1);
      b.blur();
    });
    this.add({
      root: b,
      tools,
      set: (v) => {
        const on = key === "setupPose" ? v.paint.setupPose : Boolean(v.paint.options[key]);
        b.classList.toggle("on", on);
        b.setAttribute("aria-pressed", String(on));
      },
    });
  }

  update(v: ViewModel): void {
    const tool = v.paint.tool;
    for (const c of this.controls) {
      c.root.hidden = c.tools !== "all" && !c.tools.includes(tool);
      c.set(v);
    }
  }
}
