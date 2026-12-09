import { INHERIT_NAMES, type BoneField, type InheritName, type KeyState, type ProjectKind, type PropertiesView, type ViewModel } from "../api";
import { ConstraintsPanel, type IkActions } from "./constraints";
import { EventsPanel } from "./events";
import { MixPanel } from "./mix";
import { SkinsPanel } from "./skins";
import { button, el } from "../dom";
import { icon, type IconName } from "../icons";
import { PROJECT_LABEL, formatField, formatNumber, type FieldKind } from "../logic";

export interface PropertiesActions {
  editBegin(field: string): void;
  editEnd(field: string): void;
  set(bone: string, field: BoneField, value: number | string): void;
  setProjectName(name: string): void;
  setProjectType(kind: ProjectKind): void;
  setPixelMode(on: boolean): void;
  ik: IkActions;
}

const DRAG_THRESHOLD = 3;

export type TabId = "tool" | "project" | "skeleton" | "bone" | "constraint" | "image" | "physics" | "paint";
const TABS: Array<{ id: TabId; icon: IconName; title: string; phase?: string } | "gap"> = [
  { id: "tool", icon: "tool", title: "Active tool", phase: "P1" },
  { id: "project", icon: "project", title: "Project" },
  "gap",
  { id: "skeleton", icon: "skeleton", title: "Skeleton: events, masks and mix tracks" },
  { id: "bone", icon: "bone", title: "Bone" },
  { id: "constraint", icon: "constraint", title: "Bone constraints" },
  { id: "image", icon: "image", title: "Skins and attachments" },
  "gap",
  { id: "physics", icon: "physics", title: "Physics", phase: "P3" },
  { id: "paint", icon: "paint", title: "Paint" },
];

/** Blender-style number field: drag to scrub, click to type. One undo step per drag (edit_begin / edit_end). */
class NumberField {
  readonly root = el("div", "frow");
  private readonly display = el("div", "fvalue");
  private readonly input = el("input", "finput");
  private value = 0;
  private enabled = true;
  private busy = false; // dragging or typing: ignore external updates
  private key: HTMLElement | null = null;

