// Arcade Player 1.3: the Rust port of the Electron app in desktop/.
//
// Runs MakeCode Arcade games in MakeCode's own simulator inside the system web view, keeps
// them playable offline, and drives them from USB arcade controls. The web view reaches
// MakeCode through a local proxy (arcade-core's proxy module), which caches everything and
// adds the scripts that take input from this app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use arcade_core::cache::RequestCache;
use arcade_core::games::{self, Lookup, RefreshResult};
use arcade_core::proxy::{self, ProxyConfig, ProxyEvent, ProxyHandle};
use arcade_core::store::{Game, Store};
use arcade_core::project::{self, ProjectError};
use arcade_core::{migrate, themes, update};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::http::{Response, StatusCode};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;

const WARM_TIMEOUT: Duration = Duration::from_secs(90);

struct App {
    store: Store,
    cache: RequestCache,
    proxy: ProxyHandle,
    http: arcade_core::reqwest::Client,
    offline: bool,
    kiosk: bool,
    theme_roots: Vec<(PathBuf, bool)>,
    /// Serializes read-modify-write of library.json.
    library_lock: Mutex<()>,
    warming: Mutex<HashSet<String>>,
    queued: Mutex<HashSet<String>>,
    saving_all: AtomicBool,
    redownloading: AtomicBool,
    updates: Updates,
}

/// Self-update state (see arcade-core's update module).
#[derive(Default)]
struct Updates {
    state: Mutex<update::State>,
    /// A downloaded, checked installer.
    ready: Mutex<Option<(update::Plan, PathBuf)>>,
    busy: AtomicBool,
    launched: AtomicBool,
    /// Off when the app closes for Shut down / Restart this PC: the installer would be cut off.
    install_on_quit: AtomicBool,
}

type State<'a> = tauri::State<'a, Arc<App>>;

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl App {
    fn update_game(&self, id: &str, f: impl FnOnce(&mut Game)) {
        let _guard = self.library_lock.lock().unwrap();
        if let Err(e) = self.store.update_game(id, f) {
            log::warn!("couldn't save the library: {e}");
        }
    }

    fn offline_ready(&self, g: &Game) -> bool {
        // A local project's source is always on disk; it only needs the runner cached.
        g.cached_at.is_some() && (g.is_local() || self.cache.has(&games::text_url(&g.id)))
    }

    /// The id to load a game under. A shared game uses its own id. A local game re-reads its
    /// file when it's still there, so edits show up, and otherwise plays the copy saved when
    /// it was added (e.g. after the USB stick it came from is gone). Its run id carries a hash
    /// of the contents, so the runner never reuses a build of an older version.
    fn play_id(&self, id: &str) -> Result<String, String> {
        let Some(game) = self.store.library().into_iter().find(|g| g.id == id) else { return Ok(id.to_string()) };
        if !game.is_local() {
            return Ok(id.to_string());
        }
        let fresh = game.path.as_deref().map(|p| project::read_project(Path::new(p)));
        let text = match fresh {
            Some(Ok(p)) => {
                self.save_local_snapshot(id, &p).map_err(err)?;
                p.files_json()
            }
            other => match std::fs::read_to_string(self.store.local_snapshot(id, ".json")) {
                Ok(text) => text,
                Err(_) => {
                    return Err(match other {
                        Some(Err(e)) => e.to_string(),
                        _ => format!("Can't read {}", game.path.unwrap_or_default()),
                    })
                }
            },
        };
        use sha1::Digest;
        let hash = hex::encode(sha1::Sha1::digest(text.as_bytes()));
        Ok(format!("{id}-{}", &hash[..10]))
    }

    fn save_local_snapshot(&self, id: &str, p: &project::Project) -> std::io::Result<()> {
        let json = self.store.local_snapshot(id, ".json");
        if let Some(dir) = json.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&json, p.files_json())?;
        if let Some(png) = &p.thumbnail {
            std::fs::write(self.store.local_snapshot(id, ".png"), png)?;
        }
        Ok(())
    }

    /// Adds a game from a project file or folder, or refreshes it if that path is already in
    /// the library. Returns the game and whether it's new.
    fn add_local(&self, path: &Path) -> Result<(Game, bool), ProjectError> {
        let p = project::read_project(path)?;
        let path_text = path.to_string_lossy().into_owned();
        let _guard = self.library_lock.lock().unwrap();
        let mut library = self.store.library();
        let saved = |id: &str| self.save_local_snapshot(id, &p).map_err(|e| ProjectError(format!("Couldn't save a copy of the game: {e}")));
        if let Some(existing) = library.iter().find(|g| g.is_local() && g.path.as_deref() == Some(&path_text)) {
            saved(&existing.id)?;
            return Ok((existing.clone(), false));
        }
        let mut bytes = [0u8; 5];
        rand::fill(&mut bytes);
        let game = Game {
            id: format!("local-{}", hex::encode(bytes)),
            kind: Some("local".into()),
            path: Some(path_text),
            title: p.title.clone(),
            added_at: Some(now()),
            ..Default::default()
        };
        saved(&game.id)?;
        library.push(game.clone());
        self.store.save_library(&library).map_err(|e| ProjectError(format!("Couldn't save the library: {e}")))?;
        Ok((game, true))
    }

    fn library_view(&self) -> Vec<Value> {
        let warming = self.warming.lock().unwrap().clone();
        let queued = self.queued.lock().unwrap().clone();
        self.store
            .library()
            .into_iter()
            .map(|g| {
                let mut v = serde_json::to_value(&g).unwrap_or_default();
                if let Value::Object(m) = &mut v {
                    m.insert("offlineReady".into(), self.offline_ready(&g).into());
                    m.insert("saving".into(), (warming.contains(&g.id) || queued.contains(&g.id)).into());
                }
                v
            })
            .collect()
    }
}

