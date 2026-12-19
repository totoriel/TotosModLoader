// Backend commands live here; the UI calls them through `src/ipc.rs`.
// See https://tauri.app/develop/calling-rust/

mod code_intel;
mod configs;
mod dotnet;
mod editing;
mod game;
mod install;
mod launch;
mod licenses;
mod live;
mod live_edits;
mod logs;
mod lua;
mod markdown;
mod migrate;
mod profiles;
mod projects;
mod python;
mod rust;
mod scripts;
mod settings;
mod sharing;
mod thunderstore;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use code_intel::CodeIntel;
use game::{GameInstall, Store};
use live::Live;
use live_edits::{Edit, EditsView, Target};
use profiles::{InstalledMod, Profile, ProfilesView};
use projects::{BuildResult, FileContent, NewProject, ProjectInfo, PublishReport};
use scripts::Language;
use settings::SavedGame;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, async_runtime::spawn_blocking};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use thunderstore::{Catalog, Kind, ModDetails, SearchPage, SortOrder};
use tokio::sync::{Mutex, MutexGuard};

/// Held while something changes a profile's files (installs, uninstalls,
/// imports), so two of those never run at once.
#[derive(Default)]
struct Busy(Mutex<()>);

impl Busy {
    fn claim(&self) -> Result<MutexGuard<'_, ()>, String> {
        self.0
            .try_lock()
            .map_err(|_| "Something is still installing. Wait for it to finish.".to_owned())
    }
}

/// The launcher's version, shown in the sidebar.
#[tauri::command]
fn app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

// --- Game folder ---

/// The game install the launcher manages. When nothing is saved yet, or the
/// saved folder is gone, it detects one and remembers it.
#[tauri::command]
async fn get_game(app: AppHandle) -> Result<Option<GameInstall>, String> {
    spawn_blocking(move || current_game(&app))
        .await
        .map_err(|e| e.to_string())?
}

/// The saved game install if it's still there, otherwise the first one detection
/// finds (which is then saved). Blocking: detection reads the disk and registry.
fn current_game(app: &AppHandle) -> Result<Option<GameInstall>, String> {
    let mut settings = settings::load(app);
    if let Some(saved) = &settings.game
        && let Some(path) = game::resolve_game_dir(&saved.path)
    {
        return Ok(Some(GameInstall::new(saved.store, path)));
    }
    let Some(found) = game::detect_all().into_iter().next() else {
        return Ok(None);
    };
    settings.game = Some(SavedGame {
        store: found.store,
        path: found.path.clone(),
    });
    settings::save(app, &settings)?;
    Ok(Some(found))
}

/// Every install detection can find (Steam, GOG, Xbox app).
#[tauri::command]
async fn detect_games() -> Result<Vec<GameInstall>, String> {
    spawn_blocking(game::detect_all)
        .await
        .map_err(|e| e.to_string())
}

/// Switches to the install at `path`: one from `detect_games`, or any folder holding the game.
#[tauri::command]
async fn set_game(app: AppHandle, path: PathBuf) -> Result<GameInstall, String> {
    spawn_blocking(move || use_game_folder(&app, &path))
        .await
        .map_err(|e| e.to_string())?
}

/// Lets the user pick the game folder. `None` if they cancel.
#[tauri::command]
async fn pick_game_folder(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<GameInstall>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Choose the Hollow Knight: Silksong folder")
        .set_parent(&window)
        .blocking_pick_folder();
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    let install = spawn_blocking(move || use_game_folder(&app, &path))
        .await
        .map_err(|e| e.to_string())??;
    Ok(Some(install))
}

