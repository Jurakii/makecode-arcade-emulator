// Bridge from the Electron app (1.2.x) to the Rust port (1.3 and later).
//
// The Rust port can't ship the latest.yml that electron-updater reads, so 1.2.6 looks at
// GitHub Releases itself. When the newest published release is 1.3.0 or higher, it:
//   1. picks the Windows installer from that release (or from the release's bridge manifest),
//   2. downloads it and checks its SHA-256 against the release (no hash, no install),
//   3. leaves a handoff file in the data folder so 1.3 can find the library and remove 1.2,
//   4. on "Restart to install" (or the next normal close), waits for this app to exit,
//      runs the installer silently, and starts 1.3. If the silent install fails it opens the
//      installer's normal window instead.
// The contract a 1.3 release has to meet is in UPDATING-TO-1.3.md.
//
// ARCADE_BRIDGE_FEED=<url> reads the release list from that URL instead of the GitHub API
// (same JSON shape), for testing the hand-over without publishing a 1.3 release.
//
// The functions down to "Electron side" are pure, so they can be tested with plain node.

const fs = require("fs");
const path = require("path");
const crypto = require("crypto");

const REPO = "Jurakii/makecode-arcade-emulator";
const RELEASES_API = `https://api.github.com/repos/${REPO}/releases?per_page=30`;
const BRIDGE_TO = "1.3.0";                          // first version that is the Rust port
const MANIFEST_ASSET = "arcade-player-bridge.json"; // optional, in the 1.3 release
const HANDOFF_FILE = "migrate-to-1.3.json";         // written into the data folder

// ---------- versions ----------

function parseVersion(v) {
  const m = String(v || "").trim().replace(/^v/i, "").match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/);
  return m ? { major: +m[1], minor: +m[2], patch: +m[3], pre: m[4] || "" } : null;
}

// Plain semver order; any prerelease sorts below its release.
function compareVersions(a, b) {
  const x = parseVersion(a), y = parseVersion(b);
  if (!x || !y) return NaN;
  for (const k of ["major", "minor", "patch"]) if (x[k] !== y[k]) return x[k] - y[k];
  if (x.pre === y.pre) return 0;
  if (!x.pre) return 1;
  if (!y.pre) return -1;
  return x.pre < y.pre ? -1 : 1;
}

// ---------- choosing the release and installer ----------

// Newest published, non-prerelease release at BRIDGE_TO or above, or null.
function findBridgeRelease(releases) {
  let best = null;
  for (const r of Array.isArray(releases) ? releases : []) {
    if (!r || r.draft || r.prerelease) continue;
    const v = parseVersion(r.tag_name);
    if (!v || v.pre) continue;
    const version = `${v.major}.${v.minor}.${v.patch}`;
    if (compareVersions(version, BRIDGE_TO) < 0) continue;
    if (!best || compareVersions(version, best.version) > 0) best = { version, release: r };
  }
  return best;
}

function sha256FromDigest(digest) {
  const m = String(digest || "").match(/^sha256:([0-9a-f]{64})$/i);
  return m ? m[1].toLowerCase() : null;
}

