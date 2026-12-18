//! Mod projects. They live in Documents\Silksong Mods\<name>, where modders can
//! find their code. C# projects come from the community's official Silksong
//! template (`dotnet new silksongplugin` from the Silksong.Modding.Templates
//! package) and build with its own build, which packs the Thunderstore zip into
//! thunderstore/dist. Lua and Python projects (scripts.rs) have nothing to compile:
//! building checks their scripts and packs the same kind of zip.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::mpsc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::{
    dotnet::{self, Sdk},
    markdown, rust,
    scripts::Language,
};

const TEMPLATE_PACKAGE: &str = "Silksong.Modding.Templates";
const PLACEHOLDER_DESCRIPTION: &str = "Example mod description";
/// SHA-256 of the template's default icon, to remind modders to make their own.
const DEFAULT_ICON_SHA256: &str =
    "e887fb5fba56bb4d10fcf5ca1d9be223c2aef3a46955219a51d4fad099f5876f";
/// Folders the file list leaves out: build output and tool folders.
const HIDDEN_DIRS: &[&str] = &[
    "bin",
    "obj",
    ".git",
    ".vs",
    ".idea",
    ".vscode",
    "node_modules",
    "nuget",
    // A Rust mod's build output, its copy of the toto crate, and Cargo's settings.
    "target",
    ".toto",
    ".cargo",
];
const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024;

#[derive(Clone, Serialize)]
pub struct ProjectInfo {
    /// The project's folder name; identifies it.
    pub id: String,
    pub path: String,
    /// The mod's name as Thunderstore and the game show it (AssemblyTitle).
    pub name: String,
    pub version: String,
    /// Thunderstore team (namespace).
    pub team: String,
    pub description: String,
    pub website_url: String,
    /// The profile the mod is tested in.
    pub dev_profile: String,
    /// "csharp", "lua" or "python".
    pub kind: &'static str,
    modified: u64,
}

impl ProjectInfo {
    /// The language of a mod that isn't C# (Lua, Python, Rust); None for C#.
    pub fn script(&self) -> Option<Language> {
        Language::from_kind(self.kind)
    }

    /// The folder the mod gets in a profile's BepInEx/plugins (as "Team-Name").
    pub fn installed_as(&self) -> String {
        format!("{}-{}", self.team, self.name)
    }
}

#[derive(Deserialize)]
pub struct NewProject {
    name: String,
    author: String,
    description: String,
    /// "harmony" or "monodetour" (C# only).
    hook_style: String,
    /// "csharp", "lua" or "python".
    #[serde(default = "csharp")]
    language: String,
}

fn csharp() -> String {
    "csharp".to_owned()
}

#[derive(Serialize)]
pub struct FileEntry {
    /// Relative to the project, with forward slashes.
    path: String,
    name: String,
    is_dir: bool,
    depth: usize,
}

#[derive(Serialize)]
pub struct FileContent {
    pub text: String,
    /// Editor language: csharp, xml, json, markdown, toml, ini or text.
    pub language: &'static str,
}

#[derive(Clone, Serialize)]
pub struct Problem {
    /// Relative to the project (forward slashes), when the problem is in one of its files.
    file: Option<String>,
    line: u32,
    col: u32,
    /// "error" or "warning".
    severity: String,
    code: String,
    message: String,
}

#[derive(Serialize)]
pub struct BuildResult {
    pub success: bool,
    problems: Vec<Problem>,
    /// The Thunderstore zip the build made.
    pub package: Option<String>,
    seconds: f64,
}

impl Problem {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    fn error(file: Option<String>, line: u32, col: u32, code: &str, message: String) -> Self {
        Self {
            file,
            line,
            col,
            severity: "error".to_owned(),
            code: code.to_owned(),
            message,
        }
    }
}

#[derive(Deserialize, Default)]
struct ThunderstoreToml {
    #[serde(default)]
    package: TomlPackage,
}

