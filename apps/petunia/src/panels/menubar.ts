import type { ViewModel } from "../api";
import { el } from "../dom";

export interface MenuActions {
  newProject(): void;
  open(): void;
  save(): void;
  saveAs(): void;
  quit(): void;
  undo(): void;
  redo(): void;
  addBone(): void;
  frameAll(): void;
  togglePixelMode(): void;
}

interface Item {
  label: string;
  shortcut?: string;
  run: () => void;
  enabled?: (v: ViewModel) => boolean;
  checked?: (v: ViewModel) => boolean;
  sep?: boolean;
}

export class MenuBar {
  private view: ViewModel | null = null;
  private openMenu: string | null = null;
  private readonly title = el("div", "menu-title");
  private readonly menus: Array<{ name: string; items: Item[]; btn: HTMLElement; pop: HTMLElement }> = [];

  constructor(root: HTMLElement, a: MenuActions) {
    const defs: Record<string, Item[]> = {
      File: [
        { label: "New", run: a.newProject },
        { label: "Open...", shortcut: "Ctrl+O", run: a.open },
        { label: "Save", shortcut: "Ctrl+S", run: a.save },
        { label: "Save As...", shortcut: "Ctrl+Shift+S", run: a.saveAs },
        { label: "", run: () => {}, sep: true },
        { label: "Quit", run: a.quit },
      ],
      Edit: [
        { label: "Undo", shortcut: "Ctrl+Z", run: a.undo, enabled: (v) => v.canUndo },
        { label: "Redo", shortcut: "Ctrl+Shift+Z", run: a.redo, enabled: (v) => v.canRedo },
        { label: "", run: () => {}, sep: true },
        { label: "Add Bone", run: a.addBone, enabled: (v) => v.modal === null },
      ],
      View: [
        { label: "Frame All", shortcut: "Home", run: a.frameAll },
        { label: "Pixel mode", run: a.togglePixelMode, checked: (v) => v.pixelMode },
      ],
    };
    root.append(el("span", "logo", "❀"));
    for (const [name, items] of Object.entries(defs)) {
      const btn = el("button", "menu-btn", name);
      const pop = el("div", "menu-pop");
      pop.hidden = true;
      const wrap = el("div", "menu-wrap");
      wrap.append(btn, pop);
      root.append(wrap);
      btn.addEventListener("pointerdown", (e) => {
        e.stopPropagation();
        this.toggle(name);
      });
      btn.addEventListener("pointerenter", () => {
        if (this.openMenu && this.openMenu !== name) this.toggle(name);
      });
      this.menus.push({ name, items, btn, pop });
    }
    root.append(this.title);
    window.addEventListener("pointerdown", () => this.close());
    window.addEventListener("keydown", (e) => {
      if (e.key === "Escape") this.close();
    });
    window.addEventListener("blur", () => this.close());
  }

  private toggle(name: string): void {
    this.openMenu = this.openMenu === name ? null : name;
    this.sync();
  }

  private close(): void {
    if (this.openMenu === null) return;
    this.openMenu = null;
    this.sync();
  }

  private sync(): void {
    for (const m of this.menus) {
      const open = m.name === this.openMenu;
      m.pop.hidden = !open;
      m.btn.classList.toggle("open", open);
      if (open) this.fill(m);
    }
  }

  private fill(m: { items: Item[]; pop: HTMLElement }): void {
    m.pop.replaceChildren();
    for (const it of m.items) {
      if (it.sep) {
        m.pop.append(el("div", "menu-sep"));
        continue;
      }
      const enabled = !this.view || !it.enabled || it.enabled(this.view);
      const row = el("button", "menu-item");
      row.disabled = !enabled;
      const check = el("span", "check", this.view && it.checked?.(this.view) ? "✓" : "");
      row.append(check, el("span", "lbl", it.label), el("span", "key", it.shortcut ?? ""));
      row.addEventListener("pointerdown", (e) => e.stopPropagation());
      row.addEventListener("click", () => {
        this.openMenu = null;
        this.sync();
        it.run();
      });
      m.pop.append(row);
    }
  }

  update(v: ViewModel): void {
    this.view = v;
    this.title.textContent = v.title;
    if (this.openMenu) this.sync();
  }
}
