import type { ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import { MODES, MODE_ACCENT, MODE_LABEL, view3dTooltip, type Mode } from "../logic";

export interface ModebarActions {
  setMode(m: Mode): void;
  openPalette(): void;
  toggleAutoKey(): void;
  toggleOnion(): void;
}

/** A control that is drawn but not wired yet. */
function stub(cls: string, label: string, phase: string, ic?: Parameters<typeof icon>[0]): HTMLButtonElement {
  const b = button(`tgl ${cls}`, "", { title: `${label} arrives in ${phase}`, disabled: true });
  if (ic) b.append(icon(ic, 14));
  b.append(el("span", "", label));
  return b;
}

function readout(label: string, value: string, phase: string, cls = ""): HTMLElement {
  const w = el("span", "readout");
  w.title = `${label} arrives in ${phase}`;
  w.append(el("span", "dim", label), el("span", `mono ${cls}`.trim(), value));
  return w;
}

export class Modebar {
  private readonly tabs = new Map<Mode, HTMLButtonElement>();
  private readonly modeSpecific = el("div", "mode-controls");
  private readonly viewSeg = el("div", "seg");
  private readonly btn3d = button("seg-btn", "3D view", { disabled: true });
  private shown: Mode | null = null;
  private autoKey: HTMLButtonElement | null = null;
  private onion: HTMLButtonElement | null = null;

  constructor(
    root: HTMLElement,
    private readonly a: ModebarActions,
  ) {
    const seg = el("div", "seg");
    seg.setAttribute("role", "group");
    seg.setAttribute("aria-label", "Editor mode");
    for (const m of MODES) {
      const b = button("seg-btn mode-btn", MODE_LABEL[m]);
      b.style.setProperty("--accent", MODE_ACCENT[m]);
      b.addEventListener("click", () => a.setMode(m));
      this.tabs.set(m, b);
      seg.append(b);
    }
    const v2 = button("seg-btn on", "2D view");
    this.viewSeg.append(v2, this.btn3d);
    this.viewSeg.setAttribute("role", "group");
    this.viewSeg.setAttribute("aria-label", "Viewport");

    const search = button("search-cmd", "", { title: "Search commands (F3)" });
    search.append(icon("search", 13), el("span", "grow", "Search commands"), el("span", "kbd mono", "F3"));
    search.addEventListener("click", () => a.openPalette());

    root.append(seg, el("span", "dim small", "Tab"), el("span", "vdiv"), this.modeSpecific, el("div", "grow"), this.viewSeg, search);
  }

  update(v: ViewModel, mode: Mode): void {
    for (const [m, b] of this.tabs) b.classList.toggle("on", m === mode);
    if (this.autoKey) {
      this.autoKey.classList.toggle("on", v.animation.autoKey);
      this.autoKey.setAttribute("aria-pressed", String(v.animation.autoKey));
    }
    if (this.onion) {
      this.onion.classList.toggle("on", v.onion.on);
      this.onion.setAttribute("aria-pressed", String(v.onion.on));
    }
    this.viewSeg.hidden = mode === "paint";
    this.btn3d.title = view3dTooltip(v.projectType);
    if (this.shown === mode) return;
    this.shown = mode;
    const c = this.modeSpecific;
    c.replaceChildren();
    this.autoKey = null;
    this.onion = null;
    if (mode === "animate") {
      const auto = button("tgl auto-key", "", {
        title: "Auto-key: a finished pose edit writes keys at the playhead. Off: the pose is temporary until you insert a key (I).",
      });
      auto.append(el("span", "rec-dot"), el("span", "", "Auto-key"));
      auto.addEventListener("click", () => {
        this.a.toggleAutoKey();
        auto.blur();
      });
      this.autoKey = auto;
      auto.classList.toggle("on", v.animation.autoKey);
      const onion = button("tgl", "", { title: "Onion skin: ghosts of the poses before and after the playhead (set the frame counts in the timeline)" });
      onion.append(icon("onion", 14), el("span", "", "Onion skin"));
      onion.addEventListener("click", () => {
        this.a.toggleOnion();
        onion.blur();
      });
      this.onion = onion;
      onion.classList.toggle("on", v.onion.on);
      c.append(
        onion,
        stub("", "Center of mass", "P1", "com"),
        stub("", "Motion trail", "P1", "trail"),
        auto,
      );
    } else if (mode === "paint") {
      c.append(
        readout("Brush", "1 px", "P2"),
        readout("Pixel-perfect", "On", "P2", "ok"),
        readout("Symmetry", "Off", "P2"),
      );
    } else if (mode === "weights") {
      const auto = button("tgl primary", "", { title: "Auto weights arrives in P2", disabled: true });
      auto.append(el("span", "", "Auto weights"), el("span", "kbd-in", "Ctrl P"));
      c.append(readout("Weight", "1.000", "P2"), readout("Radius", "24 px", "P2"), auto);
    }
  }
}
