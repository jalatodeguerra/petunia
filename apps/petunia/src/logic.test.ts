import { describe, expect, it } from "vitest";
import type { TreeNode } from "./api";
import { boneNamesInTreeOrder, Cmd, MODES, documentTitle, filterCommands, filterTree, formatField, formatNumber, formatZoom, nextMode, shouldCycleModeOnTab, shouldPreventTabDefault, view3dAvailable, viewportLabel } from "./logic";
import { buildCommands, buildMenus, isEnabled, type Actions } from "./commands";
import { outlinerRows } from "./panels/outliner";
import type { ViewModel } from "./api";

const noop = () => undefined;
const actions: Actions = {
  newProject: noop, open: noop, save: noop, saveAs: noop, quit: noop, undo: noop, redo: noop,
  addBone: noop, selectAll: noop, deselectAll: noop, frameAll: noop, togglePixelMode: noop,
  openPalette: noop, setMode: noop, setProjectType: noop,
  togglePlay: noop, insertKey: noop, deleteKey: noop, newClip: noop, toggleAutoKey: noop, addIk: noop, bakeIk: noop, toggleFlip: noop, toggleOnion: noop,
  importAseprite: noop, importPsd: noop, importPng: noop, importAsepriteAsNewProject: noop, setImportOrigin: noop, liveReloadSources: noop,
  exportSheet: noop, exportGif: noop, exportRuntime: noop,
};

describe("mode cycling", () => {
  it("cycles forward through all four modes and wraps", () => {
    let m = MODES[0]!;
    const seen = [m];
    for (let i = 0; i < 4; i++) seen.push((m = nextMode(m)));
    expect(seen).toEqual(["setup", "animate", "weights", "paint", "setup"]);
  });
  it("cycles backwards with shift", () => {
    expect(nextMode("setup", true)).toBe("paint");
    expect(nextMode("paint", true)).toBe("weights");
  });
  it("tab is ignored while typing or in a dialog", () => {
    const base = { textFocus: false, dialogOpen: false, pointerInViewport: false, nothingFocused: false };
    expect(shouldCycleModeOnTab(base)).toBe(true);
    expect(shouldCycleModeOnTab({ ...base, textFocus: true })).toBe(false);
    expect(shouldCycleModeOnTab({ ...base, dialogOpen: true })).toBe(false);
  });
  it("only suppresses the focus move over the viewport or with nothing focused", () => {
    const base = { textFocus: false, dialogOpen: false, pointerInViewport: false, nothingFocused: false };
    expect(shouldPreventTabDefault(base)).toBe(false);
    expect(shouldPreventTabDefault({ ...base, pointerInViewport: true })).toBe(true);
    expect(shouldPreventTabDefault({ ...base, nothingFocused: true })).toBe(true);
    expect(shouldPreventTabDefault({ ...base, textFocus: true, pointerInViewport: true })).toBe(false);
  });
});

describe("zoom and field formatting", () => {
  it("shows camera scale as a rounded percentage", () => {
    expect(formatZoom(7)).toBe("700%");
    expect(formatZoom(1)).toBe("100%");
    expect(formatZoom(0.5)).toBe("50%");
    expect(formatZoom(0.3333)).toBe("33%");
    expect(formatZoom(34)).toBe("3400%");
    expect(formatZoom(NaN)).toBe("0%");
  });
  it("uses px, degree and 3-decimal scale formats", () => {
    expect(formatField("px", -4)).toBe("-4 px");
    expect(formatField("px", 12.5)).toBe("12.5 px");
    expect(formatField("px", -0.001)).toBe("0 px");
    expect(formatField("deg", 28)).toBe("28.0°");
    expect(formatField("deg", -0.01)).toBe("0.0°");
    expect(formatField("scale", 1)).toBe("1.000");
    expect(formatField("scale", 0.12345)).toBe("0.123");
  });
  it("formats text-edit numbers without trailing zeros", () => {
    expect(formatNumber(1.5)).toBe("1.5");
    expect(formatNumber(2)).toBe("2");
    expect(formatNumber(NaN)).toBe("0");
  });
  it("builds the document title with the unsaved star", () => {
    expect(documentTitle({ projectName: "knight", dirty: true, skeletonName: "walk" })).toBe("knight* — walk");
    expect(documentTitle({ projectName: "knight", dirty: false, skeletonName: "" })).toBe("knight");
  });
  it("reflects pixel mode truthfully in the viewport label", () => {
    expect(viewportLabel("setup", true)).toContain("pixel snap");
    expect(viewportLabel("setup", false)).not.toContain("pixel snap");
    expect(viewportLabel("paint", true)).toBe("Pixel editor");
  });
  it("keeps the 3D view disabled for every project type", () => {
    expect(view3dAvailable("2d")).toBe(false);
    expect(view3dAvailable("mixed")).toBe(false);
  });
});

function node(name: string, children: TreeNode[] = []): TreeNode {
  return { id: name, name, selected: false, active: false, children };
}

