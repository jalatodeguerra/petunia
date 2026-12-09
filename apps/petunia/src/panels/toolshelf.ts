import type { ModalOpName, ViewModel } from "../api";
import { button, el } from "../dom";
import { icon, type IconName } from "../icons";
import type { Mode } from "../logic";
import type { PaintToolName } from "../paint-api";

interface Tool {
  id: string;
  icon: IconName;
  title: string;
  /** Wired: starts this operator in Rust. */
  op?: ModalOpName;
  /** Drawn but not available yet. */
  phase?: string;
}
type Item = Tool | "sep";

const SETUP: Item[] = [
  { id: "select", icon: "select", title: "Select (click a bone)" },
  "sep",
  { id: "grab", icon: "move", title: "Move (G)", op: "grab" },
  { id: "rotate", icon: "rotate", title: "Rotate (R)", op: "rotate" },
  { id: "scale", icon: "scale", title: "Scale (S)", op: "scale" },
  "sep",
  { id: "bone", icon: "createBone", title: "Create bone (B)", phase: "P1" },
  { id: "ik", icon: "ik", title: "IK constraint (K)", phase: "P1" },
];
const ANIMATE: Item[] = SETUP.slice(0, 5);
const WEIGHTS: Item[] = [
  { id: "wdraw", icon: "wdraw", title: "Draw weight (D)", phase: "P2" },
  { id: "wblur", icon: "wblur", title: "Blur (B)", phase: "P2" },
  { id: "wavg", icon: "wavg", title: "Average (A)", phase: "P2" },
  { id: "wsmear", icon: "wsmear", title: "Smear (S)", phase: "P2" },
  "sep",
  { id: "wgrad", icon: "wgrad", title: "Gradient (G)", phase: "P2" },
  { id: "wsample", icon: "picker", title: "Sample weight (Ctrl)", phase: "P2" },
];
const PAINT: Item[] = [
  { id: "marquee", icon: "marquee", title: "Rectangular marquee (M)" },
  { id: "lasso", icon: "lasso", title: "Lasso (Q)" },
  { id: "move_sel", icon: "moveSel", title: "Move selection (V, Alt-drag copies)" },
  "sep",
  { id: "pencil", icon: "pencil", title: "Pencil (B, Shift-click draws a line)" },
  { id: "brush", icon: "brush", title: "Soft brush (P)" },
  { id: "eraser", icon: "eraser", title: "Eraser (E)" },
  { id: "fill", icon: "fill", title: "Fill (G)" },
  "sep",
  { id: "line", icon: "line", title: "Line (L)" },
  { id: "rect", icon: "rect", title: "Rectangle (U)" },
  { id: "ellipse", icon: "ellipse", title: "Ellipse (O)" },
  { id: "picker", icon: "picker", title: "Eyedropper (I, or hold Alt)" },
];

const SETS: Record<Mode, Item[]> = { setup: SETUP, animate: ANIMATE, weights: WEIGHTS, paint: PAINT };

/** Floating tool column. Lives beside (not inside) the viewport element so clicks on it are not viewport clicks. */
export class ToolShelf {
  readonly root = el("div", "shelf");
  private readonly btns = new Map<string, HTMLButtonElement>();
  private mode: Mode | null = null;

  constructor(
    parent: HTMLElement,
    private readonly startModal: (op: ModalOpName) => void,
    private readonly setPaintTool: (tool: PaintToolName) => void = () => undefined,
  ) {
    parent.append(this.root);
    // Keep clicks on the shelf away from the window-level input forwarding side effects.
    this.root.addEventListener("contextmenu", (e) => e.preventDefault());
  }

  private build(mode: Mode): void {
    this.btns.clear();
    this.root.replaceChildren();
    for (const it of SETS[mode]) {
      if (it === "sep") {
        this.root.append(el("span", "shelf-sep"));
        continue;
      }
      const b = button("tool", "", { title: it.phase ? `${it.title} — arrives in ${it.phase}` : it.title });
      b.setAttribute("aria-label", it.title);
      b.append(icon(it.icon, 16));
      if (it.phase) b.disabled = true;
      if (mode === "paint") {
        const tool = it.id as PaintToolName;
        b.addEventListener("click", () => {
          this.setPaintTool(tool);
          b.blur();
        });
      }
      if (it.op) {
        const op = it.op;
        b.addEventListener("click", () => this.startModal(op));
      }
      this.btns.set(it.id, b);
      this.root.append(b);
    }
    this.mode = mode;
  }

  update(v: ViewModel, mode: Mode): void {
    if (this.mode !== mode) this.build(mode);
    const busy = v.modal !== null;
    // Truthful highlight: a running G/R/S lights its tool, otherwise Select is the active tool.
    const id = mode === "setup" || mode === "animate" ? (v.modal?.op ?? "select") : mode === "paint" ? v.paint.tool : "";
    for (const [k, b] of this.btns) {
      const tool = SETS[mode].find((t) => t !== "sep" && t.id === k) as Tool | undefined;
      b.classList.toggle("on", k === id);
      b.disabled = !!tool?.phase || (tool?.op !== undefined && busy);
    }
  }
}
