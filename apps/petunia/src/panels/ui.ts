// Small DOM helpers shared by the P2 panels.
import { button, el } from "../dom";
import { icon } from "../icons";

/** A labelled section with a header (title and actions) and a body. */
export function section(title: string, actions: HTMLElement[] = []): { root: HTMLElement; head: HTMLElement; body: HTMLElement } {
  const root = el("div", "psec");
  const head = el("div", "psec-head");
  head.append(el("span", "grow strong", title), ...actions);
  const body = el("div", "psec-body");
  root.append(head, body);
  return { root, head, body };
}

export function smallButton(label: string, title: string, onClick: () => void): HTMLButtonElement {
  const b = button("sbtn", label, { title });
  b.addEventListener("click", () => {
    onClick();
    b.blur();
  });
  return b;
}

export function iconButton(name: Parameters<typeof icon>[0], title: string, onClick: () => void): HTMLButtonElement {
  const b = button("ibtn", "", { title });
  b.append(icon(name, 13));
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    onClick();
    b.blur();
  });
  return b;
}

/** A text input that commits on Enter or blur and cancels on Escape. */
export function textInput(cls: string, commit: (v: string) => void): HTMLInputElement {
  const i = el("input", cls);
  i.type = "text";
  i.spellcheck = false;
  let cancelled = false;
  i.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") i.blur();
    else if (e.key === "Escape") {
      cancelled = true;
      i.blur();
    }
  });
  i.addEventListener("blur", () => {
    if (!cancelled && i.value !== i.defaultValue) commit(i.value);
    cancelled = false;
  });
  return i;
}

/** Set an input's value unless the user is typing in it. */
export function setIfIdle(i: HTMLInputElement | HTMLSelectElement, v: string): void {
  if (document.activeElement !== i && i.value !== v) {
    i.value = v;
    if (i instanceof HTMLInputElement) i.defaultValue = v;
  }
}

export function fillSelect(sel: HTMLSelectElement, options: { value: string; label: string }[], value: string): void {
  const sig = JSON.stringify(options);
  if (sel.dataset.sig !== sig) {
    sel.dataset.sig = sig;
    sel.replaceChildren(
      ...options.map((o) => {
        const n = el("option", "", o.label);
        n.value = o.value;
        return n;
      }),
    );
  }
  if (document.activeElement !== sel) sel.value = value;
}
