//! The .NET SDK that builds mods. The community's mod template needs .NET 10 or
//! newer. If the PC already has one, it's used; otherwise the launcher downloads
//! Microsoft's official SDK into its own folder: no admin rights, nothing
//! installed system-wide, checked against Microsoft's published SHA-512.

use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use tauri::{AppHandle, Emitter, Manager};

const MIN_MAJOR: u32 = 10;
const RELEASES_URL: &str =
    "https://builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json";
/// Microsoft's name for this kind of PC, and the archive its SDK comes in.
#[cfg(all(windows, target_arch = "aarch64"))]
const RID: &str = "win-arm64";
#[cfg(all(windows, not(target_arch = "aarch64")))]
const RID: &str = "win-x64";
#[cfg(all(not(windows), target_arch = "aarch64"))]
const RID: &str = "linux-arm64";
#[cfg(all(not(windows), not(target_arch = "aarch64")))]
const RID: &str = "linux-x64";
#[cfg(windows)]
const ARCHIVE: &str = ".zip";
#[cfg(not(windows))]
const ARCHIVE: &str = ".tar.gz";

#[derive(Clone, Serialize)]
pub struct SdkStatus {
    ready: bool,
    version: Option<String>,
    /// "system" (already on the PC) or "launcher" (downloaded by the launcher).
    source: Option<String>,
}

/// Sent as "setup-progress" while the SDK downloads and unpacks.
#[derive(Clone, Serialize)]
struct SetupProgress {
    stage: &'static str,
    done: u64,
    total: u64,
}

/// A usable SDK: the dotnet program and its version.
#[derive(Clone)]
pub struct Sdk {
    pub exe: PathBuf,
    pub version: String,
    own: bool,
}

pub fn status(app: &AppHandle) -> SdkStatus {
    match find(app) {
        Some(sdk) => SdkStatus {
            ready: true,
            version: Some(sdk.version),
            source: Some(if sdk.own { "launcher" } else { "system" }.to_owned()),
        },
        None => SdkStatus {
            ready: false,
            version: None,
            source: None,
        },
    }
}

/// The launcher's own SDK if it has one, otherwise a new enough system SDK.
pub fn find(app: &AppHandle) -> Option<Sdk> {
    let own = own_dir(app)
        .ok()?
        .join(format!("dotnet{}", std::env::consts::EXE_SUFFIX));
    if own.is_file()
        && let Some(version) = newest_usable(&own)
    {
        return Some(Sdk {
            exe: own,
            version,
            own: true,
        });
    }
    let system = PathBuf::from("dotnet");
    newest_usable(&system).map(|version| Sdk {
        exe: system,
        version,
        own: false,
    })
}

/// A `dotnet` command for `sdk`, quiet and without a console window.
pub fn command(app: &AppHandle, sdk: &Sdk) -> Command {
    tool_command(app, sdk, &sdk.exe)
}

/// Runs `program` (dotnet, or a .NET tool) with `sdk`'s environment.
pub fn tool_command(app: &AppHandle, sdk: &Sdk, program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1");
    if let Ok(home) = cli_home(app) {
        // Keeps installed templates and tools in the launcher's folder.
        command.env("DOTNET_CLI_HOME", home);
    }
    if sdk.own
        && let Some(dir) = sdk.exe.parent()
    {
        // The template's build runs `dotnet` again itself, so it must find this SDK first.
        let existing = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&existing)),
        )
        .unwrap_or_else(|_| OsString::from(dir));
        command
            .env("PATH", path)
            .env("DOTNET_ROOT", dir)
            .env("DOTNET_MULTILEVEL_LOOKUP", "0");
    }
    hide_window(&mut command);
    command
}

/// Console programs started from a window app would otherwise flash a console window.
pub fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// The newest SDK of version `MIN_MAJOR` or later that `dotnet` lists.
fn newest_usable(dotnet: &Path) -> Option<String> {
    let mut command = Command::new(dotnet);
    command.arg("--list-sdks").env("DOTNET_NOLOGO", "1");
    hide_window(&mut command);
    let output = command.output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|version| major(version).is_some_and(|m| m >= MIN_MAJOR))
        .max_by_key(|version| version_key(version))
        .map(str::to_owned)
}

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

fn version_key(version: &str) -> Vec<u32> {
    version
        .split(['.', '-'])
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

fn own_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("dotnet"))
        .map_err(|e| e.to_string())
}

/// .NET's home folder (installed templates, tools, packages), in the app's local data folder.
pub const CLI_HOME: &str = "dotnet-home";

fn cli_home(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join(CLI_HOME))
        .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct Releases {
    #[serde(rename = "latest-sdk")]
    latest_sdk: String,
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    sdk: Option<SdkFiles>,
}

#[derive(Deserialize)]
struct SdkFiles {
    version: String,
    files: Vec<SdkFile>,
}

#[derive(Deserialize)]
struct SdkFile {
    name: String,
    rid: Option<String>,
    url: String,
    hash: String,
}

