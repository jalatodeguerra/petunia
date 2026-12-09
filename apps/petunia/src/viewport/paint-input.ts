// Pointer handling of Paint mode. The pointer stream is coalesced and sent to Rust with one request
// in flight; pencil, eraser and soft brush also stamp into the local raster buffer at once, so the
// stroke shows without waiting for the round trip. Rust's tiles are authoritative: they replace the
// preview when the stroke ends (and stream in during shape tools, fill and move).
import type { CameraView, ViewModel } from "../api";
import { paintApi, type BeginInfo, type PaintToolName } from "../paint-api";
import { screenToCel, StrokePreview, type Affine, type PreviewTool } from "./paint-math";
import type { PaintPreview } from "./paint-overlay";
import { FLAG_DOC_CHANGED, FLAG_STATE_CHANGED, type TilePayload } from "./paint-wire";
import { rasterStore } from "./raster-store";

export type Sample = [number, number, number];

export interface PaintHost {
  viewport: HTMLElement;
  /** The current ViewModel (camera, options, colours). */
  view(): ViewModel | null;
  /** Viewport size in CSS pixels. */
  size(): [number, number];
  active(): boolean;
  /** Re-read the whole ViewModel after a stroke changed the document or the paint state. */
  refresh(): Promise<void>;
  setPreview(p: PaintPreview | null): void;
  /** Ask before turning an imported layer into drawn cels. */
  confirmConvert(message: string): Promise<boolean>;
  convert(): Promise<void>;
  toast(message: string): void;
}

const PREVIEW_TOOLS: readonly PaintToolName[] = ["pencil", "eraser", "brush"];

/** Pressure of a pointer event: a mouse has none (full), a pen reports 0..1. */
export function pressureOf(e: { pointerType: string; pressure: number }): number {
  if (e.pointerType === "mouse") return 1;
  return e.pressure > 0 ? Math.min(1, e.pressure) : 0.5;
}

/** The coalesced events of `e` (or `e` itself when the browser has none), oldest first. */
function samplesOf(e: PointerEvent, rel: (x: number, y: number) => [number, number]): Sample[] {
  const list = typeof e.getCoalescedEvents === "function" ? e.getCoalescedEvents() : [];
  const src = list.length > 0 ? list : [e];
  return src.map((c) => {
    const [x, y] = rel(c.clientX, c.clientY);
    return [x, y, pressureOf(c)];
  });
}

interface Running {
  info: BeginInfo;
  preview: StrokePreview | null;
  /** Samples not sent yet. */
  queue: Sample[];
  last: Sample;
  inflight: Promise<void> | null;
  pointer: number;
  /** The cel exists only in the preview until the stroke is committed. */
  created: boolean;
}

export class PaintController {
  private run: Running | null = null;
  private starting = false;
  /** Pointer moves that arrive while `paint_begin` is still in flight. */
  private early: Sample[] = [];
  private released = false;
  private readonly off: Array<() => void> = [];

  constructor(private readonly host: PaintHost) {
    const vp = host.viewport;
    const on = <E extends Event>(t: EventTarget, type: string, fn: (e: E) => void, capture = false) => {
      t.addEventListener(type, fn as EventListener, capture);
      this.off.push(() => t.removeEventListener(type, fn as EventListener, capture));
    };
    on<PointerEvent>(vp, "pointerdown", (e) => this.down(e));
    on<PointerEvent>(vp, "pointermove", (e) => this.move(e));
    on<PointerEvent>(vp, "pointerup", (e) => this.up(e));
    on<PointerEvent>(vp, "pointercancel", () => void this.cancel());
    // Esc belongs to the stroke while one runs (it must not reach the modal router or deselect).
    on<KeyboardEvent>(
      window,
      "keydown",
      (e) => {
        if (e.key === "Escape" && (this.run || this.starting)) {
          e.stopPropagation();
          e.preventDefault();
          void this.cancel();
        }
      },
      true,
    );
  }

  dispose(): void {
    for (const f of this.off) f();
  }

  get busy(): boolean {
    return this.run !== null || this.starting;
  }

  private rel = (cx: number, cy: number): [number, number] => {
    const r = this.host.viewport.getBoundingClientRect();
    return [cx - r.left, cy - r.top];
  };

  private down(e: PointerEvent): void {
    if (e.button !== 0 || !this.host.active() || this.busy) return;
    const view = this.host.view();
    if (!view) return;
    e.preventDefault();
    this.host.viewport.setPointerCapture?.(e.pointerId);
    const [x, y] = this.rel(e.clientX, e.clientY);
    const pressure = pressureOf(e);
    this.starting = true;
    this.released = false;
    this.early = [];
    const mods = { shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey || e.metaKey };
    void this.begin(e.pointerId, [x, y, pressure], mods).catch((err) => {
      console.error("paint begin failed", err);
      this.reset();
    });
  }

