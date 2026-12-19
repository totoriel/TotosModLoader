//! Bridge to the Rust backend in `src-tauri`. Every backend call goes through [`invoke`].
//! The types below mirror the backend's (src-tauri/src); keep the two in sync.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    // `catch` turns a rejected promise (or a missing Tauri runtime, e.g. when the
    // page is opened in a normal browser) into an `Err` instead of a panic.
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    async fn tauri_invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;
}

/// Calls a `#[tauri::command]` in the backend and decodes its return value.
pub async fn invoke<A, R>(cmd: &str, args: &A) -> Result<R, String>
where
    A: Serialize + ?Sized,
    R: DeserializeOwned,
{
    let value = invoke_raw(cmd, args).await?;
    serde_wasm_bindgen::from_value(value).map_err(|e| e.to_string())
}

/// Like [`invoke`], but returns what the backend sent as is (e.g. an ArrayBuffer).
pub async fn invoke_raw<A>(cmd: &str, args: &A) -> Result<JsValue, String>
where
    A: Serialize + ?Sized,
{
    // JSON-compatible: maps become plain objects (not JS Maps, which Tauri would drop).
    let mut args = args
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| e.to_string())?;
    if args.is_null() || args.is_undefined() {
        args = js_sys::Object::new().into();
    }
    tauri_invoke(cmd, args)
        .await
        .map_err(|e| e.as_string().unwrap_or_else(|| format!("{e:?}")))
}

pub async fn app_version() -> Result<String, String> {
    invoke("app_version", &()).await
}

/// Opens a web page in the user's browser.
pub async fn open_url(url: &str) -> Result<(), String> {
    #[derive(Serialize)]
    struct Args<'a> {
        url: &'a str,
    }
    invoke("plugin:opener|open_url", &Args { url }).await
}

// --- Game folder (src-tauri/src/game.rs) ---

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Steam,
    Gog,
    Xbox,
    Manual,
}

impl Store {
    pub fn label(self) -> &'static str {
        match self {
            Store::Steam => "Steam",
            Store::Gog => "GOG",
            Store::Xbox => "Xbox app",
            Store::Manual => "Custom folder",
        }
    }
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct GameInstall {
    pub store: Store,
    pub path: String,
    pub bepinex: bool,
}

/// The install the launcher manages; detects one the first time.
pub async fn get_game() -> Result<Option<GameInstall>, String> {
    invoke("get_game", &()).await
}

/// Every install that detection finds.
pub async fn detect_games() -> Result<Vec<GameInstall>, String> {
    invoke("detect_games", &()).await
}

pub async fn set_game(path: &str) -> Result<GameInstall, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        path: &'a str,
    }
    invoke("set_game", &Args { path }).await
}

/// Opens a folder picker. `Ok(None)` if the user cancels.
pub async fn pick_game_folder() -> Result<Option<GameInstall>, String> {
    invoke("pick_game_folder", &()).await
}

pub async fn open_game_folder() -> Result<(), String> {
    invoke("open_game_folder", &()).await
}

// --- Mods from Thunderstore (src-tauri/src/thunderstore.rs) ---

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Downloads,
    Rating,
    Updated,
    Newest,
}

impl SortOrder {
    pub const ALL: [SortOrder; 4] = [
        SortOrder::Downloads,
        SortOrder::Rating,
        SortOrder::Updated,
        SortOrder::Newest,
    ];

    pub fn key(self) -> &'static str {
        match self {
            SortOrder::Downloads => "downloads",
            SortOrder::Rating => "rating",
            SortOrder::Updated => "updated",
            SortOrder::Newest => "newest",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortOrder::Downloads => "Most downloaded",
            SortOrder::Rating => "Most liked",
            SortOrder::Updated => "Recently updated",
            SortOrder::Newest => "Newest",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.key() == key)
            .unwrap_or(SortOrder::Downloads)
    }
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct ModSummary {
    pub full_name: String,
    pub name: String,
    pub owner: String,
    pub description: String,
    pub icon_url: String,
    pub version: String,
    pub downloads: u64,
    pub rating: u32,
    /// ISO 8601 timestamp.
    pub updated: String,
    pub categories: Vec<String>,
    pub page_url: String,
    pub is_modpack: bool,
    /// For modpacks: names of the mods it installs.
    pub contents: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Mods,
    Modpacks,
}

#[derive(Deserialize)]
pub struct SearchPage {
    pub total: usize,
    pub items: Vec<ModSummary>,
}

pub async fn search_mods(
    query: &str,
    kind: Kind,
    sort: SortOrder,
    offset: usize,
    limit: usize,
) -> Result<SearchPage, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        query: &'a str,
        kind: Kind,
        sort: SortOrder,
        offset: usize,
        limit: usize,
    }
    invoke(
        "search_mods",
        &Args {
            query,
            kind,
            sort,
            offset,
            limit,
        },
    )
    .await
}