/// Downloads the latest .NET 10 SDK into the launcher's folder. Returns its version.
pub async fn install(app: &AppHandle, client: &reqwest::Client) -> Result<String, String> {
    let releases: Releases = client
        .get(RELEASES_URL)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("Couldn't reach Microsoft's download site: {e}"))?
        .json()
        .await
        .map_err(|e| format!("Unexpected answer from Microsoft's download site: {e}"))?;
    let file = releases
        .releases
        .into_iter()
        .filter_map(|r| r.sdk)
        .find(|sdk| sdk.version == releases.latest_sdk)
        .and_then(|sdk| {
            sdk.files
                .into_iter()
                .find(|f| f.rid.as_deref() == Some(RID) && f.name.ends_with(ARCHIVE))
        })
        .ok_or("Microsoft's download site doesn't list an SDK for this PC.")?;
    if !file.url.starts_with("https://") {
        return Err("Refusing a download that isn't over HTTPS.".to_owned());
    }

    let base = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let zip_path = base.join(format!("dotnet-sdk-download{ARCHIVE}"));
    let result = download_and_unpack(app, client, &file, &zip_path, &base).await;
    let _ = fs::remove_file(&zip_path);
    result?;
    Ok(releases.latest_sdk)
}

async fn download_and_unpack(
    app: &AppHandle,
    client: &reqwest::Client,
    file: &SdkFile,
    zip_path: &Path,
    base: &Path,
) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("Downloading .NET failed: {e}");
    let mut response = client
        .get(&file.url)
        .timeout(Duration::from_secs(60 * 60))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| failed(&e))?;
    let total = response.content_length().unwrap_or(0);
    let mut out = fs::File::create(zip_path).map_err(|e| failed(&e))?;
    let mut hasher = Sha512::new();
    let mut done = 0u64;
    let mut last_report = Instant::now();
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(&e))? {
        out.write_all(&chunk).map_err(|e| failed(&e))?;
        hasher.update(&chunk);
        done += chunk.len() as u64;
        if last_report.elapsed() > Duration::from_millis(150) {
            last_report = Instant::now();
            let _ = app.emit(
                "setup-progress",
                SetupProgress {
                    stage: "Downloading",
                    done,
                    total,
                },
            );
        }
    }
    out.flush().map_err(|e| failed(&e))?;
    drop(out);

    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !actual.eq_ignore_ascii_case(file.hash.trim()) {
        return Err(
            "The download was damaged (its checksum doesn't match Microsoft's). Try again."
                .to_owned(),
        );
    }

    let app = app.clone();
    let (zip_path, base) = (zip_path.to_owned(), base.to_owned());
    tauri::async_runtime::spawn_blocking(move || unpack(&app, &zip_path, &base))
        .await
        .map_err(|e| e.to_string())?
}

/// Unpacks into a temporary folder, then swaps it in, so a half-finished
/// unpack never looks like a working SDK.
fn unpack(app: &AppHandle, archive: &Path, base: &Path) -> Result<(), String> {
    let partial = base.join("dotnet.partial");
    let _ = fs::remove_dir_all(&partial);
    unpack_into(app, archive, &partial)?;
    let target = base.join("dotnet");
    let _ = fs::remove_dir_all(&target);
    fs::rename(&partial, &target).map_err(|e| format!("Unpacking .NET failed: {e}"))
}

/// Windows: the SDK is a zip.
#[cfg(windows)]
fn unpack_into(app: &AppHandle, zip_path: &Path, partial: &Path) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("Unpacking .NET failed: {e}");
    let reader = fs::File::open(zip_path).map_err(|e| failed(&e))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(reader)).map_err(|e| failed(&e))?;
    let total = archive.len() as u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| failed(&e))?;
        let Some(path) = entry.enclosed_name() else {
            continue;
        };
        let dest = partial.join(path);
        if entry.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| failed(&e))?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| failed(&e))?;
        }
        let mut out = fs::File::create(&dest).map_err(|e| failed(&e))?;
        io::copy(&mut entry, &mut out).map_err(|e| failed(&e))?;
        if i % 200 == 0 {
            let _ = app.emit(
                "setup-progress",
                SetupProgress {
                    stage: "Unpacking",
                    done: i as u64,
                    total,
                },
            );
        }
    }
    Ok(())
}

/// Linux: the SDK is a .tar.gz (which keeps its programs runnable). Progress is how
/// much of the download has been read.
#[cfg(not(windows))]
fn unpack_into(app: &AppHandle, archive: &Path, partial: &Path) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("Unpacking .NET failed: {e}");
    let file = fs::File::open(archive).map_err(|e| failed(&e))?;
    let total = file.metadata().map_or(0, |m| m.len());
    let read = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counted = Counted {
        inner: io::BufReader::new(file),
        read: read.clone(),
    };
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(counted));
    fs::create_dir_all(partial).map_err(|e| failed(&e))?;
    let mut last_report = Instant::now();
    for entry in tar.entries().map_err(|e| failed(&e))? {
        let mut entry = entry.map_err(|e| failed(&e))?;
        // `unpack_in` refuses paths that would land outside the folder.
        entry.unpack_in(partial).map_err(|e| failed(&e))?;
        if last_report.elapsed() > Duration::from_millis(150) {
            last_report = Instant::now();
            let _ = app.emit(
                "setup-progress",
                SetupProgress {
                    stage: "Unpacking",
                    done: read.load(std::sync::atomic::Ordering::Relaxed),
                    total,
                },
            );
        }
    }
    Ok(())
}

/// A reader that counts the bytes read through it.
#[cfg(not(windows))]
struct Counted<R> {
    inner: R,
    read: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

#[cfg(not(windows))]
impl<R: io::Read> io::Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read
            .fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert_eq!(major("10.0.405"), Some(10));
        assert!(version_key("10.0.405") > version_key("10.0.100"));
        assert!(version_key("10.1.100") > version_key("10.0.999"));
    }
}
