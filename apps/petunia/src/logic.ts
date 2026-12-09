// Pure UI logic (no DOM): modes, formatting, filtering. Unit-tested in logic.test.ts.
import type { ProjectKind, TreeNode, ViewModel } from "./api";

export type Mode = "setup" | "animate" | "weights" | "paint";
export const MODES: readonly Mode[] = ["setup", "animate", "weights", "paint"];
export const MODE_LABEL: Record<Mode, string> = {
  setup: "Setup",
  animate: "Animate",
  weights: "Weights",
  paint: "Paint",
};
export const MODE_ACCENT: Record<Mode, string> = {
  setup: "#5b9bea",
  animate: "#e8664a",
  weights: "#b07cff",
  paint: "#59b36b",
};

/** Tab order, wrapping. `reverse` steps backwards (Shift+Tab). */
/** M in the viewport opens the bone collections menu, except in Paint mode where M belongs to the marquee tool. */
export function collectionMenuKeyApplies(m: Mode): boolean {
  return m !== "paint";
}

export function nextMode(m: Mode, reverse = false): Mode {
  const i = MODES.indexOf(m);
  return MODES[(i + (reverse ? MODES.length - 1 : 1)) % MODES.length]!;
}

/** `camera.scale * 100`, rounded, as shown in the viewport header ("700%"). */
export function formatZoom(scale: number): string {
  if (!Number.isFinite(scale) || scale < 0) return "0%";
  return `${Math.round(scale * 100)}%`;
}

/** Number with `digits` decimals and a unit suffix, like the mockup ("-4 px", "28.0°", "1.000"). */
export function formatValue(v: number, digits: number, unit: "px" | "°" | ""): string {
  const n = Number.isFinite(v) ? v : 0;
  let s = n.toFixed(digits);
  if (/^-0(\.0+)?$/.test(s)) s = s.slice(1); // no "-0.0"
  return unit === "px" ? `${s} px` : `${s}${unit}`;
}

/** Plain number for the text editor: up to 3 decimals, no trailing zeros. */
export function formatNumber(v: number): string {
  if (!Number.isFinite(v)) return "0";
  const s = v.toFixed(3);
  return s.includes(".") ? s.replace(/0+$/, "").replace(/\.$/, "") : s;
}

export type FieldKind = "px" | "deg" | "scale";
/** Display text of a Properties number: "-4 px", "28.0\u00b0", "1.000". */
export function formatField(kind: FieldKind, v: number): string {
  if (kind === "scale") return formatValue(v, 3, "");
  if (kind === "deg") return formatValue(v, 1, "\u00b0");
  const n = Number.isFinite(v) ? v : 0;
  const t = Math.abs(n) < 0.005 ? "0" : String(Number(n.toFixed(2)));
  return `${t} px`;
}

export const PROJECT_LABEL: Record<ProjectKind, string> = { "2d": "2D", "3d": "3D", mixed: "Mixed" };

/** "knight*  —  knight" style document title; the star marks unsaved changes. */
export function documentTitle(v: Pick<ViewModel, "projectName" | "dirty" | "skeletonName">): string {
  const base = `${v.projectName}${v.dirty ? "*" : ""}`;
  return v.skeletonName ? `${base} — ${v.skeletonName}` : base;
}

export function viewportLabel(mode: Mode, pixelMode: boolean): string {
  switch (mode) {
    case "paint":
      return "Pixel editor";
    case "weights":
      return "Weight paint · 2D mesh";
    default:
      return `Orthographic 2D · Nearest · ${pixelMode ? "pixel snap" : "free zoom"}`;
  }
}

export const STATUS_HINT: Record<Mode, string> = {
  setup: "G move · R rotate · S scale · A select all · Home frame",
  animate: "G R S pose · I key · Alt+I delete key · Space play · \u2190 \u2192 step · Shift+I add IK",
  weights: "Drag to paint the active bone \u00b7 pressure sensitive \u00b7 Esc cancels a stroke",
  paint: "B pencil · P brush · E eraser · G fill · L line · U rect · O ellipse · M marquee · Q lasso · V move · I pick (Alt) · X swap · [ ] size · Ctrl+D deselect · paint keys win over G R S",
};

/** The 3D view toggle is only available for projects that include 3D, and is not built yet either way. */
export function view3dAvailable(_kind: ProjectKind): false {
  return false;
}
export function view3dTooltip(kind: ProjectKind): string {
  return kind === "2d" ? "3D view needs a 3D or Mixed project (P4)" : "3D viewport arrives in P4";
}

/** Keep bones whose name contains `query` (case-insensitive) plus their ancestors. */
export function filterTree(root: TreeNode | null, query: string): TreeNode | null {
  const q = query.trim().toLowerCase();
  if (!root || q === "") return root;
  const walk = (n: TreeNode): TreeNode | null => {
    const kids = n.children.map(walk).filter((c): c is TreeNode => c !== null);
    if (kids.length === 0 && !n.name.toLowerCase().includes(q)) return null;
    return { ...n, children: kids };
  };
  return walk(root);
}

/** Bone names depth-first in outliner order (parents before children). */
export function boneNamesInTreeOrder(root: TreeNode | null): string[] {
  const out: string[] = [];
  const stack = root ? [root] : [];
  while (stack.length) {
    const n = stack.pop()!;
    out.push(n.name);
    for (let i = n.children.length - 1; i >= 0; i--) stack.push(n.children[i]!);
  }
  return out;
}

export interface Cmd {
  id: string;
  label: string;
  /** Menu name or category, shown on the right of the palette row. */
  group: string;
  key?: string;
  /** Present when the command is not implemented yet ("P1"). */
  phase?: string;
}

/** Case-insensitive; every whitespace-separated token must occur in the label or group. */
export function filterCommands<T extends Cmd>(cmds: readonly T[], query: string): T[] {
  const toks = query.toLowerCase().split(/\s+/).filter(Boolean);
  const hit = cmds.filter((c) => {
    const hay = `${c.label} ${c.group}`.toLowerCase();
    return toks.every((t) => hay.includes(t));
  });
  if (toks.length === 0) return hit;
  const rank = (c: T) => (c.label.toLowerCase().startsWith(toks[0]!) ? 0 : 1) + (c.phase ? 2 : 0);
  // Stable: Array.prototype.sort is stable, so equal ranks keep menu order.
  return [...hit].sort((a, b) => rank(a) - rank(b));
}

export interface TabContext {
  textFocus: boolean;
  dialogOpen: boolean;
  pointerInViewport: boolean;
  /** Nothing has keyboard focus (focus is on <body>). */
  nothingFocused: boolean;
}

/** Tab cycles modes unless the user is typing or a dialog is up. */
export function shouldCycleModeOnTab(c: TabContext): boolean {
  return !c.textFocus && !c.dialogOpen;
}
/** Only then is the browser's focus move suppressed (otherwise keyboard users can still tab around). */
export function shouldPreventTabDefault(c: TabContext): boolean {
  return shouldCycleModeOnTab(c) && (c.pointerInViewport || c.nothingFocused);
}