// --- Profiles, installing and playing (src-tauri/src/profiles.rs, install.rs, lib.rs) ---

#[derive(Clone, PartialEq, Deserialize)]
pub struct InstalledMod {
    pub full_name: String,
    pub owner: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon_url: String,
    pub dependencies: Vec<String>,
    /// Built on this PC from the Create page, not from Thunderstore.
    #[serde(default)]
    pub local: bool,
}

impl InstalledMod {
    /// BepInEx itself, which every profile has.
    pub fn is_loader(&self) -> bool {
        is_loader(&self.full_name)
    }
}

/// True for BepInEx packs ("Owner-BepInExPack…"): every profile has its own.
pub fn is_loader(full_name: &str) -> bool {
    full_name
        .rsplit_once('-')
        .is_some_and(|(_, name)| name.starts_with("BepInExPack"))
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct ProfileInfo {
    pub name: String,
    /// Not counting the mod loader.
    pub mod_count: usize,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
pub struct ProfilesView {
    pub active: String,
    pub profiles: Vec<ProfileInfo>,
}

/// Sent by the backend before each download of an install.
#[derive(Clone, PartialEq, Deserialize)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub current: String,
}

/// Arguments for commands that take a `full_name` (Tauri expects camelCase keys).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FullName<'a> {
    full_name: &'a str,
}

#[derive(Serialize)]
struct Name<'a> {
    name: &'a str,
}

pub async fn get_profiles() -> Result<ProfilesView, String> {
    invoke("get_profiles", &()).await
}

pub async fn create_profile(name: &str) -> Result<ProfilesView, String> {
    invoke("create_profile", &Name { name }).await
}

pub async fn switch_profile(name: &str) -> Result<ProfilesView, String> {
    invoke("switch_profile", &Name { name }).await
}

/// Saves a new order for the profiles (all of their names, in the new order).
pub async fn reorder_profiles(names: &[String]) -> Result<ProfilesView, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        names: &'a [String],
    }
    invoke("reorder_profiles", &Args { names }).await
}

pub async fn delete_profile(name: &str) -> Result<ProfilesView, String> {
    invoke("delete_profile", &Name { name }).await
}

pub async fn installed_mods() -> Result<Vec<InstalledMod>, String> {
    invoke("installed_mods", &()).await
}

/// A mod in the active profile that Thunderstore has a newer version of.
#[derive(Clone, PartialEq, Deserialize)]
pub struct ModUpdate {
    pub full_name: String,
    pub name: String,
    pub installed: String,
    pub latest: String,
}

pub async fn mod_updates() -> Result<Vec<ModUpdate>, String> {
    invoke("mod_updates", &()).await
}

// --- Appearance ---

/// "light", "dark", or `None` to follow the system.
pub async fn get_theme() -> Option<String> {
    invoke("get_theme", &()).await.ok().flatten()
}

pub async fn set_theme(theme: Option<&str>) -> Result<(), String> {
    #[derive(Serialize)]
    struct Args<'a> {
        theme: Option<&'a str>,
    }
    invoke("set_theme", &Args { theme }).await
}

/// Arguments for installs: `version: None` means the latest.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallArgs<'a> {
    full_name: &'a str,
    version: Option<&'a str>,
}

/// Installs (or updates, or switches the version of) a mod in the active profile.
pub async fn install_mod(
    full_name: &str,
    version: Option<&str>,
) -> Result<Vec<InstalledMod>, String> {
    invoke("install_mod", &InstallArgs { full_name, version }).await
}

pub async fn uninstall_mod(full_name: &str) -> Result<Vec<InstalledMod>, String> {
    invoke("uninstall_mod", &FullName { full_name }).await
}

/// Installs a modpack into a new profile, which becomes the active one.
pub async fn install_modpack(
    full_name: &str,
    version: Option<&str>,
) -> Result<ProfilesView, String> {
    invoke("install_modpack", &InstallArgs { full_name, version }).await
}

// --- Mod pages (src-tauri/src/thunderstore.rs) ---

#[derive(Clone, PartialEq, Deserialize)]
pub struct ModDetails {
    #[serde(flatten)]
    pub summary: ModSummary,
    pub created: String,
    pub website_url: String,
    pub donation_link: Option<String>,
    pub deprecated: bool,
    /// Newest first.
    pub versions: Vec<VersionInfo>,
    /// What the newest version needs; for a modpack, the mods it installs.
    pub dependencies: Vec<DependencyInfo>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct VersionInfo {
    pub version: String,
    pub date: String,
    pub downloads: u64,
    pub file_size: u64,
    pub dependency_count: usize,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct DependencyInfo {
    pub full_name: String,
    pub name: String,
    pub owner: String,
    pub icon_url: String,
    pub description: String,
    pub version: Option<String>,
    pub is_loader: bool,
    /// False if it's no longer on Thunderstore.
    pub available: bool,
}

pub async fn mod_details(full_name: &str) -> Result<ModDetails, String> {
    invoke("mod_details", &FullName { full_name }).await
}

/// A version's description, as HTML the backend has already sanitized.
pub async fn mod_readme(full_name: &str, version: &str) -> Result<String, String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Args<'a> {
        full_name: &'a str,
        version: &'a str,
    }
    invoke("mod_readme", &Args { full_name, version }).await
}

