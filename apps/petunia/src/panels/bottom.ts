import type { LayerNodeView, ViewModel } from "../api";
import { Memo, button, el } from "../dom";
import { icon } from "../icons";
import { boneNamesInTreeOrder, type Mode } from "../logic";
import { Timeline, type TimelineActions } from "./timeline";

const FRAMES = 6;

export interface ConstraintActions {
  removeIk(id: string): void;
  setIk(id: string, field: "mix" | "bend", value: number): void;
  addIk(): void;
  bakeIk(): void;
}

function mono(text: string, cls = ""): HTMLElement {
  return el("span", `field-box mono ${cls}`.trim(), text);
}
function ib(name: Parameters<typeof icon>[0], title: string): HTMLButtonElement {
  const b = button("ibtn", "", { title, disabled: true });
  b.append(icon(name, 13));
  return b;
}

/** Mode-dependent bottom panel. Everything that needs data the document does not have yet is drawn disabled. */
export class BottomPanel {
  private readonly memo = new Memo();
  private readonly timeline: Timeline;
  private readonly collapsed = new Set<string>();
  private mode: Mode = "setup";
  private view: ViewModel | null = null;
  private dopeTab: "dope" | "graph" = "dope";

  constructor(
    private readonly head: HTMLElement,
    private readonly body: HTMLElement,
    timelineActions: TimelineActions,
    private readonly constraintActions: ConstraintActions,
  ) {
    this.body.classList.add("scroll");
    this.timeline = new Timeline(timelineActions);
  }

  update(v: ViewModel, mode: Mode): void {
    this.view = v;
    this.mode = mode;
    this.render();
    // The timeline updates in place (the playhead moves every frame while playing).
    if (this.mode === "animate" && this.dopeTab === "dope") this.timeline.update(v);
  }

  private signature(v: ViewModel): string {
    switch (this.mode) {
      case "setup":
        return JSON.stringify(["setup", v.constraints, v.mode]);
      case "animate":
        return JSON.stringify(["animate", this.dopeTab]);
      case "paint":
        return JSON.stringify(["paint", v.outliner.layers, [...this.collapsed]]);
      case "weights":
        return JSON.stringify(["weights", boneNamesInTreeOrder(v.outliner.bones), v.skeletonName]);
    }
  }

  private render(): void {
    const v = this.view;
    if (!v || !this.memo.changed(this.signature(v))) return;
    this.head.replaceChildren();
    this.body.replaceChildren();
    this.body.className = "bottom-body scroll";
    switch (this.mode) {
      case "setup":
        return this.setup(v);
      case "animate":
        return this.animate(v);
      case "paint":
        return this.paint(v);
      case "weights":
        return this.weights(v);
    }
  }

  private setup(v: ViewModel): void {
    const a = this.constraintActions;
    const add = button("sbtn wide", "Add IK ", { title: "Select two chained bones and a target bone, then add a two-bone IK constraint (Shift+I)" });
    add.append(el("span", "dim", "Shift I"));
    add.addEventListener("click", () => a.addIk());
    this.head.append(
      el("span", "strong", "Constraints"),
      el("span", "dim", "Setup mode edits the rest pose. Switch to Animate to key poses."),
      el("span", "grow"),
      add,
    );
    const t = el("div", "ctable");
    for (const h of ["#", "Name", "Type", "Bones", "Mix", "Bend", ""]) t.append(el("span", "th", h));
    v.constraints.forEach((c, i) => {
      t.append(
        el("span", "td dim", String(i + 1)),
        el("span", `td${c.involvesSelected ? " sel" : ""}`, c.name),
        el("span", "td", "Two-bone IK"),
        el("span", "td", `${c.parent} \u2192 ${c.child} \u00b7 target ${c.target}`),
        el("span", "td mono", c.mix.toFixed(2)),
        el("span", "td", c.bendPositive ? "positive" : "negative"),
      );
      const rm = button("sbtn", "\u00d7", { title: "Remove constraint" });
      rm.addEventListener("click", () => a.removeIk(c.id));
      const cell = el("span", "td");
      cell.append(rm);
      t.append(cell);
    });
    this.body.append(t);
    if (v.constraints.length === 0) {
      this.body.append(el("div", "empty pad", "No constraints yet. Select two chained bones and a target bone, then press Shift+I in the viewport."));
    }
  }

