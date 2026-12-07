import type { ViewModel } from "../api";
import { el } from "../dom";
import { MODE_ACCENT, MODE_LABEL, STATUS_HINT, type Mode } from "../logic";

export class StatusBar {
  private readonly dot = el("span", "mode-dot");
  private readonly modeLabel = el("span", "");
  private readonly hint = el("span", "hint");
  private readonly msg = el("span", "msg");
  private readonly counts = el("span", "");
  private readonly saved = el("span", "");
  private readonly shell = el("span", "", "Tauri + three.js");
  constructor(root: HTMLElement) {
    const m = el("span", "mode");
    m.append(this.dot, this.modeLabel);
    root.append(m, this.hint, this.msg, el("span", "grow"), this.counts, this.saved, this.shell);
  }
  update(v: ViewModel, mode: Mode): void {
    this.dot.style.background = MODE_ACCENT[mode];
    this.modeLabel.textContent = `${MODE_LABEL[mode]} mode`;
    // A running operator owns the hint area (its live numbers matter more than key hints).
    this.hint.textContent = v.modal ? "" : STATUS_HINT[mode];
    this.hint.hidden = v.modal !== null;
    this.msg.textContent = v.status;
    this.msg.classList.toggle("modal", v.modal !== null);
    this.counts.textContent = `${v.boneCount} bones · ${v.slotCount} slots`;
    const ro = v.readOnly ? `Read-only: ${v.readOnly} · ` : "";
    this.saved.textContent = `${ro}${v.dirty ? "Unsaved" : "Saved"}`;
    this.saved.classList.toggle("unsaved", v.dirty);
  }
}
