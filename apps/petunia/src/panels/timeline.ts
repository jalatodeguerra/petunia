// The timeline of Animate mode: the transport in the panel header and the dope sheet (layers,
// cels and bone keys, dopesheet.ts) as its body. It owns its DOM and updates it incrementally (the
// playhead moves every frame during playback).
import type { JumpTarget, ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import { DopeSheet, type DopeActions } from "./dopesheet";
import { formatFrame } from "./timeline-logic";

export interface TimelineActions extends DopeActions {
  play(): void;
  pause(): void;
  jump(to: JumpTarget): void;
  stepFrame(delta: number): void;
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
  private readonly sheet: DopeSheet;
  private view: ViewModel | null = null;
  private clipSig = "";

  constructor(private readonly a: TimelineActions) {
    this.sheet = new DopeSheet(a);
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
  }

  /** Build the transport into `head` (after the caller's tabs) and the strip into `body`. */
  mount(head: HTMLElement, body: HTMLElement): void {
    this.mountHead(head);
    this.sheet.mount(body);
    if (this.view) this.update(this.view);
  }

  /** Only the transport (the graph editor shares it). */
  mountHead(head: HTMLElement): void {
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

    this.clipSig = "";
    if (this.view) this.updateHead(this.view);
  }

  dispose(): void {
    this.sheet.dispose();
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

  update(v: ViewModel): void {
    this.updateHead(v);
    this.sheet.update(v);
  }

  /** Update the transport only. */
  updateHead(v: ViewModel): void {
    this.view = v;
    const an = v.animation;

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
  }
}
