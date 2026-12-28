// Some code is only used on Windows (its sandbox, dictation): no warnings about it elsewhere.
#![cfg_attr(not(windows), allow(dead_code, unused_imports, unused_labels))]

mod attach;
mod changes;
mod commands;
mod chats;
mod context;
mod download;
mod engine;
mod gguf;
mod hardware;
mod hf;
mod images;
mod import;
#[cfg(target_os = "linux")]
mod linux;
mod models;
mod paths;
mod project;
mod rebrand;
mod server;
mod settings;
mod speech;
#[cfg(windows)]
mod sandbox;
mod untrusted;
mod web;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;

use hardware::Hardware;
use paths::Paths;
use server::{Phase, Server, StartArgs};
use settings::Settings;

type Res<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

pub struct AppState {
    paths: RwLock<Option<Paths>>,
    settings: Mutex<Settings>,
    hardware: Hardware,
    server: Server,
    http: reqwest::Client,
    /// For talking to Locruss's own engine on 127.0.0.1: never through a proxy set on the PC
    /// (chats must not pass through one).
    local_http: reqwest::Client,
    /// Running downloads/installs by task id, with their cancel flag.
    tasks: Mutex<HashMap<String, Arc<AtomicBool>>>,
    generation: Mutex<Option<Arc<AtomicBool>>>,
    /// The last folder the user chose in the folder dialog (set_root only accepts that or the default).
    picked_folder: Mutex<Option<PathBuf>>,
    /// The project folder chosen for a chat that has no message yet (it is linked when the chat is made).
    pending_project: Mutex<Option<String>>,
}

impl AppState {
    fn paths(&self) -> Res<Paths> {
        self.paths.read().unwrap().clone().ok_or_else(|| "Choose a data folder first.".into())
    }
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }
    fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Res<()> {
        let paths = self.paths()?;
        let mut s = self.settings.lock().unwrap();
        f(&mut s);
        if paths::is_preview() {
            return Ok(()); // preview: changes last only for this window, the real settings stay untouched
        }
        s.save(&paths).map_err(err)
    }
    fn begin_task(&self, task: &str) -> Res<Arc<AtomicBool>> {
        let mut tasks = self.tasks.lock().unwrap();
        // While the data folder is being renamed (coming from Lychnos, or going back) nothing else
        // starts, and that step itself only starts when nothing else is running: work begun in
        // between would write into a folder under the name that is being left.
        if tasks.contains_key(REBRAND) {
            return Err(RENAMING.into());
        }
        if task == REBRAND && !tasks.is_empty() {
            return Err("Wait until the running download, import or attachment has finished (or cancel it) first.".into());
        }
        if tasks.contains_key(task) {
            return Err("Already in progress.".into());
        }
        let flag = Arc::new(AtomicBool::new(false));
        tasks.insert(task.into(), flag.clone());
        Ok(flag)
    }
    fn end_task(&self, task: &str) {
        self.tasks.lock().unwrap().remove(task);
    }
    fn is_running(&self, task: &str) -> bool {
        self.tasks.lock().unwrap().contains_key(task)
    }
}

// ------------------------------------------------------------------ data folder

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    root: Option<String>,
    default_root: String,
    version: String,
    /// Started with --first-run-preview.
    preview: bool,
}

#[tauri::command]
fn bootstrap(app: AppHandle, state: State<AppState>) -> Bootstrap {
    Bootstrap {
        root: state.paths.read().unwrap().as_ref().map(|p| p.root.display().to_string()),
        default_root: paths::default_root().display().to_string(),
        version: app.package_info().version.to_string(),
        preview: paths::is_preview(),
    }
}

#[tauri::command]
async fn pick_folder(app: AppHandle, state: State<'_, AppState>) -> Res<Option<String>> {
    let picked = app.dialog().file().blocking_pick_folder().and_then(|p| p.into_path().ok());
    *state.picked_folder.lock().unwrap() = picked.clone();
    Ok(picked.map(|p| p.display().to_string()))
}

fn activate_root(state: &AppState, root: PathBuf) -> anyhow::Result<()> {
    paths::check_root(&root)?;
    let p = Paths::new(root);
    p.ensure()?;
    paths::save_root(&p.root)?;
    // A preview window may run next to the normal app on the same data: never stop its engine.
    if !paths::is_preview() {
        server::kill_leftover(&p);
        // Attachments added but never sent last time (they may hold extracted text).
        attach::clear_pending(&p);
        images::clear_work(&p);
        engine::recover(&p);
        server::clear_run_dirs(&p); // socket files of earlier runs
        #[cfg(windows)]
        sandbox::remove_leftover_profiles();
        import::clear_unfinished(&p.models());
    }
    *state.settings.lock().unwrap() = Settings::load(&p);
    *state.paths.write().unwrap() = Some(p);
    Ok(())
}

#[tauri::command]
async fn set_root(app: AppHandle, state: State<'_, AppState>, path: String) -> Res<()> {
    not_while_generating(&state)?;
    // Held for the whole move: the renaming step can't begin in the middle of it (nor this in the
    // middle of that).
    state.begin_task("data-folder").map_err(|e| busy_or(e, "The data folder is already being changed."))?;
    let _held = Held(&state, "data-folder".into());
    if state.is_running("import") {
        return Err("Wait until the model file has been imported (or cancel it) first.".into());
    }
    // Only the default folder, or the LocrussData folder inside one the user just picked in the
    // folder dialog (never an arbitrary path, e.g. a network share).
    let wanted = PathBuf::from(&path);
    let picked = state.picked_folder.lock().unwrap().clone();
    let same = |a: &std::path::Path, b: &std::path::Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    let allowed = same(&wanted, &paths::default_root())
        || picked.as_ref().is_some_and(|p| same(&wanted, p) || same(&wanted, &p.join("LocrussData")));
    if !allowed {
        return Err("Choose the data folder with the Change… button.".into());
    }
    if let Ok(old) = state.paths() {
        state.server.stop(&app, &old).await;
    }
    activate_root(&state, PathBuf::from(path)).map_err(err)
}

// ------------------------------------------------------------------ carried over from Lychnos

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RebrandInfo {
    #[serde(flatten)]
    status: rebrand::Status,
    /// Something of Lychnos is still there: the window asks what to do.
    pending: bool,
    /// Carried over earlier: Settings offers the way back.
    from_lychnos: bool,
}

#[tauri::command]
fn rebrand_status(state: State<AppState>) -> RebrandInfo {
    let root = state.paths().ok().map(|p| p.root);
    // The first-run preview shows a brand-new PC and must never touch a real install.
    let status = if paths::is_preview() { rebrand::Status::default() } else { rebrand::status(root.as_deref()) };
    RebrandInfo { pending: status.pending(), from_lychnos: state.settings.lock().unwrap().from_lychnos, status }
}

#[derive(Serialize)]
struct RebrandStep {
    label: &'static str,
    ok: bool,
    detail: String,
}

/// Task held for the whole of "Continue" and "Go back to Lychnos" (see `begin_task`).
const REBRAND: &str = "rebrand";
/// What anything else is told while that step is at work.
const RENAMING: &str = "Wait a moment: Locruss is still renaming your data folder.";

/// Why a task could not begin: the renaming step says so itself, anything else gets `other`.
fn busy_or(e: String, other: &str) -> String {
    if e == RENAMING { e } else { other.to_string() }
}

/// Ends a task when it goes out of scope, on every way out.
struct Held<'a>(&'a AppState, String);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.end_task(&self.1);
    }
}

/// Held while files are being attached: they are written into the data folder, so this and the
/// renaming of that folder keep each other out.
fn attaching(state: &AppState) -> Res<Held<'_>> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let task = format!("attach:{}", N.fetch_add(1, Ordering::Relaxed));
    state.begin_task(&task)?;
    Ok(Held(state, task))
}

fn quiet_for_rebrand(state: &AppState) -> Res<()> {
    not_while_generating(state)?;
    if paths::is_preview() {
        return Err("Not available in the first-run preview.".into());
    }
    if !state.tasks.lock().unwrap().is_empty() {
        return Err("Wait until the running download, import or attachment has finished (or cancel it) first.".into());
    }
    Ok(())
}

/// "Continue" in the "Lychnos is now Locruss" dialog. Each step can fail on its own (a file open in
/// another program, Lychnos still running) and be tried again; Locruss works meanwhile.
#[tauri::command]
async fn rebrand_apply(app: AppHandle, state: State<'_, AppState>) -> Res<Vec<RebrandStep>> {
    let _turn = RebrandTurn::take()?;
    quiet_for_rebrand(&state)?;
    state.begin_task(REBRAND)?;
    let _held = Held(&state, REBRAND.into());
    let old = state.paths()?;
    state.server.stop(&app, &old).await;
    let before = rebrand::status(Some(&old.root));
    let mut steps = Vec::new();

    let program = tauri::async_runtime::spawn_blocking(rebrand::remove_old_program).await.map_err(|e| e.to_string())?;
    steps.push(RebrandStep {
        label: "The Lychnos program is removed",
        ok: program.is_ok(),
        detail: program.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default(),
    });

    // Only once Lychnos is gone: while it is installed it still needs the folder under its own name.
    let data = if program.is_ok() {
        rebrand::rename_data(&old.root).and_then(|root| {
            // From here the data is at `root`: Locruss's note must say so before anything else. If it
            // can't be written, the folder gets its name back and the step counts as not done.
            if let Err(e) = paths::save_root(&root) {
                // Only the mark changed: the folder is where every note says; the next try finishes it.
                if root == old.root {
                    return Err(e.context("could not record where the data is"));
                }
                if rebrand::restore_data_name(&root).is_ok() {
                    return Err(e.context("could not record where the data is, so the folder kept its name"));
                }
                // The name could not be put back either: the data is at `root`, so Locruss works from
                // there now, and at its next start finds it next to the folder the notes name.
                *state.paths.write().unwrap() = Some(Paths::new(root.clone()));
                if let Err(e) = activate_root(&state, root.clone()) {
                    eprintln!("after the rename: {e:#}");
                }
                return Err(e.context(format!("your data is now in {} but that could not be recorded; try again", root.display())));
            }
            *state.paths.write().unwrap() = Some(Paths::new(root.clone()));
            if let Err(e) = activate_root(&state, root.clone()) {
                eprintln!("after the rename: {e:#}");
            }
            Ok(root)
        })
    } else {
        Err(anyhow::anyhow!("Waiting for the step above."))
    };
    steps.push(RebrandStep {
        label: "Your data folder is renamed (nothing is copied or deleted)",
        ok: data.is_ok(),
        detail: match &data {
            Ok(root) => root.display().to_string(),
            Err(e) => format!("{e:#}"),
        },
    });

    // Lychnos's own notes go last, and only once Lychnos itself is gone and no longer needs them.
    let settings = if steps.iter().all(|s| s.ok) {
        rebrand::remove_old_settings().map_err(|e| format!("{e:#}"))
    } else {
        Err("Waiting for the steps above.".to_string())
    };
    steps.push(RebrandStep { label: "Lychnos's leftover settings are removed", ok: settings.is_ok(), detail: settings.err().unwrap_or_default() });

    if before.pending() {
        let _ = state.update_settings(|s| s.from_lychnos = true);
    }
    Ok(steps)
}

/// "Go back to Lychnos": the data folder gets Lychnos's name and mark again, and Lychnos's note of
/// where it is. Returns what the user should do next; `rebrand_leave` then closes Locruss.
#[tauri::command]
async fn rebrand_go_back(app: AppHandle, state: State<'_, AppState>) -> Res<String> {
    let _turn = RebrandTurn::take()?;
    quiet_for_rebrand(&state)?;
    state.begin_task(REBRAND)?;
    let _held = Held(&state, REBRAND.into());
    let old = state.paths()?;
    state.server.stop(&app, &old).await;
    let went = rebrand::go_back(&old.root).map_err(|e| format!("{e:#}"))?;
    *state.paths.write().unwrap() = None; // nothing more is written to the data from here
    WENT_BACK.store(true, std::sync::atomic::Ordering::Relaxed);
    let place = went.root.display();
    Ok(if went.old_program {
        format!("Your data is back under Lychnos's name ({place}). Lychnos is still installed: open it from the Start menu. Locruss will now close and be removed.")
    } else {
        let _ = app.opener().open_url(LYCHNOS_DOWNLOAD, None::<&str>);
        format!(
            "Your data is back under Lychnos's name ({place}). The download page of Lychnos 0.1.3 has been opened in your browser: \
             install it and all your chats, models and settings will be there. Locruss will now close and be removed."
        )
    })
}