pub async fn share_profile(name: &str) -> Result<String, String> {
    invoke("share_profile", &Name { name }).await
}

/// Creates a new profile from a share code, which becomes the active one.
pub async fn import_profile(code: &str) -> Result<ProfilesView, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        code: &'a str,
    }
    invoke("import_profile", &Args { code }).await
}

/// Starts the game. With `restart`, a copy that's already running is closed first.
/// `live` brings the live editor along (see [`live_connect`]).
pub async fn launch_game(vanilla: bool, restart: bool, live: bool) -> Result<(), String> {
    #[derive(Serialize)]
    struct Args {
        vanilla: bool,
        restart: bool,
        live: bool,
    }
    invoke(
        "launch_game",
        &Args {
            vanilla,
            restart,
            live,
        },
    )
    .await
}

pub async fn game_running() -> bool {
    invoke("game_running", &()).await.unwrap_or(false)
}

/// Closes the running game and waits until it's gone.
pub async fn close_game() -> Result<(), String> {
    invoke("close_game", &()).await
}

// --- Licenses (src-tauri/src/licenses.rs) ---

/// Something the app ships, and its licenses in short.
#[derive(Clone, PartialEq, Deserialize)]
pub struct Notice {
    pub id: String,
    pub title: String,
    pub what: String,
    pub license: String,
}

pub async fn licenses() -> Result<Vec<Notice>, String> {
    invoke("licenses", &()).await
}

/// A license's full text.
pub async fn license_text(id: &str) -> Result<String, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
    }
    invoke("license_text", &Args { id }).await
}

// --- Live editor (src-tauri/src/live.rs, live_edits.rs; the game side is bridge/) ---

/// What the game says about itself when the live editor connects.
#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveHello {
    pub game: String,
    pub unity: String,
    pub screen: Vec<u32>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveScene {
    pub name: String,
    pub active: bool,
    /// The "Interface" group: every top-level canvas, whatever scene it's in.
    #[serde(default)]
    pub interface: bool,
    pub roots: Vec<LiveNode>,
}

/// One object in the game's tree.
#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveNode {
    pub id: i64,
    pub name: String,
    pub active: bool,
    pub visible: bool,
    pub kids: u32,
    pub icon: String,
    /// Added in the live editor.
    pub made: bool,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    /// How a Godot project has it (bridge/GodotNodes.cs).
    #[serde(default)]
    pub godot: GodotNode,
}

/// An object as a Godot node: its type, the components it shows itself, its other
/// components as child nodes, and the game's code on it (its script).
#[derive(Clone, PartialEq, Deserialize, Default)]
pub struct GodotNode {
    #[serde(rename = "type", default)]
    pub type_name: String,
    #[serde(default)]
    pub own: Vec<ComponentRef>,
    #[serde(default)]
    pub parts: Vec<GodotPart>,
    #[serde(default)]
    pub scripts: Vec<GodotScript>,
}

/// Which component: its full type name, and which one of that type on the object.
#[derive(Clone, PartialEq, Eq, Hash, Deserialize, Debug)]
pub struct ComponentRef {
    pub full: String,
    pub index: u32,
}

/// A component shown as a child node (a collider as CollisionShape2D…).
#[derive(Clone, PartialEq, Deserialize)]
pub struct GodotPart {
    #[serde(rename = "type")]
    pub type_name: String,
    pub full: String,
    pub index: u32,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct GodotScript {
    pub name: String,
    pub full: String,
    pub index: u32,
}

/// A search result, or an object under the mouse.
#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveFound {
    pub id: i64,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default = "yes")]
    pub visible: bool,
    /// For objects under the mouse: the tree's icon for it.
    #[serde(default)]
    pub icon: Option<String>,
    /// For objects under the mouse: its box on the game's screen (x, y from the
    /// top-left, width, height).
    #[serde(default, rename = "box")]
    pub bounds: Option<Vec<f64>>,
    /// For objects under the mouse: part of the interface (drawn over the world).
    #[serde(default)]
    pub ui: bool,
    /// Its Godot node type.
    #[serde(rename = "type", default)]
    pub type_name: Option<String>,
}

fn yes() -> bool {
    true
}

