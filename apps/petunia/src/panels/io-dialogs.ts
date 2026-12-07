// Dialogs of the import / live reload / export / recovery workflow. The logic lives in
// ../io-logic.ts (pure) and in Rust; these only build DOM and report choices.
import type { ClipItem, ExportKind, ExportSettings, ImportSummary, RecoveryView, ViewModel } from "../api";
import { button, el } from "../dom";
import { EXPORT_TITLE, clampInt, exportBlocked, importReportLines, normalizeExport, recoveryTitle, sourceLine } from "../io-logic";

interface Shell {
  back: HTMLElement;
  box: HTMLElement;
  body: HTMLElement;
  btns: HTMLElement;
  close: () => void;
}

/** A modal frame in the existing dialog style. `onCancel` runs on Escape and backdrop click. */
function frame(title: string, onCancel: () => void): Shell {
  const back = el("div", "modal-back");
  const box = el("div", "modal wide");
  const body = el("div", "modal-body");
  const btns = el("div", "modal-btns");
  const close = () => {
    window.removeEventListener("keydown", onKey, true);
    back.remove();
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      close();
      onCancel();
    }
  };
  window.addEventListener("keydown", onKey, true);
  back.addEventListener("pointerdown", (e) => {
    if (e.target === back) {
      close();
      onCancel();
    }
  });
  box.append(el("div", "modal-title", title), body, btns);
  back.append(box);
  document.body.append(back);
  return { back, box, body, btns, close };
}

export function messageDialog(title: string, message: string): Promise<void> {
  return new Promise((resolve) => {
    const f = frame(title, resolve);
    f.body.append(el("div", "modal-msg", message));
    const ok = button("btn primary", "OK");
    ok.addEventListener("click", () => {
      f.close();
      resolve();
    });
    f.btns.append(ok);
    ok.focus();
  });
}

export function importReportDialog(r: ImportSummary): Promise<void> {
  return new Promise((resolve) => {
    const { title, lines } = importReportLines(r);
    const f = frame(title, resolve);
    const list = el("div", "report");
    for (const l of lines) list.append(el("div", l.startsWith("Warning") ? "warn" : "", l));
    f.body.append(list);
    const ok = button("btn primary", "OK");
    ok.addEventListener("click", () => {
      f.close();
      resolve();
    });
    f.btns.append(ok);
    ok.focus();
  });
}

function row(label: string, control: HTMLElement): HTMLElement {
  const r = el("label", "form-row");
  r.append(el("span", "lbl", label), control);
  return r;
}

function numberInput(value: number, min: number, max: number): HTMLInputElement {
  const i = el("input", "num");
  i.type = "number";
  i.min = String(min);
  i.max = String(max);
  i.value = String(value);
  return i;
}

function checkbox(checked: boolean): HTMLInputElement {
  const c = el("input");
  c.type = "checkbox";
  c.checked = checked;
  return c;
}

/** The options dialog of one export kind. Resolves with the chosen settings, or null on cancel. */
export function exportDialog(kind: ExportKind, clips: ClipItem[], saved: ExportSettings): Promise<ExportSettings | null> {
  return new Promise((resolve) => {
    const f = frame(EXPORT_TITLE[kind], () => resolve(null));
    const ids = clips.map((c) => c.id);
    const s = normalizeExport(saved, ids);
    const blocked = exportBlocked(clips.length);
    if (blocked) {
      f.body.append(el("div", "modal-msg", blocked));
      const ok = button("btn primary", "OK");
      ok.addEventListener("click", () => {
        f.close();
        resolve(null);
      });
      f.btns.append(ok);
      return;
    }
    const picked = new Set(s.clips.length === 0 ? ids : s.clips);
    const clipBoxes: Array<[string, HTMLInputElement]> = [];
    let gifClip: HTMLSelectElement | null = null;
    if (kind === "gif") {
      gifClip = el("select");
      gifClip.append(new Option("All clips (one GIF each)", ""));
      for (const c of clips) gifClip.append(new Option(`${c.name} (${c.frames} frames)`, c.id));
      gifClip.value = s.gif_clip;
      f.body.append(row("Clip", gifClip));
    } else {
      const list = el("div", "clip-list");
      for (const c of clips) {
        const cb = checkbox(picked.has(c.id));
        clipBoxes.push([c.id, cb]);
        const l = el("label", "clip-item");
        l.append(cb, el("span", "", `${c.name} (${c.frames} frames, ${Math.round(c.fps * 100) / 100} fps)`));
        list.append(l);
      }
      f.body.append(row("Clips", list));
    }

    const layout = el("select");
    layout.append(new Option("Packed (trimmed, smallest)", "packed"), new Option("Grid (equal cells)", "grid"));
    layout.value = s.layout;
    const columns = numberInput(s.columns, 0, 1024);
    columns.title = "0 picks a near-square grid";
    const scale = numberInput(kind === "gif" ? s.gif_scale : s.scale, 1, 32);
    scale.title = "Integer nearest-neighbour upscale";
    const padding = numberInput(s.padding, 0, 64);
    const trim = checkbox(s.trim);
    const name = el("input");
    name.type = "text";
    name.placeholder = "project name";
    name.value = s.runtime_name;
    const boneIds = checkbox(s.runtime_bone_ids);

    if (kind === "sheet") {
      f.body.append(row("Layout", layout), row("Grid columns", columns), row("Padding", padding), row("Trim transparent edges", trim));
      const sync = () => {
        columns.disabled = layout.value !== "grid";
        trim.disabled = layout.value === "grid";
      };
      layout.addEventListener("change", sync);
      sync();
    }
    if (kind !== "runtime") f.body.append(row("Scale", scale));
    if (kind === "runtime") f.body.append(row("File name", name), row("Include bone IDs (hot reload)", boneIds));

    const cancel = button("btn", "Cancel");
    const go = button("btn primary", "Export...");
    cancel.addEventListener("click", () => {
      f.close();
      resolve(null);
    });
    go.addEventListener("click", () => {
      const chosen = clipBoxes.filter(([, b]) => b.checked).map(([id]) => id);
      const out = normalizeExport(
        {
          ...s,
          clips: chosen,
          layout: layout.value as "packed" | "grid",
          columns: clampInt(columns.value, 0, 1024, 0),
          scale: clampInt(scale.value, 1, 32, 1),
          gif_scale: clampInt(scale.value, 1, 32, 1),
          padding: clampInt(padding.value, 0, 64, 1),
          trim: trim.checked,
          gif_clip: gifClip?.value ?? "",
          runtime_name: name.value,
          runtime_bone_ids: boneIds.checked,
        },
        ids,
      );
      if (kind !== "gif" && clipBoxes.length > 0 && chosen.length === 0) {
        f.body.querySelector(".form-error")?.remove();
        f.body.append(el("div", "form-error", "Pick at least one clip."));
        return;
      }
      // A GIF export keeps the sheet scale untouched, and the other way round.
      if (kind === "gif") out.scale = s.scale;
      else out.gif_scale = s.gif_scale;
      f.close();
      resolve(out);
    });
    f.btns.append(cancel, go);
    go.focus();
  });
}

