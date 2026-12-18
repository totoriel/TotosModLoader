//! Profiles: separate mod setups. Each profile is a folder with its own BepInEx and
//! mods, under %APPDATA%\com.modlauncher.desktop\profiles\<name>\, plus a
//! `profile.json` listing the mods and the files each one added.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::settings;

/// The mod loader every profile gets. Other BepInEx packs that mods list as
/// dependencies count as already installed, so a profile never has two loaders.
pub const LOADER: &str = "silksong_modding-BepInExPack_Silksong";
const DEFAULT_PROFILE: &str = "Default";
const MANIFEST: &str = "profile.json";

/// A mod installed in a profile, as the UI shows it.
#[derive(Clone, Serialize, Deserialize)]
pub struct InstalledMod {
    pub full_name: String,
    pub owner: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon_url: String,
    /// Packages this one needs, as "Owner-Name-Version".
    pub dependencies: Vec<String>,
    /// A mod built on this PC (from the Create page), not from Thunderstore.
    #[serde(default)]
    pub local: bool,
}

#[derive(Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    info: InstalledMod,
    /// Files this mod added, relative to the profile folder.
    files: Vec<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    mods: Vec<Record>,
}

#[derive(Serialize)]
pub struct ProfileInfo {
    name: String,
    /// Not counting the mod loader.
    mod_count: usize,
}

#[derive(Serialize)]
pub struct ProfilesView {
    active: String,
    profiles: Vec<ProfileInfo>,
}

pub struct Profile {
    pub name: String,
    pub dir: PathBuf,
    manifest: Manifest,
}

impl Profile {
    pub fn open(app: &AppHandle, name: &str) -> Result<Self, String> {
        let name = validate_name(name)?;
        let dir = root(app)?.join(&name);
        if !dir.is_dir() {
            return Err(format!("There's no profile called “{name}”."));
        }
        let manifest = fs::read_to_string(dir.join(MANIFEST))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Ok(Self {
            name,
            dir,
            manifest,
        })
    }

    /// The launcher's own profile for the editor's copy of the game (the live editor's
    /// Local view): just BepInEx and the live editor, never a mod, so a mod being built
    /// is never locked by it. Kept apart from the user's profiles (not listed).
    pub fn editor(app: &AppHandle) -> Result<Self, String> {
        let dir = app
            .path()
            .app_local_data_dir()
            .map_err(|e| format!("Couldn't find the launcher's data folder: {e}"))?
            .join("editor-profile");
        fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the editor's profile: {e}"))?;
        let manifest = fs::read_to_string(dir.join(MANIFEST))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Ok(Self {
            name: "Editor".to_owned(),
            dir,
            manifest,
        })
    }

    /// The profile that Play and installs use (creating "Default" the first time).
    pub fn active(app: &AppHandle) -> Result<Self, String> {
        Self::open(app, &active_name(app)?)
    }

    pub fn mods(&self) -> Vec<InstalledMod> {
        self.manifest.mods.iter().map(|r| r.info.clone()).collect()
    }

    pub fn has_loader(&self) -> bool {
        self.preloader().is_file()
    }

    /// The file Doorstop starts BepInEx from.
    pub fn preloader(&self) -> PathBuf {
        self.dir
            .join("BepInEx")
            .join("core")
            .join("BepInEx.Preloader.dll")
    }

    /// A profile in `dir`, with no mods recorded (for the Linux launch test).
    #[cfg(all(test, target_os = "linux"))]
    pub fn at(dir: PathBuf) -> Self {
        Self {
            name: "Test".to_owned(),
            dir,
            manifest: Manifest::default(),
        }
    }

    /// The mods as "Owner-Name-Version", for share codes.
    pub fn mod_refs(&self) -> Vec<String> {
        self.manifest
            .mods
            .iter()
            .map(|r| format!("{}-{}", r.info.full_name, r.info.version))
            .collect()
    }

    /// Deletes the files of `full_name`'s current version, if it's installed (before reinstalling it).
    pub fn clear_files(&mut self, full_name: &str) -> Result<(), String> {
        if let Some(record) = self
            .manifest
            .mods
            .iter_mut()
            .find(|r| r.info.full_name == full_name)
        {
            delete_files(&self.dir, &record.files);
            record.files.clear();
            self.save()?;
        }
        Ok(())
    }

