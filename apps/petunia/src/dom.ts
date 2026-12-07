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

/** Collapsible section with a Blender-style header. */
export function section(title: string, open = true): { root: HTMLElement; body: HTMLElement } {
  const root = el("div", "section");
  const head = el("div", "section-head");
  const arrow = el("span", "arrow", open ? "▾" : "▸");
  head.append(arrow, el("span", "", title));
  const body = el("div", "section-body");
  body.hidden = !open;
  head.addEventListener("click", () => {
    body.hidden = !body.hidden;
    arrow.textContent = body.hidden ? "▸" : "▾";
  });
  root.append(head, body);
  return { root, body };
}
