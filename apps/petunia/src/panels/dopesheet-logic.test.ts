import { describe, expect, it } from "vitest";
import type { DopeKeyView, DopeRowView } from "../api";
import {
  FRONT,
  ROW_H,
  boxPicks,
  blockEnd,
  celColor,
  celSpans,
  clampDragFrames,
  columnAt,
  dragFrames,
  dropTarget,
  dropZone,
  fitAll,
  frameCenterX,
  frameToX,
  hitTest,
  keyFrame,
  makeView,
  normRect,
  panBy,
  parentOf,
  rowAt,
  rowTop,
  rulerStep,
  visibleFrames,
  xToFrameF,
  zoomAt,
  type SheetView,
} from "./dopesheet-logic";

const FT = 250;

function key(t: number, over: Partial<DopeKeyView> = {}): DopeKeyView {
  return { t, sel: false, kind: "key", cel: null, label: "", empty: false, linked: false, synthetic: false, ...over };
}
function row(id: string, kind: DopeRowView["kind"], depth: number, keys: DopeKeyView[] = [], over: Partial<DopeRowView> = {}): DopeRowView {
  return {
    id,
    kind,
    depth,
    name: id,
    detail: "",
    expandable: kind === "group",
    expanded: kind === "group",
    hidden: false,
    hiddenInherited: false,
    locked: false,
    lockedInherited: false,
    selected: false,
    opacity: 1,
    blend: "Normal",
    thumb: null,
    keys,
    cels: [],
    canKeyCels: false,
    ...over,
  };
}

const v0: SheetView = { x0: 0, ppf: 10, scrollY: 0, width: 400, height: 200 };

describe("frame <-> x", () => {
  it("maps frames to column edges and centres and back", () => {
    expect(frameToX(3, v0)).toBe(30);
    expect(frameCenterX(3, v0)).toBe(35);
    expect(xToFrameF(35, v0)).toBe(3.5);
    expect(columnAt(35, v0, 24)).toBe(3);
    expect(columnAt(-50, v0, 24)).toBe(0);
    expect(columnAt(9999, v0, 24)).toBe(24);
  });

  it("honours x0 (panned view)", () => {
    const v = { ...v0, x0: 5 };
    expect(frameToX(5, v)).toBe(0);
    expect(columnAt(25, v, 100)).toBe(7);
  });

  it("converts ticks to fractional frames", () => {
    expect(keyFrame(750, FT)).toBe(3);
    expect(keyFrame(100, FT)).toBe(0.4);
    expect(keyFrame(5, 0)).toBe(5);
  });
});

describe("zoom and pan", () => {
  it("keeps the frame under the cursor fixed while zooming", () => {
    const v = { ...v0, x0: 2 };
    const f = xToFrameF(120, v);
    const z = zoomAt(v, 1.5, 120);
    expect(z.ppf).toBeCloseTo(15);
    expect(xToFrameF(120, z)).toBeCloseTo(f);
  });

  it("clamps the zoom", () => {
    expect(zoomAt(v0, 1000, 0).ppf).toBe(120);
    expect(zoomAt(v0, 0.0001, 0).ppf).toBe(2);
  });

  it("pans so content follows the pointer, within the clip", () => {
    const p = panBy(v0, 50, 0, 5, 24);
    expect(p.x0).toBe(-5);
    expect(panBy(v0, -1e6, 0, 5, 24).x0).toBe(23);
    expect(panBy(v0, 1e6, 0, 5, 24).x0).toBe(-38);
  });

  it("clamps vertical scroll to the content", () => {
    const v = { ...v0, height: 100 };
    expect(panBy(v, 0, -1e6, 10, 24).scrollY).toBe(10 * ROW_H - 100);
    expect(panBy(v, 0, 1e6, 10, 24).scrollY).toBe(0);
    expect(panBy(v, 0, -50, 2, 24).scrollY).toBe(0);
  });

  it("fits the clip across the width", () => {
    const v = fitAll(v0, 24);
    expect(frameToX(0, v)).toBeGreaterThan(0);
    expect(frameToX(25, v)).toBeLessThanOrEqual(v0.width);
    expect(makeView(400, 100, 24).ppf).toBe(v.ppf);
  });

  it("lists the visible frames", () => {
    expect(visibleFrames(v0, 24)).toEqual([0, 24]);
    expect(visibleFrames({ ...v0, x0: 3.5 }, 100)).toEqual([3, 44]);
  });

  it("chooses ruler steps by density", () => {
    expect(rulerStep(40)).toBe(1);
    expect(rulerStep(10)).toBe(5);
    expect(rulerStep(1)).toBe(50);
  });
});

