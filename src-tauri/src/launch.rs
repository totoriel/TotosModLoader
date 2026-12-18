//! Starting the game, with a profile's mods or without any.
//!
//! BepInEx is started by Doorstop, and each launch says whether to start BepInEx and
//! from which profile, so profiles never have to be copied into the game folder.
//! - Windows: a `winhttp.dll` in the game folder that Windows loads along with the
//!   game, told what to do by launch options.
//! - Linux (the native build): `libdoorstop.so` from the profile, preloaded into the
//!   game and told what to do by environment variables, the way BepInEx's own
//!   `run_bepinex.sh` does it.

#[cfg(not(windows))]
use std::ffi::OsString;
use std::{fs, path::Path, process::Command};

use crate::{
    game::{self, Store},
    profiles::Profile,
};

/// Written when the game folder has no Doorstop yet. Disabled, so starting the
/// game from Steam (or its .exe) stays unmodded; the launcher turns it on per launch.
#[cfg(windows)]
const DOORSTOP_CONFIG: &str = "\
# Added by Toto's Mod Loader. Mods only load when the game is started from it.
[General]
enabled = false
target_assembly = BepInEx\\core\\BepInEx.Preloader.dll
";

/// Doorstop's launch options for a launch with `preloader`'s BepInEx, or without mods.
#[cfg(windows)]
fn doorstop_args(preloader: Option<&Path>) -> Vec<std::ffi::OsString> {
    match preloader {
        Some(preloader) => vec![
            "--doorstop-enabled".into(),
            "true".into(),
            "--doorstop-target-assembly".into(),
            preloader.into(),
        ],
        None => vec!["--doorstop-enabled".into(), "false".into()],
    }
}

/// Gets the game folder ready for a launch with `profile_dir`'s BepInEx.
///
/// Windows: copies Doorstop from the profile into the game folder if the folder doesn't
/// have it, leaving an existing Doorstop (and its settings) alone.
#[cfg(windows)]
pub fn prepare_game_folder(
    _store: Store,
    game_dir: &Path,
    profile_dir: &Path,
) -> Result<(), String> {
    if game_dir.join("winhttp.dll").is_file() {
        return Ok(());
    }
    let failed = |e: std::io::Error| {
        format!("Couldn't add BepInEx's launcher files to the game folder: {e}")
    };
    fs::copy(
        profile_dir.join("winhttp.dll"),
        game_dir.join("winhttp.dll"),
    )
    .map_err(failed)?;
    let version = profile_dir.join(".doorstop_version");
    if version.is_file() {
        fs::copy(version, game_dir.join(".doorstop_version")).map_err(failed)?;
    }
    let config = game_dir.join("doorstop_config.ini");
    if !config.exists() {
        fs::write(config, DOORSTOP_CONFIG).map_err(failed)?;
    }
    Ok(())
}

/// Gets the game folder ready for a launch with `profile_dir`'s BepInEx.
///
/// Linux: modded Steam copies start directly (Steam can't pass on the preload), and
/// `steam_appid.txt` lets the game run without Steam starting it.
#[cfg(not(windows))]
pub fn prepare_game_folder(
    store: Store,
    game_dir: &Path,
    _profile_dir: &Path,
) -> Result<(), String> {
    let file = game_dir.join("steam_appid.txt");
    if store != Store::Steam || file.exists() {
        return Ok(());
    }
    fs::write(&file, game::STEAM_APP_ID.to_string())
        .map_err(|e| format!("Couldn't add steam_appid.txt to the game folder: {e}"))
}

/// `steam_appid.txt` in the game folder lets a Steam copy run when it's started by its
/// program rather than by Steam (Steam would otherwise restart it through itself).
pub fn steam_app_id(game_dir: &Path) -> Result<(), String> {
    let file = game_dir.join("steam_appid.txt");
    if file.exists() {
        return Ok(());
    }
    fs::write(&file, game::STEAM_APP_ID.to_string())
        .map_err(|e| format!("Couldn't add steam_appid.txt to the game folder: {e}"))
}

/// The game's program itself (never through Steam, which won't start a second copy),
/// with `profile`'s BepInEx: how the editing copy starts (editing.rs).
#[cfg(windows)]
pub fn direct_command(store: Store, game_dir: &Path, profile: &Profile) -> Result<Command, String> {
    if store == Store::Steam {
        steam_app_id(game_dir)?;
    }
    let exe = game::find_exe(game_dir).ok_or("Can't find the game's .exe in its folder.")?;
    let mut command = Command::new(exe);
    command
        .current_dir(game_dir)
        .args(doorstop_args(Some(&profile.preloader())));
    Ok(command)
}

/// The game's program itself, with `profile`'s BepInEx: how the editing copy starts.
#[cfg(not(windows))]
pub fn direct_command(store: Store, game_dir: &Path, profile: &Profile) -> Result<Command, String> {
    game_command(store, game_dir, Some(profile))
}

