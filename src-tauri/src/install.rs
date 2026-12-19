//! Installs Thunderstore packages, with everything they depend on, into a profile.

use std::{
    collections::HashSet,
    fs,
    io::{self, Cursor},
    path::{Component, Path, PathBuf},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, async_runtime::spawn_blocking};

use crate::{
    profiles::{self, InstalledMod, Profile},
    thunderstore::Catalog,
};

/// Sent to the UI as the "install-progress" event before each download.
#[derive(Clone, Serialize)]
struct Progress {
    done: usize,
    total: usize,
    current: String,
}

/// Installs each of `wanted` ("Owner-Name" or "Owner-Name-Version") and what it needs.
/// What's asked for is (re)installed even if present, so this also updates.
/// With an empty `wanted`, just makes sure the profile has the mod loader.
pub async fn install(
    app: &AppHandle,
    catalog: &Catalog,
    profile: &mut Profile,
    wanted: &[String],
) -> Result<(), String> {
    install_with(app, catalog, profile, wanted, true).await
}

/// Like [`install`], but keeps what's already installed.
pub async fn install_missing(
    app: &AppHandle,
    catalog: &Catalog,
    profile: &mut Profile,
    wanted: &[String],
) -> Result<(), String> {
    install_with(app, catalog, profile, wanted, false).await
}

async fn install_with(
    app: &AppHandle,
    catalog: &Catalog,
    profile: &mut Profile,
    wanted: &[String],
    reinstall: bool,
) -> Result<(), String> {
    let installed: HashSet<String> = profile.mods().into_iter().map(|m| m.full_name).collect();
    let plan = catalog
        .plan(wanted, &installed, !profile.has_loader(), reinstall)
        .await?;
    let total = plan.len();

    for (done, release) in plan.into_iter().enumerate() {
        let _ = app.emit(
            "install-progress",
            Progress {
                done,
                total,
                current: release.name.clone(),
            },
        );
        let bytes = catalog
            .download(&release.download_url)
            .await
            .map_err(|e| format!("{}: {e}", release.name))?;

        profile.clear_files(&release.full_name)?;
        let dir = profile.dir.clone();
        let full_name = release.full_name.clone();
        let files = spawn_blocking(move || extract(&bytes, &dir, &full_name))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("Couldn't install {}: {e}", release.name))?;

        profile.record(
            InstalledMod {
                full_name: release.full_name,
                owner: release.owner,
                name: release.name,
                version: release.version,
                description: release.description,
                icon_url: release.icon_url,
                dependencies: release.dependencies,
                local: false,
            },
            files,
        )?;
    }
    Ok(())
}

/// The parts of a package's manifest.json used here.
#[derive(serde::Deserialize)]
struct PackageManifest {
    name: String,
    version_number: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    dependencies: Vec<String>,
}

/// Installs a package zip from disk (a mod someone is making) under `team`, plus
/// whatever it depends on from Thunderstore, except the packages in `provided`
/// ("Owner-Name", put there some other way).
pub async fn install_package_file(
    app: &AppHandle,
    catalog: &Catalog,
    profile: &mut Profile,
    zip: Vec<u8>,
    team: &str,
    provided: &[&str],
) -> Result<InstalledMod, String> {
    let manifest = read_manifest(&zip)?;
    let needed: Vec<String> = manifest
        .dependencies
        .iter()
        .filter(|dependency| {
            !provided
                .iter()
                .any(|p| dependency.as_str() == *p || dependency.starts_with(&format!("{p}-")))
        })
        .cloned()
        .collect();
    install_missing(app, catalog, profile, &needed).await?;

    let full_name = format!("{team}-{}", manifest.name);
    profile.clear_files(&full_name)?;
    let dir = profile.dir.clone();
    let target = full_name.clone();
    let files = spawn_blocking(move || extract(&zip, &dir, &target))
        .await
        .map_err(|e| e.to_string())??;
    let info = InstalledMod {
        full_name,
        owner: team.to_owned(),
        name: manifest.name.replace('_', " "),
        version: manifest.version_number,
        description: manifest.description,
        icon_url: String::new(),
        dependencies: manifest.dependencies,
        local: true,
    };
    profile.record(info.clone(), files)?;
    Ok(info)
}