/// An object and its components, as the inspector shows them.
#[derive(Clone, PartialEq, Deserialize)]
pub struct Inspected {
    pub id: i64,
    pub name: String,
    pub active: bool,
    pub visible: bool,
    pub scene: String,
    pub path: String,
    pub layer: String,
    pub made: bool,
    pub ancestors: Vec<i64>,
    /// The outermost canvas it's on (itself included), if it's interface.
    #[serde(default)]
    pub canvas: Option<i64>,
    pub components: Vec<LiveComponent>,
    #[serde(default)]
    pub godot: GodotNode,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveComponent {
    /// Short type name, e.g. "Image".
    #[serde(rename = "type")]
    pub type_name: String,
    /// Full type name, e.g. "UnityEngine.UI.Image".
    pub full: String,
    /// Which one of its type on the object.
    pub index: u32,
    pub public: bool,
    /// None for components that can't be switched off.
    pub enabled: Option<bool>,
    pub members: Vec<LiveMember>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveMember {
    pub name: String,
    /// "bool", "int", "float", "string", "enum", "vector2"…"vector4", "vector2i",
    /// "vector3i", "color", "rect", "rotation", "asset", "ref", "list" or "other".
    pub kind: String,
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(rename = "typePublic")]
    pub type_public: bool,
    pub readonly: bool,
    pub public: bool,
    #[serde(default)]
    pub value: serde_json::Value,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// What a drag in the viewport changed.
#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveMoved {
    #[serde(rename = "type")]
    pub type_name: String,
    pub member: String,
    pub kind: String,
    pub before: serde_json::Value,
    pub value: serde_json::Value,
}

/// The backend's answer while the game isn't running with the live editor.
pub const LIVE_NOT_RUNNING: &str = "The game isn't running with the live editor.";
/// The backend's answer while the editor's copy of the game (Local) isn't connected.
pub const LOCAL_NOT_OPEN: &str = "The editor's copy of the game isn't open yet.";

/// A room of the game (bridge/ViewMode.cs's "rooms").
#[derive(Clone, PartialEq, Deserialize)]
pub struct Room {
    pub name: String,
    /// Its area on the game's map ("BONETOWN"…), if the map has it.
    #[serde(default)]
    pub zone: Option<String>,
}

/// A save slot on this computer ("saves"), the last played first.
#[derive(Clone, PartialEq, Deserialize)]
pub struct SaveSlot {
    pub slot: i64,
}

/// The header that comes with each picture of the game.
#[derive(Clone, PartialEq, Deserialize)]
pub struct FrameHeader {
    /// The game's screen, in pixels.
    pub screen: Vec<f64>,
    #[serde(rename = "timeScale")]
    pub time_scale: f64,
    /// The selected object's box on screen (x, y from the top-left, width, height).
    #[serde(default)]
    pub selection: Option<Vec<f64>>,
    /// The editor's copy: what the game's own camera shows (while the view is moved) and
    /// what the player sees, as boxes on screen.
    #[serde(default, rename = "gameView")]
    pub game_view: Option<Vec<f64>>,
    #[serde(default, rename = "playerView")]
    pub player_view: Option<Vec<f64>>,
}

/// Where an object is, for keeping changes (see src-tauri/src/live_edits.rs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub scene: String,
    pub path: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Edit {
    Set {
        target: Target,
        component: String,
        index: u32,
        component_public: bool,
        member: String,
        member_public: bool,
        value_kind: String,
        value_type: String,
        value_type_public: bool,
        value: serde_json::Value,
        before: serde_json::Value,
        #[serde(default)]
        keep: bool,
    },
    Enable {
        target: Target,
        component: String,
        index: u32,
        component_public: bool,
        enabled: bool,
        before: bool,
    },
    Active {
        target: Target,
        active: bool,
        before: bool,
    },
    Create {
        parent: Option<Target>,
        element: String,
        name: String,
        made: Target,
    },
    /// A script of the mod attached to an object (src-tauri/src/live_edits.rs).
    Attach {
        target: Target,
        /// The file, relative to the project.
        script: String,
        name: String,
    },
}

/// A script just attached to an object: its new file, and the mod's changes.
#[derive(Clone, PartialEq, Deserialize)]
pub struct Attached {
    pub path: String,
    pub view: EditsView,
}

pub async fn live_attach(id: &str, target: &Target, object: &str) -> Result<Attached, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        target: &'a Target,
        object: &'a str,
    }
    invoke("live_attach", &Args { id, target, object }).await
}

/// A script of the game's, as names only (bridge/Inspector.cs `Outline`): its class, what
/// it builds on, and its methods.
#[derive(Clone, PartialEq, Deserialize)]
pub struct ScriptOutline {
    #[serde(rename = "type")]
    pub type_name: String,
    pub name: String,
    #[serde(default)]
    pub bases: Vec<String>,
    #[serde(default)]
    pub methods: Vec<OutlineMethod>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct OutlineMethod {
    pub name: String,
    pub params: String,
    pub returns: String,
    #[serde(rename = "static")]
    pub is_static: bool,
    pub public: bool,
}

#[derive(Clone, PartialEq, Deserialize, Default)]
pub struct EditsView {
    pub edits: Vec<Edit>,
    /// The mod's file with the changes, while there are some.
    pub code: Option<String>,
}

#[derive(Serialize)]
struct ProfileArg<'a> {
    profile: &'a str,
}

