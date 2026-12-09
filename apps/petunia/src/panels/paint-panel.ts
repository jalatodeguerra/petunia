// The Paint tab of the properties panel: colour and palettes.
import type { ViewModel } from "../api";
import { el } from "../dom";
import { ColorPanel } from "./color-panel";
import { PalettePanel } from "./palette-panel";
import "./paint.css";

export class PaintPanel {
  readonly root = el("div", "paint-panel");
  private readonly color: ColorPanel;
  private readonly palette: PalettePanel;

  constructor(run: (p: Promise<ViewModel>) => void) {
    this.color = new ColorPanel(run);
    this.palette = new PalettePanel(run);
    const section = (title: string, body: HTMLElement) => {
      const s = el("div", "psection");
      s.append(el("div", "ptitle", title), body);
      return s;
    };
    this.root.append(section("Colour", this.color.root), section("Palette", this.palette.root));
  }

  update(v: ViewModel): void {
    this.color.update(v);
    this.palette.update(v);
  }
}
