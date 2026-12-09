// Palette panel of Paint mode: the project's palettes (data in the document, every edit undoable),
// their colours (click picks the foreground, Shift-click the background), add and remove, and
// load and save of .gpl and JSON palette files.
import type { ViewModel } from "../api";
import { Memo, button, el } from "../dom";
import { paintApi, type PaletteView, type Rgba } from "../paint-api";
import "./paint.css";
import { formatHex } from "./color-math";

const css = (c: readonly number[]) => `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${(c[3] ?? 255) / 255})`;

export class PalettePanel {
  readonly root = el("div", "palette-panel");
  private readonly select = el("select", "psel");
  private readonly grid = el("div", "pgrid");
  private readonly name = el("input", "pname");
  private readonly memo = new Memo();
  private view: { palettes: PaletteView[]; palette: number; fg: Rgba } | null = null;
  private chosen = -1;
  private renaming = false;

  constructor(private readonly run: (p: Promise<ViewModel>) => void) {
    this.name.type = "text";
    this.name.spellcheck = false;
    this.name.title = "Palette name";
    const row1 = el("div", "prow");
    row1.append(this.select);
    const row2 = el("div", "prow");
    const act = (label: string, title: string, fn: () => void) => {
      const b = button("sbtn", label, { title });
      b.addEventListener("click", () => {
        fn();
        b.blur();
      });
      return b;
    };
    row2.append(
      act("New", "New empty palette", () => this.run(paintApi.paletteNew("Palette", false))),
      act("From recent", "New palette from the recent colours", () => this.run(paintApi.paletteNew("Recent", true))),
      act("Delete", "Delete this palette", () => {
        const i = this.view?.palette ?? -1;
        if (i >= 0) this.run(paintApi.paletteRemove(i));
      }),
    );
    const row3 = el("div", "prow");
    row3.append(
      act("Add colour", "Add the foreground colour to the palette", () => {
        const v = this.view;
        if (v && v.palette >= 0) this.run(paintApi.paletteAddColor(v.palette, v.fg));
      }),
      act("Remove colour", "Remove the selected palette colour", () => {
        const v = this.view;
        if (v && v.palette >= 0 && this.chosen >= 0) {
          this.run(paintApi.paletteRemoveColor(v.palette, this.chosen));
          this.chosen = -1;
        }
      }),
    );
    const row4 = el("div", "prow");
    row4.append(
      act("Load...", "Load a palette from a .gpl or JSON file", () => this.run(paintApi.paletteImport())),
      act("Save...", "Save this palette as .gpl or JSON", () => {
        const i = this.view?.palette ?? -1;
        if (i >= 0) this.run(paintApi.paletteExport(i));
      }),
    );
    this.root.append(row1, this.name, this.grid, row3, row2, row4);

    this.select.addEventListener("change", () => this.run(paintApi.paletteSelect(Number(this.select.value))));
    this.name.addEventListener("focus", () => (this.renaming = true));
    this.name.addEventListener("blur", () => {
      this.renaming = false;
      const i = this.view?.palette ?? -1;
      const p = this.view?.palettes[i];
      if (p && this.name.value.trim() && this.name.value !== p.name) this.run(paintApi.paletteRename(i, this.name.value));
    });
    this.name.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter" || e.key === "Escape") this.name.blur();
    });
  }

  update(v: ViewModel): void {
    const p = v.paint;
    this.view = { palettes: p.palettes, palette: p.palette, fg: p.foreground };
    if (!this.memo.changed(JSON.stringify([p.palettes, p.palette, this.chosen]))) return;
    this.select.replaceChildren();
    p.palettes.forEach((pal, i) => {
      const o = el("option", "", pal.name);
      o.value = String(i);
      this.select.append(o);
    });
    if (p.palettes.length === 0) {
      const o = el("option", "", "No palettes");
      o.value = "-1";
      this.select.append(o);
    }
    this.select.value = String(p.palette);
    if (!this.renaming) this.name.value = p.palettes[p.palette]?.name ?? "";
    this.name.disabled = p.palettes.length === 0;
    this.grid.replaceChildren();
    const pal = p.palettes[p.palette];
    if (!pal) {
      this.grid.append(el("div", "dim", "Create a palette, or load one from a .gpl or JSON file."));
      return;
    }
    pal.colors.forEach((c, i) => {
      const b = button(`sw small${i === this.chosen ? " on" : ""}`, "", { title: `${formatHex(c)} (click: foreground, Shift-click: background)` });
      b.style.setProperty("--c", css(c));
      b.addEventListener("click", (e) => {
        this.chosen = i;
        this.run(paintApi.palettePick(p.palette, i, e.shiftKey));
      });
      this.grid.append(b);
    });
    if (pal.colors.length === 0) this.grid.append(el("div", "dim", "Empty. Add the foreground colour."));
  }
}
