//! What mods written in a language other than C# (Lua, Python, Rust) have in common: a
//! project has the same `thunderstore/` files as a C# one, and the game runs the mod
//! through that language's runtime plugin (`lua/`, `python/` and `rust/` in this
//! repository). Test profiles get the launcher's copy of the runtime, so mods can be
//! tested before the runtime or the mod is published. Lua and Python are scripts: nothing
//! to compile, "Build" checks them and packs the Thunderstore zip, and saved scripts are
//! copied straight into the test profile, where the runtime notices and starts the mod
//! again. Rust is compiled (to WebAssembly) with Cargo. Each language's own parts are in
//! lua.rs, python.rs and rust.rs.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{lua, python, rust};

/// The mod loader, as the official C# template lists it.
pub const BEPINEX_PACK: (&str, &str) = ("silksong_modding-BepInExPack_Silksong", "1.0.3");

/// A language mods can be written in besides C#.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Lua,
    Python,
    Rust,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::Lua, Self::Python, Self::Rust];

    /// As projects and the UI name it: "lua", "python", "rust".
    pub fn kind(self) -> &'static str {
        match self {
            Self::Lua => "lua",
            Self::Python => "python",
            Self::Rust => "rust",
        }
    }

    /// Compiled (Rust), rather than a script the runtime reads as it is.
    pub fn compiled(self) -> bool {
        self == Self::Rust
    }

    pub fn from_kind(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.kind() == kind)
    }

    /// As modders know it: "Lua", "Python", "Rust".
    pub fn name(self) -> &'static str {
        match self {
            Self::Lua => "Lua",
            Self::Python => "Python",
            Self::Rust => "Rust",
        }
    }

    /// Its source files' extension, with the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Lua => ".lua",
            Self::Python => ".py",
            Self::Rust => ".rs",
        }
    }

    /// The language of a script, by its file name.
    pub fn of_file(path: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| path.ends_with(l.extension()))
    }

    /// The file a mod starts from (the one the workspace opens first).
    pub fn entry(self) -> &'static str {
        match self {
            Self::Lua => lua::ENTRY,
            Self::Python => python::ENTRY,
            Self::Rust => rust::ENTRY,
        }
    }

    /// The file that makes a folder a project in this language.
    fn marker(self) -> &'static str {
        match self {
            Self::Rust => rust::MARKER,
            other => other.entry(),
        }
    }

    /// The language of the mod in a project folder, if it isn't a C# one.
    pub fn detect(dir: &Path) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| dir.join(l.marker()).is_file())
    }

    /// Its runtime on Thunderstore, which its mods list as a dependency.
    pub fn runtime(self) -> &'static str {
        match self {
            Self::Lua => lua::RUNTIME,
            Self::Python => python::RUNTIME,
            Self::Rust => rust::RUNTIME,
        }
    }

    /// The icon new mods start with (the publish checks ask for a real one).
    pub fn placeholder_icon(self) -> &'static [u8] {
        match self {
            Self::Lua => lua::PLACEHOLDER_ICON,
            Self::Python => python::PLACEHOLDER_ICON,
            Self::Rust => rust::PLACEHOLDER_ICON,
        }
    }

    /// Where its runtime lists the game's classes, in a profile's BepInEx folder.
    pub fn symbols_file(self) -> &'static str {
        match self {
            Self::Lua => lua::SYMBOLS_FILE,
            Self::Python => python::SYMBOLS_FILE,
            Self::Rust => rust::SYMBOLS_FILE,
        }
    }

    /// Writes a new project into `dir` (which must not exist yet).
    pub fn create(
        self,
        dir: &Path,
        name: &str,
        author: &str,
        description: &str,
    ) -> Result<(), String> {
        match self {
            Self::Lua => lua::create(dir, name, author, description),
            Self::Python => python::create(dir, name, author, description),
            Self::Rust => rust::create(dir, name, author, description),
        }
    }

    /// A script's syntax errors (Rust's come from rust-analyzer and Cargo).
    pub fn check(self, code: &str) -> Vec<SyntaxError> {
        match self {
            Self::Lua => lua::check(code),
            Self::Python => python::check(code),
            Self::Rust => Vec::new(),
        }
    }

    /// Packs a script mod (a Rust one is packed after Cargo builds it: [`rust::pack`]).
    pub fn pack(self, dir: &Path, on_line: &dyn Fn(String)) -> Result<PathBuf, String> {
        match self {
            Self::Lua => lua::pack(dir, on_line),
            Self::Python => python::pack(dir, on_line),
            Self::Rust => Err("Rust mods are built with Cargo first.".to_owned()),
        }
    }

    /// Puts the launcher's copy of the runtime into a profile (or updates it).
    pub fn add_runtime(self, profile_dir: &Path) -> Result<(), String> {
        match self {
            Self::Lua => lua::add_runtime(profile_dir),
            Self::Python => python::add_runtime(profile_dir),
            Self::Rust => rust::add_runtime(profile_dir),
        }
    }

    /// See [`mirror`]. A Rust mod's sources don't go to the game: its builds do.
    pub fn mirror(
        self,
        profile_dir: &Path,
        installed_as: &str,
        relative: &str,
        text: &str,
    ) -> bool {
        match self {
            Self::Lua => lua::mirror(profile_dir, installed_as, relative, text),
            Self::Python => python::mirror(profile_dir, installed_as, relative, text),
            Self::Rust => false,
        }
    }

    /// Suggestions at a position (0-based line, UTF-16 column). None when nothing fits,
    /// so the editor offers the file's own words instead.
    pub fn complete(
        self,
        text: &str,
        line: u32,
        character: u32,
        symbols: Option<&Symbols>,
    ) -> Option<Vec<Suggestion>> {
        match self {
            Self::Lua => lua::complete(text, line, character, symbols),
            Self::Python => python::complete(text, line, character, symbols),
            Self::Rust => rust::complete(text, line, character, symbols),
        }
    }
}

