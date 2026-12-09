import type { LayerNodeView, TreeNode, ViewModel } from "../api";
import { Memo, el } from "../dom";
import { icon, type IconName } from "../icons";
import { filterTree } from "../logic";
import { CollectionsSection } from "./collections";

export interface OutlinerActions {
  select(id: string, shift: boolean): void;
}

type RowType = "project" | "skeleton" | "bone" | "folder" | "slot";
interface Row {
  key: string;
  depth: number;
  label: string;
  tag?: string;
  type: RowType;
  kids: boolean;
  selected: boolean;
  active: boolean;
  boneId?: string;
}

const TYPE_ICON: Record<RowType, IconName> = {
  project: "project",
  skeleton: "skeleton",
  bone: "bone",
  folder: "folder",
  slot: "image",
};

/** Flatten the project into visible rows (pure; exported for tests). */
export function outlinerRows(v: ViewModel, query: string, collapsed: ReadonlySet<string>): Row[] {
  const rows: Row[] = [];
  const q = query.trim() !== "";
  const open = (k: string) => q || !collapsed.has(k);
  const tree = filterTree(v.outliner.bones, query);
  if (q && !tree) return rows;
  rows.push({ key: "project", depth: 0, label: v.projectName, type: "project", kids: true, selected: false, active: false });
  if (!open("project")) return rows;
  rows.push({
    key: "skeleton",
    depth: 1,
    label: v.skeletonName || "skeleton",
    tag: "skeleton",
    type: "skeleton",
    kids: tree !== null,
    selected: false,
    active: false,
  });
  const walk = (n: TreeNode, d: number) => {
    rows.push({
      key: `b${n.id}`,
      depth: d,
      label: n.name,
      type: "bone",
      kids: n.children.length > 0,
      selected: n.selected,
      active: n.active,
      boneId: n.id,
    });
    if (open(`b${n.id}`)) for (const c of n.children) walk(c, d + 1);
  };
  if (tree && open("skeleton")) walk(tree, 2);
  if (!q) {
    rows.push({
      key: "slots",
      depth: 1,
      label: "Slots",
      tag: String(v.slotCount),
      type: "folder",
      kids: v.outliner.layers.length > 0,
      selected: false,
      active: false,
    });
    if (collapsed.has("slots")) return rows;
    const lay = (nodes: LayerNodeView[], d: number, path: string) => {
      nodes.forEach((n, i) => {
        const key = `${path}/${i}`;
        if (n.kind === "group") {
          rows.push({ key, depth: d, label: n.name, type: "folder", kids: n.children.length > 0, selected: false, active: false });
          if (!collapsed.has(key)) lay(n.children, d + 1, key);
        } else {
          rows.push({
            key,
            depth: d,
            label: n.name,
            tag: n.blendMode === "Normal" ? undefined : n.blendMode,
            type: "slot",
            kids: false,
            selected: n.selected,
            active: false,
            boneId: n.boneId,
          });
        }
      });
    };
    lay(v.outliner.layers, 2, "L");
  }
  return rows;
}

export class Outliner {
  private readonly list = el("div", "ol-list");
  private readonly search = el("input", "ol-search-in");
  private readonly collections = new CollectionsSection();
  // Slots start collapsed like the mockup.
  private readonly collapsed = new Set<string>(["slots"]);
  private readonly memo = new Memo();
  private view: ViewModel | null = null;

  constructor(root: HTMLElement, private readonly actions: OutlinerActions) {
    const head = el("div", "pane-head");
    const kind = el("span", "chip");
    kind.append(icon("folder", 14), icon("chevronDown", 10));
    kind.title = "Outliner display mode (P1)";
    const box = el("label", "searchbox");
    box.append(icon("search", 12));
    this.search.type = "text";
    this.search.placeholder = "Search";
    this.search.spellcheck = false;
    this.search.setAttribute("aria-label", "Filter bones by name");
    box.append(this.search);
    const filter = el("span", "chip");
    filter.title = "Outliner filters (P1)";
    filter.append(icon("filter", 13));
    head.append(kind, box, filter);
    this.list.classList.add("scroll");
    root.append(head, this.list, this.collections.root);
    this.search.addEventListener("input", () => this.render());
  }

  update(v: ViewModel): void {
    this.view = v;
    this.collections.update(v);
    this.render();
  }

  private render(): void {
    const v = this.view;
    if (!v) return;
    const q = this.search.value;
    const rows = outlinerRows(v, q, this.collapsed);
    const sig = JSON.stringify([rows, q]);
    if (!this.memo.changed(sig)) return;
    this.list.replaceChildren();
    if (rows.length === 0) {
      this.list.append(el("div", "empty", `No bones match "${q.trim()}"`));
      return;
    }
    rows.forEach((r, i) => this.list.append(this.rowEl(r, i)));
  }

  private rowEl(r: Row, i: number): HTMLElement {
    const sel = r.active ? " active" : r.selected ? " selected" : "";
    const row = el("div", `ol-row t-${r.type}${i % 2 ? " odd" : ""}${sel}`);
    for (let d = 0; d < r.depth; d++) row.append(el("span", "guide"));
    const expanded = this.search.value.trim() !== "" || !this.collapsed.has(r.key);
    const arrow = el("span", `arrow${r.kids ? "" : " none"}${expanded ? " open" : ""}`);
    arrow.append(icon("chevronRight", 11));
    row.append(arrow);
    const ic = icon(TYPE_ICON[r.type], 14, "type-ico");
    row.append(ic);
    row.append(el("span", "lbl", r.label));
    if (r.tag) row.append(el("span", "tag", r.tag));
    const eye = el("span", "vis off");
    eye.title = "Visibility arrives in P1";
    eye.append(icon("eye", 14));
    const cam = el("span", "vis off");
    cam.title = "Render visibility arrives in P1";
    cam.append(icon("camera", 14));
    row.append(el("span", "grow"), eye, cam);

    const toggle = () => {
      if (!this.collapsed.delete(r.key)) this.collapsed.add(r.key);
      this.memo.changed("");
      this.render();
    };
    if (r.kids) {
      arrow.addEventListener("click", (e) => {
        e.stopPropagation();
        toggle();
      });
    }
    row.addEventListener("click", (e) => {
      if (r.boneId) this.actions.select(r.boneId, e.shiftKey);
      else if (r.kids) toggle();
    });
    return row;
  }
}
