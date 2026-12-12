// The shell page's API, the same shape as 1.2's preload.js (window.player), implemented
// over Tauri commands and events. Games run in a cross-origin frame, so the simulator is
// reached by postMessage: the script the proxy adds to it (arcade-core/src/inject/sim.js)
// reports "ready", forwards keys, and takes button presses.
(function () {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  let sim = null;          // the simulator frame's window, once it reports ready
  let simReady = false;
  const keyListeners = [];
  const clearListeners = [];

  window.addEventListener("message", e => {
    const d = e.data;
    if (!d || typeof d !== "object" || !d.arcadePlayer) return;
    const frame = document.getElementById("game-frame");
    // Only accept messages from inside the game frame.
    if (!frame || !isInside(e.source, frame.contentWindow)) return;
    if (d.arcadePlayer === "ready") { sim = e.source; simReady = true; }
    else if (d.arcadePlayer === "key" && typeof d.code === "string") {
      if (d.down && d.code === "F11") { invoke("window_toggle_fullscreen"); return; }
      keyListeners.forEach(fn => fn(d.code, !!d.down));
    } else if (d.arcadePlayer === "blur") clearListeners.forEach(fn => fn());
  });

  function isInside(win, top) {
    for (let w = win, i = 0; w && i < 5; i++) {
      if (w === top) return true;
      if (w === w.parent) break;
      w = w.parent;
    }
    return false;
  }

  // Keys typed while the shell itself has focus (library, settings).
  window.addEventListener("keydown", e => {
    if (e.code === "F11") { e.preventDefault(); invoke("window_toggle_fullscreen"); }
  });
  // Key-ups are lost while the window is unfocused; drop held keys so nothing sticks.
  window.addEventListener("blur", () => clearListeners.forEach(fn => fn()));

  const ok = p => p.then(v => v, e => ({ ok: false, error: String(e) }));

  window.player = {
    listGames: () => invoke("library_list"),
    addGame: input => invoke("library_add", { input }).then(game => ({ ok: true, game }), e => ({ ok: false, error: String(e) })),
    openProject: kind => invoke("library_open_dialog", { kind: kind || "file" }),
    addProjectFile: path => invoke("library_add_path", { path }),
    onDropHover: fn => listen("drop:hover", e => fn(!!e.payload)),
    onDropFiles: fn => listen("drop:files", e => fn(Array.isArray(e.payload) ? e.payload : [])),
    removeGame: id => invoke("library_remove", { id }),
    saveOffline: id => invoke("library_warm", { id }),
    getControls: () => invoke("controls_get"),
    setControls: value => invoke("controls_set", { value }),
    info: () => invoke("app_info"),

    startGame: id => { sim = null; simReady = false; return ok(invoke("game_start", { id })); },
    stopGame: () => { sim = null; simReady = false; return Promise.resolve(true); },
    gameReady: () => {
      // Ask again in case "ready" was sent before this page was listening.
      const frame = document.getElementById("game-frame");
      if (!simReady && frame && frame.contentWindow) {
        try { for (let i = 0; i < frame.contentWindow.frames.length; i++) frame.contentWindow.frames[i].postMessage({ arcadePlayer: "ping" }, "*"); } catch (e) {}
      }
      return Promise.resolve(simReady);
    },
    markCached: id => invoke("game_mark_cached", { id }),
    setButton: (key, pressed) => { if (sim) sim.postMessage({ arcadePlayer: "button", key, pressed: !!pressed }, "*"); },
    quit: () => invoke("app_quit"),
    power: action => ok(invoke("system_power", { action })),

    getSettings: () => invoke("settings_get"),
    setSettings: patch => invoke("settings_set", { patch }),
    saveAllOffline: () => invoke("library_save_all"),
    redownloadAll: () => invoke("library_redownload_all"),
    onRedownload: fn => listen("library:redownload", e => fn(e.payload)),
    listThemes: () => invoke("themes_list"),

    getUpdate: () => invoke("update_get"),
    checkForUpdates: () => invoke("update_check"),
    installUpdate: () => invoke("update_install"),
    onUpdate: fn => listen("update:state", e => fn(e.payload)),

    onKey: fn => keyListeners.push(fn),
    onClearInput: fn => clearListeners.push(fn),
    onLibraryChanged: fn => listen("library:changed", () => fn())
  };
})();
