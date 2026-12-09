// How the P2 panels reach Rust: one dispatcher, installed by main.ts, that sends a panel
// action and applies the returned ViewModel. Panels import `panel` and never see the api.
import type { PanelAction } from "../panel-types";

let dispatcher: (a: PanelAction) => Promise<unknown> = () => Promise.resolve();
let slider: { begin(field: string): void; end(field: string): void } = { begin: () => undefined, end: () => undefined };

export function setPanelDispatcher(
  d: (a: PanelAction) => Promise<unknown>,
  gesture: { begin(field: string): void; end(field: string): void },
): void {
  dispatcher = d;
  slider = gesture;
}

/** Send a panel action. */
export function panel(a: PanelAction): Promise<unknown> {
  return dispatcher(a);
}

/** Open and close one undo step around a slider drag or a text edit (Properties gestures). */
export function gesture(field: string): { begin(): void; end(): void } {
  return { begin: () => slider.begin(field), end: () => slider.end(field) };
}
