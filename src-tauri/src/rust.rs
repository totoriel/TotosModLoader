//! Mods written in Rust: a Cargo project that builds to WebAssembly (`mod.wasm`), run by
//! the Rust runtime plugin (`rust/` in this repository; Thunderstore package
//! [`RUNTIME`]). Mods reach the game through the toto crate (`rust/toto`), which each
//! project keeps a copy of in `.toto/`. Unlike Lua and Python mods, they're compiled: the
//! launcher uses the PC's Rust if it has one with WebAssembly, or installs its own copy
//! (rustup, into the launcher's folder), and builds with Cargo. Suggestions come from
//! rust-analyzer (code_intel.rs); this module adds the game's classes inside strings.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    dotnet,
    scripts::{self, Suggestion, Symbols, classes, field, hookable, members, open_call, split_at},
};

/// The runtime on Thunderstore, which Rust mods list as a dependency.
pub const RUNTIME: &str = "Totoriel-RustRuntime";
pub const RUNTIME_VERSION: &str = "1.0.0";
/// The runtime's plugin folder, zipped: the runtime and WACS, the WebAssembly interpreter.
const RUNTIME_ZIP: &[u8] = include_bytes!("../resources/rust/runtime.zip");
/// The icon new Rust mods start with (the publish checks ask for a real one).
pub const PLACEHOLDER_ICON: &[u8] = include_bytes!("../resources/rust/mod-icon.png");

/// The file the workspace opens first.
pub const ENTRY: &str = "src/lib.rs";
/// What makes a folder a Rust project.
pub const MARKER: &str = "Cargo.toml";
/// What the game runs: the built mod, in its plugin folder.
pub const WASM: &str = "mod.wasm";
/// What Rust builds mods for.
pub const TARGET: &str = "wasm32-unknown-unknown";
/// Where the runtime lists the game's classes, in a profile's BepInEx folder (shared/Symbols.cs).
pub const SYMBOLS_FILE: &str = "cache/rust-symbols.json";
/// The project's copy of the toto crate.
const API_DIR: &str = ".toto";
/// Files the mod brings (images, data): packed as they are, next to mod.wasm.
const ASSETS_DIR: &str = "assets";

/// The toto crate, as it goes into each project (keep the list in step with rust/toto/src).
const API_FILES: &[(&str, &str)] = &[
    ("Cargo.toml", include_str!("../../rust/toto/Cargo.toml")),
    ("src/lib.rs", include_str!("../../rust/toto/src/lib.rs")),
    (
        "src/events.rs",
        include_str!("../../rust/toto/src/events.rs"),
    ),
    ("src/ffi.rs", include_str!("../../rust/toto/src/ffi.rs")),
    ("src/game.rs", include_str!("../../rust/toto/src/game.rs")),
    ("src/hooks.rs", include_str!("../../rust/toto/src/hooks.rs")),
    ("src/math.rs", include_str!("../../rust/toto/src/math.rs")),
    ("src/obj.rs", include_str!("../../rust/toto/src/obj.rs")),
    ("src/tasks.rs", include_str!("../../rust/toto/src/tasks.rs")),
    ("src/value.rs", include_str!("../../rust/toto/src/value.rs")),
];

// --- New projects ---

/// The crate name for a mod name: "FasterHornet" → "faster_hornet".
fn crate_name(name: &str) -> String {
    let mut out = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() && previous_lower {
            out.push('_');
        }
        previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        out.push(c.to_ascii_lowercase());
    }
    const KEYWORDS: &[&str] = &[
        "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
        "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
        "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
        "where", "while", "async", "await", "dyn", "toto", "test", "core", "std", "alloc",
    ];
    if KEYWORDS.contains(&out.as_str()) {
        out.push_str("_mod");
    }
    out
}

/// Writes a new Rust project into `dir` (which must not exist yet).
pub fn create(dir: &Path, name: &str, author: &str, description: &str) -> Result<(), String> {
    let description = scripts::description_or_default(name, description);
    let readme = format!("# {}\n\n{description}\n", name.replace('_', " "));
    let toml = scripts::manifest_toml(
        name,
        author,
        &description,
        "Rust",
        (RUNTIME, RUNTIME_VERSION),
    );
    let cargo = format!(
        r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2024"
publish = false

# A Rust mod is a library the game runs as WebAssembly (mod.wasm).
[lib]
crate-type = ["cdylib"]

[dependencies]
# The game's objects and classes, and everything else mods can do (its guide:
# https://github.com/totoriel/TotosModLoader/blob/main/rust/README.md). The launcher
# keeps this copy up to date.
toto = {{ path = ".toto" }}

# The game runs mods through an interpreter, so fast code matters more than build time.
[profile.release]
opt-level = 3
panic = "abort"
debug = false

# This folder is a project of its own.
[workspace]
"#,
        crate_name = crate_name(name)
    );
    scripts::write_new(
        dir,
        &[
            ("Cargo.toml", cargo.as_bytes()),
            (
                ".cargo/config.toml",
                format!("# Rust mods are built for WebAssembly.\n[build]\ntarget = \"{TARGET}\"\n")
                    .as_bytes(),
            ),
            (ENTRY, starter(name).as_bytes()),
            (
                crate::live_edits::RUST_FILE_PATH,
                crate::live_edits::generate_rust(&[]).as_bytes(),
            ),
            ("README.md", readme.as_bytes()),
            ("thunderstore/thunderstore.toml", toml.as_bytes()),
            ("thunderstore/icon.png", PLACEHOLDER_ICON),
            (".gitignore", b"thunderstore/dist/\ntarget/\n"),
        ],
    )?;
    write_api(dir)
}