#[derive(Deserialize, Default)]
struct TomlPackage {
    #[serde(default)]
    namespace: String,
    /// Script projects only: a C# project's name and version are in Directory.Build.props.
    #[serde(default)]
    name: String,
    #[serde(default, rename = "versionNumber")]
    version_number: String,
    #[serde(default)]
    description: String,
    #[serde(default, rename = "websiteUrl")]
    website_url: String,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

pub fn root(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .document_dir()
        .map(|dir| dir.join("Silksong Mods"))
        .map_err(|e| format!("Couldn't find your Documents folder: {e}"))
}

/// A project's folder, from its id. Only plain folder names inside the projects folder.
pub fn dir(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    let plain = !id.is_empty()
        && Path::new(id)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    if !plain || id.contains(['/', '\\']) {
        return Err("Unknown project.".to_owned());
    }
    let dir = root(app)?.join(id);
    if !dir.is_dir() {
        return Err(format!(
            "The project “{id}” isn't in Documents › Silksong Mods anymore."
        ));
    }
    Ok(dir)
}

pub fn dev_profile_name(mod_name: &str) -> String {
    format!("{mod_name} (dev)")
}

pub fn list(app: &AppHandle) -> Result<Vec<ProjectInfo>, String> {
    let mut projects: Vec<ProjectInfo> = fs::read_dir(root(app)?)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| info(&e.path()).ok())
                .collect()
        })
        .unwrap_or_default();
    projects.sort_by_key(|p| Reverse(p.modified));
    Ok(projects)
}

pub fn info(dir: &Path) -> Result<ProjectInfo, String> {
    let toml_path = dir.join("thunderstore").join("thunderstore.toml");
    let script = if csproj(dir).is_none() {
        Language::detect(dir)
    } else {
        None
    };
    if !toml_path.is_file() || (csproj(dir).is_none() && script.is_none()) {
        return Err("Not a mod project.".to_owned());
    }
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Unreadable folder name.")?
        .to_owned();
    let manifest = read_toml(dir);
    let (name, version) = if script.is_some() {
        let name = Some(manifest.package.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.clone());
        let version = Some(manifest.package.version_number.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "0.1.0".to_owned());
        (name, version)
    } else {
        let props = fs::read_to_string(dir.join("Directory.Build.props")).unwrap_or_default();
        (
            xml_value(&props, "AssemblyTitle").unwrap_or_else(|| id.clone()),
            xml_value(&props, "Version").unwrap_or_else(|| "0.1.0".to_owned()),
        )
    };
    let modified = fs::metadata(dir)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Ok(ProjectInfo {
        path: dir.to_string_lossy().into_owned(),
        dev_profile: dev_profile_name(&name),
        id,
        name,
        version,
        team: manifest.package.namespace,
        description: manifest.package.description,
        website_url: manifest.package.website_url,
        kind: script.map_or("csharp", Language::kind),
        modified,
    })
}

fn read_toml(dir: &Path) -> ThunderstoreToml {
    fs::read_to_string(dir.join("thunderstore").join("thunderstore.toml"))
        .ok()
        // Some tools write a byte-order mark, which the TOML reader rejects.
        .and_then(|text| toml::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

fn csproj(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "csproj"))
}

/// The text inside the first `<tag>…</tag>`.
fn xml_value(text: &str, tag: &str) -> Option<String> {
    let start = text.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + text[start..].find(&format!("</{tag}>"))?;
    Some(text[start..end].trim().to_owned())
}

fn is_identifier(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl NewProject {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The language of a mod that isn't C# (Lua, Python, Rust); None for C#.
    pub fn script(&self) -> Option<Language> {
        Language::from_kind(&self.language)
    }

    /// Checks the wizard's answers before anything gets created.
    pub fn validate(&self, app: &AppHandle) -> Result<(), String> {
        if !is_identifier(&self.name, 32)
            || !self.name.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            return Err(
                "Mod names start with a letter and use only letters, numbers and _ (up to 32)."
                    .to_owned(),
            );
        }
        if !is_identifier(&self.author, 64) {
            return Err("Author names use only letters, numbers and _.".to_owned());
        }
        if self.description.trim().chars().count() > 250 {
            return Err(
                "Descriptions can be up to 250 characters (Thunderstore's limit).".to_owned(),
            );
        }
        if self.language != "csharp" && self.script().is_none() {
            return Err("Unknown language.".to_owned());
        }
        if self.script().is_none() && !matches!(self.hook_style.as_str(), "harmony" | "monodetour")
        {
            return Err("Unknown hook style.".to_owned());
        }
        if root(app)?.join(&self.name).exists() {
            return Err(format!("There's already a project called “{}”.", self.name));
        }
        Ok(())
    }
}

