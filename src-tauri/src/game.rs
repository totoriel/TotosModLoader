//! Finds Hollow Knight: Silksong installs from Steam, GOG and the Xbox app (on
//! Linux: Steam, including its Flatpak and Snap), and checks folders the user picks by hand.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub const STEAM_APP_ID: u32 = 1030300;
/// The game's program: the Windows build's .exe, or the native Linux build's binary.
#[cfg(windows)]
pub const EXE_NAME: &str = "Hollow Knight Silksong.exe";
#[cfg(not(windows))]
pub const EXE_NAME: &str = "Hollow Knight Silksong";
const WINDOWS_EXE_NAME: &str = "Hollow Knight Silksong.exe";
const DATA_DIR: &str = "Hollow Knight Silksong_Data";

/// Where an install came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Steam,
    Gog,
    Xbox,
    /// A folder the user chose: Humble's DRM-free download, a copy, etc.
    Manual,
}

#[derive(Clone, Debug, Serialize)]
pub struct GameInstall {
    pub store: Store,
    /// The folder that holds the game's program.
    pub path: PathBuf,
    /// BepInEx, the mod loader, is already in the game folder.
    pub bepinex: bool,
}

impl GameInstall {
    pub fn new(store: Store, path: PathBuf) -> Self {
        let bepinex = path.join("BepInEx").join("core").is_dir();
        Self {
            store,
            path,
            bepinex,
        }
    }
}

/// Every install found, in store order: Steam, GOG, Xbox app.
pub fn detect_all() -> Vec<GameInstall> {
    let candidates = steam_candidates()
        .into_iter()
        .map(|dir| (Store::Steam, dir))
        .chain(gog_candidates().into_iter().map(|dir| (Store::Gog, dir)))
        .chain(xbox_candidates().into_iter().map(|dir| (Store::Xbox, dir)));

    let mut found: Vec<GameInstall> = Vec::new();
    for (store, dir) in candidates {
        // Registry entries and manifests can outlive the files, so check the folder itself.
        let Some(path) = resolve_game_dir(&dir) else {
            continue;
        };
        if !found.iter().any(|g| same_path(&g.path, &path)) {
            found.push(GameInstall::new(store, path));
        }
    }
    found
}

/// The folder holding the game: `dir` itself, or its `Content` subfolder
/// (the Xbox app's layout). `None` if neither contains the game.
pub fn resolve_game_dir(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("Content")]
        .into_iter()
        .find(|d| is_game_dir(d))
}

fn is_game_dir(dir: &Path) -> bool {
    find_exe(dir).is_some()
}

/// The game's program in `dir`, if it sits next to Unity's matching `<name>_Data`
/// folder. A differently named one also counts, if its name mentions Silksong.
pub fn find_exe(dir: &Path) -> Option<PathBuf> {
    if dir.join(EXE_NAME).is_file() && dir.join(DATA_DIR).is_dir() {
        return Some(dir.join(EXE_NAME));
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|path| {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                return false;
            };
            path.is_file()
                && is_program(path)
                && stem.to_lowercase().contains("silksong")
                && dir.join(format!("{stem}_Data")).is_dir()
        })
}

/// A Windows .exe, or on Linux a binary Unity names `<name>` or `<name>.x86_64`.
fn is_program(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_ascii_lowercase());
    if cfg!(windows) {
        extension.is_some_and(|e| e == "exe")
    } else {
        extension.is_none_or(|e| e == "x86_64")
    }
}

/// The Windows version of the game is in `dir` (on Linux: a Steam copy that runs
/// through Proton, which the mod loader can't start).
pub fn has_windows_build(dir: &Path) -> bool {
    [dir.to_path_buf(), dir.join("Content")]
        .iter()
        .any(|d| d.join(WINDOWS_EXE_NAME).is_file() && d.join(DATA_DIR).is_dir())
}

/// Steam's own steam.exe, used to start Steam copies of the game.
#[cfg(windows)]
pub fn steam_exe() -> Option<PathBuf> {
    steam_roots()
        .into_iter()
        .map(|root| root.join("steam.exe"))
        .find(|exe| exe.is_file())
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        // Windows paths ignore case; Linux paths don't.
        _ if cfg!(windows) => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
        _ => a == b,
    }
}

// --- Steam: registry -> libraryfolders.vdf -> appmanifest_<app id>.acf ---

fn steam_candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in steam_roots() {
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        let mut libraries: Vec<PathBuf> = fs::read_to_string(&vdf)
            .map(|text| {
                vdf_values(&text, "path")
                    .into_iter()
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        if libraries.is_empty() {
            libraries.push(root);
        }
        for library in libraries {
            let steamapps = library.join("steamapps");
            let manifest = steamapps.join(format!("appmanifest_{STEAM_APP_ID}.acf"));
            let Ok(text) = fs::read_to_string(&manifest) else {
                continue;
            };
            if let Some(install_dir) = vdf_values(&text, "installdir").into_iter().next() {
                dirs.push(steamapps.join("common").join(install_dir));
            }
        }
    }
    dirs
}

#[cfg(windows)]
fn steam_roots() -> Vec<PathBuf> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    };
    let read = |hive, key: &str, value: &str| {
        RegKey::predef(hive)
            .open_subkey(key)
            .and_then(|k| k.get_value::<String, _>(value))
            .ok()
    };
    [
        read(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        read(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        Some(r"C:\Program Files (x86)\Steam".to_owned()),
    ]
    .into_iter()
    .flatten()
    .map(PathBuf::from)
    .collect()
}

/// Steam's folders: the usual install, its older `~/.steam` links, Flatpak and Snap.
#[cfg(not(windows))]
fn steam_roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut candidates: Vec<PathBuf> = dirs::data_dir()
        .map(|d| d.join("Steam"))
        .into_iter()
        .collect();
    candidates.extend(
        [
            ".local/share/Steam",
            ".steam/steam",
            ".steam/root",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            "snap/steam/common/.local/share/Steam",
        ]
        .into_iter()
        .map(|dir| home.join(dir)),
    );
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in candidates {
        if dir.join("steamapps").is_dir() && !roots.iter().any(|r| same_path(r, &dir)) {
            roots.push(dir);
        }
    }
    roots
}