fn starter(name: &str) -> String {
    let title = name.replace('_', " ");
    format!(
        r#"//! {title}: a Hollow Knight: Silksong mod, in Rust.
//!
//! The game runs `main` when it starts. While the game runs (▶ Test in game), each
//! change you save is built and sent to it, and the mod starts again. `log!` writes to
//! the Game log below. Start typing for suggestions; everything mods can do is in the
//! Rust runtime's guide:
//! https://github.com/totoriel/TotosModLoader/blob/main/rust/README.md

use toto::*;

toto::entry!(main);

fn main() {{
    log!("{title} is running!");

    // Each time a scene (a room, a menu) finishes loading.
    on_scene(|name| log!("Now in {{name}}"));

    // Press F5 in the game.
    on_key("F5", || log!("F5 pressed!"));
}}
"#
    )
}

/// A file of the toto crate as it goes into a project: there, the crate is part of the
/// mod's workspace, so its own `[workspace]` (which keeps it out of this repository's)
/// goes.
fn vendored(relative: &str, text: &str) -> String {
    if relative != "Cargo.toml" {
        return text.to_owned();
    }
    text.lines()
        .filter(|line| {
            let line = line.trim();
            line != "[workspace]" && !line.starts_with("# Not part of the launcher's workspace")
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Puts the launcher's copy of the toto crate into a project (when it's missing or older).
pub fn write_api(dir: &Path) -> Result<(), String> {
    let api = dir.join(API_DIR);
    for (relative, text) in API_FILES {
        let path = api.join(relative);
        let text = vendored(relative, text);
        if fs::read_to_string(&path).is_ok_and(|now| now == text) {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Couldn't write {API_DIR}: {e}"))?;
        }
        fs::write(&path, text).map_err(|e| format!("Couldn't write {API_DIR}: {e}"))?;
    }
    Ok(())
}

// --- Rust itself: the PC's, or the launcher's own copy ---

/// A Rust that can build mods (or could, once it has the WebAssembly target).
#[derive(Clone)]
pub struct Toolchain {
    pub cargo: PathBuf,
    pub version: String,
    /// The launcher's own copy: where rustup keeps it (RUSTUP_HOME, CARGO_HOME).
    own: Option<(PathBuf, PathBuf)>,
}

#[derive(Clone, Serialize)]
pub struct RustStatus {
    /// Cargo and the WebAssembly target are there: mods can be built.
    ready: bool,
    version: Option<String>,
    /// "system" (already on the PC) or "launcher" (installed by the launcher).
    source: Option<String>,
    /// Rust is there but can't build for WebAssembly yet.
    needs_target: bool,
    /// rust-analyzer (the code suggestions) is there.
    analyzer: bool,
    /// rustup is there, so missing parts can be added.
    rustup: bool,
}

/// Sent as "rust-setup" while Rust installs: what rustup says.
#[derive(Clone, Serialize)]
struct SetupLine {
    line: String,
}

fn own_dirs(app: &AppHandle) -> Option<(PathBuf, PathBuf)> {
    let base = app.path().app_local_data_dir().ok()?.join("rust");
    Some((base.join("rustup"), base.join("cargo")))
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The launcher's own Rust if it has one, otherwise the PC's.
pub fn find(app: &AppHandle) -> Option<Toolchain> {
    if let Some((rustup_home, cargo_home)) = own_dirs(app) {
        let cargo = cargo_home.join("bin").join(exe("cargo"));
        if cargo.is_file() {
            let toolchain = Toolchain {
                cargo,
                version: String::new(),
                own: Some((rustup_home, cargo_home)),
            };
            if let Some(version) = version_of(&toolchain) {
                return Some(Toolchain {
                    version,
                    ..toolchain
                });
            }
        }
    }
    let mut candidates = vec![PathBuf::from("cargo")];
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".cargo").join("bin").join(exe("cargo")));
    }
    candidates.into_iter().find_map(|cargo| {
        let toolchain = Toolchain {
            cargo,
            version: String::new(),
            own: None,
        };
        version_of(&toolchain).map(|version| Toolchain {
            version,
            ..toolchain
        })
    })
}

/// "1.85.0" from `cargo --version`.
fn version_of(toolchain: &Toolchain) -> Option<String> {
    let output = command(toolchain, &toolchain.cargo)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace().nth(1).map(str::to_owned)
}