/// Writes a new project's files into `dir`.
pub fn write_new(dir: &Path, files: &[(&str, &[u8])]) -> Result<(), String> {
    for (relative, bytes) in files {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {relative}: {e}"))?;
        }
        fs::write(&path, bytes).map_err(|e| format!("Couldn't create {relative}: {e}"))?;
    }
    Ok(())
}

/// A new mod's description, when its maker gave none.
pub fn description_or_default(name: &str, description: &str) -> String {
    if description.is_empty() {
        format!("{name}, a Hollow Knight: Silksong mod.")
    } else {
        description.to_owned()
    }
}

// --- New projects ---

/// thunderstore/thunderstore.toml for a new script mod, which needs `runtime`.
pub fn manifest_toml(
    name: &str,
    author: &str,
    description: &str,
    language: &str,
    runtime: (&str, &str),
) -> String {
    let quote = |text: &str| toml::Value::String(text.to_owned()).to_string();
    format!(
        "[config]
schemaVersion = \"0.0.1\"

[package]
# The team you publish as on Thunderstore
namespace = {author}
name = {name}
# Change it for each release: 1.0.0, then 1.0.1, 1.1.0…
versionNumber = \"0.1.0\"
# Up to 250 characters
description = {description}
# Your mod's source code or page, if it has one (https://…)
websiteUrl = \"\"
containsNsfwContent = false

# What the mod needs, as Team-Package = \"version\". {language} mods need the {language} runtime.
[package.dependencies]
{loader} = \"{loader_version}\"
{runtime} = \"{runtime_version}\"
",
        author = quote(author),
        name = quote(name),
        description = quote(description),
        loader = BEPINEX_PACK.0,
        loader_version = BEPINEX_PACK.1,
        runtime = runtime.0,
        runtime_version = runtime.1,
    )
}

// --- Checking scripts ---

/// A mistake in a script, at a line and column (both from 1).
#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxError {
    pub line: u32,
    pub col: u32,
    pub message: String,
}

// --- Packing ---

#[derive(Deserialize, Default)]
pub struct Toml {
    #[serde(default)]
    pub package: TomlPackage,
}

#[derive(Deserialize, Default)]
pub struct TomlPackage {
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "versionNumber")]
    pub version_number: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, rename = "websiteUrl")]
    pub website_url: String,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
}

pub fn read_toml(dir: &Path) -> Toml {
    fs::read_to_string(dir.join("thunderstore").join("thunderstore.toml"))
        .ok()
        .and_then(|text| toml::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// The files that go into the package's `plugins/` folder (relative, forward slashes):
/// the scripts and anything else the mod brings, but not the Thunderstore files, the
/// README (it's the package's page) or the live editor's data.
pub fn package_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    collect(dir, dir, &mut out);
    out.sort();
    out
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with(".launcher-saving") || name == "__pycache__" {
            continue;
        }
        if path.is_dir() {
            if relative != "thunderstore" {
                collect(root, &path, out);
            }
        } else if relative != "README.md" && relative != "LiveEdits/edits.json" {
            out.push(relative);
        }
    }
}