/// Values of every `"key" "value"` line named `key`, in Valve's KeyValues text
/// format (libraryfolders.vdf, appmanifest_*.acf).
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let mut tokens = quoted_strings(line).into_iter();
            match (tokens.next(), tokens.next()) {
                (Some(k), Some(v)) if k.eq_ignore_ascii_case(key) => Some(v),
                _ => None,
            }
        })
        .collect()
}

/// The `"…"` strings on a line, with `\\` and `\"` unescaped.
fn quoted_strings(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => s.extend(chars.next()),
                '"' => break,
                c => s.push(c),
            }
        }
        out.push(s);
    }
    out
}

// --- GOG: the GOG installers record each game in the registry ---

#[cfg(windows)]
fn gog_candidates() -> Vec<PathBuf> {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let Ok(games) =
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\WOW6432Node\GOG.com\Games")
    else {
        return Vec::new();
    };
    games
        .enum_keys()
        .flatten()
        .filter_map(|id| games.open_subkey(id).ok())
        .filter(|game| {
            game.get_value::<String, _>("gameName")
                .is_ok_and(|name| name.to_lowercase().contains("silksong"))
        })
        .filter_map(|game| game.get_value::<String, _>("path").ok())
        .map(PathBuf::from)
        .collect()
}

#[cfg(not(windows))]
fn gog_candidates() -> Vec<PathBuf> {
    Vec::new()
}

// --- Xbox app / PC Game Pass: games go in "XboxGames"-style folders, which the
// app lists in a `.GamingRoot` file at the root of each drive ---

fn xbox_candidates() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for drive in fixed_drives() {
        if let Ok(bytes) = fs::read(drive.join(".GamingRoot")) {
            roots.extend(
                parse_gaming_root(&bytes)
                    .into_iter()
                    .map(|dir| drive.join(dir)),
            );
        }
        roots.push(drive.join("XboxGames"));
    }
    roots.sort();
    roots.dedup();
    roots
        .iter()
        .filter_map(|root| fs::read_dir(root).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .to_lowercase()
                .contains("silksong")
        })
        .map(|entry| entry.path())
        .collect()
}

/// `.GamingRoot` is "RGBX", a 4-byte header field, then NUL-terminated
/// UTF-16LE folder paths relative to the drive.
fn parse_gaming_root(bytes: &[u8]) -> Vec<String> {
    if bytes.len() < 8 || &bytes[..4] != b"RGBX" {
        return Vec::new();
    }
    let (pairs, _) = bytes[8..].as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    units
        .split(|&unit| unit == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// Local hard drives only: network and removable drives can take seconds to answer.
#[cfg(windows)]
fn fixed_drives() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;

    // SAFETY: no arguments; returns a bitmask of drive letters.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1u32 << i) != 0)
        .map(|i| format!("{}:\\", char::from(b'A' + i)))
        .filter(|root| {
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
            unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
        })
        .map(PathBuf::from)
        .collect()
}

#[cfg(not(windows))]
fn fixed_drives() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_library_paths_and_install_dir() {
        let libraries = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps"
		{
			"1030300"		"9870488007"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
	}
}"#;
        assert_eq!(
            vdf_values(libraries, "path"),
            [r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]
        );

        let manifest = "\"AppState\"\n{\n\t\"appid\"\t\t\"1030300\"\n\t\"installdir\"\t\t\"Hollow Knight Silksong\"\n}";
        assert_eq!(
            vdf_values(manifest, "installdir"),
            ["Hollow Knight Silksong"]
        );
    }

    #[test]
    fn reads_gaming_root() {
        // Same bytes as a real C:\.GamingRoot.
        let mut bytes = b"RGBX\x01\x00\x00\x00".to_vec();
        bytes.extend("XboxGames\0".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(parse_gaming_root(&bytes), ["XboxGames"]);
        assert!(parse_gaming_root(b"nope").is_empty());
    }

    #[test]
    fn finds_the_linux_build_and_spots_the_windows_one() {
        let root =
            std::env::temp_dir().join(format!("silksong-builds-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(DATA_DIR)).unwrap();
        fs::write(root.join(WINDOWS_EXE_NAME), b"").unwrap();
        // The Windows build alone is the game only on Windows.
        assert_eq!(find_exe(&root).is_some(), cfg!(windows));
        assert!(has_windows_build(&root));
        if !cfg!(windows) {
            fs::write(root.join("Hollow Knight Silksong"), b"").unwrap();
            assert_eq!(find_exe(&root), Some(root.join("Hollow Knight Silksong")));
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn finds_game_in_folder_or_its_content_subfolder() {
        let root =
            std::env::temp_dir().join(format!("silksong-detect-test-{}", std::process::id()));
        let content = root.join("Content");
        fs::create_dir_all(content.join(DATA_DIR)).unwrap();
        fs::write(content.join(EXE_NAME), b"").unwrap();

        assert_eq!(resolve_game_dir(&root), Some(content.clone()));
        assert_eq!(resolve_game_dir(&content), Some(content.clone()));
        assert_eq!(resolve_game_dir(&content.join(DATA_DIR)), None);

        fs::remove_dir_all(&root).unwrap();
    }
}
