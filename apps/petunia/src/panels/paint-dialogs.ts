// Dialog of Paint mode: the confirmation before an imported layer becomes Petunia-drawn.
import { el } from "../dom";

export function confirmConvert(message: string): Promise<boolean> {
  return new Promise((resolve) => {
    const back = el("div", "modal-back");
    const box = el("div", "modal");
    const btns = el("div", "modal-btns");
    const done = (v: boolean) => {
      window.removeEventListener("keydown", onKey, true);
      back.remove();
      resolve(v);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        done(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    const ok = el("button", "btn primary", "Convert and draw");
    ok.addEventListener("click", () => done(true));
    const no = el("button", "btn", "Cancel");
    no.addEventListener("click", () => done(false));
    btns.append(ok, no);
    box.append(el("div", "modal-title", "Draw on an imported layer?"), el("div", "modal-msg", message), btns);
    back.append(box);
    document.body.append(back);
    ok.focus();
  });
}

/** A short message over the viewport that fades by itself. */
export function toast(host: HTMLElement, message: string): void {
  host.querySelector(".paint-toast")?.remove();
  const t = el("div", "paint-toast", message);
  host.append(t);
  window.setTimeout(() => t.remove(), 3500);
}
