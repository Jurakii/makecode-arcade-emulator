# Updating from 1.2 to 1.3 (the Rust port)

Version 1.3 is a Rust rewrite, so it can't update through electron-updater. Version 1.2.6 adds only one thing: a bridge (`bridge.js`) that moves installed 1.2 copies to 1.3. This page lists what a 1.3 release has to provide for that to work.

## What 1.2.6 does

On each update check (5 seconds after start, every 6 hours, or **Check for updates now**):

1. It reads `https://api.github.com/repos/Jurakii/makecode-arcade-emulator/releases`. It takes the newest release whose tag is `v1.3.0` or higher, skipping drafts and prereleases. If there's no such release, the normal 1.2.x updater runs as before.
2. It picks the Windows installer (see [The release](#the-release)), downloads it to `%TEMP%\arcade-player-1.3-update\`, and checks its SHA-256. If no hash is available, or the hash doesn't match, it doesn't install.
3. The library header shows "v1.3.0 (new app) ready" and a **Restart to install v1.3.0** button. If no one presses it, the install runs the next time the app closes normally. It doesn't run when the app closes because of **Shut down this PC** or **Restart this PC**.
4. When the install runs, 1.2.6 writes `migrate-to-1.3.json` into the data folder and starts `install-1.3.cmd`. Then it quits. The script:
   - waits until the 1.2.6 process has exited;
   - runs the installer silently and waits for it to finish;
   - starts 1.3 at the `launch` path, if that path is given and the file exists;
   - if the installer exits with a non-zero code, opens the installer again with its normal window, so the user can finish by hand.

**Portable copies** (`Arcade-Player-Portable-*.exe`) have nothing to install over. Their button reads **Download v1.3.0** and opens the portable asset, or the release page if there isn't one.

## The release

Publish a normal (not draft, not prerelease) GitHub Release tagged `v1.3.0` or higher in this repository. The repository must be public.

**Without a manifest**, 1.2.6 picks the installer by name:

- the first asset matching `*setup*.exe` (any case), run with `/S` (NSIS);
- otherwise, the first `*.msi`, run with `msiexec /i <file> /passive /norestart`.

The SHA-256 comes from the asset's `digest` field, which GitHub adds to every uploaded asset. Without a manifest, nothing starts 1.3 after the install. Use an installer that starts the app itself, or add a manifest.

**With a manifest**, add an asset named exactly `arcade-player-bridge.json`:

```json
{
  "windows": {
    "installer": "Arcade-Player_1.3.0_x64-setup.exe",
    "sha256": "<64 hex characters, optional: GitHub's digest is used otherwise>",
    "args": ["/S"],
    "launch": "%LOCALAPPDATA%\\Arcade Player\\arcade-player.exe",
    "portable": "Arcade-Player-Portable-1.3.0.exe"
  }
}
```

Every field is optional. For an `.msi`, `args` are passed after `msiexec /i <file>`. `launch` may use `%VARIABLES%`, which are expanded when the script runs. The installer name may use only letters, digits, spaces, `.`, `_` and `-`. `args` and `launch` must not contain `" & | < > ^`. If a value breaks these rules, 1.2.6 shows an error and installs nothing.

## What 1.3 should do on first start

1. **Read the old data.** It's in `%APPDATA%\arcade-desktop-player\`, or in the folder named by `ARCADE_PLAYER_DATA`:

   | File | Contents |
   |---|---|
   | `settings.json` | Settings; see [SETTINGS.md](SETTINGS.md) |
   | `library.json` | The game list |
   | `controls.json` | Key and controller bindings |
   | `offline-cache/` | Saved MakeCode runner and game files |
   | `local-projects/` | Copies of games added from files |

   Reading this folder in place, or copying from it, lets the 1.2 copy keep working if the user goes back.

2. **Read `migrate-to-1.3.json`** in that folder, if it's there:

   ```json
   {
     "schema": 1,
     "from": { "app": "Arcade Player (Electron)", "version": "1.2.6" },
     "to": { "version": "1.3.0" },
     "writtenAt": "2026-12-12T20:00:00.000Z",
     "dataDir": "C:\\Users\\me\\AppData\\Roaming\\arcade-desktop-player",
     "files": { "settings": "settings.json", "library": "library.json", "controls": "controls.json", "offlineCache": "offline-cache", "localProjects": "local-projects" },
     "install": {
       "portable": false,
       "exe": "C:\\Users\\me\\AppData\\Local\\Programs\\Arcade Player\\Arcade Player.exe",
       "dir": "C:\\Users\\me\\AppData\\Local\\Programs\\Arcade Player",
       "uninstaller": "C:\\Users\\me\\AppData\\Local\\Programs\\Arcade Player\\Uninstall Arcade Player.exe",
       "uninstallArgs": ["/S"]
     }
   }
   ```

3. **Remove 1.2.** Once the data has been read, run `install.uninstaller` with `install.uninstallArgs`. The uninstaller leaves the data folder alone. Skip this step if 1.3 installed into the same folder as `install.dir`, because the uninstaller would delete 1.3's files. Then delete or rename `migrate-to-1.3.json`, so the step doesn't run again.

4. **Turn off 1.2's "Start with Windows".** If that setting was on, 1.2 registered `Arcade Player.exe` to run at sign-in. Removing 1.2 also removes this registration. If 1.3 keeps the setting, it registers itself.

## Testing without publishing

Save a copy of the releases JSON (an array, in the same shape as the GitHub API) to a folder. Put the installer, and the manifest if you use one, in the same folder. Point `browser_download_url` at those local files, serve the folder over HTTP, and run 1.2.6 with:

```
ARCADE_BRIDGE_FEED=http://127.0.0.1:8765/releases.json
```

This also works from `npm start`. Pressing the button only installs on Windows.

## Releasing 1.3

`.github/workflows/release.yml` builds the Electron app and refuses versions 1.3.0 and up. Release 1.3 with **Release (1.3)** (`.github/workflows/release-rust.yml`; see [rust/README.md](../rust/README.md#releasing)). It uploads `Arcade-Player-Setup-<version>.exe` and an `arcade-player-bridge.json` with the installer's name, SHA-256, `/S` and the `launch` path `%LOCALAPPDATA%\Arcade Player\arcade-player.exe`. It publishes the release only once both files are in.
