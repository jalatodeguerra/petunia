import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { MeshViewModel } from "./mesh-api";
import type { PanelAction, PanelsView } from "./panel-types";
import type { PaintView } from "./paint-api";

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
  | "space"
  | "left"
  | "right"
  | "up"
  | "down"
  | "other";
export type MouseButton = "left" | "right" | "middle";
export type WireEvent =
  | { type: "key"; key: Key; mods: Mods }
  | { type: "text"; ch: string }
  | { type: "pointer_moved"; x: number; y: number }
  | { type: "button"; button: MouseButton; pressed: boolean; x: number; y: number; mods: Mods }
  | { type: "wheel"; amount: number; x: number; y: number }
  | { type: "pointer_gone" }
  | { type: "focus_lost" }
  /** Pen pressure (0..1) of the pointer events that follow; a mouse is 1. */
  | { type: "pressure"; value: number };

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
  /** Animate mode: the transform fields are offsets from the rest pose (scale is a factor). */
  relative: boolean;
  /** Name, length and inherit belong to the setup pose. */
  setupEditable: boolean;
  /** Per transform channel ("x", "rotation", "scale_x", ...); empty in Setup mode. */
  keyState: Record<string, KeyState>;
}
export type KeyState = "none" | "animated" | "keyed" | "pending";
export interface ClipItem {
  id: string;
  name: string;
  frames: number;
  fps: number;
}
export interface AnimationView {
  autoKey: boolean;
  playing: boolean;
  looping: boolean;
  fps: number;
  /** Whole frame under the playhead. */
  frame: number;
  /** Playhead in fractional frames (smooth while playing). */
  frameF: number;
  /** Last frame of the active clip. */
  end: number;
  clip: string | null;
  clips: ClipItem[];
  /** Frames with a key on any selected bone. */
  keys: number[];
  /** Un-keyed pose edits are pending at the playhead. */
  pending: boolean;
}
export interface ConstraintView {
  id: string;
  name: string;
  kind: "ik";
  parent: string;
  child: string;
  target: string;
  mix: number;
  bendPositive: boolean;
  involvesSelected: boolean;
}
/** One sprite quad. Draw back to front in list order. */
export interface SpriteView {
  slot: string;
  /** Asset ID; the pixels come from the `petunia` URI scheme. */
  image: string;
  /** [a, b, c, d, tx, ty]: x' = a x + c y + tx, y' = b x + d y + ty. */
  matrix: [number, number, number, number, number, number];
  /** [left, bottom, right, top] of the quad in attachment space (Y up). */
  rect: [number, number, number, number];
  /** [u0, v0, u1, v1], V from the top of the image. */
  uv: [number, number, number, number];
  opacity: number;
  color: [number, number, number];
  blend: "normal" | "additive" | "multiply" | "screen";
  /** Slot ID of the layer this one is clipped to (drawn only where that layer has alpha). */
  clipBase?: string | null;
  /** Drawn cels: `image` is `raster:<id>` and the pixels come from paint tile payloads. */
  raster?: { id: string; epoch: number; origin: [number, number] } | null;
}
export interface ThumbView {
  /** Asset ID; the pixels come from the `petunia` URI scheme. */
  image: string;
  /** [u0, v0, u1, v1] into the image, V from the top. */
  uv: [number, number, number, number];
  w: number;
  h: number;
  /** Drawn cels: top-left of the region in cel pixels (`uv` is unused). */
  raster?: [number, number] | null;
}
export interface DopeKeyView {
  /** Exact time in ticks. */
  t: number;
  sel: boolean;
  kind: "key" | "cel";
  cel: string | null;
  label: string;
  empty: boolean;
  linked: boolean;
  /** Implied first cel of a layer with no cel keys; not selectable. */
  synthetic: boolean;
}
export type DopeRowKind = "summary" | "group" | "layer" | "section" | "bone" | "channel" | "events" | "draworder";
export interface DopeRowView {
  /** "sum", "g:<id>", "l:<id>", "b:<id>" or "c:<bone>:<channel>". */
  id: string;
  kind: DopeRowKind;
  depth: number;
  name: string;
  detail: string;
  expandable: boolean;
  expanded: boolean;
  hidden: boolean;
  hiddenInherited: boolean;
  locked: boolean;
  lockedInherited: boolean;
  selected: boolean;
  opacity: number;
  blend: string;
  thumb: ThumbView | null;
  keys: DopeKeyView[];
  cels: { id: string; label: string }[];
  canKeyCels: boolean;
}
export interface DopeSheetView {
  hasClip: boolean;
  frameTicks: number;
  duration: number;
  rows: DopeRowView[];
  frameSpan: [number, number] | null;
  frameMs: number | null;
  selectedKeys: number;
  canUnlink: boolean;
}
export interface OnionView {
  on: boolean;
  before: number;
  after: number;
  opacity: number;
}
export interface OnionFrame {
  /** Frames from the playhead; negative = before. */
  offset: number;
  sprites: SpriteView[];
}
export type EditorMode = "setup" | "animate" | "paint";
export type JumpTarget = "start" | "end" | "prev_key" | "next_key";
export interface ModalView {
  op: "grab" | "rotate" | "scale";
  pivot: [number, number];
  cursor: [number, number];
}
export type ProjectKind = "2d" | "3d" | "mixed";
/** Import origin: feet (bottom centre), image centre or top-left corner. */
export type ImportOrigin = "bottom_center" | "center" | "top_left";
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
  mode: EditorMode;
  animation: AnimationView;
  sprites: SpriteView[];
  dope: DopeSheetView;
  onion: OnionView;
  onionFrames: OnionFrame[];
  constraints: ConstraintView[];
  flip: [boolean, boolean];
  imageEpoch: number;
  /** An unanswered "recover unsaved changes?" question. */
  recovery: RecoveryView | null;
  /** Imported source files (live reload). */
  sources: SourceView[];
  /** Which canvas point imports put on the bone origin. */
  importOrigin: ImportOrigin;
  /** Skinned meshes, mesh edit and weight overlays, hitboxes and the mesh panel. */
  mesh: MeshViewModel;
  /** Graph editor, skins, events, constraints, masks, mix tracks, bone collections. */
  panels: PanelsView;
  /** Paint tool, colours, palettes, stroke target and selection. */
  paint: PaintView;
}

