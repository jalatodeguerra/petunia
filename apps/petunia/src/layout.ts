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
  onEnd?: (size: number) => void,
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
      onEnd?.(axis === "x" ? target.offsetWidth : target.offsetHeight);
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  });
}

/** Layout sizes and collapse flags, kept between sessions (UI state, never in the document). */
const STORE = "petunia.layout.v1";
interface Saved {
  rcolW?: number;
  outlinerH?: number;
  bottomH?: number;
  outlinerCollapsed?: boolean;
  propsCollapsed?: boolean;
}
function loadSaved(): Saved {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(STORE) ?? "{}");
    return v && typeof v === "object" ? (v as Saved) : {};
  } catch {
    return {};
  }
}
function save(patch: Saved): void {
  try {
    localStorage.setItem(STORE, JSON.stringify({ ...loadSaved(), ...patch }));
  } catch {
    /* storage unavailable: sizes just reset next time */
  }
}
const px = (v: number | undefined, d: number) => `${typeof v === "number" && v > 0 ? v : d}px`;

/** A collapsible header strip for a right-column pane. */
function paneHeader(title: string, onToggle: () => void): { root: HTMLButtonElement; set(collapsed: boolean): void } {
  const root = document.createElement("button");
  root.type = "button";
  root.className = "rhead";
  const arrow = el("span", "arrow open");
  arrow.innerHTML =
    '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9 18 6-6-6-6"/></svg>';
  root.append(arrow, el("span", "grow", title));
  root.addEventListener("click", onToggle);
  return {
    root,
    set(collapsed) {
      arrow.classList.toggle("open", !collapsed);
      root.setAttribute("aria-expanded", String(!collapsed));
      root.title = collapsed ? `Expand ${title}` : `Collapse ${title}`;
    },
  };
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
  // Each pane collapses to its header; the other one then takes the space.
  const saved = loadSaved();
  const rcol = el("div", "rcol");
  const outlinerPane = el("div", "pane outliner-pane");
  const outliner = el("div", "pane-fill");
  const propsPane = el("div", "pane props-pane");
  const properties = el("div", "pane-fill");
  const splitOP = el("div", "splitter h");
  const collapsed = { outliner: !!saved.outlinerCollapsed, props: !!saved.propsCollapsed };
  const apply = () => {
    outlinerPane.classList.toggle("collapsed", collapsed.outliner);
    propsPane.classList.toggle("collapsed", collapsed.props);
    // With the properties collapsed the outliner fills the column instead of keeping its height.
    outlinerPane.classList.toggle("fill", collapsed.props && !collapsed.outliner);
    splitOP.hidden = collapsed.outliner || collapsed.props;
    oHead.set(collapsed.outliner);
    pHead.set(collapsed.props);
    save({ outlinerCollapsed: collapsed.outliner, propsCollapsed: collapsed.props });
  };
  const oHead = paneHeader("Outliner", () => {
    collapsed.outliner = !collapsed.outliner;
    apply();
  });
  const pHead = paneHeader("Properties", () => {
    collapsed.props = !collapsed.props;
    apply();
  });
  outlinerPane.append(oHead.root, outliner);
  outlinerPane.style.height = px(saved.outlinerH, 250);
  propsPane.append(pHead.root, properties);
  rcol.append(outlinerPane, splitOP, propsPane);
  rcol.style.width = px(saved.rcolW, 330);
  apply();

  const splitV = el("div", "splitter v");
  main.append(vcol, splitV, rcol);

  // bottom panel
  const bottom = el("div", "bottom");
  const bottomHead = el("div", "bottom-head");
  const bottomBody = el("div", "bottom-body");
  bottom.append(bottomHead, bottomBody);
  bottom.style.height = px(saved.bottomH, 236);
  const splitH = el("div", "splitter h");

  splitter(splitV, rcol, "x", -1, 220, () => main.clientWidth - 360, (w) => save({ rcolW: w }));
  splitter(splitOP, outlinerPane, "y", 1, 90, () => rcol.clientHeight - 140, (h) => save({ outlinerH: h }));
  splitter(splitH, bottom, "y", -1, 70, () => root.clientHeight - 30 - 40 - 24 - 140, (h) => save({ bottomH: h }));

  root.append(menubar, modebar, main, splitH, bottom, statusbar);
  return { root, menubar, modebar, vpHeader, vpFrame, viewport, outliner, properties, bottomHead, bottomBody, statusbar };
}