/// Starts the game, with `mods`' BepInEx or without mods. Windows: through Steam for
/// Steam copies (so the overlay and achievements work), otherwise by running its .exe.
/// With `direct`, always by running its .exe: while the editor's copy of the game runs,
/// Steam thinks the game is running and wouldn't start another.
#[cfg(windows)]
pub fn start(
    store: Store,
    game_dir: &Path,
    mods: Option<&Profile>,
    direct: bool,
) -> Result<(), String> {
    if direct && store == Store::Steam {
        steam_app_id(game_dir)?;
    }
    let mut command = if store == Store::Steam
        && !direct
        && let Some(steam) = game::steam_exe()
    {
        let mut command = Command::new(steam);
        command
            .arg("-applaunch")
            .arg(game::STEAM_APP_ID.to_string());
        command
    } else {
        let exe = game::find_exe(game_dir).ok_or("Can't find the game's .exe in its folder.")?;
        let mut command = Command::new(exe);
        command.current_dir(game_dir);
        command
    };
    command
        .args(doorstop_args(mods.map(Profile::preloader).as_deref()))
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start the game: {e}"))
}

/// Starts the game, with `mods`' BepInEx or without mods. Linux: without mods, Steam
/// copies start through Steam (unless `direct`: see the Windows version); everything else
/// starts the game's program directly.
#[cfg(not(windows))]
pub fn start(
    store: Store,
    game_dir: &Path,
    mods: Option<&Profile>,
    direct: bool,
) -> Result<(), String> {
    if direct && store == Store::Steam {
        steam_app_id(game_dir)?;
    }
    let mut command = if mods.is_none() && store == Store::Steam && !direct {
        let mut command = Command::new("xdg-open");
        command.arg(format!("steam://rungameid/{}", game::STEAM_APP_ID));
        leave_appimage(&mut command);
        command
    } else {
        game_command(store, game_dir, mods)?
    };
    let mut child = command
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start the game: {e}"))?;
    // Collect its exit status when it closes, so it doesn't linger as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The game's program, set up to load `mods`' BepInEx.
#[cfg(not(windows))]
fn game_command(store: Store, game_dir: &Path, mods: Option<&Profile>) -> Result<Command, String> {
    let exe = game::find_exe(game_dir).ok_or("Can't find the game's program in its folder.")?;
    let mut command = Command::new(exe);
    command.current_dir(game_dir);
    leave_appimage(&mut command);
    if store == Store::Steam {
        command.env("SteamAppId", game::STEAM_APP_ID.to_string());
    }
    if let Some(profile) = mods {
        command.envs(doorstop_env(&profile.dir, &profile.preloader()));
    }
    Ok(command)
}

/// What `run_bepinex.sh` sets before starting the game: Doorstop's settings, and
/// `libdoorstop.so` (from the profile) preloaded into it.
#[cfg(not(windows))]
fn doorstop_env(profile_dir: &Path, preloader: &Path) -> Vec<(&'static str, OsString)> {
    let prepend = |var: &str, first: OsString| match inherited(var) {
        Some(rest) if !rest.is_empty() => {
            let mut value = first;
            value.push(":");
            value.push(rest);
            value
        }
        _ => first,
    };
    vec![
        ("DOORSTOP_ENABLED", "1".into()),
        ("DOORSTOP_TARGET_ASSEMBLY", preloader.into()),
        ("DOORSTOP_BOOT_CONFIG_OVERRIDE", "".into()),
        ("DOORSTOP_IGNORE_DISABLED_ENV", "0".into()),
        ("DOORSTOP_MONO_DLL_SEARCH_PATH_OVERRIDE", "".into()),
        ("DOORSTOP_MONO_DEBUG_ENABLED", "0".into()),
        ("DOORSTOP_MONO_DEBUG_ADDRESS", "127.0.0.1:10000".into()),
        ("DOORSTOP_MONO_DEBUG_SUSPEND", "0".into()),
        ("DOORSTOP_CLR_RUNTIME_CORECLR_PATH", ".so".into()),
        ("DOORSTOP_CLR_CORLIB_DIR", "".into()),
        (
            "LD_LIBRARY_PATH",
            prepend("LD_LIBRARY_PATH", profile_dir.into()),
        ),
        ("LD_PRELOAD", prepend("LD_PRELOAD", "libdoorstop.so".into())),
    ]
}

/// An AppImage runs the launcher with its own libraries and settings in the
/// environment (paths inside its mount, `$APPDIR`). The game must not inherit them.
#[cfg(not(windows))]
fn leave_appimage(command: &mut Command) {
    if std::env::var_os("APPDIR").is_none() {
        return;
    }
    for (key, _) in std::env::vars_os() {
        match inherited(&key.to_string_lossy()) {
            Some(value) => command.env(&key, value),
            None => command.env_remove(&key),
        };
    }
    command.env_remove("APPDIR").env_remove("APPIMAGE");
}

/// `var` as the game should see it: without the parts inside the AppImage's
/// mount, if the launcher runs from one. None if nothing is left.
#[cfg(not(windows))]
fn inherited(var: &str) -> Option<OsString> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let value = std::env::var_os(var)?;
    let Some(appdir) = std::env::var_os("APPDIR").filter(|d| !d.is_empty()) else {
        return Some(value);
    };
    let appdir = appdir.as_bytes();
    if !value.as_bytes().windows(appdir.len()).any(|w| w == appdir) {
        return Some(value);
    }
    let kept: Vec<&[u8]> = value
        .as_bytes()
        .split(|&b| b == b':')
        .filter(|part| !part.starts_with(appdir))
        .collect();
    (!kept.is_empty()).then(|| OsString::from_vec(kept.join(&b':')))
}