/// Packs the mod into `thunderstore/dist/<Team>-<Name>-<Version>.zip`. Returns its path.
/// `convert` gets each file (path, bytes) and gives what goes into the package.
pub fn pack(
    dir: &Path,
    on_line: &dyn Fn(String),
    convert: &dyn Fn(&str, Vec<u8>) -> Vec<u8>,
) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    for relative in package_files(dir) {
        let bytes =
            fs::read(dir.join(&relative)).map_err(|e| format!("Couldn't read {relative}: {e}"))?;
        let bytes = convert(&relative, bytes);
        files.push((relative, bytes));
    }
    pack_files(dir, on_line, files)
}

/// Packs `files` (path in the plugin folder, bytes) with the project's Thunderstore files.
pub fn pack_files(
    dir: &Path,
    on_line: &dyn Fn(String),
    files: Vec<(String, Vec<u8>)>,
) -> Result<PathBuf, String> {
    let toml = read_toml(dir).package;
    if toml.name.is_empty() || toml.namespace.is_empty() || toml.version_number.is_empty() {
        return Err(
            "Set namespace, name and versionNumber in thunderstore/thunderstore.toml.".to_owned(),
        );
    }
    let icon = fs::read(dir.join("thunderstore").join("icon.png"))
        .map_err(|_| "thunderstore/icon.png is missing.".to_owned())?;
    let readme = fs::read(dir.join("README.md")).unwrap_or_default();
    let manifest = serde_json::json!({
        "name": toml.name,
        "version_number": toml.version_number,
        "website_url": toml.website_url,
        "description": toml.description,
        "dependencies": toml
            .dependencies
            .iter()
            .map(|(package, version)| format!("{package}-{version}"))
            .collect::<Vec<_>>(),
    });
    let manifest = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;

    let dist = dir.join("thunderstore").join("dist");
    fs::create_dir_all(&dist).map_err(|e| format!("Couldn't create thunderstore/dist: {e}"))?;
    let zip_path = dist.join(format!(
        "{}-{}-{}.zip",
        toml.namespace, toml.name, toml.version_number
    ));
    let file =
        fs::File::create(&zip_path).map_err(|e| format!("Couldn't write the package: {e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut add = |name: &str, bytes: &[u8]| -> Result<(), String> {
        zip.start_file(name, options)
            .and_then(|()| zip.write_all(bytes).map_err(Into::into))
            .map_err(|e| format!("Couldn't write the package: {e}"))
    };
    add("manifest.json", &manifest)?;
    add("icon.png", &icon)?;
    add("README.md", &readme)?;
    for (relative, bytes) in files {
        on_line(format!("  plugins/{relative}"));
        add(&format!("plugins/{relative}"), &bytes)?;
    }
    zip.finish()
        .map_err(|e| format!("Couldn't write the package: {e}"))?;
    Ok(zip_path)
}

// --- In the game ---

/// Where the runtime goes in a profile: the folder a mod manager would give it.
pub fn runtime_dir(profile_dir: &Path, runtime: &str) -> PathBuf {
    profile_dir.join("BepInEx").join("plugins").join(runtime)
}

/// Puts the launcher's copy of a runtime (its plugin folder, zipped) into a profile, or
/// updates it. A stamp file says which copy is there, so it's only unpacked when the
/// launcher has a new one. `language` names it in errors.
pub fn unpack_runtime(
    profile_dir: &Path,
    runtime: &str,
    zipped: &[u8],
    notices: &str,
    language: &str,
) -> Result<(), String> {
    let fail = |e: &dyn std::fmt::Display| format!("Couldn't add the {language} runtime: {e}");
    let dir = runtime_dir(profile_dir, runtime);
    write_notices(&dir, notices).map_err(|e| fail(&e))?;
    let stamp_path = dir.join(".launcher-runtime");
    let stamp = format!("{:x}", Sha256::digest(zipped));
    if fs::read_to_string(&stamp_path).is_ok_and(|now| now == stamp) {
        return Ok(());
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zipped)).map_err(|e| fail(&e))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| fail(&e))?;
        let Some(relative) = file.enclosed_name() else {
            continue;
        };
        let path = dir.join(relative);
        if file.is_dir() {
            fs::create_dir_all(&path).map_err(|e| fail(&e))?;
            continue;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| fail(&e))?;
        if fs::read(&path).is_ok_and(|now| now == bytes) {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| fail(&e))?;
        }
        fs::write(&path, &bytes).map_err(|e| fail(&e))?;
    }
    fs::write(&stamp_path, stamp).map_err(|e| fail(&e))
}

