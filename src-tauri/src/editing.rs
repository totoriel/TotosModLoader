//! The editing copy: a second copy of the game, next to the one being played, that the
//! live editor shows and changes (its game side is `bridge/ViewMode.cs`). It's started
//! from the game's program itself (Steam won't start a second copy) with the profile's
//! BepInEx and [`FLAG`]; it never saves, hides Hornet and follows the played copy's room.
//! It's only ever seen in the live editor: on Windows its window is kept off every
//! screen, out of the taskbar and Alt+Tab, and can't be clicked or focused
//! ([`keep_out_of_sight`]).
//!
//! Two things in the game's own files have to be worked around, and both are put back:
//! - Unity lets one copy run at a time when the game's `boot.config` says
//!   `single-instance=`. That line is left out only while the editing copy starts (Unity
//!   reads the file once, at start), then the original bytes go back. A copy is kept in
//!   the launcher's folder, so a crash in between is undone at the next start.
//! - Unity saves the window it opens with as the game's screen settings. The editing copy
//!   opens in a window, so the played copy's settings are kept beforehand and written
//!   back once it has started and again when it quits.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Child,
};

use crate::{game::Store, launch, profiles::Profile};

/// What tells the live editor plugin it's in the editing copy.
pub const FLAG: &str = "--toto-view";
/// The editing copy's window (never on screen: the size of the live editor's picture).
const WINDOW: (u32, u32) = (1920, 1080);
/// The line of `boot.config` that allows one copy at a time.
const SINGLE_INSTANCE: &str = "single-instance=";
const GUARD_BYTES: &str = "boot.config.original";
const GUARD_PATH: &str = "boot.config.path";

/// `boot.config`, kept as it was until the editing copy has started.
pub struct BootGuard {
    path: PathBuf,
    original: Vec<u8>,
    guard_dir: PathBuf,
}

impl BootGuard {
    /// Keeps `boot.config` and takes its single-instance line out (nothing to do if it
    /// has none).
    fn take(path: &Path, guard_dir: &Path) -> Result<Option<Self>, String> {
        let Ok(original) = fs::read(path) else {
            return Ok(None);
        };
        let text = String::from_utf8_lossy(&original);
        if !text
            .lines()
            .any(|line| line.trim_start().starts_with(SINGLE_INSTANCE))
        {
            return Ok(None);
        }
        let failed =
            |e: std::io::Error| format!("Couldn't prepare the game for a second copy: {e}");
        fs::create_dir_all(guard_dir).map_err(failed)?;
        fs::write(guard_dir.join(GUARD_BYTES), &original).map_err(failed)?;
        fs::write(
            guard_dir.join(GUARD_PATH),
            path.to_string_lossy().as_bytes(),
        )
        .map_err(failed)?;
        let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let edited: Vec<&str> = text
            .split(ending)
            .filter(|line| !line.trim_start().starts_with(SINGLE_INSTANCE))
            .collect();
        fs::write(path, edited.join(ending)).map_err(failed)?;
        Ok(Some(Self {
            path: path.to_owned(),
            original,
            guard_dir: guard_dir.to_owned(),
        }))
    }

    /// Writes the original back.
    pub fn restore(self) {
        if fs::write(&self.path, &self.original).is_ok() {
            let _ = fs::remove_file(self.guard_dir.join(GUARD_BYTES));
            let _ = fs::remove_file(self.guard_dir.join(GUARD_PATH));
        }
    }
}

/// Puts `boot.config` back if the launcher stopped before it could (call at start).
pub fn restore_after_crash(guard_dir: &Path) {
    let (Ok(original), Ok(path)) = (
        fs::read(guard_dir.join(GUARD_BYTES)),
        fs::read_to_string(guard_dir.join(GUARD_PATH)),
    ) else {
        return;
    };
    if fs::write(path.trim(), &original).is_ok() {
        let _ = fs::remove_file(guard_dir.join(GUARD_BYTES));
        let _ = fs::remove_file(guard_dir.join(GUARD_PATH));
    }
}

/// The game's `boot.config`, next to its program.
fn boot_config(exe: &Path) -> Option<PathBuf> {
    let stem = exe.file_stem()?.to_string_lossy().into_owned();
    Some(
        exe.parent()?
            .join(format!("{stem}_Data"))
            .join("boot.config"),
    )
}

/// Starts the editing copy with `profile`'s mods. `boot.config` stays changed until the
/// returned guard is restored (once the copy has started); the caller also puts the
/// screen settings back.
pub fn start(
    store: Store,
    game_dir: &Path,
    profile: &Profile,
    guard_dir: &Path,
) -> Result<(Child, Option<BootGuard>), String> {
    let exe =
        crate::game::find_exe(game_dir).ok_or("Can't find the game's program in its folder.")?;
    let guard = match boot_config(&exe) {
        Some(path) => BootGuard::take(&path, guard_dir)?,
        None => None,
    };
    let mut command = launch::direct_command(store, game_dir, profile)?;
    // Windows: its window starts hidden, if the game uses the start-up show state
    // (keep_out_of_sight handles it either way).
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.show_window(0);
    }
    command.args([
        FLAG,
        "-screen-fullscreen",
        "0",
        "-screen-width",
        &WINDOW.0.to_string(),
        "-screen-height",
        &WINDOW.1.to_string(),
    ]);
    match command.spawn() {
        Ok(child) => Ok((child, guard)),
        Err(e) => {
            if let Some(guard) = guard {
                guard.restore();
            }
            Err(format!("Couldn't start the editing copy: {e}"))
        }
    }
}

