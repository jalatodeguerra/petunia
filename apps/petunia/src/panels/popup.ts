// A small popup menu at a screen position; closes on outside click or Escape.
import { el } from "../dom";

export interface PopupItem {
  label: string;
  hint?: string;
  disabled?: boolean;
  separator?: boolean;
  run?: () => void;
}

export function popup(x: number, y: number, title: string, items: PopupItem[]): void {
  document.querySelectorAll(".popup-menu").forEach((n) => n.remove());
  const menu = el("div", "popup-menu");
  menu.setAttribute("role", "menu");
  if (title) menu.append(el("div", "popup-title", title));
  const close = () => {
    menu.remove();
    window.removeEventListener("pointerdown", outside, true);
    window.removeEventListener("keydown", key, true);
  };
  const outside = (e: Event) => {
    if (!menu.contains(e.target as Node)) close();
  };
  const key = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      close();
    }
  };
  for (const it of items) {
    if (it.separator) {
      menu.append(el("div", "popup-sep"));
      continue;
    }
    const row = el("button", "popup-item");
    row.type = "button";
    row.disabled = !!it.disabled;
    row.append(el("span", "grow", it.label));
    if (it.hint) row.append(el("span", "dim small", it.hint));
    row.addEventListener("click", () => {
      close();
      it.run?.();
    });
    menu.append(row);
  }
  document.body.append(menu);
  const r = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(4, Math.min(x, window.innerWidth - r.width - 4))}px`;
  menu.style.top = `${Math.max(4, Math.min(y, window.innerHeight - r.height - 4))}px`;
  window.addEventListener("pointerdown", outside, true);
  window.addEventListener("keydown", key, true);
}