/// Set by `rebrand_go_back`: only then may `rebrand_leave` remove Locruss.
static WENT_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Continue" and "Go back" rename the same folder in opposite directions: only one at a time.
static REBRAND_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct RebrandTurn;
impl RebrandTurn {
    fn take() -> Res<Self> {
        if REBRAND_BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Err("Locruss is already working on this. Wait until it has finished.".into());
        }
        Ok(RebrandTurn)
    }
}
impl Drop for RebrandTurn {
    fn drop(&mut self) {
        REBRAND_BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The last Lychnos release.
const LYCHNOS_DOWNLOAD: &str = "https://github.com/Pereira3/Locruss/releases/tag/v0.1.3";

/// After `rebrand_go_back`: removes Locruss the quiet way (its uninstaller keeps data in that mode,
/// and finds none of its own anyway) and closes the window.
#[tauri::command]
fn rebrand_leave(app: AppHandle) {
    if !WENT_BACK.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if !paths::is_preview() && !cfg!(debug_assertions) {
        if let Some(un) = paths::program_dir().map(|d| d.join("uninstall.exe")).filter(|u| u.is_file()) {
            let _ = std::process::Command::new(un).arg("/P").current_dir(std::env::temp_dir()).spawn();
        }
    }
    app.exit(0);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoveResult {
    /// The data folder still exists because it contains files Locruss didn't create.
    folder_kept: Option<String>,
    /// Windows' uninstaller was opened (Locruss closes right after).
    uninstaller_started: bool,
}

/// "Delete all data and uninstall": stops the AI, deletes everything Locruss stored, then opens
/// the Windows uninstaller for the program and closes the app.
#[tauri::command]
async fn uninstall_everything(app: AppHandle, state: State<'_, AppState>) -> Res<RemoveResult> {
    if paths::is_preview() {
        return Err("Not available in first-run preview mode.".into());
    }
    if state.is_running(REBRAND) {
        return Err(RENAMING.into());
    }
    // Data still under Lychnos's name may still be Lychnos's to use: never deleted from here.
    if !paths::is_locruss_data_folder(&state.paths()?.root) {
        return Err("Your data folder still has Lychnos's name. Restart Locruss and choose Continue (or Go back to Lychnos) first.".into());
    }
    if !native_confirm(&app, "Delete everything?", if cfg!(windows) { "Permanently delete ALL your Locruss chats, downloaded models, AI engines and settings, then uninstall Locruss? This cannot be undone." } else { "Permanently delete ALL your Locruss chats, downloaded models, AI engines and settings? This cannot be undone." }, "Delete everything") {
        return Err("Cancelled".into());
    }
    for flag in state.tasks.lock().unwrap().values() {
        flag.store(true, Ordering::Relaxed);
    }
    let paths = state.paths()?;
    state.server.stop(&app, &paths).await;
    // Downloads, an image or a dictation being made end once they see the flag: waited for, so
    // their files are closed before anything is deleted.
    for _ in 0..50 {
        if state.tasks.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(800)).await; // and the engine releases its files
    // A file can stay open for a moment after its program ended: tried a few times. Chats are
    // deleted last (see `remove_all_data`), so a failure here has not removed them.
    let mut removed = paths::remove_all_data(&paths);
    for _ in 0..5 {
        if removed.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        removed = paths::remove_all_data(&paths);
    }
    let root_removed = removed.map_err(err)?;
    paths::remove_config();
    #[cfg(windows)]
    sandbox::remove_profile();
    *state.paths.write().unwrap() = None;

    let uninstaller = paths::program_dir().map(|d| d.join("uninstall.exe")).filter(|p| p.exists());
    let started = match uninstaller {
        // /DELETEAPPDATA: the uninstaller also removes the window's cache (WebView2 profile).
        Some(exe) => std::process::Command::new(exe).arg("/DELETEAPPDATA").spawn().is_ok(),
        None => false, // development build: nothing installed
    };
    if started {
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            app2.exit(0);
        });
    }
    Ok(RemoveResult {
        folder_kept: (!root_removed).then(|| paths.root.display().to_string()),
        uninstaller_started: started,
    })
}

// ------------------------------------------------------------------ overview

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineView {
    build: engine::Build,
    installed: Option<engine::Installed>,
    busy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpeechModelView {
    model: speech::Model,
    downloaded: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpeechView {
    /// The engine and the chosen model are both there: the microphone button works.
    ready: bool,
    engine: Option<String>,
    models: Vec<SpeechModelView>,
    model: Option<String>,
    language: String,
    busy: bool,
}

fn speech_view(state: &AppState, paths: &Paths) -> SpeechView {
    let s = state.settings();
    let engine = engine::installed(paths, speech::ENGINE);
    let models: Vec<SpeechModelView> = speech::MODELS.iter().map(|m| SpeechModelView { model: *m, downloaded: speech::is_downloaded(paths, m) }).collect();
    // The chosen model, or whichever one is there.
    let model = s.speech_model.clone().filter(|id| models.iter().any(|m| m.downloaded && m.model.id == id))
        .or_else(|| models.iter().find(|m| m.downloaded).map(|m| m.model.id.to_string()));
    let busy = state.is_running(&format!("engine:{}", speech::ENGINE)) || speech::MODELS.iter().any(|m| state.is_running(&speech::task(m)));
    SpeechView { ready: engine.is_some() && model.is_some(), engine: engine.map(|e| e.version), models, model, language: s.speech_language, busy }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelView {
    model: models::CatalogModel,
    installed: bool,
    /// Its vision add-on is downloaded, so it can see images.
    vision: bool,
    partial_bytes: u64,
    busy: bool,
    fit: models::Fit,
    fit_note: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImageModelView {
    model: images::ImageModel,
    installed: bool,
    download_gb: f64,
    /// Memory needed with this PC's image engine (GB), creating and (models that can edit) editing.
    need_gb: f64,
    edit_need_gb: Option<f64>,
    partial_bytes: u64,
    busy: bool,
    fit: models::Fit,
    fit_note: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    /// The system Locruss runs on ("windows", "linux"): some things exist only on one of them.
    os: &'static str,
    hardware: Hardware,
    engine_recommendation: engine::Recommendation,
    engines: Vec<EngineView>,
    /// Creating images (phase 3): its own engine and models.
    image_engine_recommendation: engine::Recommendation,
    image_engines: Vec<EngineView>,
    image_models: Vec<ImageModelView>,
    recommended_image: Option<String>,
    /// After an image was made in this session: "on" when Windows blocked the image engine from the
    /// network, otherwise why it ran without that block.
    image_sandbox: Option<String>,
    /// The same for the chat engine, after it was started in this session.
    chat_sandbox: Option<String>,
    /// Dictation (speech to text).
    speech: SpeechView,
    /// The best model for editing images (only some image models can).
    recommended_editing: Option<String>,
    /// The model edits are made with now (see `images::editing_model`); None = none can edit yet.
    editing_model: Option<String>,
    models: Vec<ModelView>,
    recommended_model: Option<String>,
    /// Model roles: the best model for coding chats and for reading images on this PC.
    recommended_coding: Option<String>,
    /// The model that answers coding chats: the one chosen in Setup, else the best coding model installed.
    coding_answerer: Option<String>,
    recommended_vision: Option<String>,
    settings: Settings,
    status: server::Status,
}

#[tauri::command]
fn overview(state: State<AppState>) -> Res<Overview> {
    let paths = state.paths()?;
    let settings = state.settings();
    let hw = &state.hardware;
    let rec = engine::recommend(hw);
    let build = fit_build(&state);

    let engine_views = |kind: engine::Kind| -> Vec<EngineView> {
        engine::BUILDS
            .iter()
            .filter(|b| b.kind == kind && b.here())
            .map(|b| EngineView {
                build: b.clone(),
                installed: engine::installed(&paths, b.id),
                busy: state.is_running(&format!("engine:{}", b.id)),
            })
            .collect()
    };
    let engines = engine_views(engine::Kind::Chat);
    let image_build = image_fit_build(&state);
    let image_models = images::catalog()
        .into_iter()
        .map(|m| {
            let need_gb = m.need_for(hw, image_build);
            let (fit, fit_note) = images::fit_for(&m, hw, image_build);
            ImageModelView {
                need_gb,
                edit_need_gb: m.edits.then(|| m.for_editing().need_for(hw, image_build)),
                installed: images::is_installed(&paths, &m),
                download_gb: m.download_gb(),
                partial_bytes: images::partial_bytes(&paths, &m),
                busy: state.is_running(&format!("image-model:{}", m.id)),
                fit,
                fit_note,
                model: m,
            }
        })
        .collect();
    let models = models::all(&paths)
        .into_iter()
        .map(|m| {
            let (fit, fit_note) = models::fit(m.need_gb, hw, build, m.moe);
            ModelView {
                installed: models::is_installed(&paths, &m.id),
                vision: models::has_vision(&paths, &m),
                partial_bytes: models::partial_bytes(&paths, &m.id),
                busy: state.is_running(&format!("model:{}", m.id)),
                fit,
                fit_note,
                model: m,
            }
        })
        .collect();
    Ok(Overview {
        os: std::env::consts::OS,
        hardware: hw.clone(),
        recommended_model: models::recommend(models::Role::Chat, hw, build),
        recommended_coding: models::recommend(models::Role::Coding, hw, build),
        coding_answerer: coding_answerer(&paths, &settings, hw, build),
        recommended_vision: models::recommend(models::Role::Vision, hw, build),
        engine_recommendation: rec,
        engines,
        image_engine_recommendation: engine::recommend_image(hw),
        image_engines: engine_views(engine::Kind::Image),
        image_models,
        recommended_image: images::recommend(hw, image_build),
        image_sandbox: images::last_sandbox().map(|s| match s {
            Ok(()) => "on".to_string(),
            Err(why) => why,
        }),
        chat_sandbox: state.server.last_sandbox().map(|s| match s {
            Ok(()) => "on".to_string(),
            Err(why) => why,
        }),
        speech: speech_view(&state, &paths),
        recommended_editing: images::recommend_editing(hw, image_build),
        editing_model: images::editing_model(&paths, settings.edit_model.as_deref(), settings.image_model.as_deref()).map(|m| m.id),
        models,
        settings,
        status: state.server.status(),
    })
}

/// The image engine build used to judge whether image models fit.
fn image_fit_build(state: &AppState) -> Option<&'static engine::Build> {
    let rec = engine::recommend_image(&state.hardware).build;
    engine::find(state.settings().image_engine.as_deref().unwrap_or(&rec))
}

/// The engine build used to judge whether models fit: the one in use, or the recommended one
/// before any is installed.
/// The model for coding chats: the one chosen in Setup when it is installed, otherwise the best
/// coding model that is installed. None when no coding model is installed.
fn coding_answerer(paths: &paths::Paths, s: &Settings, hw: &Hardware, build: Option<&engine::Build>) -> Option<String> {
    s.coding_model.clone().filter(|m| models::is_installed(paths, m)).or_else(|| models::best_installed(paths, models::Role::Coding, hw, build))
}

const PROJECT_NEEDS_CODER: &str = "A project folder needs a coding model: general models guess too much about code they have not \
                                   read. Download one in Setup (the model marked for Coding), then add the folder.";

fn fit_build(state: &AppState) -> Option<&'static engine::Build> {
    let rec = engine::recommend(&state.hardware).build;
    engine::find(state.settings().engine.as_deref().unwrap_or(&rec))
}

// ------------------------------------------------------------------ custom models

/// Lists the GGUF files of a Hugging Face model link, with size and fit for this PC.
#[tauri::command]
async fn hf_lookup(state: State<'_, AppState>, link: String) -> Res<hf::Lookup> {
    let paths = state.paths()?;
    hf::lookup(&state.http, &link, &paths, &state.hardware, fit_build(&state)).await.map_err(err)
}

/// Adds one file of a Hugging Face model to the model list (the UI then downloads it).
/// The file details are fetched again here rather than trusted from the UI.
#[tauri::command]
async fn add_custom_model(state: State<'_, AppState>, repo: String, path: String) -> Res<String> {
    let paths = state.paths()?;
    let found = hf::lookup(&state.http, &repo, &paths, &state.hardware, fit_build(&state)).await.map_err(err)?;
    let file = found.files.iter().find(|f| f.path == path).ok_or("That file is no longer in the repository.")?;
    let model = hf::to_model(&found.repo, found.revision.as_deref(), found.license.as_deref(), file, found.mmproj.clone());
    // Never "added" yet invisible: a model whose ID the list would not accept is refused here.
    if !models::valid_id(&model.id) {
        return Err("This model's name is too long for Locruss to add.".into());
    }
    models::save_custom(&paths, &model).map_err(err)?;
    Ok(model.id)
}

/// Adds a text model from a `.gguf` file that is already on this PC (downloaded elsewhere, or used
/// with another program). The file is chosen in a dialog shown by Locruss, never named by the page,
/// and is copied into the data folder, where it is treated like a downloaded model; the original is
/// not changed. A model split into several files is joined into one. Nothing goes online.
/// Returns the new model's ID, or nothing if the dialog was closed.
#[tauri::command]
async fn import_model(app: AppHandle, state: State<'_, AppState>) -> Res<Option<String>> {
    not_in_preview()?;
    let paths = state.paths()?;
    let chosen = app.dialog().file().add_filter("Models in GGUF format", &["gguf"]).blocking_pick_file().and_then(|p| p.into_path().ok());
    let Some(src) = chosen else { return Ok(None) };
    let pick = import::picked(&src).map_err(err)?;
    if pick.parts.iter().any(|p| p.starts_with(paths.models())) {
        return Err("That file is already in Locruss's own models folder.".into());
    }
    if models::find(&paths, &pick.id).is_some() || models::is_installed(&paths, &pick.id) {
        return Err(format!("A model named “{}” is already in the list. Delete it there first to import it again.", pick.name));
    }
    // It has to be a model the chat engine can describe (this reads only the file's header).
    let first = pick.parts[0].clone();
    let info = tokio::task::spawn_blocking(move || gguf::read(&first))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("That file is not a text model Locruss can load: {e:#}"))?;

    let task = "import".to_string();
    let cancel = state.begin_task(&task)?;
    let part = paths.models().join(format!("{}.gguf.part", pick.id));
    let dest = models::file_path(&paths, &pick.id);
    let result: anyhow::Result<String> = async {
        std::fs::create_dir_all(paths.models())?;
        let _ = std::fs::remove_file(&part);
        if pick.parts.len() > 1 {
            // The parts are read where they are (and left alone); only the joined model is written.
            if let Some(free) = download::free_space(&paths.models()) {
                let needed = pick.bytes.saturating_add(1 << 30);
                if free < needed {
                    anyhow::bail!(
                        "Not enough free disk space to import this model: about {:.1} GB is needed and {:.1} GB is free.",
                        needed as f64 / (1u64 << 30) as f64,
                        free as f64 / (1u64 << 30) as f64
                    );
                }
            }
            import::join(&app, pick.parts.clone(), &part, pick.bytes, false, &task, cancel.clone()).await?;
        } else {
            let (a, from, to, t, c) = (app.clone(), pick.parts[0].clone(), part.clone(), task.clone(), cancel.clone());
            tokio::task::spawn_blocking(move || import::copy(&a, &from, &to, &t, &c)).await??;
        }
        // The copy must still be a model (this also catches parts that joined into nonsense).
        let check = part.clone();
        tokio::task::spawn_blocking(move || gguf::read(&check)).await??;
        // Its fingerprint is kept, so "Verify" can later tell whether the copy was damaged.
        let sha = download::hash_file(&app, &part, &task, "Verifying", cancel.clone()).await?;
        std::fs::rename(&part, &dest)?;
        Ok(sha)
    }
    .await;
    state.end_task(&task);
    download::emit_end(&app, &task, result.as_ref().err().map(|e| format!("{e:#}")));
    let sha = match result {
        Ok(sha) => sha,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(err(e));
        }
    };
    let gb = std::fs::metadata(&dest).map_or(pick.bytes, |m| m.len()) as f64 / 1_073_741_824.0;
    let round = |x: f64| (x * 10.0).round() / 10.0;
    let model = models::CatalogModel {
        id: pick.id.clone(),
        name: pick.name.clone(),
        repo: String::new(),
        quant: Some(hf::quant_of(&format!("{}.gguf", pick.name))),
        download_gb: round(gb),
        need_gb: round(gb + hf::OVERHEAD_GB),
        gpu_score: 0, // never recommended automatically
        cpu_score: 0,
        moe: info.experts,
        vision_score: None,
        coding_score: None,
        notes: "Imported from a file on this PC".into(),
        license: "Not known: check where the file came from".into(),
        file: None,
        revision: None,
        sha256: Some(sha),
        custom: true,
        mmproj: None,
        parts: vec![],
    };
    if let Err(e) = models::save_custom(&paths, &model) {
        let _ = std::fs::remove_file(&dest);
        return Err(err(e));
    }
    Ok(Some(model.id))
}

// ------------------------------------------------------------------ engines

async fn run_engine_install(app: &AppHandle, state: &AppState, id: &str) -> Res<engine::Installed> {
    let paths = state.paths()?;
    let task = format!("engine:{id}");
    let cancel = state.begin_task(&task)?;
    let result = engine::install(app, &state.http, &paths, id, cancel).await;
    state.end_task(&task);
    download::emit_end(app, &task, result.as_ref().err().map(|e| format!("{e:#}")));
    let info = result.map_err(err)?;
    let kind = engine::find(id).map(|b| b.kind);
    let image = kind == Some(engine::Kind::Image);
    let s = state.settings();
    if image && s.image_engine.is_none() {
        state.update_settings(|s| s.image_engine = Some(id.into()))?;
    } else if kind == Some(engine::Kind::Chat) && s.engine.is_none() {
        state.update_settings(|s| s.engine = Some(id.into()))?;
    }
    Ok(info)
}

#[tauri::command]
async fn install_engine(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    run_engine_install(&app, &state, &id).await.map(|_| ())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineUpdate {
    id: String,
    installed: String,
    /// The newest version available; `None` when it could not be found out.
    latest: Option<String>,
}

/// For each installed engine: the newest version available. Asks GitHub, only when the user asks.
#[tauri::command]
async fn check_engine_updates(state: State<'_, AppState>) -> Res<Vec<EngineUpdate>> {
    let paths = state.paths()?;
    let mut out = Vec::new();
    for build in engine::BUILDS {
        let Some(info) = engine::installed(&paths, build.id) else { continue };
        let latest = engine::latest_version(&state.http, build).await.ok();
        out.push(EngineUpdate { id: build.id.into(), installed: info.version, latest });
    }
    Ok(out)
}

/// Installs the newest version of an engine over the installed one (stopping it first if it runs).
#[tauri::command]
async fn update_engine(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    not_in_preview()?;
    not_while_generating(&state)?;
    known_engine(&id)?;
    not_while_dictating(&state, &id)?;
    let paths = state.paths()?;
    if engine::installed(&paths, &id).is_none() {
        return Err("That engine is not installed.".into());
    }
    // Checked before the model is stopped, so it is not stopped for an update that can't start.
    if state.is_running(&format!("engine:{id}")) {
        return Err("This engine is already being installed.".into());
    }
    if state.is_running("import") || models::all(&paths).iter().any(|m| state.is_running(&format!("model:{}", m.id))) {
        return Err("Wait for the model download or import to finish before updating an engine.".into());
    }
    if state.server.status().engine.as_deref() == Some(id.as_str()) {
        state.server.stop(&app, &paths).await;
    }
    run_engine_install(&app, &state, &id).await.map(|_| ())
}

/// Installs the recommended build; if it does not work on this PC, tries the fallbacks.
/// Returns the id of the build that was installed.
#[tauri::command]
async fn install_recommended_engine(app: AppHandle, state: State<'_, AppState>, image: Option<bool>) -> Res<String> {
    let image = image.unwrap_or(false);
    let rec = if image { engine::recommend_image(&state.hardware) } else { engine::recommend(&state.hardware) };
    let mut errors = Vec::new();
    for id in std::iter::once(&rec.build).chain(rec.fallbacks.iter()) {
        match run_engine_install(&app, &state, id).await {
            Ok(_) => {
                if image {
                    state.update_settings(|s| s.image_engine = Some(id.clone()))?;
                } else {
                    state.update_settings(|s| s.engine = Some(id.clone()))?;
                }
                return Ok(id.clone());
            }
            Err(e) if e == "Cancelled" => return Err(e),
            Err(e) => errors.push(format!("{}: {e}", engine::find(id).map_or(id.as_str(), |b| b.label))),
        }
    }
    Err(format!("No engine build worked on this PC. {}", errors.join(" / ")))
}

/// Why an engine is not in a sandbox on a system where Locruss has none.
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) const NO_SANDBOX_HERE: &str = "Locruss has no sandbox on this system yet";

/// A Windows dialog for destructive actions. Shown by the app itself (not the web page), so even
/// a compromised page could not confirm it on the user's behalf.
/// An engine can't run in the Windows sandbox on this PC: may it run without one? Asked once, with
/// what the sandbox is and what running without it means; "yes" is remembered (Setup takes it back).
pub(crate) fn ask_without_sandbox(app: &AppHandle, why: &str) -> bool {
    let state = app.state::<AppState>();
    if state.settings.lock().unwrap().run_without_sandbox {
        return true;
    }
    #[cfg(not(windows))]
    {
        let text = format!(
            "Locruss normally runs its AI engines inside a sandbox: a closed space in which the engine can read only its own files and the model, and is kept off the network.\n\n\
             On this PC the engine could not be started inside it ({why}). On Linux the sandbox needs the package \"bubblewrap\", a system that lets ordinary programs make one, and a graphics driver that works inside it.\n\n\
             Without the sandbox the engine runs with your own rights. Locruss still gives it no way to go online, keeps it on this PC, and passes it none of the keys and tokens other programs keep in your environment. But a model file made to attack the engine could then read your files or use the network. Only continue with models you trust, such as the ones in Locruss's own list.\n\n\
             Your answer is remembered. You can take it back in Setup → AI engines."
        );
        let ok = native_confirm(app, "Run the AI engine without a sandbox?", &text, "Run without a sandbox");
        if ok {
            let _ = state.update_settings(|s| s.run_without_sandbox = true);
        }
        return ok;
    }
    #[cfg(windows)]
    {
    let text = format!(
        "Locruss normally runs its AI engines inside a Windows sandbox: a closed space in which the engine can read only its own files and the model, and Windows keeps it off the network.\n\n\
         On this PC the engine could not be started inside it ({why}). The usual cause is a graphics driver that does not work inside the sandbox; updating the driver can fix it.\n\n\
         Without the sandbox the engine runs with your own Windows rights. Locruss still gives it no way to go online and keeps it on this PC, but a model file made to attack the engine could then read your files or use the network. Only continue with models you trust, such as the ones in Locruss's own list.\n\n\
         Your answer is remembered. You can take it back in Setup → AI engines."
    );
    let ok = native_confirm(app, "Run without the Windows sandbox?", &text, "Run without the sandbox");
    if ok {
        let _ = state.update_settings(|s| s.run_without_sandbox = true);
    }
    ok
    }
}

/// Setup → "Ask me again": takes back the permission to run engines without the sandbox.
#[tauri::command]
fn ask_sandbox_again(state: State<AppState>) -> Res<()> {
    state.update_settings(|s| s.run_without_sandbox = false)
}

/// The user's answer to a web search shown for approval (see `chats::may_search`).
#[tauri::command]
fn answer_search(id: String, allow: bool, always: bool) {
    chats::answer_search(&id, allow, always);
}

/// The changes to project files kept with a chat (for their cards).
#[tauri::command]
fn chat_changes(state: State<AppState>, id: String) -> Res<Vec<changes::Change>> {
    changes::all(&state.paths()?, &id).map_err(err)
}

/// Takes back a change that was applied to a file of the chat's project folder.
#[tauri::command]
fn undo_change(state: State<AppState>, chat_id: String, change_id: String) -> Res<changes::Change> {
    not_in_preview()?;
    // Not while an answer is being written (it may be changing the same files).
    state.begin_task(GENERATING).map_err(|e| busy_or(e, "Wait for the answer to finish first."))?;
    let _held = Held(&state, GENERATING.into());
    let paths = state.paths()?;
    let chat = chats::load(&paths, &chat_id).map_err(err)?;
    let root = chats::project_root(&paths, &chat).map_err(err)?.ok_or("This chat has no project folder any more, so the change can't be undone here.")?;
    changes::undo(&paths, &chat_id, &root, &change_id).map_err(err)
}

/// Whether file changes are applied without asking in this chat (until Locruss is closed).
#[tauri::command]
fn auto_changes(chat_id: String) -> bool {
    chats::auto_changes(&chat_id)
}

#[tauri::command]
fn set_auto_changes(chat_id: String, on: bool) {
    chats::set_auto_changes(&chat_id, on);
}

fn native_confirm(app: &AppHandle, title: &str, text: &str, ok: &str) -> bool {
    use tauri_plugin_dialog::{MessageDialogButtons, MessageDialogKind};
    let mut dialog = app.dialog().message(text).title(title);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window); // in front of Locruss, not hidden behind it
    }
    dialog
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(ok.to_string(), "Cancel".to_string()))
        .blocking_show()
}

