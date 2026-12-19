//! Launcher settings, saved as JSON in the app's config folder
//! (on Windows: %APPDATA%\com.modlauncher.desktop\settings.json).

use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::game::Store;

#[derive(Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub game: Option<SavedGame>,
    /// Name of the profile that Play and installs use.
    #[serde(default)]
    pub active_profile: Option<String>,
    /// The order the user dragged the profiles into. Profiles not listed
    /// (new ones) come after these, alphabetically.
    #[serde(default)]
    pub profile_order: Vec<String>,
    /// The launcher's look: "light" or "dark". None follows Windows (or the desktop).
    #[serde(default)]
    pub theme: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct SavedGame {
    pub store: Store,
    pub path: PathBuf,
}

/// The saved settings, or defaults if there are none (or the file is unreadable).
pub fn load(app: &AppHandle) -> Settings {
    file(app)
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let path = file(app).ok_or("Couldn't find the settings folder")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Couldn't save settings: {e}"))?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| format!("Couldn't save settings: {e}"))
}

fn file(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("settings.json"))
}
