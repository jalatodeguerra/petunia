import { describe, expect, it } from "vitest";
import type { MeshUiView } from "../mesh-api";
import { lockedNames, meshSummary, panelPlan, pct } from "./mesh-logic";

function ui(over: Partial<MeshUiView> = {}, kind: "sprite" | "mesh" | "cel" | "none" | null = "sprite"): MeshUiView {
  return {
    mode: "off",
    target: kind
      ? { slot: "s", name: "body", kind, vertices: 12, triangles: 14, hull: 8, weighted: 0, boundBones: 0 }
      : null,
    generate: { detail: 0.6, density: 0.4 },
    brush: { size: 30, strength: 0.5, weight: 1, falloff: "smooth", mode: "add" },
    locked: [],
    autoSelectedVertices: false,
    autoSelectedBones: false,
    showHitboxes: true,
    hitboxes: [],
    drawing: null,
    selectedCount: 0,
    heatBone: null,
    busy: false,
    boxSelect: null,
    cursor: null,
    drawPoints: [],
    ...over,
  };
}

describe("panelPlan", () => {
  it("offers conversion for sprites in Setup mode only", () => {
    expect(panelPlan(ui(), "setup").convert).toBe(true);
    expect(panelPlan(ui({}, "cel"), "setup").convert).toBe(true);
    expect(panelPlan(ui(), "animate").convert).toBe(false);
    expect(panelPlan(ui({}, "mesh"), "setup").convert).toBe(false);
  });
  it("shows vertex tools in edit mode and the brush in weights mode", () => {
    const edit = panelPlan(ui({ mode: "edit" }, "mesh"), "setup");
    expect(edit).toMatchObject({ mesh: true, edit: true, bind: true, paint: false, hitboxes: true });
    const w = panelPlan(ui({ mode: "weights" }, "mesh"), "weights");
    expect(w).toMatchObject({ paint: true, edit: false, hitboxes: false });
    expect(w.hint).toContain("paint the active bone");
  });
  it("keeps animate mode to editing and keying", () => {
    const p = panelPlan(ui({ mode: "edit" }, "mesh"), "animate");
    expect(p.bind).toBe(false);
    expect(p.hint).toContain("Deform");
  });
  it("hides in paint mode and explains an empty target", () => {
    expect(panelPlan(ui(), "paint").visible).toBe(false);
    const none = panelPlan(ui({}, null), "setup");
    expect(none.visible).toBe(true);
    expect(none.convert).toBe(false);
    expect(none.hint).toContain("Select a layer");
  });
  it("describes hitbox drawing", () => {
    expect(panelPlan(ui({ drawing: 2, mode: "edit" }), "setup").hint).toContain("2 so far");
  });
});

describe("helpers", () => {
  it("summarizes a mesh", () => {
    expect(meshSummary({ slot: "s", name: "n", kind: "mesh", vertices: 5, triangles: 3, hull: 4, weighted: 5, boundBones: 1 })).toBe(
      "5 vertices, 3 triangles, 5 weighted, 1 bone bound",
    );
  });
  it("formats percent and resolves locked bone names", () => {
    expect(pct(0.256)).toBe("26%");
    expect(pct(7)).toBe("100%");
    expect(lockedNames(["a", "x", "b"], [{ id: "b", name: "B" }, { id: "a", name: "A" }])).toEqual([
      { id: "a", name: "A" },
      { id: "b", name: "B" },
    ]);
  });
});
