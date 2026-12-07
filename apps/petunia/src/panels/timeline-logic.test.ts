import { describe, expect, it } from "vitest";
import { LatestSender, ScrubTracker, formatFrame, frameToX, geom, pxPerFrame, rulerStep, rulerTicks, xToFrame } from "./timeline-logic";

describe("frame <-> pixel mapping", () => {
  const g = geom(528, 0, 24, 14); // 500 px for 24 frames
  it("maps the first and last frame to the padded ends", () => {
    expect(frameToX(0, g)).toBe(14);
    expect(frameToX(24, g)).toBe(514);
    expect(pxPerFrame(g)).toBeCloseTo(500 / 24, 6);
  });
  it("round-trips whole frames", () => {
    for (let f = 0; f <= 24; f++) expect(xToFrame(frameToX(f, g), g)).toBe(f);
  });
  it("rounds to the nearest frame and clamps outside the clip", () => {
    const ppf = pxPerFrame(g);
    expect(xToFrame(frameToX(3, g) + ppf * 0.4, g)).toBe(3);
    expect(xToFrame(frameToX(3, g) + ppf * 0.6, g)).toBe(4);
    expect(xToFrame(-100, g)).toBe(0);
    expect(xToFrame(10_000, g)).toBe(24);
    expect(xToFrame(frameToX(3, g) + ppf * 0.4, g, true)).toBeCloseTo(3.4, 6);
  });
  it("copes with degenerate tracks", () => {
    expect(xToFrame(50, geom(100, 0, 0))).toBe(0);
    expect(frameToX(0, geom(0, 0, 24))).toBe(14);
    expect(xToFrame(5, geom(10, 0, 24))).toBe(0);
  });
  it("works for a clip that does not start at zero", () => {
    const h = geom(228, 10, 20, 14);
    expect(frameToX(10, h)).toBe(14);
    expect(xToFrame(214, h)).toBe(20);
    expect(xToFrame(114, h)).toBe(15);
  });
});

describe("ruler", () => {
  it("picks a step that keeps labels apart", () => {
    expect(rulerStep(20)).toBe(5); // 5 * 20 = 100 >= 44, 2 * 20 = 40 < 44
    expect(rulerStep(50)).toBe(1);
    expect(rulerStep(4)).toBe(20);
    expect(rulerStep(0)).toBe(1000);
  });
  it("labels multiples of the step and always includes the end", () => {
    const t = rulerTicks(geom(528, 0, 24, 14));
    expect(t[0]).toEqual({ frame: 0, major: true });
    expect(t.filter((x) => x.major).map((x) => x.frame)).toEqual([0, 5, 10, 15, 20]);
    expect(t[t.length - 1]!.frame).toBe(24);
    // Few pixels per frame: only labelled ticks.
    const sparse = rulerTicks(geom(228, 0, 100, 14));
    expect(sparse.every((x) => x.major || x.frame === 100)).toBe(true);
  });
});

describe("formatFrame", () => {
  it("pads to the clip length", () => {
    expect(formatFrame(7, 24)).toBe("07 / 24");
    expect(formatFrame(7, 240)).toBe("007 / 240");
    expect(formatFrame(-3, 24)).toBe("00 / 24");
  });
});

describe("LatestSender", () => {
  it("keeps one request in flight and sends only the newest pending value", async () => {
    const sent: number[] = [];
    const resolvers: Array<() => void> = [];
    let inflight = 0;
    let maxInflight = 0;
    const s = new LatestSender<number>(
      (v) =>
        new Promise<void>((res) => {
          sent.push(v);
          inflight++;
          maxInflight = Math.max(maxInflight, inflight);
          resolvers.push(() => {
            inflight--;
            res();
          });
        }),
    );
    s.push(1);
    s.push(2);
    s.push(3);
    s.push(4);
    expect(sent).toEqual([1]);
    resolvers.shift()!();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(sent).toEqual([1, 4]); // 2 and 3 were superseded
    resolvers.shift()!();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(sent).toEqual([1, 4]);
    expect(maxInflight).toBe(1);
  });
  it("survives a failing send", async () => {
    const seen: number[] = [];
    const orig = console.error;
    console.error = () => undefined;
    const s = new LatestSender<number>(async (v) => {
      seen.push(v);
      if (v === 1) throw new Error("boom");
    });
    s.push(1);
    await new Promise((r) => setTimeout(r, 0));
    s.push(2);
    await new Promise((r) => setTimeout(r, 0));
    console.error = orig;
    expect(seen).toEqual([1, 2]);
  });
});

describe("ScrubTracker", () => {
  it("drops repeats", () => {
    const t = new ScrubTracker();
    expect(t.next(3)).toBe(3);
    expect(t.next(3)).toBeNull();
    expect(t.next(4)).toBe(4);
    t.reset();
    expect(t.next(4)).toBe(4);
  });
});