  constructor(
    label: string,
    private readonly field: BoneField,
    private readonly speed: number,
    private readonly kind: FieldKind,
    private readonly bone: () => string | null,
    private readonly a: PropertiesActions,
    opts: { lock: boolean; gap?: boolean } = { lock: true },
  ) {
    if (opts.gap) this.root.classList.add("gap");
    this.input.type = "text";
    this.input.hidden = true;
    this.input.spellcheck = false;
    const lock = button("lock", "", { disabled: true, title: "Channel locks arrive in P1" });
    lock.append(icon("lock", 13));
    const key = el("span", "keydot");
    key.title = "Keyframe state (Animate mode)";
    this.key = key;
    this.root.append(el("span", "flabel", label), this.display, this.input);
    if (opts.lock) this.root.append(lock, key);
    else this.root.append(el("span"), el("span"));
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

  /** Animate mode: whether this channel is keyed at the playhead, animated, pending or untouched. */
  setKey(state: KeyState): void {
    if (!this.key) return;
    this.key.className = `keydot ${state}`;
    this.key.title =
      state === "keyed" ? "Keyed at this frame" : state === "animated" ? "Animated (no key at this frame)" : state === "pending" ? "Changed, not keyed yet (I to key)" : "Not animated";
  }

  setValue(v: number, enabled: boolean): void {
    this.enabled = enabled;
    this.root.classList.toggle("disabled", !enabled);
    if (this.busy) return;
    this.value = v;
    this.display.textContent = formatField(this.kind, v);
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
      this.display.textContent = formatField(this.kind, this.value);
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
    this.display.textContent = formatField(this.kind, this.value);
    this.a.editEnd(this.field);
  }
}

/** Collapsible card like the mockup's "Transform" panel. */
/** Remembered open/closed state of the Properties cards, by title (UI state only). */
const CARDS = "petunia.cards.v1";
function cardOpen(title: string, fallback: boolean): boolean {
  try {
    const v = (JSON.parse(localStorage.getItem(CARDS) ?? "{}") as Record<string, unknown>)[title];
    return typeof v === "boolean" ? v : fallback;
  } catch {
    return fallback;
  }
}
function rememberCard(title: string, open: boolean): void {
  try {
    const all = JSON.parse(localStorage.getItem(CARDS) ?? "{}") as Record<string, unknown>;
    localStorage.setItem(CARDS, JSON.stringify({ ...all, [title]: open }));
  } catch {
    /* storage unavailable */
  }
}

function card(title: string, defaultOpen = true): { root: HTMLElement; body: HTMLElement } {
  const open = cardOpen(title, defaultOpen);
  const root = el("div", "card");
  const head = button("card-head", "");
  const arrow = el("span", `arrow${open ? " open" : ""}`);
  arrow.append(icon("chevronRight", 12));
  const grip = el("span", "grip");
  grip.append(icon("grip", 14));
  head.append(arrow, el("span", "grow lbl", title), grip);
  const body = el("div", "card-body");
  body.hidden = !open;
  head.addEventListener("click", () => {
    body.hidden = !body.hidden;
    arrow.classList.toggle("open", !body.hidden);
    rememberCard(title, !body.hidden);
  });
  root.append(head, body);
  return { root, body };
}

function titleRow(ic: IconName, text: string, pin = false): { root: HTMLElement; text: HTMLElement } {
  const r = el("div", "ptitle");
  const t = el("span", "grow", text);
  r.append(icon(ic, 15), t);
  if (pin) {
    const p = el("span", "pin");
    p.title = "Pinning arrives in P1";
    p.append(icon("pin", 14));
    r.append(p);
  }
  return { root: r, text: t };
}

export class Properties {
  private readonly strip = el("div", "ptabs");
  private readonly tabBtns = new Map<TabId, HTMLButtonElement>();
  private readonly typeChip = el("span", "chip");
  private readonly content = el("div", "pcontent scroll");
  private tab: TabId = "bone";
  private view: ViewModel | null = null;

  // bone tab
  private readonly boneRoot = el("div");
  private readonly boneEmpty = el("div", "empty pad", "No bone selected");
  private readonly boneBody = el("div");
  private readonly boneTitle: { root: HTMLElement; text: HTMLElement };
  private readonly note = el("div", "note");
  private readonly relNote = el("div", "note", "Animate: offsets from the setup pose (scale is a factor)");
  private readonly constraints: ConstraintsPanel;
  private readonly skins = new SkinsPanel();
  private readonly events = new EventsPanel();
  private readonly mix = new MixPanel();
  private readonly skeletonRoot = el("div");
  private readonly name = el("input", "pname-in");
  private readonly inherit = el("select", "select-input");
  private readonly nums = new Map<BoneField, NumberField>();
  private boneId: string | null = null;
  private nameBusy = false;

  // project tab
  private readonly projectRoot = el("div");
  private readonly projectTitle: { root: HTMLElement; text: HTMLElement };
  private readonly projName = el("input", "pname-in");
  private readonly pixel = el("input");
  private readonly typeSeg = el("div", "seg seg-sm");
  private readonly typeBtns = new Map<ProjectKind, HTMLButtonElement>();
  private readonly fps = el("div", "fvalue ro");
  private projBusy = false;