    pub fn record(&mut self, info: InstalledMod, files: Vec<PathBuf>) -> Result<(), String> {
        self.manifest
            .mods
            .retain(|r| r.info.full_name != info.full_name);
        self.manifest.mods.push(Record { info, files });
        self.save()
    }

    pub fn uninstall(&mut self, full_name: &str) -> Result<(), String> {
        if is_loader(full_name) {
            return Err("BepInEx is the mod loader; every profile needs it.".to_owned());
        }
        let needed_by: Vec<&str> = self
            .manifest
            .mods
            .iter()
            .filter(|r| {
                r.info
                    .dependencies
                    .iter()
                    .any(|dep| crate::thunderstore::split_ref(dep).0 == full_name)
            })
            .map(|r| r.info.name.as_str())
            .collect();
        if !needed_by.is_empty() {
            return Err(format!(
                "Can't remove it: {} need{} it. Remove {} first.",
                needed_by.join(", "),
                if needed_by.len() == 1 { "s" } else { "" },
                if needed_by.len() == 1 {
                    "that mod"
                } else {
                    "those mods"
                },
            ));
        }
        let Some(index) = self
            .manifest
            .mods
            .iter()
            .position(|r| r.info.full_name == full_name)
        else {
            return Ok(());
        };
        let record = self.manifest.mods.remove(index);
        delete_files(&self.dir, &record.files);
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&self.manifest).map_err(|e| e.to_string())?;
        fs::write(self.dir.join(MANIFEST), json)
            .map_err(|e| format!("Couldn't save the profile: {e}"))
    }
}

pub fn is_loader(full_name: &str) -> bool {
    full_name
        .rsplit_once('-')
        .is_some_and(|(_, name)| name.starts_with("BepInExPack"))
}

pub fn list(app: &AppHandle) -> Result<ProfilesView, String> {
    let active = active_name(app)?;
    let mut profiles: Vec<ProfileInfo> = names(app)?
        .into_iter()
        .filter_map(|name| Profile::open(app, &name).ok())
        .map(|p| ProfileInfo {
            mod_count: p
                .manifest
                .mods
                .iter()
                .filter(|r| !is_loader(&r.info.full_name))
                .count(),
            name: p.name,
        })
        .collect();
    let order = settings::load(app).profile_order;
    profiles.sort_by_key(|p| {
        let position = order
            .iter()
            .position(|n| *n == p.name)
            .unwrap_or(usize::MAX);
        (position, p.name.to_lowercase())
    });
    Ok(ProfilesView { active, profiles })
}

/// Saves the order the user dragged the profiles into.
pub fn reorder(app: &AppHandle, order: Vec<String>) -> Result<(), String> {
    let existing = names(app)?;
    if order.len() > 1000 || !order.iter().all(|name| existing.contains(name)) {
        return Err("The profile list changed. Try again.".to_owned());
    }
    let mut settings = settings::load(app);
    settings.profile_order = order;
    settings::save(app, &settings)
}

