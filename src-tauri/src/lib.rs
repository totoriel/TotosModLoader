// Backend commands live here; the UI calls them through `src/ipc.rs`.
// See https://tauri.app/develop/calling-rust/

mod code_intel;
mod configs;
mod dotnet;
mod game;
mod install;
mod launch;
mod live;
mod live_edits;
mod logs;
mod markdown;
mod migrate;
mod profiles;
mod projects;
mod settings;
mod sharing;
mod thunderstore;

use std::path::{Path, PathBuf};

use code_intel::CodeIntel;
use game::{GameInstall, Store};
use live::Live;
use live_edits::{Edit, EditsView, Target};
use profiles::{InstalledMod, Profile, ProfilesView};
use projects::{BuildResult, FileContent, NewProject, ProjectInfo, PublishReport};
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
        return launch::start(store, &game_dir, None);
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

/// Whether the game is running right now.
#[tauri::command]
async fn game_running(app: AppHandle) -> Result<bool, String> {
    spawn_blocking(move || !running_game(&app).1.is_empty())
        .await
        .map_err(|e| e.to_string())
}

/// Closes the running game (before rebuilding a mod it has loaded, for example).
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

/// Closes the game if it's running, and waits until it has.
async fn close_running_game(app: &AppHandle) -> Result<(), String> {
    let app = app.clone();
    let store = spawn_blocking(move || {
        let (store, pids) = running_game(&app);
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
/// and with the live editor when `live`.
fn start_with(app: &AppHandle, profile: &Profile, live: bool) -> Result<(), String> {
    let (store, game_dir) = game_to_launch(app)?;
    launch::prepare_game_folder(store, &game_dir, &profile.dir)?;
    live::clear_connection(&profile.dir);
    if live {
        live::add_plugin(&profile.dir)?;
    } else {
        live::remove_plugin(&profile.dir);
    }
    launch::start(store, &game_dir, Some(profile))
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

/// Creates a mod project from the official template, plus its "(dev)" test profile.
#[tauri::command]
async fn create_project(
    app: AppHandle,
    catalog: State<'_, Catalog>,
    busy: State<'_, Busy>,
    request: NewProject,
) -> Result<ProjectInfo, String> {
    let _busy = busy.claim()?;
    request.validate(&app)?;
    let sdk = sdk(&app)?;
    let mut dev = profiles::open_or_create(&app, &projects::dev_profile_name(request.name()))?;
    if !dev.has_loader() {
        install::install(&app, &catalog, &mut dev, &[]).await?;
    }
    let dev_dir = dev.dir.clone();
    spawn_blocking(move || {
        projects::create(&app, &sdk, request, &dev_dir, &|line| {
            send_output(&app, line)
        })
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

#[tauri::command]
fn write_project_file(
    app: AppHandle,
    id: String,
    path: String,
    text: String,
) -> Result<(), String> {
    projects::write_file(&projects::dir(&app, &id)?, &path, &text)
}

/// Creates a file in the project (a class skeleton for .cs files); returns its path.
#[tauri::command]
fn new_project_file(app: AppHandle, id: String, path: String) -> Result<String, String> {
    let dir = projects::dir(&app, &id)?;
    projects::new_file(&dir, &path, &id)
}

/// Builds the mod. Output streams as "dotnet-output" events.
#[tauri::command]
async fn build_project(app: AppHandle, id: String) -> Result<BuildResult, String> {
    let sdk = sdk(&app)?;
    let dir = projects::dir(&app, &id)?;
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
    let installed =
        install::install_package_file(&app, &catalog, &mut profile, zip, &info.team).await?;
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
    intel.start(&app, &id, dir).await
}

#[tauri::command]
fn code_stop(intel: State<'_, CodeIntel>) {
    intel.stop();
}

/// Suggestions at a position (0-based line, UTF-16 column); None while unavailable.
#[tauri::command]
async fn code_complete(
    intel: State<'_, CodeIntel>,
    id: String,
    path: String,
    text: String,
    line: u32,
    character: u32,
    invoked: bool,
) -> Result<Option<Vec<code_intel::Suggestion>>, String> {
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
    intel.details(&id, &key).await
}

/// The file's current text, so errors show while typing.
#[tauri::command]
fn code_update(
    intel: State<'_, CodeIntel>,
    id: String,
    path: String,
    text: String,
) -> Result<(), String> {
    intel.update(&id, &path, &text)
}

// --- Live editor (live.rs, live_edits.rs; the game side is in bridge/) ---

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

/// Asks the game's live editor something; see bridge/Commands.cs for what it knows.
#[tauri::command]
async fn live_request(
    live: State<'_, Live>,
    cmd: String,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if cmd == "hello" || cmd == "frame" {
        return Err(format!("“{cmd}” isn't asked this way."));
    }
    live.request(&cmd, args).await
}

/// A picture of the game for the viewport, as raw bytes: the header's length
/// (4 bytes, little-endian), the JSON header (sizes, selection box), then a JPEG.
#[tauri::command]
async fn live_frame(
    live: State<'_, Live>,
    width: u32,
    select: Option<i64>,
) -> Result<tauri::ipc::Response, String> {
    live.frame(width.clamp(64, 2560), select)
        .await
        .map(tauri::ipc::Response::new)
}

fn project_for_edits(app: &AppHandle, id: &str) -> Result<(PathBuf, live_edits::ModInfo), String> {
    let dir = projects::dir(app, id)?;
    let info = projects::info(&dir)?;
    let mod_info = live_edits::mod_info(&dir, &info.id, &info.name, &info.version, &info.team);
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
            live_request,
            live_frame,
            live_edits,
            live_record,
            live_forget,
            live_forget_object,
            live_renamed,
            live_keep,
            search_mods,
            mod_details,
            mod_readme,
            get_profiles,
            create_profile,
            switch_profile,
            reorder_profiles,
            delete_profile,
            installed_mods,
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
            std::thread::spawn(move || migrate::repoint_projects(&app));
            Ok(())
        })
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| {
            // Don't leave the code-suggestions server running after the launcher closes.
            if let tauri::RunEvent::Exit = event {
                app.state::<CodeIntel>().stop();
            }
        });
}