fn emit_library_changed(app: &AppHandle) {
    let _ = app.emit("library:changed", ());
}

// ---------- web views that load MakeCode ----------

/// Every web view that shows MakeCode goes through the proxy. On Windows (WebView2) all of
/// them share one browser process, so they must all get the same switches.
fn through_proxy<'a, R: tauri::Runtime, M: Manager<R>>(
    b: WebviewWindowBuilder<'a, R, M>,
    proxy: &ProxyHandle,
) -> WebviewWindowBuilder<'a, R, M> {
    let b = b.background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
    if cfg!(windows) {
        // Replaces wry's defaults, so they're repeated first.
        let args = format!(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required \
             --disable-background-timer-throttling --disable-renderer-backgrounding --disable-backgrounding-occluded-windows {}",
            proxy.browser_args()
        );
        b.additional_browser_args(&args)
    } else {
        // Elsewhere the proxy is used, but nothing tells the web view to trust its key, so
        // games only load on Windows for now. The rest of the app works.
        match url::Url::parse(&proxy.url()) {
            Ok(u) => b.proxy_url(u),
            Err(_) => b,
        }
    }
}

/// Loads a game in a hidden window so the runner, compiler, simulator and the game's source
/// all land in the offline cache. Resolves once the simulator is running.
async fn warm(app: AppHandle, id: String) -> bool {
    let state = app.state::<Arc<App>>().inner().clone();
    if state.offline || !state.warming.lock().unwrap().insert(id.clone()) {
        return false;
    }
    emit_library_changed(&app);
    let mut events = state.proxy.events.subscribe();
    let label = format!("warm-{}", id.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>());
    let mut ok = false;
    // A local game runs under an id that changes with its contents (see play_id).
    let run_id = match state.play_id(&id) {
        Ok(run_id) => run_id,
        Err(e) => {
            log::warn!("couldn't read {id}: {e}");
            state.warming.lock().unwrap().remove(&id);
            emit_library_changed(&app);
            return false;
        }
    };
    match url::Url::parse(&games::run_url(&run_id)) {
        Ok(url) => {
            let builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url)).visible(false).title("Saving game");
            match through_proxy(builder, &state.proxy).build() {
                Ok(win) => {
                    ok = tokio::time::timeout(WARM_TIMEOUT, async {
                        loop {
                            match events.recv().await {
                                Ok(ProxyEvent::SimReady { run_id: ready }) if ready == run_id => return true,
                                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(_) => return false,
                            }
                        }
                    })
                    .await
                    .unwrap_or(false);
                    let _ = win.destroy();
                }
                Err(e) => log::warn!("couldn't open the loader for {id}: {e}"),
            }
        }
        Err(e) => log::warn!("bad run url for {id}: {e}"),
    }
    state.warming.lock().unwrap().remove(&id);
    if ok {
        let t = now();
        state.update_game(&id, |g| g.cached_at = Some(t));
    }
    emit_library_changed(&app);
    ok
}