// Paths and arguments end up in a .cmd file, so anything cmd treats specially is refused.
// %VAR% is allowed on purpose: the manifest may say "%LOCALAPPDATA%\\...".
const UNSAFE_CMD = /["&|<>^\r\n]/;
const SAFE_FILE_NAME = /^[A-Za-z0-9][A-Za-z0-9._ -]{0,150}\.(exe|msi)$/i;

function isSafeCmdText(s) {
  return typeof s === "string" && s.length > 0 && s.length < 500 && !UNSAFE_CMD.test(s);
}

// Silent-install arguments when the manifest doesn't give any.
function defaultArgs(fileName) {
  return /\.msi$/i.test(fileName) ? ["/passive", "/norestart"] : ["/S"];
}

// Builds the install plan from a release and its (optional, already parsed) manifest.
// Returns { plan } or { error } with a message fit for the status pill.
function planInstall(release, manifest, { portable = false } = {}) {
  const assets = Array.isArray(release.assets) ? release.assets : [];
  const byName = name => assets.find(a => a && a.name === name);
  const win = manifest && typeof manifest === "object" && manifest.windows && typeof manifest.windows === "object"
    ? manifest.windows : {};
  const pageUrl = release.html_url || `https://github.com/${REPO}/releases`;

  if (portable) {
    // A portable copy has nothing to install over: point at the release instead.
    const name = typeof win.portable === "string" ? win.portable : null;
    const asset = (name && byName(name)) || assets.find(a => /portable.*\.exe$/i.test(a.name || ""));
    return { plan: { manual: true, pageUrl, downloadUrl: asset ? asset.browser_download_url : pageUrl } };
  }

  let asset;
  if (win.installer != null) {
    asset = byName(win.installer);
    if (!asset) return { error: `The release lists ${win.installer}, but that file isn't in it.` };
  } else {
    // No manifest: the first setup .exe, else the first .msi.
    asset = assets.find(a => /setup.*\.exe$/i.test(a.name || "")) || assets.find(a => /\.msi$/i.test(a.name || ""));
    if (!asset) return { error: "The release has no Windows installer." };
  }
  if (!SAFE_FILE_NAME.test(asset.name)) return { error: `Unexpected installer name: ${asset.name}` };

  const sha256 = (typeof win.sha256 === "string" && /^[0-9a-f]{64}$/i.test(win.sha256) ? win.sha256.toLowerCase() : null)
    || sha256FromDigest(asset.digest);
  if (!sha256) return { error: "The release gives no SHA-256 for the installer, so it won't be installed." };

  const args = win.args == null ? defaultArgs(asset.name) : win.args;
  if (!Array.isArray(args) || !args.every(a => isSafeCmdText(a))) return { error: "The release's installer arguments aren't usable." };
  const launch = win.launch == null ? null : win.launch;
  if (launch !== null && !isSafeCmdText(launch)) return { error: "The release's launch path isn't usable." };

  return {
    plan: {
      manual: false,
      pageUrl,
      fileName: asset.name,
      url: asset.browser_download_url,
      size: asset.size || 0,
      sha256,
      args,
      launch,
      msi: /\.msi$/i.test(asset.name)
    }
  };
}

// The .cmd that runs after this app has exited. %VAR% in launch expands as cmd runs it.
function installScript({ pid, installerPath, plan }) {
  const q = s => `"${s}"`;
  const run = plan.msi
    ? `msiexec /i ${q(installerPath)} ${plan.args.join(" ")}`
    : `${q(installerPath)} ${plan.args.join(" ")}`;
  const manual = plan.msi ? `msiexec /i ${q(installerPath)}` : q(installerPath);
  const lines = [
    "@echo off",
    "setlocal",
    "rem Written by Arcade Player 1.2.6 to install the 1.3 update.",
    ":wait",
    `tasklist /FI "PID eq ${pid}" 2>nul | find "${pid}" >nul && (ping -n 2 127.0.0.1 >nul & goto wait)`,
    `start "" /wait ${run}`,
    "if errorlevel 1 goto manual",
    plan.launch ? `if exist ${q(plan.launch)} start "" ${q(plan.launch)}` : "rem The installer starts the app itself.",
    "exit /b 0",
    ":manual",
    `start "" ${manual}`,
    "exit /b 1"
  ];
  return lines.join("\r\n") + "\r\n";
}

// What 1.3 reads to take over from 1.2 (see UPDATING-TO-1.3.md).
function handoffData({ fromVersion, toVersion, dataDir, execPath, portable }) {
  const installDir = path.dirname(execPath);
  return {
    schema: 1,
    from: { app: "Arcade Player (Electron)", version: fromVersion },
    to: { version: toVersion },
    writtenAt: new Date().toISOString(),
    dataDir,
    files: {
      settings: "settings.json",
      library: "library.json",
      controls: "controls.json",
      offlineCache: "offline-cache",
      localProjects: "local-projects"
    },
    install: {
      portable: !!portable,
      exe: execPath,
      dir: installDir,
      // electron-builder's per-user NSIS uninstaller; /S runs it silently and keeps the data folder.
      uninstaller: portable ? null : path.join(installDir, "Uninstall Arcade Player.exe"),
      uninstallArgs: ["/S"]
    }
  };
}

// ---------- Electron side ----------

// Streams url to file, hashing as it goes. Rejects (and deletes the file) on a hash mismatch.
async function downloadVerified(fetchFn, url, file, expectedSha256, onProgress) {
  const { Readable } = require("stream");
  const res = await fetchFn(url);
  if (!res.ok || !res.body) throw new Error(`Download failed (${res.status})`);
  const total = Number(res.headers.get("content-length")) || 0;
  const hash = crypto.createHash("sha256");
  const tmp = file + ".part";
  const out = fs.createWriteStream(tmp);
  let got = 0;
  try {
    for await (const chunk of Readable.fromWeb(res.body)) {
      hash.update(chunk);
      got += chunk.length;
      if (!out.write(chunk)) await new Promise(r => out.once("drain", r));
      if (total) onProgress(Math.round(got / total * 100));
    }
    await new Promise((resolve, reject) => out.end(err => (err ? reject(err) : resolve())));
  } catch (e) {
    out.destroy();
    fs.rmSync(tmp, { force: true });
    throw e;
  }
  const actual = hash.digest("hex");
  if (actual !== expectedSha256) {
    fs.rmSync(tmp, { force: true });
    throw new Error("The downloaded installer doesn't match the release's SHA-256.");
  }
  fs.renameSync(tmp, file);
}

function createBridge({ setState, dataDir }) {
  const { app, net, shell } = require("electron");
  const portable = !!process.env.PORTABLE_EXECUTABLE_FILE;
  const workDir = path.join(app.getPath("temp"), "arcade-player-1.3-update");
  let ready = null;    // { plan, installerPath, version }
  let pending = null;  // { plan, version } for a portable copy
  let busy = false;
  let launched = false;

  async function fetchJson(url) {
    const res = await net.fetch(url, { headers: { Accept: "application/vnd.github+json", "User-Agent": "arcade-player" } });
    if (!res.ok) throw new Error(`GitHub returned ${res.status}`);
    return res.json();
  }

  // Resolves to true when a 1.3+ release exists (the bridge then owns updates),
  // false when there's none yet (the normal 1.2.x updater carries on).
  async function check() {
    if (ready || pending) return true;
    if (busy) return true;
    busy = true;
    try {
      const found = findBridgeRelease(await fetchJson(process.env.ARCADE_BRIDGE_FEED || RELEASES_API));
      if (!found) return false;
      const manifestAsset = (found.release.assets || []).find(a => a.name === MANIFEST_ASSET);
      let manifest = null;
      if (manifestAsset) {
        try { manifest = await fetchJson(manifestAsset.browser_download_url); }
        catch (e) { throw new Error(`Couldn't read ${MANIFEST_ASSET}: ${e.message}`); }
      }
      const { plan, error } = planInstall(found.release, manifest, { portable });
      if (error) { setState({ status: "error", bridge: true, newVersion: found.version, error }); return true; }

      if (plan.manual) {
        pending = { plan, version: found.version };
        setState({ status: "manual", bridge: true, newVersion: found.version, pageUrl: plan.pageUrl });
        return true;
      }

      fs.mkdirSync(workDir, { recursive: true });
      const installerPath = path.join(workDir, plan.fileName);
      setState({ status: "downloading", bridge: true, newVersion: found.version, percent: 0 });
      await downloadVerified(net.fetch, plan.url, installerPath, plan.sha256,
        percent => setState({ status: "downloading", bridge: true, newVersion: found.version, percent }));
      ready = { plan, installerPath, version: found.version };
      setState({ status: "ready", bridge: true, newVersion: found.version });
      return true;
    } finally {
      busy = false;
    }
  }

  function writeHandoff(version) {
    const data = handoffData({ fromVersion: app.getVersion(), toVersion: version, dataDir, execPath: process.execPath, portable });
    fs.writeFileSync(path.join(dataDir, HANDOFF_FILE), JSON.stringify(data, null, 2));
  }

  // Starts the hand-over script; the caller quits the app right after.
  function launchInstall() {
    if (!ready || launched) return false;
    if (process.platform !== "win32") return false;
    writeHandoff(ready.version);
    const script = path.join(workDir, "install-1.3.cmd");
    fs.writeFileSync(script, installScript({ pid: process.pid, installerPath: ready.installerPath, plan: ready.plan }));
    const { spawn } = require("child_process");
    const child = spawn(process.env.ComSpec || "cmd.exe", ["/d", "/c", script], {
      detached: true, stdio: "ignore", windowsHide: true, cwd: workDir
    });
    child.unref();
    launched = true;
    return true;
  }

  // Portable copies: open the release so the user can fetch the new portable build.
  function openDownloadPage() {
    if (!pending) return false;
    writeHandoff(pending.version);
    shell.openExternal(pending.plan.downloadUrl || pending.plan.pageUrl);
    return true;
  }

  return { check, launchInstall, openDownloadPage, isReady: () => !!ready, isManual: () => !!pending };
}

module.exports = {
  BRIDGE_TO, MANIFEST_ASSET, HANDOFF_FILE,
  parseVersion, compareVersions, findBridgeRelease, sha256FromDigest, planInstall, installScript, handoffData,
  downloadVerified, createBridge
};