/// Makes a new script project (Lua, Python): a starter script and the Thunderstore files.
pub fn create_script(
    app: &AppHandle,
    request: NewProject,
    language: Language,
) -> Result<ProjectInfo, String> {
    request.validate(app)?;
    let root = root(app)?;
    fs::create_dir_all(&root)
        .map_err(|e| format!("Couldn't create Documents › Silksong Mods: {e}"))?;
    let dir = root.join(&request.name);
    let description = request.description.trim().replace(['\r', '\n'], " ");
    if let Err(e) = language.create(&dir, &request.name, &request.author, &description) {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    info(&dir)
}

/// Makes a new project from the template. `dev_profile_dir` is where builds get copied.
pub fn create(
    app: &AppHandle,
    sdk: &Sdk,
    request: NewProject,
    dev_profile_dir: &Path,
    on_line: &dyn Fn(String),
) -> Result<ProjectInfo, String> {
    request.validate(app)?;
    let NewProject {
        name,
        author,
        description,
        hook_style,
        ..
    } = request;
    let description = description.trim().replace(['\r', '\n'], " ");
    let root = root(app)?;
    fs::create_dir_all(&root)
        .map_err(|e| format!("Couldn't create Documents › Silksong Mods: {e}"))?;
    let dir = root.join(&name);

    on_line(format!(
        "Getting the official mod template ({TEMPLATE_PACKAGE})…"
    ));
    // Offline is fine if the template was installed before; the next step says if it's missing.
    let _ = run(
        app,
        sdk,
        &root,
        &["new", "install", TEMPLATE_PACKAGE],
        on_line,
    );

    on_line(format!("Creating {name}…"));
    let install_path = dev_profile_dir.to_string_lossy().replace('\\', "/");
    let (ok, _) = run(
        app,
        sdk,
        &root,
        &[
            "new",
            "silksongplugin",
            "--name",
            &name,
            "--output",
            &name,
            "--username",
            &author,
            "--thunderstore-username",
            &author,
            "--silksong-install-path",
            &install_path,
            "--hook-style",
            &hook_style,
        ],
        on_line,
    );
    if !ok || !dir.is_dir() {
        return Err("Creating the project failed. See the output for details.".to_owned());
    }

    let toml_path = dir.join("thunderstore").join("thunderstore.toml");
    if let Ok(text) = fs::read_to_string(&toml_path) {
        let quoted = toml::Value::String(if description.is_empty() {
            format!("{name}, a Hollow Knight: Silksong mod.")
        } else {
            description.clone()
        });
        let updated = text.replace(
            &format!("\"{PLACEHOLDER_DESCRIPTION}\""),
            &quoted.to_string(),
        );
        let _ = fs::write(&toml_path, updated);
    }
    let readme = if description.is_empty() {
        format!(
            "# {name}\n\nDescribe what your mod does here. This text becomes its Thunderstore page.\n"
        )
    } else {
        format!("# {name}\n\n{description}\n")
    };
    let _ = fs::write(dir.join("README.md"), readme);
    on_line("Done.".to_owned());
    info(&dir)
}

/// Every file and folder in the project, folders first, in tree order.
pub fn files(dir: &Path) -> Vec<FileEntry> {
    let mut out = Vec::new();
    walk(dir, dir, 0, &mut out);
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<FileEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(String, PathBuf, bool)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let path = e.path();
            Some((name, path.clone(), path.is_dir()))
        })
        .filter(|(name, path, is_dir)| {
            let hidden_dir = *is_dir && HIDDEN_DIRS.contains(&name.as_str());
            // The template's packaging scratch space and output.
            let packaging = *is_dir
                && path.parent().is_some_and(|p| p.ends_with("thunderstore"))
                && matches!(name.as_str(), "temp" | "dist");
            !hidden_dir && !packaging
        })
        .collect();
    entries.sort_by_key(|(name, _, is_dir)| (!is_dir, name.to_lowercase()));
    for (name, path, is_dir) in entries {
        if out.len() >= 2000 {
            return;
        }
        let relative = path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        out.push(FileEntry {
            path: relative,
            name,
            is_dir,
            depth,
        });
        if is_dir {
            walk(root, &path, depth + 1, out);
        }
    }
}

