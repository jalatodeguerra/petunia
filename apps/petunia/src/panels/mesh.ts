// The mesh panel: a floating card over the viewport with the mesh tools of the layer being edited
// (convert to mesh, vertex tools, bind and automatic weights, weight brush, hitboxes). It holds no state:
// every value shown comes from `view.mesh.ui`, and every control is one Tauri command.
import "./mesh.css";
import type { ViewModel } from "../api";
import { button, el } from "../dom";
import type { BrushMode, BrushSettings, Falloff } from "../mesh-api";
import type { Mode } from "../logic";
import { lockedNames, meshSummary, panelPlan, pct } from "./mesh-logic";

export interface MeshActions {
  setMode(mode: "off" | "edit" | "weights"): void;
  /** Switch the editor's mode tab (Setup / Weights). */
  setEditorMode(m: Mode): void;
  convert(): void;
  setGenerate(detail: number, density: number): void;
  retriangulate(): void;
  deleteVertices(): void;
  select(what: "all" | "none" | "invert"): void;
  bind(): void;
  autoWeights(selectedVertices: boolean, selectedBones: boolean): void;
  setAutoOptions(selectedVertices: boolean, selectedBones: boolean): void;
  resetWeights(): void;
  setBrush(b: BrushSettings): void;
  toggleLock(bone: string): void;
  hitboxStart(): void;
  hitboxFinish(): void;
  hitboxCancel(): void;
  hitboxSelect(id: string | null): void;
  hitboxDelete(id: string): void;
  showHitboxes(on: boolean): void;
}

const COLLAPSED = "petunia.meshpanel.collapsed";

interface Slider {
  row: HTMLElement;
  input: HTMLInputElement;
  value: HTMLElement;
}

function slider(label: string, min: number, max: number, step: number, onInput: (v: number) => void): Slider {
  const row = el("label", "mp-row");
  const input = el("input", "mp-range");
  input.type = "range";
  input.min = String(min);
  input.max = String(max);
  input.step = String(step);
  const value = el("span", "mp-val mono");
  row.append(el("span", "mp-lbl", label), input, value);
  input.addEventListener("input", () => onInput(Number(input.value)));
  // A focused range input would swallow the viewport hotkeys.
  input.addEventListener("change", () => input.blur());
  return { row, input, value };
}

function check(label: string, title: string, onChange: (on: boolean) => void): { row: HTMLElement; input: HTMLInputElement } {
  const row = el("label", "mp-check");
  row.title = title;
  const input = el("input");
  input.type = "checkbox";
  input.addEventListener("change", () => {
    onChange(input.checked);
    input.blur();
  });
  row.append(input, el("span", "", label));
  return { row, input };
}

function segmented<T extends string>(items: [T, string][], onPick: (v: T) => void): { root: HTMLElement; set(v: T): void } {
  const root = el("div", "seg mp-seg");
  const btns = new Map<T, HTMLButtonElement>();
  for (const [v, label] of items) {
    const b = button("seg-btn", label);
    b.addEventListener("click", () => {
      onPick(v);
      b.blur();
    });
    btns.set(v, b);
    root.append(b);
  }
  return {
    root,
    set(v) {
      for (const [k, b] of btns) b.classList.toggle("on", k === v);
    },
  };
}

function section(title: string): { root: HTMLElement; body: HTMLElement } {
  const root = el("div", "mp-sec");
  const body = el("div", "mp-body");
  root.append(el("div", "mp-sec-title", title), body);
  return { root, body };
}

function act(label: string, title: string, run: () => void, cls = ""): HTMLButtonElement {
  const b = button(`mp-btn ${cls}`.trim(), label, { title });
  b.addEventListener("click", () => {
    run();
    b.blur();
  });
  return b;
}

export class MeshPanel {
  readonly root = el("div", "mesh-panel");
  private readonly head = el("button", "mp-head");
  private readonly title = el("span", "grow strong");
  private readonly body = el("div", "mp-content");
  private readonly hint = el("div", "mp-hint");

  // convert
  private readonly convertSec = section("Convert");
  private detail!: Slider;
  private density!: Slider;
  // mesh
  private readonly meshSec = section("Mesh");
  private readonly summary = el("div", "mp-summary");
  private readonly modeSeg = segmented<"edit" | "weights" | "off">(
    [
      ["off", "Object"],
      ["edit", "Edit mesh"],
      ["weights", "Weights"],
    ],
    (m) => this.pickMode(m),
  );
  // edit
  private readonly editSec = section("Vertices");
  private readonly selCount = el("div", "mp-summary");
  // bind
  private readonly bindSec = section("Bind");
  private onlyVerts!: ReturnType<typeof check>;
  private onlyBones!: ReturnType<typeof check>;
  // paint
  private readonly paintSec = section("Weight brush");
  private brushMode!: ReturnType<typeof segmented<BrushMode>>;
  private size!: Slider;
  private strength!: Slider;
  private weight!: Slider;
  private falloff!: ReturnType<typeof segmented<Falloff>>;
  private readonly bone = el("div", "mp-summary");
  private readonly lockBtn = act("Lock bone", "Locked bones keep their weights while painting and in automatic weights (per user, not saved in the project)", () => {});
  private readonly locks = el("div", "mp-chips");
  // hitboxes
  private readonly hitSec = section("Hitboxes");
  private readonly hitList = el("div", "mp-list");
  private readonly hitActions = el("div", "mp-actions");
  private showHit!: ReturnType<typeof check>;