  constructor(root: HTMLElement, private readonly a: PropertiesActions) {
    const head = el("div", "pane-head");
    this.typeChip.append(icon("bone", 14), icon("chevronDown", 10));
    this.typeChip.title = "Properties editor";
    const search = el("div", "searchbox center off");
    search.title = "Property search arrives in P1";
    search.append(icon("search", 12), el("span", "", "Search"));
    head.append(this.typeChip, search);

    const body = el("div", "pbody");
    for (const t of TABS) {
      if (t === "gap") {
        this.strip.append(el("span", "pgap"));
        continue;
      }
      const b = button("ptab", "", { title: t.phase ? `${t.title} (${t.phase})` : t.title });
      b.setAttribute("aria-label", t.title);
      b.append(icon(t.icon, 15));
      b.addEventListener("click", () => this.setTab(t.id));
      this.tabBtns.set(t.id, b);
      this.strip.append(b);
    }
    body.append(this.strip, this.content);
    root.append(head, body);

    this.constraints = new ConstraintsPanel(this.a.ik);
    this.boneTitle = titleRow("bone", "", true);
    this.projectTitle = titleRow("project", "");
    this.buildBone();
    this.buildProject();
    this.skeletonRoot.append(this.events.root, this.mix.root);
    this.setTab("bone");
  }

  /** Paint mode's colour and palette panels (panels/paint-panel.ts) fill the Paint tab. */
  paintContent: HTMLElement | null = null;

  /** Paint mode jumps to the Paint tab (like the mockup); leaving it returns to Bone. */
  setMode(mode: string): void {
    if (mode === "paint") this.setTab("paint");
    else if (this.tab === "paint") this.setTab("bone");
  }

  private setTab(t: TabId): void {
    this.tab = t;
    for (const [id, b] of this.tabBtns) b.classList.toggle("on", id === t);
    const def = TABS.find((x) => x !== "gap" && x.id === t);
    if (def && def !== "gap") {
      const ic = this.typeChip.firstElementChild;
      if (ic) ic.replaceWith(icon(def.icon, 14));
    }
    this.content.replaceChildren();
    if (t === "bone") this.content.append(this.boneRoot);
    else if (t === "project") this.content.append(this.projectRoot);
    else if (t === "constraint") this.content.append(this.constraints.root);
    else if (t === "skeleton") this.content.append(this.skeletonRoot);
    else if (t === "image") this.content.append(this.skins.root);
    else if (t === "paint" && this.paintContent) this.content.append(this.paintContent);
    else {
      const d = def && def !== "gap" ? def : undefined;
      const box = el("div", "tab-empty");
      box.append(icon(d?.icon ?? "tool", 22));
      box.append(el("div", "t", d?.title ?? ""), el("div", "dim", `${d?.title ?? "This tab"} arrives in ${d?.phase ?? "a later phase"}.`));
      this.content.append(box);
    }
    if (this.view) this.update(this.view);
  }

  private buildBone(): void {
    const nameBox = el("div", "namebox");
    nameBox.append(icon("bone", 13), this.name);
    this.name.type = "text";
    this.name.spellcheck = false;
    this.name.addEventListener("focus", () => {
      this.nameBusy = true;
      this.a.editBegin("name");
    });
    this.name.addEventListener("input", () => {
      if (this.boneId) this.a.set(this.boneId, "name", this.name.value);
    });
    this.name.addEventListener("blur", () => {
      this.nameBusy = false;
      this.a.editEnd("name");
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
      this.a.editBegin("inherit");
      this.a.set(this.boneId, "inherit", this.inherit.value as InheritName);
      this.a.editEnd("inherit");
    });
    const num = (label: string, f: BoneField, speed: number, kind: FieldKind, gap = false, lock = true) => {
      const nf = new NumberField(label, f, speed, kind, () => this.boneId, this.a, { lock, gap });
      this.nums.set(f, nf);
      return nf.root;
    };
    const xf = card("Transform");
    xf.body.append(
      num("Location X", "x", 0.5, "px"),
      num("Y", "y", 0.5, "px"),
      num("Rotation", "rotation", 0.5, "deg", true),
      num("Scale X", "scale_x", 0.01, "scale", true),
      num("Y", "scale_y", 0.01, "scale"),
      num("Shear X", "shear_x", 0.5, "deg", true),
      num("Y", "shear_y", 0.5, "deg"),
    );
    const bone = card("Bone");
    const inh = el("div", "frow");
    inh.append(el("span", "flabel", "Inherit"), this.inherit, el("span"), el("span"));
    bone.body.append(num("Length", "length", 0.5, "px", false, false), inh);
    this.boneBody.append(this.boneTitle.root, nameBox, this.note, this.relNote, xf.root, bone.root);
    this.boneRoot.append(this.boneEmpty, this.boneBody);
  }

