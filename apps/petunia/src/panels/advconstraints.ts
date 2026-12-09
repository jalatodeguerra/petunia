// FABRIK and transform constraints next to the two-bone IK cards: chain or bones from the
// selection, target, iterations, mix, stretch, per-channel mix and offset, local space, and a
// keyable mix (the diamond button creates ConstraintMix keys in Animate mode).
import type { ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import type { ConstraintCard, KeyStateName, NameId } from "../panel-types";
import { gesture, panel } from "./bus";
import { fillSelect, smallButton, textInput } from "./ui";

export const CHANNEL_LABEL: Record<string, string> = {
  mix: "Mix",
  rotate: "Rotation",
  x: "X",
  y: "Y",
  scale_x: "Scale X",
  scale_y: "Scale Y",
  shear_y: "Shear Y",
};

/** Title of a diamond key button for a key state. */
export function keyTitle(state: KeyStateName, animate: boolean): string {
  if (!animate) return "Switch to Animate mode to key this value";
  return state === "keyed" ? "Keyed at this frame (click to remove the key)" : state === "animated" ? "Animated (click to key this frame)" : "Click to key this value at the playhead";
}

function diamond(card: ConstraintCard, i: number, animate: boolean): HTMLButtonElement {
  const state = card.keyState[i] ?? "none";
  const b = button(`keydiamond ${state}`, "", { title: keyTitle(state, animate), disabled: !animate });
  b.append(icon("key", 12));
  b.addEventListener("click", () => {
    void panel({ type: "constraint_key", id: card.id, channel: card.channels[i]! });
    b.blur();
  });
  return b;
}

function slider(card: ConstraintCard, i: number): { row: HTMLElement } {
  const field = `cmix_${card.id}_${i}`;
  const g = gesture(field);
  const inp = el("input", "ik-mix");
  inp.type = "range";
  inp.min = "0";
  inp.max = "1";
  inp.step = "0.01";
  inp.value = String(card.mix[i] ?? 0);
  const out = el("span", "mono ik-out", (card.mix[i] ?? 0).toFixed(2));
  let down = false;
  inp.addEventListener("pointerdown", () => {
    down = true;
    g.begin();
  });
  inp.addEventListener("input", () => {
    out.textContent = Number(inp.value).toFixed(2);
    void panel({ type: "constraint_edit", id: card.id, field: "mix", channel: card.channels[i]!, value: Number(inp.value) });
  });
  const end = () => {
    if (down) {
      down = false;
      g.end();
    }
  };
  inp.addEventListener("pointerup", end);
  inp.addEventListener("pointercancel", end);
  inp.addEventListener("change", end);
  const row = el("div", "ik-line");
  row.append(inp, out);
  return { row };
}

function offsetInput(card: ConstraintCard, i: number): HTMLInputElement {
  const inp = el("input", "field-box mono ev-num");
  inp.type = "number";
  inp.step = i === 0 || i === 5 ? "0.1" : "0.5";
  inp.value = String(Number((card.offset[i] ?? 0).toFixed(4)));
  inp.title = "Offset added to the target's channel (rotation and shear in radians)";
  const g = gesture(`coff_${card.id}_${i}`);
  inp.addEventListener("focus", () => g.begin());
  inp.addEventListener("blur", () => g.end());
  inp.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") inp.blur();
  });
  inp.addEventListener("change", () => {
    const n = Number(inp.value);
    if (Number.isFinite(n)) void panel({ type: "constraint_edit", id: card.id, field: "offset", channel: card.channels[i]!, value: n });
  });
  return inp;
}

function checkbox(label: string, on: boolean, title: string, change: (v: boolean) => void): HTMLElement {
  const l = el("label", "check-row");
  const c = el("input");
  c.type = "checkbox";
  c.checked = on;
  c.addEventListener("change", () => change(c.checked));
  l.append(c, el("span", "", label));
  l.title = title;
  return l;
}

