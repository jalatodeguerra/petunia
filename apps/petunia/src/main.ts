import "./styles.css";
import "./panels.css";
import { api, inTauri, type ExportKind, type ImportKind, type ImportTarget, type ProjectKind, type ViewModel } from "./api";
import { buildCommands, type Actions } from "./commands";
import { button, el } from "./dom";
import { buildLayout } from "./layout";
import {
  MODE_ACCENT,
  collectionMenuKeyApplies,
  formatZoom,
  nextMode,
  shouldCycleModeOnTab,
  shouldPreventTabDefault,
  viewportLabel,
  type Mode,
} from "./logic";
import { MenuBar } from "./panels/menubar";
import { Modebar } from "./panels/modebar";
import { Outliner } from "./panels/outliner";
import { Palette } from "./panels/palette";
import { Properties } from "./panels/properties";
import type { IkActions } from "./panels/constraints";
import { StatusBar } from "./panels/statusbar";
import { BottomPanel } from "./panels/bottom";
import { ToolShelf } from "./panels/toolshelf";
import { MeshPanel } from "./panels/mesh";
import { meshApi } from "./mesh-api";
import { confirmOverwrite, confirmUnsaved } from "./panels/dialogs";
import { SourcesDialog, exportDialog, importReportDialog, messageDialog, recoveryDialog } from "./panels/io-dialogs";
import { EXPORT_TITLE, reportNeedsDialog } from "./io-logic";
import { setPanelDispatcher } from "./panels/bus";
import { openCollectionMenu } from "./panels/collections";
import { ViewportRenderer } from "./viewport/renderer";
import { attachInput, isTextFocus } from "./viewport/input";
import { paintApi } from "./paint-api";
import { PaintController } from "./viewport/paint-input";
import { PaintOptionsBar } from "./panels/paint-options";
import { PaintPanel } from "./panels/paint-panel";
import { confirmConvert, toast } from "./panels/paint-dialogs";
import { rasterStore } from "./viewport/raster-store";

const root = document.getElementById("app")!;

function report(e: unknown): void {
  console.error(e);
}

