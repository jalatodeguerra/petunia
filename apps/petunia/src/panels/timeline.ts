// The timeline strip of Animate mode: transport, frame ruler with scrubbing and one summary row of
// key diamonds for the selected bones. It owns its DOM and updates it incrementally (the playhead
// moves every frame during playback), so the later dope sheet can grow out of this module.
import type { JumpTarget, ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import { LatestSender, ScrubTracker, formatFrame, frameToX, geom, rulerTicks, xToFrame, type TrackGeom } from "./timeline-logic";

export interface TimelineActions {
  play(): void;
  pause(): void;
  jump(to: JumpTarget): void;
  stepFrame(delta: number): void;
  /** Scrub: the newest frame wins, one request in flight. */
  setFrame(frame: number): Promise<unknown>;
  setLoop(on: boolean): void;
  selectClip(id: string): void;
  newClip(): void;
  deleteClip(): void;
  renameClip(name: string): void;
  setLength(frames: number): void;
}

function ib(name: Parameters<typeof icon>[0], title: string, onClick: () => void): HTMLButtonElement {
  const b = button("ibtn", "", { title });
  b.append(icon(name, 13));
  b.addEventListener("click", () => {
    onClick();
    b.blur();
  });
  return b;
}

export class Timeline {
  // head
  private readonly playBtn = button("play", "", { title: "Play / pause (Space)" });
  private readonly loopBtn = button("ibtn loop", "", { title: "Loop" });
  private readonly readout = el("span", "field-box mono", "00 / 24");
  private readonly fps = el("span", "dim", "");
  private readonly clipSelect = el("select", "select-input clip-select");
  private readonly clipName = el("input", "pname-in clip-name");
  private readonly endInput = el("input", "field-box mono end-in");
  private readonly pending = el("span", "pending-chip", "Pose not keyed · press I");
  private renaming = false;
  // body
  private readonly rulerTrack = el("div", "tl-track tl-ruler-track");
  private readonly sumTrack = el("div", "tl-track");
  private readonly layer = el("div", "tl-layer");
  private readonly playhead = el("div", "tl-playhead");
  private readonly badge = el("span", "mono", "0");
  private readonly scrub = new LatestSender<number>((f) => this.a.setFrame(f));
  private readonly tracker = new ScrubTracker();
  private ro: ResizeObserver | null = null;
  private g: TrackGeom = geom(0, 0, 24);
  private view: ViewModel | null = null;
  private tickSig = "";
  private keySig = "";
  private clipSig = "";

  constructor(private readonly a: TimelineActions) {
    this.playBtn.addEventListener("click", () => {
      if (this.view?.animation.playing) this.a.pause();
      else this.a.play();
      this.playBtn.blur();
    });
    this.loopBtn.append(icon("loop", 13));
    this.loopBtn.addEventListener("click", () => {
      this.a.setLoop(!this.view?.animation.looping);
      this.loopBtn.blur();
    });
    this.clipSelect.addEventListener("change", () => {
      this.a.selectClip(this.clipSelect.value);
      this.clipSelect.blur();
    });
    this.clipName.hidden = true;
    this.clipName.spellcheck = false;
    const done = (commit: boolean) => {
      if (!this.renaming) return;
      this.renaming = false;
      const name = this.clipName.value.trim();
      this.clipName.hidden = true;
      this.clipSelect.hidden = false;
      if (commit && name) this.a.renameClip(name);
    };
    this.clipName.addEventListener("keydown", (e) => {
      if (e.key === "Enter") done(true);
      else if (e.key === "Escape") done(false);
    });
    this.clipName.addEventListener("blur", () => done(true));
    this.endInput.type = "number";
    this.endInput.min = "1";
    this.endInput.addEventListener("change", () => {
      const n = Math.round(Number(this.endInput.value));
      if (Number.isFinite(n) && n >= 1) this.a.setLength(n);
      this.endInput.blur();
    });
    this.endInput.addEventListener("keydown", (e) => {
      if (e.key === "Enter") this.endInput.blur();
    });
    this.pending.hidden = true;
    this.pending.title = "Auto-key is off: the pose is temporary until you insert a key (I) and is dropped when the frame changes";
    this.layer.append(this.playhead);
    this.playhead.append(this.badge);
    this.layer.addEventListener("pointerdown", (e) => this.down(e));
  }

  /** Build the transport into `head` (after the caller's tabs) and the strip into `body`. */
  mount(head: HTMLElement, body: HTMLElement): void {
    this.ro?.disconnect();
    const rename = ib("pencil", "Rename clip", () => this.startRename());
    head.append(
      el("span", "vdiv"),
      ib("first", "Jump to start (Shift+Left)", () => this.a.jump("start")),
      ib("prev", "Previous frame (Left)", () => this.a.stepFrame(-1)),
      this.playBtn,
      ib("next", "Next frame (Right)", () => this.a.stepFrame(1)),
      ib("last", "Jump to end (Shift+Right)", () => this.a.jump("end")),
      this.loopBtn,
      this.readout,
      this.fps,
      this.clipSelect,
      this.clipName,
      rename,
      ib("plus", "New clip", () => this.a.newClip()),
      ib("trash", "Delete clip", () => this.a.deleteClip()),
      el("span", "dim ml", "Start"),
      el("span", "field-box mono", "0"),
      el("span", "dim", "End"),
      this.endInput,
      el("span", "grow"),
      this.pending,
    );

    const tl = el("div", "tl");
    const ruler = el("div", "tl-ruler");
    const filt = el("div", "tl-left dim");
    filt.append(icon("key", 12), el("span", "", "Keys"));
    ruler.append(filt, this.rulerTrack);
    const rows = el("div", "tl-rows");
    const row = el("div", "tl-row sum");
    const left = el("div", "tl-left");
    left.append(el("span", "", "Summary"), el("span", "dim small", "selected bones"));
    row.append(left, this.sumTrack);
    rows.append(row);
    tl.append(ruler, rows, this.layer);
    body.className = "bottom-body";
    body.append(tl);
    this.tickSig = this.keySig = this.clipSig = "";
    this.ro = new ResizeObserver(() => {
      if (this.view) this.update(this.view);
    });
    this.ro.observe(this.rulerTrack);
    if (this.view) this.update(this.view);
  }

  dispose(): void {
    this.ro?.disconnect();
    this.ro = null;
  }

  private startRename(): void {
    const clip = this.view?.animation.clips.find((c) => c.id === this.view?.animation.clip);
    if (!clip) return;
    this.renaming = true;
    this.clipName.value = clip.name;
    this.clipSelect.hidden = true;
    this.clipName.hidden = false;
    this.clipName.focus();
    this.clipName.select();
  }

  private frameAt(clientX: number): number {
    const r = this.rulerTrack.getBoundingClientRect();
    return xToFrame(clientX - r.left, this.g);
  }

  private down(e: PointerEvent): void {
    if (e.button !== 0) return;
    e.preventDefault();
    this.layer.setPointerCapture(e.pointerId);
    this.tracker.reset();
    const send = (clientX: number) => {
      const f = this.tracker.next(this.frameAt(clientX));
      if (f !== null) this.scrub.push(f);
    };
    send(e.clientX);
    const move = (m: PointerEvent) => send(m.clientX);
    const up = () => {
      this.layer.removeEventListener("pointermove", move);
      this.layer.removeEventListener("pointerup", up);
      this.layer.removeEventListener("pointercancel", up);
    };
    this.layer.addEventListener("pointermove", move);
    this.layer.addEventListener("pointerup", up);
    this.layer.addEventListener("pointercancel", up);
  }

  update(v: ViewModel): void {
    this.view = v;
    const an = v.animation;
    const width = this.rulerTrack.clientWidth;
    this.g = geom(width, 0, an.end);

    // transport
    this.playBtn.replaceChildren(icon(an.playing ? "pause" : "play", 13));
    this.playBtn.classList.toggle("on", an.playing);
    this.loopBtn.classList.toggle("on", an.looping);
    this.readout.textContent = formatFrame(an.frame, an.end);
    this.fps.textContent = `${Number(an.fps.toFixed(2))} fps`;
    if (document.activeElement !== this.endInput) this.endInput.value = String(an.end);
    this.pending.hidden = !an.pending;

    const clipSig = JSON.stringify([an.clip, an.clips.map((c) => [c.id, c.name])]);
    if (clipSig !== this.clipSig) {
      this.clipSig = clipSig;
      this.clipSelect.replaceChildren();
      for (const c of an.clips) {
        const o = el("option", "", c.name);
        o.value = c.id;
        this.clipSelect.append(o);
      }
      if (an.clips.length === 0) {
        const o = el("option", "", "No clip");
        o.value = "";
        this.clipSelect.append(o);
      }
      this.clipSelect.value = an.clip ?? "";
    }

    // ruler and key diamonds (rebuilt only when their inputs change)
    const tickSig = `${width}|${an.end}`;
    if (tickSig !== this.tickSig) {
      this.tickSig = tickSig;
      this.rulerTrack.replaceChildren();
      for (const t of rulerTicks(this.g)) {
        const tick = el("div", `tick${t.major ? " major" : ""}`);
        tick.style.left = `${frameToX(t.frame, this.g)}px`;
        if (t.major) tick.append(el("span", "mono", String(t.frame)));
        else tick.style.height = "5px";
        this.rulerTrack.append(tick);
      }
      this.keySig = "";
    }
    const keySig = `${tickSig}|${an.keys.join(",")}`;
    if (keySig !== this.keySig) {
      this.keySig = keySig;
      this.sumTrack.replaceChildren();
      for (const f of an.keys) {
        const k = el("div", "tl-key");
        k.style.left = `${frameToX(f, this.g)}px`;
        k.title = `Key at frame ${f}`;
        this.sumTrack.append(k);
      }
    }

    // The playhead layer covers the track column only (it starts after the 170px label column).
    const x = frameToX(an.frameF, this.g);
    this.playhead.style.left = `${x}px`;
    this.badge.textContent = String(an.frame);
  }
}