#[derive(Serialize)]
struct IdArg<'a> {
    id: &'a str,
}

/// Connects to the game started with `profile`; fails while it isn't running
/// with the live editor.
pub async fn live_connect(profile: &str) -> Result<LiveHello, String> {
    invoke("live_connect", &ProfileArg { profile }).await
}

pub async fn live_disconnect() {
    let _: Result<(), String> = invoke("live_disconnect", &()).await;
}

/// Where a copy of the game is (bridge/ViewMode.cs's "view-state").
#[derive(Clone, PartialEq, Deserialize, Default)]
pub struct CopyState {
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub gameplay: bool,
    #[serde(default, rename = "goingTo")]
    pub going_to: Option<String>,
    /// The save loaded (0 for none).
    #[serde(default)]
    pub slot: Option<i64>,
    /// The game's state ("MAIN_MENU", "PLAYING"…).
    #[serde(default)]
    pub state: Option<String>,
    /// Where the camera is (x, y, z).
    #[serde(default)]
    pub camera: Option<Vec<f64>>,
    /// The editor moves the camera (not the game).
    #[serde(default, rename = "freeCamera")]
    pub free_camera: bool,
    /// The editor's copy holds physics still (it does once it's settled in a room).
    #[serde(default, rename = "physicsPaused")]
    pub physics_paused: bool,
}

/// The live editor's two copies of the game (src-tauri/src/lib.rs `local_status`).
#[derive(Clone, PartialEq, Deserialize, Default)]
pub struct LiveStatus {
    /// Whether the editor's copy (Local) runs…
    pub running: bool,
    /// …and is connected.
    pub local: bool,
    /// Whether the played copy (Remote) is connected.
    pub remote: bool,
    #[serde(default)]
    pub state: Option<CopyState>,
    /// Where the played copy is (to frame the player's view in Local).
    #[serde(default)]
    pub player: Option<CopyState>,
}

/// Which copy of the game the live editor shows: its own (Local) or the one being
/// played (Remote), like Godot's Local and Remote scene trees.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GameCopy {
    Local,
    Remote,
}

thread_local! {
    static SHOWN: std::cell::Cell<GameCopy> = const { std::cell::Cell::new(GameCopy::Local) };
}

/// Says which copy [`live`] asks from now on (the live editor's Local/Remote switch).
pub fn show_copy(copy: GameCopy) {
    SHOWN.with(|c| c.set(copy));
}

pub fn shown_copy() -> GameCopy {
    SHOWN.with(std::cell::Cell::get)
}

/// Starts the editor's copy of the game (Local), if it isn't running.
pub async fn start_local_copy() -> Result<String, String> {
    invoke("start_local_copy", &()).await
}

/// Closes the editor's copy of the game.
pub async fn stop_local_copy() {
    let _: Result<(), String> = invoke("stop_local_copy", &()).await;
}

/// Whether the copies run and are connected (connecting to Local once it's up).
pub async fn local_status() -> Result<LiveStatus, String> {
    invoke("local_status", &()).await
}

/// Takes the editor's copy to the player's room.
pub async fn local_to_player() -> Result<serde_json::Value, String> {
    invoke("local_to_player", &()).await
}

/// Runs code in the game (the workspace's console): `language` is "lua" or "python".
pub async fn script_console(language: &str, code: &str) -> Result<String, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        code: &'a str,
    }
    let command = if language == "python" {
        "python_console"
    } else {
        "lua_console"
    };
    invoke(command, &Args { code }).await
}

/// Asks the game's live editor something (bridge/Commands.cs lists what), in the copy
/// the live editor shows (see [`show_copy`]).
pub async fn live<R: DeserializeOwned>(cmd: &str, args: serde_json::Value) -> Result<R, String> {
    live_on(shown_copy(), cmd, args).await
}

/// The same, in a given copy.
pub async fn live_on<R: DeserializeOwned>(
    copy: GameCopy,
    cmd: &str,
    args: serde_json::Value,
) -> Result<R, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        cmd: &'a str,
        args: serde_json::Value,
        copy: GameCopy,
    }
    invoke("live_request", &Args { cmd, args, copy }).await
}

