// Events: the definitions of the skeleton (name and default int, float and string payload) and
// the payload editor of the event key selected in the dope sheet's Events row.
import type { ViewModel } from "../api";
import { el } from "../dom";
import type { EventDefView, EventKeyView, EventsView } from "../panel-types";
import { gesture, panel } from "./bus";
import { iconButton, section, smallButton, textInput } from "./ui";

function numberInput(value: number, step: string, commit: (n: number) => void, field: string): HTMLInputElement {
  const i = el("input", "field-box mono ev-num");
  i.type = "number";
  i.step = step;
  i.value = String(value);
  i.defaultValue = String(value);
  const g = gesture(field);
  i.addEventListener("focus", () => g.begin());
  i.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") i.blur();
  });
  i.addEventListener("change", () => {
    const n = Number(i.value);
    if (Number.isFinite(n)) commit(n);
  });
  i.addEventListener("blur", () => g.end());
  return i;
}

function defRow(d: EventDefView): HTMLElement {
  const row = el("div", "ev-row");
  const send = (patch: Partial<EventDefView>) => {
    const n = { ...d, ...patch };
    void panel({ type: "event_set", id: d.id, name: n.name, int: Math.trunc(n.int), float: n.float, string: n.string });
  };
  const name = textInput("pname-in ev-name", (v) => send({ name: v.trim() || d.name }));
  name.value = d.name;
  name.defaultValue = d.name;
  name.title = "Event name (event keys fire by name)";
  const int = numberInput(d.int, "1", (n) => send({ int: n }), `ev_int_${d.id}`);
  int.title = "Default int payload";
  const flt = numberInput(d.float, "0.1", (n) => send({ float: n }), `ev_float_${d.id}`);
  flt.title = "Default float payload";
  const str = textInput("field-box ev-str", (v) => send({ string: v }));
  str.value = d.string;
  str.defaultValue = d.string;
  str.title = "Default string payload";
  str.placeholder = "string";
  row.append(name, int, flt, str, iconButton("trash", "Remove definition (keys keep their name)", () => panel({ type: "event_remove", id: d.id })));
  return row;
}

function keyEditor(k: EventKeyView): HTMLElement {
  const sec = section(`Event key at frame ${k.frame}`);
  const send = (patch: Partial<EventKeyView>) => {
    const n = { ...k, ...patch };
    void panel({ type: "event_key_set", time: k.t, name: n.name, int: Math.trunc(n.int), float: n.float, string: n.string });
  };
  const row = el("div", "ev-row");
  const name = textInput("pname-in ev-name", (v) => send({ name: v.trim() || k.name }));
  name.value = k.name;
  name.defaultValue = k.name;
  const str = textInput("field-box ev-str", (v) => send({ string: v }));
  str.value = k.string;
  str.defaultValue = k.string;
  row.append(
    name,
    numberInput(k.int, "1", (n) => send({ int: n }), "evk_int"),
    numberInput(k.float, "0.1", (n) => send({ float: n }), "evk_float"),
    str,
  );
  sec.body.append(row);
  return sec.root;
}

export class EventsPanel {
  readonly root = el("div", "events-panel");
  private sig = "";
  private view: EventsView | null = null;

  constructor() {
    this.root.addEventListener("focusout", () => {
      setTimeout(() => {
        if (!this.root.contains(document.activeElement)) this.render(true);
      }, 0);
    });
  }

  update(v: ViewModel): void {
    this.view = v.panels.events;
    this.render(false);
  }

  private render(force: boolean): void {
    const v = this.view;
    if (!v) return;
    const sig = JSON.stringify(v);
    if (!force && sig === this.sig) return;
    if (!force && this.root.contains(document.activeElement) && document.activeElement instanceof HTMLInputElement) return;
    this.sig = sig;
    const add = smallButton("Add event", "Define a named event with default payload", () => panel({ type: "event_add" }));
    const sec = section("Events", [add]);
    const head = el("div", "ev-row dim small");
    head.append(el("span", "ev-name", "Name"), el("span", "ev-num", "Int"), el("span", "ev-num", "Float"), el("span", "ev-str", "String"), el("span"));
    if (v.defs.length > 0) sec.body.append(head);
    for (const d of v.defs) sec.body.append(defRow(d));
    if (v.defs.length === 0) {
      sec.body.append(el("div", "empty pad", "No events yet. Add one, then key it with the + on the Events row of the dope sheet (Animate mode)."));
    }
    sec.body.append(el("div", "dim small pad", `${v.keys} event key${v.keys === 1 ? "" : "s"} in this clip`));
    this.root.replaceChildren(sec.root);
    if (v.selected) this.root.append(keyEditor(v.selected));
  }
}