function buildCard(c: ConstraintCard, bones: NameId[], animate: boolean): HTMLElement {
  const box = el("div", `ik-card${c.involvesSelected ? " involved" : ""}`);
  const title = el("div", "ik-title");
  const name = textInput("pname-in grow", (v) => void panel({ type: "constraint_edit", id: c.id, field: "name", value: v }));
  name.value = c.name;
  name.defaultValue = c.name;
  const rm = button("sbtn", "×", { title: "Remove constraint (and its keys)" });
  rm.addEventListener("click", () => void panel({ type: "constraint_remove", id: c.id }));
  title.append(name, el("span", "dim small", c.kind === "fabrik" ? "FABRIK" : "Transform"), rm);
  box.append(title, el("div", "ik-line dim", `${c.kind === "fabrik" ? "Chain" : "Bones"}: ${c.bones.join(" → ")}`));

  const target = el("select", "select-input");
  fillSelect(target, bones.map((b) => ({ value: b.id, label: b.name })), c.target);
  target.addEventListener("change", () => {
    void panel({ type: "constraint_edit", id: c.id, field: "target", value: target.value });
    target.blur();
  });
  const tRow = el("div", "ik-line");
  tRow.append(el("span", "flabel", "Target"), target);
  box.append(tRow);

  if (c.kind === "fabrik") {
    const it = el("input", "field-box mono ev-num");
    it.type = "number";
    it.min = "1";
    it.max = String(c.maxIterations);
    it.value = String(c.iterations);
    it.title = `Solver passes, 1 to ${c.maxIterations}`;
    it.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter") it.blur();
    });
    it.addEventListener("change", () => void panel({ type: "constraint_edit", id: c.id, field: "iterations", value: Number(it.value) }));
    const tol = el("input", "field-box mono ev-num");
    tol.type = "number";
    tol.step = "0.01";
    tol.min = "0";
    tol.value = String(c.tolerance);
    tol.title = "Stop early when the tip is this close to the target";
    tol.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter") tol.blur();
    });
    tol.addEventListener("change", () => void panel({ type: "constraint_edit", id: c.id, field: "tolerance", value: Number(tol.value) }));
    const row = el("div", "ik-line");
    row.append(el("span", "flabel", "Iterations"), it, el("span", "flabel", "Tolerance"), tol);
    const mixRow = el("div", "ik-line");
    mixRow.append(el("span", "flabel", "Mix"), slider(c, 0).row, diamond(c, 0, animate));
    const st = checkbox("Stretch", c.stretch, "Scale the chain so it can reach beyond its length", (v) =>
      void panel({ type: "constraint_edit", id: c.id, field: "stretch", value: v }),
    );
    box.append(row, mixRow, st);
  } else {
    box.append(
      checkbox("Local space", c.local, "Blend the bone's local channels with the target's local channels", (v) =>
        void panel({ type: "constraint_edit", id: c.id, field: "local", value: v }),
      ),
    );
    const t = el("div", "tc-table");
    for (const h of ["Channel", "Mix", "", "Offset"]) t.append(el("span", "th", h));
    c.channels.forEach((ch, i) => {
      t.append(el("span", "flabel", CHANNEL_LABEL[ch] ?? ch), slider(c, i).row, diamond(c, i, animate), offsetInput(c, i));
    });
    box.append(t);
  }
  return box;
}

export class AdvConstraints {
  readonly root = el("div", "adv-constraints");
  private readonly list = el("div");
  private sig = "";

  constructor() {
    const bar = el("div", "ik-bar");
    bar.append(
      smallButton("Add FABRIK", "Select a chain of bones (a parent chain) and make the target bone active", () => panel({ type: "constraint_add_fabrik" })),
      smallButton("Add transform", "Select the bones to constrain and make the target bone active", () => panel({ type: "constraint_add_transform" })),
    );
    this.root.append(bar, this.list);
    this.root.addEventListener("focusout", () => setTimeout(() => !this.root.contains(document.activeElement) && (this.sig = ""), 0));
  }

  update(v: ViewModel): void {
    const r = v.panels.rigging;
    const animate = v.mode === "animate";
    const sig = JSON.stringify([r.constraints, r.bones, animate]);
    if (sig === this.sig) return;
    // Do not rebuild under a slider or text field the user is using.
    if (this.root.contains(document.activeElement) && document.activeElement instanceof HTMLInputElement) return;
    if (this.list.querySelector("input[type=range]:active")) return;
    this.sig = sig;
    this.list.replaceChildren(...r.constraints.map((c) => buildCard(c, r.bones, animate)));
    if (r.constraints.length === 0) this.list.append(el("div", "empty pad", "No FABRIK or transform constraints."));
  }
}