  private buildProject(): void {
    const nameBox = el("div", "namebox");
    nameBox.append(icon("project", 13), this.projName);
    this.projName.type = "text";
    this.projName.spellcheck = false;
    this.projName.addEventListener("focus", () => {
      this.projBusy = true;
      this.a.editBegin("project_name");
    });
    this.projName.addEventListener("input", () => this.a.setProjectName(this.projName.value));
    this.projName.addEventListener("blur", () => {
      this.projBusy = false;
      this.a.editEnd("project_name");
      if (this.view) this.projName.value = this.view.projectName;
    });
    this.projName.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === "Escape") this.projName.blur();
    });
    const set = card("Project");
    this.pixel.type = "checkbox";
    this.pixel.addEventListener("change", () => this.a.setPixelMode(this.pixel.checked));
    const pixelRow = el("div", "frow");
    const lab = el("label", "check-row");
    lab.append(this.pixel, el("span", "", "Pixel mode"));
    pixelRow.append(el("span", "flabel", ""), lab, el("span"), el("span"));
    const typeRow = el("div", "frow");
    for (const k of ["2d", "3d", "mixed"] as const) {
      const b = button("seg-btn", PROJECT_LABEL[k]);
      b.addEventListener("click", () => this.a.setProjectType(k));
      this.typeBtns.set(k, b);
      this.typeSeg.append(b);
    }
    typeRow.append(el("span", "flabel", "Type"), this.typeSeg, el("span"), el("span"));
    const fpsRow = el("div", "frow");
    this.fps.title = "Frame rate is read-only for now";
    fpsRow.append(el("span", "flabel", "FPS"), this.fps, el("span"), el("span"));
    set.body.append(pixelRow, typeRow, fpsRow);
    this.projectRoot.append(this.projectTitle.root, nameBox, set.root);
  }

  update(v: ViewModel): void {
    this.view = v;
    this.projectTitle.text.textContent = v.projectName;
    if (!this.projBusy) this.projName.value = v.projectName;
    this.pixel.checked = v.pixelMode;
    this.pixel.disabled = v.modal !== null;
    for (const [k, b] of this.typeBtns) {
      b.classList.toggle("on", v.projectType === k);
      b.disabled = v.modal !== null;
    }
    this.fps.textContent = `${Number(v.fps.toFixed(2))} fps`;
    this.constraints.update(v);
    if (this.tab === "skeleton") {
      this.events.update(v);
      this.mix.update(v);
    } else if (this.tab === "image") this.skins.update(v);

    const p: PropertiesView | null = v.properties;
    this.boneEmpty.hidden = p !== null;
    this.boneBody.hidden = p === null;
    if (!p) {
      this.boneId = null;
      return;
    }
    this.boneId = p.boneId;
    this.boneTitle.text.textContent = p.name;
    this.note.hidden = p.selectedCount <= 1;
    this.note.textContent = `${p.selectedCount} bones selected (showing the active one)`;
    const en = p.editable;
    // Name, length and inherit belong to the setup pose; Animate mode only poses.
    const sEn = p.setupEditable ?? en;
    this.relNote.hidden = !p.relative;
    if (!this.nameBusy) this.name.value = p.name;
    this.name.disabled = !sEn;
    this.inherit.disabled = !sEn;
    this.inherit.value = p.inherit;
    const set = (f: BoneField, val: number) => this.nums.get(f)?.setValue(val, f === "length" ? sEn : en);
    for (const [f, nf] of this.nums) nf.setKey(p.keyState?.[f] ?? "none");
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
