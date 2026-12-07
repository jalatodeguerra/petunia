import { isEnabled, type CmdCtx, type Entry } from "../commands";
import { el } from "../dom";
import { icon } from "../icons";
import { filterCommands } from "../logic";

/** Command palette (F3): filterable list of every command; disabled ones are dimmed. */
export class Palette {
  private readonly back = el("div", "pal-back");
  private readonly input = el("input", "pal-input");
  private readonly list = el("div", "pal-list");
  private cmds: Entry[] = [];
  private shown: Entry[] = [];
  private sel = 0;
  private ctx: CmdCtx = { view: null, mode: "setup" };

  constructor(root: HTMLElement) {
    this.back.hidden = true;
    const box = el("div", "pal");
    const head = el("div", "pal-head");
    this.input.type = "text";
    this.input.placeholder = "Type a command";
    this.input.spellcheck = false;
    this.input.setAttribute("aria-label", "Search commands");
    const esc = el("span", "kbd mono", "Esc");
    head.append(icon("search", 16), this.input, esc);
    box.append(head, this.list);
    this.back.append(box);
    root.append(this.back);

    this.back.addEventListener("pointerdown", (e) => {
      e.stopPropagation();
      if (e.target === this.back) this.close();
    });
    this.input.addEventListener("input", () => {
      this.sel = 0;
      this.render();
    });
    this.input.addEventListener("keydown", (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        this.close();
      } else if (e.key === "Enter") {
        e.preventDefault();
        this.runSelected();
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const n = this.shown.length;
        if (n) this.sel = (this.sel + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
        this.render();
      }
    });
  }

  get isOpen(): boolean {
    return !this.back.hidden;
  }

  setCommands(cmds: Entry[]): void {
    this.cmds = cmds;
  }

  setContext(ctx: CmdCtx): void {
    this.ctx = ctx;
    if (this.isOpen) this.render();
  }

  open(): void {
    this.back.hidden = false;
    this.input.value = "";
    this.sel = 0;
    this.render();
    this.input.focus();
  }

  close(): void {
    if (!this.isOpen) return;
    this.back.hidden = true;
    this.input.blur();
  }

  private runSelected(): void {
    const e = this.shown[this.sel];
    if (!e || !isEnabled(e, this.ctx)) return;
    this.close();
    e.run?.();
  }

  private render(): void {
    this.shown = filterCommands(this.cmds, this.input.value);
    this.list.replaceChildren();
    if (this.shown.length === 0) this.list.append(el("div", "pal-empty", "No matching commands"));
    this.shown.forEach((e, i) => {
      const on = isEnabled(e, this.ctx);
      const row = el("button", `pal-row${i === this.sel ? " sel" : ""}${on ? "" : " off"}`);
      row.type = "button";
      row.setAttribute("aria-disabled", String(!on));
      row.append(el("span", "grow", e.label), el("span", "dim small", e.group), el("span", "mono dim small key", e.key ?? ""));
      row.addEventListener("pointerdown", (ev) => ev.stopPropagation());
      row.addEventListener("pointerenter", () => {
        if (this.sel !== i) {
          this.sel = i;
          this.list.querySelector(".pal-row.sel")?.classList.remove("sel");
          row.classList.add("sel");
        }
      });
      row.addEventListener("click", () => {
        this.sel = i;
        this.runSelected();
      });
      this.list.append(row);
      if (i === this.sel) row.scrollIntoView({ block: "nearest" });
    });
  }
}