/** The recovery question. Resolves with what the user chose. */
export function recoveryDialog(r: RecoveryView): Promise<"recover" | "discard" | "keep"> {
  return new Promise((resolve) => {
    const f = frame(recoveryTitle(r), () => resolve(r.canRecover ? "discard" : "keep"));
    f.body.append(el("div", "modal-msg", `${r.name}\n\n${r.detail}`));
    const finish = (v: "recover" | "discard" | "keep") => {
      f.close();
      resolve(v);
    };
    if (r.canRecover) {
      const rec = button("btn primary", "Recover unsaved changes");
      const dis = button("btn", "Discard");
      rec.addEventListener("click", () => finish("recover"));
      dis.addEventListener("click", () => finish("discard"));
      f.btns.append(dis, rec);
      rec.focus();
    } else {
      const keep = button("btn", "Keep the file and continue");
      keep.title = "Autosave stays off for this session so the journal is not overwritten";
      const dis = button("btn primary", "Discard");
      keep.addEventListener("click", () => finish("keep"));
      dis.addEventListener("click", () => finish("discard"));
      f.btns.append(keep, dis);
      dis.focus();
    }
  });
}

/** The live-reload list: one row per imported file with a pause toggle and Reload now. */
export class SourcesDialog {
  private shell: Shell | null = null;
  constructor(private readonly actions: { setLive(path: string, live: boolean): void; reload(path: string): void }) {}

  get isOpen(): boolean {
    return this.shell !== null;
  }

  open(v: ViewModel): void {
    if (this.shell) return;
    this.shell = frame("Live reload sources", () => (this.shell = null));
    const done = button("btn primary", "Close");
    done.addEventListener("click", () => this.close());
    this.shell.btns.append(done);
    this.update(v);
  }

  private close(): void {
    this.shell?.close();
    this.shell = null;
  }

  update(v: ViewModel): void {
    const sh = this.shell;
    if (!sh) return;
    sh.body.replaceChildren();
    if (v.sources.length === 0) {
      sh.body.append(el("div", "modal-msg", "No imported files yet. Use File > Import Aseprite."));
      return;
    }
    sh.body.append(el("div", "dim", "Changes saved to these files in Aseprite are applied to the project automatically."));
    for (const s of v.sources) {
      const r = el("div", "source-row");
      const info = el("div", "source-info");
      info.append(el("div", "strong", sourceLine(s)), el("div", "dim mono", s.origin));
      if (s.error) info.append(el("div", "warn", s.error));
      const live = button("tgl small" + (s.live ? " on" : ""), s.live ? "Live" : "Paused", { title: "Pause or resume live reload of this file" });
      live.addEventListener("click", () => this.actions.setLive(s.path, !s.live));
      const reload = button("btn small", "Reload now", { disabled: s.missing });
      reload.addEventListener("click", () => this.actions.reload(s.path));
      r.append(info, live, reload);
      sh.body.append(r);
    }
  }
}