/// Opens the current game folder in Explorer.
#[tauri::command]
async fn open_game_folder(app: AppHandle) -> Result<(), String> {
    let path = settings::load(&app)
        .game
        .map(|g| g.path)
        .ok_or("No game folder is set")?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

fn use_game_folder(app: &AppHandle, folder: &Path) -> Result<GameInstall, String> {
    let path = game::resolve_game_dir(folder).ok_or_else(|| {
        if !cfg!(windows) && game::has_windows_build(folder) {
            return "This is the Windows version of the game, which Steam runs through Proton. \
                    Toto's Mod Loader uses the Linux version: in Steam, open the game's \
                    Properties > Compatibility, turn off the compatibility tool, and let \
                    Steam download the Linux version."
                .to_owned();
        }
        format!(
            "Hollow Knight: Silksong isn't in {}. Choose the folder that contains \"{}\".",
            folder.display(),
            game::EXE_NAME
        )
    })?;
    // Keep the store's name if detection knows this folder.
    let store = game::detect_all()
        .into_iter()
        .find(|g| game::same_path(&g.path, &path))
        .map_or(Store::Manual, |g| g.store);

    let mut settings = settings::load(app);
    settings.game = Some(SavedGame {
        store,
        path: path.clone(),
    });
    settings::save(app, &settings)?;
    Ok(GameInstall::new(store, path))
}

/// Starts the game with the active profile's mods, or without mods when `vanilla`.
/// With `restart`, a copy of the game that's already running is closed first.
/// With `live`, the live editor comes along, so the launcher can look inside.
#[tauri::command]
async fn launch_game(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    vanilla: bool,
    restart: bool,
    live: bool,
) -> Result<(), String> {
    if vanilla {
        if restart {
            close_running_game(&app).await?;
        }
        let (store, game_dir) = game_to_launch(&app)?;
        return launch::start(store, &game_dir, None, local_copy_pid(&app).is_some());
    }
    let mut profile = Profile::active(&app)?;
    if !profile.has_loader() {
        let _busy = busy.claim()?;
        install::install(&app, &catalog, &mut profile, &[]).await?;
    }
    if restart {
        close_running_game(&app).await?;
    }
    start_with(&app, &profile, live)
}

/// Whether the game is running right now (the editor's own copy doesn't count).
#[tauri::command]
async fn game_running(app: AppHandle) -> Result<bool, String> {
    spawn_blocking(move || !played_game(&app).1.is_empty())
        .await
        .map_err(|e| e.to_string())
}

/// Closes the running game (before rebuilding a mod it has loaded, for example). The
/// editor's own copy stays.
#[tauri::command]
async fn close_game(app: AppHandle) -> Result<(), String> {
    close_running_game(&app).await
}

/// The saved game's store and the process ids of its running copies.
fn running_game(app: &AppHandle) -> (Option<Store>, Vec<u32>) {
    let Ok((store, game_dir)) = game_to_launch(app) else {
        return (None, Vec::new());
    };
    let exe_name = game::find_exe(&game_dir)
        .and_then(|exe| exe.file_name().map(|n| n.to_string_lossy().into_owned()));
    match exe_name {
        Some(name) => (Some(store), launch::running(&name)),
        None => (Some(store), Vec::new()),
    }
}

/// The game's played copies: its running copies but the editor's own.
fn played_game(app: &AppHandle) -> (Option<Store>, Vec<u32>) {
    let (store, mut pids) = running_game(app);
    if let Some(local) = editor_copy_pid(app, &pids) {
        pids.retain(|p| *p != local);
    }
    (store, pids)
}

/// The editor's copy of the game, if it's among the `running` copies: the one this
/// launcher started, or one left from before (its connection file says).
fn editor_copy_pid(app: &AppHandle, running: &[u32]) -> Option<u32> {
    let started = app
        .state::<EditingCopy>()
        .0
        .lock()
        .expect("lock")
        .as_ref()
        .map(|(pid, _)| *pid);
    let left = Profile::editor(app)
        .ok()
        .and_then(|p| live::view_pid(&p.dir));
    [started, left]
        .into_iter()
        .flatten()
        .find(|pid| running.contains(pid))
}

/// The editor's copy of the game, if it runs.
fn local_copy_pid(app: &AppHandle) -> Option<u32> {
    editor_copy_pid(app, &running_game(app).1)
}

/// Closes the game if it's running, and waits until it has (the editor's copy stays).
async fn close_running_game(app: &AppHandle) -> Result<(), String> {
    let app = app.clone();
    let store = spawn_blocking(move || {
        let (store, pids) = played_game(&app);
        launch::stop(&pids);
        (!pids.is_empty()).then_some(store).flatten()
    })
    .await
    .map_err(|e| e.to_string())?;
    if store == Some(Store::Steam) {
        // Steam needs a moment to notice the game closed, or it ignores the next launch.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    Ok(())
}

/// The game install to start: the saved one, or one found now when there's none
/// (so Play works before anyone opens Settings).
fn game_to_launch(app: &AppHandle) -> Result<(Store, PathBuf), String> {
    let game = current_game(app)?
        .ok_or("Couldn't find Hollow Knight: Silksong. Choose its folder in Settings.")?;
    Ok((game.store, game.path))
}

/// Starts the game with `profile`'s mods (its loader must already be installed),
/// and with the live editor when `live`. While the editor's copy runs, from the game's
/// program (Steam would think it's already running).
fn start_with(app: &AppHandle, profile: &Profile, live: bool) -> Result<(), String> {
    let (store, game_dir) = game_to_launch(app)?;
    launch::prepare_game_folder(store, &game_dir, &profile.dir)?;
    live::clear_connection(&profile.dir);
    if live {
        live::add_plugin(&profile.dir)?;
    } else {
        live::remove_plugin(&profile.dir);
    }
    launch::start(
        store,
        &game_dir,
        Some(profile),
        local_copy_pid(app).is_some(),
    )
}

// --- Browsing Thunderstore ---

/// Searches Thunderstore's Silksong mods or modpacks.
#[tauri::command]
async fn search_mods(
    catalog: State<'_, Catalog>,
    query: String,
    kind: Kind,
    sort: SortOrder,
    offset: usize,
    limit: usize,
) -> Result<SearchPage, String> {
    catalog
        .search(&query, kind, sort, offset, limit.min(100))
        .await
}

/// Everything the in-app mod page shows, except the description.
#[tauri::command]
async fn mod_details(catalog: State<'_, Catalog>, full_name: String) -> Result<ModDetails, String> {
    catalog.details(&full_name).await
}

/// A version's description (README) as sanitized HTML.
#[tauri::command]
async fn mod_readme(
    catalog: State<'_, Catalog>,
    full_name: String,
    version: String,
) -> Result<String, String> {
    catalog.readme(&full_name, &version).await
}

/// "Owner-Name", or "Owner-Name-Version" when a version was picked.
fn package_ref(full_name: String, version: Option<String>) -> String {
    match version {
        Some(version) => format!("{full_name}-{version}"),
        None => full_name,
    }
}

/// Links in mod descriptions open in the user's browser: the app's window
/// never navigates away from the app.
fn external_links<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("external-links")
        .on_navigation(|webview, url| {
            let inside_app = matches!(
                url.host_str(),
                Some("localhost" | "tauri.localhost" | "ipc.localhost")
            ) || url.scheme() == "tauri";
            if !inside_app && matches!(url.scheme(), "http" | "https") {
                let _ = webview
                    .app_handle()
                    .opener()
                    .open_url(url.as_str(), None::<&str>);
            }
            inside_app
        })
        .build()
}

// --- Profiles and installed mods ---

#[tauri::command]
fn get_profiles(app: AppHandle) -> Result<ProfilesView, String> {
    profiles::list(&app)
}

/// Creates an empty profile and makes it the active one.
#[tauri::command]
fn create_profile(app: AppHandle, name: String) -> Result<ProfilesView, String> {
    let name = profiles::create(&app, &name)?;
    profiles::set_active(&app, &name)?;
    profiles::list(&app)
}

#[tauri::command]
fn switch_profile(app: AppHandle, name: String) -> Result<ProfilesView, String> {
    profiles::set_active(&app, &name)?;
    profiles::list(&app)
}

/// Saves the order the user dragged the profiles into.
#[tauri::command]
fn reorder_profiles(app: AppHandle, names: Vec<String>) -> Result<ProfilesView, String> {
    profiles::reorder(&app, names)?;
    profiles::list(&app)
}

#[tauri::command]
fn delete_profile(
    app: AppHandle,
    busy: State<'_, Busy>,
    name: String,
) -> Result<ProfilesView, String> {
    let _busy = busy.claim()?;
    profiles::delete(&app, &name)?;
    profiles::list(&app)
}

/// The mods in the active profile.
#[tauri::command]
fn installed_mods(app: AppHandle) -> Result<Vec<InstalledMod>, String> {
    Ok(Profile::active(&app)?.mods())
}

/// A mod in the active profile with a newer version on Thunderstore.
#[derive(serde::Serialize)]
struct ModUpdate {
    full_name: String,
    name: String,
    installed: String,
    latest: String,
}

/// The active profile's mods that Thunderstore has a newer version of.
#[tauri::command]
async fn mod_updates(
    app: AppHandle,
    catalog: State<'_, Catalog>,
) -> Result<Vec<ModUpdate>, String> {
    let mods = Profile::active(&app)?.mods();
    let versions = catalog.all_versions().await?;
    Ok(mods
        .into_iter()
        .filter(|m| !m.local)
        .filter_map(|m| {
            let latest = versions.get(&m.full_name)?.first()?.clone();
            if !is_newer(&latest, &m.version) {
                return None;
            }
            Some(ModUpdate {
                full_name: m.full_name,
                name: m.name,
                installed: m.version,
                latest,
            })
        })
        .collect())
}

/// True if version `a` comes after `b` ("1.10.0" after "1.9.2"). Thunderstore
/// versions are three numbers; anything else counts as newer only if it differs.
fn is_newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| {
        v.split('.')
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()
    };
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a > b,
        _ => a != b,
    }
}

