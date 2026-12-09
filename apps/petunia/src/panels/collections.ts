// Bone collections in the outliner: the list with a visibility eye and the assign / unassign
// buttons for the selected bones, and the M key menu (like Blender) over the viewport.
import type { ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import type { CollectionItem } from "../panel-types";
import { panel } from "./bus";
import { popup, type PopupItem } from "./popup";
import { iconButton, textInput } from "./ui";

/** The name Rust gives the next new collection ("Collection 1", "Collection 2", ...). */
export function nextCollectionName(existing: readonly string[]): string {
  let n = 1;
  while (existing.includes(`Collection ${n}`)) n++;
  return `Collection ${n}`;
}

/** Entries of the M menu: toggle membership of the selected bones, or make a new collection. */
export function collectionMenuItems(cols: readonly CollectionItem[], selected: number): PopupItem[] {
  const items: PopupItem[] = cols.map((c) => {
    const all = selected > 0 && c.selected === selected;
    return {
      label: all ? `Remove from ${c.name}` : `Move to ${c.name}`,
      hint: `${c.selected}/${selected}`,
      disabled: selected === 0,
      run: () => void panel({ type: "collection_assign", name: c.name, assign: !all }),
    };
  });
  items.push({ separator: true, label: "" });
  items.push({
    label: "New collection with selection",
    disabled: selected === 0,
    run: () => {
      const name = nextCollectionName(cols.map((c) => c.name));
      void panel({ type: "collection_add" });
      void panel({ type: "collection_assign", name, assign: true });
    },
  });
  return items;
}

/** Open the M menu at a screen position. */
export function openCollectionMenu(x: number, y: number, v: ViewModel): void {
  const r = v.panels.rigging;
  popup(x, y, "Bone collections", collectionMenuItems(r.collections, r.selectedBones));
}

export class CollectionsSection {
  readonly root = el("div", "collections");
  private sig = "";
  private editing: string | null = null;

  update(v: ViewModel): void {
    const r = v.panels.rigging;
    const sig = JSON.stringify([r.collections, r.selectedBones, this.editing]);
    if (sig === this.sig) return;
    if (this.root.contains(document.activeElement) && document.activeElement instanceof HTMLInputElement) return;
    this.sig = sig;
    const head = el("div", "col-head");
    const add = iconButton("plus", "New bone collection", () => panel({ type: "collection_add" }));
    head.append(el("span", "grow strong", "Bone collections"), el("span", "dim small", "M in the viewport"), add);
    this.root.replaceChildren(head);
    if (r.collections.length === 0) this.root.append(el("div", "dim small pad", "No collections. Add one, select bones, press M."));
    for (const c of r.collections) {
      const row = el("div", `col-row${c.selected > 0 ? " has-sel" : ""}`);
      const eye = button(`vis${c.visible ? "" : " off"}`, "", { title: c.visible ? "Hide the bones of this collection in the viewport" : "Show the bones of this collection" });
      eye.append(icon("eye", 13));
      eye.addEventListener("click", () => void panel({ type: "collection_visible", name: c.name, visible: !c.visible }));
      row.append(eye);
      if (this.editing === c.name) {
        const inp = textInput("pname-in grow", (v2) => {
          this.editing = null;
          void panel({ type: "collection_rename", name: c.name, new_name: v2 });
        });
        inp.value = c.name;
        inp.defaultValue = c.name;
        inp.addEventListener("blur", () => {
          this.editing = null;
          this.sig = "";
        });
        row.append(inp);
        queueMicrotask(() => {
          inp.focus();
          inp.select();
        });
      } else {
        const name = el("span", "grow lbl", c.name);
        name.title = "Click to select the bones, double-click to rename";
        name.addEventListener("click", () => void panel({ type: "collection_select", name: c.name }));
        name.addEventListener("dblclick", () => {
          this.editing = c.name;
          this.sig = "";
          this.update(v);
        });
        row.append(name);
      }
      row.append(el("span", "dim small", `${c.bones}`));
      const sel = r.selectedBones;
      const assigned = sel > 0 && c.selected === sel;
      const as = button("sbtn", assigned ? "−" : "+", { title: assigned ? "Remove the selected bones from this collection" : "Assign the selected bones to this collection", disabled: sel === 0 });
      as.addEventListener("click", () => void panel({ type: "collection_assign", name: c.name, assign: !assigned }));
      row.append(as, iconButton("trash", "Remove collection (bones stay)", () => panel({ type: "collection_remove", name: c.name })));
      this.root.append(row);
    }
  }
}
