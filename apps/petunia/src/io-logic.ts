// Pure logic of the import/export/recovery dialogs (no DOM). Unit-tested in io-logic.test.ts.
import type { ExportKind, ExportSettings, ImportSummary, RecoveryView, SourceView } from "./api";

export const EXPORT_TITLE: Record<ExportKind, string> = {
  sheet: "Export sprite sheet",
  gif: "Export GIF animations",
  runtime: "Export runtime JSON",
};

/** Integer from user text, clamped; `fallback` for anything that is not a number. */
export function clampInt(v: string | number, min: number, max: number, fallback: number): number {
  const n = typeof v === "number" ? v : Number.parseInt(v.trim(), 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, Math.trunc(n)));
}

export const DEFAULT_EXPORT: ExportSettings = {
  clips: [],
  layout: "packed",
  columns: 0,
  scale: 1,
  padding: 1,
  trim: true,
  gif_clip: "",
  gif_scale: 1,
  runtime_name: "",
  runtime_bone_ids: false,
  last_dir: "",
};

/** Settings as the dialog edits them: clip ids the project no longer has are dropped, numbers clamped. */
export function normalizeExport(s: Partial<ExportSettings>, clipIds: readonly string[]): ExportSettings {
  const d = DEFAULT_EXPORT;
  const known = new Set(clipIds);
  const clips = (s.clips ?? d.clips).filter((c) => known.has(c));
  return {
    clips: clips.length === clipIds.length ? [] : clips,
    layout: s.layout === "grid" ? "grid" : "packed",
    columns: clampInt(s.columns ?? d.columns, 0, 1024, d.columns),
    scale: clampInt(s.scale ?? d.scale, 1, 32, d.scale),
    padding: clampInt(s.padding ?? d.padding, 0, 64, d.padding),
    trim: s.trim ?? d.trim,
    gif_clip: known.has(s.gif_clip ?? "") ? (s.gif_clip as string) : "",
    gif_scale: clampInt(s.gif_scale ?? d.gif_scale, 1, 32, d.gif_scale),
    runtime_name: (s.runtime_name ?? "").replace(/[\\/]/g, "").trim(),
    runtime_bone_ids: s.runtime_bone_ids ?? d.runtime_bone_ids,
    last_dir: s.last_dir ?? "",
  };
}

/** Whether the export can run: the project needs at least one clip. */
export function exportBlocked(clipCount: number): string | null {
  if (clipCount === 0) return "The project has no clips to export. Make one in Animate mode or import an Aseprite file with tags.";
  return null;
}

/** Title and body lines of the import report dialog. */
export function importReportLines(r: ImportSummary): { title: string; lines: string[] } {
  const title = r.reloaded ? `Reloaded ${r.fileName}` : `Imported ${r.fileName}`;
  const lines: string[] = [];
  lines.push(`${r.layers.length} layer${r.layers.length === 1 ? "" : "s"}, ${r.clips.length} clip${r.clips.length === 1 ? "" : "s"}`);
  if (r.clips.length > 0) lines.push(`Clips: ${r.clips.join(", ")}`);
  if (r.layers.length > 0) lines.push(`Layers: ${r.layers.join(", ")}`);
  for (const w of r.warnings) lines.push(`Warning: ${w}`);
  return { title, lines };
}

/** The report is a dialog only when there is something to read; otherwise the status bar says it. */
export function reportNeedsDialog(r: ImportSummary | null): boolean {
  return r !== null && r.warnings.length > 0;
}

export function recoveryTitle(r: RecoveryView): string {
  if (!r.canRecover) return "Unsaved changes cannot be recovered";
  return r.kind === "untitled" ? "Recover unsaved project?" : "Recover unsaved changes?";
}

/** One line per live-reload source for the dialog. */
export function sourceLine(s: SourceView): string {
  if (s.missing) return `${s.name} (file not found)`;
  return s.live ? `${s.name}` : `${s.name} (paused)`;
}
