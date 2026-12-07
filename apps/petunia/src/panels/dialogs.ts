import { el } from "../dom";

interface Choice<T> {
  label: string;
  value: T;
  primary?: boolean;
}

function modal<T>(title: string, message: string, choices: Choice<T>[], cancelValue: T): Promise<T> {
  return new Promise((resolve) => {
    const back = el("div", "modal-back");
    const box = el("div", "modal");
    const btns = el("div", "modal-btns");
    const done = (v: T) => {
      window.removeEventListener("keydown", onKey, true);
      back.remove();
      resolve(v);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        done(cancelValue);
      }
    };
    window.addEventListener("keydown", onKey, true);
    let first: HTMLButtonElement | null = null;
    for (const c of choices) {
      const b = el("button", c.primary ? "btn primary" : "btn", c.label);
      b.addEventListener("click", () => done(c.value));
      if (c.primary) first = b;
      btns.append(b);
    }
    box.append(el("div", "modal-title", title), el("div", "modal-msg", message), btns);
    back.append(box);
    document.body.append(back);
    first?.focus();
  });
}

export type UnsavedChoice = "save" | "discard" | "cancel";

export function confirmUnsaved(what: string): Promise<UnsavedChoice> {
  return modal<UnsavedChoice>(
    "Unsaved changes",
    `The project has unsaved changes. Save them before ${what}?`,
    [
      { label: "Save", value: "save", primary: true },
      { label: "Don't save", value: "discard" },
      { label: "Cancel", value: "cancel" },
    ],
    "cancel",
  );
}

export function confirmOverwrite(path: string, reason: string): Promise<boolean> {
  return modal<boolean>(
    "Overwrite?",
    `${reason}\n\n${path}`,
    [
      { label: "Overwrite", value: true, primary: true },
      { label: "Cancel", value: false },
    ],
    false,
  );
}
