# Arcade Player 1.3 (Rust port)

The Rust port of the Electron app in [`desktop/`](../desktop/README.md), built with [Tauri 2](https://tauri.app). It plays MakeCode Arcade games full screen, keeps them working offline, and takes input from USB arcade controls, like 1.2. New in 1.3:
- a pixel-art interface with selectable themes;
- a setting to redownload games;
- a smaller app that uses the system web view (WebView2) instead of a bundled Chromium.

Installed 1.2 copies move to 1.3 through the 1.2.6 bridge (see [desktop/UPDATING-TO-1.3.md](../desktop/UPDATING-TO-1.3.md)). 1.3 uses 1.2's data folder as it is, so games, controls, settings and the offline cache all carry over.

**Status: work in progress.** See [What's ported](#whats-ported).

## Layout

| Path | What it is |
|---|---|
| `core/` | `arcade-core`: everything that doesn't need a window. Data folder (`store.rs`), offline cache (`cache.rs`), share links and redownload rules (`games.rs`), reading project files (`project.rs`), the local proxy (`proxy.rs`) and the scripts it injects (`inject/`), themes (`themes.rs`), and taking over from 1.2 (`migrate.rs`) |
| `app/` | The Tauri app: windows, commands for the shell page, and hidden "save for offline" loaders (`src/main.rs`) |
| `ui/` | The shell page. `app.js` and `input.js` come from 1.2. `player-api.js` supplies 1.2's `window.player` API over Tauri, `theme.js` is the theme engine, and `style.css` is the pixel-art styling |
| `themes/` | Built-in themes: Flat Blue, Flat Grey and Flat Orange (see [themes/README.md](themes/README.md)) |

## How games run

The game is MakeCode's own runner and simulator in a frame, as in 1.2. Electron could rewrite the simulator's requests and run scripts inside it, but WebView2 has nothing like that for frames from another site. So 1.3 starts the web view with `--proxy-server` pointing at a proxy inside the app (`core/src/proxy.rs`):

- **MakeCode hosts** (`*.makecode.com`, `*.userpxt.io`, `*.pxt.io`) are decrypted with a key made fresh at each start. The web view is told to trust only that key (`--ignore-certificate-errors-spki-list`). Every other host passes through as an untouched tunnel.
- **Caching** works as in 1.2's `cache.js`, and the files on disk use the same format, so 1.2's saved games still play.
  - Content-addressed CDN files are served from the cache first.
  - Everything else goes to the network first and falls back to the cache.
- **Missing games:** when MakeCode answers 404 or an error for something saved, the saved copy is served. A game deleted from MakeCode keeps playing.
- **Injected scripts:** the run page and the simulator page get a script (`core/src/inject/`). It hides the console skin and passes keys to the app. It takes button presses from the app (`postMessage`) and reports when the game is running. Hidden loaders use the "running" report to know a game is saved.
- **Local projects:** games added from files in 1.2 are answered from their saved copies in `local-projects/`.

On Windows the page is zoomed by 1 / display scale, so the pixel-art UI lands on whole device pixels (see [themes/README.md](themes/README.md)).

## Redownloading games

**Settings → Offline → Redownload games** checks every shared game on MakeCode. **Redownload games at startup** does the same 15 seconds after launch.

| MakeCode says | What happens |
|---|---|
| The game exists | Its title is updated, and the game is loaded again in a hidden window. That fetches its source, runner and simulator fresh, which replaces the saved copies |
| 404 / gone | Nothing is deleted. The game is marked `missingSince` and shows a hollow red marker, "No longer on MakeCode · plays from the saved copy". It still plays, because the proxy serves the saved files whenever MakeCode answers 404. The mark clears if the game comes back |
| No answer (offline, error) | Nothing changes |

Only persistent share links (`S12345-…`) change when their author edits the game; a normal share link is a fixed snapshot. Redownloading still picks up newer MakeCode runner and simulator versions.

## Build and run

You need Rust (stable). On Linux you also need the WebKitGTK 4.1 and GTK 3 development packages. On Windows, WebView2 comes with Windows 10 and 11.

```bash
cargo test --workspace
cargo run -p arcade-player
```

| Option | What it does |
|---|---|
| `--kiosk` | Full screen with no window frame |
| `--offline` | Cache only; never touches the network |
| `ARCADE_PLAYER_DATA=<folder>` | Keeps the data somewhere else, as in 1.2 |
| `ARCADE_PROXY_UPSTREAM=<origin>` | Debug builds only: sends MakeCode requests to a test server instead |

**Installer:** `npm install -g @tauri-apps/cli@2`, then `tauri build --bundles nsis` in `app/`. The [Rust (1.3)](../.github/workflows/rust.yml) workflow does this on Windows for every push that touches `rust/`, and attaches the installer to the run.

**Games only load on Windows for now.** On Linux the app and its UI work, but WebKitGTK has no switch to trust the proxy's key, so game frames fail to load.

## What's ported

| | Status |
|---|---|
| Library: add by share link, play, remove, offline status | Ported |
| Offline cache (same files as 1.2), Save For Offline, save at startup | Ported |
| Controls, controller navigation, Learn, the exit hold | Ported (1.2's `input.js` unchanged) |
| Settings, Shut down / Restart this PC, kiosk, start full screen, start with Windows | Ported |
| 1.2's data folder and the 1.2.6 hand-over (removes 1.2) | Ported |
| Pixel-art themes, theme picker, interface size | New |
| Redownload games (keeps games MakeCode no longer has) | New |
| Adding games from files (`.png`, `.uf2`, `.hex`, `.zip`, `.mkcd`, `.ts`, folders, drag and drop) | Ported (`core/src/project.rs`, from 1.2's `local-project.js`) |
| Thumbnails for local games | Ported: the game's opening screen, or the picture itself for a `.png` save |
| Auto-update for 1.3+ | Ported. Same rules as 1.2.6's bridge: GitHub Releases, SHA-256 checked, installs on restart or close (`core/src/update.rs`) |
| Release workflow and `arcade-player-bridge.json` for 1.2.6 | Ported (`.github/workflows/release-rust.yml`) |

## Tested so far

- **Unit tests** (`cargo test`) cover:
  - reading 1.2's files while keeping keys this version doesn't know;
  - the cache's compatibility with `cache.js`;
  - share-link parsing and the redownload rules (missing games are kept, offline changes nothing);
  - theme lookup with path checks;
  - the 1.2 uninstall plan;
  - script injection and the host rules;
  - update rules: picking the newest published release, the installer and its hash, refusing unsafe names and arguments, the install script, and a download that fails its hash check;
  - reading projects from a folder, a zip with a top folder, an editor `.png`, a `.uf2`, plain and LZMA `.mkcd`, and a lone `.ts`, and refusing a plain picture or a `pxt.json` that points outside its folder.
- **Proxy with real Chromium, against a fake MakeCode server:**
  - the pinned key is accepted, the scripts are injected and CSP headers are dropped;
  - a button press reaches the simulator, and key presses come back to the app;
  - the hidden loader's "ready" report comes through;
  - a deleted game keeps playing from the cache, and offline mode plays from the cache alone;
  - a local game plays from its saved copy, and its opening screen is saved as its thumbnail before "ready" is reported.
- **Updates against a local release feed:** the app picks the newer release, reads its manifest, downloads the installer, checks the SHA-256 and offers **Restart to update**. The release workflow's manifest step was run locally, and 1.2.6's `bridge.js` accepts its output.
- **The app on Linux (Xvfb):** adding a `.ts` file through **Open file…**, the library, the Settings screen, switching between the three Flat themes and redownloading while offline (nothing removed).
- **Chromium at a 1600×1000 viewport and scale 1** (what Windows at 125% becomes after the zoom): every themed edge and box falls on whole art pixels.

**Not tested yet:** anything on Windows itself. That includes WebView2 accepting the proxy switches, the page zoom, a real game from MakeCode, the installer, the hand-over from 1.2.6, running an update, and dropping files on the window (Tauri gives their paths; this can't be simulated under Xvfb).

## Releasing

Run **Actions → Release (1.3) → Run workflow** with a version such as `1.3.0`, or push a `v1.3.0` tag. The workflow (`.github/workflows/release-rust.yml`):

1. sets the workspace version from the tag, runs the tests, and builds the NSIS installer on Windows;
2. uploads `Arcade-Player-Setup-<version>.exe` and `arcade-player-bridge.json` into a draft release;
3. publishes the release once both files are in.

The manifest names the installer, its SHA-256, the silent switch (`/S`) and where the app lands (`%LOCALAPPDATA%\Arcade Player\arcade-player.exe`). 1.2.6 copies use it to install 1.3 and start it. 1.3 copies use the same release to update themselves.

## Updates

Installed 1.3 copies check GitHub Releases 5 seconds after starting and then every 6 hours, while **Check for updates automatically** is on. **Check for updates now** always checks. A newer release's installer is downloaded to `%TEMP%\arcade-player-update\` and checked against the SHA-256 in the manifest, or GitHub's digest for the file. Nothing is installed without a matching hash. **Restart to update**, or the next normal close, starts a small script. It waits for the app to exit, runs the installer silently and starts the app again. Closing for **Shut down / Restart this PC** doesn't install.

This doesn't use Tauri's updater, which needs a signing key kept as a repository secret. As with 1.2's electron-updater, the trust is in this repository's GitHub Releases.

To test without publishing, serve a releases JSON (the GitHub API's shape) and the files, and start the app with `ARCADE_UPDATE_FEED=http://127.0.0.1:8766/releases.json`. A debug build checks for updates only when this is set, and installs only on Windows.

