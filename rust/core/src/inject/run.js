// Arcade Player: added to MakeCode's run page (---run) by the app's local proxy.
// Makes the simulator fill the window, keeps keys from the page, and passes messages on.
// When the run page is the whole window (the app's hidden "save for offline" loader),
// it reports "simulator ready" to the proxy, which tells the app.
(function () {
  if (window.__arcadePlayer) return;
  window.__arcadePlayer = true;

  var CSS = [
    "html, body { margin: 0 !important; height: 100% !important; background: #000 !important; overflow: hidden !important; }",
    "#wrap, #simulators { height: 100% !important; margin: 0 !important; padding: 0 !important; }",
    ".simframe { position: fixed !important; inset: 0 !important; padding: 0 !important; margin: 0 !important; width: 100vw !important; height: 100vh !important; }",
    ".simframe > iframe { position: absolute !important; inset: 0 !important; width: 100% !important; height: 100% !important; border: 0 !important; }",
    "#footer, .videoplay { display: none !important; }"
  ].join("\n");

  function addCss() {
    try {
      var sheet = new CSSStyleSheet();
      sheet.replaceSync(CSS);
      document.adoptedStyleSheets = document.adoptedStyleSheets.concat([sheet]);
    } catch (e) {}
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", addCss);
  else addCss();

  function onKey(e) {
    var t = e.target;
    if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA")) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    if (e.type !== "keypress" && !e.repeat && window.top !== window) {
      window.top.postMessage({ arcadePlayer: "key", type: "key", code: e.code, down: e.type === "keydown" }, "*");
    }
  }
  ["keydown", "keyup", "keypress"].forEach(function (type) { window.addEventListener(type, onKey, true); });

  var runId = new URLSearchParams(location.search).get("id") || "";
  var reported = false;
  function report() {
    fetch("/__arcade-player/event?type=ready&id=" + encodeURIComponent(runId), { cache: "no-store" }).catch(function () {});
  }
  window.addEventListener("message", function (e) {
    var d = e.data;
    if (!d || typeof d !== "object" || window.top !== window) return;
    if (d.arcadePlayer === "ready" && !reported) {
      reported = true;
      // A local game has no MakeCode thumbnail: take one from its opening screen first,
      // since the loader is closed as soon as "ready" arrives.
      if (/^local-/.test(runId) && e.source) {
        var done = false;
        var finish = function () { if (!done) { done = true; report(); } };
        snapWaiter = function (data) {
          if (!data) return finish();
          fetch(data).then(function (r) { return r.blob(); })
            .then(function (png) { return fetch("/__arcade-player/thumb?id=" + encodeURIComponent(runId), { method: "POST", body: png }); })
            .catch(function () {}).then(finish);
        };
        e.source.postMessage({ arcadePlayer: "snap" }, "*");
        setTimeout(finish, 4000);
      } else report();
    } else if (d.arcadePlayer === "snap" && snapWaiter) {
      var w = snapWaiter;
      snapWaiter = null;
      w(typeof d.data === "string" && d.data.indexOf("data:image/png;base64,") === 0 ? d.data : null);
    }
  });
  var snapWaiter = null;
})();
