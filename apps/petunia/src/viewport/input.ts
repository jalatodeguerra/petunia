// Pure DOM -> WireEvent translation plus a coalescing queue. No DOM access at import time.
import type { Key, Mods, MouseButton, WireEvent } from "../api";
import { pressureOf } from "./mesh-logic";

export interface KeyLike {
  code: string;
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  repeat: boolean;
}

export function modsOf(e: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }): Mods {
  return { ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, alt: e.altKey };
}

export function keyOf(code: string): Key {
  const m = /^Key([A-Z])$/.exec(code);
  if (m) return { char: m[1]!.toLowerCase() };
  switch (code) {
    case "Enter":
    case "NumpadEnter":
      return "enter";
    case "Escape":
      return "escape";
    case "Backspace":
      return "backspace";
    case "Delete":
      return "delete";
    case "Home":
      return "home";
    case "Space":
      return "space";
    case "ArrowLeft":
      return "left";
    case "ArrowRight":
      return "right";
    case "ArrowUp":
      return "up";
    case "ArrowDown":
      return "down";
    default:
      return "other";
  }
}

/** Events for a keydown: key (repeats dropped except backspace) plus optional text char. */
export function keyEvents(e: KeyLike): WireEvent[] {
  const key = keyOf(e.code);
  const out: WireEvent[] = [];
  if (!e.repeat || key === "backspace") out.push({ type: "key", key, mods: modsOf(e) });
  if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) out.push({ type: "text", ch: e.key });
  return out;
}

export function wheelAmount(deltaY: number, deltaMode: number): number {
  // 0 PIXEL, 1 LINE, 2 PAGE
  if (deltaMode === 1) return -deltaY;
  if (deltaMode === 2) return -deltaY * 10;
  return -deltaY / 100;
}

export function buttonOf(b: number): MouseButton | null {
  return b === 0 ? "left" : b === 1 ? "middle" : b === 2 ? "right" : null;
}

/** Transport keys (play, step, jump to key): the browser must not scroll or click a focused button. */
export const TRANSPORT_CODES: readonly string[] = ["Space", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"];

/** Keys whose browser default must be suppressed. */
export function shouldPreventKey(e: KeyLike, textFocus: boolean, pointerInViewport: boolean): boolean {
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.key === "F5") return true;
  if (!textFocus && TRANSPORT_CODES.includes(e.code)) return true;
  if (ctrl && !textFocus && ["KeyS", "KeyZ", "KeyY", "KeyR"].includes(e.code)) return true;
  if (ctrl && e.code === "KeyS") return true;
  if (e.code === "Home" && !textFocus) return true;
  return pointerInViewport && !textFocus;
}

/**
 * Ordered event buffer. pointer_moved is coalesced to the latest position and flushed
 * before any other event so ordering relative to buttons/keys is preserved.
 */
export class EventQueue {
  private events: WireEvent[] = [];
  private pendingMove: { x: number; y: number } | null = null;

  push(ev: WireEvent): void {
    if (ev.type === "pointer_moved") {
      this.pendingMove = { x: ev.x, y: ev.y };
      return;
    }
    this.flushMove();
    this.events.push(ev);
  }

  private flushMove(): void {
    if (this.pendingMove) {
      this.events.push({ type: "pointer_moved", ...this.pendingMove });
      this.pendingMove = null;
    }
  }

  get isEmpty(): boolean {
    return this.events.length === 0 && this.pendingMove === null;
  }

  take(): WireEvent[] {
    this.flushMove();
    const out = this.events;
    this.events = [];
    return out;
  }
}

export interface InputHost {
  viewport: HTMLElement;
  /** Send a batch; resolves when applied. */
  send(events: WireEvent[], textFocus: boolean, pointerInViewport: boolean): Promise<void>;
}

export function isTextFocus(el: Element | null = document.activeElement): boolean {
  if (!el) return false;
  const t = el.tagName;
  return t === "INPUT" || t === "SELECT" || t === "TEXTAREA" || (el as HTMLElement).isContentEditable;
}

