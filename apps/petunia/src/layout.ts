import { el } from "./dom";

export interface Areas {
  root: HTMLElement;
  menubar: HTMLElement;
  modebar: HTMLElement;
  vpHeader: HTMLElement;
  /** Position:relative frame; overlays (tool shelf, placeholders) are siblings of `viewport`. */
  vpFrame: HTMLElement;
  /** The three.js host and the coordinate origin for input. */
  viewport: HTMLElement;
  outliner: HTMLElement;
  properties: HTMLElement;
  bottomHead: HTMLElement;
  bottomBody: HTMLElement;
  statusbar: HTMLElement;
}

/** Make `handle` resize `target` along an axis. `sign` flips drag direction. */
export function splitter(
  handle: HTMLElement,
  target: HTMLElement,
  axis: "x" | "y",
  sign: 1 | -1,
  min: number,
  max: () => number,
): void {
  handle.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    const start = axis === "x" ? e.clientX : e.clientY;
    const startSize = axis === "x" ? target.offsetWidth : target.offsetHeight;
    handle.classList.add("active");
    const move = (m: PointerEvent) => {
      const d = ((axis === "x" ? m.clientX : m.clientY) - start) * sign;
      const size = Math.max(min, Math.min(max(), startSize + d));
      target.style[axis === "x" ? "width" : "height"] = `${size}px`;
    };
    const up = () => {
      handle.classList.remove("active");
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  });
}

export function buildLayout(root: HTMLElement): Areas {
  root.replaceChildren();
  const menubar = el("div", "menubar");
  const modebar = el("div", "modebar");
  const main = el("div", "main");
  const statusbar = el("div", "statusbar");

  // viewport column
  const vcol = el("div", "vcol");
  const vpHeader = el("div", "vp-head");
  const vpFrame = el("div", "vp-frame");
  const viewport = el("div", "viewport");
  vpFrame.append(viewport, el("div", "vp-ring"));
  vcol.append(vpHeader, vpFrame);

  // right column: outliner over properties
  const rcol = el("div", "rcol");
  const outlinerPane = el("div", "pane outliner-pane");
  const outliner = el("div", "pane-fill");
  outlinerPane.append(outliner);
  outlinerPane.style.height = "250px";
  const propsPane = el("div", "pane props-pane");
  const properties = el("div", "pane-fill");
  propsPane.append(properties);
  const splitOP = el("div", "splitter h");
  rcol.append(outlinerPane, splitOP, propsPane);
  rcol.style.width = "330px";

  const splitV = el("div", "splitter v");
  main.append(vcol, splitV, rcol);

  // bottom panel
  const bottom = el("div", "bottom");
  const bottomHead = el("div", "bottom-head");
  const bottomBody = el("div", "bottom-body");
  bottom.append(bottomHead, bottomBody);
  bottom.style.height = "236px";
  const splitH = el("div", "splitter h");

  splitter(splitV, rcol, "x", -1, 220, () => main.clientWidth - 360);
  splitter(splitOP, outlinerPane, "y", 1, 90, () => rcol.clientHeight - 140);
  splitter(splitH, bottom, "y", -1, 70, () => root.clientHeight - 30 - 40 - 24 - 140);

  root.append(menubar, modebar, main, splitH, bottom, statusbar);
  return { root, menubar, modebar, vpHeader, vpFrame, viewport, outliner, properties, bottomHead, bottomBody, statusbar };
}