  private view: ViewModel | null = null;
  private sig = "";
  private brush: BrushSettings = { size: 30, strength: 0.5, weight: 1, falloff: "smooth", mode: "add" };

  constructor(
    parent: HTMLElement,
    private readonly a: MeshActions,
  ) {
    const collapsed = (() => {
      try {
        return localStorage.getItem(COLLAPSED) === "1";
      } catch {
        return false;
      }
    })();
    this.root.classList.toggle("collapsed", collapsed);
    this.head.type = "button";
    this.head.title = "Mesh tools: convert to mesh, edit vertices, bind and weight, hitboxes";
    this.head.append(this.title, el("span", "mp-chev", "▾"));
    this.head.addEventListener("click", () => {
      const c = this.root.classList.toggle("collapsed");
      try {
        localStorage.setItem(COLLAPSED, c ? "1" : "0");
      } catch {
        /* storage unavailable */
      }
      this.head.blur();
    });
    this.root.append(this.head, this.body);
    this.root.addEventListener("contextmenu", (e) => e.preventDefault());
    // Clicks on the panel are not viewport clicks.
    this.build();
    this.body.append(this.hint, this.convertSec.root, this.meshSec.root, this.editSec.root, this.bindSec.root, this.paintSec.root, this.hitSec.root);
    parent.append(this.root);
  }

  private pickMode(m: "off" | "edit" | "weights"): void {
    if (m === "weights") this.a.setEditorMode("weights");
    else {
      if (this.view?.mesh.ui.mode === "weights") this.a.setEditorMode("setup");
      this.a.setMode(m);
    }
  }

  private build(): void {
    const a = this.a;
    // Convert.
    this.detail = slider("Detail", 0, 1, 0.01, (d) => a.setGenerate(d, Number(this.density.input.value)));
    this.density = slider("Density", 0, 1, 0.01, (d) => a.setGenerate(Number(this.detail.input.value), d));
    this.convertSec.body.append(
      this.detail.row,
      this.density.row,
      act("Convert to mesh", "Trace the alpha outline, add interior points and triangulate. One undo step; Undo gives the sprite back.", () => a.convert(), "primary"),
    );
    // Mesh.
    this.meshSec.body.append(this.summary, this.modeSeg.root);
    // Edit.
    const row1 = el("div", "mp-actions");
    row1.append(
      act("All", "Select all vertices (A)", () => a.select("all")),
      act("None", "Deselect (Alt+A)", () => a.select("none")),
      act("Invert", "Invert the selection", () => a.select("invert")),
    );
    const row2 = el("div", "mp-actions");
    row2.append(
      act("Re-triangulate", "Rebuild the triangles from the outline and interior points (T)", () => a.retriangulate()),
      act("Delete", "Delete the selected vertices (X)", () => a.deleteVertices()),
    );
    this.editSec.body.append(this.selCount, row1, row2);
    // Bind.
    this.onlyVerts = check("Selected vertices only", "Automatic weights write only the selected vertices", (on) => a.setAutoOptions(on, this.onlyBones.input.checked));
    this.onlyBones = check("Selected bones only", "Only the selected bones receive weight", (on) => a.setAutoOptions(this.onlyVerts.input.checked, on));
    const bindRow = el("div", "mp-actions");
    bindRow.append(
      act("Bind to bones", "Capture the bind pose of the selected bones", () => a.bind()),
      act("Auto weights", "Heat-diffusion weights from the bone layout (locked bones are kept)", () => a.autoWeights(this.onlyVerts.input.checked, this.onlyBones.input.checked), "primary"),
      act("Reset", "Clear all weights: every vertex follows the layer's bone", () => a.resetWeights()),
    );
    this.bindSec.body.append(this.onlyVerts.row, this.onlyBones.row, bindRow);
    // Brush.
    this.brushMode = segmented<BrushMode>(
      [
        ["add", "Add"],
        ["subtract", "Subtract"],
        ["replace", "Replace"],
        ["smooth", "Smooth"],
      ],
      (m) => this.pushBrush({ mode: m }),
    );
    this.size = slider("Size", 2, 200, 1, (v) => this.pushBrush({ size: v }));
    this.strength = slider("Strength", 0, 1, 0.01, (v) => this.pushBrush({ strength: v }));
    this.weight = slider("Weight", 0, 1, 0.01, (v) => this.pushBrush({ weight: v }));
    this.falloff = segmented<Falloff>(
      [
        ["smooth", "Smooth"],
        ["linear", "Linear"],
        ["hard", "Hard"],
      ],
      (f) => this.pushBrush({ falloff: f }),
    );
    this.lockBtn.addEventListener("click", () => {
      const id = this.view?.properties?.boneId;
      if (id) a.toggleLock(id);
    });
    this.paintSec.body.append(this.brushMode.root, this.size.row, this.strength.row, this.weight.row, this.falloff.root, this.bone, this.lockBtn, this.locks);
    // Hitboxes.
    this.showHit = check("Show hitboxes", "Draw hitbox outlines in the viewport", (on) => a.showHitboxes(on));
    this.hitSec.body.append(this.showHit.row, this.hitList, this.hitActions);
  }