// ---------- commands (the shell page's API; see ui/player-api.js) ----------

#[tauri::command]
fn library_list(state: State) -> Vec<Value> {
    state.library_view()
}

#[tauri::command]
async fn library_add(app: AppHandle, state: State<'_>, input: String) -> Result<Value, String> {
    let id = games::parse_game_id(&input).ok_or("That doesn't look like a MakeCode Arcade share link or game id.")?;
    let meta = match games::lookup(&state.http, &id).await {
        Lookup::Found(meta) => meta,
        Lookup::Missing => return Err("Game not found (is it shared publicly?)".into()),
        Lookup::Unreachable(e) => return Err(format!("Couldn't reach MakeCode: {e}")),
    };
    if !meta.target.is_empty() && meta.target != "arcade" {
        return Err(format!("That project is for {}, not Arcade.", meta.target));
    }
    let game = {
        let _guard = state.library_lock.lock().unwrap();
        let mut library = state.store.library();
        if let Some(existing) = library.iter().find(|g| g.id == id || (!meta.id.is_empty() && g.long_id.as_deref() == Some(&meta.id))) {
            return serde_json::to_value(existing).map_err(err);
        }
        let game = Game {
            id: id.clone(),
            long_id: (!meta.id.is_empty()).then(|| meta.id.clone()),
            title: if meta.name.is_empty() { id.clone() } else { meta.name.clone() },
            description: meta.description.clone(),
            added_at: Some(now()),
            ..Default::default()
        };
        library.push(game.clone());
        state.store.save_library(&library).map_err(err)?;
        game
    };
    tauri::async_runtime::spawn(warm(app, id));
    serde_json::to_value(game).map_err(err)
}

#[tauri::command]
fn library_remove(app: AppHandle, state: State, id: String) -> Result<(), String> {
    {
        let _guard = state.library_lock.lock().unwrap();
        let library: Vec<Game> = state.store.library().into_iter().filter(|g| g.id != id).collect();
        state.store.save_library(&library).map_err(err)?;
    }
    if id.starts_with("local-") && id.len() == 16 && id[6..].chars().all(|c| c.is_ascii_hexdigit()) {
        for ext in [".json", ".png"] {
            let _ = std::fs::remove_file(state.store.local_snapshot(&id, ext));
        }
    }
    emit_library_changed(&app);
    Ok(())
}

#[tauri::command]
fn library_warm(app: AppHandle, id: String) {
    tauri::async_runtime::spawn(warm(app, id));
}

/// "Run Save For Offline": saves every game that isn't ready yet, one at a time.
#[tauri::command]
fn library_save_all(app: AppHandle, state: State) -> Value {
    if state.offline {
        return json!({ "ok": false, "error": "Offline mode only plays saved games." });
    }
    if state.saving_all.load(Ordering::SeqCst) {
        return json!({ "ok": true, "queued": state.queued.lock().unwrap().len(), "alreadyRunning": true });
    }
    let todo: Vec<String> = {
        let warming = state.warming.lock().unwrap();
        state.store.library().into_iter().filter(|g| !state.offline_ready(g) && !warming.contains(&g.id)).map(|g| g.id).collect()
    };
    if todo.is_empty() {
        return json!({ "ok": true, "queued": 0 });
    }
    state.saving_all.store(true, Ordering::SeqCst);
    state.queued.lock().unwrap().extend(todo.iter().cloned());
    emit_library_changed(&app);
    let count = todo.len();
    let state = state.inner().clone();
    tauri::async_runtime::spawn(async move {
        for id in todo {
            state.queued.lock().unwrap().remove(&id);
            warm(app.clone(), id).await;
        }
        state.saving_all.store(false, Ordering::SeqCst);
    });
    json!({ "ok": true, "queued": count })
}