describe("row layout", () => {
  it("maps y to rows with scroll", () => {
    expect(rowAt(0, v0, 5)).toBe(0);
    expect(rowAt(ROW_H, v0, 5)).toBe(1);
    expect(rowAt(ROW_H * 5, v0, 5)).toBe(-1);
    expect(rowAt(0, { ...v0, scrollY: ROW_H * 2 }, 5)).toBe(2);
    expect(rowTop(2, { ...v0, scrollY: 10 })).toBe(2 * ROW_H - 10);
  });
});

describe("hit testing", () => {
  const rows = [
    row("sum", "summary", 0, [key(0), key(750)]),
    row("l:a", "layer", 1, [key(0, { kind: "cel", label: "1", cel: "c1" }), key(750, { kind: "cel", label: "2", cel: "c2" })], { canKeyCels: true }),
    row("l:s", "layer", 1, [key(0, { kind: "cel", synthetic: true })]),
  ];

  it("hits a diamond around its column centre", () => {
    const h = hitTest(rows, frameCenterX(3, v0) + 3, ROW_H / 2, v0, FT, 24)!;
    expect(h).toMatchObject({ row: 0, key: 1, frame: 3 });
    expect(hitTest(rows, frameCenterX(3, v0) + 20, ROW_H / 2, v0, FT, 24)!.key).toBe(-1);
  });

  it("hits a cel cell over its first column only", () => {
    const y = ROW_H * 1.5;
    expect(hitTest(rows, frameToX(3, v0) + 2, y, v0, FT, 24)!.key).toBe(1);
    expect(hitTest(rows, frameToX(5, v0) + 2, y, v0, FT, 24)!.key, "inside the hold bar").toBe(-1);
  });

  it("ignores synthetic cels and misses below the rows", () => {
    expect(hitTest(rows, 2, ROW_H * 2.5, v0, FT, 24)!.key).toBe(-1);
    expect(hitTest(rows, 2, ROW_H * 9, v0, FT, 24)).toBeNull();
  });

  it("prefers the nearest of two close keys", () => {
    const close = [row("sum", "summary", 0, [key(250), key(500)])];
    const v = { ...v0, ppf: 6 };
    const h = hitTest(close, frameCenterX(2, v), ROW_H / 2, v, FT, 24)!;
    expect(h.key).toBe(1);
  });
});

describe("box select", () => {
  const rows = [row("a", "layer", 0, [key(0), key(250), key(1000)]), row("b", "layer", 0, [key(250)])];

  it("collects keys inside the rectangle across rows", () => {
    const r = normRect([frameToX(0, v0), 2], [frameCenterX(1, v0) + 1, ROW_H * 2 - 2]);
    expect(boxPicks(rows, r, v0, FT)).toEqual([
      ["a", 0],
      ["a", 250],
      ["b", 250],
    ]);
  });

  it("limits by rows", () => {
    const r = normRect([0, 2], [400, ROW_H - 2]);
    expect(boxPicks(rows, r, v0, FT).map((p) => p[0])).toEqual(["a", "a", "a"]);
  });

  it("normalises a rectangle dragged up and left", () => {
    expect(normRect([10, 20], [3, 4])).toEqual({ x0: 3, y0: 4, x1: 10, y1: 20 });
  });

  it("skips synthetic keys", () => {
    const r = [row("s", "layer", 0, [key(0, { kind: "cel", synthetic: true })])];
    expect(boxPicks(r, { x0: 0, y0: 0, x1: 400, y1: 40 }, v0, FT)).toEqual([]);
  });
});

describe("dragging keys", () => {
  it("snaps pixels to whole frames", () => {
    expect(dragFrames(24, 10)).toBe(2);
    expect(dragFrames(-26, 10)).toBe(-3);
    expect(dragFrames(4, 10)).toBe(0);
    expect(dragFrames(10, 0)).toBe(0);
  });

  it("clamps the move to the clip like the core does", () => {
    const sel = [key(250), key(1000)];
    expect(clampDragFrames(-10, sel, FT, 6000)).toBe(-1);
    expect(clampDragFrames(100, sel, FT, 6000)).toBe(20);
    expect(clampDragFrames(2, sel, FT, 6000)).toBe(2);
    expect(clampDragFrames(5, [], FT, 6000)).toBe(0);
  });
});

