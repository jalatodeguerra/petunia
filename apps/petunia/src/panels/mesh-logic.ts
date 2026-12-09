// Pure logic of the mesh panel (no DOM): which sections apply and their texts. Unit-tested in mesh-logic.test.ts.
import type { MeshUiView } from "../mesh-api";
import type { Mode } from "../logic";

export interface PanelPlan {
  /** The panel is shown at all. */
  visible: boolean;
  /** "Convert to mesh" and its sliders. */
  convert: boolean;
  /** Mesh info and the edit / weights switch. */
  mesh: boolean;
  /** Vertex tools (re-triangulate, delete, select). */
  edit: boolean;
  /** Bind, auto weights, reset. */
  bind: boolean;
  /** Brush settings and bone locks. */
  paint: boolean;
  /** Hitbox list and drawing. */
  hitboxes: boolean;
  title: string;
  hint: string;
}

const KIND_LABEL: Record<string, string> = { sprite: "sprite", cel: "cel layer", mesh: "mesh", hitbox: "hitbox", none: "no image" };

export function panelPlan(ui: MeshUiView, mode: Mode): PanelPlan {
  const t = ui.target;
  const hidden: PanelPlan = { visible: false, convert: false, mesh: false, edit: false, bind: false, paint: false, hitboxes: false, title: "Mesh", hint: "" };
  if (mode === "paint") return hidden;
  if (!t) {
    return { ...hidden, visible: true, title: "Mesh", hint: "Select a layer in the Layers list to make a mesh or a hitbox." };
  }
  const isMesh = t.kind === "mesh";
  const animate = mode === "animate";
  const title = `${t.name} · ${KIND_LABEL[t.kind] ?? t.kind}`;
  let hint = "";
  if (ui.drawing !== null) hint = `Click to place points (${ui.drawing} so far). Enter or the first point closes, Esc cancels.`;
  else if (mode === "weights") hint = isMesh ? "Drag on the mesh to paint the active bone. Pick the bone in the Bones list." : "Convert this layer to a mesh to paint weights.";
  else if (ui.mode === "edit" && animate) hint = "Moving vertices keys a Deform track at the playhead. I keys, Alt+I removes the key.";
  else if (ui.mode === "edit") hint = "Click or drag-select vertices. G R S move them, X deletes, Ctrl+click adds, T re-triangulates.";
  return {
    visible: true,
    convert: !animate && (t.kind === "sprite" || t.kind === "cel"),
    mesh: isMesh,
    edit: isMesh && ui.mode === "edit",
    bind: isMesh && !animate,
    paint: isMesh && mode === "weights",
    hitboxes: mode !== "weights",
    title,
    hint,
  };
}

/** "24 vertices, 31 triangles, 12 weighted, 3 bones" */
export function meshSummary(t: NonNullable<MeshUiView["target"]>): string {
  const parts = [`${t.vertices} vertices`, `${t.triangles} triangles`];
  if (t.weighted > 0) parts.push(`${t.weighted} weighted`);
  if (t.boundBones > 0) parts.push(`${t.boundBones} ${t.boundBones === 1 ? "bone" : "bones"} bound`);
  return parts.join(", ");
}

/** Percent text of a 0..1 slider. */
export function pct(v: number): string {
  return `${Math.round(Math.min(1, Math.max(0, v)) * 100)}%`;
}

/** Bone names for locked IDs, in the order given; unknown IDs are dropped. */
export function lockedNames(ids: readonly string[], bones: readonly { id: string; name: string }[]): { id: string; name: string }[] {
  const by = new Map(bones.map((b) => [b.id, b.name] as const));
  return ids.flatMap((id) => (by.has(id) ? [{ id, name: by.get(id)! }] : []));
}
