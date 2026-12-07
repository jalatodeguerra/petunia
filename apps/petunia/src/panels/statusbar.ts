import type { ViewModel } from "../api";
import { el } from "../dom";

export class StatusBar {
  private readonly left = el("span", "status-text");
  private readonly right = el("span", "status-right");
  constructor(root: HTMLElement) {
    root.append(this.left, this.right);
  }
  update(v: ViewModel): void {
    this.left.textContent = v.status;
    const parts: string[] = [];
    if (v.readOnly) parts.push(`Read-only: ${v.readOnly}`);
    if (v.pixelMode) parts.push("Pixel mode");
    if (v.dirty) parts.push("Unsaved");
    this.right.textContent = parts.join("  |  ");
  }
}