/// A picture of a copy of the game: its header, and the JPEG as a `blob:` URL (revoke
/// it with `web_sys::Url::revoke_object_url` once replaced).
pub async fn live_frame(
    copy: GameCopy,
    width: u32,
    select: Option<i64>,
) -> Result<(FrameHeader, String), String> {
    #[derive(Serialize)]
    struct Args {
        width: u32,
        select: Option<i64>,
        copy: GameCopy,
    }
    let buffer = invoke_raw(
        "live_frame",
        &Args {
            width,
            select,
            copy,
        },
    )
    .await?;
    let bytes = js_sys::Uint8Array::new(&buffer);
    let length = bytes.length();
    if length < 4 {
        return Err("The game sent an empty picture.".to_owned());
    }
    let mut size = [0u8; 4];
    bytes.subarray(0, 4).copy_to(&mut size);
    let header_end = (4 + u32::from_le_bytes(size)).min(length);
    let header_text =
        String::from_utf8(bytes.subarray(4, header_end).to_vec()).map_err(|e| e.to_string())?;
    let header: FrameHeader = serde_json::from_str(&header_text).map_err(|e| e.to_string())?;
    let parts = js_sys::Array::of1(&bytes.subarray(header_end, length));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("image/jpeg");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|e| format!("{e:?}"))?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(|e| format!("{e:?}"))?;
    Ok((header, url))
}

pub async fn live_edits(id: &str) -> Result<EditsView, String> {
    invoke("live_edits", &IdArg { id }).await
}

pub async fn live_record(id: &str, edit: &Edit) -> Result<EditsView, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        edit: &'a Edit,
    }
    invoke("live_record", &Args { id, edit }).await
}

pub async fn live_forget(id: &str, index: usize) -> Result<EditsView, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        index: usize,
    }
    invoke("live_forget", &Args { id, index }).await
}

pub async fn live_forget_object(id: &str, target: &Target) -> Result<EditsView, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        target: &'a Target,
    }
    invoke("live_forget_object", &Args { id, target }).await
}

pub async fn live_renamed(
    id: &str,
    from: &Target,
    to_path: &str,
    name: &str,
) -> Result<EditsView, String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Args<'a> {
        id: &'a str,
        from: &'a Target,
        to_path: &'a str,
        name: &'a str,
    }
    invoke(
        "live_renamed",
        &Args {
            id,
            from,
            to_path,
            name,
        },
    )
    .await
}

pub async fn live_keep(id: &str, index: usize, keep: bool) -> Result<EditsView, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        index: usize,
        keep: bool,
    }
    invoke("live_keep", &Args { id, index, keep }).await
}

// --- Code suggestions (src-tauri/src/code_intel.rs) ---

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Suggestion {
    pub label: String,
    pub kind: u8,
    pub insert: String,
    pub key: Option<String>,
}

/// From the "code-status" event.
#[derive(Clone, PartialEq, Deserialize)]
pub struct CodeStatus {
    pub project: String,
    /// "installing", "starting", "loading" (suggestions work, errors come once the
    /// project is read), "ready" or "failed".
    pub state: String,
    pub message: String,
}

/// From the "code-diagnostics" event: one file's errors and warnings, as you type.
#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveDiagnostics {
    pub project: String,
    pub file: String,
    pub problems: Vec<LiveProblem>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct LiveProblem {
    pub line: u32,
    pub col: u32,
    pub severity: String,
    pub code: String,
    pub message: String,
}

pub async fn code_start(id: &str) -> Result<(), String> {
    invoke("code_start", &Id { id }).await
}

pub async fn code_stop() {
    let _ = invoke::<_, ()>("code_stop", &()).await;
}

pub async fn code_complete(
    id: &str,
    path: &str,
    text: &str,
    line: u32,
    character: u32,
    invoked: bool,
) -> Option<Vec<Suggestion>> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        path: &'a str,
        text: &'a str,
        line: u32,
        character: u32,
        invoked: bool,
    }
    let args = Args {
        id,
        path,
        text,
        line,
        character,
        invoked,
    };
    invoke::<_, Option<Vec<Suggestion>>>("code_complete", &args)
        .await
        .ok()
        .flatten()
}

pub async fn code_details(id: &str, key: &str) -> Option<String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        key: &'a str,
    }
    invoke::<_, Option<String>>("code_details", &Args { id, key })
        .await
        .ok()
        .flatten()
}

pub async fn code_update(id: &str, path: &str, text: &str) {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        path: &'a str,
        text: &'a str,
    }
    let _ = invoke::<_, ()>("code_update", &Args { id, path, text }).await;
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "event"], js_name = listen, catch)]
    async fn tauri_listen(
        event: &str,
        handler: &Closure<dyn FnMut(JsValue)>,
    ) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = writeText, catch)]
    async fn clipboard_write(text: &str) -> Result<JsValue, JsValue>;
}

/// Calls `handler` with each install progress update, for as long as the app runs.
pub fn on_install_progress(handler: impl FnMut(Progress) + 'static) {
    listen("install-progress", handler);
}

/// Calls `handler` with each `event` the backend emits, for as long as the app runs.
pub fn listen<T: DeserializeOwned + 'static>(
    event: &'static str,
    mut handler: impl FnMut(T) + 'static,
) {
    let closure = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
        let payload = js_sys::Reflect::get(&event, &"payload".into()).unwrap_or(JsValue::UNDEFINED);
        if let Ok(value) = serde_wasm_bindgen::from_value(payload) {
            handler(value);
        }
    });
    leptos::task::spawn_local(async move {
        if tauri_listen(event, &closure).await.is_ok() {
            // The listener stays registered for the app's lifetime, so the closure must too.
            closure.forget();
        }
    });
}