/// Resolves a relative path inside `dir`, refusing anything that would leave it.
pub fn inside(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if relative.is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err("That file isn't in the project.".to_owned());
    }
    Ok(dir.join(rel))
}

pub fn language(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "cs" => "csharp",
        "csproj" | "props" | "targets" | "xml" | "config" | "xaml" => "xml",
        "json" => "json",
        "md" => "markdown",
        "toml" => "toml",
        "lua" => "lua",
        "py" => "python",
        "rs" => "rust",
        "cfg" | "ini" => "ini",
        _ => "text",
    }
}

pub fn read_text_file(path: &Path, display: &str) -> Result<FileContent, String> {
    let size = fs::metadata(path)
        .map_err(|e| format!("Couldn't open {display}: {e}"))?
        .len();
    if size > MAX_FILE_SIZE {
        return Err(format!("{display} is too big to edit here."));
    }
    let bytes = fs::read(path).map_err(|e| format!("Couldn't open {display}: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{display} isn't a text file."))?;
    Ok(FileContent {
        text: text
            .strip_prefix('\u{feff}')
            .map(str::to_owned)
            .unwrap_or(text),
        language: language(display),
    })
}

/// Writes through a temporary file, so a crash never leaves half a file.
pub fn write_text_file(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("launcher-saving");
    fs::write(&tmp, text).map_err(|e| format!("Couldn't save: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Couldn't save: {e}")
    })
}

pub fn read_file(dir: &Path, relative: &str) -> Result<FileContent, String> {
    read_text_file(&inside(dir, relative)?, relative)
}

pub fn write_file(dir: &Path, relative: &str, text: &str) -> Result<(), String> {
    let path = inside(dir, relative)?;
    if !path.parent().is_some_and(Path::is_dir) {
        return Err("That folder doesn't exist.".to_owned());
    }
    write_text_file(&path, text)
}

/// Creates a file (a C# class skeleton for `.cs` files). Returns its relative path.
pub fn new_file(dir: &Path, relative: &str, namespace: &str) -> Result<String, String> {
    let relative = relative.trim().replace('\\', "/");
    let path = inside(dir, &relative)?;
    if path.exists() {
        return Err(format!("{relative} already exists."));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create the folder: {e}"))?;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("NewClass");
    let text = if language(&relative) == "csharp" && is_identifier(stem, 128) {
        format!("namespace {namespace};\n\npublic class {stem}\n{{\n}}\n")
    } else if language(&relative) == "lua" {
        let module = relative.trim_end_matches(".lua");
        format!(
            "-- Use it from main.lua: local {stem} = require(\"{module}\")\nlocal {stem} = {{}}\n\nreturn {stem}\n",
            stem = if is_identifier(stem, 128) { stem } else { "M" }
        )
    } else if language(&relative) == "python" {
        let module = relative.trim_end_matches(".py").replace('/', ".");
        format!(
            "# Use it from main.py: import {module}\n\n\ndef hello():\n    log(\"Hello from {module}!\")\n"
        )
    } else if language(&relative) == "rust" && is_identifier(stem, 128) {
        format!(
            "//! Use it from src/lib.rs: `mod {stem};` (for src/{stem}.rs), then `{stem}::hello();`.\n\nuse toto::*;\n\npub fn hello() {{\n    log!(\"Hello from {stem}!\");\n}}\n"
        )
    } else {
        String::new()
    };
    fs::write(&path, text).map_err(|e| format!("Couldn't create {relative}: {e}"))?;
    Ok(relative)
}

/// Runs a `dotnet` command in `cwd`, passing each output line to `on_line`.
/// Returns whether it succeeded, and all its output.
pub fn run(
    app: &AppHandle,
    sdk: &Sdk,
    cwd: &Path,
    args: &[&str],
    on_line: &dyn Fn(String),
) -> (bool, Vec<String>) {
    let mut command = dotnet::command(app, sdk);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let line = format!("Couldn't start .NET: {e}");
            on_line(line.clone());
            return (false, vec![line]);
        }
    };
    let (tx, rx) = mpsc::channel::<String>();
    let streams: Vec<Box<dyn Read + Send>> = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    let readers: Vec<_> = streams
        .into_iter()
        .map(|stream| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut buf = Vec::new();
                while reader.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                    let line = String::from_utf8_lossy(&buf).trim_end().to_owned();
                    let _ = tx.send(line);
                    buf.clear();
                }
            })
        })
        .collect();
    drop(tx);
    let mut lines = Vec::new();
    for line in rx {
        on_line(line.clone());
        lines.push(line);
    }
    for reader in readers {
        let _ = reader.join();
    }
    let ok = child.wait().is_ok_and(|status| status.success());
    (ok, lines)
}