#[derive(Serialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct RedownloadReport {
    running: bool,
    done: usize,
    total: usize,
    updated: usize,
    missing: Vec<String>,
    skipped: usize,
    failed: usize,
}

/// Redownloads every shared game, to pick up changes made since it was saved. A game MakeCode
/// no longer has is kept, with its saved files, and marked as missing; it still plays offline.
async fn redownload_all(app: AppHandle) -> RedownloadReport {
    let state = app.state::<Arc<App>>().inner().clone();
    let mut report = RedownloadReport::default();
    if state.offline || state.redownloading.swap(true, Ordering::SeqCst) {
        return report;
    }
    let list: Vec<Game> = state.store.library().into_iter().filter(|g| !g.is_local()).collect();
    report.total = list.len();
    report.running = true;
    let _ = app.emit("library:redownload", &report);
    for game in list {
        let lookup = games::lookup(&state.http, &game.id).await;
        let t = now();
        let mut result = RefreshResult::Skipped;
        state.update_game(&game.id, |g| result = games::apply_lookup(g, &lookup, &t));
        match result {
            RefreshResult::Updated => {
                // Loading the game again fetches its source, the runner and the simulator
                // fresh (they are network-first), replacing the saved copies.
                if warm(app.clone(), game.id.clone()).await {
                    report.updated += 1;
                } else {
                    report.failed += 1;
                }
            }
            RefreshResult::KeptMissing => report.missing.push(game.title.clone()),
            RefreshResult::Skipped => report.skipped += 1,
            RefreshResult::Local => {}
        }
        report.done += 1;
        let _ = app.emit("library:redownload", &report);
        emit_library_changed(&app);
    }
    report.running = false;
    state.redownloading.store(false, Ordering::SeqCst);
    let _ = app.emit("library:redownload", &report);
    report
}

#[tauri::command]
fn library_redownload_all(app: AppHandle, state: State) -> Value {
    if state.offline {
        return json!({ "ok": false, "error": "Offline mode can't download games." });
    }
    if state.redownloading.load(Ordering::SeqCst) {
        return json!({ "ok": true, "alreadyRunning": true });
    }
    tauri::async_runtime::spawn(redownload_all(app));
    json!({ "ok": true })
}