/// The first-run preview may be pointed at the real data folder: it must never delete or change it.
fn not_in_preview() -> Res<()> {
    if paths::is_preview() { Err("Not available in the first-run preview (it never changes your real data).".into()) } else { Ok(()) }
}

/// IDs come from the UI: only accept known ones, so an ID can never be used as a path
/// (e.g. "....Documents") to read, run or delete files elsewhere.
fn known_engine(id: &str) -> Res<()> {
    engine::find(id).filter(|b| b.here()).map(|_| ()).ok_or_else(|| "Unknown AI engine.".into())
}

fn known_model(paths: &Paths, id: &str) -> Res<()> {
    if models::valid_id(id) && models::find(paths, id).is_some() { Ok(()) } else { Err("Unknown model.".into()) }
}

#[tauri::command]
async fn remove_engine(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    not_in_preview()?;
    not_while_generating(&state)?;
    let paths = state.paths()?;
    known_engine(&id)?;
    not_while_dictating(&state, &id)?;
    // Not while it is being installed, or while a model is being downloaded or added (split
    // models are joined with a tool from the engine's folder).
    if state.is_running(&format!("engine:{id}")) || state.is_running("import") || state.tasks.lock().unwrap().keys().any(|t| t.starts_with("model:")) {
        return Err("Wait for the running downloads to finish (or cancel them) first.".into());
    }
    if state.server.status().engine.as_deref() == Some(id.as_str()) {
        state.server.stop(&app, &paths).await;
    }
    engine::remove(&paths, &id).map_err(err)?;
    state.update_settings(|s| {
        for e in [&mut s.engine, &mut s.image_engine] {
            if e.as_deref() == Some(id.as_str()) {
                *e = None;
            }
        }
    })?;
    Ok(())
}

#[tauri::command]
async fn select_engine(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    let paths = state.paths()?;
    known_engine(&id)?;
    engine::installed(&paths, &id).ok_or("That engine is not installed.")?;
    match engine::find(&id).map(|b| b.kind) {
        Some(engine::Kind::Image) => return state.update_settings(|s| s.image_engine = Some(id)),
        Some(engine::Kind::Speech) => return Ok(()), // the only one of its kind: nothing to choose
        _ => {}
    }
    state.update_settings(|s| s.engine = Some(id))?;
    restart_if_running(&app, &state).await
}

// ------------------------------------------------------------------ creating images

fn known_image_model(id: &str) -> Res<images::ImageModel> {
    images::find(id).ok_or_else(|| "Unknown image model.".into())
}

// ------------------------------------------------------------------ dictation