/// A command for one of Rust's programs, with the launcher's copy's settings if it's that
/// one, and without a console window. It runs in a neutral folder unless told otherwise
/// (a `rust-toolchain.toml` around the launcher would otherwise pick another Rust).
pub fn command(toolchain: &Toolchain, program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env("CARGO_TERM_COLOR", "never")
        .current_dir(std::env::temp_dir());
    if let Some((rustup_home, cargo_home)) = &toolchain.own {
        let existing = std::env::var_os("PATH").unwrap_or_default();
        let bin = cargo_home.join("bin");
        let path = std::env::join_paths(
            std::iter::once(bin.clone()).chain(std::env::split_paths(&existing)),
        )
        .unwrap_or_else(|_| bin.into_os_string());
        command
            .env("RUSTUP_HOME", rustup_home)
            .env("CARGO_HOME", cargo_home)
            .env("PATH", path)
            .env_remove("RUSTUP_TOOLCHAIN");
    }
    dotnet::hide_window(&mut command);
    command
}

/// Another of Rust's programs next to cargo (rustc, rustup), or by name.
fn sibling(toolchain: &Toolchain, name: &str) -> PathBuf {
    match toolchain.cargo.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(exe(name)),
        _ => PathBuf::from(name),
    }
}

fn sysroot(toolchain: &Toolchain) -> Option<PathBuf> {
    let output = command(toolchain, &sibling(toolchain, "rustc"))
        .args(["--print", "sysroot"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
}

fn has_target(toolchain: &Toolchain) -> bool {
    sysroot(toolchain).is_some_and(|root| root.join("lib").join("rustlib").join(TARGET).is_dir())
}

fn has_rustup(toolchain: &Toolchain) -> bool {
    command(toolchain, &sibling(toolchain, "rustup"))
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// rust-analyzer, the code suggestions: the toolchain's own (rustup's component), or one
/// on the PATH. It also needs the standard library's source (rust-src) to know `std`.
pub fn analyzer(toolchain: &Toolchain) -> Option<PathBuf> {
    if let Some(root) = sysroot(toolchain) {
        if !root.join("lib").join("rustlib").join("src").is_dir() {
            return None;
        }
        let path = root.join("bin").join(exe("rust-analyzer"));
        if path.is_file() {
            return Some(path);
        }
    }
    let path = PathBuf::from("rust-analyzer");
    command(toolchain, &path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
        .then_some(path)
}

pub fn status(app: &AppHandle) -> RustStatus {
    let Some(toolchain) = find(app) else {
        return RustStatus {
            ready: false,
            version: None,
            source: None,
            needs_target: false,
            analyzer: false,
            rustup: false,
        };
    };
    let target = has_target(&toolchain);
    RustStatus {
        ready: target,
        version: Some(toolchain.version.clone()),
        source: Some(
            if toolchain.own.is_some() {
                "launcher"
            } else {
                "system"
            }
            .to_owned(),
        ),
        needs_target: !target,
        analyzer: analyzer(&toolchain).is_some(),
        rustup: has_rustup(&toolchain),
    }
}

/// Runs a setup program, sending what it says as "rust-setup" events (rustup redraws its
/// progress bars with carriage returns: each one counts as a line).
fn run_setup(app: &AppHandle, mut command: Command) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start rustup: {e}"))?;
    let (tx, rx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut buffer = Vec::new();
            loop {
                buffer.clear();
                // A line ends at \n or \r.
                let mut byte = [0u8; 1];
                let mut ended = false;
                while let Ok(1) = std::io::Read::read(&mut reader, &mut byte) {
                    if byte[0] == b'\n' || byte[0] == b'\r' {
                        ended = true;
                        break;
                    }
                    buffer.push(byte[0]);
                }
                if !buffer.is_empty() {
                    let _ = tx.send(String::from_utf8_lossy(&buffer).trim().to_owned());
                }
                if !ended {
                    break;
                }
            }
        }));
    }
    drop(tx);
    let mut last = String::new();
    for line in rx {
        if line.is_empty() {
            continue;
        }
        let _ = app.emit("rust-setup", SetupLine { line: line.clone() });
        last = line;
    }
    for reader in readers {
        let _ = reader.join();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Setting up Rust failed: {last}"))
    }
}

/// rustup's name for this PC. On Windows, the launcher's own Rust is the GNU one: it brings
/// its own linker, so nothing else (Visual Studio) needs installing.
fn host() -> Option<(&'static str, &'static str)> {
    // (the toolchain to install, the rustup-init to download)
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(("x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"))
    } else if cfg!(all(windows, target_arch = "aarch64")) {
        Some(("aarch64-pc-windows-msvc", "aarch64-pc-windows-msvc"))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(("x86_64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"))
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(("aarch64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"))
    } else {
        None
    }
}