// --- Making mods (src-tauri/src/dotnet.rs, projects.rs) ---

#[derive(Clone, PartialEq, Deserialize)]
pub struct SdkStatus {
    pub ready: bool,
    pub version: Option<String>,
    /// "system" or "launcher".
    pub source: Option<String>,
}

/// Whether Rust can build mods (src-tauri/src/rust.rs).
#[derive(Clone, PartialEq, Deserialize)]
pub struct RustStatus {
    pub ready: bool,
    pub version: Option<String>,
    /// "system" or "launcher".
    pub source: Option<String>,
    /// Rust is there but can't build for WebAssembly yet.
    pub needs_target: bool,
    /// rust-analyzer (code suggestions) is there.
    pub analyzer: bool,
    /// rustup is there, to add what's missing.
    pub rustup: bool,
}

/// A Rust mod built after a save, for the running game ("rust-built").
#[derive(Clone, PartialEq, Deserialize)]
pub struct RustBuilt {
    pub project: String,
    pub success: bool,
    pub sent: bool,
    pub message: String,
    pub problems: Vec<Problem>,
}

/// What rustup says while it sets Rust up ("rust-setup").
#[derive(Clone, PartialEq, Deserialize)]
pub struct RustSetupLine {
    pub line: String,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct SetupProgress {
    pub stage: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub path: String,
    pub name: String,
    pub version: String,
    pub team: String,
    pub description: String,
    pub website_url: String,
    pub dev_profile: String,
    /// "csharp", "lua", "python" or "rust".
    pub kind: String,
}

impl ProjectInfo {
    pub fn is_lua(&self) -> bool {
        self.kind == "lua"
    }

    pub fn is_python(&self) -> bool {
        self.kind == "python"
    }

    pub fn is_rust(&self) -> bool {
        self.kind == "rust"
    }

    /// A mod written in a script language (Lua, Python), with nothing to compile.
    pub fn is_script(&self) -> bool {
        self.is_lua() || self.is_python()
    }

    /// The language as modders know it: "C#", "Lua", "Python", "Rust".
    pub fn language_name(&self) -> &'static str {
        match self.kind.as_str() {
            "lua" => "Lua",
            "python" => "Python",
            "rust" => "Rust",
            _ => "C#",
        }
    }

    /// The file every mod of its kind starts from.
    pub fn entry_file(&self) -> Option<&'static str> {
        match self.kind.as_str() {
            "lua" => Some("main.lua"),
            "python" => Some("main.py"),
            "rust" => Some("src/lib.rs"),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct FileContent {
    pub text: String,
    pub language: String,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Problem {
    pub file: Option<String>,
    pub line: u32,
    pub col: u32,
    pub severity: String,
    pub code: String,
    pub message: String,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct BuildResult {
    pub success: bool,
    pub problems: Vec<Problem>,
    pub package: Option<String>,
    pub seconds: f64,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct Check {
    /// "ok", "warning" or "error".
    pub level: String,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct Preview {
    pub name: String,
    pub team: String,
    pub version: String,
    pub description: String,
    pub website_url: String,
    pub icon: Option<String>,
    pub readme_html: String,
    pub dependencies: Vec<String>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct PublishReport {
    pub checks: Vec<Check>,
    pub ready: bool,
    pub package: Option<String>,
    pub preview: Preview,
}

#[derive(Serialize)]
struct Id<'a> {
    id: &'a str,
}

#[derive(Serialize)]
struct IdPath<'a> {
    id: &'a str,
    path: &'a str,
}

pub async fn modding_status() -> Result<SdkStatus, String> {
    invoke("modding_status", &()).await
}

/// Downloads the .NET SDK for the launcher (progress comes as "setup-progress").
pub async fn setup_modding() -> Result<SdkStatus, String> {
    invoke("setup_modding", &()).await
}

pub async fn rust_status() -> Result<RustStatus, String> {
    invoke("rust_status", &()).await
}

/// Installs Rust for the launcher, or adds what the PC's Rust lacks (what rustup says
/// comes as "rust-setup").
pub async fn setup_rust() -> Result<RustStatus, String> {
    invoke("setup_rust", &()).await
}

pub async fn list_projects() -> Result<Vec<ProjectInfo>, String> {
    invoke("list_projects", &()).await
}

/// `language` is "csharp", "lua", "python" or "rust"; `hook_style` only matters for C#.
pub async fn create_project(
    name: &str,
    author: &str,
    description: &str,
    hook_style: &str,
    language: &str,
) -> Result<ProjectInfo, String> {
    #[derive(Serialize)]
    struct Request<'a> {
        name: &'a str,
        author: &'a str,
        description: &'a str,
        hook_style: &'a str,
        language: &'a str,
    }
    #[derive(Serialize)]
    struct Args<'a> {
        request: Request<'a>,
    }
    let request = Request {
        name,
        author,
        description,
        hook_style,
        language,
    };
    invoke("create_project", &Args { request }).await
}

pub async fn project_files(id: &str) -> Result<Vec<FileEntry>, String> {
    invoke("project_files", &Id { id }).await
}

pub async fn read_project_file(id: &str, path: &str) -> Result<FileContent, String> {
    invoke("read_project_file", &IdPath { id, path }).await
}

/// Saves a file. True when a script mod's file was also copied into its test profile
/// (where the running game picks it up).
pub async fn write_project_file(id: &str, path: &str, text: &str) -> Result<bool, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        path: &'a str,
        text: &'a str,
    }
    invoke("write_project_file", &Args { id, path, text }).await
}

/// Creates a file in the project; returns its path.
pub async fn new_project_file(id: &str, path: &str) -> Result<String, String> {
    invoke("new_project_file", &IdPath { id, path }).await
}

/// Builds the mod; its output comes as "dotnet-output" events meanwhile.
pub async fn build_project(id: &str) -> Result<BuildResult, String> {
    invoke("build_project", &Id { id }).await
}

/// Installs the last build into the project's test profile, and with `launch`, starts the game.
pub async fn play_project(id: &str, launch: bool) -> Result<String, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        launch: bool,
    }
    invoke("play_project", &Args { id, launch }).await
}