  private animate(v: ViewModel): void {
    const h = this.head;
    const tabs = el("div", "btabs");
    for (const [id, label] of [["dope", "Timeline"], ["graph", "Graph editor"]] as const) {
      const b = button(`btab${this.dopeTab === id ? " on" : ""}`, label);
      b.addEventListener("click", () => {
        this.dopeTab = id;
        this.render();
      });
      tabs.append(b);
    }
    h.append(tabs);
    this.body.className = "bottom-body";
    if (this.dopeTab === "graph") {
      this.body.append(el("div", "empty pad", "The graph editor arrives in P2. The full dope sheet with layer rows and cels arrives in a later P1 step."));
      return;
    }
    this.timeline.mount(h, this.body);
    this.timeline.update(v);
  }

  private paint(v: ViewModel): void {
    const h = this.head;
    const play = button("play green", "", { title: "Cels and playback arrive in P1/P2", disabled: true });
    play.append(icon("play", 13));
    const onion = button("tgl", "", { disabled: true, title: "Onion skin arrives in P2" });
    onion.append(icon("onion", 13), el("span", "", "Onion skin"));
    const nf = button("tgl", "New frame ", { disabled: true, title: "New frame arrives in P2" });
    nf.append(el("span", "dim", "Alt N"));
    h.append(
      el("span", "strong", "Layers and frames"),
      el("span", "vdiv"),
      ib("prev", "Frames arrive in P1/P2"),
      play,
      ib("next", "Frames arrive in P1/P2"),
      mono("01 / 06", "off"),
      onion,
      nf,
      el("span", "dim grow right", "Cels arrive in P1/P2 · ○ empty · drawing and linked cels are not available yet"),
    );
    const grid = el("div", "lf");
    const hd = el("div", "lf-head");
    const hl = el("div", "lf-left dim");
    hl.append(el("span", "sp"), el("span", "sp"), el("span", "", "Layer"));
    hd.append(hl);
    for (let i = 1; i <= FRAMES; i++) {
      const c = el("div", `lf-fh${i === 1 ? " cur" : ""}`);
      c.append(el("span", "", String(i)));
      hd.append(c);
    }
    grid.append(hd);
    if (v.outliner.layers.length === 0) grid.append(el("div", "empty pad", "No layers in this skeleton."));
    const lay = (nodes: LayerNodeView[], depth: number, path: string) => {
      nodes.forEach((n, i) => {
        const key = `${path}/${i}`;
        const row = el("div", `lf-row${n.kind === "group" ? " group" : ""}${n.kind === "layer" && n.selected ? " sel" : ""}`);
        const left = el("div", "lf-left");
        const eye = el("span", "vis off");
        eye.title = "Layer visibility arrives in P1";
        eye.append(icon("eye", 13));
        const lock = el("span", "vis off");
        lock.title = "Layer lock arrives in P1";
        lock.append(icon("lock", 13));
        left.append(eye, lock);
        const ind = el("span", "indent");
        ind.style.width = `${depth * 14}px`;
        left.append(ind);
        if (n.kind === "group") {
          const open = !this.collapsed.has(key);
          const ar = el("span", `arrow${open ? " open" : ""}`);
          ar.append(icon("chevronRight", 11));
          left.append(ar, icon("folderGroup", 14, "folder"), el("span", "lbl strong", n.name));
          row.addEventListener("click", () => {
            if (!this.collapsed.delete(key)) this.collapsed.add(key);
            this.render();
          });
        } else {
          left.append(el("span", "arrow none"), el("span", "lbl", n.name), el("span", "dim small blend", n.blendMode));
        }
        row.append(left);
        for (let f = 1; f <= FRAMES; f++) {
          const c = el("div", `lf-cel${f === 1 ? " cur" : ""}`);
          c.append(el("span", "cel-empty"));
          c.title = "Cels arrive in P1/P2";
          row.append(c);
        }
        grid.append(row);
        if (n.kind === "group" && !this.collapsed.has(key)) lay(n.children, depth + 1, key);
      });
    };
    lay(v.outliner.layers, 0, "L");
    this.body.className = "bottom-body scroll lf-wrap";
    this.body.append(grid);
  }

  private weights(v: ViewModel): void {
    this.head.append(
      el("span", "strong", "Weight report"),
      el("span", "dim", `${v.skeletonName} · per-bone influence after normalizing · arrives in P2`),
    );
    const t = el("div", "wtable");
    for (const h of ["Vertex group", "Vertices", "Average influence", "Max"]) t.append(el("span", "th", h));
    for (const name of boneNamesInTreeOrder(v.outliner.bones)) {
      t.append(el("span", "td", name), el("span", "td mono dim", "—"));
      const avg = el("span", "td");
      avg.append(el("span", "bar"), el("span", "mono dim", "—"));
      t.append(avg, el("span", "td mono dim", "—"));
    }
    this.body.append(t);
  }
}