/// Setup → Speech engine: downloads the engine (if it isn't there) and this speech model.
#[tauri::command]
async fn speech_setup(app: AppHandle, state: State<'_, AppState>, model: String) -> Res<()> {
    not_in_preview()?;
    let m = speech::find(&model).ok_or("Unknown speech model.")?;
    let paths = state.paths()?;
    if engine::installed(&paths, speech::ENGINE).is_none() {
        run_engine_install(&app, &state, speech::ENGINE).await?;
    }
    if !speech::is_downloaded(&paths, m) {
        let task = speech::task(m);
        let cancel = state.begin_task(&task)?;
        let result = speech::download(&app, &state.http, &paths, m, cancel).await;
        state.end_task(&task);
        download::emit_end(&app, &task, result.as_ref().err().map(|e| format!("{e:#}")));
        result.map_err(err)?;
    }
    state.update_settings(|s| s.speech_model = Some(model))
}

/// The language spoken ("auto" lets the model work it out) and which downloaded model is used.
#[tauri::command]
fn set_speech(state: State<AppState>, language: String, model: Option<String>) -> Res<()> {
    if !speech::valid_language(&language) {
        return Err("Unknown language.".into());
    }
    if let Some(id) = &model {
        let m = speech::find(id).ok_or("Unknown speech model.")?;
        if !speech::is_downloaded(&state.paths()?, m) {
            return Err("That speech model is not downloaded.".into());
        }
    }
    state.update_settings(|s| {
        s.speech_language = language;
        if model.is_some() {
            s.speech_model = model;
        }
    })
}

/// Removes dictation: the speech models and the speech engine.
#[tauri::command]
fn speech_remove(state: State<AppState>) -> Res<()> {
    not_in_preview()?;
    if state.is_running(SPEAKING) || state.is_running(&format!("engine:{}", speech::ENGINE)) || speech::MODELS.iter().any(|m| state.is_running(&speech::task(m))) {
        return Err("Dictation is in use: wait until it has finished.".into());
    }
    let paths = state.paths()?;
    speech::delete_models(&paths).map_err(err)?;
    if engine::installed(&paths, speech::ENGINE).is_some() {
        engine::remove(&paths, speech::ENGINE).map_err(err)?;
    }
    state.update_settings(|s| s.speech_model = None)
}

/// Setup → Speech engine → "Forget microphone permission": the window forgets that this page was
/// allowed (or refused) the microphone, so the next click on 🎤 asks again.
#[tauri::command]
async fn forget_microphone(window: tauri::WebviewWindow) -> Res<()> {
    #[cfg(windows)]
    {
        let origin = window.url().map_err(|e| e.to_string())?.origin().ascii_serialization();
        let (tx, rx) = std::sync::mpsc::channel();
        window
            .with_webview(move |w| {
                let done = tx.clone();
                if let Err(e) = unsafe { forget_microphone_for(&w.controller(), &origin, done) } {
                    let _ = tx.send(Err(e.to_string()));
                }
            })
            .map_err(|e| e.to_string())?;
        return tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_secs(5)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|_| "The window did not answer.".to_string())?;
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Err("Only available on Windows for now.".into())
    }
}

#[cfg(windows)]
unsafe fn forget_microphone_for(
    controller: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
    origin: &str,
    done: std::sync::mpsc::Sender<Res<()>>,
) -> windows_core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Profile4, ICoreWebView2_13, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
    };
    use windows_core::Interface;
    let profile: ICoreWebView2Profile4 = controller.CoreWebView2()?.cast::<ICoreWebView2_13>()?.Profile()?.cast()?;
    profile.SetPermissionState(
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        &windows_core::HSTRING::from(origin),
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        &webview2_com::SetPermissionStateCompletedHandler::create(Box::new(move |result| {
            let _ = done.send(result.map_err(|e| e.to_string()));
            Ok(())
        })),
    )
}

/// The speech engine is not updated or removed while it is turning a recording into text.
fn not_while_dictating(state: &AppState, engine: &str) -> Res<()> {
    if engine == speech::ENGINE && state.is_running(SPEAKING) {
        return Err("Wait until the recording has been turned into text.".into());
    }
    Ok(())
}

/// Task held while a recording is turned into text: one at a time.
const SPEAKING: &str = "speech";

