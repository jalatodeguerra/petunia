// Pure helpers of the graph editor panel. The graph itself (hit testing, selection, the move
// operator, handle constraints, the view transform) is in Rust; this is only DOM translation.
import type { PanelAction } from "../panel-types";

export interface KeyInfo {
  code: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}

/** Keys the graph editor handles while the pointer is over it. */
const LETTERS = new Set(["g", "t", "v", "a", "x", "y"]);

/** The graph key name Rust expects (`g`, `escape`, `home`, ...), or null for keys that are not ours. */
export function graphKey(e: KeyInfo): string | null {
  if (e.ctrlKey || e.metaKey) return null;
  const m = /^Key([A-Z])$/.exec(e.code);
  if (m) {
    const k = m[1]!.toLowerCase();
    return LETTERS.has(k) ? k : null;
  }
  switch (e.code) {
    case "Escape":
      return "escape";
    case "Enter":
    case "NumpadEnter":
      return "enter";
    case "Delete":
    case "Backspace":
      return "delete";
    case "Home":
      return "home";
    default:
      return null;
  }
}

export function graphKeyAction(e: KeyInfo): PanelAction | null {
  const key = graphKey(e);
  return key ? { type: "graph_key", key, ctrl: false, alt: e.altKey } : null;
}

export function pointerButton(b: number): "left" | "middle" | "right" | null {
  return b === 0 ? "left" : b === 1 ? "middle" : b === 2 ? "right" : null;
}

/** Wheel notches, positive = zoom in. */
export function graphWheelAmount(deltaY: number, deltaMode: number): number {
  const lines = deltaMode === 1 ? deltaY : deltaMode === 2 ? deltaY * 10 : deltaY / 100;
  return -Math.max(-6, Math.min(6, lines));
}

/** Keeps only the newest pending value and sends one at a time (pointer moves during a drag). */
export class Coalescer<T> {
  private pending: { v: T } | null = null;
  private busy = false;
  constructor(private readonly send: (v: T) => Promise<unknown>) {}

  push(v: T): void {
    this.pending = { v };
    void this.pump();
  }

  /** Drop what is waiting (the drag ended; the final event is sent separately). */
  clear(): void {
    this.pending = null;
  }

  private async pump(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      while (this.pending) {
        const { v } = this.pending;
        this.pending = null;
        await this.send(v).catch(() => undefined);
      }
    } finally {
      this.busy = false;
    }
  }
}

/** Pick black or white text for a curve colour. */
export function labelColor(hex: string): string {
  const n = parseInt(hex.slice(1), 16);
  const lum = (0.299 * ((n >> 16) & 255) + 0.587 * ((n >> 8) & 255) + 0.114 * (n & 255)) / 255;
  return lum > 0.6 ? "#111" : "#fff";
}

/** The graph gives up keyboard focus when the pointer leaves it, unless a drag or a move operator
 *  still needs its keys (Esc / Enter). */
export function blurOnPointerLeave(dragging: boolean, modal: string | null): boolean {
  return !dragging && !modal;
}