pub async fn publish_check(id: &str) -> Result<PublishReport, String> {
    invoke("publish_check", &Id { id }).await
}

pub async fn open_project_folder(id: &str, packages: bool) -> Result<(), String> {
    #[derive(Serialize)]
    struct Args<'a> {
        id: &'a str,
        packages: bool,
    }
    invoke("open_project_folder", &Args { id, packages }).await
}

pub async fn install_dev_kit(profile: &str) -> Result<String, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        profile: &'a str,
    }
    invoke("install_dev_kit", &Args { profile }).await
}

// --- Mod settings and the game log (src-tauri/src/configs.rs, logs.rs) ---

#[derive(Clone, PartialEq, Deserialize)]
pub struct ConfigSummary {
    pub file: String,
    pub title: String,
    pub is_cfg: bool,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct ConfigFile {
    pub file: String,
    pub title: String,
    pub sections: Vec<ConfigSection>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct ConfigSection {
    pub name: String,
    pub entries: Vec<ConfigEntry>,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct ConfigEntry {
    pub key: String,
    pub value: String,
    pub description: String,
    /// "bool", "int", "float", "choice", "flags" (several choices at once) or "text".
    pub kind: String,
    pub default: Option<String>,
    pub choices: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Serialize)]
pub struct ConfigChange {
    pub section: String,
    pub key: String,
    pub value: String,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct LogChunk {
    pub exists: bool,
    pub text: String,
    pub offset: u64,
    pub reset: bool,
}

#[derive(Serialize)]
struct ProfileFile<'a> {
    profile: Option<&'a str>,
    file: &'a str,
}

/// `profile: None` means the active profile, for all of these.
pub async fn config_files(profile: Option<&str>) -> Result<Vec<ConfigSummary>, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        profile: Option<&'a str>,
    }
    invoke("config_files", &Args { profile }).await
}

pub async fn read_config(profile: Option<&str>, file: &str) -> Result<ConfigFile, String> {
    invoke("read_config", &ProfileFile { profile, file }).await
}

pub async fn save_config(
    profile: Option<&str>,
    file: &str,
    changes: &[ConfigChange],
) -> Result<ConfigFile, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        profile: Option<&'a str>,
        file: &'a str,
        changes: &'a [ConfigChange],
    }
    invoke(
        "save_config",
        &Args {
            profile,
            file,
            changes,
        },
    )
    .await
}

pub async fn read_config_text(profile: Option<&str>, file: &str) -> Result<FileContent, String> {
    invoke("read_config_text", &ProfileFile { profile, file }).await
}

pub async fn write_config_text(
    profile: Option<&str>,
    file: &str,
    text: &str,
) -> Result<(), String> {
    #[derive(Serialize)]
    struct Args<'a> {
        profile: Option<&'a str>,
        file: &'a str,
        text: &'a str,
    }
    invoke(
        "write_config_text",
        &Args {
            profile,
            file,
            text,
        },
    )
    .await
}

pub async fn read_log(profile: Option<&str>, offset: u64) -> Result<LogChunk, String> {
    #[derive(Serialize)]
    struct Args<'a> {
        profile: Option<&'a str>,
        offset: u64,
    }
    invoke("read_log", &Args { profile, offset }).await
}

pub async fn copy_text(text: &str) -> Result<(), String> {
    clipboard_write(text)
        .await
        .map(drop)
        .map_err(|_| "Couldn't copy to the clipboard.".to_owned())
}
