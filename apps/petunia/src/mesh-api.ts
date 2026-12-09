// Mesh tools: wire types of the ViewModel's `mesh` part and the Tauri commands behind the mesh panel.
import { call, type ViewModel } from "./api";

export type MeshMode = "off" | "edit" | "weights";
export type BrushMode = "add" | "subtract" | "replace" | "smooth";
export type Falloff = "hard" | "linear" | "smooth";

/** One textured mesh, skinned in Rust. `positions` are world x, y pairs; `uvs` span the whole image. */
export interface MeshGeom {
  slot: string;
  image: string;
  positions: number[];
  uvs: number[];
  indices: number[];
  opacity: number;
  color: [number, number, number];
  blend: "normal" | "additive" | "multiply" | "screen";
  /** Draws between sprite `order - 1` and `order`. */
  order: number;
}
export interface MeshOverlay {
  positions: number[];
  indices: number[];
  hull: number;
  selected: number[];
  /** Weight of the active bone per vertex (weight paint mode). */
  heat: number[] | null;
}
export interface HitboxView {
  id: string;
  slot: string;
  name: string;
  points: number[];
  active: boolean;
  selected: number[];
}
export interface HitboxItem {
  id: string;
  name: string;
  active: boolean;
}
export interface MeshTargetView {
  slot: string;
  name: string;
  kind: "sprite" | "cel" | "mesh" | "hitbox" | "none";
  vertices: number;
  triangles: number;
  hull: number;
  weighted: number;
  boundBones: number;
}
export interface BrushSettings {
  size: number;
  strength: number;
  weight: number;
  falloff: Falloff;
  mode: BrushMode;
}
export interface MeshUiView {
  mode: MeshMode;
  target: MeshTargetView | null;
  generate: { detail: number; density: number };
  brush: BrushSettings;
  locked: string[];
  autoSelectedVertices: boolean;
  autoSelectedBones: boolean;
  showHitboxes: boolean;
  hitboxes: HitboxItem[];
  drawing: number | null;
  selectedCount: number;
  heatBone: string | null;
  busy: boolean;
  boxSelect: [number, number, number, number] | null;
  cursor: [number, number, number] | null;
  drawPoints: number[];
}
export interface MeshViewModel {
  meshes: MeshGeom[];
  overlay: MeshOverlay | null;
  hitboxes: HitboxView[];
  ui: MeshUiView;
}

export const meshApi = {
  setMode: (mode: MeshMode) => call<ViewModel>("mesh_set_mode", { mode }),
  convert: () => call<ViewModel>("mesh_convert"),
  setGenerate: (detail: number, density: number) => call<ViewModel>("mesh_set_generate", { detail, density }),
  retriangulate: () => call<ViewModel>("mesh_retriangulate"),
  deleteVertices: () => call<ViewModel>("mesh_delete_vertices"),
  select: (what: "all" | "none" | "invert") => call<ViewModel>("mesh_select", { what }),
  bind: () => call<ViewModel>("mesh_bind"),
  autoWeights: (selectedVertices: boolean, selectedBones: boolean) =>
    call<ViewModel>("mesh_auto_weights", { selectedVertices, selectedBones }),
  setAutoOptions: (selectedVertices: boolean, selectedBones: boolean) =>
    call<ViewModel>("mesh_set_auto_options", { selectedVertices, selectedBones }),
  resetWeights: () => call<ViewModel>("mesh_reset_weights"),
  setBrush: (b: BrushSettings) =>
    call<ViewModel>("mesh_set_brush", { size: b.size, strength: b.strength, weight: b.weight, falloff: b.falloff, mode: b.mode }),
  toggleLock: (bone: string) => call<ViewModel>("mesh_toggle_lock", { bone }),
  hitboxStart: () => call<ViewModel>("mesh_hitbox_start"),
  hitboxFinish: () => call<ViewModel>("mesh_hitbox_finish"),
  hitboxCancel: () => call<ViewModel>("mesh_hitbox_cancel"),
  hitboxSelect: (id: string | null) => call<ViewModel>("mesh_hitbox_select", { id }),
  hitboxDelete: (id: string) => call<ViewModel>("mesh_hitbox_delete", { id }),
  showHitboxes: (on: boolean) => call<ViewModel>("mesh_show_hitboxes", { on }),
};
