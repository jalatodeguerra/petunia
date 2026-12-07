export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls = "",
  text?: string,
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** Re-render guard: true when `sig` differs from the previous call. */
export class Memo {
  private last: string | null = null;
  changed(sig: string): boolean {
    if (sig === this.last) return false;
    this.last = sig;
    return true;
  }
}

export function button(cls: string, label: string, opts: { title?: string; disabled?: boolean } = {}): HTMLButtonElement {
  const b = el("button", cls, label);
  b.type = "button";
  if (opts.title) b.title = opts.title;
  if (opts.disabled) b.disabled = true;
  return b;
}