/// Creates an empty profile; returns its cleaned-up name.
pub fn create(app: &AppHandle, name: &str) -> Result<String, String> {
    let name = validate_name(name)?;
    let dir = root(app)?.join(&name);
    if dir.exists() {
        return Err(format!("There's already a profile called “{name}”."));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the profile: {e}"))?;
    Profile {
        name: name.clone(),
        dir,
        manifest: Manifest::default(),
    }
    .save()?;
    Ok(name)
}

/// The profile called `name`, created (empty) if it doesn't exist yet.
pub fn open_or_create(app: &AppHandle, name: &str) -> Result<Profile, String> {
    match Profile::open(app, name) {
        Ok(profile) => Ok(profile),
        Err(_) => {
            let name = create(app, name)?;
            Profile::open(app, &name)
        }
    }
}

/// `base`, or "base (2)", "base (3)"… if that name is taken.
pub fn unused_name(app: &AppHandle, base: &str) -> Result<String, String> {
    let base: String = base
        .chars()
        .filter(|c| !r#"<>:"/\|?*"#.contains(*c) && !c.is_control())
        .take(32)
        .collect::<String>()
        .trim()
        .trim_end_matches('.')
        .to_owned();
    let base = if base.is_empty() {
        "Imported".to_owned()
    } else {
        base
    };
    let root = root(app)?;
    let mut name = base.clone();
    let mut n = 2;
    while root.join(&name).exists() {
        name = format!("{base} ({n})");
        n += 1;
    }
    Ok(name)
}

pub fn set_active(app: &AppHandle, name: &str) -> Result<(), String> {
    let profile = Profile::open(app, name)?;
    let mut settings = settings::load(app);
    settings.active_profile = Some(profile.name);
    settings::save(app, &settings)
}

pub fn delete(app: &AppHandle, name: &str) -> Result<(), String> {
    let profile = Profile::open(app, name)?;
    let others: Vec<String> = names(app)?
        .into_iter()
        .filter(|n| *n != profile.name)
        .collect();
    let Some(fallback) = others.first() else {
        return Err("You need at least one profile.".to_owned());
    };
    fs::remove_dir_all(&profile.dir).map_err(|e| format!("Couldn't delete the profile: {e}"))?;
    let mut settings = settings::load(app);
    settings.profile_order.retain(|n| *n != profile.name);
    settings::save(app, &settings)?;
    if active_name(app)? == profile.name {
        set_active(app, fallback)?;
    }
    Ok(())
}

/// The active profile's name. Falls back to another profile if it was deleted,
/// and creates "Default" if there are none.
fn active_name(app: &AppHandle) -> Result<String, String> {
    let root = root(app)?;
    if let Some(name) = settings::load(app).active_profile
        && validate_name(&name).is_ok()
        && root.join(&name).is_dir()
    {
        return Ok(name);
    }
    let name = match names(app)?.into_iter().next() {
        Some(existing) => existing,
        None => create(app, DEFAULT_PROFILE)?,
    };
    let mut settings = settings::load(app);
    settings.active_profile = Some(name.clone());
    settings::save(app, &settings)?;
    Ok(name)
}

fn names(app: &AppHandle) -> Result<Vec<String>, String> {
    let root = root(app)?;
    let mut names: Vec<String> = fs::read_dir(&root)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

/// The folder that holds every profile.
pub fn root(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("profiles"))
        .map_err(|e| format!("Couldn't find the launcher's data folder: {e}"))
}

/// Profile names become folder names, so they must be valid (and safe) on Windows.
fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the profile a name.".to_owned());
    }
    if name.chars().count() > 40 {
        return Err("Profile names can be up to 40 characters.".to_owned());
    }
    if name
        .chars()
        .any(|c| r#"<>:"/\|?*"#.contains(c) || c.is_control())
    {
        return Err(r#"Profile names can't contain < > : " / \ | ? *"#.to_owned());
    }
    if name.ends_with('.') {
        return Err("Profile names can't end with a dot.".to_owned());
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err(format!("Windows doesn't allow “{name}” as a folder name."));
    }
    Ok(name.to_owned())
}

/// Deletes files (relative to `dir`) and any folders they leave empty.
fn delete_files(dir: &Path, files: &[PathBuf]) {
    for rel in files {
        // Only plain relative paths: never touch anything outside the profile.
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let path = dir.join(rel);
        let _ = fs::remove_file(&path);
        let mut parent = path.parent();
        while let Some(folder) = parent {
            if folder == dir || fs::remove_dir(folder).is_err() {
                break;
            }
            parent = folder.parent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names() {
        assert_eq!(validate_name("  Speedrun  ").unwrap(), "Speedrun");
        assert!(validate_name("").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name(r"a\b").is_err());
        assert!(validate_name("con").is_err());
        assert!(validate_name("COM1.txt").is_err());
        assert!(validate_name("Comfy").is_ok());
    }

    #[test]
    fn spots_loaders() {
        assert!(is_loader(LOADER));
        assert!(is_loader("BepInEx-BepInExPack_Silksong"));
        assert!(!is_loader("XiaohaiMod-ShowDamage_HealthBar"));
    }
}
