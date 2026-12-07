import type { LayerNodeView, TreeNode, ViewModel } from "../api";
import { el, section } from "../dom";

export interface OutlinerActions {
  select(id: string, shift: boolean): void;
  addBone(): void;
}

export class Outliner {
  private readonly bonesBody: HTMLElement;
  private readonly layersBody: HTMLElement;
  private readonly addBtn = el("button", "btn wide", "+ Add Bone");
  private readonly collapsed = new Set<string>();

  constructor(root: HTMLElement, private readonly actions: OutlinerActions) {
    const bones = section("Bones");
    const layers = section("Layers");
    this.bonesBody = bones.body;
    this.layersBody = layers.body;
    this.addBtn.addEventListener("click", () => actions.addBone());
    root.append(bones.root, layers.root);
    const pad = el("div", "pad");
    pad.append(this.addBtn);
    root.append(pad);
  }

  update(v: ViewModel): void {
    this.addBtn.disabled = v.modal !== null;
    this.bonesBody.replaceChildren();
    if (v.outliner.bones) this.bonesBody.append(this.boneRow(v.outliner.bones, 0));
    else this.bonesBody.append(el("div", "empty", "No bones"));
    this.layersBody.replaceChildren();
    if (v.outliner.layers.length === 0) this.layersBody.append(el("div", "empty", "No layers"));
    for (const n of v.outliner.layers) this.layersBody.append(this.layerRow(n, 0, "L"));
  }

  private row(depth: number, hasKids: boolean, key: string, label: string, cls = ""): HTMLElement {
    const r = el("div", `row ${cls}`);
    r.style.paddingLeft = `${6 + depth * 14}px`;
    const arrow = el("span", "arrow", hasKids ? (this.collapsed.has(key) ? "▸" : "▾") : "");
    r.append(arrow, el("span", "lbl", label));
    if (hasKids) {
      arrow.classList.add("clickable");
      arrow.addEventListener("click", (e) => {
        e.stopPropagation();
        if (!this.collapsed.delete(key)) this.collapsed.add(key);
        this.toggleKids(r, key);
        arrow.textContent = this.collapsed.has(key) ? "▸" : "▾";
      });
    }
    return r;
  }

  private toggleKids(row: HTMLElement, key: string): void {
    const kids = row.nextElementSibling as HTMLElement | null;
    if (kids?.classList.contains("kids")) kids.hidden = this.collapsed.has(key);
  }

  private boneRow(n: TreeNode, depth: number): DocumentFragment {
    const f = document.createDocumentFragment();
    const key = `B${n.id}`;
    const r = this.row(depth, n.children.length > 0, key, n.name, n.active ? "active" : n.selected ? "selected" : "");
    r.addEventListener("click", (e) => this.actions.select(n.id, e.shiftKey));
    f.append(r);
    if (n.children.length) {
      const kids = el("div", "kids");
      kids.hidden = this.collapsed.has(key);
      for (const c of n.children) kids.append(this.boneRow(c, depth + 1));
      f.append(kids);
    }
    return f;
  }

  private layerRow(n: LayerNodeView, depth: number, path: string): DocumentFragment {
    const f = document.createDocumentFragment();
    if (n.kind === "group") {
      const key = `${path}/${n.name}`;
      const r = this.row(depth, n.children.length > 0, key, n.name, "group");
      f.append(r);
      const kids = el("div", "kids");
      kids.hidden = this.collapsed.has(key);
      n.children.forEach((c, i) => kids.append(this.layerRow(c, depth + 1, `${key}.${i}`)));
      f.append(kids);
    } else {
      const r = this.row(depth, false, "", n.name, n.selected ? "selected" : "");
      r.append(el("span", "sub", n.boneName));
      r.addEventListener("click", (e) => this.actions.select(n.boneId, e.shiftKey));
      f.append(r);
    }
    return f;
  }
}
