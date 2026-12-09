import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  begin: vi.fn(),
  points: vi.fn(),
  end: vi.fn(),
  cancel: vi.fn(),
}));
vi.mock("../paint-api", () => ({ paintApi: api }));
vi.mock("./raster-store", () => ({
  rasterStore: { adopt: vi.fn(), buffer: vi.fn(), touch: vi.fn(), apply: vi.fn(), notify: vi.fn() },
}));

import { PaintController, type PaintHost } from "./paint-input";
import { rasterStore } from "./raster-store";

function pointer(type: string, x: number, y: number): Event {
  const e = new Event(type, { cancelable: true });
  return Object.assign(e, {
    button: 0,
    pointerId: 1,
    pointerType: "mouse",
    pressure: 0.5,
    clientX: x,
    clientY: y,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
  });
}

function setup(selection: unknown = null) {
  const vp = Object.assign(new EventTarget(), {
    getBoundingClientRect: () => ({ left: 0, top: 0 }),
    setPointerCapture: () => undefined,
    releasePointerCapture: () => undefined,
  });
  (globalThis as unknown as { window: EventTarget }).window = new EventTarget();
  let confirm!: (ok: boolean) => void;
  const host = {
    viewport: vp as unknown as HTMLElement,
    view: () => ({ camera: {}, paint: { epoch: 0, selection, options: {}, foreground: [0, 0, 0, 255] } }) as never,
    size: (): [number, number] => [100, 100],
    active: () => true,
    refresh: vi.fn(async () => undefined),
    setPreview: vi.fn(),
    confirmConvert: vi.fn(() => new Promise<boolean>((r) => (confirm = r))),
    convert: vi.fn(async () => undefined),
    toast: vi.fn(),
  } satisfies PaintHost;
  const ctl = new PaintController(host);
  return { vp, host, ctl, answer: (ok: boolean) => confirm(ok) };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

describe("PaintController", () => {
  beforeEach(() => {
    for (const f of Object.values(api)) f.mockReset();
  });

  it("drops the drag made while the convert dialog is open", async () => {
    api.begin.mockResolvedValue({ status: "convert", message: "convert?", image: "", created: false, celToWorld: [1, 0, 0, 1, 0, 0], tool: "pencil" });
    const { vp, host, ctl, answer } = setup();
    vp.dispatchEvent(pointer("pointerdown", 5, 5));
    await tick();
    expect(host.confirmConvert).toHaveBeenCalledTimes(1);
    // The user keeps dragging and releases while the dialog is up.
    vp.dispatchEvent(pointer("pointermove", 20, 20));
    vp.dispatchEvent(pointer("pointermove", 40, 40));
    vp.dispatchEvent(pointer("pointerup", 60, 60));
    answer(true);
    await tick();
    expect(host.convert).toHaveBeenCalledTimes(1);
    expect(api.begin).toHaveBeenCalledTimes(1); // not retried
    expect(api.points).not.toHaveBeenCalled();
    expect(api.end).not.toHaveBeenCalled();
    expect(ctl.busy).toBe(false);
    ctl.dispose();
  });

  it("does not convert when the dialog is declined", async () => {
    api.begin.mockResolvedValue({ status: "convert", message: "convert?" });
    const { vp, host, ctl, answer } = setup();
    vp.dispatchEvent(pointer("pointerdown", 5, 5));
    await tick();
    answer(false);
    await tick();
    expect(host.convert).not.toHaveBeenCalled();
    expect(api.points).not.toHaveBeenCalled();
    expect(ctl.busy).toBe(false);
    ctl.dispose();
  });

  it("skips the local preview while a selection mask is active", async () => {
    api.begin.mockResolvedValue({ status: "ok", message: "", image: "ab", created: false, celToWorld: [1, 0, 0, 1, 0, 0], tool: "pencil" });
    api.points.mockResolvedValue({});
    api.end.mockResolvedValue({ flags: 0, tiles: [] });
    const { vp, ctl } = setup({ bounds: [0, 0, 4, 4], edges: [] });
    vp.dispatchEvent(pointer("pointerdown", 5, 5));
    await tick();
    expect(rasterStore.buffer).not.toHaveBeenCalled();
    vp.dispatchEvent(pointer("pointerup", 6, 6));
    await tick();
    ctl.dispose();
  });
});
