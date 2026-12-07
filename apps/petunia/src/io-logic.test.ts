import { describe, expect, it } from "vitest";
import type { ImportSummary, RecoveryView, SourceView } from "./api";
import { DEFAULT_EXPORT, clampInt, exportBlocked, importReportLines, normalizeExport, recoveryTitle, reportNeedsDialog, sourceLine } from "./io-logic";

describe("export settings", () => {
  it("clamps numbers and falls back on garbage", () => {
    expect(clampInt("3", 1, 32, 1)).toBe(3);
    expect(clampInt("99", 1, 32, 1)).toBe(32);
    expect(clampInt("0", 1, 32, 1)).toBe(1);
    expect(clampInt("abc", 1, 32, 4)).toBe(4);
    expect(clampInt(2.9, 1, 32, 1)).toBe(2);
    expect(clampInt("", 0, 9, 7)).toBe(7);
  });
  it("drops clips the project no longer has and treats 'all clips' as empty", () => {
    const ids = ["a", "b", "c"];
    expect(normalizeExport({ clips: ["a", "zzz"] }, ids).clips).toEqual(["a"]);
    expect(normalizeExport({ clips: ["a", "b", "c"] }, ids).clips).toEqual([]);
    expect(normalizeExport({ gif_clip: "zzz" }, ids).gif_clip).toBe("");
    expect(normalizeExport({ gif_clip: "b" }, ids).gif_clip).toBe("b");
  });
  it("defaults, layout and file names are sanitised", () => {
    expect(normalizeExport({}, [])).toEqual(DEFAULT_EXPORT);
    expect(normalizeExport({ layout: "weird" as never }, []).layout).toBe("packed");
    expect(normalizeExport({ layout: "grid", scale: 500, padding: -3 }, [])).toMatchObject({ layout: "grid", scale: 32, padding: 0 });
    expect(normalizeExport({ runtime_name: " a/b\\c " }, []).runtime_name).toBe("abc");
  });
  it("blocks exports without clips", () => {
    expect(exportBlocked(0)).toMatch(/no clips/);
    expect(exportBlocked(2)).toBeNull();
  });
});

describe("import report", () => {
  const r: ImportSummary = { source: "assets/source/hero.aseprite", fileName: "hero.aseprite", layers: ["body", "arm / hand"], clips: ["walk"], warnings: ["tilemap layer skipped"], reloaded: false };
  it("lists layers, clips and warnings", () => {
    const { title, lines } = importReportLines(r);
    expect(title).toBe("Imported hero.aseprite");
    expect(lines[0]).toBe("2 layers, 1 clip");
    expect(lines).toContain("Clips: walk");
    expect(lines).toContain("Warning: tilemap layer skipped");
    expect(importReportLines({ ...r, reloaded: true }).title).toBe("Reloaded hero.aseprite");
  });
  it("only warnings open a dialog", () => {
    expect(reportNeedsDialog(r)).toBe(true);
    expect(reportNeedsDialog({ ...r, warnings: [] })).toBe(false);
    expect(reportNeedsDialog(null)).toBe(false);
  });
});

describe("recovery and sources", () => {
  const rv: RecoveryView = { kind: "journal", name: "p", detail: "", canRecover: true };
  it("titles follow what can be done", () => {
    expect(recoveryTitle(rv)).toBe("Recover unsaved changes?");
    expect(recoveryTitle({ ...rv, kind: "untitled" })).toBe("Recover unsaved project?");
    expect(recoveryTitle({ ...rv, canRecover: false })).toMatch(/cannot be recovered/);
  });
  it("source lines show paused and missing files", () => {
    const s: SourceView = { path: "p", name: "hero.aseprite", origin: "/x", live: true, missing: false, error: null };
    expect(sourceLine(s)).toBe("hero.aseprite");
    expect(sourceLine({ ...s, live: false })).toBe("hero.aseprite (paused)");
    expect(sourceLine({ ...s, missing: true })).toBe("hero.aseprite (file not found)");
  });
});
