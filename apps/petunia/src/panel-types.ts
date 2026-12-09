// Wire types of the P2 panels (graph editor, skins, events, constraints, masks, mix tracks, bone
// collections). They mirror `petunia_editor::panels` (serde camelCase for views, snake_case tags
// for actions).

export interface GraphHandle {
  x: number;
  y: number;
  sel: boolean;
  kind: "auto" | "auto_clamped" | "vector" | "aligned" | "free";
}
export interface GraphKey {
  /** Key time in ticks. */
  t: number;
  x: number;
  y: number;
  sel: boolean;
  interp: "constant" | "linear" | "bezier";
  in: GraphHandle | null;
  out: GraphHandle | null;
}
export interface GraphCurve {
  id: string;
  label: string;
  color: string;
  /** The sampled curve in canvas pixels. */
  points: [number, number][];
  keys: GraphKey[];
}
export interface GraphGridLine {
  px: number;
  label: string;
  major: boolean;
}
export interface GraphMenu {
  title: string;
  items: { label: string; active: boolean }[];
  x: number;
  y: number;
}
export interface GraphView {
  open: boolean;
  size: [number, number];
  rulerH: number;
  gutter: number;
  curves: GraphCurve[];
  gridX: GraphGridLine[];
  gridY: GraphGridLine[];
  playheadX: number;
  boxSelect: [number, number, number, number] | null;
  menu: GraphMenu | null;
  modal: string | null;
  onlySelected: boolean;
  selected: number;
  empty: string | null;
}

export interface SkinItem {
  id: string;
  name: string;
  isDefault: boolean;
  preview: boolean;
  payloads: number;
}
export interface PlaceholderItem {
  attachment: string;
  label: string;
  skins: string[];
  overriddenHere: boolean;
}
export interface SlotSkinItem {
  slot: string;
  name: string;
  placeholders: PlaceholderItem[];
}
export interface SkinsView {
  skins: SkinItem[];
  preview: string | null;
  editInSkin: boolean;
  editSkin: string;
  slots: SlotSkinItem[];
}

export interface EventDefView {
  id: string;
  name: string;
  int: number;
  float: number;
  string: string;
}
export interface EventKeyView {
  t: number;
  frame: number;
  name: string;
  int: number;
  float: number;
  string: string;
}
export interface EventsView {
  defs: EventDefView[];
  selected: EventKeyView | null;
  keys: number;
}

export type KeyStateName = "none" | "animated" | "keyed";
export interface ConstraintCard {
  id: string;
  name: string;
  kind: "fabrik" | "transform";
  target: string;
  bones: string[];
  involvesSelected: boolean;
  iterations: number;
  maxIterations: number;
  tolerance: number;
  stretch: boolean;
  local: boolean;
  mix: number[];
  offset: number[];
  channels: string[];
  keyState: KeyStateName[];
}
export interface NameId {
  id: string;
  name: string;
}
export interface MaskItem {
  id: string;
  name: string;
  bones: string[];
  includeDescendants: boolean;
  covered: number;
}
export interface MixItem {
  id: number;
  clip: string;
  weight: number;
  additive: boolean;
  mask: string;
  enabled: boolean;
}
export interface CollectionItem {
  name: string;
  visible: boolean;
  bones: number;
  selected: number;
}
export interface RiggingView {
  constraints: ConstraintCard[];
  bones: NameId[];
  masks: MaskItem[];
  mix: MixItem[];
  clips: NameId[];
  collections: CollectionItem[];
  selectedBones: number;
}
export interface LayerExtra {
  clip: boolean;
  clipBlocked: string | null;
  canUp: boolean;
  canDown: boolean;
}
export interface PanelsView {
  graph: GraphView;
  skins: SkinsView;
  events: EventsView;
  rigging: RiggingView;
  /** By dope sheet row id ("l:<slot>"). */
  layers: Record<string, LayerExtra>;
}

export type PanelAction =
  | { type: "graph_open"; open: boolean }
  | { type: "graph_resize"; width: number; height: number }
  | { type: "graph_pointer"; phase: "down" | "move" | "up"; button: "left" | "middle" | "right" | "none"; x: number; y: number; shift?: boolean }
  | { type: "graph_wheel"; x: number; y: number; amount: number; ctrl?: boolean; shift?: boolean }
  | { type: "graph_key"; key: string; ctrl?: boolean; alt?: boolean }
  | { type: "graph_menu"; index: number }
  | { type: "graph_pointer_leave" }
  | { type: "graph_frame_all" }
  | { type: "graph_only_selected"; on: boolean }
  | { type: "skin_add" }
  | { type: "skin_rename"; skin: string; name: string }
  | { type: "skin_remove"; skin: string }
  | { type: "skin_preview"; skin: string | null }
  | { type: "skin_edit_in"; on: boolean }
  | { type: "skin_override"; slot: string; attachment: string; on: boolean }
  | { type: "event_add" }
  | { type: "event_set"; id: string; name: string; int: number; float: number; string: string }
  | { type: "event_remove"; id: string }
  | { type: "event_key_add"; name: string }
  | { type: "event_key_set"; time: number; name: string; int: number; float: number; string: string }
  | { type: "layer_reorder"; slot: string; delta: number }
  | { type: "layer_clip"; slot: string; on: boolean }
  | { type: "constraint_add_fabrik" }
  | { type: "constraint_add_transform" }
  | { type: "constraint_edit"; id: string; field: "name" | "target"; value: string }
  | { type: "constraint_edit"; id: string; field: "iterations" | "tolerance"; value: number }
  | { type: "constraint_edit"; id: string; field: "mix" | "offset"; channel: string; value: number }
  | { type: "constraint_edit"; id: string; field: "stretch" | "local"; value: boolean }
  | { type: "constraint_key"; id: string; channel: string }
  | { type: "constraint_remove"; id: string }
  | { type: "mask_add"; include_descendants: boolean }
  | { type: "mask_edit"; id: string; name?: string | null; include_descendants?: boolean | null; from_selection?: boolean }
  | { type: "mask_remove"; id: string }
  | { type: "mix_add" }
  | { type: "mix_remove"; id: number }
  | { type: "mix_edit"; id: number; field: "clip" | "mask"; value: string }
  | { type: "mix_edit"; id: number; field: "weight"; value: number }
  | { type: "mix_edit"; id: number; field: "additive" | "enabled"; value: boolean }
  | { type: "collection_add" }
  | { type: "collection_rename"; name: string; new_name: string }
  | { type: "collection_remove"; name: string }
  | { type: "collection_visible"; name: string; visible: boolean }
  | { type: "collection_assign"; name: string; assign: boolean }
  | { type: "collection_select"; name: string };