/// Builds the project (Release). Its output goes to `on_line` as it happens.
pub fn build(app: &AppHandle, sdk: &Sdk, dir: &Path, on_line: &dyn Fn(String)) -> BuildResult {
    let started = Instant::now();
    // An empty SilksongPluginsFolder skips the template's own copy into the test profile:
    // Test in game installs the built package properly, and the game (if it's running)
    // keeps the old DLL locked, which would make the build fail.
    let (success, lines) = run(
        app,
        sdk,
        dir,
        &[
            "build",
            "-c",
            "Release",
            "-nologo",
            "-p:SilksongPluginsFolder=",
        ],
        on_line,
    );
    let mut problems: Vec<Problem> = Vec::new();
    for problem in lines.iter().filter_map(|line| parse_problem(line, dir)) {
        // MSBuild repeats every problem in its summary.
        let duplicate = problems.iter().any(|p| {
            p.file == problem.file
                && p.line == problem.line
                && p.code == problem.code
                && p.message == problem.message
        });
        if !duplicate {
            problems.push(problem);
        }
    }
    BuildResult {
        success,
        problems,
        package: if success {
            newest_package(dir).map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        },
        seconds: started.elapsed().as_secs_f64(),
    }
}

/// "Builds" a script mod (Lua, Python): checks every script, then packs the Thunderstore zip.
pub fn build_script(dir: &Path, language: Language, on_line: &dyn Fn(String)) -> BuildResult {
    let started = Instant::now();
    let scripts: Vec<String> = files(dir)
        .into_iter()
        .filter(|f| !f.is_dir && f.path.ends_with(language.extension()))
        .map(|f| f.path)
        .collect();
    on_line(format!(
        "Checking {} {} file{}…",
        scripts.len(),
        language.name(),
        if scripts.len() == 1 { "" } else { "s" }
    ));
    let mut problems = Vec::new();
    for script in &scripts {
        let text = fs::read_to_string(dir.join(script)).unwrap_or_default();
        for error in language.check(&text) {
            on_line(format!(
                "{script}({},{}): error: {}",
                error.line, error.col, error.message
            ));
            problems.push(Problem::error(
                Some(script.clone()),
                error.line,
                error.col,
                language.name(),
                error.message,
            ));
        }
    }
    let package = if problems.is_empty() {
        on_line("Packing the mod for Thunderstore…".to_owned());
        match language.pack(dir, on_line) {
            Ok(zip) => {
                on_line(format!("Done: {}", zip.display()));
                Some(zip.to_string_lossy().into_owned())
            }
            Err(e) => {
                on_line(e.clone());
                problems.push(Problem::error(None, 0, 0, "Package", e));
                None
            }
        }
    } else {
        on_line("Fix the errors above, then build again.".to_owned());
        None
    };
    BuildResult {
        success: package.is_some(),
        problems,
        package,
        seconds: started.elapsed().as_secs_f64(),
    }
}