/// The license notices of the libraries a runtime ships, next to them (their licenses ask
/// for that with every copy).
pub fn write_notices(dir: &Path, notices: &str) -> std::io::Result<()> {
    let path = dir.join(NOTICES_FILE);
    if fs::read_to_string(&path).is_ok_and(|now| now == notices) {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    fs::write(path, notices)
}

/// What the runtimes' license notices are called, next to them.
pub const NOTICES_FILE: &str = "THIRD-PARTY-LICENSES.txt";

/// Copies a saved file into the test profile's copy of the mod, if it's installed there,
/// so the running game picks it up. Returns whether it did. `entry` is the file every
/// mod of the language has; `convert` gives a file's text as the runtime reads it.
pub fn mirror(
    profile_dir: &Path,
    installed_as: &str,
    relative: &str,
    text: &str,
    entry: &str,
    convert: &dyn Fn(&str, &str) -> String,
) -> bool {
    if relative.starts_with("thunderstore/") || relative == "README.md" || relative.starts_with('.')
    {
        return false;
    }
    let mod_dir = profile_dir
        .join("BepInEx")
        .join("plugins")
        .join(installed_as);
    if !mod_dir.join(entry).is_file() {
        return false;
    }
    let target = mod_dir.join(relative);
    let text = convert(relative, text);
    target
        .parent()
        .is_some_and(|parent| fs::create_dir_all(parent).is_ok())
        && fs::write(&target, text).is_ok()
}

// --- Suggestions in the editor ---

/// One function a runtime gives scripts (each language's list is in its module).
pub struct ApiFunction {
    pub name: &'static str,
    pub signature: &'static str,
    pub doc: &'static str,
}

// --- The game's classes, for suggestions ---

/// The game's classes and their members, as the runtime lists them.
pub struct Symbols {
    types: Vec<SymbolType>,
    by_full: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
}

pub struct SymbolType {
    name: String,
    full: String,
    base: String,
    component: bool,
    /// A kind letter, then the name and signature: m method, s static method, c constructor,
    /// p/P property (P static), f/F field, e event.
    members: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct SymbolFile {
    version: u32,
    types: Vec<(String, String, String, u8, Vec<String>)>,
}

/// The lists read so far (one per runtime, at most).
static SYMBOLS: Mutex<Vec<(PathBuf, SystemTime, Arc<Symbols>)>> = Mutex::new(Vec::new());

/// Reads a list (again only when its file changes).
pub fn symbols(path: &Path) -> Option<Arc<Symbols>> {
    let modified = fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let mut cache = SYMBOLS.lock().ok()?;
    if let Some((_, _, symbols)) = cache
        .iter()
        .find(|(cached, when, _)| cached == path && *when == modified)
    {
        return Some(symbols.clone());
    }
    let file: SymbolFile = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let symbols = Arc::new(Symbols::from_file(file)?);
    cache.retain(|(cached, _, _)| cached != path);
    cache.push((path.to_owned(), modified, symbols.clone()));
    if cache.len() > 2 {
        cache.remove(0);
    }
    Some(symbols)
}

impl SymbolType {
    /// Its full name: "UnityEngine.Time".
    pub fn full_name(&self) -> &str {
        &self.full
    }

    /// Its members (see [`SymbolType::members`]'s field).
    pub fn members(&self) -> &[String] {
        &self.members
    }
}

impl Symbols {
    pub(crate) fn from_file(file: SymbolFile) -> Option<Self> {
        if file.version != 1 {
            return None;
        }
        let types: Vec<SymbolType> = file
            .types
            .into_iter()
            .map(|(name, full, base, component, members)| SymbolType {
                name,
                full,
                base,
                component: component == 1,
                members,
            })
            .collect();
        let mut by_full = HashMap::new();
        let mut by_name = HashMap::new();
        for (i, t) in types.iter().enumerate() {
            by_full.entry(t.full.clone()).or_insert(i);
            by_name.entry(t.name.clone()).or_insert(i);
        }
        Some(Self {
            types,
            by_full,
            by_name,
        })
    }

    pub fn find(&self, name: &str) -> Option<&SymbolType> {
        self.by_full
            .get(name)
            .or_else(|| self.by_name.get(name))
            .map(|&i| &self.types[i])
    }

    /// A class and the classes it comes from, nearest first.
    pub fn lineage(&self, name: &str) -> Vec<&SymbolType> {
        let mut out = Vec::new();
        let mut next = self.find(name);
        while let Some(t) = next {
            if out.len() > 30 {
                break;
            }
            out.push(t);
            next = self.by_full.get(&t.base).map(|&i| &self.types[i]);
        }
        out
    }
}

/// A suggestion: label, LSP kind (2 method, 5 field, 7 class, 9 namespace, 10 property,
/// 14 keyword, 23 event, 3 function), text to insert, and documentation.
pub type Suggestion = (String, u8, String, Option<String>);

pub fn field(name: &str, doc: &str) -> Suggestion {
    (name.to_owned(), 5, name.to_owned(), Some(doc.to_owned()))
}

/// The text up to the cursor, and the cursor's line up to it.
pub fn split_at(text: &str, line: u32, character: u32) -> Option<(&str, &str)> {
    let mut start = 0;
    for _ in 0..line {
        start += text[start..].find('\n')? + 1;
    }
    let rest = &text[start..];
    let line_text = &rest[..rest.find('\n').unwrap_or(rest.len())];
    // The editor counts columns in UTF-16 units.
    let mut units = 0;
    let mut bytes = 0;
    for c in line_text.chars() {
        if units >= character as usize {
            break;
        }
        units += c.len_utf16();
        bytes += c.len_utf8();
    }
    Some((&text[..start + bytes], &line_text[..bytes]))
}

/// The function a call's open argument belongs to, and which argument it is (from 1):
/// `component(go, ` → ("component", 2).
pub fn open_call(code: &str) -> Option<(&str, usize)> {
    let mut depth = 0;
    let mut argument = 1;
    for (i, c) in code.char_indices().rev() {
        match c {
            ')' | '}' | ']' => depth += 1,
            '(' | '{' | '[' if depth > 0 => depth -= 1,
            '(' => {
                let name_start = code[..i]
                    .char_indices()
                    .rev()
                    .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
                    .last()
                    .map_or(i, |(j, _)| j);
                return Some((&code[name_start..i], argument));
            }
            '{' | '[' => return None,
            ',' if depth == 0 => argument += 1,
            _ => {}
        }
    }
    None
}

/// Class names in the namespace typed so far (`prefix`, like "UnityEngine.UI."), starting
/// with `word`. Without a namespace, classes come by their short name and insert their full one.
pub fn classes(symbols: &Symbols, prefix: &str, word: &str, components: bool) -> Vec<Suggestion> {
    let matches = |label: &str| label.to_lowercase().starts_with(&word.to_lowercase());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for t in &symbols.types {
        if components && !t.component {
            continue;
        }
        if let Some(rest) = t.full.strip_prefix(prefix) {
            let (label, kind) = match rest.find('.') {
                Some(dot) => (&rest[..dot], 9),
                None => (rest, 7),
            };
            if !label.is_empty() && matches(label) && seen.insert((label.to_owned(), kind)) {
                out.push((
                    label.to_owned(),
                    kind,
                    label.to_owned(),
                    Some(t.full.clone()),
                ));
            }
        }
        if prefix.is_empty()
            && t.full != t.name
            && matches(&t.name)
            && seen.insert((t.full.clone(), 7))
        {
            out.push((t.name.clone(), 7, t.full.clone(), Some(t.full.clone())));
        }
        if out.len() >= 500 {
            break;
        }
    }
    out
}

/// What's directly in a namespace (`prefix` ends with "." or is empty, for the top):
/// the namespaces in it, and unless `namespaces_only`, its classes. For Python's imports.
pub fn children(
    symbols: &Symbols,
    prefix: &str,
    word: &str,
    namespaces_only: bool,
) -> Vec<Suggestion> {
    let word = word.to_lowercase();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for t in &symbols.types {
        let Some(rest) = t.full.strip_prefix(prefix) else {
            continue;
        };
        let (label, kind) = match rest.find('.') {
            Some(dot) => (&rest[..dot], 9),
            None if namespaces_only => continue,
            None => (rest, 7),
        };
        if !label.is_empty()
            && label.to_lowercase().starts_with(&word)
            && seen.insert((label.to_owned(), kind))
        {
            let doc = if kind == 9 {
                format!("{prefix}{label}")
            } else {
                t.full.clone()
            };
            out.push((label.to_owned(), kind, label.to_owned(), Some(doc)));
        }
        if out.len() >= 500 {
            break;
        }
    }
    out
}

/// What before("Class.…") can hook: the class's own methods, and "new" (its constructors).
pub fn hookable(symbols: &Symbols, class: &str, word: &str) -> Vec<Suggestion> {
    let Some(t) = symbols.find(class) else {
        return Vec::new();
    };
    let mut docs: Vec<(String, Vec<String>)> = Vec::new();
    for member in &t.members {
        let (kind, rest) = member.split_at(1);
        if !matches!(kind, "m" | "s" | "c") {
            continue;
        }
        let name = rest.split(['(', ':']).next().unwrap_or(rest);
        if !name.to_lowercase().starts_with(&word.to_lowercase()) {
            continue;
        }
        match docs.iter_mut().find(|(n, _)| n == name) {
            Some((_, signatures)) => signatures.push(rest.to_owned()),
            None => docs.push((name.to_owned(), vec![rest.to_owned()])),
        }
    }
    docs.into_iter()
        .map(|(name, signatures)| {
            let doc = format!("{}.{}", t.name, signatures.join(&format!("\n{}.", t.name)));
            (name.clone(), 2, name, Some(doc))
        })
        .collect()
}

pub fn first_string(code: &str) -> Option<String> {
    let start = code.find(['"', '\''])?;
    let quote = code[start..].chars().next()?;
    let rest = &code[start + 1..];
    Some(rest[..rest.find(quote)?].to_owned())
}

/// A class's members (and its base classes'), for `object.` (instance) or `Class.` (static).
pub fn members(
    symbols: &Symbols,
    class: &str,
    statics: bool,
    methods_only: bool,
    word: &str,
) -> Vec<Suggestion> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Suggestion> = Vec::new();
    for t in symbols.lineage(class) {
        for member in &t.members {
            let (kind, rest) = member.split_at(1);
            let lsp = match (kind, statics) {
                ("m", false) | ("s", true) => 2,
                ("p", false) | ("P", true) if !methods_only => 10,
                ("f", false) | ("F", true) if !methods_only => 5,
                ("e", false) if !methods_only => 23,
                _ => continue,
            };
            let name = rest.split(['(', ':']).next().unwrap_or(rest).trim();
            if !name.to_lowercase().starts_with(&word.to_lowercase()) {
                continue;
            }
            let signature = format!("{}.{rest}", t.name);
            match seen.get(name) {
                // Overloads: one suggestion listing them all.
                Some(&at) => {
                    if let Some(doc) = out[at].3.as_mut()
                        && lsp == 2
                        && doc.lines().count() < 8
                    {
                        doc.push('\n');
                        doc.push_str(&signature);
                    }
                }
                None => {
                    seen.insert(name.to_owned(), out.len());
                    out.push((name.to_owned(), lsp, name.to_owned(), Some(signature)));
                }
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) fn symbols_for_tests() -> Symbols {
    let file: SymbolFile = serde_json::from_value(serde_json::json!({
        "version": 1,
        "types": [
            ["HeroController", "HeroController", "UnityEngine.MonoBehaviour", 1, [
                "cnew()", "mTakeDamage(GameObject go, Int32 amount): Void", "mTakeDamage(Int32 amount): Void",
                "fhp: Int32", "Pinstance: HeroController", "sFindHero(): HeroController"
            ]],
            ["MonoBehaviour", "UnityEngine.MonoBehaviour", "UnityEngine.Component", 1, ["pisActiveAndEnabled: Boolean"]],
            ["Component", "UnityEngine.Component", "", 1, ["pgameObject: GameObject"]],
            ["Text", "UnityEngine.UI.Text", "UnityEngine.Component", 1, ["ptext: String"]],
            ["GameObject", "UnityEngine.GameObject", "", 0, ["mSetActive(Boolean value): Void", "pactiveSelf: Boolean"]],
            ["Time", "UnityEngine.Time", "", 0, ["PtimeScale: Single"]]
        ]
    }))
    .unwrap();
    Symbols::from_file(file).unwrap()
}