/// Turns a recording from the microphone into text. `audio` is base64 of plain sound samples
/// (16 kHz, one channel, 16 bit, little-endian), which is all the window ever hands over: the engine
/// reads a sound file Locruss wrote itself. Nothing is kept: only the text is returned.
#[tauri::command]
async fn transcribe(state: State<'_, AppState>, audio: String) -> Res<String> {
    use base64::Engine as _;
    not_in_preview()?;
    // (4 base64 characters for every 3 bytes; 2 bytes a sample.)
    if audio.len() > speech::RATE * speech::MAX_SECONDS * 2 / 3 * 4 + 8 {
        return Err(format!("The recording is longer than {} minutes.", speech::MAX_SECONDS / 60));
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(audio.trim()).map_err(|_| "The recording could not be read.")?;
    let pcm: Vec<i16> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let paths = state.paths()?;
    let view = speech_view(&state, &paths);
    let engine = engine::installed(&paths, speech::ENGINE).ok_or("Dictation is not set up yet (Setup → AI engines → Speech engine).")?;
    let m = view.model.as_deref().and_then(speech::find).ok_or("Dictation is not set up yet (Setup → AI engines → Speech engine).")?;
    if view.busy {
        return Err("Dictation is being set up: wait until the download has finished.".into());
    }
    let cancel = state.begin_task(SPEAKING).map_err(|e| busy_or(e, "Still working on the last recording."))?;
    let language = view.language;
    let result = tauri::async_runtime::spawn_blocking(move || speech::transcribe(&paths, &engine, m, &pcm, &language, &cancel)).await;
    state.end_task(SPEAKING);
    result.map_err(|e| e.to_string())?.map_err(err)
}

#[tauri::command]
async fn download_image_model(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    let paths = state.paths()?;
    let m = known_image_model(&id)?;
    let task = format!("image-model:{id}");
    let cancel = state.begin_task(&task)?;
    let result = images::download(&app, &state.http, &paths, &m, cancel).await;
    state.end_task(&task);
    download::emit_end(&app, &task, result.as_ref().err().map(|e| format!("{e:#}")));
    result.map_err(err)?;
    if state.settings().image_model.is_none() {
        state.update_settings(|s| s.image_model = Some(id))?;
    }
    Ok(())
}

#[tauri::command]
fn delete_image_model(state: State<AppState>, id: String) -> Res<()> {
    not_in_preview()?;
    not_while_generating(&state)?;
    let paths = state.paths()?;
    known_image_model(&id)?;
    if state.is_running(&format!("image-model:{id}")) {
        return Err("It is still downloading: cancel the download first.".into());
    }
    images::delete(&paths, &id).map_err(err)?;
    // If it was the model for creating images, another downloaded one takes over (the best one this PC
    // runs), so 🎨 Image keeps working without a visit to Setup.
    let other = images::best_installed(&paths, &state.hardware, image_fit_build(&state));
    state.update_settings(|s| {
        if s.image_model.as_deref() == Some(id.as_str()) {
            s.image_model = other.clone();
        }
        if s.edit_model.as_deref() == Some(id.as_str()) {
            s.edit_model = None;
        }
    })?;
    Ok(())
}

/// A short file name for a created image, from its description.
fn image_file_name(prompt: &str) -> String {
    let words: String = prompt.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let name: String = words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    let name = name.trim();
    // Names Windows reserves for devices (CON, NUL, COM1…) can't be file names.
    let reserved = matches!(name.to_ascii_uppercase().as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || regex::Regex::new(r"(?i)^(COM|LPT)[0-9¹²³]$").is_ok_and(|r| r.is_match(name));
    format!("{}.png", if name.is_empty() || reserved { "image" } else { name })
}

/// Creates an image from a description with the image model (Setup → "Creating images"), or changes
/// an image (`source`: an image attached to this message; `edit_image`: an image already in this chat)
/// with the model for editing images. Everything stays on this PC: the image engine is a local program
/// that opens no network port and is only given files Locruss chose (model files, the description, and
/// for an edit a copy of a picture Locruss stored). Where the graphics driver allows, it runs in the same
/// kind of Windows sandbox as the attachment reader (see `images::generate`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn create_image(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_id: Option<String>,
    prompt: String,
    shape: String,
    source: Option<String>,
    edit_image: Option<String>,
    // Other attached pictures to take things from (the first picture is the one that changes).
    more: Vec<String>,
    // The part of the first picture that may change, when the user painted one.
    painted: Option<images::Painted>,
    on_event: Channel<chats::ChatEvent>,
) -> Res<String> {
    if chat_id.is_none() {
        // A folder chosen for a new chat belongs to a first message, not to an image.
        *state.pending_project.lock().unwrap() = None;
    }
    let paths = state.paths()?;
    let prompt = prompt.trim().to_string();
    let editing = source.is_some() || edit_image.is_some();
    if prompt.is_empty() {
        return Err(if editing { "Describe the change to make." } else { "Describe the image to create." }.into());
    }
    if prompt.chars().count() > 2000 {
        return Err("The description is too long (at most 2000 characters).".into());
    }
    if source.is_some() && edit_image.is_some() {
        return Err("Edit one image at a time.".into());
    }
    if (!more.is_empty() || painted.is_some()) && !editing {
        return Err("Attach the picture to change first.".into());
    }
    if 1 + more.len() > images::MAX_PICTURES || more.iter().any(|id| Some(id) == source.as_ref()) {
        return Err(format!("At most {} pictures can be used in one edit.", images::MAX_PICTURES));
    }
    let s = state.settings();
    let engine_id = s.image_engine.clone().filter(|id| engine::find(id).is_some_and(|b| b.kind == engine::Kind::Image));
    let engine = engine_id
        .as_deref()
        .and_then(|id| engine::installed(&paths, id))
        .ok_or("Install the image engine first: Setup → \"AI engines\".")?;
    let installed = |id: Option<&str>| id.and_then(images::find).filter(|m| images::is_installed(&paths, m));
    let model = if editing {
        images::editing_model(&paths, s.edit_model.as_deref(), s.image_model.as_deref()).ok_or_else(|| {
            match installed(s.image_model.as_deref()) {
                Some(m) => format!(
                    "{} can only create images, not edit them. Download an image model that can edit in Setup → \"Models\" \
                     (filter \"Editing images\").",
                    m.name
                ),
                None => "Download an image model that can edit first: Setup → \"Models\" (filter \"Editing images\").".into(),
            }
        })?
        .for_editing()
    } else {
        installed(s.image_model.as_deref()).ok_or("Download an image model first: Setup → \"Models\".")?
    };
    if !paths::inside_user_profile(&paths.root) {
        paths::require_tree_owned_by_me(&engine.bin_dir)
            .map_err(|e| format!("Locruss won't run the image engine: {e:#}. Remove it in Setup and install it again."))?;
        paths::require_tree_owned_by_me(&paths.models().join("images").join(&model.id))
            .map_err(|e| format!("Locruss won't load this image model: {e:#}. Delete it in Setup and download it again."))?;
    }
    engine::check_unchanged(&paths, &engine)
        .map_err(|e| format!("Locruss won't run this engine: {e:#}. Remove the engine in Setup and install it again."))?;
    // The picture to change must be an image: one attached now, or one already in this chat.
    let attached: Vec<String> = source.iter().chain(&more).cloned().collect();
    if !attached.is_empty() {
        let list = attach::pending(&paths, &attached).map_err(err)?;
        if !list.iter().all(|a| a.kind == "image") {
            return Err("Only images can be edited: attach a picture.".into());
        }
    }
    let old_image = match &edit_image {
        Some(id) => {
            let chat = chats::load(&paths, chat_id.as_deref().ok_or("Image not found.")?).map_err(err)?;
            let a = chat.messages.iter().flat_map(|m| &m.attachments).find(|a| &a.id == id && a.kind == "image");
            Some(a.cloned().ok_or("Image not found.")?)
        }
        None => None,
    };
    let build = engine_id.as_deref().and_then(engine::find);

    let cancel = state.begin_task(GENERATING).map_err(|e| busy_or(e, BUSY))?;
    *state.generation.lock().unwrap() = Some(cancel.clone());
    let progress = |text: String, fraction: Option<f64>| {
        let _ = on_event.send(chats::ChatEvent::Progress { text, fraction });
    };
    let result = async {
        // The chat model stays loaded when both fit (no wait to load it again for the next message);
        // otherwise it is unloaded to free memory.
        let status = state.server.status();
        let mut plan = None;
        if status.phase != Phase::Stopped {
            let chat_gb = loaded_model_need_gb(&paths, &status).await;
            if status.phase == Phase::Ready && chat_gb.is_some_and(|gb| images::fits_beside(&model, &state.hardware, build, gb)) {
                // Only if the image can still be made at full size (never smaller just to keep the chat model).
                plan = images::plan(&model, &state.hardware, build, hardware::available_ram_gb(), &shape)
                    .ok()
                    .filter(|p| p.side == model.side[0]);
            }
            if plan.is_none() {
                progress("Unloading the chat model to free memory…".into(), None);
                state.server.stop(&app, &paths).await;
                tokio::time::sleep(std::time::Duration::from_millis(800)).await; // let Windows take the memory back
            }
        }
        // Memory safeguard, like for chat models: only start if it fits the memory free right now.
        let mut plan = match plan {
            Some(p) => p,
            None => images::plan(&model, &state.hardware, build, hardware::available_ram_gb(), &shape).map_err(err)?,
        };
        let chat = match &chat_id {
            Some(id) => chats::load(&paths, id).map_err(err)?,
            None => chats::new_chat(),
        };
        let (chat_key, new_chat) = (chat.id.clone(), chat_id.is_none());
        // The picture to change is stored in the chat (an attached one moves there now).
        // (The one to change first: an attached one, or one already in this chat.)
        let mut pictures: Vec<attach::Attachment> = old_image.into_iter().collect();
        pictures.extend(attach::commit(&paths, &chat.id, &attached).map_err(err)?);
        let mut chat = match chats::add_image_request(&paths, chat, &prompt, pictures.clone()) {
            Ok(c) => c,
            Err(e) => {
                // Not saved: give the attached pictures back (ready to send again), and leave no empty new chat.
                for id in &attached {
                    let _ = attach::uncommit(&paths, &chat_key, id);
                }
                if new_chat && !attached.is_empty() {
                    let _ = chats::delete(&paths, &chat_key);
                }
                return Err(err(e));
            }
        };
        let _ = on_event.send(chats::ChatEvent::Started { chat_id: chat.id.clone(), title: chat.title.clone() });
        // Only one image is made at a time: anything left by one that was cut short (Locruss closed or
        // killed meanwhile) goes now, not only at the next start.
        images::clear_image_work(&paths);
        let work = paths.folder("images").join(format!("work-{}", attach::new_id().map_err(err)?));
        let started = std::time::Instant::now();
        let made = async {
            std::fs::create_dir_all(&work)?;
            let mut references = Vec::new();
            for (n, a) in pictures.iter().enumerate() {
                let copy = work.join(if n == 0 { "source.png".to_string() } else { format!("source-{}.png", n + 1) });
                attach::copy_image_for_engine(&paths, &chat.id, a, &copy)?;
                if n == 0 {
                    // The new image keeps the shape of the picture being changed.
                    plan.size = images::size_like(plan.side, images::png_size(&copy)?);
                }
                references.push(copy);
            }
            let mask = match &painted {
                Some(p) => {
                    let file = work.join("mask.png");
                    p.write_mask(plan.size, &file)?;
                    Some(file)
                }
                None => None,
            };
            let png = images::generate(&paths, &engine, &model, &prompt, &plan, &work, &references, mask.as_deref(), |p| match p {
                images::Progress::Loading => progress(format!("Loading {}…", model.name), None),
                images::Progress::Step(n, total) => progress(
                    format!("{} the image… step {n} of {total}", if editing { "Editing" } else { "Creating" }),
                    Some(n as f64 / total.max(1) as f64),
                ),
                images::Progress::Finishing => progress("Finishing the image…".into(), Some(1.0)),
            }, |why| ask_without_sandbox(&app, why), cancel.clone())
            .await?;
            let named = work.join(image_file_name(&prompt));
            std::fs::rename(&png, &named)?;
            // Stored like an attached image (checked and re-encoded by the isolated file reader).
            let added = attach::add_file(&paths, &named).await?;
            let mut stored = attach::commit(&paths, &chat.id, std::slice::from_ref(&added.attachment.id))?;
            let image = stored.pop().ok_or_else(|| anyhow::anyhow!("the image was not stored"))?;
            let mut text = format!(
                "{} with {} · {}×{} · {} s",
                if editing { "Edited" } else { "Created" },
                model.name, plan.size.0, plan.size.1, started.elapsed().as_secs()
            );
            if let Some(n) = &plan.note {
                text.push_str(&format!(" ({n})"));
            }
            chats::add_created_image(&paths, &mut chat, text, &model.id, image)
        }
        .await;
        let _ = std::fs::remove_dir_all(&work);
        if let Err(e) = made {
            let what = if editing { "edit" } else { "create" };
            let message = if e.is::<download::Cancelled>() { "Stopped.".to_string() } else { format!("Couldn't {what} the image: {e:#}") };
            // Answer the request anyway, so the chat keeps taking turns (some chat models refuse two user
            // messages in a row).
            let _ = chats::add_image_failure(&paths, &mut chat, &message);
            return Err(message);
        }
        let _ = on_event.send(chats::ChatEvent::Done { chat_id: chat.id.clone() });
        Ok::<String, String>(chat.id)
    }
    .await;
    *state.generation.lock().unwrap() = None;
    state.end_task(GENERATING);
    if let Err(e) = &result {
        let _ = on_event.send(chats::ChatEvent::Error { message: e.clone() });
    }
    result
}

/// Memory the loaded chat model takes (GB, estimated like when it was started).
async fn loaded_model_need_gb(paths: &paths::Paths, status: &server::Status) -> Option<f64> {
    let id = status.model.clone()?;
    let model_path = models::file_path(paths, &id);
    let mmproj = status
        .vision
        .then(|| models::find(paths, &id))
        .flatten()
        .and_then(|m| std::fs::metadata(models::mmproj_path(paths, &m.id)).ok())
        .map_or(0, |m| m.len());
    let mut info = tokio::task::spawn_blocking(move || gguf::read(&model_path)).await.ok()?.ok()?;
    info.file_bytes = info.file_bytes.saturating_add(mmproj);
    Some(context::need_gb(&info, status.ctx_size))
}

/// A created image, full size (as a data: URL), to show in the chat.
#[tauri::command]
fn created_image(state: State<AppState>, chat_id: String, id: String) -> Res<String> {
    let paths = state.paths()?;
    let chat = chats::load(&paths, &chat_id).map_err(err)?;
    let a = chat
        .messages
        .iter()
        .filter(|m| m.role == "assistant")
        .flat_map(|m| &m.attachments)
        .find(|a| a.id == id && a.kind == "image")
        .ok_or("Image not found.")?;
    attach::image_data_url(&paths, &chat_id, a).map_err(err)
}

// ------------------------------------------------------------------ models

#[tauri::command]
async fn download_model(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    let paths = state.paths()?;
    known_model(&paths, &id)?;
    let task = format!("model:{id}");
    let cancel = state.begin_task(&task)?;
    let result = models::download(&app, &state.http, &paths, &id, cancel).await;
    state.end_task(&task);
    download::emit_end(&app, &task, result.as_ref().err().map(|e| format!("{e:#}")));
    result.map_err(err)?;
    if state.settings().model.is_none() {
        state.update_settings(|s| s.model = Some(id))?;
    }
    Ok(())
}

/// Checks a downloaded model against the fingerprint (SHA-256) recorded when it was added, to find
/// files damaged on disk or changed since. Returns false when the file does not match (it is then
/// deleted, so it is never loaded).
#[tauri::command]
async fn verify_model(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<bool> {
    let paths = state.paths()?;
    known_model(&paths, &id)?;
    let m = models::find(&paths, &id).ok_or("Unknown model.")?;
    if !models::is_installed(&paths, &id) {
        return Err("This model is not downloaded.".into());
    }
    if m.sha256.is_none() {
        return Err("No fingerprint was recorded for this model when it was added, so it can't be checked.".into());
    }
    let task = format!("model:{id}");
    let cancel = state.begin_task(&task)?;
    let mut bad = Vec::new();
    let mut failure = None;
    for (path, expected) in models::pinned_files(&paths, &m) {
        let Some(expected) = expected else { continue };
        match download::hash_file(&app, &path, &task, "Checking the file", cancel.clone()).await {
            Ok(actual) if actual.eq_ignore_ascii_case(expected.trim()) => {}
            Ok(_) => bad.push(path),
            Err(e) => {
                failure = Some(format!("{e:#}"));
                break;
            }
        }
    }
    state.end_task(&task);
    download::emit_end(&app, &task, failure.clone());
    if let Some(e) = failure {
        return Err(e);
    }
    if bad.is_empty() {
        return Ok(true);
    }
    // Damaged or altered: never load it again. Only the file(s) go; the model stays in the list.
    if state.server.status().model.as_deref() == Some(id.as_str()) {
        state.server.stop(&app, &paths).await;
    }
    for path in bad {
        std::fs::remove_file(path).map_err(|_| {
            "The file did not match its fingerprint but could not be deleted (is the AI using it? Press Stop and verify again)."
        })?;
    }
    Ok(false)
}

#[tauri::command]
fn cancel_task(state: State<AppState>, task: String) {
    if let Some(flag) = state.tasks.lock().unwrap().get(&task) {
        flag.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn delete_model(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    not_while_generating(&state)?;
    not_in_preview()?;
    let paths = state.paths()?;
    known_model(&paths, &id)?;
    if state.is_running(&format!("model:{id}")) {
        return Err("This model is still downloading: cancel the download first.".into());
    }
    if state.server.status().model.as_deref() == Some(id.as_str()) {
        state.server.stop(&app, &paths).await;
    }
    models::delete(&paths, &id).map_err(err)?;
    state.update_settings(|s| {
        for role in [&mut s.model, &mut s.coding_model, &mut s.vision_model] {
            if role.as_deref() == Some(id.as_str()) {
                *role = None;
            }
        }
    })?;
    Ok(())
}

/// Model roles: chooses the model for coding chats or for chats with images (`None` = the chat model).
#[tauri::command]
fn set_role_model(state: State<AppState>, role: String, id: Option<String>) -> Res<()> {
    let paths = state.paths()?;
    if let Some(id) = id.as_ref().filter(|_| role != "image" && role != "editing") {
        known_model(&paths, id)?;
        if !models::is_installed(&paths, id) {
            return Err("That model is not downloaded yet.".into());
        }
        if role == "vision" && !models::find(&paths, id).is_some_and(|m| models::has_vision(&paths, &m)) {
            return Err("That model can't see images (or its image support isn't downloaded).".into());
        }
    }
    if role == "image" {
        let id = id.ok_or("Choose an image model.")?;
        let m = known_image_model(&id)?;
        if !images::is_installed(&paths, &m) {
            return Err("That image model is not downloaded yet.".into());
        }
        return state.update_settings(|s| s.image_model = Some(id));
    }
    if role == "editing" {
        // None = the image model, if it can edit.
        if let Some(id) = &id {
            let m = known_image_model(id)?;
            if !m.edits {
                return Err(format!("{} can only create images, not edit them.", m.name));
            }
            if !images::is_installed(&paths, &m) {
                return Err("That image model is not downloaded yet.".into());
            }
        }
        return state.update_settings(|s| s.edit_model = id);
    }
    match role.as_str() {
        "coding" => state.update_settings(|s| s.coding_model = id),
        "vision" => state.update_settings(|s| s.vision_model = id),
        _ => Err("Unknown role.".into()),
    }
}

#[tauri::command]
async fn select_model(app: AppHandle, state: State<'_, AppState>, id: String) -> Res<()> {
    let paths = state.paths()?;
    known_model(&paths, &id)?;
    if !models::is_installed(&paths, &id) {
        return Err("That model is not downloaded yet.".into());
    }
    state.update_settings(|s| s.model = Some(id))?;
    restart_if_running(&app, &state).await
}

// ------------------------------------------------------------------ engine process

async fn restart_if_running(app: &AppHandle, state: &AppState) -> Res<()> {
    if state.server.status().phase == Phase::Stopped {
        return Ok(());
    }
    // While an answer or an image is being made, don't restart: the next message loads the right
    // model anyway (model roles), and an image unloads the chat model itself.
    if state.begin_task(GENERATING).is_err() {
        return Ok(());
    }
    let r = start(app, state).await;
    state.end_task(GENERATING);
    r
}

/// Starts the chat model (the Start button, start-up, and changing the chat model).
async fn start(app: &AppHandle, state: &AppState) -> Res<()> {
    let model_id = state.settings().model.ok_or("Download a model first (Setup).")?;
    start_model(app, state, model_id).await
}

async fn start_model(app: &AppHandle, state: &AppState, model_id: String) -> Res<()> {
    let paths = state.paths()?;
    let s = state.settings();
    let engine_id = s.engine.ok_or("Install an AI engine first (Setup).")?;
    let engine = engine::installed(&paths, &engine_id).ok_or("The selected AI engine is not installed.")?;
    // Outside the user profile, only run engine files this user owns (never files another account
    // put there).
    if !paths::inside_user_profile(&paths.root) {
        paths::require_tree_owned_by_me(&engine.bin_dir)
            .map_err(|e| format!("Locruss won't run the AI engine: {e:#}. Remove the engine in Setup and install it again."))?;
    }
    engine::check_unchanged(&paths, &engine)
        .map_err(|e| format!("Locruss won't run this engine: {e:#}. Remove the engine in Setup and install it again."))?;
    if !models::is_installed(&paths, &model_id) {
        return Err("The selected model is not downloaded yet.".into());
    }
    let model = models::find(&paths, &model_id);
    let model_name = model.as_ref().map_or(model_id.clone(), |m| m.name.clone());
    let model_path = models::file_path(&paths, &model_id);
    // The vision add-on, when the model has one and it is downloaded: then the model can see images.
    let mmproj = model.as_ref().filter(|m| models::has_vision(&paths, m)).map(|m| models::mmproj_path(&paths, &m.id));
    if !paths::inside_user_profile(&paths.root) {
        // A model file planted by another account could target the engine's file reader.
        for f in std::iter::once(&model_path).chain(mmproj.as_ref()) {
            (if paths::is_link(f) { Err(anyhow::anyhow!("the model file is a link")) } else { paths::require_owned_by_me(f) })
                .map_err(|e| format!("Locruss won't load this model: {e:#}. Delete it in Setup and download it again."))?;
        }
    }

    // Free the memory of a running engine first, so the free-memory check below is accurate.
    if state.server.status().phase != Phase::Stopped {
        state.server.stop(app, &paths).await;
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    }

    // Memory safeguard: pick a context that fits the memory free right now, or refuse to start.
    let build = engine::find(&engine_id);
    let mmproj_bytes = mmproj.as_ref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
    let chosen = gguf::read(&model_path).map_err(err).and_then(|mut info| {
        // The vision add-on is loaded too.
        info.file_bytes = info.file_bytes.saturating_add(mmproj_bytes);
        context::choose_for_start(&info, s.ctx_size, &state.hardware, build, hardware::available_ram_gb()).map_err(err)
    });
    let (ctx_size, note) = match chosen {
        Ok(c) => c,
        Err(e) => {
            state.server.report_error(app, &e, &model_id, &engine_id);
            return Err(e);
        }
    };

    let args = StartArgs { engine, model_path, mmproj, model_id, model_name, ctx_size, note };
    let run = state.server.start(app, &state.local_http, &paths, args).await.map_err(err)?;
    // Watchdog: notice if the engine stops on its own later.
    let app = app.clone();
    let log = server::log_file(&paths);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if !app.state::<AppState>().server.watch(&app, run, &log).await {
                break;
            }
        }
    });
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContextChoices {
    /// The saved choice (0 = Auto).
    selected: u32,
    /// What Auto resolves to for this model on this PC.
    auto: u32,
    /// The model's trained maximum.
    model_max: u32,
    model_name: Option<String>,
    options: Vec<context::CtxOption>,
}

/// Context sizes for Settings, each with its memory estimate for the selected model.
#[tauri::command]
async fn context_options(state: State<'_, AppState>) -> Res<ContextChoices> {
    let paths = state.paths()?;
    let s = state.settings();
    let build = s.engine.as_deref().and_then(engine::find);
    let model = s.model.filter(|m| models::is_installed(&paths, m));
    let info = match &model {
        Some(m) => {
            let p = models::file_path(&paths, m);
            let mut info = tokio::task::spawn_blocking(move || gguf::read(&p)).await.map_err(|e| e.to_string())?.map_err(err)?;
            // The vision add-on is loaded with the model: counted here as at start, so the sizes shown
            // (and Auto) are the ones the start check will use.
            let add_on = models::find(&paths, m).filter(|c| models::has_vision(&paths, c)).map(|c| models::mmproj_path(&paths, &c.id));
            info.file_bytes = info.file_bytes.saturating_add(add_on.and_then(|p| std::fs::metadata(p).ok()).map_or(0, |f| f.len()));
            Some(info)
        }
        None => None,
    };
    Ok(match info {
        Some(info) => ContextChoices {
            selected: s.ctx_size,
            auto: context::auto_ctx(&info, &state.hardware, build),
            model_max: context::max_ctx(&info),
            model_name: model.and_then(|m| models::find(&paths, &m)).map(|m| m.name),
            options: context::options(&info, &state.hardware, build),
        },
        None => ContextChoices { selected: s.ctx_size, auto: 0, model_max: 0, model_name: None, options: vec![] },
    })
}

#[tauri::command]
async fn start_engine(app: AppHandle, state: State<'_, AppState>) -> Res<()> {
    // Held while starting, so an image can't begin (and measure the free memory) while a chat model
    // is still loading, and the other way round.
    state.begin_task(GENERATING).map_err(|e| busy_or(e, BUSY))?;
    let r = start(&app, &state).await;
    state.end_task(GENERATING);
    r
}

/// Refuses actions that would delete or change what an answer or an image is using right now.
fn not_while_generating(state: &AppState) -> Res<()> {
    if state.is_running(GENERATING) { Err(BUSY.into()) } else { Ok(()) }
}

const BUSY: &str = "Wait until the current answer or image is finished, or the AI has finished loading.";

/// Task held while a chat answer or an image is being made: only one at a time (they share the
/// memory, the engines and the Stop button).
const GENERATING: &str = "generating";

#[tauri::command]
async fn stop_engine(app: AppHandle, state: State<'_, AppState>) -> Res<()> {
    let paths = state.paths()?;
    state.server.stop(&app, &paths).await;
    Ok(())
}

// ------------------------------------------------------------------ chats

#[tauri::command]
fn list_chats(state: State<AppState>) -> Res<Vec<chats::ChatSummary>> {
    Ok(chats::list(&state.paths()?))
}

#[tauri::command]
fn search_chats(state: State<AppState>, query: String) -> Res<Vec<chats::ChatSummary>> {
    Ok(chats::search(&state.paths()?, &query))
}

#[tauri::command]
fn get_chat(state: State<AppState>, id: String) -> Res<chats::Chat> {
    chats::load(&state.paths()?, &id).map_err(err)
}

#[tauri::command]
fn delete_chat(state: State<AppState>, id: String) -> Res<()> {
    not_in_preview()?;
    not_while_generating(&state)?;
    chats::delete(&state.paths()?, &id).map_err(err)
}

#[tauri::command]
fn rename_chat(state: State<AppState>, id: String, title: String) -> Res<()> {
    not_in_preview()?;
    // (An answer being written saves the chat when it ends, and would undo the new name.)
    not_while_generating(&state)?;
    chats::rename(&state.paths()?, &id, &title).map_err(err)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectInfo {
    /// The folder's own name.
    name: String,
    folder: String,
}

/// Lets the user choose the project folder of a coding chat in Windows' folder dialog (the path
/// never comes from the window). With a chat it is linked to that chat; without one it waits for
/// the next new chat. `None` when the dialog was cancelled.
#[tauri::command]
async fn pick_project(app: AppHandle, state: State<'_, AppState>, chat_id: Option<String>) -> Res<Option<ProjectInfo>> {
    not_in_preview()?;
    let paths = state.paths()?;
    if state.is_running(GENERATING) {
        return Err("Wait for the answer to finish first.".into());
    }
    if coding_answerer(&paths, &state.settings(), &state.hardware, fit_build(&state)).is_none() {
        return Err(PROJECT_NEEDS_CODER.into());
    }
    // Test builds only: the folder without the dialog.
    let preset = if cfg!(debug_assertions) { std::env::var_os("LOCRUSS_TEST_PROJECT").map(PathBuf::from) } else { None };
    let picked = match preset {
        Some(folder) => folder,
        None => match app.dialog().file().set_title("Choose the project's folder").blocking_pick_folder().and_then(|p| p.into_path().ok()) {
            Some(folder) => folder,
            None => return Ok(None),
        },
    };
    if coding_answerer(&paths, &state.settings(), &state.hardware, fit_build(&state)).is_none() {
        return Err(PROJECT_NEEDS_CODER.into());
    }
    let real = project::check_root(&paths, &picked).map_err(err)?;
    let folder = project::shown(&real);
    if state.is_running(GENERATING) {
        return Err("Wait for the answer to finish first.".into());
    }
    match chat_id {
        Some(id) => chats::set_project(&paths, &id, Some(folder.clone())).map_err(err)?,
        None => *state.pending_project.lock().unwrap() = Some(folder.clone()),
    }
    Ok(Some(ProjectInfo { name: project::name(&real), folder }))
}

/// Removes the project folder from a chat (or the one waiting for a new chat). The folder itself is not touched.
#[tauri::command]
fn clear_project(state: State<AppState>, chat_id: Option<String>) -> Res<()> {
    not_in_preview()?;
    if state.is_running(GENERATING) {
        return Err("Wait for the answer to finish first.".into());
    }
    match chat_id {
        Some(id) => chats::set_project(&state.paths()?, &id, None).map_err(err),
        None => {
            *state.pending_project.lock().unwrap() = None;
            Ok(())
        }
    }
}

#[tauri::command]
fn set_chat_coding(state: State<AppState>, id: String, coding: bool) -> Res<()> {
    not_in_preview()?;
    chats::set_coding(&state.paths()?, &id, coding).map_err(err)
}

/// For the context button beside the message box: how full the chat is, and with what.
#[tauri::command]
fn context_report(state: State<AppState>, chat_id: Option<String>) -> Res<chats::ContextReport> {
    chats::context_report(&state.paths()?, &state.settings(), &state.server.status(), chat_id.as_deref()).map_err(err)
}

/// Makes room in a chat: `new_chat` false compacts it (a summary takes the place of its earlier
/// messages for the AI), true continues it in a new chat from a summary. The loaded model writes
/// the summary, streamed to the window; Stop ends it and changes nothing. Returns the chat to show.
#[tauri::command]
async fn make_room(state: State<'_, AppState>, chat_id: String, new_chat: bool, on_event: Channel<chats::ChatEvent>) -> Res<String> {
    not_in_preview()?;
    let paths = state.paths()?;
    let cancel = state.begin_task(GENERATING).map_err(|e| busy_or(e, BUSY))?;
    *state.generation.lock().unwrap() = Some(cancel.clone());
    let result = async {
        let status = state.server.status();
        let Some(model) = status.model.clone().filter(|_| status.phase == Phase::Ready) else {
            return Err("The AI is not running: start it first (the button at the top), then try again.".to_string());
        };
        if new_chat {
            chats::continue_in_new(&paths, &state.local_http, &state.server, &model, &chat_id, &on_event, &cancel).await.map_err(err)
        } else {
            chats::compact(&paths, &state.local_http, &state.server, &model, &chat_id, &on_event, &cancel).await.map(|()| chat_id.clone()).map_err(err)
        }
    }
    .await;
    *state.generation.lock().unwrap() = None;
    state.end_task(GENERATING);
    result
}

#[tauri::command]
fn export_chat(app: AppHandle, state: State<AppState>, id: String) -> Res<String> {
    let path = chats::export_markdown(&state.paths()?, &id).map_err(err)?;
    let _ = app.opener().reveal_item_in_dir(&path);
    Ok(path.display().to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_message(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_id: Option<String>,
    text: String,
    attachments: Vec<String>,
    coding: bool,
    // The user chose to keep the loaded model for this message (see `switch_offer`).
    keep_loaded: Option<bool>,
    on_event: Channel<chats::ChatEvent>,
) -> Res<String> {
    let paths = state.paths()?;
    let settings = state.settings();
    let keep_loaded = keep_loaded.unwrap_or(false);
    let cancel = state.begin_task(GENERATING).map_err(|e| busy_or(e, BUSY))?;
    *state.generation.lock().unwrap() = Some(cancel.clone());
    // A chat with a project folder is a coding chat. The folder chosen for a new chat goes with its first message.
    let new_project = if chat_id.is_none() { state.pending_project.lock().unwrap().clone() } else { None };
    let in_project = new_project.is_some() || chat_id.as_deref().is_some_and(|id| chats::has_project(&paths, id));
    let coding = coding || in_project;
    let coder = coding_answerer(&paths, &settings, &state.hardware, fit_build(&state));
    let result = async {
        // Model roles: load the model this chat needs, if another one is loaded.
        let images = chats::images_in(&paths, chat_id.as_deref(), &attachments).map_err(err)?;
        let wanted = model_for(&paths, &settings, coding, coder, in_project, images)?;
        let status = state.server.status();
        let keep = keep_loaded && !in_project && can_answer(&status, &settings, images.0);
        // Also (re)load when the last load failed or the engine was changed meanwhile.
        if !keep && (status.phase != Phase::Ready || status.model.as_deref() != Some(wanted.model.as_str()) || status.engine != settings.engine) {
            let name = models::find(&paths, &wanted.model).map_or(wanted.model.clone(), |m| m.name);
            let _ = on_event.send(chats::ChatEvent::Switching { model: name, reason: wanted.reason.into() });
            start_model(&app, &state, wanted.model.clone()).await?;
            if cancel.load(Ordering::SeqCst) {
                return Err("Stopped.".to_string());
            }
            let now = state.server.status();
            if now.phase != Phase::Ready || now.model.as_deref() != Some(wanted.model.as_str()) {
                return Err(now.message);
            }
        }
        state.server.api_checked().await?;
        let model = state.server.status().model.unwrap_or_default();
        chats::send(&paths, &state.local_http, &settings, &state.server, &model, chat_id, text, attachments, coding, new_project, &on_event, cancel)
            .await
            .map_err(err)
    }
    .await;
    *state.generation.lock().unwrap() = None;
    state.end_task(GENERATING);
    if result.is_ok() {
        *state.pending_project.lock().unwrap() = None; // linked to the new chat now
    }
    if let Err(e) = &result {
        let _ = on_event.send(chats::ChatEvent::Error { message: e.clone() });
    }
    result
}

/// The loaded model can answer this message itself (even if its role prefers another model): it is
/// ready, on the chosen engine, and sees images if the message brings new ones.
fn can_answer(status: &server::Status, settings: &Settings, new_images: bool) -> bool {
    status.phase == Phase::Ready && status.model.is_some() && status.engine == settings.engine && (!new_images || status.vision)
}

/// Model roles, asked before sending: another model is set for this kind of message, but the loaded
/// one could answer too. The user chooses whether to switch (loading takes a moment) or keep it.
/// None when no choice is needed (the right model is loaded, or a switch is necessary).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SwitchOffer {
    loaded: String,
    wanted: String,
    reason: &'static str,
}

#[tauri::command]
async fn switch_offer(state: State<'_, AppState>, chat_id: Option<String>, attachments: Vec<String>, coding: bool) -> Res<Option<SwitchOffer>> {
    let paths = state.paths()?;
    let settings = state.settings();
    // Reading the chat is file work: off the window's thread.
    let p = paths.clone();
    let chat = chat_id.clone();
    let images = tokio::task::spawn_blocking(move || chats::images_in(&p, chat_id.as_deref(), &attachments))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)?;
    let in_project = match &chat {
        Some(id) => chats::has_project(&paths, id),
        None => state.pending_project.lock().unwrap().is_some(),
    };
    let coder = coding_answerer(&paths, &settings, &state.hardware, fit_build(&state));
    if in_project {
        return Ok(None); // a project chat is always answered by the coding model: nothing to ask
    }
    let Ok(wanted) = model_for(&paths, &settings, coding || in_project, coder, in_project, images) else { return Ok(None) };
    let status = state.server.status();
    let Some(loaded) = status.model.clone().filter(|m| *m != wanted.model) else { return Ok(None) };
    if !can_answer(&status, &settings, images.0) {
        return Ok(None);
    }
    let name = |id: &str| models::find(&paths, id).map_or(id.to_string(), |m| m.name);
    Ok(Some(SwitchOffer { loaded: name(&loaded), wanted: name(&wanted.model), reason: wanted.reason }))
}

struct Wanted {
    model: String,
    /// Shown while the model loads.
    reason: &'static str,
}

/// Model roles: which model a message should go to. A chat with images goes to the "Reading images"
/// model (new images need one; older images are only described in words without one), a coding
/// chat to the coding model, anything else to the chat model. Unset roles fall back to the chat model.
fn model_for(
    paths: &paths::Paths,
    s: &Settings,
    coding: bool,
    coder: Option<String>,
    project: bool,
    (new_images, old_images): (bool, bool),
) -> Res<Wanted> {
    let installed = |id: &Option<String>| id.clone().filter(|m| models::is_installed(paths, m));
    let sees = |id: &String| models::find(paths, id).is_some_and(|m| models::has_vision(paths, &m));
    let chat = installed(&s.model);
    // A coding chat goes to the coding model (the one chosen, else the best one installed: `coder`).
    let coding_model = coder.filter(|m| coding && models::is_installed(paths, m));
    if project && coding_model.is_none() {
        return Err(PROJECT_NEEDS_CODER.into());
    }
    let (base, reason) = match coding_model {
        Some(m) => (m, "(the coding model)"),
        None => (chat.clone().ok_or("Download a model first (Setup).")?, "(the chat model)"),
    };
    if project {
        // A project chat stays with the coding model. It reads a new picture only if it can see.
        if new_images && !sees(&base) {
            return Err("Pictures can't be read in a chat with a project folder: the coding model can't see them. Describe the picture \
                        in words, or ask about it in another chat."
                .into());
        }
        return Ok(Wanted { model: base, reason });
    }
    if new_images || old_images {
        let vision = installed(&s.vision_model).filter(sees).or_else(|| Some(base.clone()).filter(sees)).or_else(|| chat.filter(sees));
        match vision {
            Some(model) => return Ok(Wanted { model, reason: "to see the images in this chat" }),
            None if new_images => {
                return Err("No model that can see images is set up. In Setup, under \"Models for each task\", choose one for \
                            \"Reading images\"."
                    .into())
            }
            None => {}
        }
    }
    Ok(Wanted { model: base, reason })
}

// ------------------------------------------------------------------ attachments

/// Result of adding files: what was added, and why any others were refused.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
struct AttachOutcome {
    added: Vec<attach::Added>,
    errors: Vec<String>,
}

async fn attach_paths(app: &AppHandle, state: &AppState, files: Vec<PathBuf>) -> Res<AttachOutcome> {
    let _held = attaching(state)?;
    let paths = state.paths()?;
    let files: Vec<PathBuf> = files.into_iter().take(attach::MAX_PER_MESSAGE).collect();
    // The page shows a "Reading…" placeholder for each file until it is ready.
    let n = files.len() as i64;
    let _ = app.emit("attachments-reading", n);
    let mut out = AttachOutcome::default();
    for f in files {
        match attach::add_file_pages(&paths, &f).await {
            Ok(a) => {
                out.errors.extend(a.iter().filter_map(|x| x.note.clone()));
                out.added.extend(a);
            }
            Err(e) => out.errors.push(format!("{e:#}")),
        }
    }
    let _ = app.emit("attachments-reading", -n);
    Ok(out)
}

/// Opens the file dialog and adds the chosen files. Paths only ever come from the dialog (or a
/// drop on the window), never from the page, so the page can't ask for an arbitrary file.
#[tauri::command]
async fn pick_attachments(app: AppHandle, state: State<'_, AppState>) -> Res<AttachOutcome> {
    let picked = app
        .dialog()
        .file()
        .add_filter(
            "Documents and images",
            &["txt", "md", "pdf", "docx", "xlsx", "pptx", "doc", "xls", "ppt", "odt", "ods", "odp", "csv", "json", "png", "jpg", "jpeg", "gif", "webp", "bmp", "html", "xml", "log",
              "py", "rs", "js", "ts", "java", "c", "cpp", "cs", "go", "sql", "yaml", "yml", "toml"],
        )
        .add_filter("All files", &["*"])
        .blocking_pick_files()
        .unwrap_or_default();
    let files: Vec<PathBuf> = picked.into_iter().filter_map(|p| p.into_path().ok()).collect();
    attach_paths(&app, &state, files).await
}

/// An image pasted into the message box.
#[tauri::command]
async fn attach_pasted(state: State<'_, AppState>, name: String, data: String) -> Res<attach::Added> {
    let _held = attaching(&state)?;
    attach::add_pasted(&state.paths()?, &name, &data).await.map_err(err)
}

/// Chooses which pages of an attached PDF (not sent yet) are sent.
#[tauri::command]
fn set_attachment_pages(state: State<AppState>, id: String, pages: String) -> Res<attach::Attachment> {
    attach::set_pages(&state.paths()?, &id, &pages).map_err(err)
}

/// Other pages of a scanned PDF whose first pages were attached (and not sent): the scan's
/// present pages are replaced by the ones chosen. `room`: how many images fit in the message
/// without them. The file is the one Locruss was given when the scan was attached.
#[tauri::command]
async fn set_scan_pages(state: State<'_, AppState>, scan: String, pages: String, room: usize) -> Res<AttachOutcome> {
    let _held = attaching(&state)?;
    let added = attach::set_scan_pages(&state.paths()?, &scan, &pages, room).await.map_err(err)?;
    Ok(AttachOutcome { added, errors: vec![] })
}

/// The pictures inside an attached document (not sent yet), added as images: at most `room`.
#[tauri::command]
async fn add_document_pictures(state: State<'_, AppState>, id: String, room: usize) -> Res<AttachOutcome> {
    let _held = attaching(&state)?;
    let added = attach::add_pictures(&state.paths()?, &id, room).await.map_err(err)?;
    Ok(AttachOutcome { added, errors: vec![] })
}

#[tauri::command]
fn discard_attachment(state: State<AppState>, id: String) -> Res<()> {
    attach::discard(&state.paths()?, &id).map_err(err)
}

#[tauri::command]
fn attachment_thumb(state: State<AppState>, chat_id: String, id: String) -> Res<String> {
    attach::thumb(&state.paths()?, &chat_id, &id).map_err(err)
}

/// Opens a sent attachment in the PC's own viewer (the image, or the text that was read from it).
#[tauri::command]
fn open_attachment(app: AppHandle, state: State<AppState>, chat_id: String, id: String) -> Res<()> {
    let paths = state.paths()?;
    let chat = chats::load(&paths, &chat_id).map_err(err)?;
    let a = chat.messages.iter().flat_map(|m| &m.attachments).find(|a| a.id == id).ok_or("Attachment not found.")?;
    let file = attach::openable(&paths, &chat_id, a).map_err(err)?;
    app.opener().open_path(file.display().to_string(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_generation(state: State<AppState>) {
    if let Some(flag) = state.generation.lock().unwrap().as_ref() {
        flag.store(true, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------------ folders & settings

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderInfo {
    key: String,
    label: String,
    path: String,
    bytes: u64,
}

#[tauri::command]
async fn folders(state: State<'_, AppState>) -> Res<Vec<FolderInfo>> {
    let paths = state.paths()?;
    tokio::task::spawn_blocking(move || {
        paths::FOLDERS
            .iter()
            .map(|(key, label)| {
                let p = paths.folder(key);
                FolderInfo { key: key.to_string(), label: label.to_string(), bytes: paths::dir_size(&p), path: p.display().to_string() }
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

fn folder_path(state: &AppState, key: &str) -> Res<PathBuf> {
    let paths = state.paths()?;
    if key == "root" {
        return Ok(paths.root);
    }
    paths::FOLDERS.iter().find(|(k, _)| *k == key).ok_or("Unknown folder.")?;
    Ok(paths.folder(key))
}

#[tauri::command]
fn open_folder(app: AppHandle, state: State<AppState>, key: String) -> Res<()> {
    let p = folder_path(&state, &key)?;
    app.opener().open_path(p.display().to_string(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
async fn clear_folder(app: AppHandle, state: State<'_, AppState>, key: String) -> Res<()> {
    not_while_generating(&state)?;
    not_in_preview()?;
    let p = folder_path(&state, &key)?;
    if key == "root" {
        return Err("Clear the folders one by one.".into());
    }
    // (A file being attached is not a download: it has nothing to do with these two folders.)
    if state.tasks.lock().unwrap().keys().any(|t| !t.starts_with("attach:")) && (key == "models" || key == "engines") {
        return Err("Wait for the running downloads to finish (or cancel them) first.".into());
    }
    if key == "images" && state.is_running(SPEAKING) {
        return Err("Wait until the recording has been turned into text.".into());
    }
    let label = paths::FOLDERS.iter().find(|(k, _)| *k == key).map_or(key.as_str(), |(_, l)| l);
    if !native_confirm(&app, "Delete all?", &format!("Permanently delete everything in {label}?"), "Delete") {
        return Err("Cancelled".into());
    }
    if key == "models" || key == "engines" || key == "logs" {
        state.server.stop(&app, &state.paths()?).await;
    }
    paths::clear_dir(&p).map_err(err)?;
    match key.as_str() {
        "models" => state.update_settings(|s| {
            s.model = None;
            s.coding_model = None;
            s.vision_model = None;
            s.image_model = None;
            s.edit_model = None;
        })?,
        "engines" => state.update_settings(|s| {
            s.engine = None;
            s.image_engine = None;
        })?,
        _ => {}
    }
    Ok(())
}

#[tauri::command]
fn save_preferences(state: State<AppState>, ctx_size: u32, auto_start: bool, check_updates: bool, command_minutes: u32) -> Res<()> {
    // 0 = Auto. Explicit sizes are still checked against the model and free memory at start.
    let ctx = if ctx_size == 0 { 0 } else { ctx_size.clamp(context::MIN_CTX, 262_144) };
    state.update_settings(|s| {
        s.ctx_size = ctx;
        s.auto_start = auto_start;
        s.check_updates = check_updates;
        s.command_minutes = command_minutes.clamp(1, 60);
    })
}

#[tauri::command]
fn set_theme(state: State<AppState>, theme: String) -> Res<()> {
    if !["gray", "dark", "light"].contains(&theme.as_str()) {
        return Err("Unknown theme.".into());
    }
    state.update_settings(|s| s.theme = theme)
}

// ------------------------------------------------------------------ updates

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    current: String,
    /// The newer version, if there is one.
    available: Option<String>,
    notes: Option<String>,
}

/// Until the GitHub repository is filled in (tauri.conf.json → plugins.updater.endpoints),
/// updates are switched off instead of failing with a confusing network error.
fn updates_configured(app: &AppHandle) -> Res<()> {
    // On Windows the installed app updates itself. On Linux only the AppImage can: it is one file
    // of the user's, which the update replaces (a package installed with the system's own tools
    // is updated with them).
    if !cfg!(any(windows, target_os = "linux")) {
        return Err("Locruss does not update itself on this system yet: new versions are on its releases page.".into());
    }
    // (Both: built as an AppImage, and started from one. The second alone could be another
    // program's AppImage that Locruss was started from.)
    let as_appimage = tauri::utils::platform::bundle_type() == Some(tauri::utils::config::BundleType::AppImage) && std::env::var_os("APPIMAGE").is_some();
    if cfg!(target_os = "linux") && !as_appimage {
        return Err("Only the AppImage of Locruss updates itself. This copy was installed another way: get the new version from Locruss's releases page.".into());
    }
    let ok = app.config().plugins.0.get("updater")
        .and_then(|u| u.get("endpoints"))
        .and_then(|e| e.as_array())
        .is_some_and(|a| !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(|s| !s.contains("OWNER/REPO"))));
    if ok { Ok(()) } else { Err("Updates are not set up in this build yet.".into()) }
}

/// Asks GitHub whether a newer release exists (only when the user asks, or at start-up if enabled).
#[tauri::command]
async fn check_update(app: AppHandle) -> Res<UpdateInfo> {
    updates_configured(&app)?;
    let current = app.package_info().version.to_string();
    let update = app.updater().map_err(|e| e.to_string())?
        .check().await
        .map_err(|e| format!("Could not check for updates: {e}"))?;
    Ok(UpdateInfo {
        current,
        available: update.as_ref().map(|u| u.version.clone()),
        notes: update.and_then(|u| u.body),
    })
}

/// Downloads the new version, verifies its signature, installs it and restarts the app.
/// Chats, models and settings live in the data folder and are not touched.
#[tauri::command]
async fn install_update(app: AppHandle, state: State<'_, AppState>) -> Res<()> {
    updates_configured(&app)?;
    // Nothing may be cut off halfway by the restart (a download, an import, an image, a command).
    if !state.tasks.lock().unwrap().is_empty() {
        return Err("Wait until what Locruss is doing has finished, or cancel it, then update.".into());
    }
    let update = app.updater().map_err(|e| e.to_string())?
        .check().await
        .map_err(|e| format!("Could not check for updates: {e}"))?
        .ok_or("You already have the latest version.")?;
    if let Ok(paths) = state.paths() {
        state.server.stop(&app, &paths).await;
    }
    let task = "update";
    let mut received = 0u64;
    let result = update
        .download_and_install(
            |chunk, total| {
                received += chunk as u64;
                download::emit(&app, task, "Downloading the update", received, total.unwrap_or(0));
            },
            || download::emit(&app, task, "Installing", 0, 0),
        )
        .await;
    if let Err(e) = result {
        let msg = format!("The update failed: {e}");
        download::emit_end(&app, task, Some(msg.clone()));
        return Err(msg);
    }
    app.restart();
}

/// Opens a link (e.g. a source the AI cited) in the user's normal web browser.
#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Res<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only web links can be opened.".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// The Web toggle next to the chat input.
#[tauri::command]
fn set_web_search(state: State<AppState>, enabled: bool) -> Res<()> {
    state.update_settings(|s| s.web_search = enabled)
}

#[tauri::command]
fn save_search_settings(state: State<AppState>, provider: String, brave_api_key: String, searxng_url: String) -> Res<()> {
    if !["duckduckgo", "brave", "searxng"].contains(&provider.as_str()) {
        return Err("Unknown search provider.".into());
    }
    // The SearXNG address must be a plain web address: no login details, query or fragment
    // (nothing that could carry data along with every search).
    let searxng_url = searxng_url.trim().to_string();
    if !searxng_url.is_empty() {
        let u = reqwest::Url::parse(&searxng_url).map_err(|_| "The SearXNG address isn't a valid web address.")?;
        let plain = matches!(u.scheme(), "http" | "https")
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none();
        if !plain {
            return Err("The SearXNG address must look like http://server:port (no login, ? or #).".into());
        }
    }
    web::clear_cache(); // results from the old settings must not be reused
    state.update_settings(|s| {
        s.search_provider = provider;
        s.brave_api_key = brave_api_key.trim().into();
        s.searxng_url = searxng_url;
    })
}

/// Runs a real search with the current settings, so the user can check the provider works.
#[tauri::command]
async fn test_search(state: State<'_, AppState>) -> Res<(usize, String)> {
    let settings = state.settings();
    web::search(&settings, "local AI assistant")
        .await
        .map(|(r, provider)| (r.len(), web::provider_label(provider).to_string()))
        .map_err(err)
}

// ------------------------------------------------------------------ app

fn uninstaller_data_command(remove: bool) -> i32 {
    let root = paths::load_root().unwrap_or_else(paths::default_root);
    let data = Paths::new(root);
    if !paths::is_locruss_data_folder(&data.root) {
        return 1; // nothing of ours there (data still under the old name is Lychnos's to keep)
    }
    if !remove {
        return 0;
    }
    let ok = paths::remove_all_data(&data).is_ok();
    paths::remove_config();
    paths::remove_window_cache();
    #[cfg(windows)]
    sandbox::remove_profile(); // the file reader's sandbox profile
    if ok { 0 } else { 2 }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Used by the Windows uninstaller (src-tauri/windows/hooks.nsh), with no window:
    //   --data-status  exit code 0 if there is Locruss data to delete, 1 if not
    //   --remove-data  delete it (never following folder links), exit code 0 on success
    let args: Vec<String> = std::env::args().collect();
    // Helper process that reads attached files in isolation (see attach.rs).
    if args.get(1).map(String::as_str) == Some("--locruss-worker") {
        std::process::exit(attach::worker_main(&args[2..]));
    }
    if args.iter().any(|a| a == "--data-status" || a == "--remove-data") {
        std::process::exit(uninstaller_data_command(args.iter().any(|a| a == "--remove-data")));
    }

    let http = reqwest::Client::builder()
        .user_agent(concat!("Locruss/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("HTTP client");
    let local_http = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("HTTP client");

    let state = AppState {
        paths: RwLock::new(None),
        settings: Mutex::new(Settings::default()),
        hardware: hardware::detect(),
        server: Server::new(),
        http,
        local_http,
        tasks: Mutex::new(HashMap::new()),
        generation: Mutex::new(None),
        picked_folder: Mutex::new(None),
        pending_project: Mutex::new(None),
    };
    if std::env::args().any(|a| a == "--first-run-preview") {
        paths::enable_first_run_preview();
    }
    if let Some(root) = paths::load_root() {
        if let Err(e) = activate_root(&state, root) {
            eprintln!("saved data folder is not usable: {e:#}");
        }
    }

    let mut builder = tauri::Builder::default();
    // Opening Locruss again just brings the existing window forward (a second copy would share,
    // and could stop, the first one's engine). The first-run preview may run alongside on purpose.
    if !paths::is_preview() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }));
    }
    builder
        // The window only ever shows Locruss's own pages; links are opened in the user's browser.
        .plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("navigation-guard")
                .on_navigation(|_webview, url| {
                    url.scheme() == "tauri"
                        || url.host_str() == Some("tauri.localhost")
                        // Development builds (`npm run dev`) load the same pages from Tauri's local dev
                        // server; release builds never accept it.
                        || (cfg!(debug_assertions)
                            && url.scheme() == "http"
                            && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
                            && url.port() == Some(1430))
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state)
        // Files dropped on the window are attached to the message being written.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                let app = window.app_handle().clone();
                let files = paths.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppState>();
                    let outcome = attach_paths(&app, &state, files).await.unwrap_or_else(|e| AttachOutcome {
                        added: vec![],
                        errors: vec![e],
                    });
                    let _ = app.emit("attachments-added", outcome);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            pick_folder,
            set_root,
            rebrand_status,
            rebrand_apply,
            rebrand_go_back,
            rebrand_leave,
            overview,
            install_engine,
            install_recommended_engine,
            remove_engine,
            check_engine_updates,
            update_engine,
            select_engine,
            download_model,
            verify_model,
            cancel_task,
            delete_model,
            select_model,
            set_role_model,
            download_image_model,
            delete_image_model,
            create_image,
            created_image,
            set_chat_coding,
            pick_project,
            clear_project,
            start_engine,
            stop_engine,
            list_chats,
            search_chats,
            get_chat,
            chat_changes,
            undo_change,
            auto_changes,
            set_auto_changes,
            delete_chat,
            rename_chat,
            export_chat,
            context_report,
            make_room,
            send_message,
            switch_offer,
            pick_attachments,
            attach_pasted,
            discard_attachment,
            set_attachment_pages,
            set_scan_pages,
            add_document_pictures,
            attachment_thumb,
            open_attachment,
            stop_generation,
            folders,
            open_folder,
            clear_folder,
            save_preferences,
            set_theme,
            speech_setup,
            set_speech,
            speech_remove,
            transcribe,
            forget_microphone,
            ask_sandbox_again,
            answer_search,
            context_options,
            hf_lookup,
            uninstall_everything,
            add_custom_model,
            import_model,
            check_update,
            install_update,
            open_url,
            set_web_search,
            save_search_settings,
            test_search,
        ])
        .build(tauri::generate_context!())
        .expect("error while building the app")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                // (On Linux a command still running in a coding chat ends with everything it started.)
                #[cfg(not(windows))]
                commands::end_all();
                app.state::<AppState>().server.kill_now();
            }
        });
}

#[cfg(test)]
mod role_tests {
    use super::*;

    fn setup(files: &[&str]) -> (paths::Paths, PathBuf) {
        let tmp = std::env::temp_dir().join(format!("locruss-roles-{}", rand_suffix()));
        let p = paths::Paths::new(tmp.clone());
        std::fs::create_dir_all(p.models()).unwrap();
        for f in files {
            std::fs::write(p.models().join(f), b"GGUF").unwrap();
        }
        (p, tmp)
    }

    fn rand_suffix() -> String {
        format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())
    }

    fn pick(p: &paths::Paths, s: &Settings, coding: bool, images: (bool, bool)) -> Result<String, String> {
        // As the app does it without a best-installed pick: only the model chosen in Setup.
        model_for(p, s, coding, s.coding_model.clone(), false, images).map(|w| w.model)
    }

    #[test]
    fn each_task_gets_its_model() {
        let (p, tmp) = setup(&["qwen3-8b.gguf", "qwen2-5-coder-7b.gguf", "qwen3-vl-8b.gguf", "qwen3-vl-8b.mmproj.gguf", "gemma3-12b.gguf"]);
        let mut s = Settings { model: Some("qwen3-8b".into()), ..Settings::default() };
        // A coding chat is answered by an installed coding model even when none was chosen in Setup,
        // and a project folder is refused without one.
        let hw = Hardware { cpu_name: String::new(), cpu_cores: 8, ram_gb: 32.0, avx2: true, gpus: Vec::new() };
        assert_eq!(coding_answerer(&p, &s, &hw, None).as_deref(), Some("qwen2-5-coder-7b"));
        assert_eq!(model_for(&p, &s, true, coding_answerer(&p, &s, &hw, None), true, (false, false)).unwrap().model, "qwen2-5-coder-7b");
        assert_eq!(model_for(&p, &s, false, coding_answerer(&p, &s, &hw, None), false, (false, false)).unwrap().model, "qwen3-8b");
        assert!(model_for(&p, &s, true, None, true, (false, false)).is_err(), "a project needs a coding model");
        {
            // A project chat is never handed to the model for reading images.
            let mut v = s.clone();
            v.vision_model = Some("qwen3-vl-8b".into());
            let coder = || Some("qwen2-5-coder-7b".to_string());
            assert_eq!(model_for(&p, &v, true, coder(), true, (false, true)).unwrap().model, "qwen2-5-coder-7b");
            assert!(model_for(&p, &v, true, coder(), true, (true, false)).is_err());
            assert_eq!(model_for(&p, &v, true, coder(), false, (true, false)).unwrap().model, "qwen3-vl-8b");
        }
        assert_eq!(model_for(&p, &s, true, None, false, (false, false)).unwrap().model, "qwen3-8b");
        // Nothing set for coding or images: the chat model, and no model for new images.
        assert_eq!(pick(&p, &s, false, (false, false)).unwrap(), "qwen3-8b");
        assert_eq!(pick(&p, &s, true, (false, false)).unwrap(), "qwen3-8b");
        assert!(pick(&p, &s, false, (true, false)).is_err(), "new images need a model that sees them");
        assert_eq!(pick(&p, &s, false, (false, true)).unwrap(), "qwen3-8b", "older images are described in words");

        s.coding_model = Some("qwen2-5-coder-7b".into());
        s.vision_model = Some("qwen3-vl-8b".into());
        assert_eq!(pick(&p, &s, true, (false, false)).unwrap(), "qwen2-5-coder-7b");
        assert_eq!(pick(&p, &s, false, (false, false)).unwrap(), "qwen3-8b");
        assert_eq!(pick(&p, &s, true, (true, false)).unwrap(), "qwen3-vl-8b", "images win over coding");
        assert_eq!(pick(&p, &s, false, (false, true)).unwrap(), "qwen3-vl-8b");

        // Gemma 3 without its image support downloaded can't be the image model.
        s.vision_model = Some("gemma3-12b".into());
        assert!(pick(&p, &s, false, (true, false)).is_err());
        // A role whose model was deleted falls back to the chat model.
        s.coding_model = Some("qwen3-coder-30b-a3b".into());
        assert_eq!(pick(&p, &s, true, (false, false)).unwrap(), "qwen3-8b");
        // No vision model set, but the chat model sees images: it is used.
        s.vision_model = None;
        s.model = Some("qwen3-vl-8b".into());
        assert_eq!(pick(&p, &s, false, (true, false)).unwrap(), "qwen3-vl-8b");
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn recommendations_per_role() {
        use hardware::{Gpu, Hardware};
        let cpu_only = Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: 16.0, avx2: true, gpus: vec![] };
        let cpu = engine::BUILDS.iter().find(|b| !b.uses_gpu && b.kind == engine::Kind::Chat);
        assert_eq!(models::recommend(models::Role::Coding, &cpu_only, cpu).as_deref(), Some("qwen2-5-coder-7b"));
        assert_eq!(models::recommend(models::Role::Vision, &cpu_only, cpu).as_deref(), Some("qwen3-vl-8b"));
        let big = Hardware {
            gpus: vec![Gpu { name: "g".into(), vendor: hardware::Vendor::Nvidia, vram_gb: 24.0, integrated: false }],
            ram_gb: 64.0,
            ..cpu_only
        };
        let gpu = engine::BUILDS.iter().find(|b| b.uses_gpu && b.kind == engine::Kind::Chat);
        assert_eq!(models::recommend(models::Role::Coding, &big, gpu).as_deref(), Some("qwen3-coder-30b-a3b"));
        assert_eq!(models::recommend(models::Role::Vision, &big, gpu).as_deref(), Some("qwen3-vl-30b-a3b"));
        // Specialised models are never the chat recommendation.
        let chat = models::recommend(models::Role::Chat, &big, gpu).unwrap();
        assert!(!chat.contains("coder") && !chat.contains("vl"));
    }
}

#[cfg(test)]
mod image_name_tests {
    #[test]
    fn image_file_names_are_safe() {
        assert_eq!(super::image_file_name("A lighthouse at dusk, watercolour!"), "A lighthouse at dusk watercolour.png");
        assert_eq!(super::image_file_name("nul"), "image.png");
        assert_eq!(super::image_file_name("com1"), "image.png");
        assert_eq!(super::image_file_name("../../x"), "x.png");
        assert_eq!(super::image_file_name("!!!"), "image.png");
    }
}
