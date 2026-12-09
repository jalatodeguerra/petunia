import { describe, expect, it, vi } from "vitest";
import type { CollectionItem } from "../panel-types";

const sent: unknown[] = [];
vi.mock("./bus", () => ({
  panel: (a: unknown) => {
    sent.push(a);
    return Promise.resolve();
  },
  gesture: () => ({ begin: () => undefined, end: () => undefined }),
}));

const { collectionMenuItems, nextCollectionName } = await import("./collections");
const { keyTitle } = await import("./advconstraints");

const col = (name: string, selected: number): CollectionItem => ({ name, visible: true, bones: 3, selected });

describe("nextCollectionName", () => {
  it("matches the name Rust gives the next collection", () => {
    expect(nextCollectionName([])).toBe("Collection 1");
    expect(nextCollectionName(["Collection 1", "Collection 3"])).toBe("Collection 2");
    expect(nextCollectionName(["Arms", "Collection 1"])).toBe("Collection 2");
  });
});

describe("collectionMenuItems (the M menu)", () => {
  it("offers to move, or to remove when every selected bone is a member", () => {
    const items = collectionMenuItems([col("Arms", 0), col("Legs", 2)], 2);
    expect(items[0]!.label).toBe("Move to Arms");
    expect(items[1]!.label).toBe("Remove from Legs");
    items[1]!.run?.();
    expect(sent[sent.length - 1]).toEqual({ type: "collection_assign", name: "Legs", assign: false });
    items[0]!.run?.();
    expect(sent[sent.length - 1]).toEqual({ type: "collection_assign", name: "Arms", assign: true });
  });
  it("is disabled without a selection and creates a collection with the selection", () => {
    expect(collectionMenuItems([col("Arms", 0)], 0).every((i) => i.separator || i.disabled)).toBe(true);
    const items = collectionMenuItems([col("Collection 1", 0)], 1);
    items[items.length - 1]!.run?.();
    expect(sent.slice(-2)).toEqual([
      { type: "collection_add" },
      { type: "collection_assign", name: "Collection 2", assign: true },
    ]);
  });
});

describe("keyTitle", () => {
  it("explains the diamond state", () => {
    expect(keyTitle("none", false)).toMatch(/Animate mode/);
    expect(keyTitle("keyed", true)).toMatch(/remove/);
    expect(keyTitle("animated", true)).toMatch(/key this frame/);
    expect(keyTitle("none", true)).toMatch(/Click to key/);
  });
});