describe("cel spans", () => {
  it("holds each cel to the next key and the last to the clip end", () => {
    const keys = [key(1500, { kind: "cel", label: "3" }), key(0, { kind: "cel", label: "1" }), key(750, { kind: "cel", label: "2", empty: true }), key(1000)];
    const spans = celSpans(keys, FT, 24);
    expect(spans.map((s) => [s.key.label, s.from, s.to])).toEqual([
      ["1", 0, 3],
      ["2", 3, 6],
      ["3", 6, 25],
    ]);
  });

  it("gives equal labels equal colours and brighter when selected", () => {
    expect(celColor("2", false)).toBe(celColor("2", false));
    expect(celColor("2", false)).not.toBe(celColor("3", false));
    expect(celColor("2", true)).not.toBe(celColor("2", false));
    expect(celColor("", false)).toContain("hsl(0");
  });
});

describe("layer drop targets", () => {
  // UI order (front first):
  // 0 sum, 1 G (depth0, group) { 2 mouth, 3 eyes, 4 H (group) { 5 x } }, 6 free, 7 bones
  const rows = [
    row("sum", "summary", 0),
    row("g:G", "group", 0),
    row("l:mouth", "layer", 1),
    row("l:eyes", "layer", 1),
    row("g:H", "group", 1),
    row("l:x", "layer", 2),
    row("l:free", "layer", 0),
    row("bones", "section", 0),
    row("b:root", "bone", 0),
  ];

  it("finds blocks and parents", () => {
    expect(blockEnd(rows, 1)).toBe(6);
    expect(blockEnd(rows, 4)).toBe(6);
    expect(blockEnd(rows, 2)).toBe(3);
    expect(parentOf(rows, 5)).toBe(4);
    expect(parentOf(rows, 2)).toBe(1);
    expect(parentOf(rows, 6)).toBe(-1);
  });

  it("drops above a sibling: later in storage order than the sibling below it", () => {
    // Move `free` above `mouth`: G holds [x-group H, eyes, mouth] front-first -> storage back to front
    // [mouth?]; siblings of G children, UI order: mouth, eyes, H. Above mouth = front-most = last.
    expect(dropTarget(rows, 6, 2, "above")).toEqual({ parent: "g:G", index: 3 });
    // Below eyes = between eyes and H: storage index counts siblings behind it.
    expect(dropTarget(rows, 6, 3, "below")).toEqual({ parent: "g:G", index: 1 });
    // Below x, the only child of H, is H's back-most slot; below the open group H is its front slot.
    expect(dropTarget(rows, 6, 5, "below")).toEqual({ parent: "g:H", index: 0 });
    expect(dropTarget(rows, 6, 4, "below")).toEqual({ parent: "g:H", index: FRONT });
  });

  it("drops into a group at its front", () => {
    expect(dropTarget(rows, 6, 1, "into")).toEqual({ parent: "g:G", index: FRONT });
    expect(dropTarget(rows, 2, 4, "into")).toEqual({ parent: "g:H", index: FRONT });
  });

  it("drops at the top level, excluding the dragged row from the sibling count", () => {
    // Top level UI order: G, free. Move `mouth` above G = front-most overall.
    expect(dropTarget(rows, 2, 1, "above")).toEqual({ parent: null, index: 2 });
    expect(dropTarget(rows, 2, 6, "below")).toEqual({ parent: null, index: 0 });
    // Moving within the same parent: eyes above mouth. Siblings without eyes: mouth, H.
    expect(dropTarget(rows, 3, 2, "above")).toEqual({ parent: "g:G", index: 2 });
  });

  it("below an open group means its front-most child slot", () => {
    expect(dropTarget(rows, 6, 1, "below")).toEqual({ parent: "g:G", index: FRONT });
  });

  it("refuses a group dropped into itself and non-layer rows", () => {
    expect(dropTarget(rows, 1, 3, "above")).toBeNull();
    expect(dropTarget(rows, 1, 1, "into")).toBeNull();
    expect(dropTarget(rows, 7, 2, "above")).toBeNull();
    expect(dropTarget(rows, 2, 8, "above")).toBeNull();
  });

  it("picks the drop zone from the pointer position", () => {
    expect(dropZone(2, "layer")).toBe("above");
    expect(dropZone(ROW_H - 2, "layer")).toBe("below");
    expect(dropZone(ROW_H / 2, "group")).toBe("into");
    expect(dropZone(1, "group")).toBe("above");
    expect(dropZone(ROW_H - 1, "group")).toBe("below");
  });
});
