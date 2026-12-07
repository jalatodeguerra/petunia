import "./styles.css";
import { api, inTauri, type ViewModel } from "./api";
import { buildLayout } from "./layout";
import { MenuBar } from "./panels/menubar";
import { Outliner } from "./panels/outliner";
import { Properties } from "./panels/properties";
import { StatusBar } from "./panels/statusbar";
import { mountTimeline } from "./panels/timeline";
import { confirmOverwrite, confirmUnsaved } from "./panels/dialogs";
import { ViewportRenderer, HINT } from "./viewport/renderer";
import { attachInput } from "./viewport/input";
import { el } from "./dom";

const root = document.getElementById("app")!;

function report(e: unknown): void {
  console.error(e);
}

function start(): void {
  const areas = buildLayout(root);
  let view: ViewModel | null = null;
  const renderer = new ViewportRenderer(areas.viewport);
  const hint = el("div", "vp-hint", HINT);
  areas.viewport.append(hint);

  const apply = (v: ViewModel) => {
    view = v;
    menubar.update(v);
    outliner.update(v);
    props.update(v);
    status.update(v);
    renderer.setView(v);
  };
  const run = (p: Promise<ViewModel>) => p.then(apply).catch(report);

  const doSaveAs = async (): Promise<boolean> => {
    const r = await api.saveAs();
    apply(r.view);
    if (r.conflict) {
      if (!(await confirmOverwrite(r.conflict.path, r.conflict.reason))) return false;
      apply(await api.saveAsOverwrite(r.conflict.path));
    }
    return !view?.dirty;
  };
  const doSave = async (): Promise<boolean> => {
    const r = await api.save();
    apply(r.view);
    if (r.request === "save_as") return doSaveAs();
    return !view?.dirty;
  };
  /** Run `action` after resolving unsaved changes; returns false if the user cancelled. */
  const guarded = async (what: string, action: () => Promise<void>): Promise<void> => {
    try {
      if (view?.dirty) {
        const c = await confirmUnsaved(what);
        if (c === "cancel") return;
        if (c === "save" && !(await doSave())) return;
      }
      await action();
    } catch (e) {
      report(e);
    }
  };
  const quit = () => guarded("quitting", () => api.quit());

  const menubar = new MenuBar(areas.menubar, {
    newProject: () => void guarded("creating a new project", async () => apply(await api.newProject())),
    open: () => void guarded("opening another project", async () => apply(await api.openProject())),
    save: () => void doSave().catch(report),
    saveAs: () => void doSaveAs().catch(report),
    quit: () => void quit(),
    undo: () => void run(api.undo()),
    redo: () => void run(api.redo()),
    addBone: () => void run(api.addBone()),
    frameAll: () => void run(api.frameAll()),
    togglePixelMode: () => void run(api.setPixelMode(!view?.pixelMode)),
  });
  const outliner = new Outliner(areas.outliner, {
    select: (id, shift) => void run(api.selectBone(id, shift)),
    addBone: () => void run(api.addBone()),
  });
  const props = new Properties(areas.properties, {
    editBegin: (f) => void run(api.editBegin(f)),
    editEnd: (f) => void run(api.editEnd(f)),
    set: (b, f, v) => void run(api.setBoneField(b, f, v)),
  });
  const status = new StatusBar(areas.statusbar);
  mountTimeline(areas.timeline);

  attachInput({
    viewport: areas.viewport,
    send: async (events, textFocus, inside) => {
      const r = await api.input(events, textFocus, inside);
      apply(r.view);
      if (r.request === "save_as") await doSaveAs();
    },
  });
  areas.viewport.addEventListener("pointerenter", () => hint.classList.add("on"));
  areas.viewport.addEventListener("pointerleave", () => hint.classList.remove("on"));

  const ro = new ResizeObserver(() => {
    const r = areas.viewport.getBoundingClientRect();
    renderer.resize(r.width, r.height);
    void run(api.resize(r.width, r.height));
  });
  ro.observe(areas.viewport);

  void api.onCloseRequested(() => void quit()).catch(report);
  void run(api.getView());
}

if (inTauri()) {
  start();
} else {
  root.replaceChildren(
    el("div", "notice", "Petunia must be run inside the Tauri shell (npm run tauri dev). The Tauri runtime was not found."),
  );
}