// --- Appearance ---

/// The look the user picked: "light", "dark", or none to follow the system.
#[tauri::command]
fn get_theme(app: AppHandle) -> Option<String> {
    settings::load(&app).theme
}

#[tauri::command]
fn set_theme(app: AppHandle, theme: Option<String>) -> Result<(), String> {
    let theme = theme.filter(|t| t == "light" || t == "dark");
    let mut saved = settings::load(&app);
    saved.theme = theme.clone();
    settings::save(&app, &saved)?;
    apply_theme(&app, theme.as_deref());
    Ok(())
}

/// Gives the window the theme: its title bar, the page's light/dark preference,
/// and the color shown before the page draws.
fn apply_theme(app: &AppHandle, theme: Option<&str>) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let theme = match theme {
        Some("light") => Some(tauri::Theme::Light),
        Some("dark") => Some(tauri::Theme::Dark),
        _ => None,
    };
    let _ = window.set_theme(theme);
    let dark = theme.or_else(|| window.theme().ok()) != Some(tauri::Theme::Light);
    let color = if dark {
        tauri::window::Color(31, 31, 31, 255)
    } else {
        tauri::window::Color(243, 243, 243, 255)
    };
    let _ = window.set_background_color(Some(color));
}

/// Installs a mod and what it needs into the active profile: the latest version,
/// or `version`. Also updates (or switches the version of) an installed mod.
#[tauri::command]
async fn install_mod(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    full_name: String,
    version: Option<String>,
) -> Result<Vec<InstalledMod>, String> {
    let _busy = busy.claim()?;
    let mut profile = Profile::active(&app)?;
    let wanted = [package_ref(full_name, version)];
    install::install(&app, &catalog, &mut profile, &wanted).await?;
    Ok(profile.mods())
}

#[tauri::command]
fn uninstall_mod(
    app: AppHandle,
    busy: State<'_, Busy>,
    full_name: String,
) -> Result<Vec<InstalledMod>, String> {
    let _busy = busy.claim()?;
    let mut profile = Profile::active(&app)?;
    profile.uninstall(&full_name)?;
    Ok(profile.mods())
}

/// Installs a modpack into a new profile named after it, and switches to that profile.
#[tauri::command]
async fn install_modpack(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    full_name: String,
    version: Option<String>,
) -> Result<ProfilesView, String> {
    let _busy = busy.claim()?;
    let title = catalog.display_name(&full_name).await?;
    let name = profiles::create(&app, &profiles::unused_name(&app, &title)?)?;
    profiles::set_active(&app, &name)?;
    let mut profile = Profile::open(&app, &name)?;
    let wanted = [package_ref(full_name, version)];
    install::install(&app, &catalog, &mut profile, &wanted).await?;
    profiles::list(&app)
}

/// A share code for a profile: its name and exact mod versions.
#[tauri::command]
fn share_profile(app: AppHandle, name: String) -> Result<String, String> {
    let profile = Profile::open(&app, &name)?;
    let mods = profile.mod_refs();
    if mods
        .iter()
        .all(|m| profiles::is_loader(thunderstore::split_ref(m).0))
    {
        return Err("This profile has no mods to share yet.".to_owned());
    }
    Ok(sharing::encode(&sharing::SharedProfile {
        name: profile.name,
        mods,
    }))
}

/// Recreates a shared profile from its code, as a new profile, and switches to it.
#[tauri::command]
async fn import_profile(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    code: String,
) -> Result<ProfilesView, String> {
    let shared = sharing::decode(&code)?;
    let _busy = busy.claim()?;
    let name = profiles::create(&app, &profiles::unused_name(&app, &shared.name)?)?;
    profiles::set_active(&app, &name)?;
    let mut profile = Profile::open(&app, &name)?;
    install::install(&app, &catalog, &mut profile, &shared.mods).await?;
    profiles::list(&app)
}

// --- Making mods (the Create page) ---

/// Debugging mods for testing: DebugMod, Configuration Manager and a Unity Explorer.
const DEV_KIT: [&str; 3] = [
    "hk_speedrunning-DebugMod",
    "jakobhellermann-BepInExConfigurationManager",
    "Yukikaco-Cinematic_Unity_Explorer",
];

/// Whether a .NET SDK new enough for the mod template is available.
#[tauri::command]
async fn modding_status(app: AppHandle) -> Result<dotnet::SdkStatus, String> {
    spawn_blocking(move || dotnet::status(&app))
        .await
        .map_err(|e| e.to_string())
}

/// Downloads the .NET SDK into the launcher's folder (progress: "setup-progress").
#[tauri::command]
async fn setup_modding(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
) -> Result<dotnet::SdkStatus, String> {
    let _busy = busy.claim()?;
    dotnet::install(&app, catalog.client()).await?;
    spawn_blocking(move || dotnet::status(&app))
        .await
        .map_err(|e| e.to_string())
}

fn sdk(app: &AppHandle) -> Result<dotnet::Sdk, String> {
    dotnet::find(app).ok_or_else(|| "Set up modding first (on the Create page).".to_owned())
}

/// Sends .NET's output to the UI line by line, as "dotnet-output".
fn send_output(app: &AppHandle, line: String) {
    let _ = app.emit("dotnet-output", line);
}

