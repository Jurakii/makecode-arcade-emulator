// Auto-update from GitHub Releases (published by .github/workflows/release.yml).
//
// Checks shortly after launch and every few hours, downloads in the background, and installs
// when the app quits, so a cabinet updates itself on its next restart. The shell can also
// offer "Restart to update" once a download is ready. Only runs in the installed app: a dev
// checkout (npm start) has no release to compare against.
//
// 1.2.6: every check first asks bridge.js whether a 1.3+ release (the Rust port) exists. If it
// does, the bridge downloads and installs that instead; electron-updater only handles 1.2.x.
//
// ARCADE_UPDATE_URL=<url> points at a generic update server instead (folder with latest.yml
// and the installer), for testing the update flow without publishing a release.
// ARCADE_BRIDGE_FEED=<url> does the same for the 1.3 bridge (see bridge.js).
const { app } = require("electron");
const { autoUpdater } = require("electron-updater");
const { createBridge } = require("./bridge");

const CHECK_DELAY_MS = 5000;
const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;

let state = { status: "idle", version: app.getVersion() };
let notify = () => {};
let active = false;
let autoCheckEnabled = () => true;
let bridge = null;
let installOnQuit = true;

function setState(patch) {
  state = Object.assign({}, state, patch);
  notify(state);
}

function initUpdater({ onChange, offline, dataDir, autoCheckEnabled: autoCheck }) {
  notify = onChange;
  if (autoCheck) autoCheckEnabled = autoCheck;
  const testFeed = process.env.ARCADE_UPDATE_URL;
  const bridgeFeed = process.env.ARCADE_BRIDGE_FEED;
  if ((!app.isPackaged && !testFeed && !bridgeFeed) || offline) {
    setState({ status: "disabled" });
    return;
  }
  active = true;
  bridge = createBridge({ setState, dataDir });
  if (testFeed) {
    autoUpdater.forceDevUpdateConfig = true;
    autoUpdater.setFeedURL({ provider: "generic", url: testFeed });
  }
  autoUpdater.disableWebInstaller = true; // releases ship the full NSIS installer
  autoUpdater.autoDownload = true;
  autoUpdater.autoInstallOnAppQuit = true;
  autoUpdater.logger = { info: m => console.log("[updater]", m), warn: m => console.warn("[updater]", m), error: m => console.error("[updater]", m), debug: () => {} };

  autoUpdater.on("checking-for-update", () => setState({ status: "checking" }));
  autoUpdater.on("update-not-available", () => setState({ status: "current" }));
  autoUpdater.on("update-available", info => setState({ status: "downloading", newVersion: info.version, percent: 0 }));
  autoUpdater.on("download-progress", p => setState({ status: "downloading", percent: Math.round(p.percent || 0) }));
  autoUpdater.on("update-downloaded", info => setState({ status: "ready", newVersion: info.version }));
  // Offline or GitHub unreachable: stay quiet and try again at the next check.
  autoUpdater.on("error", err => setState({ status: "error", error: String(err && err.message || err).split("\n")[0] }));

  // A downloaded 1.3 installer runs when the app closes, like a 1.2.x update would.
  app.on("will-quit", () => {
    if (installOnQuit && bridge.isReady()) bridge.launchInstall();
  });

  // The "automatic checks" setting only gates the timed checks; a manual check always runs.
  const check = async (manual = false) => {
    if (!manual && !autoCheckEnabled()) return;
    // A 1.3 installer is already downloaded (or a portable copy was pointed at it): nothing to do.
    if (bridge.isReady() || bridge.isManual()) return;
    let bridged = false;
    try {
      setState({ status: "checking", bridge: false, error: "" });
      bridged = await bridge.check();
    } catch (e) {
      // GitHub unreachable or a bad download: report it, try again at the next check.
      setState({ status: "error", bridge: true, error: String(e && e.message || e).split("\n")[0] });
      return;
    }
    // Before a 1.3 release exists, the 1.2.x updater carries on as before.
    if (!bridged && !testFeed && !app.isPackaged) { setState({ status: "current" }); return; }
    if (!bridged) autoUpdater.checkForUpdates().catch(() => {});
  };
  setTimeout(() => check(false), CHECK_DELAY_MS);
  setInterval(() => check(false), CHECK_EVERY_MS);
  checkNow = () => check(true);
}

let checkNow = () => {};

// Returns false when updates can't run here (dev checkout, offline mode).
function checkForUpdatesNow() {
  if (!active) return false;
  checkNow();
  return true;
}

function updateState() {
  return state;
}

function installUpdate() {
  if (bridge && state.bridge && state.status === "manual") return bridge.openDownloadPage();
  if (state.status !== "ready") return false;
  if (state.bridge) {
    if (!bridge.launchInstall()) return false;
    setImmediate(() => app.quit());
    return true;
  }
  // isSilent: no installer UI; isForceRunAfter: reopen the app when done.
  setImmediate(() => autoUpdater.quitAndInstall(true, true));
  return true;
}

// Shutting down or restarting the PC: don't start an installer that would be cut off.
function skipInstallOnQuit() {
  installOnQuit = false;
  autoUpdater.autoInstallOnAppQuit = false;
}

module.exports = { initUpdater, updateState, installUpdate, checkForUpdatesNow, skipInstallOnQuit };