/** Wire DOM listeners to a sender; at most one `send` in flight, rest queued. Returns detach fn. */
export function attachInput(host: InputHost): () => void {
  const q = new EventQueue();
  let inflight = false;
  let inside = false;
  let scheduled = 0;

  const pump = () => {
    if (inflight || q.isEmpty) return;
    inflight = true;
    const batch = q.take();
    host
      .send(batch, isTextFocus(), inside)
      .catch((e) => console.error("input failed", e))
      .finally(() => {
        inflight = false;
        pump();
      });
  };
  const schedule = () => {
    if (scheduled) return;
    scheduled = requestAnimationFrame(() => {
      scheduled = 0;
      pump();
    });
  };
  const rel = (e: { clientX: number; clientY: number }): [number, number] => {
    const r = host.viewport.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  };
  // Pen pressure travels as its own event, sent only when it changes (a mouse stays at 1).
  let pressure = 1;
  const pushPressure = (e: PointerEvent) => {
    const p = pressureOf(e);
    if (p === pressure) return;
    pressure = p;
    q.push({ type: "pressure", value: p });
  };
  const push = (ev: WireEvent, immediate = false) => {
    q.push(ev);
    if (immediate) pump();
    else schedule();
  };

  const L: Array<[EventTarget, string, EventListener, AddEventListenerOptions?]> = [];
  const on = <E extends Event>(t: EventTarget, type: string, fn: (e: E) => void, o?: AddEventListenerOptions) => {
    L.push([t, type, fn as EventListener, o]);
    t.addEventListener(type, fn as EventListener, o);
  };

  on<KeyboardEvent>(window, "keydown", (e) => {
    const tf = isTextFocus();
    // Transport keys belong to dialogs and the palette while one is open.
    if (!tf && TRANSPORT_CODES.includes(e.code) && document.querySelector(".modal-back")) return;
    if (shouldPreventKey(e, tf, inside)) e.preventDefault();
    for (const ev of keyEvents(e)) push(ev, true);
  });
  on<PointerEvent>(window, "pointermove", (e) => {
    pushPressure(e);
    const [x, y] = rel(e);
    push({ type: "pointer_moved", x, y });
  });
  on<PointerEvent>(window, "pointerdown", (e) => {
    const button = buttonOf(e.button);
    if (!button) return;
    pushPressure(e);
    const [x, y] = rel(e);
    push({ type: "button", button, pressed: true, x, y, mods: modsOf(e) }, true);
  });
  on<PointerEvent>(window, "pointerup", (e) => {
    const button = buttonOf(e.button);
    if (!button) return;
    const [x, y] = rel(e);
    push({ type: "button", button, pressed: false, x, y, mods: modsOf(e) }, true);
  });
  on<MouseEvent>(window, "mousedown", (e) => {
    if (e.button === 1) e.preventDefault(); // no middle-click autoscroll
  });
  on<MouseEvent>(window, "auxclick", (e) => {
    if (e.button === 1) e.preventDefault();
  });
  on<MouseEvent>(window, "contextmenu", (e) => {
    if (!isTextFocus(e.target as Element)) e.preventDefault();
  });
  on<FocusEvent>(window, "blur", () => push({ type: "focus_lost" }, true));
  on<WheelEvent>(
    host.viewport,
    "wheel",
    (e) => {
      e.preventDefault();
      const [x, y] = rel(e);
      push({ type: "wheel", amount: wheelAmount(e.deltaY, e.deltaMode), x, y }, true);
    },
    { passive: false },
  );
  on<PointerEvent>(host.viewport, "pointerenter", () => {
    inside = true;
  });
  on<PointerEvent>(host.viewport, "pointerleave", () => {
    inside = false;
  });
  on<Event>(document.documentElement, "pointerleave", () => push({ type: "pointer_gone" }, true));

  return () => {
    for (const [t, type, fn, o] of L) t.removeEventListener(type, fn, o);
    cancelAnimationFrame(scheduled);
  };
}
