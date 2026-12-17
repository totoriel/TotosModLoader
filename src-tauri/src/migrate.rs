//! Moves the app's data out of the folders it used before it was renamed (Mod Launcher,
//! `com.modlauncher.desktop`) into the new ones (`com.totosmodloader.desktop`):
//! profiles and settings from AppData\Roaming; the .NET SDK, tools and the window's
//! saved state from AppData\Local.
//!
//! [`move_old_data`] runs before anything else starts, so nothing has made the new folders
//! yet. Each folder moves whole (one rename) or not at all: a half-moved SDK or profile
//! would be worse than none.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use tauri::{AppHandle, Manager};

const OLD_ID: &str = "com.modlauncher.desktop";
const NEW_ID: &str = "com.totosmodloader.desktop";
const TRY_AGAIN: &str = "Try again";

/// What this app was called before, for `identifier`. Test copies keep their suffix
/// (`….desktop.test` moves from `com.modlauncher.desktop.test`), so a test copy never
/// touches the real folders.
fn old_identifier(identifier: &str) -> Option<String> {
    let rest = identifier.strip_prefix(NEW_ID)?;
    (rest.is_empty() || rest.starts_with('.')).then(|| format!("{OLD_ID}{rest}"))
}

/// Moves the old folders into the new ones. If something still uses them (the old app,
/// or the game running from one of its profiles), asks the user to close it and try
/// again. Returns false if they chose to quit instead.
pub fn move_old_data(identifier: &str) -> bool {
    let Some(old_id) = old_identifier(identifier) else {
        return true;
    };
    loop {
        match move_folders(&bases(), &old_id, identifier) {
            Ok(()) => return true,
            Err(problem) => {
                if !ask_to_try_again(&problem) {
                    return false;
                }
            }
        }
    }
}

/// The folders Tauri keeps the app's data in, one per place (Roaming and Local on Windows).
fn bases() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    for dir in [
        dirs::config_dir(),
        dirs::data_dir(),
        dirs::data_local_dir(),
        dirs::cache_dir(),
    ]
    .into_iter()
    .flatten()
    {
        if !bases.contains(&dir) {
            bases.push(dir);
        }
    }
    bases
}

fn move_folders(bases: &[PathBuf], old_id: &str, new_id: &str) -> Result<(), String> {
    for base in bases {
        let old = base.join(old_id);
        let new = base.join(new_id);
        // If the new folder exists, the move already happened (and the old app was
        // started again since): leave both alone rather than mix them.
        if !old.is_dir() || new.exists() {
            continue;
        }
        rename_patiently(&old, &new).map_err(|e| format!("{}\n{e}", old.display()))?;
        repoint_files(&new.join(crate::dotnet::CLI_HOME), &old, &new);
    }
    Ok(())
}

/// .NET remembers where it put templates and tools by full path (`.templateengine`,
/// `.dotnet/toolResolverCache` in its home folder): points those at the new folder.
fn repoint_files(dir: &Path, old: &Path, new: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            // Downloaded packages never name this folder, and there are thousands.
            if entry.file_name() != ".nuget" {
                repoint_files(&path, old, new);
            }
        } else if kind.is_file()
            && entry.metadata().is_ok_and(|m| m.len() <= 4 << 20)
            && let Ok(text) = fs::read_to_string(&path)
            && let Some(changed) = repoint(&text, old, new)
        {
            let _ = fs::write(&path, changed);
        }
    }
}

/// Renames `old` to `new`, waiting a little for whatever still holds files in it.
fn rename_patiently(old: &Path, new: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::rename(old, new) {
            Ok(()) => return Ok(()),
            Err(_) if attempts < 8 => {
                if attempts == 0 {
                    stop_build_servers(old);
                }
                attempts += 1;
                thread::sleep(Duration::from_millis(400));
            }
            Err(e) => return Err(e),
        }
    }
}