/// Adds a project file or folder, then compiles it once in a hidden loader: that checks the
/// project, caches the runner for offline play and takes a thumbnail.
async fn add_path(app: AppHandle, path: PathBuf) -> Value {
    let state = app.state::<Arc<App>>().inner().clone();
    let added = tauri::async_runtime::spawn_blocking(move || state.add_local(&path)).await;
    match added {
        Ok(Ok((game, _new))) => {
            emit_library_changed(&app);
            tauri::async_runtime::spawn(warm(app.clone(), game.id.clone()));
            json!({ "ok": true, "game": game })
        }
        Ok(Err(e)) => json!({ "ok": false, "error": e.to_string() }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

#[tauri::command]
async fn library_open_dialog(app: AppHandle, kind: Option<String>) -> Value {
    let dialog = app.dialog().file();
    let dialog = match app.get_webview_window("main") {
        Some(w) => dialog.set_parent(&w),
        None => dialog,
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    if kind.as_deref() == Some("folder") {
        dialog.set_title("Open a MakeCode project folder").pick_folder(move |f| {
            let _ = tx.send(f);
        });
    } else {
        dialog
            .set_title("Open a MakeCode Arcade project")
            .add_filter("MakeCode projects", &["png", "uf2", "zip", "arcade", "mkcd", "ts", "elf", "hex", "json"])
            .add_filter("All files", &["*"])
            .pick_file(move |f| {
                let _ = tx.send(f);
            });
    }
    let picked = rx.await.ok().flatten().and_then(|f| f.into_path().ok());
    match picked {
        Some(path) => add_path(app, path).await,
        None => json!({ "ok": false, "canceled": true }),
    }
}

/// A file or folder dropped on the window (see the DragDrop handler in main).
#[tauri::command]
async fn library_add_path(app: AppHandle, path: String) -> Value {
    add_path(app, PathBuf::from(path)).await
}

#[tauri::command]
fn controls_get(state: State) -> Value {
    state.store.controls()
}

#[tauri::command]
fn controls_set(state: State, value: Value) -> Result<(), String> {
    state.store.save_controls(&value).map_err(err)
}

#[tauri::command]
fn settings_get(state: State) -> Value {
    serde_json::to_value(state.store.settings()).unwrap_or_default()
}

#[tauri::command]
fn settings_set(app: AppHandle, state: State, patch: Map<String, Value>) -> Result<Value, String> {
    let next = state.store.update_settings(&patch).map_err(err)?;
    if patch.contains_key("startWithWindows") {
        apply_login_item(&app, next.start_with_windows);
    }
    serde_json::to_value(next).map_err(err)
}

#[tauri::command]
fn app_info(app: AppHandle, state: State) -> Value {
    json!({
        "offline": state.offline,
        "kiosk": state.kiosk,
        "dataDir": state.store.dir(),
        "version": app.package_info().version.to_string(),
        "platform": std::env::consts::OS,
    })
}

#[tauri::command]
async fn game_start(state: State<'_>, id: String) -> Result<Value, ()> {
    if !state.store.library().iter().any(|g| g.id == id) {
        return Ok(json!({ "ok": false, "error": "That game isn't in the library any more." }));
    }
    let app = state.inner().clone();
    let play = { let id = id.clone(); tauri::async_runtime::spawn_blocking(move || app.play_id(&id)).await };
    let run_id = match play {
        Ok(Ok(run_id)) => run_id,
        Ok(Err(e)) => return Ok(json!({ "ok": false, "error": e })),
        Err(e) => return Ok(json!({ "ok": false, "error": e.to_string() })),
    };
    let t = now();
    state.update_game(&id, |g| g.last_played_at = Some(t));
    Ok(json!({ "ok": true, "url": games::run_url(&run_id) }))
}

#[tauri::command]
fn game_mark_cached(state: State, id: String) {
    let t = now();
    state.update_game(&id, |g| g.cached_at = Some(t));
}

#[tauri::command]
fn themes_list(state: State) -> Vec<themes::ThemeInfo> {
    themes::list(&state.theme_roots)
}

#[tauri::command]
fn window_toggle_fullscreen(window: WebviewWindow, state: State) {
    if state.kiosk {
        return;
    }
    let full = window.is_fullscreen().unwrap_or(false);
    let _ = window.set_fullscreen(!full);
}

#[tauri::command]
fn app_quit(app: AppHandle) {
    app.exit(0);
}

// ---------- updates ----------

const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(5);
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Installed Windows builds update themselves. A dev build only does with ARCADE_UPDATE_FEED
/// set (for testing), and then installs only on Windows.
fn updates_enabled(offline: bool) -> bool {
    !offline && ((cfg!(windows) && !cfg!(debug_assertions)) || std::env::var_os("ARCADE_UPDATE_FEED").is_some())
}

fn set_update(app: &AppHandle, f: impl FnOnce(&mut update::State)) {
    let state = app.state::<Arc<App>>();
    let snapshot = {
        let mut u = state.updates.state.lock().unwrap();
        f(&mut u);
        u.clone()
    };
    let _ = app.emit("update:state", snapshot);
}

/// Looks for a newer release and downloads its installer. The update installs when the person
/// presses "Restart to update", or the next time the app closes normally.
async fn check_for_update(app: AppHandle) {
    let state = app.state::<Arc<App>>().inner().clone();
    let u = &state.updates;
    if !updates_enabled(state.offline) || u.ready.lock().unwrap().is_some() || u.busy.swap(true, Ordering::SeqCst) {
        return;
    }
    set_update(&app, |s| {
        s.status = "checking".into();
        s.error = None;
    });
    let result: Result<Option<update::Plan>, String> = async {
        let releases = update::fetch_releases(&state.http).await?;
        let current = app.package_info().version.to_string();
        let Some((version, release)) = update::newer_release(&releases, &current) else { return Ok(None) };
        let manifest = match release.assets.iter().find(|a| a.name == update::MANIFEST_ASSET) {
            Some(a) => Some(
                update::fetch_json::<update::Manifest>(&state.http, &a.browser_download_url)
                    .await
                    .map_err(|e| format!("Couldn't read {}: {e}", update::MANIFEST_ASSET))?,
            ),
            None => None,
        };
        let plan = update::plan_install(&version, release, manifest.as_ref())?;
        let dir = std::env::temp_dir().join("arcade-player-update");
        std::fs::create_dir_all(&dir).map_err(err)?;
        let file = dir.join(&plan.file_name);
        let v = plan.version.clone();
        set_update(&app, |s| {
            s.status = "downloading".into();
            s.new_version = Some(v.clone());
            s.percent = Some(0);
        });
        let mut last = 0;
        let progress_app = app.clone();
        update::download_verified(&state.http, &plan, &file, |p| {
            if p != last {
                last = p;
                set_update(&progress_app, |s| s.percent = Some(p));
            }
        })
        .await?;
        *u.ready.lock().unwrap() = Some((plan.clone(), file));
        Ok(Some(plan))
    }
    .await;
    match result {
        Ok(Some(plan)) => set_update(&app, |s| {
            s.status = "ready".into();
            s.new_version = Some(plan.version);
            s.percent = None;
        }),
        Ok(None) => set_update(&app, |s| s.status = "current".into()),
        Err(e) => set_update(&app, |s| {
            s.status = "error".into();
            s.error = Some(e);
            s.percent = None;
        }),
    }
    u.busy.store(false, Ordering::SeqCst);
}

/// Starts the script that installs the downloaded update once this app has exited.
fn launch_update(state: &App) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Updates install only on Windows.".into());
    }
    let ready = state.updates.ready.lock().unwrap().clone();
    let Some((plan, installer)) = ready else { return Err("No update is ready.".into()) };
    if state.updates.launched.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let run = || -> Result<(), String> {
        let exe = std::env::current_exe().map_err(err)?;
        let script = update::install_script(std::process::id(), &installer, &plan.args, &exe)?;
        let path = installer.with_file_name("install-update.cmd");
        std::fs::write(&path, script).map_err(err)?;
        let mut cmd = std::process::Command::new(std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()));
        cmd.args(["/d", "/c"]).arg(&path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
        }
        cmd.spawn().map_err(err)?;
        Ok(())
    };
    run().inspect_err(|_| state.updates.launched.store(false, Ordering::SeqCst))
}

#[tauri::command]
fn update_get(state: State) -> Value {
    serde_json::to_value(state.updates.state.lock().unwrap().clone()).unwrap_or_default()
}

/// "Check for updates now". False when updates don't run here (dev build, offline mode).
#[tauri::command]
fn update_check(app: AppHandle, state: State) -> bool {
    if !updates_enabled(state.offline) {
        return false;
    }
    tauri::async_runtime::spawn(check_for_update(app));
    true
}

#[tauri::command]
fn update_install(app: AppHandle, state: State) -> Value {
    match launch_update(&state) {
        Ok(()) => {
            app.exit(0);
            json!({ "ok": true })
        }
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

/// Settings -> Shut down / Restart this PC (the page asks for a second press first).
#[tauri::command]
fn system_power(app: AppHandle, action: String) -> Value {
    let flag = match action.as_str() {
        "shutdown" => "/s",
        "restart" => "/r",
        _ => return json!({ "ok": false, "error": "Unknown power action." }),
    };
    if !cfg!(windows) {
        return json!({ "ok": false, "error": "This is only supported on Windows." });
    }
    match std::process::Command::new("shutdown").args([flag, "/t", "0"]).status() {
        Ok(s) if s.success() => {
            app.state::<Arc<App>>().updates.install_on_quit.store(false, Ordering::SeqCst);
            app.exit(0);
            json!({ "ok": true })
        }
        Ok(s) => json!({ "ok": false, "error": format!("shutdown exited with {s}") }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

/// Pixel art needs whole device pixels. With Windows display scaling at 125%, one CSS pixel is
/// 1.25 device pixels, and Chromium can't lay out 3 device pixels (2.4 CSS px) exactly, so
/// edges smear. Zooming the page by 1 / scale makes one CSS pixel one device pixel; ui/theme.js
/// then picks a whole-number scale. Other platforms use whole-number scales already.
fn match_display_scale(window: &WebviewWindow) {
    if cfg!(windows) {
        if let Ok(scale) = window.scale_factor() {
            let _ = window.set_zoom(1.0 / scale);
        }
    }
}

fn apply_login_item(app: &AppHandle, on: bool) {
    // A dev build would register target/debug, so only installed builds do this.
    if cfg!(debug_assertions) {
        return;
    }
    use tauri_plugin_autostart::ManagerExt;
    let auto = app.autolaunch();
    let _ = if on { auto.enable() } else { auto.disable() };
}

// ---------- theme files ----------

/// `theme://localhost/<id>/<file>` (`http://theme.localhost/...` on Windows): files of the
/// built-in and user themes, for the shell page.
fn theme_file(app: &AppHandle, path: &str) -> Response<Vec<u8>> {
    let state = app.state::<Arc<App>>();
    let path = url_decode(path.trim_start_matches('/'));
    let (id, rel) = path.split_once('/').unwrap_or((path.as_str(), ""));
    let found = themes::resolve(&state.theme_roots, id, rel).and_then(|p| std::fs::read(&p).ok().map(|b| (p, b)));
    match found {
        Some((p, body)) => {
            let ctype = match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
                Some("png") => "image/png",
                Some("json") => "application/json",
                Some("ttf") => "font/ttf",
                Some("otf") => "font/otf",
                Some("woff2") => "font/woff2",
                Some("woff") => "font/woff",
                Some("gif") => "image/gif",
                _ => "application/octet-stream",
            };
            Response::builder()
                .header("content-type", ctype)
                .header("access-control-allow-origin", "*")
                .header("cache-control", "no-cache")
                .body(body)
                .unwrap()
        }
        None => Response::builder().status(StatusCode::NOT_FOUND).body(b"Not found".to_vec()).unwrap(),
    }
}

fn url_decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()
}

// ---------- start ----------

/// 1.2.6 installed this copy: remove 1.2 (its data stays and is used as-is).
fn take_over_from_12(data_dir: &std::path::Path) {
    let Some(handoff) = migrate::read_handoff(data_dir) else { return };
    let exe = std::env::current_exe().unwrap_or_default();
    if let migrate::Plan::Uninstall { exe, args } = migrate::plan(&handoff, &exe) {
        log::info!("removing 1.2: {}", exe.display());
        if let Err(e) = std::process::Command::new(&exe).args(&args).spawn() {
            log::warn!("couldn't run 1.2's uninstaller: {e}");
            return; // try again next start
        }
    }
    migrate::finish(data_dir);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let offline = args.iter().any(|a| a == "--offline");
    let kiosk = args.iter().any(|a| a == "--kiosk");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .register_uri_scheme_protocol("theme", |ctx, req| theme_file(ctx.app_handle(), req.uri().path()))
        .setup(move |app| {
            let store = Store::open(arcade_core::store::default_data_dir())?;
            take_over_from_12(store.dir());
            let cache = RequestCache::new(store.dir().join("offline-cache"))?;
            let upstream = std::env::var("ARCADE_PROXY_UPSTREAM").ok().filter(|_| cfg!(debug_assertions));
            let proxy = tauri::async_runtime::block_on(proxy::start(ProxyConfig { store: store.clone(), cache: cache.clone(), offline, upstream }))
                .map_err(|e| format!("couldn't start the proxy: {e}"))?;

            let builtin_themes = app
                .path()
                .resource_dir()
                .map(|d| d.join("themes"))
                .ok()
                .filter(|d| d.is_dir())
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../themes"));
            let theme_roots = vec![(builtin_themes, true), (store.dir().join("themes"), false)];
            let settings = store.settings();

            let state = Arc::new(App {
                store,
                cache,
                proxy,
                http: games::http_client(),
                offline,
                kiosk,
                theme_roots,
                library_lock: Mutex::new(()),
                warming: Mutex::new(HashSet::new()),
                queued: Mutex::new(HashSet::new()),
                saving_all: AtomicBool::new(false),
                redownloading: AtomicBool::new(false),
                updates: Updates::default(),
            });
            {
                let mut u = state.updates.state.lock().unwrap();
                u.version = app.package_info().version.to_string();
                u.status = if updates_enabled(offline) { "idle" } else { "disabled" }.into();
                state.updates.install_on_quit.store(true, Ordering::SeqCst);
            }
            app.manage(state.clone());

            let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Arcade Player")
                .inner_size(1024.0, 800.0)
                .min_inner_size(480.0, 360.0)
                .fullscreen(kiosk || settings.start_fullscreen)
                .decorations(!kiosk);
            let main = through_proxy(builder, &state.proxy).build()?;
            match_display_scale(&main);
            let w = main.clone();
            let handle = app.handle().clone();
            main.on_window_event(move |e| match e {
                tauri::WindowEvent::ScaleFactorChanged { .. } => match_display_scale(&w),
                // The web view hands dropped files to the app (with their paths), not to the page.
                tauri::WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => {
                    let _ = handle.emit("drop:hover", true);
                }
                tauri::WindowEvent::DragDrop(DragDropEvent::Leave) => {
                    let _ = handle.emit("drop:hover", false);
                }
                tauri::WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
                    let _ = handle.emit("drop:hover", false);
                    let _ = handle.emit("drop:files", paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>());
                }
                _ => {}
            });

            apply_login_item(app.handle(), settings.start_with_windows);
            if updates_enabled(offline) {
                // The "automatic updates" setting gates the timed checks; a manual check always runs.
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(UPDATE_FIRST_CHECK).await;
                    loop {
                        if handle.state::<Arc<App>>().store.settings().auto_update {
                            check_for_update(handle.clone()).await;
                        }
                        tokio::time::sleep(UPDATE_EVERY).await;
                    }
                });
            }
            if !offline {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    let s = handle.state::<Arc<App>>().store.settings();
                    if s.redownload_on_start {
                        redownload_all(handle.clone()).await;
                    }
                    if s.save_missing_on_start {
                        let state = handle.state::<Arc<App>>();
                        library_save_all(handle.clone(), state);
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            library_list,
            library_add,
            library_remove,
            library_warm,
            library_save_all,
            library_redownload_all,
            library_open_dialog,
            library_add_path,
            controls_get,
            controls_set,
            settings_get,
            settings_set,
            app_info,
            game_start,
            game_mark_cached,
            themes_list,
            window_toggle_fullscreen,
            app_quit,
            update_get,
            update_check,
            update_install,
            system_power
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Arcade Player")
        .run(|app, event| {
            // A downloaded update installs when the app closes normally, as in 1.2.
            if let tauri::RunEvent::Exit = event {
                if let Some(state) = app.try_state::<Arc<App>>() {
                    if state.updates.install_on_quit.load(Ordering::SeqCst) && state.updates.ready.lock().unwrap().is_some() {
                        if let Err(e) = launch_update(&state) {
                            log::warn!("update not installed: {e}");
                        }
                    }
                }
            }
        });
}