fn read_manifest(zip: &[u8]) -> Result<PackageManifest, String> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).map_err(|e| e.to_string())?;
    let mut entry = archive
        .by_name("manifest.json")
        .map_err(|_| "The package has no manifest.json.".to_owned())?;
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|e| format!("Couldn't read manifest.json: {e}"))?;
    // Some tools write a byte-order mark, which JSON parsers reject.
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("manifest.json is invalid: {e}"))
}

/// Unpacks a package's zip into the profile folder. Returns the files written,
/// relative to `profile_dir`.
fn extract(zip: &[u8], profile_dir: &Path, full_name: &str) -> Result<Vec<PathBuf>, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).map_err(|e| e.to_string())?;
    let is_loader = profiles::is_loader(full_name);
    let mut files = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        // `enclosed_name` rejects paths that would escape the folder ("../", absolute paths).
        let Some(path) = entry.enclosed_name() else {
            continue;
        };
        let Some(target) = route(&path, full_name, is_loader) else {
            continue;
        };
        let dest = profile_dir.join(&target);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = fs::File::create(&dest).map_err(|e| e.to_string())?;
        io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        files.push(target);
    }
    Ok(files)
}

/// Where a file from a package goes, relative to the profile folder (same rules
/// as r2modman, so packages behave the way their authors expect):
/// - the mod loader's `BepInExPack/` folder becomes the profile itself;
/// - `plugins/`, `patchers/` and `monomod/` go to `BepInEx/<that folder>/<Owner-Name>/`;
/// - `config/` goes to `BepInEx/config/` (shared, so modpacks can ship settings);
/// - anything else goes to `BepInEx/plugins/<Owner-Name>/`.
///
/// A leading `BepInEx/` in the package is ignored.
fn route(path: &Path, full_name: &str, is_loader: bool) -> Option<PathBuf> {
    let parts: Vec<&str> = path
        .components()
        .map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Option<_>>()?;

    if is_loader {
        // Skip the files beside the folder (icon, README, manifest).
        return (parts.len() > 1).then(|| parts[1..].iter().collect());
    }

    let rest = match parts.as_slice() {
        [first, rest @ ..] if first.eq_ignore_ascii_case("BepInEx") && !rest.is_empty() => rest,
        all => all,
    };
    let (first, inside) = rest.split_first()?;
    let folder = first.to_ascii_lowercase();
    let mut target = PathBuf::from("BepInEx");
    match folder.as_str() {
        "plugins" | "patchers" | "monomod" if !inside.is_empty() => {
            target.push(&folder);
            target.push(full_name);
            target.extend(inside);
        }
        "config" if !inside.is_empty() => {
            target.push("config");
            target.extend(inside);
        }
        _ => {
            target.push("plugins");
            target.push(full_name);
            target.extend(rest);
        }
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routed(path: &str, loader: bool) -> Option<String> {
        route(Path::new(path), "Owner-Mod", loader).map(|p| p.to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn routes_files_like_r2modman() {
        // Plain mod: everything into its own plugins folder.
        assert_eq!(
            routed("Mod.dll", false).unwrap(),
            "BepInEx/plugins/Owner-Mod/Mod.dll"
        );
        assert_eq!(
            routed("Texture/a.png", false).unwrap(),
            "BepInEx/plugins/Owner-Mod/Texture/a.png"
        );
        // Packages laid out like a BepInEx folder.
        assert_eq!(
            routed("BepInEx/plugins/X/X.dll", false).unwrap(),
            "BepInEx/plugins/Owner-Mod/X/X.dll"
        );
        assert_eq!(
            routed("patchers/P.dll", false).unwrap(),
            "BepInEx/patchers/Owner-Mod/P.dll"
        );
        assert_eq!(
            routed("config/a.cfg", false).unwrap(),
            "BepInEx/config/a.cfg"
        );
        assert_eq!(
            routed("BepInEx/config/a.cfg", false).unwrap(),
            "BepInEx/config/a.cfg"
        );
        // The loader's folder becomes the profile.
        assert_eq!(
            routed("BepInExPack/BepInEx/core/BepInEx.Preloader.dll", true).unwrap(),
            "BepInEx/core/BepInEx.Preloader.dll"
        );
        assert_eq!(
            routed("BepInExPack/winhttp.dll", true).unwrap(),
            "winhttp.dll"
        );
        assert_eq!(routed("icon.png", true), None);
    }
}
