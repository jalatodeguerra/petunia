import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface Mods {
  ctrl: boolean;
  shift: boolean;
  alt: boolean;
}
export type Key =
  | { char: string }
  | "enter"
  | "escape"
  | "backspace"
  | "delete"
  | "home"
  | "other";
export type MouseButton = "left" | "right" | "middle";
export type WireEvent =
  | { type: "key"; key: Key; mods: Mods }
  | { type: "text"; ch: string }
  | { type: "pointer_moved"; x: number; y: number }
  | { type: "button"; button: MouseButton; pressed: boolean; x: number; y: number; mods: Mods }
  | { type: "wheel"; amount: number; x: number; y: number }
  | { type: "pointer_gone" }
  | { type: "focus_lost" };

export type InheritName =
  | "normal"
  | "only_translation"
  | "no_rotation_or_reflection"
  | "no_scale"
  | "no_scale_or_reflection";
export const INHERIT_NAMES: readonly InheritName[] = [
  "normal",
  "only_translation",
  "no_rotation_or_reflection",
  "no_scale",
  "no_scale_or_reflection",
];

export type BoneField =
  | "name"
  | "length"
  | "inherit"
  | "x"
  | "y"
  | "rotation"
  | "scale_x"
  | "scale_y"
  | "shear_x"
  | "shear_y";

export interface CameraView {
  centerX: number;
  centerY: number;
  scale: number;
}
export interface BoneView {
  id: string;
  name: string;
  head: [number, number];
  tail: [number, number];
  selected: boolean;
  active: boolean;
}
export interface TreeNode {
  id: string;
  name: string;
  selected: boolean;
  active: boolean;
  children: TreeNode[];
}
export type LayerNodeView =
  | { kind: "layer"; name: string; boneId: string; boneName: string; blendMode: string; selected: boolean }
  | { kind: "group"; name: string; children: LayerNodeView[] };
export interface PropertiesView {
  boneId: string;
  selectedCount: number;
  editable: boolean;
  name: string;
  length: number;
  inherit: InheritName;
  x: number;
  y: number;
  rotationDeg: number;
  scaleX: number;
  scaleY: number;
  shearXDeg: number;
  shearYDeg: number;
}
export interface ModalView {
  op: "grab" | "rotate" | "scale";
  pivot: [number, number];
  cursor: [number, number];
}
export type ProjectKind = "2d" | "3d" | "mixed";
export type ModalOpName = "grab" | "rotate" | "scale";
export interface ViewModel {
  title: string;
  projectName: string;
  projectType: ProjectKind;
  fps: number;
  skeletonName: string;
  boneCount: number;
  slotCount: number;
  status: string;
  dirty: boolean;
  pixelMode: boolean;
  readOnly: string | null;
  canUndo: boolean;
  canRedo: boolean;
  camera: CameraView;
  viewSize: [number, number];
  gridStep: number;
  bones: BoneView[];
  outliner: { bones: TreeNode | null; layers: LayerNodeView[] };
  properties: PropertiesView | null;
  modal: ModalView | null;
}

export type SaveRequest = "save_as" | null;
export interface InputResult {
  view: ViewModel;
  request: SaveRequest;
}
export interface SaveResult {
  view: ViewModel;
  request: SaveRequest;
}
export interface SaveAsResult {
  view: ViewModel;
  conflict: { path: string; reason: string } | null;
}

export function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

// All commands go through one chain so they reach Rust (and resolve) in call order.
let chain: Promise<unknown> = Promise.resolve();
function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const p = chain.then(() => invoke<T>(cmd, args));
  chain = p.catch(() => undefined);
  return p;
}

export const api = {
  getView: () => call<ViewModel>("get_view"),
  resize: (width: number, height: number) => call<ViewModel>("resize", { width, height }),
  input: (events: WireEvent[], textFocus: boolean, pointerInViewport: boolean) =>
    call<InputResult>("input", { events, textFocus, pointerInViewport }),
  selectBone: (id: string, shift: boolean) => call<ViewModel>("select_bone", { id, shift }),
  addBone: () => call<ViewModel>("add_bone"),
  deselectAll: () => call<ViewModel>("deselect_all"),
  setProjectType: (kind: ProjectKind) => call<ViewModel>("set_project_type", { kind }),
  setProjectName: (name: string) => call<ViewModel>("set_project_name", { name }),
  startModal: (op: ModalOpName) => call<ViewModel>("start_modal", { op }),
  selectAll: () => call<ViewModel>("select_all"),
  frameAll: () => call<ViewModel>("frame_all"),
  undo: () => call<ViewModel>("undo"),
  redo: () => call<ViewModel>("redo"),
  setPixelMode: (on: boolean) => call<ViewModel>("set_pixel_mode", { on }),
  editBegin: (field: string) => call<ViewModel>("edit_begin", { field }),
  editEnd: (field: string) => call<ViewModel>("edit_end", { field }),
  setBoneField: (bone: string, field: BoneField, value: number | string) =>
    call<ViewModel>("set_bone_field", { bone, field, value }),
  newProject: () => call<ViewModel>("new_project"),
  openProject: () => call<ViewModel>("open_project"),
  save: () => call<SaveResult>("save"),
  saveAs: () => call<SaveAsResult>("save_as"),
  saveAsOverwrite: (path: string) => call<ViewModel>("save_as_overwrite", { path }),
  quit: () => call<void>("quit"),
  onCloseRequested: (handler: () => void) => listen("close-requested", () => handler()),
};
