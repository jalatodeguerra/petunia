import { describe, expect, it } from "vitest";
import { Coalescer, graphKey, graphKeyAction, graphWheelAmount, labelColor, pointerButton } from "./graph-logic";

const k = (code: string, extra: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) => ({
  code,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  ...extra,
});

describe("graphKey", () => {
  it("maps the operator keys and ignores the rest", () => {
    expect(graphKey(k("KeyG"))).toBe("g");
    expect(graphKey(k("KeyT"))).toBe("t");
    expect(graphKey(k("KeyV"))).toBe("v");
    expect(graphKey(k("KeyX"))).toBe("x");
    expect(graphKey(k("Home"))).toBe("home");
    expect(graphKey(k("Escape"))).toBe("escape");
    expect(graphKey(k("Delete"))).toBe("delete");
    expect(graphKey(k("NumpadEnter"))).toBe("enter");
    // Not ours: transport keys and other letters fall through to the global handler.
    expect(graphKey(k("Space"))).toBeNull();
    expect(graphKey(k("ArrowLeft"))).toBeNull();
    expect(graphKey(k("KeyQ"))).toBeNull();
  });
  it("leaves Ctrl and Cmd chords alone", () => {
    expect(graphKey(k("KeyA", { ctrlKey: true }))).toBeNull();
    expect(graphKey(k("KeyS", { metaKey: true }))).toBeNull();
  });
  it("carries Alt for Alt+A", () => {
    expect(graphKeyAction(k("KeyA", { altKey: true }))).toEqual({ type: "graph_key", key: "a", ctrl: false, alt: true });
    expect(graphKeyAction(k("Space"))).toBeNull();
  });
});

describe("pointer and wheel", () => {
  it("names buttons", () => {
    expect(pointerButton(0)).toBe("left");
    expect(pointerButton(1)).toBe("middle");
    expect(pointerButton(2)).toBe("right");
    expect(pointerButton(7)).toBeNull();
  });
  it("turns wheel deltas into notches, positive = zoom in, and clamps", () => {
    expect(graphWheelAmount(-100, 0)).toBe(1);
    expect(graphWheelAmount(100, 0)).toBe(-1);
    expect(graphWheelAmount(-3, 1)).toBe(3);
    expect(graphWheelAmount(-100000, 0)).toBe(6);
  });
});

describe("Coalescer", () => {
  it("sends the newest value only, one at a time", async () => {
    const sent: number[] = [];
    let release: () => void = () => undefined;
    const c = new Coalescer<number>(
      (v) =>
        new Promise<void>((res) => {
          sent.push(v);
          release = res;
        }),
    );
    c.push(1);
    c.push(2);
    c.push(3);
    expect(sent).toEqual([1]);
    release();
    await Promise.resolve();
    await Promise.resolve();
    expect(sent).toEqual([1, 3]);
    release();
  });
  it("clear drops the waiting value", async () => {
    const sent: number[] = [];
    let release: () => void = () => undefined;
    const c = new Coalescer<number>((v) => new Promise<void>((res) => ((release = res), sent.push(v))));
    c.push(1);
    c.push(2);
    c.clear();
    release();
    await Promise.resolve();
    await Promise.resolve();
    expect(sent).toEqual([1]);
  });
});

describe("labelColor", () => {
  it("contrasts", () => {
    expect(labelColor("#ffffff")).toBe("#111");
    expect(labelColor("#202020")).toBe("#fff");
  });
});

describe("blurOnPointerLeave", () => {
  it("blurs unless a drag or a move operator is running", async () => {
    const { blurOnPointerLeave } = await import("./graph-logic");
    expect(blurOnPointerLeave(false, null)).toBe(true);
    expect(blurOnPointerLeave(true, null)).toBe(false);
    expect(blurOnPointerLeave(false, "Move")).toBe(false);
  });
});