// --- Out of sight ---

/// Windows: one look at the editing copy's window (process `pid`), keeping it out of
/// sight: off every screen, out of the taskbar and Alt+Tab, never focused, and not
/// taking clicks. It keeps drawing (the live editor's picture is copied from it), so
/// it's moved away rather than hidden or minimised. Call it every few moments while the
/// copy runs: the game moves its window when it changes resolution. Returns whether
/// the window was there.
#[cfg(windows)]
pub fn keep_out_of_sight(pid: u32) -> bool {
    sight::keep(pid)
}

/// Linux: windows can't be kept out of sight the same way, so it stays where it opens.
#[cfg(not(windows))]
pub fn keep_out_of_sight(_pid: u32) -> bool {
    true
}

#[cfg(windows)]
mod sight {
    use windows_sys::{
        Win32::{
            Foundation::{HWND, LPARAM, RECT},
            UI::{
                Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled},
                WindowsAndMessaging::{
                    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetSystemMetrics, GetWindowLongPtrW,
                    GetWindowRect, GetWindowThreadProcessId, HWND_BOTTOM, IsWindowVisible,
                    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
                    SW_HIDE, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
                    SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, WS_EX_APPWINDOW,
                    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                },
            },
        },
        core::BOOL,
    };

    /// Unity's game window.
    const CLASS: &str = "UnityWndClass";
    /// How far past the screens' edge it goes.
    const GAP: i32 = 200;

    struct Search {
        pid: u32,
        found: Vec<HWND>,
    }

    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the Search that `windows` passes, alive for the whole call.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut pid = 0u32;
        // SAFETY: a window handle Windows just gave us, and a place for its process id.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == search.pid {
            let mut class = [0u16; 64];
            // SAFETY: a buffer with its length.
            let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
            if String::from_utf16_lossy(&class[..len.max(0) as usize]) == CLASS {
                search.found.push(hwnd);
            }
        }
        1
    }

    /// The process's game windows.
    fn windows(pid: u32) -> Vec<HWND> {
        let mut search = Search {
            pid,
            found: Vec::new(),
        };
        // SAFETY: `each` only reads the Search for the length of this call.
        unsafe { EnumWindows(Some(each), &mut search as *mut Search as LPARAM) };
        search.found
    }

    /// The rectangle around every screen.
    fn screens() -> RECT {
        // SAFETY: plain queries.
        unsafe {
            let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
            RECT {
                left,
                top,
                right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN),
                bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        }
    }

    pub fn keep(pid: u32) -> bool {
        let found = windows(pid);
        for &hwnd in &found {
            // SAFETY: calls on a window of the editing copy, which Windows checks (a
            // window that has just gone makes them fail, nothing more). The async ones
            // don't wait on the game, which may be busy loading.
            unsafe {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                let wanted = (style | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !WS_EX_APPWINDOW;
                let visible = IsWindowVisible(hwnd) != 0;
                if style != wanted {
                    // Out of the taskbar: it drops a window's button when it's hidden,
                    // and doesn't give a tool window one when it's shown again.
                    if visible {
                        ShowWindowAsync(hwnd, SW_HIDE);
                    }
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted as isize);
                }
                let mut at = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                GetWindowRect(hwnd, &mut at);
                let all = screens();
                let on_screen = at.right > all.left
                    && at.left < all.right
                    && at.bottom > all.top
                    && at.top < all.bottom;
                if on_screen {
                    let width = at.right - at.left;
                    SetWindowPos(
                        hwnd,
                        HWND_BOTTOM,
                        all.left - width - GAP,
                        all.top,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    );
                }
                if !visible || style != wanted {
                    // Shown (it draws only then), but off the screens.
                    ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
                }
                if IsWindowEnabled(hwnd) != 0 {
                    EnableWindow(hwnd, 0);
                }
            }
        }
        !found.is_empty()
    }
}

// --- The game's screen settings ---

/// The game's screen settings (Unity's `Screenmanager` preferences) as they were.
pub struct ScreenSettings(saved::Saved);

impl ScreenSettings {
    pub fn save() -> Self {
        Self(saved::save())
    }

    /// Writes them back (and removes ones that weren't there).
    pub fn restore(&self) {
        saved::restore(&self.0);
    }
}