/// .NET's compiler server keeps running for a few minutes after a build, holding files
/// in the SDK's folder. This asks the SDK in `dir` (if it has one) to stop it.
fn stop_build_servers(dir: &Path) {
    let dotnet = dir.join("dotnet").join("dotnet.exe");
    if !dotnet.is_file() {
        return;
    }
    let mut command = Command::new(dotnet);
    command
        .args(["build-server", "shutdown"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
        .env("DOTNET_CLI_HOME", dir.join("dotnet-home"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::dotnet::hide_window(&mut command);
    let _ = command.status();
}

fn ask_to_try_again(problem: &str) -> bool {
    let answer = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Toto's Mod Loader")
        .set_description(format!(
            "Mod Launcher is now Toto's Mod Loader, and your profiles, settings and \
             downloads are moving to its new folder. Something is still using them.\n\n\
             Close Mod Launcher and the game, then choose {TRY_AGAIN}.\n\n{problem}"
        ))
        .set_buttons(rfd::MessageButtons::OkCancelCustom(
            TRY_AGAIN.to_owned(),
            "Quit".to_owned(),
        ))
        .show();
    answer == rfd::MessageDialogResult::Custom(TRY_AGAIN.to_owned())
}

/// Mod projects made before the move name their test profile's old folder in
/// `SilksongPath.props` (used when building outside the app). Points them at the new one.
pub fn repoint_projects(app: &AppHandle) {
    let Some(old_id) = old_identifier(&app.config().identifier) else {
        return;
    };
    let (Ok(data), Ok(new_profiles), Ok(projects)) = (
        app.path().data_dir(),
        crate::profiles::root(app),
        crate::projects::root(app),
    ) else {
        return;
    };
    let old_profiles = data.join(old_id).join("profiles");
    let Ok(entries) = fs::read_dir(projects) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.path().join("SilksongPath.props");
        if let Ok(text) = fs::read_to_string(&file)
            && let Some(changed) = repoint(&text, &old_profiles, &new_profiles)
        {
            let _ = fs::write(&file, changed);
        }
    }
}

/// `text` with paths inside the folder `old` moved to `new`, or None if it has none.
fn repoint(text: &str, old: &Path, new: &Path) -> Option<String> {
    let mut result = text.to_owned();
    // Paths are written with / or \ between folders, or in JSON with \ escaped as \\.
    for separator in ["/", "\\", "\\\\"] {
        result = result.replace(&spelled(old, separator), &spelled(new, separator));
    }
    (result != text).then_some(result)
}

/// `folder` with `separator` between its parts and after the last one.
fn spelled(folder: &Path, separator: &str) -> String {
    let text = folder.to_string_lossy();
    let parts: Vec<&str> = text.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    format!("{}{separator}", parts.join(separator))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_real_app_and_its_test_copies_move() {
        assert_eq!(
            old_identifier("com.totosmodloader.desktop").as_deref(),
            Some("com.modlauncher.desktop")
        );
        assert_eq!(
            old_identifier("com.totosmodloader.desktop.test").as_deref(),
            Some("com.modlauncher.desktop.test")
        );
        assert_eq!(old_identifier("com.totosmodloader.desktopx"), None);
        assert_eq!(old_identifier("com.modlauncher.desktop"), None);
    }

    #[test]
    fn moves_each_folder_once() {
        let base = std::env::temp_dir().join(format!("migrate-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let old = base.join("old.id");
        fs::create_dir_all(old.join("profiles").join("Default")).unwrap();
        fs::write(old.join("settings.json"), "{}").unwrap();

        move_folders(std::slice::from_ref(&base), "old.id", "new.id").unwrap();
        assert!(!old.exists());
        assert!(base.join("new.id/profiles/Default").is_dir());
        assert!(base.join("new.id/settings.json").is_file());

        // The old app ran again afterwards: its new folder stays where it is.
        fs::create_dir_all(&old).unwrap();
        move_folders(std::slice::from_ref(&base), "old.id", "new.id").unwrap();
        assert!(old.is_dir());
        assert!(base.join("new.id/settings.json").is_file());

        // Nothing to move.
        let empty = base.join("nothing");
        fs::create_dir_all(&empty).unwrap();
        move_folders(&[empty], "old.id", "new.id").unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn points_projects_at_the_new_profile_folder() {
        let old = Path::new(r"C:\Users\me\AppData\Roaming\com.modlauncher.desktop\profiles");
        let new = Path::new(r"C:\Users\me\AppData\Roaming\com.totosmodloader.desktop\profiles");
        let text = "<SilksongFolder>C:/Users/me/AppData/Roaming/com.modlauncher.desktop/profiles/IDK (dev)</SilksongFolder>";
        assert_eq!(
            repoint(text, old, new).as_deref(),
            Some(
                "<SilksongFolder>C:/Users/me/AppData/Roaming/com.totosmodloader.desktop/profiles/IDK (dev)</SilksongFolder>"
            )
        );
        let backslashes = r"C:\Users\me\AppData\Roaming\com.modlauncher.desktop\profiles\A";
        assert_eq!(
            repoint(backslashes, old, new).as_deref(),
            Some(r"C:\Users\me\AppData\Roaming\com.totosmodloader.desktop\profiles\A")
        );
        // Another folder, or the same name as part of a longer one, stays.
        assert_eq!(repoint("D:/Games/profiles/IDK", old, new), None);
        let longer = "C:/Users/me/AppData/Roaming/com.modlauncher.desktop/profiles-old/A";
        assert_eq!(repoint(longer, old, new), None);
    }

    #[test]
    fn points_dotnet_caches_at_the_new_folder() {
        let base = std::env::temp_dir().join(format!("migrate-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (old, new) = (base.join("old.id"), base.join("new.id"));
        let home = old.join(crate::dotnet::CLI_HOME);
        let cache = home.join(".dotnet").join("toolResolverCache").join("1");
        fs::create_dir_all(&cache).unwrap();
        let tool = |root: &Path| {
            let dll =
                root.join(r"dotnet-home\.nuget\packages\tcli\0.2.4\tools/net7.0/any/tcli.dll");
            serde_json::json!([{ "Name": "tcli", "PathToExecutable": dll }]).to_string()
        };
        fs::write(cache.join("tcli"), tool(&old)).unwrap();
        let package = home.join(".nuget").join("packages").join("p");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("readme.txt"), old.display().to_string()).unwrap();

        move_folders(std::slice::from_ref(&base), "old.id", "new.id").unwrap();
        let moved = new.join(crate::dotnet::CLI_HOME);
        let text = fs::read_to_string(moved.join(".dotnet/toolResolverCache/1/tcli")).unwrap();
        assert_eq!(text, tool(&new));
        // Downloaded packages are left as they are.
        let readme = fs::read_to_string(moved.join(".nuget/packages/p/readme.txt")).unwrap();
        assert_eq!(readme, old.display().to_string());
        fs::remove_dir_all(&base).unwrap();
    }
}
