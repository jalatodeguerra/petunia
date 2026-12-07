import { INHERIT_NAMES, type BoneField, type InheritName, type PropertiesView, type ViewModel } from "../api";
import { el, section } from "../dom";

export interface PropertiesActions {
  editBegin(field: string): void;
  editEnd(field: string): void;
  set(bone: string, field: BoneField, value: number | string): void;
}

const DRAG_THRESHOLD = 3;

export function formatNumber(v: number): string {
  if (!Number.isFinite(v)) return "0";
  const s = v.toFixed(3);
  return s.includes(".") ? s.replace(/0+$/, "").replace(/\.$/, "") : s;
}

/** Blender-style number field: drag to scrub, click to type. */
class NumberField {
  readonly root = el("div", "field");
  private readonly label = el("span", "flabel");
  private readonly display = el("div", "fvalue");
  private readonly input = el("input", "finput");
  private value = 0;
  private enabled = true;
  private busy = false; // dragging or typing: ignore external updates

  constructor(
    label: string,
    private readonly field: BoneField,
    private readonly speed: number,
    private readonly bone: () => string | null,
    private readonly a: PropertiesActions,
  ) {
    this.label.textContent = label;
    this.input.type = "text";
    this.input.hidden = true;
    this.input.spellcheck = false;
    this.root.append(this.label, this.display, this.input);
    this.display.addEventListener("pointerdown", (e) => this.down(e));
    this.input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") this.input.blur();
      else if (e.key === "Escape") {
        this.input.value = "";
        this.input.dataset.cancel = "1";
        this.input.blur();
      }
    });
    this.input.addEventListener("focus", () => {
      this.busy = true;
      this.a.editBegin(this.field);
    });
    this.input.addEventListener("blur", () => this.finishText());
  }

  setValue(v: number, enabled: boolean): void {
    this.enabled = enabled;
    this.root.classList.toggle("disabled", !enabled);
    if (this.busy) return;
    this.value = v;
    this.display.textContent = formatNumber(v);
  }

  private down(e: PointerEvent): void {
    if (e.button !== 0 || !this.enabled || this.busy) return;
    const id = this.bone();
    if (!id) return;
    e.preventDefault();
    this.display.setPointerCapture(e.pointerId);
    const x0 = e.clientX;
    const v0 = this.value;
    let dragging = false;
    const move = (m: PointerEvent) => {
      const dx = m.clientX - x0;
      if (!dragging) {
        if (Math.abs(dx) < DRAG_THRESHOLD) return;
        dragging = true;
        this.busy = true;
        this.root.classList.add("dragging");
        this.a.editBegin(this.field);
      }
      const prec = m.shiftKey ? 0.1 : 1;
      this.value = v0 + dx * this.speed * prec;
      this.display.textContent = formatNumber(this.value);
      this.a.set(id, this.field, this.value);
    };
    const up = () => {
      this.display.removeEventListener("pointermove", move);
      this.display.removeEventListener("pointerup", up);
      this.display.removeEventListener("pointercancel", up);
      if (dragging) {
        this.root.classList.remove("dragging");
        this.busy = false;
        this.a.editEnd(this.field);
      } else {
        this.startText();
      }
    };
    this.display.addEventListener("pointermove", move);
    this.display.addEventListener("pointerup", up);
    this.display.addEventListener("pointercancel", up);
  }

  private startText(): void {
    this.input.value = formatNumber(this.value);
    this.display.hidden = true;
    this.input.hidden = false;
    this.input.focus();
    this.input.select();
  }

  private finishText(): void {
    const cancelled = this.input.dataset.cancel === "1";
    delete this.input.dataset.cancel;
    const txt = this.input.value.trim().replace(",", ".");
    const n = Number(txt);
    const id = this.bone();
    if (!cancelled && txt !== "" && Number.isFinite(n) && id) {
      this.value = n;
      this.a.set(id, this.field, n);
    }
    this.input.hidden = true;
    this.display.hidden = false;
    this.busy = false;
    this.display.textContent = formatNumber(this.value);
    this.a.editEnd(this.field);
  }
}

export class Properties {
  private readonly empty = el("div", "empty pad", "No bone selected");
  private readonly content = el("div", "");
  private readonly note = el("div", "note");
  private readonly name = el("input", "text-input");
  private readonly inherit = el("select", "select-input");
  private readonly nums = new Map<BoneField, NumberField>();
  private boneId: string | null = null;
  private nameBusy = false;

  constructor(root: HTMLElement, a: PropertiesActions) {
    const bone = section("Bone");
    const xf = section("Transform");
    const row = (label: string, w: HTMLElement) => {
      const r = el("div", "prop-row");
      r.append(el("span", "plabel", label), w);
      return r;
    };
    this.name.type = "text";
    this.name.spellcheck = false;
    this.name.addEventListener("focus", () => {
      this.nameBusy = true;
      a.editBegin("name");
    });
    this.name.addEventListener("input", () => {
      if (this.boneId) a.set(this.boneId, "name", this.name.value);
    });
    this.name.addEventListener("blur", () => {
      this.nameBusy = false;
      a.editEnd("name");
    });
    this.name.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === "Escape") this.name.blur();
    });
    for (const n of INHERIT_NAMES) {
      const o = el("option", "", n.replaceAll("_", " "));
      o.value = n;
      this.inherit.append(o);
    }
    this.inherit.addEventListener("change", () => {
      if (!this.boneId) return;
      a.editBegin("inherit");
      a.set(this.boneId, "inherit", this.inherit.value as InheritName);
      a.editEnd("inherit");
    });
    const num = (label: string, f: BoneField, speed: number) => {
      const nf = new NumberField(label, f, speed, () => this.boneId, a);
      this.nums.set(f, nf);
      return nf.root;
    };
    bone.body.append(row("Name", this.name), num("Length", "length", 0.5), row("Inherit", this.inherit));
    xf.body.append(
      num("X", "x", 0.5),
      num("Y", "y", 0.5),
      num("Rotation °", "rotation", 0.5),
      num("Scale X", "scale_x", 0.01),
      num("Scale Y", "scale_y", 0.01),
      num("Shear X °", "shear_x", 0.5),
      num("Shear Y °", "shear_y", 0.5),
    );
    this.content.append(this.note, bone.root, xf.root);
    root.append(this.empty, this.content);
  }

  update(v: ViewModel): void {
    const p: PropertiesView | null = v.properties;
    this.empty.hidden = p !== null;
    this.content.hidden = p === null;
    if (!p) {
      this.boneId = null;
      return;
    }
    this.boneId = p.boneId;
    this.note.hidden = p.selectedCount <= 1;
    this.note.textContent = `${p.selectedCount} bones selected (showing the active one)`;
    const en = p.editable;
    if (!this.nameBusy) this.name.value = p.name;
    this.name.disabled = !en;
    this.inherit.disabled = !en;
    this.inherit.value = p.inherit;
    const set = (f: BoneField, val: number) => this.nums.get(f)?.setValue(val, en);
    set("length", p.length);
    set("x", p.x);
    set("y", p.y);
    set("rotation", p.rotationDeg);
    set("scale_x", p.scaleX);
    set("scale_y", p.scaleY);
    set("shear_x", p.shearXDeg);
    set("shear_y", p.shearYDeg);
  }
}
