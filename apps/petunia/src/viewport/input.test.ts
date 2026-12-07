import { describe, expect, it } from "vitest";
import { EventQueue, keyEvents, keyOf, shouldPreventKey, wheelAmount, type KeyLike } from "./input";

const k = (o: Partial<KeyLike>): KeyLike => ({
  code: "KeyG",
  key: "g",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  repeat: false,
  ...o,
});

describe("keys", () => {
  it("maps codes layout-independently", () => {
    expect(keyOf("KeyA")).toEqual({ char: "a" });
    expect(keyOf("Home")).toBe("home");
    expect(keyOf("Escape")).toBe("escape");
    expect(keyOf("F1")).toBe("other");
    expect(keyOf("Space")).toBe("space");
    expect(keyOf("ArrowLeft")).toBe("left");
    expect(keyOf("ArrowRight")).toBe("right");
    expect(keyOf("ArrowUp")).toBe("up");
    expect(keyOf("ArrowDown")).toBe("down");
  });
  it("emits key + text for printable keys", () => {
    expect(keyEvents(k({}))).toEqual([
      { type: "key", key: { char: "g" }, mods: { ctrl: false, shift: false, alt: false } },
      { type: "text", ch: "g" },
    ]);
  });
  it("no text with ctrl, ctrl includes meta", () => {
    const ev = keyEvents(k({ metaKey: true }));
    expect(ev).toHaveLength(1);
    expect(ev[0]).toMatchObject({ mods: { ctrl: true } });
  });
  it("drops repeats except backspace", () => {
    expect(keyEvents(k({ repeat: true }))).toEqual([{ type: "text", ch: "g" }]);
    const bs = keyEvents(k({ code: "Backspace", key: "Backspace", repeat: true }));
    expect(bs).toEqual([{ type: "key", key: "backspace", mods: { ctrl: false, shift: false, alt: false } }]);
  });
});

describe("wheel", () => {
  it("normalises delta modes, positive = zoom in", () => {
    expect(wheelAmount(-100, 0)).toBe(1);
    expect(wheelAmount(-3, 1)).toBe(3);
    expect(wheelAmount(-1, 2)).toBe(10);
  });
});

describe("preventDefault rules", () => {
  it("blocks reload/save shortcuts", () => {
    expect(shouldPreventKey(k({ code: "F5", key: "F5" }), false, false)).toBe(true);
    expect(shouldPreventKey(k({ code: "KeyS", key: "s", ctrlKey: true }), true, false)).toBe(true);
    expect(shouldPreventKey(k({ code: "KeyR", key: "r", ctrlKey: true }), false, false)).toBe(true);
  });
  it("keeps transport keys from scrolling or clicking buttons, except while typing", () => {
    for (const code of ["Space", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]) {
      expect(shouldPreventKey(k({ code, key: code }), false, false)).toBe(true);
      expect(shouldPreventKey(k({ code, key: code }), true, false)).toBe(false);
    }
  });
  it("consumes keys over the viewport only without text focus", () => {
    expect(shouldPreventKey(k({}), false, true)).toBe(true);
    expect(shouldPreventKey(k({}), true, true)).toBe(false);
    expect(shouldPreventKey(k({}), false, false)).toBe(false);
  });
});

describe("EventQueue", () => {
  it("coalesces moves and flushes before other events", () => {
    const q = new EventQueue();
    q.push({ type: "pointer_moved", x: 1, y: 1 });
    q.push({ type: "pointer_moved", x: 2, y: 2 });
    q.push({ type: "text", ch: "a" });
    q.push({ type: "pointer_moved", x: 3, y: 3 });
    q.push({ type: "pointer_moved", x: 4, y: 4 });
    expect(q.take()).toEqual([
      { type: "pointer_moved", x: 2, y: 2 },
      { type: "text", ch: "a" },
      { type: "pointer_moved", x: 4, y: 4 },
    ]);
    expect(q.isEmpty).toBe(true);
  });
});
