// Animate-mode "Mix" section (preview mix tracks: clip, weight, additive or override, mask,
// evaluated with the active clip; view state only) and the masks editor (create a mask from the
// selected bones, include descendants).
import type { ViewModel } from "../api";
import { el } from "../dom";
import type { MaskItem, MixItem, RiggingView } from "../panel-types";
import { panel } from "./bus";
import { fillSelect, iconButton, section, smallButton, textInput } from "./ui";

function mixRow(m: MixItem, r: RiggingView): HTMLElement {
  const row = el("div", `mix-row${m.enabled ? "" : " off"}`);
  const on = el("input");
  on.type = "checkbox";
  on.checked = m.enabled;
  on.title = "Enable this track in the preview";
  on.addEventListener("change", () => void panel({ type: "mix_edit", id: m.id, field: "enabled", value: on.checked }));
  const clip = el("select", "select-input");
  fillSelect(clip, r.clips.map((c) => ({ value: c.id, label: c.name })), m.clip);
  clip.addEventListener("change", () => {
    void panel({ type: "mix_edit", id: m.id, field: "clip", value: clip.value });
    clip.blur();
  });
  const w = el("input", "ik-mix");
  w.type = "range";
  w.min = "0";
  w.max = "1";
  w.step = "0.01";
  w.value = String(m.weight);
  w.title = "Weight";
  const wo = el("span", "mono ik-out", m.weight.toFixed(2));
  w.addEventListener("input", () => {
    wo.textContent = Number(w.value).toFixed(2);
    void panel({ type: "mix_edit", id: m.id, field: "weight", value: Number(w.value) });
  });
  const mode = el("select", "select-input");
  fillSelect(mode, [{ value: "override", label: "Override" }, { value: "additive", label: "Additive" }], m.additive ? "additive" : "override");
  mode.addEventListener("change", () => {
    void panel({ type: "mix_edit", id: m.id, field: "additive", value: mode.value === "additive" });
    mode.blur();
  });
  const mask = el("select", "select-input");
  fillSelect(mask, [{ value: "", label: "Whole rig" }, ...r.masks.map((x) => ({ value: x.id, label: x.name }))], m.mask);
  mask.addEventListener("change", () => {
    void panel({ type: "mix_edit", id: m.id, field: "mask", value: mask.value });
    mask.blur();
  });
  const l1 = el("div", "ik-line");
  l1.append(on, clip, iconButton("trash", "Remove mix track", () => panel({ type: "mix_remove", id: m.id })));
  const l2 = el("div", "ik-line");
  l2.append(el("span", "flabel", "Weight"), w, wo);
  const l3 = el("div", "ik-line");
  l3.append(mode, mask);
  row.append(l1, l2, l3);
  return row;
}

function maskRow(m: MaskItem): HTMLElement {
  const row = el("div", "mask-row");
  const name = textInput("pname-in grow", (v) => void panel({ type: "mask_edit", id: m.id, name: v }));
  name.value = m.name;
  name.defaultValue = m.name;
  const desc = el("label", "check-row");
  const cb = el("input");
  cb.type = "checkbox";
  cb.checked = m.includeDescendants;
  cb.addEventListener("change", () => void panel({ type: "mask_edit", id: m.id, include_descendants: cb.checked }));
  desc.append(cb, el("span", "", "Descendants"));
  desc.title = "Also cover every bone below the listed bones";
  const set = smallButton("From selection", "Replace the mask's bones with the selected bones", () => panel({ type: "mask_edit", id: m.id, from_selection: true }));
  const top = el("div", "ik-line");
  top.append(name, desc, set, iconButton("trash", "Remove mask", () => panel({ type: "mask_remove", id: m.id })));
  row.append(top, el("div", "dim small", `${m.bones.join(", ")} · covers ${m.covered} bone${m.covered === 1 ? "" : "s"}`));
  return row;
}

export class MixPanel {
  readonly root = el("div", "mix-panel");
  private sig = "";

  update(v: ViewModel): void {
    const r = v.panels.rigging;
    const animate = v.mode === "animate";
    const sig = JSON.stringify([r.mix, r.masks, r.clips, animate, r.selectedBones]);
    if (sig === this.sig) return;
    if (this.root.contains(document.activeElement) && document.activeElement instanceof HTMLInputElement) return;
    if (this.root.querySelector("input[type=range]:active")) return;
    this.sig = sig;

    const add = smallButton("Add track", "Preview another clip at the same time as the active one", () => panel({ type: "mix_add" }));
    add.disabled = !animate || r.clips.length === 0;
    const mix = section("Mix", [add]);
    if (!animate) mix.body.append(el("div", "empty pad", "Switch to Animate mode to preview mix tracks."));
    else if (r.mix.length === 0) mix.body.append(el("div", "empty pad", "No mix tracks. Add one to play another clip over the active clip (preview only, not saved)."));
    for (const m of r.mix) mix.body.append(mixRow(m, r));

    const addMask = smallButton("From selection", "New mask covering the selected bones", () => panel({ type: "mask_add", include_descendants: false }));
    addMask.disabled = r.selectedBones === 0;
    const addTree = smallButton("With descendants", "New mask covering the selected bones and everything below them", () => panel({ type: "mask_add", include_descendants: true }));
    addTree.disabled = r.selectedBones === 0;
    const masks = section("Masks", [addMask, addTree]);
    if (r.masks.length === 0) masks.body.append(el("div", "empty pad", "No masks. Select bones and create one to limit a mix track to them."));
    for (const m of r.masks) masks.body.append(maskRow(m));
    this.root.replaceChildren(mix.root, masks.root);
  }
}
