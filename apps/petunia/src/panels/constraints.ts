// The Bone constraints tab: two-bone IK constraints with mix and bend direction.
import type { ConstraintView, ViewModel } from "../api";
import { button, el } from "../dom";
import { AdvConstraints } from "./advconstraints";

export interface IkActions {
  /** Open / close one undo step around a slider drag. */
  editBegin(field: string): void;
  editEnd(field: string): void;
  setIk(id: string, field: "mix" | "bend", value: number): void;
  removeIk(id: string): void;
  addIk(): void;
  bakeIk(): void;
}

interface Row {
  mix: HTMLInputElement;
  mixOut: HTMLElement;
  bend: HTMLButtonElement;
  title: HTMLElement;
  box: HTMLElement;
}

export class ConstraintsPanel {
  readonly root = el("div", "constraints");
  private readonly list = el("div");
  private readonly empty = el("div", "empty pad", "No constraints. Select two chained bones and a target bone, then add an IK constraint.");
  private readonly bake = button("sbtn wide", "Bake IK to keys", {
    title: "Key the IK result into the rotation tracks of the chain over the whole clip (Animate mode)",
  });
  private readonly rows = new Map<string, Row>();
  private readonly adv = new AdvConstraints();
  private sig = "";
  private dragging = false;

  constructor(private readonly a: IkActions) {
    const add = button("sbtn wide", "Add IK from selection", { title: "Shift+I in the viewport" });
    add.addEventListener("click", () => this.a.addIk());
    this.bake.addEventListener("click", () => this.a.bakeIk());
    const bar = el("div", "ik-bar");
    bar.append(add, this.bake);
    this.root.append(bar, this.empty, this.list, this.adv.root);
  }

  update(v: ViewModel): void {
    this.adv.update(v);
    this.bake.disabled = v.mode !== "animate" || v.constraints.length === 0;
    this.empty.hidden = v.constraints.length > 0 || v.panels.rigging.constraints.length > 0;
    const sig = JSON.stringify(v.constraints.map((c) => [c.id, c.name, c.parent, c.child, c.target]));
    if (sig !== this.sig && !this.dragging) {
      this.sig = sig;
      this.build(v.constraints);
    }
    for (const c of v.constraints) {
      const r = this.rows.get(c.id);
      if (!r) continue;
      if (!this.dragging) r.mix.value = String(c.mix);
      r.mixOut.textContent = c.mix.toFixed(2);
      r.bend.textContent = c.bendPositive ? "Positive" : "Negative";
      r.box.classList.toggle("involved", c.involvesSelected);
    }
  }

  private build(cs: ConstraintView[]): void {
    this.list.replaceChildren();
    this.rows.clear();
    for (const c of cs) {
      const box = el("div", "ik-card");
      const title = el("div", "ik-title");
      const rm = button("sbtn", "×", { title: "Remove constraint" });
      rm.addEventListener("click", () => this.a.removeIk(c.id));
      title.append(el("span", "grow strong", c.name), el("span", "dim small", "Two-bone IK"), rm);
      const chain = el("div", "ik-line dim", `${c.parent} → ${c.child}   target: ${c.target}`);

      const mix = el("input", "ik-mix");
      mix.type = "range";
      mix.min = "0";
      mix.max = "1";
      mix.step = "0.01";
      const mixOut = el("span", "mono ik-out");
      mix.addEventListener("pointerdown", () => {
        this.dragging = true;
        this.a.editBegin("ik_mix");
      });
      mix.addEventListener("input", () => this.a.setIk(c.id, "mix", Number(mix.value)));
      const end = () => {
        if (!this.dragging) return;
        this.dragging = false;
        this.a.editEnd("ik_mix");
      };
      mix.addEventListener("pointerup", end);
      mix.addEventListener("pointercancel", end);
      mix.addEventListener("change", end);
      const mixRow = el("div", "ik-line");
      mixRow.append(el("span", "flabel", "Mix"), mix, mixOut);

      const bend = button("sbtn wide", "");
      bend.title = "Bend direction of the joint";
      bend.addEventListener("click", () => this.a.setIk(c.id, "bend", bend.textContent === "Positive" ? 0 : 1));
      const bendRow = el("div", "ik-line");
      bendRow.append(el("span", "flabel", "Bend"), bend);

      box.append(title, chain, mixRow, bendRow);
      this.list.append(box);
      this.rows.set(c.id, { mix, mixOut, bend, title, box });
    }
  }
}