  private async begin(pointer: number, at: Sample, mods: { shift: boolean; alt: boolean; ctrl: boolean }): Promise<void> {
    const info = await paintApi.begin(at[0], at[1], at[2], mods);
    if (info.status === "unavailable") {
      this.host.toast(info.message);
      this.reset();
      return;
    }
    if (info.status === "convert") {
      // Whatever the pointer does while the dialog is open belongs to a drag that was never
      // drawn; it must not turn into a stray line once the layer is converted.
      this.early = [];
      this.released = false;
      const ok = await this.host.confirmConvert(info.message);
      this.early = [];
      this.released = false;
      if (ok) await this.host.convert();
      // The user draws again on the converted layer.
      this.reset();
      return;
    }
    const view = this.host.view();
    const preview = this.makePreview(info, view, mods.shift);
    if (info.created) {
      rasterStore.adopt(info.image, view?.paint.epoch ?? 0);
      this.host.setPreview({ image: info.image, celToWorld: info.celToWorld });
    }
    const run: Running = { info, preview, queue: [], last: at, inflight: null, pointer, created: info.created };
    this.run = run;
    this.starting = false;
    this.stamp(run, [at]);
    // The first sample was sent by `paint_begin`; what moved since goes out now.
    const early = this.early;
    this.early = [];
    if (early.length > 0) this.push(run, early);
    if (this.released) void this.finish();
  }

  private makePreview(info: BeginInfo, view: ViewModel | null, shift: boolean): StrokePreview | null {
    if (!view || shift || !PREVIEW_TOOLS.includes(info.tool)) return null;
    // The local stamps ignore the selection mask; with a selection Rust's tiles are the preview.
    if (view.paint.selection) return null;
    const o = view.paint.options;
    return new StrokePreview(rasterStore.buffer(info.image), {
      tool: info.tool as PreviewTool,
      size: o.size,
      brushSize: o.brushSize,
      hardness: o.hardness,
      opacity: o.opacity,
      pressure: o.pressure,
      color: view.paint.foreground,
    });
  }

  private move(e: PointerEvent): void {
    if (!this.busy || e.pointerId !== (this.run?.pointer ?? e.pointerId)) return;
    const samples = samplesOf(e, this.rel);
    if (this.run) this.push(this.run, samples);
    else this.early.push(...samples);
  }

  private up(e: PointerEvent): void {
    if (e.button !== 0 || !this.busy) return;
    this.host.viewport.releasePointerCapture?.(e.pointerId);
    const [x, y] = this.rel(e.clientX, e.clientY);
    const last: Sample = [x, y, pressureOf(e)];
    if (this.run) {
      this.run.last = last;
      void this.finish();
    } else {
      this.early.push(last);
      this.released = true;
    }
  }

  private push(run: Running, samples: Sample[]): void {
    if (samples.length === 0) return;
    run.queue.push(...samples);
    run.last = samples[samples.length - 1]!;
    this.stamp(run, samples);
    this.flush(run);
  }

  /** Local preview of the samples. */
  private stamp(run: Running, samples: Sample[]): void {
    if (!run.preview) return;
    const view = this.host.view();
    if (!view) return;
    const [w, h] = this.host.size();
    const m = run.info.celToWorld as Affine;
    const cam: CameraView = view.camera;
    for (const [x, y, p] of samples) {
      const c = screenToCel(cam, w, h, m, x, y);
      if (c) run.preview.add(c[0], c[1], p);
    }
    rasterStore.touch();
  }

  /** One request in flight; what arrives meanwhile goes out as one batch. */
  private flush(run: Running): void {
    if (run.inflight || run.queue.length === 0) return;
    const batch = run.queue.splice(0, run.queue.length);
    run.inflight = paintApi
      .points(batch)
      .then((p) => this.land(run, p, false))
      .catch((err) => console.error("paint points failed", err))
      .finally(() => {
        run.inflight = null;
        if (this.run === run) this.flush(run);
      });
  }

  /** Authoritative tiles. While a previewed stroke runs they would only fight the local stamps. */
  private land(run: Running, p: TilePayload, final: boolean): void {
    if (run.preview && !final) return;
    rasterStore.apply(p, final);
  }

  private async finish(): Promise<void> {
    const run = this.run;
    if (!run) return;
    this.run = null;
    try {
      await run.inflight;
      const rest = run.queue.splice(0, run.queue.length);
      if (rest.length > 0) this.land(run, await paintApi.points(rest), false);
      const p = await paintApi.end(run.last);
      this.land(run, p, true);
      rasterStore.notify();
      if (p.flags & (FLAG_DOC_CHANGED | FLAG_STATE_CHANGED)) await this.host.refresh();
    } catch (err) {
      console.error("paint end failed", err);
      await this.host.refresh().catch(() => undefined);
    } finally {
      if (run.created) this.host.setPreview(null);
      this.reset();
    }
  }

  async cancel(): Promise<void> {
    const run = this.run;
    this.run = null;
    this.released = true;
    try {
      if (run) await run.inflight;
      const p = await paintApi.cancel();
      rasterStore.apply(p, true);
    } catch (err) {
      console.error("paint cancel failed", err);
    } finally {
      this.host.setPreview(null);
      this.reset();
      await this.host.refresh().catch(() => undefined);
    }
  }

  private reset(): void {
    this.run = null;
    this.starting = false;
    this.early = [];
  }
}