#[tauri::command]
async fn list_projects(app: AppHandle) -> Result<Vec<ProjectInfo>, String> {
    spawn_blocking(move || projects::list(&app))
        .await
        .map_err(|e| e.to_string())?
}

/// Creates a mod project (C# from the official template, or Lua), plus its "(dev)"
/// test profile.
#[tauri::command]
async fn create_project(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    request: NewProject,
) -> Result<ProjectInfo, String> {
    let _busy = busy.claim()?;
    request.validate(&app)?;
    // Script mods (Lua, Python) have nothing to compile, so they don't need .NET.
    let script = request.script();
    let sdk = if script.is_some() {
        None
    } else {
        Some(sdk(&app)?)
    };
    let mut dev = profiles::open_or_create(&app, &projects::dev_profile_name(request.name()))?;
    if !dev.has_loader() {
        install::install(&app, &catalog, &mut dev, &[]).await?;
    }
    let dev_dir = dev.dir.clone();
    spawn_blocking(move || match (script, sdk) {
        (Some(language), _) => projects::create_script(&app, request, language),
        (None, Some(sdk)) => projects::create(&app, &sdk, request, &dev_dir, &|line| {
            send_output(&app, line)
        }),
        (None, None) => Err("The .NET SDK is missing.".to_owned()),
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn project_files(app: AppHandle, id: String) -> Result<Vec<projects::FileEntry>, String> {
    spawn_blocking(move || Ok(projects::files(&projects::dir(&app, &id)?)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn read_project_file(app: AppHandle, id: String, path: String) -> Result<FileContent, String> {
    projects::read_file(&projects::dir(&app, &id)?, &path)
}

/// Saves a file. For a script mod (Lua, Python), also copies it into the test profile,
/// where the running game picks it up; for a Rust mod installed there, builds it in the
/// background and sends the build ("rust-built" says how it went). Returns whether the
/// change is on its way to the game.
#[tauri::command]
fn write_project_file(
    app: AppHandle,
    intel: State<'_, CodeIntel>,
    id: String,
    path: String,
    text: String,
) -> Result<bool, String> {
    let dir = projects::dir(&app, &id)?;
    projects::write_file(&dir, &path, &text)?;
    let Ok(info) = projects::info(&dir) else {
        return Ok(false);
    };
    let Some(language) = info.script() else {
        return Ok(false);
    };
    let Ok(profile) = Profile::open(&app, &info.dev_profile) else {
        return Ok(false);
    };
    if language == Language::Rust {
        if path.ends_with(".rs") {
            intel.saved(&id, &path, &text);
        }
        let source = path.ends_with(".rs") || path == "Cargo.toml" || path.starts_with("assets/");
        let installed = profile
            .dir
            .join("BepInEx")
            .join("plugins")
            .join(info.installed_as())
            .join(rust::WASM)
            .is_file();
        if source && installed {
            hot_build(app, id);
            return Ok(true);
        }
        return Ok(false);
    }
    Ok(language.mirror(&profile.dir, &info.installed_as(), &path, &text))
}

/// Rust mods being built for the running game: whether to build again after (a save
/// came in during the build).
#[derive(Default)]
struct HotBuilds(std::sync::Mutex<std::collections::HashMap<String, bool>>);

/// Sent as "rust-built" when a build for the running game is done.
#[derive(Clone, serde::Serialize)]
struct RustBuilt {
    project: String,
    success: bool,
    /// The build went into the test profile (the game starts the mod again with it).
    sent: bool,
    message: String,
    problems: Vec<projects::Problem>,
}

/// Builds a Rust mod in the background and sends the build to its test profile; saves
/// during a build make one more build after it.
fn hot_build(app: AppHandle, id: String) {
    {
        let builds = app.state::<HotBuilds>();
        let mut running = builds.0.lock().expect("lock");
        if let Some(again) = running.get_mut(&id) {
            *again = true;
            return;
        }
        running.insert(id.clone(), false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        loop {
            let built = build_for_game(&app, &id);
            let _ = app.emit("rust-built", built);
            let builds = app.state::<HotBuilds>();
            let mut running = builds.0.lock().expect("lock");
            if running.get(&id) == Some(&true) {
                running.insert(id.clone(), false);
                continue;
            }
            running.remove(&id);
            break;
        }
    });
}

fn build_for_game(app: &AppHandle, id: &str) -> RustBuilt {
    let failed = |message: String, problems| RustBuilt {
        project: id.to_owned(),
        success: false,
        sent: false,
        message,
        problems,
    };
    let Ok(dir) = projects::dir(app, id) else {
        return failed("The project is gone.".to_owned(), Vec::new());
    };
    let Ok(info) = projects::info(&dir) else {
        return failed("The project is gone.".to_owned(), Vec::new());
    };
    let Some(toolchain) = rust::find(app) else {
        return failed(
            "Rust isn't set up: see the Create page.".to_owned(),
            Vec::new(),
        );
    };
    send_output(app, "Building the saved change for the game…".to_owned());
    match rust::build(&toolchain, &dir, &|line| send_output(app, line)) {
        Ok(built) => {
            let problems = projects::cargo_problems(built.problems);
            let errors = problems.iter().filter(|p| p.is_error()).count();
            match built.wasm.filter(|_| built.success) {
                Some(wasm) => {
                    let sent = Profile::open(app, &info.dev_profile)
                        .is_ok_and(|p| rust::send_build(&p.dir, &info.installed_as(), &wasm));
                    send_output(app, "Built and sent to the game.".to_owned());
                    RustBuilt {
                        project: id.to_owned(),
                        success: true,
                        sent,
                        message: if sent {
                            "Built. The game starts the mod again with it.".to_owned()
                        } else {
                            "Built.".to_owned()
                        },
                        problems,
                    }
                }
                None => failed(
                    match errors {
                        0 => "The build failed. See Output for details.".to_owned(),
                        1 => "The build failed with 1 error. See Problems.".to_owned(),
                        n => format!("The build failed with {n} errors. See Problems."),
                    },
                    problems,
                ),
            }
        }
        Err(e) => failed(e, Vec::new()),
    }
}

/// Whether Rust can build mods here, and what it lacks.
#[tauri::command]
async fn rust_status(app: AppHandle) -> Result<rust::RustStatus, String> {
    spawn_blocking(move || rust::status(&app))
        .await
        .map_err(|e| e.to_string())
}

/// Gets Rust ready for mods: installs the launcher's own copy (rustup, into its folder)
/// when the PC has none, or adds what the PC's lacks (the WebAssembly target and
/// rust-analyzer). What rustup says comes as "rust-setup" events.
#[tauri::command]
async fn setup_rust(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
) -> Result<rust::RustStatus, String> {
    let _busy = busy.claim()?;
    match rust::find(&app) {
        Some(toolchain) => {
            let app = app.clone();
            spawn_blocking(move || rust::add_parts(&app, &toolchain))
                .await
                .map_err(|e| e.to_string())??;
        }
        None => rust::install(&app, catalog.client()).await?,
    }
    spawn_blocking(move || rust::status(&app))
        .await
        .map_err(|e| e.to_string())
}

/// Creates a file in the project (a class skeleton for .cs files); returns its path.
#[tauri::command]
fn new_project_file(app: AppHandle, id: String, path: String) -> Result<String, String> {
    let dir = projects::dir(&app, &id)?;
    projects::new_file(&dir, &path, &id)
}

/// Builds the mod (for Lua and Python: checks the scripts and packs them; Rust: Cargo).
/// Output streams as "dotnet-output" events.
#[tauri::command]
async fn build_project(app: AppHandle, id: String) -> Result<BuildResult, String> {
    let dir = projects::dir(&app, &id)?;
    let language = projects::info(&dir)?.script();
    if language == Some(Language::Rust) {
        let toolchain = rust::find(&app)
            .ok_or("Set up Rust first: on the Create page, choose Rust for a new mod.")?;
        return spawn_blocking(move || {
            projects::build_rust(&toolchain, &dir, &|line| send_output(&app, line))
        })
        .await
        .map_err(|e| e.to_string());
    }
    if let Some(language) = language {
        return spawn_blocking(move || {
            projects::build_script(&dir, language, &|line| send_output(&app, line))
        })
        .await
        .map_err(|e| e.to_string());
    }
    let sdk = sdk(&app)?;
    spawn_blocking(move || projects::build(&app, &sdk, &dir, &|line| send_output(&app, line)))
        .await
        .map_err(|e| e.to_string())
}

/// Installs the latest build into the project's "(dev)" profile, and with
/// `launch`, starts the game with it.
#[tauri::command]
async fn play_project(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    id: String,
    launch: bool,
) -> Result<String, String> {
    let _busy = busy.claim()?;
    let dir = projects::dir(&app, &id)?;
    let info = projects::info(&dir)?;
    let package = projects::newest_package(&dir).ok_or("Build the mod first.")?;
    let zip = std::fs::read(&package).map_err(|e| format!("Couldn't read the build: {e}"))?;
    let mut profile = profiles::open_or_create(&app, &info.dev_profile)?;
    // Script mods run on the launcher's copy of their runtime, so they can be tested
    // before it (or they) are on Thunderstore.
    let mut provided = Vec::new();
    if let Some(language) = info.script() {
        language.add_runtime(&profile.dir)?;
        provided.push(language.runtime());
    }
    let installed =
        install::install_package_file(&app, &catalog, &mut profile, zip, &info.team, &provided)
            .await?;
    let what = format!("{} v{}", installed.name, installed.version);
    if launch {
        // Test runs always bring the live editor: the workspace can look inside.
        start_with(&app, &profile, true)?;
        Ok(format!(
            "Starting the game with {what} (profile “{}”)…",
            profile.name
        ))
    } else {
        Ok(format!("Installed {what} in “{}”.", profile.name))
    }
}

/// Checks the project against Thunderstore's rules and previews its page.
#[tauri::command]
async fn publish_check(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    id: String,
) -> Result<PublishReport, String> {
    let dir = projects::dir(&app, &id)?;
    let versions = catalog
        .all_versions()
        .await
        .map_err(|e| format!("Couldn't check dependencies: {e}"))?;
    spawn_blocking(move || projects::check(&dir, &|name| versions.get(name).cloned()))
        .await
        .map_err(|e| e.to_string())?
}

/// Opens the project's folder (or its built packages) in Explorer.
#[tauri::command]
fn open_project_folder(app: AppHandle, id: String, packages: bool) -> Result<(), String> {
    let dir = projects::dir(&app, &id)?;
    let target = if packages {
        dir.join("thunderstore").join("dist")
    } else {
        dir
    };
    if !target.is_dir() {
        return Err("Nothing built yet. Click Build first.".to_owned());
    }
    app.opener()
        .open_path(target.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Adds the debugging mods to a profile (keeping any already there).
#[tauri::command]
async fn install_dev_kit(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    profile: String,
) -> Result<String, String> {
    let _busy = busy.claim()?;
    let mut profile = Profile::open(&app, &profile)?;
    let kit: Vec<String> = DEV_KIT.iter().map(|&m| m.to_owned()).collect();
    install::install_missing(&app, &catalog, &mut profile, &kit).await?;
    Ok(format!(
        "Added DebugMod, Configuration Manager and Unity Explorer to “{}”.",
        profile.name
    ))
}

// --- Mod settings and the game log (any profile; the active one by default) ---

fn profile_dir(app: &AppHandle, profile: Option<String>) -> Result<PathBuf, String> {
    match profile {
        Some(name) => Profile::open(app, &name).map(|p| p.dir),
        None => Profile::active(app).map(|p| p.dir),
    }
}

#[tauri::command]
fn config_files(
    app: AppHandle,
    profile: Option<String>,
) -> Result<Vec<configs::ConfigSummary>, String> {
    Ok(configs::list(&profile_dir(&app, profile)?))
}

#[tauri::command]
fn read_config(
    app: AppHandle,
    profile: Option<String>,
    file: String,
) -> Result<configs::ConfigFile, String> {
    configs::read(&profile_dir(&app, profile)?, &file)
}

#[tauri::command]
fn save_config(
    app: AppHandle,
    profile: Option<String>,
    file: String,
    changes: Vec<configs::Change>,
) -> Result<configs::ConfigFile, String> {
    configs::save(&profile_dir(&app, profile)?, &file, changes)
}

#[tauri::command]
fn read_config_text(
    app: AppHandle,
    profile: Option<String>,
    file: String,
) -> Result<FileContent, String> {
    configs::read_text(&profile_dir(&app, profile)?, &file)
}

#[tauri::command]
fn write_config_text(
    app: AppHandle,
    profile: Option<String>,
    file: String,
    text: String,
) -> Result<(), String> {
    configs::write_text(&profile_dir(&app, profile)?, &file, &text)
}

/// What the game's log gained since `offset`.
#[tauri::command]
fn read_log(
    app: AppHandle,
    profile: Option<String>,
    offset: u64,
) -> Result<logs::LogChunk, String> {
    Ok(logs::read(&profile_dir(&app, profile)?, offset))
}

// --- Code suggestions in the editor (code_intel.rs) ---

/// Starts code suggestions for a project (installing them the first time).
/// Progress comes as "code-status" events; errors as you type as "code-diagnostics".
#[tauri::command]
async fn code_start(app: AppHandle, intel: State<'_, CodeIntel>, id: String) -> Result<(), String> {
    let dir = projects::dir(&app, &id)?;
    let language = projects::info(&dir)?.script();
    if language == Some(Language::Rust) {
        // The project's copy of the toto crate, as this launcher has it.
        rust::write_api(&dir)?;
        // rust-analyzer for Rust itself; the game's classes for names in strings.
        let (app2, id2) = (app.clone(), id.clone());
        spawn_blocking(move || {
            let _ = script_symbols(&app2, &id2, Language::Rust);
        });
        return intel.start(&app, &id, dir, true).await;
    }
    if let Some(language) = language {
        intel.stop();
        code_intel::script_ready(&app, &id, language);
        // Read the game's classes now (megabytes), so the first suggestion doesn't wait.
        spawn_blocking(move || {
            let _ = script_symbols(&app, &id, language);
        });
        return Ok(());
    }
    intel.start(&app, &id, dir, false).await
}

#[tauri::command]
fn code_stop(intel: State<'_, CodeIntel>) {
    intel.stop();
}

/// Suggestions at a position (0-based line, UTF-16 column); None while unavailable.
// The UI passes each argument by name, so they can't be grouped.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn code_complete(
    app: AppHandle,
    intel: State<'_, CodeIntel>,
    id: String,
    path: String,
    text: String,
    line: u32,
    character: u32,
    invoked: bool,
) -> Result<Option<Vec<code_intel::Suggestion>>, String> {
    if path.ends_with(".rs") {
        // The game's names inside strings; rust-analyzer for the rest.
        let (app2, id2) = (app.clone(), id.clone());
        let symbols = spawn_blocking(move || script_symbols(&app2, &id2, Language::Rust))
            .await
            .map_err(|e| e.to_string())?;
        if let Some(list) = rust::complete(&text, line, character, symbols.as_deref()) {
            return Ok(Some(code_intel::script_suggestions(list)));
        }
        let answer = intel
            .complete(&id, &path, &text, line, character, invoked)
            .await?;
        if answer.is_some() {
            return Ok(answer);
        }
        // No rust-analyzer: the toto crate's main functions.
        let word = scripts::split_at(&text, line, character)
            .map(|(_, before)| {
                before
                    .chars()
                    .rev()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            })
            .unwrap_or_default();
        return Ok(Some(code_intel::script_suggestions(rust::general(&word))));
    }
    if let Some(language) = Language::of_file(&path) {
        let symbols = spawn_blocking(move || script_symbols(&app, &id, language))
            .await
            .map_err(|e| e.to_string())?;
        return Ok(language
            .complete(&text, line, character, symbols.as_deref())
            .map(code_intel::script_suggestions));
    }
    intel
        .complete(&id, &path, &text, line, character, invoked)
        .await
}

/// A suggestion's signature and documentation.
#[tauri::command]
async fn code_details(
    intel: State<'_, CodeIntel>,
    id: String,
    key: String,
) -> Result<Option<String>, String> {
    if let Some(doc) = key.strip_prefix(code_intel::SCRIPT_DOC) {
        return Ok(Some(doc.to_owned()));
    }
    intel.details(&id, &key).await
}

/// The game's classes as a runtime listed them (it does while one of its mods is tested):
/// from the project's test profile, or else the newest any profile has. Both runtimes
/// list the same classes, so the other's list does when this one's isn't there yet.
fn script_symbols(app: &AppHandle, id: &str, language: Language) -> Option<Arc<scripts::Symbols>> {
    let root = profiles::root(app).ok()?;
    let dev = projects::dir(app, id)
        .ok()
        .and_then(|dir| projects::info(&dir).ok())
        .map(|info| root.join(info.dev_profile));
    let files = std::iter::once(language)
        .chain(Language::ALL.into_iter().filter(|l| *l != language))
        .map(Language::symbols_file);
    for file in files {
        let in_profile = |dir: &Path| dir.join("BepInEx").join(file);
        let path = dev
            .as_deref()
            .map(in_profile)
            .filter(|path| path.is_file())
            .or_else(|| {
                std::fs::read_dir(&root)
                    .ok()?
                    .flatten()
                    .map(|entry| in_profile(&entry.path()))
                    .filter(|path| path.is_file())
                    .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok())
            });
        if let Some(path) = path {
            return scripts::symbols(&path);
        }
    }
    None
}

/// The file's current text, so errors show while typing.
#[tauri::command]
fn code_update(
    app: AppHandle,
    intel: State<'_, CodeIntel>,
    id: String,
    path: String,
    text: String,
) -> Result<(), String> {
    if let Some(language) = Language::of_file(&path).filter(|l| !l.compiled()) {
        code_intel::script_check(&app, &id, &path, &text, language);
        return Ok(());
    }
    intel.update(&id, &path, &text)
}

// --- Live editor (live.rs, live_edits.rs; the game side is in bridge/) ---

/// The editor's copy of the game this launcher started (editing.rs): its process id, and
/// the game's screen settings to put back when it goes.
#[derive(Default)]
struct EditingCopy(std::sync::Mutex<Option<(u32, Arc<editing::ScreenSettings>)>>);

/// Starts the editor's copy of the game (the live editor's Local view): a copy of the
/// game out of sight, with only BepInEx and the live editor (the editor profile), that
/// shows any room and the mod's kept changes (editing.rs, bridge/ViewMode.cs). The
/// workspace starts it when a mod project opens and stops it when it closes.
#[tauri::command]
async fn start_local_copy(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    editing_copy: State<'_, EditingCopy>,
) -> Result<String, String> {
    let _busy = busy.claim()?;
    let running = {
        let app = app.clone();
        spawn_blocking(move || local_copy_pid(&app))
            .await
            .map_err(|e| e.to_string())?
    };
    if running.is_some() {
        return Ok("The editor's copy of the game is already running.".to_owned());
    }
    let mut profile = Profile::editor(&app)?;
    if !profile.has_loader() {
        install::install(&app, &catalog, &mut profile, &[]).await?;
    }
    let (store, game_dir) = game_to_launch(&app)?;
    launch::prepare_game_folder(store, &game_dir, &profile.dir)?;
    live::add_plugin(&profile.dir).map_err(|e| {
        format!("{e} Close every copy of the game, then try again: the live editor needs updating.")
    })?;
    live::clear_view_connection(&profile.dir);
    let guard_dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    let settings = Arc::new(editing::ScreenSettings::save());
    let (mut child, boot) = editing::start(store, &game_dir, &profile, &guard_dir)?;
    let pid = child.id();
    *editing_copy.0.lock().expect("lock") = Some((pid, settings.clone()));
    let view_file = profile.dir.join("BepInEx").join("live-view.json");
    let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    std::thread::spawn({
        let gone = gone.clone();
        move || {
            // Unity reads boot.config as it starts: then the original goes back.
            std::thread::sleep(std::time::Duration::from_secs(8));
            if let Some(boot) = boot {
                boot.restore();
            }
            // Once it's up, it has saved its window as the screen settings: put the
            // game's back, and again when it quits.
            for _ in 0..60 {
                if view_file.is_file() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
            settings.restore();
            let _ = child.wait();
            gone.store(true, std::sync::atomic::Ordering::Relaxed);
            settings.restore();
        }
    });
    std::thread::spawn(move || watch_editing_copy(&app, pid, &gone));
    Ok("Opening the editor's copy of the game…".to_owned())
}

/// Closes the editor's copy of the game (the mod project closed).
#[tauri::command]
async fn stop_local_copy(
    app: AppHandle,
    live: State<'_, Live>,
    editing_copy: State<'_, EditingCopy>,
) -> Result<(), String> {
    live.disconnect_view();
    let started = editing_copy.0.lock().expect("lock").take();
    spawn_blocking(move || {
        if let Some(pid) = local_copy_pid(&app) {
            launch::stop(&[pid]);
        }
        if let Some((_, settings)) = started {
            settings.restore();
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// While the editor's copy runs: keeps its window out of sight (often until it has
/// opened, then every few moments).
fn watch_editing_copy(app: &AppHandle, pid: u32, gone: &std::sync::atomic::AtomicBool) {
    use std::time::{Duration, Instant};
    let mut seen = false;
    let mut checked = Instant::now();
    while !gone.load(std::sync::atomic::Ordering::Relaxed) {
        seen |= editing::keep_out_of_sight(pid);
        if checked.elapsed() >= Duration::from_secs(2) {
            checked = Instant::now();
            if !running_game(app).1.contains(&pid) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(if seen { 250 } else { 5 }));
    }
}

/// Where the live editor's two copies are: whether the editor's copy (Local) runs and is
/// connected (connecting to it once it has opened), where it is, and whether the played
/// copy (Remote) is connected.
#[tauri::command]
async fn local_status(app: AppHandle, live: State<'_, Live>) -> Result<serde_json::Value, String> {
    let running = {
        let app = app.clone();
        spawn_blocking(move || local_copy_pid(&app).is_some())
            .await
            .map_err(|e| e.to_string())?
    };
    if running
        && !live.connected().0
        && let Ok(profile) = Profile::editor(&app)
    {
        live.connect_view(&app, &profile.dir).await;
    }
    let (local, remote) = live.connected();
    let state = if local {
        live.local_state().await
    } else {
        None
    };
    // Where the player is, to frame their view in the editor's copy.
    let player = if remote {
        live.remote_state().await
    } else {
        None
    };
    Ok(serde_json::json!({
        "running": running,
        "local": local,
        "remote": remote,
        "state": state,
        "player": player,
    }))
}

/// Takes the editor's copy to the player's room (camera included).
#[tauri::command]
async fn local_to_player(live: State<'_, Live>) -> Result<serde_json::Value, String> {
    live.to_player().await
}

/// Connects to the game started with `profile`, if it runs the live editor.
#[tauri::command]
async fn live_connect(
    app: AppHandle,
    live: State<'_, Live>,
    profile: String,
) -> Result<serde_json::Value, String> {
    // A mod's test profile only exists after its first test run.
    let dir = Profile::open(&app, &profile)
        .map_err(|_| live::NOT_RUNNING.to_owned())?
        .dir;
    live.connect(&app, &profile, &dir).await
}

#[tauri::command]
fn live_disconnect(live: State<'_, Live>) {
    live.disconnect();
}

/// What the app ships and under which licenses (the Settings page's list).
#[tauri::command]
fn licenses() -> &'static [licenses::Notice] {
    licenses::NOTICES
}

/// One license's full text.
#[tauri::command]
fn license_text(id: String) -> Result<&'static str, String> {
    licenses::text(&id).ok_or_else(|| format!("No license called “{id}”."))
}

/// Asks the game's live editor something; see bridge/Commands.cs for what it knows.
/// `copy` is the copy the live editor shows (Local when not said).
#[tauri::command]
async fn live_request(
    live: State<'_, Live>,
    cmd: String,
    args: serde_json::Value,
    copy: Option<live::GameCopy>,
) -> Result<serde_json::Value, String> {
    if cmd == "hello" || cmd == "frame" || cmd == "stream" {
        return Err(format!("“{cmd}” isn't asked this way."));
    }
    live.request(copy, &cmd, args).await
}

/// Runs a line of Lua in the game (the Lua console), written the way the runtime reads
/// it (Lua 5.4 → 5.2, see lua.rs). Returns what it printed and gave back.
#[tauri::command]
async fn lua_console(live: State<'_, Live>, code: String) -> Result<serde_json::Value, String> {
    // A bare expression ("7 // 2") isn't a whole script: the runtime shows its value.
    let converted = lua::to_runtime(&code)
        .or_else(|_| lua::to_runtime(&format!("return {code}")))
        .unwrap_or(code);
    live.request(None, "lua", serde_json::json!({ "code": converted }))
        .await
}

/// Runs Python in the game (the Python console). Returns what it printed and gave back.
#[tauri::command]
async fn python_console(live: State<'_, Live>, code: String) -> Result<serde_json::Value, String> {
    live.request(None, "python", serde_json::json!({ "code": code }))
        .await
}

/// A picture of the game for the viewport, as raw bytes: the header's length
/// (4 bytes, little-endian), the JSON header (sizes, selection box), then a JPEG.
#[tauri::command]
async fn live_frame(
    live: State<'_, Live>,
    width: u32,
    select: Option<i64>,
    copy: live::GameCopy,
) -> Result<tauri::ipc::Response, String> {
    live.frame(copy, width.clamp(64, 2560), select)
        .await
        .map(tauri::ipc::Response::new)
}

fn project_for_edits(app: &AppHandle, id: &str) -> Result<(PathBuf, live_edits::ModInfo), String> {
    let dir = projects::dir(app, id)?;
    let info = projects::info(&dir)?;
    let mod_info = live_edits::mod_info(
        &dir,
        &info.id,
        &info.name,
        &info.version,
        &info.team,
        info.script(),
    );
    Ok((dir, mod_info))
}

/// The changes a project keeps from the live editor.
#[tauri::command]
fn live_edits(app: AppHandle, id: String) -> Result<EditsView, String> {
    Ok(live_edits::view(&projects::dir(&app, &id)?))
}

#[tauri::command]
fn live_record(app: AppHandle, id: String, edit: Edit) -> Result<EditsView, String> {
    let (dir, info) = project_for_edits(&app, &id)?;
    live_edits::record(&dir, &info, edit)
}

#[tauri::command]
fn live_forget(app: AppHandle, id: String, index: usize) -> Result<EditsView, String> {
    let (dir, info) = project_for_edits(&app, &id)?;
    live_edits::forget(&dir, &info, index)
}

#[tauri::command]
fn live_forget_object(app: AppHandle, id: String, target: Target) -> Result<EditsView, String> {
    let (dir, info) = project_for_edits(&app, &id)?;
    live_edits::forget_object(&dir, &info, &target)
}

#[tauri::command]
fn live_renamed(
    app: AppHandle,
    id: String,
    from: Target,
    to_path: String,
    name: String,
) -> Result<EditsView, String> {
    let (dir, info) = project_for_edits(&app, &id)?;
    live_edits::renamed(&dir, &info, &from, &to_path, &name)
}

/// Attaches a new script to an object (the live editor's Attach Script).
#[tauri::command]
fn live_attach(
    app: AppHandle,
    id: String,
    target: Target,
    object: String,
) -> Result<live_edits::Attached, String> {
    let (dir, info) = project_for_edits(&app, &id)?;
    live_edits::attach(&dir, &info, target, &object)
}

#[tauri::command]
fn live_keep(app: AppHandle, id: String, index: usize, keep: bool) -> Result<EditsView, String> {
    let (dir, info) = project_for_edits(&app, &id)?;
    live_edits::set_keep(&dir, &info, index, keep)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut context = tauri::generate_context!();
    // The app has no icon yet. Windows shows its default program icon for the empty
    // icon.ico; elsewhere the build needs a picture, so this skips the blank one.
    #[cfg(not(windows))]
    context.set_default_window_icon(None);
    // First, before anything makes the new data folders.
    if !migrate::move_old_data(&context.config().identifier) {
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(external_links())
        .manage(Catalog::new())
        .manage(Busy::default())
        .manage(CodeIntel::default())
        .manage(HotBuilds::default())
        .manage(EditingCopy::default())
        .manage(Live::default())
        .invoke_handler(tauri::generate_handler![
            app_version,
            get_game,
            detect_games,
            set_game,
            pick_game_folder,
            open_game_folder,
            launch_game,
            game_running,
            close_game,
            code_start,
            code_stop,
            code_complete,
            code_details,
            code_update,
            live_connect,
            live_disconnect,
            start_local_copy,
            stop_local_copy,
            local_status,
            local_to_player,
            licenses,
            license_text,
            live_request,
            lua_console,
            python_console,
            rust_status,
            setup_rust,
            live_frame,
            live_edits,
            live_record,
            live_forget,
            live_forget_object,
            live_renamed,
            live_keep,
            live_attach,
            search_mods,
            mod_details,
            mod_readme,
            get_profiles,
            create_profile,
            switch_profile,
            reorder_profiles,
            delete_profile,
            installed_mods,
            mod_updates,
            get_theme,
            set_theme,
            install_mod,
            uninstall_mod,
            install_modpack,
            share_profile,
            import_profile,
            modding_status,
            setup_modding,
            list_projects,
            create_project,
            project_files,
            read_project_file,
            write_project_file,
            new_project_file,
            build_project,
            play_project,
            publish_check,
            open_project_folder,
            install_dev_kit,
            config_files,
            read_config,
            save_config,
            read_config_text,
            write_config_text,
            read_log,
        ])
        .setup(|app| {
            let app = app.handle().clone();
            // A second copy of the game started just before a crash: its boot.config.
            if let Ok(dir) = app.path().app_local_data_dir() {
                editing::restore_after_crash(&dir);
            }
            apply_theme(&app, settings::load(&app).theme.as_deref());
            std::thread::spawn(move || migrate::repoint_projects(&app));
            Ok(())
        })
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| {
            // Don't leave the code-suggestions server running after the launcher closes.
            if let tauri::RunEvent::Exit = event {
                app.state::<CodeIntel>().stop();
                // The editor's copy of the game is the launcher's tool: it goes with it,
                // and the game's screen settings come back.
                let left = app.state::<EditingCopy>().0.lock().expect("lock").take();
                if let Some((pid, settings)) = left {
                    if running_game(app).1.contains(&pid) {
                        launch::stop(&[pid]);
                    }
                    settings.restore();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions_by_number() {
        assert!(is_newer("1.10.0", "1.9.2"));
        assert!(is_newer("2.0.0", "1.99.99"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        // An installed version newer than Thunderstore's latest isn't an update.
        assert!(!is_newer("1.0.0", "1.0.1"));
        // Not three numbers: any difference counts.
        assert!(is_newer("1.0.0-beta", "1.0.0"));
    }
}
