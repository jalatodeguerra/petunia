// The Skins tab: the skin list (add, rename, remove, preview), "edit in skin" and, per slot,
// which skins override each attachment placeholder.
import type { ViewModel } from "../api";
import { button, el } from "../dom";
import { icon } from "../icons";
import type { SkinsView } from "../panel-types";
import { panel } from "./bus";
import { iconButton, section, smallButton, textInput } from "./ui";

export class SkinsPanel {
  readonly root = el("div", "skins-panel");
  private view: SkinsView | null = null;
  private sig = "";
  private editing: string | null = null;

  constructor() {
    this.root.addEventListener("focusout", () => {
      setTimeout(() => {
        if (!this.root.contains(document.activeElement)) this.render(true);
      }, 0);
    });
  }

  update(v: ViewModel): void {
    this.view = v.panels.skins;
    this.render(false);
  }

  private render(force: boolean): void {
    const v = this.view;
    if (!v) return;
    const sig = JSON.stringify([v, this.editing]);
    if (!force && sig === this.sig) return;
    if (!force && this.root.contains(document.activeElement) && document.activeElement instanceof HTMLInputElement) return;
    this.sig = sig;
    this.root.replaceChildren(this.skinList(v), this.slotList(v));
  }

  private skinList(v: SkinsView): HTMLElement {
    const add = smallButton("Add skin", "Add a skin that overrides attachments of the default skin", () => panel({ type: "skin_add" }));
    const sec = section("Skins", [add]);
    for (const s of v.skins) {
      const row = el("div", `skin-row${s.preview ? " on" : ""}`);
      const eye = button(`vis${s.preview ? "" : " off"}`, "", { title: s.preview ? "Previewed in the viewport" : "Preview this skin in the viewport" });
      eye.append(icon("eye", 13));
      eye.addEventListener("click", () => void panel({ type: "skin_preview", skin: s.isDefault ? null : s.id }));
      row.append(eye);
      if (this.editing === s.id) {
        const inp = textInput("pname-in grow", (name) => {
          this.editing = null;
          void panel({ type: "skin_rename", skin: s.id, name });
        });
        inp.value = s.name;
        inp.defaultValue = s.name;
        inp.addEventListener("blur", () => {
          this.editing = null;
        });
        row.append(inp);
        queueMicrotask(() => {
          inp.focus();
          inp.select();
        });
      } else {
        const name = el("span", "grow lbl", s.name);
        name.title = s.isDefault ? "The default skin" : "Double-click to rename";
        if (!s.isDefault) {
          name.addEventListener("dblclick", () => {
            this.editing = s.id;
            this.render(true);
          });
        }
        row.append(name);
      }
      row.append(el("span", "dim small", `${s.payloads} attachment${s.payloads === 1 ? "" : "s"}`));
      if (s.isDefault) row.append(el("span", "tag", "default"));
      else row.append(iconButton("trash", "Remove skin", () => panel({ type: "skin_remove", skin: s.id })));
      row.addEventListener("click", () => void panel({ type: "skin_preview", skin: s.isDefault ? null : s.id }));
      sec.body.append(row);
    }
    const edit = el("label", "check-row skin-edit");
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = v.editInSkin;
    cb.disabled = v.preview === null;
    cb.addEventListener("change", () => void panel({ type: "skin_edit_in", on: cb.checked }));
    edit.append(cb, el("span", "", v.editInSkin ? `Edit in skin: attachment edits go to ${v.editSkin}` : "Edit in skin"));
    edit.title = v.preview === null ? "Preview a skin other than the default first" : "Attachment edits write the previewed skin's own payload instead of the default skin's";
    sec.body.append(edit);
    return sec.root;
  }

  private slotList(v: SkinsView): HTMLElement {
    const sec = section("Slots");
    const canOverride = v.preview !== null;
    if (v.slots.length === 0) sec.body.append(el("div", "empty pad", "No slots."));
    for (const slot of v.slots) {
      const box = el("div", "slot-skins");
      box.append(el("div", "strong", slot.name));
      if (slot.placeholders.length === 0) box.append(el("div", "dim small", "No attachments."));
      for (const p of slot.placeholders) {
        const row = el("div", "ph-row");
        const ov = el("input");
        ov.type = "checkbox";
        ov.checked = p.overriddenHere;
        ov.disabled = !canOverride;
        ov.title = canOverride ? `Give ${v.editSkin || "this skin"} its own payload for this attachment` : "Preview a non-default skin to override attachments";
        ov.addEventListener("change", () => void panel({ type: "skin_override", slot: slot.slot, attachment: p.attachment, on: ov.checked }));
        row.append(ov, el("span", "grow", p.label), el("span", "dim small", p.skins.join(", ")));
        box.append(row);
      }
      sec.body.append(box);
    }
    return sec.root;
  }
}
