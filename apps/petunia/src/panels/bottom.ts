import type { ViewModel } from "../api";
import { Memo, button, el } from "../dom";
import { boneNamesInTreeOrder, type Mode } from "../logic";
import { GraphPanel } from "./graph";
import { Timeline, type TimelineActions } from "./timeline";

export interface ConstraintActions {
  removeIk(id: string): void;
  setIk(id: string, field: "mix" | "bend", value: number): void;
  addIk(): void;
  bakeIk(): void;
}

/** Mode-dependent bottom panel. Everything that needs data the document does not have yet is drawn disabled. */
export class BottomPanel {
  private readonly memo = new Memo();
  private readonly timeline: Timeline;
  private mode: Mode = "setup";
  private view: ViewModel | null = null;
  private dopeTab: "dope" | "graph" = "dope";
  private readonly graph = new GraphPanel();
  private graphMounted = false;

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
    if ((this.mode === "animate" && this.dopeTab === "dope") || this.mode === "paint") this.timeline.update(v);
    else if (this.mode === "animate" && this.graphMounted) {
      this.timeline.updateHead(v);
      this.graph.update(v);
    }
  }

  private signature(v: ViewModel): string {
    switch (this.mode) {
      case "setup":
        return JSON.stringify(["setup", v.constraints, v.mode]);
      case "animate":
        return JSON.stringify(["animate", this.dopeTab]);
      case "paint":
        return JSON.stringify(["paint"]);
      case "weights":
        return JSON.stringify(["weights", boneNamesInTreeOrder(v.outliner.bones), v.skeletonName]);
    }
  }

  private render(): void {
    const v = this.view;
    if (!v || !this.memo.changed(this.signature(v))) return;
    if (this.graphMounted) {
      this.graph.dispose();
      this.graphMounted = false;
    }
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
      this.timeline.mountHead(h);
      this.graph.mount(this.body);
      this.graphMounted = true;
      this.timeline.updateHead(v);
      this.graph.update(v);
      return;
    }
    this.timeline.mount(h, this.body);
    this.timeline.update(v);
  }

  /** Paint mode shares the timeline: cels and the playhead decide which drawing a stroke lands on. */
  private paint(v: ViewModel): void {
    this.body.className = "bottom-body";
    this.timeline.mount(this.head, this.body);
    this.timeline.update(v);
  }

  private weights(v: ViewModel): void {
    this.head.append(
      el("span", "strong", "Weight report"),
      el("span", "dim", `${v.skeletonName} · per-bone influence after normalizing`),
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