/// Builds a Rust mod with Cargo, then packs the Thunderstore zip.
pub fn build_rust(
    toolchain: &rust::Toolchain,
    dir: &Path,
    on_line: &dyn Fn(String),
) -> BuildResult {
    let started = Instant::now();
    on_line("Building with Cargo (for WebAssembly)…".to_owned());
    let built = match rust::build(toolchain, dir, on_line) {
        Ok(built) => built,
        Err(e) => {
            on_line(e.clone());
            return BuildResult {
                success: false,
                problems: vec![Problem::error(None, 0, 0, "Cargo", e)],
                package: None,
                seconds: started.elapsed().as_secs_f64(),
            };
        }
    };
    let mut problems = cargo_problems(built.problems);
    let package = match built.wasm.filter(|_| built.success) {
        Some(wasm) => {
            on_line("Packing the mod for Thunderstore…".to_owned());
            match rust::pack(dir, &wasm, on_line) {
                Ok(zip) => {
                    on_line(format!("Done: {}", zip.display()));
                    Some(zip.to_string_lossy().into_owned())
                }
                Err(e) => {
                    on_line(e.clone());
                    problems.push(Problem::error(None, 0, 0, "Package", e));
                    None
                }
            }
        }
        None => {
            on_line("Fix the errors above, then build again.".to_owned());
            None
        }
    };
    BuildResult {
        success: package.is_some(),
        problems,
        package,
        seconds: started.elapsed().as_secs_f64(),
    }
}

/// Cargo's problems, as the Problems panel lists them.
pub fn cargo_problems(list: Vec<rust::CargoProblem>) -> Vec<Problem> {
    list.into_iter()
        .map(|p| Problem {
            file: p.file,
            line: p.line,
            col: p.col,
            severity: p.severity.to_owned(),
            code: p.code,
            message: p.message,
        })
        .collect()
}

/// The newest Thunderstore zip in thunderstore/dist.
pub fn newest_package(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir.join("thunderstore").join("dist"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "zip"))
        .max_by_key(|p| {
            fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH)
        })
}

/// Reads an MSBuild problem line, e.g.
/// `C:\…\MyModPlugin.cs(12,5): error CS1002: ; expected [C:\…\MyMod.csproj]`.
fn parse_problem(line: &str, dir: &Path) -> Option<Problem> {
    let line = line.trim();
    let (at, severity) = [(": error ", "error"), (": warning ", "warning")]
        .into_iter()
        .find_map(|(marker, severity)| line.find(marker).map(|i| (i, severity)))?;
    let head = &line[..at];
    let tail = &line[at + 2 + severity.len() + 1..];
    let (code, message) = tail.split_once(": ").unwrap_or(("", tail));
    let message = match message.rfind(" [") {
        Some(i) if message.ends_with("proj]") => &message[..i],
        _ => message,
    };

    let (path, line_no, col) = match head.strip_suffix(')').and_then(|h| h.rsplit_once('(')) {
        Some((path, coords)) => {
            let mut numbers = coords
                .split(',')
                .map(|n| n.trim().parse::<u32>().unwrap_or(1));
            (
                path,
                numbers.next().unwrap_or(1),
                numbers.next().unwrap_or(1),
            )
        }
        None => (head, 1, 1),
    };
    let file = Path::new(path.trim())
        .strip_prefix(dir)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|p| !p.is_empty());
    Some(Problem {
        file,
        line: line_no,
        col,
        severity: severity.to_owned(),
        code: code.trim().to_owned(),
        message: message.trim().to_owned(),
    })
}

// --- Publishing checks ---

#[derive(Serialize)]
pub struct Check {
    /// "ok", "warning" or "error".
    level: &'static str,
    title: String,
    detail: String,
}

#[derive(Serialize)]
pub struct PublishReport {
    checks: Vec<Check>,
    /// No errors (warnings are allowed).
    ready: bool,
    package: Option<String>,
    preview: Preview,
}

#[derive(Serialize)]
pub struct Preview {
    name: String,
    team: String,
    version: String,
    description: String,
    website_url: String,
    /// The icon as a data URL.
    icon: Option<String>,
    readme_html: String,
    dependencies: Vec<String>,
}

/// What the checks need to know about a Thunderstore package: does it exist,
/// and which versions it has.
pub type PackageVersions = Option<Vec<String>>;