  private pushBrush(p: Partial<BrushSettings>): void {
    this.brush = { ...this.brush, ...p };
    this.a.setBrush(this.brush);
  }

  update(v: ViewModel, mode: Mode): void {
    this.view = v;
    const ui = v.mesh.ui;
    const plan = panelPlan(ui, mode);
    this.root.hidden = !plan.visible;
    if (!plan.visible) return;
    this.title.textContent = plan.title;
    this.hint.textContent = plan.hint;
    this.hint.hidden = plan.hint === "";
    this.brush = ui.brush;
    this.convertSec.root.hidden = !plan.convert;
    this.meshSec.root.hidden = !plan.mesh;
    this.editSec.root.hidden = !plan.edit;
    this.bindSec.root.hidden = !plan.bind;
    this.paintSec.root.hidden = !plan.paint;
    this.hitSec.root.hidden = !plan.hitboxes;
    const busy = ui.busy;
    this.root.classList.toggle("busy", busy);
    const setSlider = (s: Slider, v: number, text: string) => {
      if (document.activeElement !== s.input) s.input.value = String(v);
      s.value.textContent = text;
    };
    setSlider(this.detail, ui.generate.detail, pct(ui.generate.detail));
    setSlider(this.density, ui.generate.density, pct(ui.generate.density));
    if (ui.target?.kind === "mesh") this.summary.textContent = meshSummary(ui.target);
    this.modeSeg.set(mode === "weights" ? "weights" : ui.mode === "edit" ? "edit" : "off");
    this.selCount.textContent = ui.selectedCount === 0 ? "No vertices selected" : `${ui.selectedCount} selected`;
    this.onlyVerts.input.checked = ui.autoSelectedVertices;
    this.onlyBones.input.checked = ui.autoSelectedBones;
    this.brushMode.set(ui.brush.mode);
    setSlider(this.size, ui.brush.size, `${Math.round(ui.brush.size)} px`);
    setSlider(this.strength, ui.brush.strength, pct(ui.brush.strength));
    setSlider(this.weight, ui.brush.weight, ui.brush.weight.toFixed(2));
    this.weight.row.hidden = ui.brush.mode !== "replace";
    this.falloff.set(ui.brush.falloff);
    const active = v.properties;
    this.bone.textContent = ui.heatBone ? `Painting: ${ui.heatBone}` : "Select a bone to paint";
    const isLocked = !!active && ui.locked.includes(active.boneId);
    this.lockBtn.textContent = isLocked ? "Unlock bone" : "Lock bone";
    this.lockBtn.disabled = !active;
    this.lockBtn.classList.toggle("on", isLocked);
    // Locked bone chips.
    const names = lockedNames(ui.locked, v.bones);
    const chipSig = names.map((n) => n.id).join(",");
    if (chipSig !== this.sig) {
      this.sig = chipSig;
      this.locks.replaceChildren(
        ...names.map((n) => {
          const c = button("mp-chip", `\u{1F512} ${n.name}`, { title: "Click to unlock" });
          c.addEventListener("click", () => {
            this.a.toggleLock(n.id);
            c.blur();
          });
          return c;
        }),
      );
    }
    // Hitboxes.
    this.showHit.input.checked = ui.showHitboxes;
    this.hitList.replaceChildren(
      ...ui.hitboxes.map((h) => {
        const r = el("div", `mp-hit${h.active ? " on" : ""}`);
        const pick = button("mp-hit-name", h.name, { title: h.active ? "Back to editing the mesh" : "Edit this hitbox's points" });
        pick.addEventListener("click", () => {
          this.a.hitboxSelect(h.active ? null : h.id);
          pick.blur();
        });
        const del = button("mp-x", "×", { title: "Delete this hitbox" });
        del.addEventListener("click", () => this.a.hitboxDelete(h.id));
        r.append(pick, del);
        return r;
      }),
    );
    this.hitActions.replaceChildren(
      ...(ui.drawing !== null
        ? [act("Close shape", "Finish the polygon (Enter)", () => this.a.hitboxFinish(), "primary"), act("Cancel", "Esc", () => this.a.hitboxCancel())]
        : [act("Add hitbox", "Draw a polygon on this layer by clicking points", () => this.a.hitboxStart(), "primary")]),
    );
  }
}