/// Installs Rust into the launcher's own folder with the official rustup: the stable
/// compiler, the WebAssembly target and rust-analyzer. Nothing outside that folder changes
/// (no PATH changes). The installer is checked against its published SHA-256.
pub async fn install(app: &AppHandle, client: &reqwest::Client) -> Result<(), String> {
    let (toolchain_host, init_host) = host().ok_or(
        "The launcher can't install Rust on this kind of PC: install it from rust-lang.org.",
    )?;
    let (rustup_home, cargo_home) = own_dirs(app).ok_or("No folder for the launcher's data.")?;
    let base = cargo_home.parent().ok_or("No folder for Rust.")?.to_owned();
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let url = format!(
        "https://static.rust-lang.org/rustup/dist/{init_host}/{}",
        exe("rustup-init")
    );
    let failed = |e: &dyn std::fmt::Display| format!("Downloading Rust's installer failed: {e}");
    let _ = app.emit(
        "rust-setup",
        SetupLine {
            line: "Downloading rustup…".to_owned(),
        },
    );
    let installer = client
        .get(&url)
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| failed(&e))?
        .bytes()
        .await
        .map_err(|e| failed(&e))?;
    let published = client
        .get(format!("{url}.sha256"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| failed(&e))?
        .text()
        .await
        .map_err(|e| failed(&e))?;
    let actual = format!("{:x}", Sha256::digest(&installer));
    if published.split_whitespace().next() != Some(actual.as_str()) {
        return Err("The download was damaged (its checksum doesn't match). Try again.".to_owned());
    }
    let path = base.join(exe("rustup-init"));
    fs::write(&path, &installer).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut command = Command::new(&path);
        command
            .args([
                "-y",
                "--no-modify-path",
                "--profile",
                "minimal",
                "--default-toolchain",
                "stable",
                "--default-host",
                toolchain_host,
                "--target",
                TARGET,
                "--component",
                "rust-analyzer",
                "--component",
                "rust-src",
            ])
            .env("RUSTUP_HOME", &rustup_home)
            .env("CARGO_HOME", &cargo_home)
            .env("RUSTUP_INIT_SKIP_PATH_CHECK", "yes")
            .env_remove("RUSTUP_TOOLCHAIN");
        dotnet::hide_window(&mut command);
        let result = run_setup(&app2, command);
        let _ = fs::remove_file(&path);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Adds what an existing Rust lacks: the WebAssembly target and rust-analyzer (with rustup).
pub fn add_parts(app: &AppHandle, toolchain: &Toolchain) -> Result<(), String> {
    let rustup = sibling(toolchain, "rustup");
    let mut target = command(toolchain, &rustup);
    target.args(["target", "add", TARGET]);
    run_setup(app, target)?;
    let mut analyzer = command(toolchain, &rustup);
    analyzer.args(["component", "add", "rust-analyzer", "rust-src"]);
    // Suggestions are a bonus: building works without them.
    let _ = run_setup(app, analyzer);
    Ok(())
}

// --- Building ---

/// A problem Cargo reported.
pub struct CargoProblem {
    /// Relative to the project (forward slashes), when it's in one of its files.
    pub file: Option<String>,
    pub line: u32,
    pub col: u32,
    /// "error" or "warning".
    pub severity: &'static str,
    pub code: String,
    pub message: String,
}

pub struct Built {
    pub success: bool,
    /// The mod, built.
    pub wasm: Option<PathBuf>,
    pub problems: Vec<CargoProblem>,
}

/// Builds the mod with Cargo (for WebAssembly, optimized). Cargo's progress and its
/// messages go to `on_line`.
pub fn build(toolchain: &Toolchain, dir: &Path, on_line: &dyn Fn(String)) -> Result<Built, String> {
    write_api(dir)?;
    let mut child = command(toolchain, &toolchain.cargo)
        .args([
            "build",
            "--release",
            "--target",
            TARGET,
            "--message-format=json",
        ])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start Cargo: {e}"))?;
    // (from stdout?, line)
    let (tx, rx) = mpsc::channel::<(bool, String)>();
    let mut readers = Vec::new();
    for (is_json, pipe) in [
        (
            true,
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ),
        (
            false,
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ),
    ] {
        let Some(pipe) = pipe else { continue };
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let _ = tx.send((is_json, line));
            }
        }));
    }
    drop(tx);
    let manifest = fs::canonicalize(dir.join("Cargo.toml")).ok();
    let mut built = Built {
        success: false,
        wasm: None,
        problems: Vec::new(),
    };
    for (is_json, line) in rx {
        if !is_json {
            let line = line.trim_end();
            // Cargo's own lines ("Compiling toto v1.0.0 (…)", "Finished …"); the
            // compiler's messages come as JSON.
            if !line.is_empty() {
                on_line(line.trim_start().to_owned());
            }
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match message.get("reason").and_then(Value::as_str) {
            Some("compiler-message") => {
                if let Some(problem) = read_problem(&message["message"], dir) {
                    if let Some(rendered) =
                        message.pointer("/message/rendered").and_then(Value::as_str)
                    {
                        for text in rendered.trim_end().lines() {
                            on_line(text.to_owned());
                        }
                    }
                    built.problems.push(problem);
                }
            }
            Some("compiler-artifact") => {
                let ours = message
                    .get("manifest_path")
                    .and_then(Value::as_str)
                    .and_then(|p| fs::canonicalize(p).ok())
                    .is_some_and(|p| Some(p) == manifest);
                if ours {
                    built.wasm = message
                        .get("filenames")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .find(|f| f.ends_with(".wasm"))
                        .map(PathBuf::from);
                }
            }
            Some("build-finished") => {
                built.success = message
                    .get("success")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            }
            _ => {}
        }
    }
    for reader in readers {
        let _ = reader.join();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    built.success &= status.success() && built.wasm.is_some();
    Ok(built)
}

/// One of the compiler's messages as a problem (None for notes, and for "aborting due to…").
fn read_problem(message: &Value, dir: &Path) -> Option<CargoProblem> {
    let severity = match message.get("level").and_then(Value::as_str)? {
        "error" | "error: internal compiler error" => "error",
        "warning" => "warning",
        _ => return None,
    };
    let text = message.get("message").and_then(Value::as_str)?.to_owned();
    if text.starts_with("aborting due to")
        || text.contains("warning emitted")
        || text.contains("warnings emitted")
    {
        return None;
    }
    let span = message
        .get("spans")
        .and_then(Value::as_array)
        .and_then(|spans| {
            spans
                .iter()
                .find(|s| s.get("is_primary").and_then(Value::as_bool) == Some(true))
                .or(spans.first())
        });
    let file = span
        .and_then(|s| s.get("file_name"))
        .and_then(Value::as_str)
        .map(|f| relative_to(dir, f));
    Some(CargoProblem {
        file,
        line: span
            .and_then(|s| s.get("line_start"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
        col: span
            .and_then(|s| s.get("column_start"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
        severity,
        code: message
            .pointer("/code/code")
            .and_then(Value::as_str)
            .unwrap_or("rustc")
            .to_owned(),
        message: text,
    })
}

/// A path from the compiler, relative to the project when it's in it (forward slashes).
fn relative_to(dir: &Path, file: &str) -> String {
    let file = file.replace('\\', "/");
    let root = dir.to_string_lossy().replace('\\', "/");
    let root = root.trim_end_matches('/');
    match file.strip_prefix(root) {
        Some(rest) => rest.trim_start_matches('/').to_owned(),
        None => file,
    }
}

/// Packs the built mod (and its `assets/` folder) into
/// `thunderstore/dist/<Team>-<Name>-<Version>.zip`. Returns its path.
pub fn pack(dir: &Path, wasm: &Path, on_line: &dyn Fn(String)) -> Result<PathBuf, String> {
    let bytes = fs::read(wasm).map_err(|e| format!("Couldn't read the built mod: {e}"))?;
    let mut files = vec![(WASM.to_owned(), bytes)];
    let assets = dir.join(ASSETS_DIR);
    if assets.is_dir() {
        for relative in scripts::package_files(&assets) {
            let bytes = fs::read(assets.join(&relative))
                .map_err(|e| format!("Couldn't read {ASSETS_DIR}/{relative}: {e}"))?;
            files.push((format!("{ASSETS_DIR}/{relative}"), bytes));
        }
    }
    scripts::pack_files(dir, on_line, files)
}

// --- In the game ---

/// The licenses of what the Rust runtime ships (WACS, FluentValidation, ObjectPool).
pub const NOTICES: &str = include_str!("../../rust/THIRD-PARTY-LICENSES.txt");

/// Puts the launcher's copy of the Rust runtime into a profile (or updates it), with its
/// libraries' license notices.
pub fn add_runtime(profile_dir: &Path) -> Result<(), String> {
    scripts::unpack_runtime(profile_dir, RUNTIME, RUNTIME_ZIP, NOTICES, "Rust")
}

/// Puts a new build into the test profile's copy of the mod, if it's installed there, so
/// the running game picks it up. Returns whether it did. The file is swapped in whole, so
/// the game never reads half of it.
pub fn send_build(profile_dir: &Path, installed_as: &str, wasm: &Path) -> bool {
    let mod_dir = profile_dir
        .join("BepInEx")
        .join("plugins")
        .join(installed_as);
    let target = mod_dir.join(WASM);
    if !target.is_file() {
        return false;
    }
    let partial = mod_dir.join(format!("{WASM}.launcher-saving"));
    fs::copy(wasm, &partial).is_ok() && fs::rename(&partial, &target).is_ok()
}

// --- Suggestions in the editor: the game's classes inside strings ---

/// Suggestions for the game's names inside a string (`class("…")`, `.get("…")`,
/// `before("…")`…), or None when the cursor isn't in such a string (rust-analyzer does
/// the rest).
pub fn complete(
    text: &str,
    line: u32,
    character: u32,
    symbols: Option<&Symbols>,
) -> Option<Vec<Suggestion>> {
    let (upto, before) = split_at(text, line, character)?;
    let word_len: usize = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum();
    let word = &before[before.len() - word_len..];
    let head = &before[..before.len() - word_len];
    let (call, inside) = in_string(head)?;
    let (function, argument) = open_call(call)?;
    let symbols = symbols?;
    // The code before the string, on earlier lines too, for what a name was set to.
    let earlier = &upto[..upto.len() - before.len()];
    let list = match (function, argument) {
        ("class" | "try_class" | "asset" | "is", 1) => classes(symbols, inside, word, false),
        ("component" | "component_at" | "add_component", 1) => classes(symbols, inside, word, true),
        ("before" | "after", 1) => match inside.rfind('.') {
            Some(dot) if symbols.find(&inside[..dot]).is_some() => {
                hookable(symbols, &inside[..dot], word)
            }
            _ => classes(symbols, inside, word, false),
        },
        ("get" | "try_get" | "set" | "try_set" | "call" | "try_call", 1) => {
            let receiver = receiver_before(call)?;
            let code = format!("{earlier}{}", &head[..head.len() - inside.len()]);
            let (class, statics) = infer(receiver, &code, symbols, 0)?;
            let methods = function.ends_with("call");
            let mut list = members(symbols, &class, statics, methods, word);
            if methods {
                // Methods get called by name: no brackets in the string.
                for item in &mut list {
                    item.2 = item.0.clone();
                }
            }
            list
        }
        _ => return None,
    };
    Some(list)
}

/// If the line ends inside a string: the code before its opening quote, and the string's
/// text so far. Not in comments; `'` is a character or a lifetime, not a string.
fn in_string(head: &str) -> Option<(&str, &str)> {
    let mut open: Option<usize> = None;
    let mut escaped = false;
    let mut previous = ' ';
    for (i, c) in head.char_indices() {
        match open {
            Some(_) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    open = None;
                }
            }
            None if c == '"' => open = Some(i),
            None if c == '/' && previous == '/' => return None,
            None => {}
        }
        previous = c;
    }
    open.map(|i| (&head[..i], &head[i + 1..]))
}

/// The expression before `.get(` at the end of `call`: `hero` in `hero.get(`,
/// `class("Time")` in `class("Time").set(`.
fn receiver_before(call: &str) -> Option<&str> {
    let before = call.trim_end().strip_suffix('(')?;
    // A turbofish: get::<i32>(
    let before = match before.rfind("::<") {
        Some(at) if before.ends_with('>') => &before[..at],
        _ => before,
    };
    let name_start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(before.len(), |(i, _)| i);
    let before = before[..name_start].trim_end().strip_suffix('.')?;
    Some(expression_end(before))
}

/// The last expression of `code`: a name, or a chain of calls and fields (`a.b("x").c()`).
fn expression_end(code: &str) -> &str {
    let code = code.trim_end();
    let mut depth = 0;
    let mut in_quotes = false;
    let mut start = code.len();
    for (i, c) in code.char_indices().rev() {
        if in_quotes {
            if c == '"' {
                in_quotes = false;
            }
            start = i;
            continue;
        }
        match c {
            '"' => in_quotes = true,
            ')' | ']' | '>' => depth += 1,
            '(' | '[' | '<' if depth > 0 => depth -= 1,
            '(' | '[' | '<' => break,
            _ if depth > 0 => {}
            c if c.is_alphanumeric() || c == '_' || c == '.' || c == ':' || c == '?' => {}
            _ => break,
        }
        start = i;
    }
    code[start..].trim_start_matches(['.', ':'])
}

/// What class an expression's value is, as far as the code before shows: the class, and
/// whether it's the class itself (its static members) rather than one of its objects.
fn infer(expression: &str, code: &str, symbols: &Symbols, depth: usize) -> Option<(String, bool)> {
    if depth > 6 {
        return None;
    }
    let mut expression = expression.trim();
    // Option and Result: what's inside.
    loop {
        if let Some(rest) = expression
            .strip_suffix(".unwrap()")
            .or_else(|| expression.strip_suffix('?'))
        {
            expression = rest.trim_end();
            continue;
        }
        let expect = expression
            .strip_suffix(')')
            .and_then(matching_open)
            .filter(|&open| expression[..open].ends_with(".expect"));
        match expect {
            Some(open) => expression = expression[..open - ".expect".len()].trim_end(),
            None => break,
        }
    }
    let first_string = |text: &str| -> Option<String> {
        let start = text.find('"')? + 1;
        let end = start + text[start..].find('"')?;
        Some(text[start..end].to_owned())
    };
    // A name: what it was set to.
    if expression.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return infer(assigned(code, expression)?, code, symbols, depth + 1);
    }
    // The last call: function(…) or receiver.method(…).
    let without_call = expression.strip_suffix(')')?;
    let open = matching_open(without_call)?;
    let arguments = &without_call[open + 1..];
    let callee = &without_call[..open];
    let callee = match callee.rfind("::<") {
        Some(at) if callee.ends_with('>') => &callee[..at],
        _ => callee,
    };
    let Some(dot) = callee.rfind('.') else {
        return match callee.trim() {
            "class" | "try_class" => {
                let name = first_string(arguments)?;
                Some((symbols.find(&name)?.full_name().to_owned(), true))
            }
            "find" | "find_in" | "make" => Some(("UnityEngine.GameObject".to_owned(), false)),
            _ => None,
        };
    };
    let (receiver, method) = (&callee[..dot], &callee[dot + 1..]);
    match method {
        "game_object" | "child" | "parent" => {
            return Some(("UnityEngine.GameObject".to_owned(), false));
        }
        "transform" => return Some(("UnityEngine.Transform".to_owned(), false)),
        "component" | "component_at" | "add_component" => {
            let name = first_string(arguments)?;
            return Some((symbols.find(&name)?.full_name().to_owned(), false));
        }
        _ => {}
    }
    let (class, statics) = infer(receiver, code, symbols, depth + 1)?;
    match method {
        "new" if statics => Some((class, false)),
        "get" | "try_get" => {
            let member = first_string(arguments)?;
            let type_name = member_type(symbols, &class, &member, false)?;
            Some((symbols.find(&type_name)?.full_name().to_owned(), false))
        }
        "call" | "try_call" => {
            let member = first_string(arguments)?;
            let type_name = member_type(symbols, &class, &member, true)?;
            Some((symbols.find(&type_name)?.full_name().to_owned(), false))
        }
        _ => None,
    }
}

/// Where the bracket closing `code` opens (code ends just before the closing one).
fn matching_open(code: &str) -> Option<usize> {
    let mut depth = 0;
    let mut in_quotes = false;
    for (i, c) in code.char_indices().rev() {
        match c {
            '"' => in_quotes = !in_quotes,
            _ if in_quotes => {}
            ')' => depth += 1,
            '(' if depth == 0 => return Some(i),
            '(' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// What `let name = …;` (or `let name: T = …;`) last set a name to, in `code`. A closure's
/// parameter from `when(…, |name|` is a game object.
fn assigned<'a>(code: &'a str, name: &str) -> Option<&'a str> {
    let mut found = None;
    let mut search = 0;
    while let Some(at) = code[search..].find("let ") {
        let start = search + at + 4;
        search = start;
        let rest = code[start..].trim_start();
        let rest = rest.strip_prefix("mut ").unwrap_or(rest).trim_start();
        let Some(after) = rest.strip_prefix(name) else {
            continue;
        };
        if after.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let Some(eq) = after.find('=') else {
            continue;
        };
        if after[..eq].contains(';') {
            continue;
        }
        let value = &after[eq + 1..];
        let end = value.find(';').unwrap_or(value.len());
        found = Some(value[..end].trim());
    }
    if found.is_none() {
        let watched = ["when(", "when_in(", "every(", "every_in("]
            .iter()
            .any(|watcher| code.contains(watcher));
        if watched && code.contains(&format!("|{name}|")) {
            return Some("find(\"\")");
        }
    }
    found
}

/// The type of a field or property (or what a method returns), from the class list.
fn member_type(symbols: &Symbols, class: &str, name: &str, method: bool) -> Option<String> {
    for t in symbols.lineage(class) {
        for member in t.members() {
            let (kind, rest) = member.split_at(1);
            let is_method = matches!(kind, "m" | "s");
            if is_method != method || !matches!(kind, "m" | "s" | "p" | "P" | "f" | "F") {
                continue;
            }
            let member_name = rest.split(['(', ':']).next().unwrap_or(rest).trim();
            if member_name == name {
                let type_name = rest.rsplit(':').next()?.trim();
                return Some(type_name.to_owned());
            }
        }
    }
    None
}

/// Without rust-analyzer: the toto crate's main functions, so suggestions still help.
pub fn general(word: &str) -> Vec<Suggestion> {
    const FUNCTIONS: &[(&str, &str)] = &[
        (
            "log!",
            "log!(\"…\"): writes to the game's log, like format!",
        ),
        ("warn!", "warn!(\"…\"): writes a warning to the game's log"),
        ("error!", "error!(\"…\"): writes an error to the game's log"),
        (
            "find",
            "find(path) -> Option<Obj>: the object at that path in any loaded scene",
        ),
        (
            "find_in",
            "find_in(scene, path) -> Option<Obj>: find() in one scene",
        ),
        (
            "class",
            "class(name) -> Class: a class of the game or of Unity, for its static members",
        ),
        ("try_class", "try_class(name) -> Option<Class>"),
        (
            "make",
            "make(kind, parent, name) -> Obj: a new interface element",
        ),
        (
            "asset",
            "asset(class, name) -> Option<Obj>: a sprite, font, sound… the game has loaded",
        ),
        ("on_update", "on_update(|dt| …): every frame"),
        (
            "on_scene",
            "on_scene(|name| …): each time a scene finishes loading",
        ),
        ("on_key", "on_key(\"F5\", || …): when a key is pressed"),
        (
            "later",
            "later(seconds, || …): once, after that many seconds",
        ),
        (
            "start",
            "start(async { … }): runs alongside the game; wait(s).await pauses it",
        ),
        ("wait", "wait(seconds).await: pauses a task"),
        (
            "next_frame",
            "next_frame().await: pauses a task until the next frame",
        ),
        (
            "wait_until",
            "wait_until(|| …).await: pauses a task until something is true",
        ),
        (
            "listen",
            "listen(&event, |args| …): when one of the game's events fires",
        ),
        (
            "when",
            "when(path, |obj| …): once for each time an object appears",
        ),
        (
            "every",
            "every(path, |obj| …): every frame while an object is there",
        ),
        (
            "before",
            "before(\"Class.Method\", |hook| …): runs before one of the game's methods",
        ),
        (
            "after",
            "after(\"Class.Method\", |hook| …): runs after one of the game's methods",
        ),
        (
            "setting",
            "setting(name, default, description): a setting players can change",
        ),
        (
            "func",
            "func(|args| …) -> Func: a function for C# code that wants one",
        ),
        ("vec2", "vec2(x, y) -> Vec2"),
        ("vec3", "vec3(x, y, z) -> Vec3"),
        ("color", "color(r, g, b, a) -> Color (0 to 1)"),
        ("rotation", "rotation(x, y, z) -> Quat (degrees)"),
        ("mod_name", "mod_name() -> String"),
        ("mod_folder", "mod_folder() -> String: where mod.wasm is"),
        ("read_text", "read_text(path) -> Result<String, Error>"),
        ("write_text", "write_text(path, text) -> Result<(), Error>"),
        ("random", "random() -> f64: from 0 up to 1"),
        ("key_held", "key_held(\"LeftShift\") -> bool"),
        ("time", "time() -> f64: seconds since the game started"),
    ];
    FUNCTIONS
        .iter()
        .filter(|(name, _)| name.starts_with(word))
        .map(|(name, doc)| {
            (
                (*name).to_owned(),
                3,
                (*name).to_owned(),
                Some((*doc).to_owned()),
            )
        })
        .chain(field_names(word))
        .collect()
}

fn field_names(word: &str) -> impl Iterator<Item = Suggestion> + '_ {
    ["Obj", "Class", "Value", "Hook", "Vec2", "Vec3", "Color"]
        .into_iter()
        .filter(move |name| name.starts_with(word))
        .map(|name| field(name, "From the toto crate."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_crates() {
        assert_eq!(crate_name("FasterHornet"), "faster_hornet");
        assert_eq!(crate_name("my_mod2"), "my_mod2");
        assert_eq!(crate_name("ABC"), "abc");
        assert_eq!(crate_name("Self"), "self_mod");
    }

    #[test]
    fn writes_new_projects_that_name_the_api() {
        let dir = std::env::temp_dir().join(format!("rust-project-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create(&dir, "FasterHornet", "Tester", "").unwrap();
        let cargo = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"faster_hornet\""));
        assert!(cargo.contains("toto = { path = \".toto\" }"));
        assert!(
            fs::read_to_string(dir.join(".cargo/config.toml"))
                .unwrap()
                .contains(TARGET)
        );
        assert!(
            fs::read_to_string(dir.join(ENTRY))
                .unwrap()
                .contains("toto::entry!(main);")
        );
        assert!(dir.join(".toto/src/lib.rs").is_file());
        // The crate is part of the mod's workspace there (two roots would stop Cargo).
        let api = fs::read_to_string(dir.join(".toto/Cargo.toml")).unwrap();
        assert!(
            api.contains("name = \"toto\"") && !api.contains("[workspace]"),
            "{api}"
        );
        assert!(dir.join("LiveEdits/live_edits.rs").is_file());
        // Writing the API again changes nothing.
        write_api(&dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_cargo_problems() {
        let dir = Path::new("C:/Mods/MyMod");
        let message = serde_json::json!({
            "level": "error",
            "message": "cannot find value `x` in this scope",
            "code": { "code": "E0425" },
            "spans": [{ "file_name": "src\\lib.rs", "line_start": 12, "column_start": 5, "is_primary": true }],
            "rendered": "error[E0425]: cannot find value `x` in this scope"
        });
        let problem = read_problem(&message, dir).unwrap();
        assert_eq!(problem.file.as_deref(), Some("src/lib.rs"));
        assert_eq!(
            (problem.line, problem.col, problem.severity),
            (12, 5, "error")
        );
        assert_eq!(problem.code, "E0425");
        let aborting = serde_json::json!({ "level": "error", "message": "aborting due to 1 previous error", "spans": [] });
        assert!(read_problem(&aborting, dir).is_none());
        assert_eq!(
            relative_to(Path::new("C:\\Mods\\MyMod"), "C:\\Mods\\MyMod\\src\\x.rs"),
            "src/x.rs"
        );
    }

    fn at_end(text: &str) -> Option<Vec<Suggestion>> {
        let symbols = scripts::symbols_for_tests();
        let line = text.lines().count().saturating_sub(1) as u32;
        let last = text.lines().last().unwrap_or_default();
        complete(
            text,
            line,
            last.encode_utf16().count() as u32,
            Some(&symbols),
        )
    }

    fn labels(list: Option<Vec<Suggestion>>) -> Vec<String> {
        list.unwrap_or_default().into_iter().map(|s| s.0).collect()
    }

    #[test]
    fn suggests_the_games_names_in_strings() {
        assert!(labels(at_end("let h = class(\"Hero")).contains(&"HeroController".to_owned()));
        assert!(labels(at_end("let t = obj.component(\"Te")).contains(&"Text".to_owned()));
        assert!(labels(at_end("before(\"HeroController.Take")).contains(&"TakeDamage".to_owned()));
        // Members of what a name was set to.
        let statics = labels(at_end(
            "let hero = class(\"HeroController\");\nhero.get(\"ins",
        ));
        assert_eq!(statics, vec!["instance"]);
        let chained = labels(at_end(
            "let h: Obj = class(\"HeroController\").get(\"instance\");\nh.get(\"h",
        ));
        assert!(chained.contains(&"hp".to_owned()));
        let methods = labels(at_end(
            "let h: Obj = class(\"HeroController\").get(\"instance\");\nh.call(\"Take",
        ));
        assert_eq!(methods, vec!["TakeDamage"]);
        let found = labels(at_end(
            "if let Some(menu) = find(\"Menu\") {}\nlet m = find(\"x\").unwrap();\nm.call(\"SetAc",
        ));
        assert_eq!(found, vec!["SetActive"]);
        let expected = labels(at_end(
            "let t = find(\"x\").expect(\"there\").component(\"Text\").expect(\"a text\");\nt.set(\"te",
        ));
        assert_eq!(expected, vec!["text"]);
        // Outside strings and comments, rust-analyzer suggests.
        assert!(at_end("let x = cla").is_none());
        assert!(at_end("// class(\"Hero").is_none());
    }
}