describe("outliner filtering", () => {
  const tree = node("root", [node("hip", [node("torso", [node("head"), node("arm_front")]), node("leg_front")]), node("target")]);
  it("returns the tree untouched for a blank query", () => {
    expect(filterTree(tree, "  ")).toBe(tree);
  });
  it("keeps matches and their ancestors only", () => {
    const f = filterTree(tree, "ARM")!;
    expect(f.name).toBe("root");
    expect(f.children.map((c) => c.name)).toEqual(["hip"]);
    expect(f.children[0]!.children.map((c) => c.name)).toEqual(["torso"]);
    expect(f.children[0]!.children[0]!.children.map((c) => c.name)).toEqual(["arm_front"]);
  });
  it("returns null when nothing matches", () => {
    expect(filterTree(tree, "zzz")).toBeNull();
    expect(filterTree(null, "a")).toBeNull();
  });
  it("lists bone names parents-first in tree order", () => {
    expect(boneNamesInTreeOrder(tree)).toEqual(["root", "hip", "torso", "head", "arm_front", "leg_front", "target"]);
    expect(boneNamesInTreeOrder(null)).toEqual([]);
  });
  it("lists project, skeleton, bones and slots as rows and hides collapsed subtrees", () => {
    const v = { projectName: "p", skeletonName: "sk", slotCount: 1, outliner: { bones: tree, layers: [{ kind: "layer", name: "body", boneId: "x", boneName: "hip", blendMode: "Normal", selected: false }] } } as unknown as ViewModel;
    const all = outlinerRows(v, "", new Set(["slots"])).map((r) => r.label);
    expect(all.slice(0, 3)).toEqual(["p", "sk", "root"]);
    expect(all).toContain("Slots");
    expect(all).not.toContain("body");
    expect(outlinerRows(v, "", new Set(["slots", "bhip"])).map((r) => r.label)).not.toContain("torso");
    expect(outlinerRows(v, "", new Set()).map((r) => r.label)).toContain("body");
    const filtered = outlinerRows(v, "head", new Set(["bhip"])).map((r) => r.label);
    expect(filtered).toEqual(["p", "sk", "root", "hip", "torso", "head"]);
  });
});

describe("command palette", () => {
  const cmds: Cmd[] = [
    { id: "1", label: "Undo", group: "Edit" },
    { id: "2", label: "Insert key (P1)", group: "Animate", phase: "P1" },
    { id: "3", label: "Save As...", group: "File" },
    { id: "4", label: "Save", group: "File" },
    { id: "5", label: "Frame All", group: "View" },
  ];
  it("lists everything for an empty query", () => {
    expect(filterCommands(cmds, "")).toHaveLength(5);
  });
  it("matches case-insensitively on label and group, all tokens required", () => {
    expect(filterCommands(cmds, "SAVE").map((c) => c.id)).toEqual(["3", "4"]);
    expect(filterCommands(cmds, "animate key").map((c) => c.id)).toEqual(["2"]);
    expect(filterCommands(cmds, "save view")).toEqual([]);
  });
  it("ranks prefix matches and implemented commands first", () => {
    expect(filterCommands(cmds, "a").map((c) => c.id)[0]).toBe("3");
    expect(filterCommands(cmds, "key").map((c) => c.id)).toEqual(["2"]);
  });
  it("the real command table exposes working and disabled entries", () => {
    const all = buildCommands(actions);
    const ctx = { view: { canUndo: true, canRedo: false, modal: null, pixelMode: false, projectType: "2d" } as unknown as ViewModel, mode: "setup" as const };
    const find = (l: string) => all.find((c) => c.label === l)!;
    expect(isEnabled(find("Undo"), ctx)).toBe(true);
    expect(isEnabled(find("Redo"), ctx)).toBe(false);
    expect(isEnabled(find("Insert key"), ctx)).toBe(false);
    expect(isEnabled(find("Project type: 2D"), ctx)).toBe(false);
    expect(isEnabled(find("Project type: Mixed"), ctx)).toBe(true);
    expect(filterCommands(all, "pixel").some((c) => c.label === "Pixel mode")).toBe(true);
    const origins = buildMenus(actions).File.filter((m) => m !== "sep" && m.label.startsWith("Import origin"));
    expect(origins.map((m) => (m === "sep" ? "" : m.label))).toEqual(["Import origin: Feet", "Import origin: Centre", "Import origin: Top-left"]);
    expect(Object.keys(buildMenus(actions))).toEqual(["File", "Edit", "View", "Select", "Rig", "Animate", "Paint", "Export", "Help"]);
  });
});

describe("collection menu key", () => {
  it("is not available in Paint mode", async () => {
    const { collectionMenuKeyApplies } = await import("./logic");
    expect(collectionMenuKeyApplies("paint")).toBe(false);
    expect(collectionMenuKeyApplies("setup")).toBe(true);
    expect(collectionMenuKeyApplies("weights")).toBe(true);
  });
});