/// Process ids of running programs whose .exe is named `exe_name`.
#[cfg(windows)]
pub fn running(exe_name: &str) -> Vec<u32> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    let mut pids = Vec::new();
    // SAFETY: a process snapshot, walked with a correctly sized entry, then closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe_name) {
                pids.push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    pids
}

/// Process ids of running programs (of this user) whose program is named `exe_name`.
#[cfg(target_os = "linux")]
pub fn running(exe_name: &str) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            // Other users' processes can't be read, and aren't ours to close anyway.
            let exe = fs::read_link(entry.path().join("exe")).ok()?;
            let name = exe.file_name()?.to_string_lossy().into_owned();
            let name = name.strip_suffix(" (deleted)").unwrap_or(&name);
            (name == exe_name && is_alive(pid)).then_some(pid)
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn running(_exe_name: &str) -> Vec<u32> {
    Vec::new()
}

/// Closes these processes and waits (up to 10 s each) until they're gone.
#[cfg(windows)]
pub fn stop(pids: &[u32]) {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        },
    };
    for &pid in pids {
        // SAFETY: the handle is checked, used for this one process, then closed.
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                continue; // Already gone.
            }
            TerminateProcess(handle, 1);
            WaitForSingleObject(handle, 10_000);
            CloseHandle(handle);
        }
    }
}

/// Asks these processes to close, waits (up to 10 s) until they're gone, and
/// ends any that are still there.
#[cfg(target_os = "linux")]
pub fn stop(pids: &[u32]) {
    use std::time::{Duration, Instant};
    let signal = |name: &str, pids: &[u32]| {
        if !pids.is_empty() {
            let _ = Command::new("kill")
                .arg(format!("-{name}"))
                .args(pids.iter().map(u32::to_string))
                .status();
        }
    };
    signal("TERM", pids);
    let started = Instant::now();
    let mut left: Vec<u32> = pids.to_vec();
    while !left.is_empty() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        left.retain(|&pid| is_alive(pid));
    }
    signal("KILL", &left);
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn stop(_pids: &[u32]) {}

/// The process exists and hasn't finished (a finished one stays listed, as a
/// "zombie", until whoever started it collects its exit status).
#[cfg(target_os = "linux")]
fn is_alive(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        // "pid (name) state …": the name can contain anything, so look after its end.
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z') && !rest.starts_with('X'))
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn starts_the_linux_game_with_bepinex_and_closes_it() {
        let root = std::env::temp_dir().join(format!("launch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (game_dir, profile_dir) = (root.join("game"), root.join("profile"));
        fs::create_dir_all(game_dir.join("Hollow Knight Silksong_Data")).unwrap();
        fs::create_dir_all(&profile_dir).unwrap();
        // A real program under the game's name: `sleep`, so it runs until it's closed.
        fs::copy("/bin/sleep", game_dir.join(game::EXE_NAME)).unwrap();
        let profile = Profile::at(profile_dir.clone());

        prepare_game_folder(Store::Steam, &game_dir, &profile_dir).unwrap();
        let app_id = fs::read_to_string(game_dir.join("steam_appid.txt")).unwrap();
        assert_eq!(app_id, game::STEAM_APP_ID.to_string());

        let mut command = game_command(Store::Steam, &game_dir, Some(&profile)).unwrap();
        // The preload can't be found here (no BepInEx); the loader says so and goes on.
        let mut child = command
            .arg("60")
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let environ = fs::read(format!("/proc/{pid}/environ")).unwrap();
        let environ: Vec<String> = environ
            .split(|&b| b == 0)
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .collect();
        let has = |entry: &str| environ.iter().any(|e| e == entry);
        let starts = |prefix: &str| environ.iter().any(|e| e.starts_with(prefix));
        assert!(has("DOORSTOP_ENABLED=1"));
        assert!(has(&format!(
            "DOORSTOP_TARGET_ASSEMBLY={}",
            profile.preloader().display()
        )));
        assert!(has("SteamAppId=1030300"));
        assert!(starts("LD_PRELOAD=libdoorstop.so"));
        assert!(starts(&format!(
            "LD_LIBRARY_PATH={}",
            profile_dir.display()
        )));

        assert_eq!(running(game::EXE_NAME), [pid]);
        let waiter = std::thread::spawn(move || child.wait());
        stop(&[pid]);
        waiter.join().unwrap().unwrap();
        assert!(running(game::EXE_NAME).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
