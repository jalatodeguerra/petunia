// Pure timeline maths (no DOM): frame <-> pixel mapping, ruler ticks and scrub coalescing.
// Unit-tested in timeline-logic.test.ts. The dope sheet that grows out of the timeline strip reuses it.

/** The horizontal extent of the frame track, in pixels relative to the track's left edge. */
export interface TrackGeom {
  /** Width of the track area in pixels. */
  width: number;
  /** First and last frame shown. */
  start: number;
  end: number;
  /** Space kept free at both ends so the playhead badge on frame 0 and `end` is not clipped. */
  pad: number;
}

export const TRACK_PAD = 14;

export function geom(width: number, start: number, end: number, pad = TRACK_PAD): TrackGeom {
  return { width: Math.max(0, width), start, end: Math.max(start, end), pad };
}

/** Pixels per frame (0 for a single-frame clip). */
export function pxPerFrame(g: TrackGeom): number {
  const span = g.end - g.start;
  return span > 0 ? Math.max(0, g.width - 2 * g.pad) / span : 0;
}

/** X of a (possibly fractional) frame. */
export function frameToX(frame: number, g: TrackGeom): number {
  return g.pad + (frame - g.start) * pxPerFrame(g);
}

/** The frame under pixel `x`, clamped to the clip. Whole frames unless `fractional`. */
export function xToFrame(x: number, g: TrackGeom, fractional = false): number {
  const ppf = pxPerFrame(g);
  if (ppf <= 0) return g.start;
  const f = g.start + (x - g.pad) / ppf;
  const clamped = Math.min(g.end, Math.max(g.start, f));
  return fractional ? clamped : Math.round(clamped);
}

const NICE = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000];

/** Smallest "nice" frame step whose labels are at least `minPx` apart. */
export function rulerStep(ppf: number, minPx = 44): number {
  if (ppf <= 0) return NICE[NICE.length - 1]!;
  return NICE.find((n) => n * ppf >= minPx) ?? NICE[NICE.length - 1]!;
}

export interface RulerTick {
  frame: number;
  /** Labelled tick. */
  major: boolean;
}

/** Ticks for the ruler: every frame when there is room, labels on multiples of the step. */
export function rulerTicks(g: TrackGeom): RulerTick[] {
  const ppf = pxPerFrame(g);
  const step = rulerStep(ppf);
  const out: RulerTick[] = [];
  const minor = ppf >= 6 ? 1 : step;
  for (let f = g.start; f <= g.end; f += minor) {
    const major = (f - g.start) % step === 0;
    out.push({ frame: f, major });
  }
  // The last frame is always labelled when it fits without crowding the previous label.
  const last = out[out.length - 1];
  if (last && last.frame !== g.end) out.push({ frame: g.end, major: false });
  return out;
}

/** "07 / 24": the current frame padded to the width of the last frame. */
export function formatFrame(frame: number, end: number): string {
  const w = String(Math.max(0, end)).length;
  return `${String(Math.max(0, Math.round(frame))).padStart(Math.max(2, w), "0")} / ${end}`;
}

/**
 * Sends the latest value only, one request in flight: while a send is pending, newer values
 * replace each other, and the newest goes out as soon as the pending send settles.
 * Used for scrubbing so a fast drag never queues hundreds of IPC calls.
 */
export class LatestSender<T> {
  private inflight = false;
  private pending: { value: T } | null = null;

  constructor(private readonly send: (value: T) => Promise<unknown>) {}

  push(value: T): void {
    this.pending = { value };
    if (!this.inflight) this.pump();
  }

  private pump(): void {
    const next = this.pending;
    if (!next) return;
    this.pending = null;
    this.inflight = true;
    this.send(next.value)
      .catch((e) => console.error("scrub failed", e))
      .finally(() => {
        this.inflight = false;
        this.pump();
      });
  }
}

/** Frame range of a drag that scrubs: skips values equal to the last one sent. */
export class ScrubTracker {
  private last = Number.NaN;
  /** Returns the frame to send, or null when it did not change. */
  next(frame: number): number | null {
    if (frame === this.last) return null;
    this.last = frame;
    return frame;
  }
  reset(): void {
    this.last = Number.NaN;
  }
}
