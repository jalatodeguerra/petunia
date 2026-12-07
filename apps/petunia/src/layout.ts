import { el } from "./dom";

export interface Areas {
  menubar: HTMLElement;
  outliner: HTMLElement;
  viewport: HTMLElement;
  properties: HTMLElement;
  timeline: HTMLElement;
  statusbar: HTMLElement;
}

function areaWithHeader(cls: string, title: string): { area: HTMLElement; body: HTMLElement } {
  const area = el("div", `area ${cls}`);
  const head = el("div", "area-head", title);
  const body = el("div", "area-body");
  area.append(head, body);
  return { area, body };
}

/** Make `handle` resize `target` along an axis. `sign` flips drag direction. */
function splitter(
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
  const main = el("div", "main");
  const statusbar = el("div", "statusbar");

  const outliner = areaWithHeader("outliner-area", "Outliner");
  outliner.area.style.width = "230px";
  const properties = areaWithHeader("properties-area", "Properties");
  properties.area.style.width = "270px";
  const timeline = areaWithHeader("timeline-area", "Timeline");
  timeline.area.style.height = "130px";

  const viewportArea = el("div", "area viewport-area");
  const viewport = el("div", "viewport");
  viewportArea.append(viewport);

  const center = el("div", "center");
  const hsplit = el("div", "splitter h");
  center.append(viewportArea, hsplit, timeline.area);

  const vsplitL = el("div", "splitter v");
  const vsplitR = el("div", "splitter v");
  main.append(outliner.area, vsplitL, center, vsplitR, properties.area);

  splitter(vsplitL, outliner.area, "x", 1, 120, () => main.clientWidth - 500);
  splitter(vsplitR, properties.area, "x", -1, 180, () => main.clientWidth - 400);
  splitter(hsplit, timeline.area, "y", -1, 60, () => center.clientHeight - 120);

  root.append(menubar, main, statusbar);
  return {
    menubar,
    outliner: outliner.body,
    viewport,
    properties: properties.body,
    timeline: timeline.body,
    statusbar,
  };
}