export interface RecoveryView {
  kind: "journal" | "untitled";
  name: string;
  detail: string;
  /** False when only discarding is possible (the journal was refused). */
  canRecover: boolean;
}
export interface SourceView {
  /** Project-relative path of the copy in the project. */
  path: string;
  name: string;
  /** Where the file is watched. */
  origin: string;
  live: boolean;
  missing: boolean;
  error: string | null;
}
export type ImportKind = "aseprite" | "psd" | "png";
export type ImportTarget = "current" | "new";
export interface ImportSummary {
  source: string;
  fileName: string;
  layers: string[];
  clips: string[];
  warnings: string[];
  reloaded: boolean;
}
export interface ImportResult {
  view: ViewModel;
  report: ImportSummary | null;
  error: string | null;
}
export type ExportKind = "sheet" | "gif" | "runtime";
/** Last-used export options of the project (field names are the Rust ones). */
export interface ExportSettings {
  /** Clip IDs to export; empty means every clip. */
  clips: string[];
  layout: "packed" | "grid";
  columns: number;
  scale: number;
  padding: number;
  trim: boolean;
  /** Clip ID of the GIF export; empty means every clip. */
  gif_clip: string;
  gif_scale: number;
  runtime_name: string;
  runtime_bone_ids: boolean;
  last_dir: string;
}
export interface ExportResult {
  view: ViewModel;
  ok: boolean;
  cancelled: boolean;
  message: string;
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
export function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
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
  setMode: (mode: EditorMode) => call<ViewModel>("set_mode", { mode }),
  setAutoKey: (on: boolean) => call<ViewModel>("set_auto_key", { on }),
  tick: (dtMs: number) => call<ViewModel>("tick", { dtMs }),
  play: () => call<ViewModel>("play"),
  pause: () => call<ViewModel>("pause"),
  setFrame: (frame: number) => call<ViewModel>("set_frame", { frame }),
  stepFrame: (delta: number) => call<ViewModel>("step_frame", { delta }),
  jump: (to: JumpTarget) => call<ViewModel>("jump", { to }),
  setLoop: (on: boolean) => call<ViewModel>("set_loop", { on }),
  newClip: () => call<ViewModel>("new_clip"),
  deleteClip: () => call<ViewModel>("delete_clip"),
  renameClip: (name: string) => call<ViewModel>("rename_clip", { name }),
  selectClip: (id: string) => call<ViewModel>("select_clip", { id }),
  setClipLength: (frames: number) => call<ViewModel>("set_clip_length", { frames }),
  insertKey: () => call<ViewModel>("insert_key"),
  deleteKey: () => call<ViewModel>("delete_key"),
  addIk: () => call<ViewModel>("add_ik"),
  removeIk: (id: string) => call<ViewModel>("remove_ik", { id }),
  setIk: (id: string, field: "mix" | "bend", value: number) => call<ViewModel>("set_ik", { id, field, value }),
  bakeIk: () => call<ViewModel>("bake_ik"),
  setFlip: (x: boolean, y: boolean) => call<ViewModel>("set_flip", { x, y }),
  dopeSelect: (keys: [string, number][], mode: "set" | "add" | "toggle") => call<ViewModel>("dope_select", { keys, mode }),
  dopeSelectAll: () => call<ViewModel>("dope_select_all"),
  dopeClearSelection: () => call<ViewModel>("dope_clear_selection"),
  dopeMove: (deltaFrames: number) => call<ViewModel>("dope_move", { deltaFrames }),
  dopeDuplicate: (deltaFrames: number) => call<ViewModel>("dope_duplicate", { deltaFrames }),
  dopeDelete: () => call<ViewModel>("dope_delete"),
  /** `choice`: "empty", "copy" (a new cel copied from the one shown) or a cel id. */
  dopeSetCel: (layer: string, frame: number, choice: string) => call<ViewModel>("dope_set_cel", { layer, frame, choice }),
  dopeUnlink: () => call<ViewModel>("dope_unlink"),
  dopeFrameDuration: (ms: number) => call<ViewModel>("dope_frame_duration", { ms }),
  dopeAddFrame: () => call<ViewModel>("dope_add_frame"),
  dopeRemoveFrame: () => call<ViewModel>("dope_remove_frame"),
  layerToggle: (row: string, what: "hidden" | "locked" | "collapsed" | "expanded") =>
    call<ViewModel>("layer_toggle", { row, what }),
  selectLayer: (row: string) => call<ViewModel>("select_layer", { row }),
  setLayerOpacity: (row: string, percent: number) => call<ViewModel>("set_layer_opacity", { row, percent }),
  setLayerBlend: (row: string, blend: string) => call<ViewModel>("set_layer_blend", { row, blend }),
  renameLayer: (row: string, name: string) => call<ViewModel>("rename_layer", { row, name }),
  moveLayer: (row: string, parent: string | null, index: number) => call<ViewModel>("move_layer", { row, parent, index }),
  newGroup: (wrap: string | null) => call<ViewModel>("new_group", { wrap }),
  ungroup: (row: string) => call<ViewModel>("ungroup", { row }),
  setOnion: (on: boolean, before: number, after: number, opacity: number) =>
    call<ViewModel>("set_onion", { on, before, after, opacity }),
  newProject: () => call<ViewModel>("new_project"),
  openProject: () => call<ViewModel>("open_project"),
  save: () => call<SaveResult>("save"),
  saveAs: () => call<SaveAsResult>("save_as"),
  saveAsOverwrite: (path: string) => call<ViewModel>("save_as_overwrite", { path }),
  quit: () => call<void>("quit"),
  importFile: (kind: ImportKind, target: ImportTarget) => call<ImportResult>("import_file", { kind, target }),
  setImportOrigin: (origin: ImportOrigin) => call<ViewModel>("set_import_origin", { origin }),
  exportSettings: () => call<ExportSettings>("export_settings"),
  runExport: (kind: ExportKind, settings: ExportSettings) => call<ExportResult>("run_export", { kind, settings }),
  setSourceLive: (path: string, live: boolean) => call<ViewModel>("set_source_live", { path, live }),
  reloadSource: (path: string) => call<ViewModel>("reload_source", { path }),
  rescanSources: () => call<ViewModel>("rescan_sources"),
  /** One P2 panel action (graph editor, skins, events, constraints, masks, mix, collections). */
  panelAction: (action: PanelAction) => call<ViewModel>("panel_action", { action }),
  resolveRecovery: (accept: boolean, keep: boolean) => call<ViewModel>("resolve_recovery", { accept, keep }),
  /** The shell pushes a new view when a live reload, autosave or other background work changed it. */
  onViewUpdated: (handler: (v: ViewModel) => void) => listen<ViewModel>("view-updated", (e) => handler(e.payload)),
  onCloseRequested: (handler: () => void) => listen("close-requested", () => handler()),
};
