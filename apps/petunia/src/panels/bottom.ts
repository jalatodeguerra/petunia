import type { LayerNodeView, ViewModel } from "../api";
import { Memo, button, el } from "../dom";
import { icon } from "../icons";
import { boneNamesInTreeOrder, type Mode } from "../logic";

const BONE_DOTS = ["#e6b84a", "#e6b84a", "#e6b84a", "#ff8fd0", "#7fd18b", "#5e9c67", "#6aa0ff", "#4a78c0"];
const FRAMES = 6;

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
  private readonly collapsed = new Set<string>();
  private mode: Mode = "setup";
  private view: ViewModel | null = null;
  private dopeTab: "dope" | "graph" = "dope";

  constructor(
    private readonly head: HTMLElement,
    private readonly body: HTMLElement,
  ) {
    this.body.classList.add("scroll");
  }

  update(v: ViewModel, mode: Mode): void {
    this.view = v;
    this.mode = mode;
    this.render();
  }

  private signature(v: ViewModel): string {
    switch (this.mode) {
      case "setup":
        return "setup";
      case "animate":
        return JSON.stringify(["animate", this.dopeTab, boneNamesInTreeOrder(v.outliner.bones), v.fps]);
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
        return this.setup();
      case "animate":
        return this.animate(v);
      case "paint":
        return this.paint(v);
      case "weights":
        return this.weights(v);
    }
  }

  private setup(): void {
    this.head.append(
      el("span", "strong", "Constraints"),
      el("span", "dim", "Setup mode edits the rest pose. Switch to Animate to key poses."),
    );
    const t = el("div", "ctable");
    for (const h of ["#", "Name", "Type", "Bones", "Mix", "Notes"]) t.append(el("span", "th", h));
    this.body.append(t, el("div", "empty pad", "No constraints yet. IK and physics constraints arrive in P1/P3."));
  }

  private animate(v: ViewModel): void {
    const h = this.head;
    const tabs = el("div", "btabs");
    for (const [id, label] of [["dope", "Dope sheet"], ["graph", "Graph editor"]] as const) {
      const b = button(`btab${this.dopeTab === id ? " on" : ""}`, label);
      b.addEventListener("click", () => {
        this.dopeTab = id;
        this.render();
      });
      tabs.append(b);
    }
    const play = button("play", "", { title: "Animation arrives in P1", disabled: true });
    play.append(icon("play", 13));
    const clip = el("span", "field-box clip off");
    clip.append(el("span", "", "No clip"), icon("chevronDown", 13));
    h.append(
      tabs,
      el("span", "vdiv"),
      ib("first", "Animation arrives in P1"),
      ib("prev", "Animation arrives in P1"),
      play,
      ib("next", "Animation arrives in P1"),
      ib("last", "Animation arrives in P1"),
      icon("loop", 13, "dim"),
      mono("00 / 24", "off"),
      el("span", "dim", `${Number(v.fps.toFixed(2))} fps`),
      clip,
      el("span", "dim ml", "Start"),
      mono("0", "off"),
      el("span", "dim", "End"),
      mono("24", "off"),
      el("span", "dim grow right", "Animation arrives in P1"),
      button("sbtn", "−", { disabled: true, title: "Animation arrives in P1" }),
      button("sbtn", "+", { disabled: true, title: "Animation arrives in P1" }),
    );
    const fa = button("sbtn wide", "Frame all ", { disabled: true, title: "Animation arrives in P1" });
    fa.append(el("span", "dim", "Home"));
    h.append(fa);

    const tl = el("div", "tl");
    const ruler = el("div", "tl-ruler");
    const filt = el("div", "tl-left dim");
    filt.append(icon("search", 13), el("span", "", "Filter channels"));
    const rt = el("div", "tl-track");
    for (let f = 0; f <= 24; f += 2) {
      const tick = el("div", "tick major");
      tick.style.left = `${(f / 24) * 100}%`;
      tick.append(el("span", "mono", String(f)));
      rt.append(tick);
    }
    ruler.append(filt, rt);
    const rows = el("div", "tl-rows scroll");
    const row = (label: string, summary: boolean, dot?: string) => {
      const r = el("div", `tl-row${summary ? " sum" : ""}`);
      const l = el("div", "tl-left");
      if (dot) {
        const d = el("span", "bdot");
        d.style.background = dot;
        l.append(d);
      }
      l.append(el("span", "", label));
      const track = el("div", "tl-track");
      for (let f = 0; f <= 24; f += 4) {
        const g = el("div", "gridline");
        g.style.left = `${(f / 24) * 100}%`;
        track.append(g);
      }
      r.append(l, track);
      return r;
    };
    if (this.dopeTab === "graph") {
      rows.append(el("div", "empty pad", "Graph editor arrives in P1."));
    } else {
      rows.append(row("Summary", true));
      boneNamesInTreeOrder(v.outliner.bones).forEach((n, i) => rows.append(row(n, false, BONE_DOTS[i % BONE_DOTS.length])));
    }
    const ph = el("div", "playhead");
    ph.append(el("span", "mono", "0"));
    const marks = el("div", "tl-markers");
    marks.append(el("div", "tl-left dim small", "Markers"), el("div", "tl-track"));
    tl.append(ruler, rows, marks, ph);
    this.body.className = "bottom-body";
    this.body.append(tl);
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
