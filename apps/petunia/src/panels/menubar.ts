import type { ProjectKind, ViewModel } from "../api";
import { MENU_NAMES, buildMenus, isEnabled, type Actions, type Entry, type MenuItem } from "../commands";
import { el } from "../dom";
import { LOGO_SVG } from "../icons";
import { PROJECT_LABEL, documentTitle, type Mode } from "../logic";

export class MenuBar {
  private view: ViewModel | null = null;
  private mode: Mode = "setup";
  private openMenu: string | null = null;
  private readonly title = el("div", "menu-title");
  private readonly seg = el("div", "seg seg-sm");
  private readonly segBtns = new Map<ProjectKind, HTMLButtonElement>();
  private readonly menus: Array<{ name: string; items: MenuItem[]; btn: HTMLElement; pop: HTMLElement }> = [];

  constructor(root: HTMLElement, actions: Actions) {
    const defs = buildMenus(actions);
    const logo = el("div", "logo");
    logo.innerHTML = LOGO_SVG;
    root.append(logo);
    for (const name of MENU_NAMES) {
      const btn = el("button", "menu-btn", name);
      btn.type = "button";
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
      this.menus.push({ name, items: defs[name], btn, pop });
    }
    root.append(this.title, el("span", "menu-dim", "Project"));
    this.seg.setAttribute("role", "group");
    this.seg.setAttribute("aria-label", "Project type");
    for (const k of ["2d", "3d", "mixed"] as const) {
      const b = el("button", "seg-btn", PROJECT_LABEL[k]);
      b.type = "button";
      b.title = `Project type: ${PROJECT_LABEL[k]} (undoable)`;
      b.addEventListener("click", () => actions.setProjectType(k));
      this.segBtns.set(k, b);
      this.seg.append(b);
    }
    root.append(this.seg);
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

  private fill(m: { items: MenuItem[]; pop: HTMLElement }): void {
    m.pop.replaceChildren();
    const ctx = { view: this.view, mode: this.mode };
    for (const it of m.items) {
      if (it === "sep") {
        m.pop.append(el("div", "menu-sep"));
        continue;
      }
      const e: Entry = it;
      const row = el("button", "menu-item");
      row.type = "button";
      row.disabled = !isEnabled(e, ctx);
      const check = el("span", "check");
      if (e.checked?.(ctx)) check.textContent = "\u2713";
      row.append(check, el("span", "lbl", e.label), el("span", "key", e.key ?? ""));
      row.addEventListener("pointerdown", (ev) => ev.stopPropagation());
      row.addEventListener("click", () => {
        this.openMenu = null;
        this.sync();
        e.run?.();
      });
      m.pop.append(row);
    }
  }

  update(v: ViewModel, mode: Mode): void {
    this.view = v;
    this.mode = mode;
    this.title.textContent = documentTitle(v);
    for (const [k, b] of this.segBtns) {
      b.classList.toggle("on", v.projectType === k);
      b.disabled = v.modal !== null;
    }
    if (this.openMenu) this.sync();
  }
}
