// Types and Tauri commands of Paint mode. Strokes return their dirty tiles as raw bytes (decoded
// by viewport/paint-wire.ts); every other command returns the new ViewModel like api.ts.
import { invoke } from "@tauri-apps/api/core";
import type { ViewModel } from "./api";
import { decodeTiles, type TilePayload } from "./viewport/paint-wire";

export type PaintToolName =
  | "marquee"
  | "lasso"
  | "move_sel"
  | "pencil"
  | "brush"
  | "eraser"
  | "fill"
  | "line"
  | "rect"
  | "ellipse"
  | "picker";

export type Rgba = [number, number, number, number];

export interface PaintOptions {
  size: number;
  pixelPerfect: boolean;
  brushSize: number;
  hardness: number;
  opacity: number;
  pressure: boolean;
  fillGlobal: boolean;
  fillEight: boolean;
  fillTolerance: number;
  filled: boolean;
}

export interface PaintTargetView {
  slot: string;
  status: "ready" | "convert" | "unavailable";
  message: string;
  /** Drawn image of the cel at the playhead (hex id), if it has one. */
  image: string | null;
  /** Cel pixels (Y down) to world, `[a, b, c, d, tx, ty]`. */
  celToWorld: [number, number, number, number, number, number];
}

export interface PaintSelectionView {
  /** `[x, y, w, h]` in cel pixels. */
  bounds: [number, number, number, number];
  /** Outline segments `[x0, y0, x1, y1]` in cel pixel corners; empty = draw the bounds. */
  edges: Array<[number, number, number, number]>;
}

export interface PaletteView {
  name: string;
  colors: Rgba[];
}

export interface PaintView {
  tool: PaintToolName;
  options: PaintOptions;
  foreground: Rgba;
  background: Rgba;
  recent: Rgba[];
  setupPose: boolean;
  target: PaintTargetView | null;
  selection: PaintSelectionView | null;
  palettes: PaletteView[];
  palette: number;
  epoch: number;
}

export interface BeginInfo {
  status: "ok" | "convert" | "unavailable";
  message: string;
  image: string;
  created: boolean;
  celToWorld: [number, number, number, number, number, number];
  tool: PaintToolName;
}

const view = (cmd: string, args?: Record<string, unknown>) => invoke<ViewModel>(cmd, args);

export const paintApi = {
  begin: (x: number, y: number, pressure: number, mods: { shift: boolean; alt: boolean; ctrl: boolean }) =>
    invoke<BeginInfo>("paint_begin", { x, y, pressure, ...mods }),
  points: async (points: Array<[number, number, number]>): Promise<TilePayload> =>
    decodeTiles(await invoke<ArrayBuffer>("paint_points", { points })),
  end: async (last: [number, number, number] | null): Promise<TilePayload> =>
    decodeTiles(await invoke<ArrayBuffer>("paint_end", { last })),
  cancel: async (): Promise<TilePayload> => decodeTiles(await invoke<ArrayBuffer>("paint_cancel")),
  image: async (image: string): Promise<TilePayload> => decodeTiles(await invoke<ArrayBuffer>("paint_image", { image })),
  convert: () => view("paint_convert"),
  setTool: (tool: PaintToolName) => view("paint_set_tool", { tool }),
  /** Booleans are 0 or 1. */
  setOption: (key: keyof PaintOptions | "setupPose", value: number) => view("paint_set_option", { key, value }),
  setColor: (which: "fg" | "bg", rgba: Rgba, remember: boolean) => view("paint_set_color", { which, rgba, remember }),
  swapColors: () => view("paint_swap_colors"),
  defaultColors: () => view("paint_default_colors"),
  deselect: () => view("paint_deselect"),
  paletteSelect: (index: number) => view("palette_select", { index }),
  paletteNew: (name: string, fromRecent: boolean) => view("palette_new", { name, fromRecent }),
  paletteRemove: (index: number) => view("palette_remove", { index }),
  paletteRename: (index: number, name: string) => view("palette_rename", { index, name }),
  paletteAddColor: (index: number, rgba: Rgba) => view("palette_add_color", { index, rgba }),
  paletteRemoveColor: (index: number, color: number) => view("palette_remove_color", { index, color }),
  palettePick: (index: number, color: number, background: boolean) => view("palette_pick", { index, color, background }),
  paletteImport: () => view("palette_import"),
  paletteExport: (index: number) => view("palette_export", { index }),
};