/// Windows: values under the game's registry key.
#[cfg(windows)]
mod saved {
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, RegCloseKey, RegDeleteValueW,
            RegEnumValueW, RegOpenKeyExW, RegSetValueExW,
        },
    };

    const KEY: &str = r"Software\Team Cherry\Hollow Knight Silksong";
    const PREFIX: &str = "Screenmanager";

    /// (name, type, data) of each Screenmanager value; None if the key couldn't be read.
    pub type Saved = Option<Vec<(Vec<u16>, u32, Vec<u8>)>>;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open(access: u32) -> Option<HKEY> {
        let mut key: HKEY = std::ptr::null_mut();
        let name = wide(KEY);
        // SAFETY: a null-terminated key name and a place for the handle.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, access, &mut key) };
        (status == ERROR_SUCCESS).then_some(key)
    }

    fn values(key: HKEY) -> Vec<(Vec<u16>, u32, Vec<u8>)> {
        let mut out = Vec::new();
        let prefix: Vec<u16> = super::wide_prefix(PREFIX);
        for index in 0.. {
            let mut name = vec![0u16; 512];
            let mut name_len = name.len() as u32;
            let mut kind = 0u32;
            let mut data = vec![0u8; 4096];
            let mut data_len = data.len() as u32;
            // SAFETY: buffers with their sizes, as the call expects.
            let status = unsafe {
                RegEnumValueW(
                    key,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut data_len,
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            name.truncate(name_len as usize);
            data.truncate(data_len as usize);
            if name.starts_with(&prefix) {
                name.push(0);
                out.push((name, kind, data));
            }
        }
        out
    }

    pub fn save() -> Saved {
        let key = open(KEY_QUERY_VALUE)?;
        let list = values(key);
        // SAFETY: the handle opened above.
        unsafe { RegCloseKey(key) };
        Some(list)
    }

    pub fn restore(saved: &Saved) {
        let Some(saved) = saved else {
            return;
        };
        let Some(key) = open(KEY_QUERY_VALUE | KEY_SET_VALUE) else {
            return;
        };
        for (name, _, _) in values(key) {
            if !saved.iter().any(|(kept, _, _)| *kept == name) {
                // SAFETY: a null-terminated name of a value of this key.
                unsafe { RegDeleteValueW(key, name.as_ptr()) };
            }
        }
        for (name, kind, data) in saved {
            // SAFETY: the value's name, type and bytes as read before.
            unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    *kind,
                    data.as_ptr(),
                    data.len() as u32,
                )
            };
        }
        // SAFETY: the handle opened above.
        unsafe { RegCloseKey(key) };
    }
}

/// Linux: lines of Unity's preferences file.
#[cfg(not(windows))]
mod saved {
    use std::{fs, path::PathBuf};

    /// The Screenmanager lines; None if there's no file.
    pub type Saved = Option<Vec<String>>;

    fn file() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("unity3d")
                .join("Team Cherry")
                .join("Hollow Knight Silksong")
                .join("prefs"),
        )
    }

    fn is_screen(line: &str) -> bool {
        line.contains("name=\"Screenmanager")
    }

    pub fn save() -> Saved {
        let text = fs::read_to_string(file()?).ok()?;
        Some(
            text.lines()
                .filter(|l| is_screen(l))
                .map(str::to_owned)
                .collect(),
        )
    }

    pub fn restore(saved: &Saved) {
        let (Some(saved), Some(path)) = (saved, file()) else {
            return;
        };
        let Ok(text) = fs::read_to_string(&path) else {
            return;
        };
        let mut out: Vec<String> = text
            .lines()
            .filter(|l| !is_screen(l))
            .map(str::to_owned)
            .collect();
        let at = out
            .iter()
            .position(|l| l.trim_start().starts_with("</unity_prefs>"))
            .unwrap_or(out.len());
        out.splice(at..at, saved.iter().cloned());
        let _ = fs::write(path, out.join("\n") + "\n");
    }
}

#[cfg(windows)]
fn wide_prefix(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_single_instance_line_out_and_puts_it_back() {
        let dir = std::env::temp_dir().join(format!("boot-config-test-{}", std::process::id()));
        let guard_dir = dir.join("guard");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("boot.config");
        let original = b"gfx-threading-mode=6\r\nhdr-display-enabled=0\r\nsingle-instance=\r\nbuild-guid=5ba6\r\n";
        fs::write(&path, original).unwrap();
        let guard = BootGuard::take(&path, &guard_dir).unwrap().unwrap();
        let edited = fs::read_to_string(&path).unwrap();
        assert_eq!(
            edited,
            "gfx-threading-mode=6\r\nhdr-display-enabled=0\r\nbuild-guid=5ba6\r\n"
        );
        guard.restore();
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!guard_dir.join(GUARD_BYTES).exists());

        // After a crash in between, the next start puts it back.
        let guard = BootGuard::take(&path, &guard_dir).unwrap().unwrap();
        std::mem::forget(guard);
        assert_ne!(fs::read(&path).unwrap(), original);
        restore_after_crash(&guard_dir);
        assert_eq!(fs::read(&path).unwrap(), original);

        // Nothing to do without the line.
        fs::write(&path, b"build-guid=1\n").unwrap();
        assert!(BootGuard::take(&path, &guard_dir).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