function start(): void {
  const areas = buildLayout(root);
  let view: ViewModel | null = null;
  let mode: Mode = "setup";
  let pointerInViewport = false;
  const renderer = new ViewportRenderer(areas.viewport);

  // Viewport chrome: header (title, projection label, zoom) and mode placeholders.
  const vpLabel = el("span", "dim");
  const zoomValue = el("span", "mono");
  areas.vpHeader.append(el("span", "strong", "Viewport"), vpLabel, el("div", "grow"), el("span", "dim", "Zoom"), zoomValue);
  // Flip preview: the whole skeleton mirrors (instance-level skeleton_scale), nothing is edited.
  const flipBtns = (["x", "y"] as const).map((axis) => {
    const b = button("tgl small", `Flip ${axis.toUpperCase()}`, { title: `Mirror the skeleton along ${axis.toUpperCase()} (preview only)` });
    b.addEventListener("click", () => {
      actions.toggleFlip(axis);
      b.blur();
    });
    return b;
  });
  const flipBox = el("span", "vp-flip");
  flipBox.append(...flipBtns);
  areas.vpHeader.insertBefore(flipBox, areas.vpHeader.children[3] ?? null);
  const banner = el("div", "vp-banner", "Weight painting: pick a bone, then paint on the mesh");
  banner.hidden = true;
  areas.vpFrame.append(banner);

  let askingRecovery = false;
  const apply = (v: ViewModel) => {
    view = v;
    refresh();
    sources.update(v);
    // A crash left something behind: ask once, then apply the answer.
    if (v.recovery && !askingRecovery) {
      askingRecovery = true;
      void recoveryDialog(v.recovery)
        .then((c) => api.resolveRecovery(c === "recover", c === "keep"))
        .then(apply)
        .catch(report)
        .finally(() => (askingRecovery = false));
    }
  };
  const refresh = () => {
    const v = view;
    if (!v) return;
    menubar.update(v, mode);
    modebar.update(v, mode);
    outliner.update(v);
    props.update(v);
    bottom.update(v, mode);
    status.update(v, mode);
    shelf.update(v, mode);
    meshPanel.update(v, mode);
    paintOptions.update(v);
    paintPanel.update(v);
    palette.setContext({ view: v, mode });
    vpLabel.textContent = viewportLabel(mode, v.pixelMode);
    zoomValue.textContent = formatZoom(v.camera.scale);
    flipBtns.forEach((b, i) => b.classList.toggle("on", v.flip[i] === true));
    renderer.setView(v);
  };
  const run = (p: Promise<ViewModel>) => p.then(apply).catch(report);
  // The P2 panels send one tagged action each; sliders share the Properties undo gestures.
  setPanelDispatcher((a) => api.panelAction(a).then(apply).catch(report), {
    begin: (f) => void run(api.editBegin(f)),
    end: (f) => void run(api.editEnd(f)),
  });

  const setMode = (m: Mode) => {
    if (m === mode) return;
    const prev = mode;
    mode = m;
    // Animate edits the pose at the playhead; every other mode works on the rest pose.
    const base = api.setMode(m === "animate" || m === "paint" ? m : "setup");
    if (m === "weights") void run(base.then(() => meshApi.setMode("weights")));
    else if (prev === "weights") void run(base.then(() => meshApi.setMode("off")));
    else void run(base);
    areas.root.style.setProperty("--mode", MODE_ACCENT[m]);
    areas.root.dataset.mode = m;
    banner.hidden = m !== "weights";
    props.setMode(m);
    refresh();
  };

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

  const runImport = async (kind: ImportKind, target: ImportTarget): Promise<void> => {
    const r = await api.importFile(kind, target);
    apply(r.view);
    if (r.error) await messageDialog("Import failed", r.error);
    else if (reportNeedsDialog(r.report) && r.report) await importReportDialog(r.report);
  };
  const runExport = async (kind: ExportKind): Promise<void> => {
    const v = view;
    if (!v) return;
    const chosen = await exportDialog(kind, v.animation.clips, await api.exportSettings());
    if (!chosen) return;
    apply({ ...v, status: `${EXPORT_TITLE[kind]}...` });
    const r = await api.runExport(kind, chosen);
    apply(r.view);
    if (!r.ok && !r.cancelled) await messageDialog("Export failed", r.message);
  };
  const sources = new SourcesDialog({
    setLive: (path, live) => void run(api.setSourceLive(path, live)),
    reload: (path) => void run(api.reloadSource(path)),
  });

  const actions: Actions = {
    newProject: () => void guarded("creating a new project", async () => apply(await api.newProject())),
    open: () => void guarded("opening another project", async () => apply(await api.openProject())),
    save: () => void doSave().catch(report),
    saveAs: () => void doSaveAs().catch(report),
    quit: () => void quit(),
    undo: () => void run(api.undo()),
    redo: () => void run(api.redo()),
    addBone: () => void run(api.addBone()),
    selectAll: () => void run(api.selectAll()),
    deselectAll: () => void run(api.deselectAll()),
    frameAll: () => void run(api.frameAll()),
    setImportOrigin: (o) => void run(api.setImportOrigin(o)),
    togglePixelMode: () => void run(api.setPixelMode(!view?.pixelMode)),
    openPalette: () => palette.open(),
    setMode,
    setProjectType: (k: ProjectKind) => void run(api.setProjectType(k)),
    togglePlay: () => void run(view?.animation.playing ? api.pause() : api.play()),
    insertKey: () => void run(api.insertKey()),
    deleteKey: () => void run(api.deleteKey()),
    newClip: () => void run(api.newClip()),
    toggleAutoKey: () => void run(api.setAutoKey(!view?.animation.autoKey)),
    addIk: () => void run(api.addIk()),
    bakeIk: () => void run(api.bakeIk()),
    toggleOnion: () => {
      const o = view?.onion;
      void run(api.setOnion(!o?.on, o?.before ?? 2, o?.after ?? 2, o?.opacity ?? 0.35));
    },
    importAseprite: () => void runImport("aseprite", "current").catch(report),
    importPsd: () => void runImport("psd", "current").catch(report),
    importPng: () => void runImport("png", "current").catch(report),
    importAsepriteAsNewProject: () => void guarded("importing into a new project", () => runImport("aseprite", "new")),
    liveReloadSources: () => view && sources.open(view),
    exportSheet: () => void runExport("sheet").catch(report),
    exportGif: () => void runExport("gif").catch(report),
    exportRuntime: () => void runExport("runtime").catch(report),
    toggleFlip: (axis) => {
      const f = view?.flip ?? [false, false];
      void run(api.setFlip(axis === "x" ? !f[0] : f[0], axis === "y" ? !f[1] : f[1]));
    },
  };
  const ikActions: IkActions = {
    editBegin: (f) => void run(api.editBegin(f)),
    editEnd: (f) => void run(api.editEnd(f)),
    setIk: (id, field, value) => void run(api.setIk(id, field, value)),
    removeIk: (id) => void run(api.removeIk(id)),
    addIk: actions.addIk,
    bakeIk: actions.bakeIk,
  };

  const menubar = new MenuBar(areas.menubar, actions);
  const modebar = new Modebar(areas.modebar, {
    setMode,
    openPalette: () => palette.open(),
    toggleAutoKey: actions.toggleAutoKey,
    toggleOnion: actions.toggleOnion,
  });
  const outliner = new Outliner(areas.outliner, {
    select: (id, shift) => void run(api.selectBone(id, shift)),
  });
  const props = new Properties(areas.properties, {
    editBegin: (f) => void run(api.editBegin(f)),
    editEnd: (f) => void run(api.editEnd(f)),
    set: (b, f, v) => void run(api.setBoneField(b, f, v)),
    setProjectName: (n) => void run(api.setProjectName(n)),
    setProjectType: actions.setProjectType,
    setPixelMode: (on) => void run(api.setPixelMode(on)),
    ik: ikActions,
  });
  const bottom = new BottomPanel(
    areas.bottomHead,
    areas.bottomBody,
    {
      play: actions.togglePlay,
      pause: () => void run(api.pause()),
      jump: (to) => void run(api.jump(to)),
      stepFrame: (d) => void run(api.stepFrame(d)),
      // Scrubbing sends only the newest frame, one request at a time.
      setFrame: (f) => run(api.setFrame(f)),
      setLoop: (on) => void run(api.setLoop(on)),
      selectClip: (id) => void run(api.selectClip(id)),
      newClip: actions.newClip,
      deleteClip: () => void run(api.deleteClip()),
      renameClip: (n) => void run(api.renameClip(n)),
      setLength: (n) => void run(api.setClipLength(n)),
      select: (keys, mode) => void run(api.dopeSelect(keys, mode)),
      selectAll: () => void run(api.dopeSelectAll()),
      clearSelection: () => void run(api.dopeClearSelection()),
      move: (d) => void run(api.dopeMove(d)),
      duplicate: (d) => void run(api.dopeDuplicate(d)),
      deleteKeys: () => void run(api.dopeDelete()),
      setCel: (layer, frame, choice) => void run(api.dopeSetCel(layer, frame, choice)),
      unlink: () => void run(api.dopeUnlink()),
      frameDuration: (ms) => void run(api.dopeFrameDuration(ms)),
      addFrame: () => void run(api.dopeAddFrame()),
      removeFrame: () => void run(api.dopeRemoveFrame()),
      toggle: (row, what) => void run(api.layerToggle(row, what)),
      selectLayer: (row) => void run(api.selectLayer(row)),
      setOpacity: (row, p) => void run(api.setLayerOpacity(row, p)),
      setBlend: (row, b) => void run(api.setLayerBlend(row, b)),
      rename: (row, n) => void run(api.renameLayer(row, n)),
      moveLayer: (row, parent, index) => void run(api.moveLayer(row, parent, index)),
      newGroup: (wrap) => void run(api.newGroup(wrap)),
      ungroup: (row) => void run(api.ungroup(row)),
      setOnion: (on, before, after, opacity) => void run(api.setOnion(on, before, after, opacity)),
    },
    ikActions,
  );
  const status = new StatusBar(areas.statusbar);
  const shelf = new ToolShelf(
    areas.vpFrame,
    (op) => void run(api.startModal(op)),
    (tool) => void run(paintApi.setTool(tool)),
  );
  const meshPanel = new MeshPanel(areas.vpFrame, {
    setMode: (m) => void run(meshApi.setMode(m)),
    setEditorMode: (m) => setMode(m),
    convert: () => void run(meshApi.convert()),
    setGenerate: (d, n) => void run(meshApi.setGenerate(d, n)),
    retriangulate: () => void run(meshApi.retriangulate()),
    deleteVertices: () => void run(meshApi.deleteVertices()),
    select: (w) => void run(meshApi.select(w)),
    bind: () => void run(meshApi.bind()),
    autoWeights: (a, b) => void run(meshApi.autoWeights(a, b)),
    setAutoOptions: (a, b) => void run(meshApi.setAutoOptions(a, b)),
    resetWeights: () => void run(meshApi.resetWeights()),
    setBrush: (b) => void run(meshApi.setBrush(b)),
    toggleLock: (b) => void run(meshApi.toggleLock(b)),
    hitboxStart: () => void run(meshApi.hitboxStart()),
    hitboxFinish: () => void run(meshApi.hitboxFinish()),
    hitboxCancel: () => void run(meshApi.hitboxCancel()),
    hitboxSelect: (id) => void run(meshApi.hitboxSelect(id)),
    hitboxDelete: (id) => void run(meshApi.hitboxDelete(id)),
    showHitboxes: (on) => void run(meshApi.showHitboxes(on)),
  });
  // Paint mode: tool options in the mode bar, colour and palettes in the properties panel, strokes in the viewport.
  const paintOptions = new PaintOptionsBar(modebar.paintHost, run);
  const paintPanel = new PaintPanel(run);
  props.paintContent = paintPanel.root;
  const paintInput = new PaintController({
    viewport: areas.viewport,
    view: () => view,
    size: () => renderer.size,
    active: () => mode === "paint" && !palette.isOpen,
    refresh: () => api.getView().then(apply),
    setPreview: (p) => renderer.setPaintPreview(p),
    confirmConvert,
    convert: () => paintApi.convert().then(apply),
    toast: (m) => toast(areas.vpFrame, m),
  });
  void paintInput;
  rasterStore.onNotice((m) => toast(areas.vpFrame, m));
  const palette = new Palette(areas.root);
  palette.setCommands(buildCommands(actions));

  attachInput({
    viewport: areas.viewport,
    send: async (events, textFocus, inside) => {
      const r = await api.input(events, textFocus, inside);
      apply(r.view);
      if (r.request === "save_as") await doSaveAs();
    },
  });
  areas.viewport.addEventListener("pointerenter", () => (pointerInViewport = true));
  areas.viewport.addEventListener("pointerleave", () => (pointerInViewport = false));
  // M in the viewport: the bone collections menu (move the selected bones to a collection).
  let lastPointer: [number, number] = [200, 200];
  areas.viewport.addEventListener("pointermove", (e) => (lastPointer = [e.clientX, e.clientY]));
  window.addEventListener("keydown", (e) => {
    if (e.code !== "KeyM" || e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
    if (!collectionMenuKeyApplies(mode) || !pointerInViewport || isTextFocus() || !view || document.querySelector(".modal-back")) return;
    e.preventDefault();
    openCollectionMenu(lastPointer[0], lastPointer[1], view);
  });

  // UI-only keys: F3 opens the command palette, Tab cycles the mode (never while typing or in a dialog).
  window.addEventListener("keydown", (e) => {
    if (e.key === "F3") {
      e.preventDefault();
      if (palette.isOpen) palette.close();
      else palette.open();
      return;
    }
    if (e.key !== "Tab" || e.ctrlKey || e.metaKey || e.altKey) return;
    const ctx = {
      textFocus: isTextFocus(),
      dialogOpen: palette.isOpen || document.querySelector(".modal-back") !== null,
      pointerInViewport,
      nothingFocused: document.activeElement === null || document.activeElement === document.body,
    };
    if (!shouldCycleModeOnTab(ctx)) return;
    if (shouldPreventTabDefault(ctx)) {
      e.preventDefault();
      (document.activeElement as HTMLElement | null)?.blur?.();
    }
    if (!e.repeat) setMode(nextMode(mode, e.shiftKey));
  });

  // Playback: one `tick` request per animation frame with the elapsed time, never two in flight.
  // Rust owns the playhead; a slow request just means the next one carries a longer delta.
  let ticking = false;
  let lastTick = 0;
  const playLoop = (now: number) => {
    if (view?.animation.playing && !ticking) {
      const dt = lastTick > 0 ? now - lastTick : 1000 / 60;
      lastTick = now;
      ticking = true;
      api
        .tick(dt)
        .then(apply)
        .catch(report)
        .finally(() => (ticking = false));
    } else if (!view?.animation.playing) {
      lastTick = 0;
    }
    requestAnimationFrame(playLoop);
  };
  requestAnimationFrame(playLoop);

  const ro = new ResizeObserver(() => {
    const r = areas.viewport.getBoundingClientRect();
    renderer.resize(r.width, r.height);
    void run(api.resize(r.width, r.height));
  });
  ro.observe(areas.viewport);

  void api.onCloseRequested(() => void quit()).catch(report);
  // Live reload, autosave and recovery run in the background; the shell pushes what changed.
  void api.onViewUpdated(apply).catch(report);
  // Fallback for file events the OS did not deliver: look at every source when the window is focused again.
  window.addEventListener("focus", () => void run(api.rescanSources()));
  areas.root.style.setProperty("--mode", MODE_ACCENT.setup);
  areas.root.dataset.mode = "setup";
  void run(api.getView());
}

if (inTauri()) {
  start();
} else {
  root.replaceChildren(
    el("div", "notice", "Petunia must be run inside the Tauri shell (npm run tauri dev). The Tauri runtime was not found."),
  );
}