/// Checks the project against Thunderstore's rules. `lookup` says which versions
/// a package has on Thunderstore (None if it isn't there).
pub fn check(
    dir: &Path,
    lookup: &dyn Fn(&str) -> PackageVersions,
) -> Result<PublishReport, String> {
    let project = info(dir)?;
    let manifest = read_toml(dir);
    let mut checks = Vec::new();
    let mut add = |level: &'static str, title: &str, detail: String| {
        checks.push(Check {
            level,
            title: title.to_owned(),
            detail,
        });
    };

    if is_identifier(&project.name, 128) {
        add(
            "ok",
            "Name",
            format!("“{}” is a valid Thunderstore name.", project.name),
        );
    } else {
        add(
            "error",
            "Name",
            if project.script().is_some() {
                "Use only letters, numbers and _ (set name in thunderstore/thunderstore.toml)."
            } else {
                "Use only letters, numbers and _ (set AssemblyTitle in Directory.Build.props)."
            }
            .to_owned(),
        );
    }

    let semver = project.version.split('.').count() == 3
        && project
            .version
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if semver {
        add(
            "ok",
            "Version",
            format!(
                "{} (change it in {} for each release).",
                project.version,
                if project.script().is_some() {
                    "thunderstore/thunderstore.toml"
                } else {
                    "Directory.Build.props"
                }
            ),
        );
    } else {
        add(
            "error",
            "Version",
            format!("“{}” must look like 1.2.3.", project.version),
        );
    }

    if is_identifier(&project.team, 128) {
        add(
            "ok",
            "Team",
            format!(
                "Publishes as “{}”. This must match your team on Thunderstore.",
                project.team
            ),
        );
    } else {
        add(
            "error",
            "Team",
            "Set namespace in thunderstore/thunderstore.toml to your Thunderstore team.".to_owned(),
        );
    }

    let length = project.description.chars().count();
    if project.description.trim().is_empty() || project.description == PLACEHOLDER_DESCRIPTION {
        add(
            "error",
            "Description",
            "Write a short description in thunderstore/thunderstore.toml.".to_owned(),
        );
    } else if length > 250 {
        add(
            "error",
            "Description",
            format!("{length} characters; Thunderstore allows 250."),
        );
    } else {
        add("ok", "Description", format!("{length} of 250 characters."));
    }

    if project.website_url.starts_with("https://") || project.website_url.starts_with("http://") {
        add(
            "ok",
            "Website",
            format!("{} (make sure this page exists).", project.website_url),
        );
    } else if project.website_url.is_empty() {
        add(
            "warning",
            "Website",
            "No link. Adding your source code's page helps players trust the mod.".to_owned(),
        );
    } else {
        add(
            "error",
            "Website",
            "websiteUrl must start with https://.".to_owned(),
        );
    }

    let icon_path = dir.join("thunderstore").join("icon.png");
    let icon_bytes = fs::read(&icon_path).ok();
    match &icon_bytes {
        None => add(
            "error",
            "Icon",
            "thunderstore/icon.png is missing.".to_owned(),
        ),
        Some(bytes) => {
            match png_size(bytes) {
                Some((256, 256)) => {
                    let hash: String = Sha256::digest(bytes)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    let placeholder = Language::ALL.iter().any(|language| {
                        let theirs: String = Sha256::digest(language.placeholder_icon())
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                        hash == theirs
                    });
                    if hash == DEFAULT_ICON_SHA256 || placeholder {
                        add("warning", "Icon", "Still the template's placeholder. Make one for your mod (256×256 PNG).".to_owned());
                    } else {
                        add("ok", "Icon", "256×256 PNG.".to_owned());
                    }
                }
                Some((w, h)) => add(
                    "error",
                    "Icon",
                    format!("{w}×{h}; Thunderstore needs exactly 256×256."),
                ),
                None => add(
                    "error",
                    "Icon",
                    "thunderstore/icon.png isn't a PNG image.".to_owned(),
                ),
            }
        }
    }

    let readme = fs::read_to_string(dir.join("README.md")).unwrap_or_default();
    if readme.trim().is_empty() {
        add(
            "error",
            "Description page",
            "README.md is empty. It becomes your mod's page.".to_owned(),
        );
    } else if readme.contains("A Hollow Knight: Silksong mod.") && readme.len() < 120 {
        add(
            "warning",
            "Description page",
            "README.md is still the template's one-liner.".to_owned(),
        );
    } else {
        add(
            "ok",
            "Description page",
            format!("README.md, {} lines.", readme.lines().count()),
        );
    }

    let mut dependency_names = Vec::new();
    for (package, version) in &manifest.package.dependencies {
        dependency_names.push(format!("{package}-{version}"));
        match lookup(package) {
            None => add(
                "error",
                "Dependency",
                format!("{package} isn't on Thunderstore."),
            ),
            Some(versions) if !versions.iter().any(|v| v == version) => {
                add(
                    "error",
                    "Dependency",
                    format!("{package} has no version {version}."),
                );
            }
            Some(versions) if versions.first().is_some_and(|latest| latest != version) => add(
                "warning",
                "Dependency",
                format!("{package} {version} (newest is {}).", versions[0]),
            ),
            Some(_) => add("ok", "Dependency", format!("{package} {version}.")),
        }
    }

    let package = newest_package(dir);
    match &package {
        None => add("error", "Package", "Not built yet. Click Build.".to_owned()),
        Some(zip) => {
            let built = fs::metadata(zip)
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            if newest_source_change(dir) > built {
                add(
                    "warning",
                    "Package",
                    "Files changed since the last build. Build again to include them.".to_owned(),
                );
            } else {
                add(
                    "ok",
                    "Package",
                    zip.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
        }
    }

    let ready = !checks.iter().any(|c| c.level == "error");
    Ok(PublishReport {
        checks,
        ready,
        package: package.map(|p| p.to_string_lossy().into_owned()),
        preview: Preview {
            name: project.name.replace('_', " "),
            team: project.team,
            version: project.version,
            description: project.description,
            website_url: project.website_url,
            icon: icon_bytes.map(|b| format!("data:image/png;base64,{}", STANDARD.encode(b))),
            readme_html: markdown::to_safe_html(&readme),
            dependencies: dependency_names,
        },
    })
}

/// Width and height from a PNG's header.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

fn newest_source_change(dir: &Path) -> SystemTime {
    files(dir)
        .iter()
        .filter(|f| !f.is_dir)
        .filter_map(|f| {
            fs::metadata(dir.join(&f.path))
                .and_then(|m| m.modified())
                .ok()
        })
        .max()
        .unwrap_or(UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_build_problems() {
        // MSBuild names files by full path, the way the system writes them.
        let dir = if cfg!(windows) {
            Path::new(r"C:\Users\me\Documents\Silksong Mods\MyMod")
        } else {
            Path::new("/home/me/Documents/Silksong Mods/MyMod")
        };
        let (file, project) = (dir.join("MyModPlugin.cs"), dir.join("MyMod.csproj"));
        let line = format!(
            "{}(12,5): error CS1002: ; expected [{}]",
            file.display(),
            project.display()
        );
        let p = parse_problem(&line, dir).unwrap();
        assert_eq!(p.file.as_deref(), Some("MyModPlugin.cs"));
        assert_eq!((p.line, p.col), (12, 5));
        assert_eq!(p.severity, "error");
        assert_eq!(p.code, "CS1002");
        assert_eq!(p.message, "; expected");

        let p = parse_problem(
            "CSC : warning CS8032: An instance of analyzer cannot be created",
            dir,
        )
        .unwrap();
        assert_eq!(p.file, None);
        assert_eq!(p.severity, "warning");
        assert!(parse_problem("Build succeeded.", dir).is_none());
    }

    #[test]
    fn reads_project_properties() {
        let props = "<Project><PropertyGroup><AssemblyTitle>MyMod</AssemblyTitle>\n<Version>0.1.0</Version></PropertyGroup></Project>";
        assert_eq!(xml_value(props, "AssemblyTitle").as_deref(), Some("MyMod"));
        assert_eq!(xml_value(props, "Version").as_deref(), Some("0.1.0"));
        assert!(is_identifier("My_Mod2", 32));
        assert!(!is_identifier("My Mod", 32));
    }

    #[test]
    fn keeps_paths_inside_the_project() {
        let dir = Path::new("p");
        assert!(inside(dir, "src/Plugin.cs").is_ok());
        assert!(inside(dir, "../secret.txt").is_err());
        let elsewhere = if cfg!(windows) {
            r"C:\Windows\win.ini"
        } else {
            "/etc/passwd"
        };
        assert!(inside(dir, elsewhere).is_err());
        assert!(inside(dir, "").is_err());
    }
}
