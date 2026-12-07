// The command table: menus and the command palette are both built from it.
import type { ProjectKind, ViewModel } from "./api";
import { MODE_LABEL, MODES, PROJECT_LABEL, type Cmd, type Mode } from "./logic";

export interface CmdCtx {
  view: ViewModel | null;
  mode: Mode;
}

export interface Actions {
  newProject(): void;
  open(): void;
  save(): void;
  saveAs(): void;
  quit(): void;
  undo(): void;
  redo(): void;
  addBone(): void;
  selectAll(): void;
  deselectAll(): void;
  frameAll(): void;
  togglePixelMode(): void;
  openPalette(): void;
  setMode(m: Mode): void;
  setProjectType(k: ProjectKind): void;
}

export interface Entry extends Cmd {
  run?: () => void;
  enabled?: (c: CmdCtx) => boolean;
  checked?: (c: CmdCtx) => boolean;
}
export type MenuItem = Entry | "sep";

export const MENU_NAMES = ["File", "Edit", "View", "Select", "Rig", "Animate", "Paint", "Export", "Help"] as const;

const idle = (c: CmdCtx) => c.view !== null && c.view.modal === null;

/** Build the menus. Anything without `run` is listed but disabled with its phase in the label. */
export function buildMenus(a: Actions): Record<(typeof MENU_NAMES)[number], MenuItem[]> {
  const real = (group: string, label: string, run: () => void, extra: Partial<Entry> = {}): Entry => ({
    id: `${group}.${label}`,
    group,
    label,
    run,
    ...extra,
  });
  const later = (group: string, label: string, phase: string, key?: string): Entry => ({
    id: `${group}.${label}`,
    group,
    label: `${label} (${phase})`,
    phase,
    ...(key ? { key } : {}),
  });
  return {
    File: [
      real("File", "New", a.newProject),
      real("File", "Open...", a.open),
      real("File", "Save", a.save, { key: "Ctrl+S" }),
      real("File", "Save As...", a.saveAs, { key: "Ctrl+Shift+S" }),
      "sep",
      later("File", "Import image", "P1"),
      "sep",
      real("File", "Quit", a.quit),
    ],
    Edit: [
      real("Edit", "Undo", a.undo, { key: "Ctrl+Z", enabled: (c) => !!c.view?.canUndo && idle(c) }),
      real("Edit", "Redo", a.redo, { key: "Ctrl+Shift+Z", enabled: (c) => !!c.view?.canRedo && idle(c) }),
      "sep",
      real("Edit", "Add Bone", a.addBone, { enabled: idle }),
      later("Edit", "Delete bone", "P1", "X"),
      later("Edit", "Duplicate bone", "P1", "Shift+D"),
    ],
    View: [
      real("View", "Frame All", a.frameAll, { key: "Home" }),
      real("View", "Pixel mode", a.togglePixelMode, { enabled: idle, checked: (c) => !!c.view?.pixelMode }),
      "sep",
      later("View", "3D view", "P4"),
      later("View", "Toggle onion skin", "P1"),
    ],
    Select: [
      real("Select", "Select All", a.selectAll, { key: "A", enabled: idle }),
      real("Select", "Deselect All", a.deselectAll, { key: "Alt+A", enabled: idle }),
      later("Select", "Invert selection", "P1", "Ctrl+I"),
      later("Select", "Select children", "P1"),
    ],
    Rig: [
      later("Rig", "Set parent", "P1", "Ctrl+P"),
      later("Rig", "Clear parent", "P1", "Alt+P"),
      later("Rig", "Add IK constraint", "P1", "K"),
      later("Rig", "Add physics constraint", "P3"),
      later("Rig", "Auto weights", "P2", "Ctrl+P"),
    ],
    Animate: [
      later("Animate", "Insert key", "P1", "K"),
      later("Animate", "New clip", "P1"),
      later("Animate", "Play / pause", "P1", "Space"),
      later("Animate", "Toggle auto-key", "P1"),
    ],
    Paint: [
      later("Paint", "New layer", "P2"),
      later("Paint", "New frame", "P2", "Alt+N"),
      later("Paint", "Pencil", "P2", "B"),
      later("Paint", "Eraser", "P2", "E"),
      later("Paint", "Fill", "P2", "G"),
    ],
    Export: [
      later("Export", "Spritesheet and atlas", "P3"),
      later("Export", "Runtime JSON", "P3"),
      later("Export", "PNG sequence", "P3"),
    ],
    Help: [
      real("Help", "Search commands", a.openPalette, { key: "F3" }),
      later("Help", "Keyboard shortcuts", "P1"),
      later("Help", "About Petunia", "P1"),
    ],
  };
}

/** Everything the palette lists: all menu entries, plus mode and project-type switches. */
export function buildCommands(a: Actions): Entry[] {
  const out: Entry[] = [];
  for (const items of Object.values(buildMenus(a))) {
    for (const it of items) if (it !== "sep") out.push(it);
  }
  for (const m of MODES) {
    out.push({
      id: `mode.${m}`,
      group: "Mode",
      label: `Switch to ${MODE_LABEL[m]} mode`,
      key: "Tab",
      run: () => a.setMode(m),
      enabled: (c) => c.mode !== m,
    });
  }
  for (const k of ["2d", "3d", "mixed"] as const) {
    out.push({
      id: `ptype.${k}`,
      group: "Project",
      label: `Project type: ${PROJECT_LABEL[k]}`,
      run: () => a.setProjectType(k),
      enabled: (c) => idle(c) && c.view?.projectType !== k,
    });
  }
  return out;
}

export function isEnabled(e: Entry, c: CmdCtx): boolean {
  if (!e.run) return false;
  return e.enabled ? e.enabled(c) : true;
}
