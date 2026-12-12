// Arcade Player: added to MakeCode's simulator page by the app's local proxy.
// - shows only the game screen, scaled to the window, with the console skin hidden;
// - keeps keys away from the simulator's own keymap and sends them to the app instead,
//   so every binding comes from the app's controls settings;
// - takes button presses from the app: postMessage({ arcadePlayer: "button", key, pressed });
// - tells the app when the game is running: postMessage({ arcadePlayer: "ready" });
// - on request ("snap"), replies with a PNG of the game screen.
(function () {
  if (window.__arcadePlayer) return;
  window.__arcadePlayer = true;

  var CSS = [
    "html, body { margin: 0 !important; background: #000 !important; overflow: hidden !important; cursor: none !important; }",
    "#wrap, .game-player, .game-embed { transform: none !important; filter: none !important; contain: none !important;",
    "  clip-path: none !important; mask: none !important; overflow: visible !important; background: transparent !important;",
    "  border: 0 !important; border-radius: 0 !important; box-shadow: none !important; padding: 0 !important; margin: 0 !important; }",
    ".game-sys-button-group, #game-buttons-container, #joystick-container, .game-player-background,",
    ".game-player-msft, #debug-stats, #safari-enable-game { display: none !important; }",
    "#game-screen { position: fixed !important; inset: 0 !important; width: 100vw !important; height: 100vh !important;",
    "  max-width: none !important; max-height: none !important; margin: 0 !important; padding: 0 !important;",
    "  object-fit: contain !important; image-rendering: pixelated !important; border: 0 !important;",
    "  border-radius: 0 !important; box-shadow: none !important; transform: none !important;",
    "  background: #000 !important; z-index: 1000 !important; }"
  ].join("\n");

  function addCss() {
    try {
      var sheet = new CSSStyleSheet();
      sheet.replaceSync(CSS);
      document.adoptedStyleSheets = document.adoptedStyleSheets.concat([sheet]);
    } catch (e) { /* very old engine: leave the skin */ }
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", addCss);
  else addCss();

  function tell(msg) {
    msg.arcadePlayer = msg.type;
    try { if (window.top !== window) window.top.postMessage(msg, "*"); } catch (e) {}
    try { if (window.parent !== window && window.parent !== window.top) window.parent.postMessage(msg, "*"); } catch (e) {}
  }

  // Text fields stay typeable for game.askForString.
  function onKey(e) {
    var t = e.target;
    if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA")) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    if (e.type !== "keypress" && !e.repeat) tell({ type: "key", code: e.code, down: e.type === "keydown" });
  }
  ["keydown", "keyup", "keypress"].forEach(function (type) { window.addEventListener(type, onKey, true); });
  window.addEventListener("blur", function () { tell({ type: "blur" }); });

  function board() {
    try { return window.pxsim && pxsim.runtime && pxsim.runtime.running && pxsim.board(); } catch (e) { return null; }
  }

  // Only the app (the top window) or the run page may press buttons.
  window.addEventListener("message", function (e) {
    var d = e.data;
    if (!d || typeof d !== "object" || (e.source !== window.top && e.source !== window.parent)) return;
    if (d.arcadePlayer === "button") {
      var b = board();
      if (b) try { b.setButton(d.key | 0, !!d.pressed); } catch (err) {}
    } else if (d.arcadePlayer === "ping") {
      if (board()) tell({ type: "ready" });
    } else if (d.arcadePlayer === "snap") {
      // A picture of the game's opening screen, for the library card of a local game.
      setTimeout(function () { tell({ type: "snap", data: snapshot() }); }, 1500);
    }
  });

  function snapshot() {
    try {
      var c = document.getElementById("game-screen");
      if (!c || !c.width) return null;
      var d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
      for (var i = 3; i < d.length; i += 4) if (d[i]) return c.toDataURL("image/png");
    } catch (e) { /* a blank card is fine */ }
    return null;
  }

  var wasReady = false;
  setInterval(function () {
    var ready = !!board();
    if (ready && !wasReady) tell({ type: "ready" });
    wasReady = ready;
  }, 400);
})();
