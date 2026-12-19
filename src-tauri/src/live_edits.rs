//! Changes made in the live editor, kept with a mod project so they become part of
//! the mod. They're stored in `LiveEdits/edits.json`, and every time the list
//! changes it's also written out as code that makes the same changes whenever their
//! objects appear in the game: `LiveEdits/LiveEdits.cs` (a small extra plugin in a C#
//! mod's DLL, in plain Unity C#), `LiveEdits/live_edits.lua` for a Lua mod or
//! `LiveEdits/live_edits.py` for a Python mod (their runtime runs it after the mod's main
//! script), or `LiveEdits/live_edits.rs` for a Rust mod (compiled in by `toto::entry!`,
//! which runs it after `main`). Either way it also shows new modders how each change is
//! done in code.

use std::{fmt::Write as _, fs, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scripts::Language;

const FOLDER: &str = "LiveEdits";
const DATA_FILE: &str = "edits.json";
const CODE_FILE: &str = "LiveEdits.cs";
const LUA_FILE: &str = "live_edits.lua";
const PYTHON_FILE: &str = "live_edits.py";
const RUST_FILE: &str = "live_edits.rs";
/// A Rust mod always has this file: `toto::entry!` compiles it in.
pub const RUST_FILE_PATH: &str = "LiveEdits/live_edits.rs";

/// Where an object is: its scene ("DontDestroyOnLoad" for ones kept between scenes)
/// and its path from the scene's root ("Hud Canvas/Health"; "#n" picks the n-th of
/// several children with one name; `\` escapes `/`, `#` and `\` in names).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub scene: String,
    pub path: String,
}

impl Target {
    /// Whether this is `other` or inside it.
    fn within(&self, other: &Target) -> bool {
        self.scene == other.scene
            && (self.path == other.path
                || self
                    .path
                    .strip_prefix(&other.path)
                    .is_some_and(|rest| rest.starts_with('/')))
    }

    fn moved(&self, from: &Target, to: &str) -> Target {
        Target {
            scene: self.scene.clone(),
            path: format!("{to}{}", &self.path[from.path.len()..]),
        }
    }

    fn label(&self) -> &str {
        last_segment(&self.path)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Edit {
    /// A field or property of a component.
    Set {
        target: Target,
        /// The component's C# type, e.g. "TMPro.TextMeshProUGUI".
        component: String,
        /// Which one, if the object has several of that type (0 = the first).
        index: u32,
        /// Whether code can name the component's type.
        component_public: bool,
        member: String,
        /// Whether code can set the member directly.
        member_public: bool,
        /// The inspector's kind of value: "float", "vector2", "color", "enum"…
        value_kind: String,
        /// The member's C# type, e.g. "System.Single".
        value_type: String,
        value_type_public: bool,
        value: Value,
        before: Value,
        /// Set it again every frame, for values the game keeps changing back.
        #[serde(default)]
        keep: bool,
    },
    /// A component switched on or off.
    Enable {
        target: Target,
        component: String,
        index: u32,
        component_public: bool,
        enabled: bool,
        before: bool,
    },
    /// An object shown or hidden.
    Active {
        target: Target,
        active: bool,
        before: bool,
    },
    /// A script of the mod attached to an object: it runs on the object whenever it
    /// appears (ready, then process every frame), like a Godot script on its node.
    Attach {
        target: Target,
        /// The script's file in the project ("scripts/bell.lua").
        script: String,
        /// What the code calls it: the module ("scripts/bell", "bell") or the C# class.
        name: String,
    },
    /// A new interface element.
    Create {
        /// None for a new canvas of its own.
        parent: Option<Target>,
        /// "canvas", "panel", "text", "image", "button" or "empty".
        element: String,
        name: String,
        /// Where the new element is.
        made: Target,
    },
}

impl Edit {
    fn target(&self) -> &Target {
        match self {
            Edit::Set { target, .. }
            | Edit::Enable { target, .. }
            | Edit::Active { target, .. }
            | Edit::Attach { target, .. } => target,
            Edit::Create { made, .. } => made,
        }
    }

    fn same_slot(&self, other: &Edit) -> bool {
        match (self, other) {
            (
                Edit::Set {
                    target: a,
                    component: ca,
                    index: ia,
                    member: ma,
                    ..
                },
                Edit::Set {
                    target: b,
                    component: cb,
                    index: ib,
                    member: mb,
                    ..
                },
            ) => a == b && ca == cb && ia == ib && ma == mb,
            (
                Edit::Enable {
                    target: a,
                    component: ca,
                    index: ia,
                    ..
                },
                Edit::Enable {
                    target: b,
                    component: cb,
                    index: ib,
                    ..
                },
            ) => a == b && ca == cb && ia == ib,
            (Edit::Active { target: a, .. }, Edit::Active { target: b, .. }) => a == b,
            (
                Edit::Attach {
                    target: a,
                    script: sa,
                    ..
                },
                Edit::Attach {
                    target: b,
                    script: sb,
                    ..
                },
            ) => a == b && sa == sb,
            _ => false,
        }
    }

    /// Whether it changes nothing (a value put back as it was).
    fn is_undone(&self) -> bool {
        match self {
            Edit::Set { value, before, .. } => value == before,
            Edit::Enable {
                enabled, before, ..
            } => enabled == before,
            Edit::Active { active, before, .. } => active == before,
            Edit::Create { .. } | Edit::Attach { .. } => false,
        }
    }

    fn keeps(&self) -> bool {
        matches!(self, Edit::Set { keep: true, .. })
    }
}

#[derive(Serialize, Deserialize, Default)]
struct EditFile {
    version: u32,
    edits: Vec<Edit>,
}

/// What the workspace shows: the changes, and the file they're written to.
#[derive(Serialize)]
pub struct EditsView {
    edits: Vec<Edit>,
    /// "LiveEdits/LiveEdits.cs" while there are changes.
    code: Option<String>,
}

/// What the generated plugin needs to know about its mod.
pub struct ModInfo {
    /// The mod's namespace (its project name).
    pub namespace: String,
    pub name: String,
    pub version: String,
    /// The mod's plugin id; the live edits plugin gets this plus ".liveedits".
    pub guid: String,
    /// A script mod: the changes are written in its language.
    pub script: Option<Language>,
}

pub fn load(project: &Path) -> Vec<Edit> {
    fs::read_to_string(project.join(FOLDER).join(DATA_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<EditFile>(&text).ok())
        .map(|file| file.edits)
        .unwrap_or_default()
}

/// Saves the list, and writes it into the mod's code.
fn store(project: &Path, info: &ModInfo, edits: &[Edit]) -> Result<EditsView, String> {
    let dir = project.join(FOLDER);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = EditFile {
        version: 1,
        edits: edits.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    fs::write(dir.join(DATA_FILE), text).map_err(|e| format!("Couldn't save the changes: {e}"))?;
    let code = write_code(project, info, edits)?;
    Ok(EditsView {
        edits: edits.to_vec(),
        code,
    })
}

pub fn view(project: &Path) -> EditsView {
    EditsView {
        edits: load(project),
        code: [CODE_FILE, LUA_FILE, PYTHON_FILE, RUST_FILE]
            .into_iter()
            .find(|file| project.join(FOLDER).join(file).is_file())
            .map(|file| format!("{FOLDER}/{file}")),
    }
}

/// Adds a change; a later change to the same value replaces the earlier one.
pub fn record(project: &Path, info: &ModInfo, edit: Edit) -> Result<EditsView, String> {
    let mut edits = load(project);
    add(&mut edits, edit);
    store(project, info, &edits)
}

fn add(edits: &mut Vec<Edit>, edit: Edit) {
    if let Some(at) = edits.iter().position(|e| e.same_slot(&edit)) {
        // Keeps the original "before" (and the keep-applying choice).
        let merged = merge(&edits[at], edit);
        if merged.is_undone() {
            edits.remove(at);
        } else {
            edits[at] = merged;
        }
        return;
    }
    if !edit.is_undone() {
        edits.push(edit);
    }
}

fn merge(old: &Edit, new: Edit) -> Edit {
    match (old, new) {
        (
            Edit::Set { before, keep, .. },
            Edit::Set {
                target,
                component,
                index,
                component_public,
                member,
                member_public,
                value_kind,
                value_type,
                value_type_public,
                value,
                ..
            },
        ) => Edit::Set {
            target,
            component,
            index,
            component_public,
            member,
            member_public,
            value_kind,
            value_type,
            value_type_public,
            value,
            before: before.clone(),
            keep: *keep,
        },
        (
            Edit::Enable { before, .. },
            Edit::Enable {
                target,
                component,
                index,
                component_public,
                enabled,
                ..
            },
        ) => Edit::Enable {
            target,
            component,
            index,
            component_public,
            enabled,
            before: *before,
        },
        (Edit::Active { before, .. }, Edit::Active { target, active, .. }) => Edit::Active {
            target,
            active,
            before: *before,
        },
        (_, new) => new,
    }
}

/// Removes one change (the UI puts the old value back in the game).
pub fn forget(project: &Path, info: &ModInfo, index: usize) -> Result<EditsView, String> {
    let mut edits = load(project);
    if index < edits.len() {
        let removed = edits.remove(index);
        // Removing a new element removes everything done to it too.
        if let Edit::Create { made, .. } = &removed {
            edits.retain(|e| !e.target().within(made));
        }
    }
    store(project, info, &edits)
}

/// A new element was deleted in the editor: forget it and everything done to it.
pub fn forget_object(project: &Path, info: &ModInfo, target: &Target) -> Result<EditsView, String> {
    let mut edits = load(project);
    edits.retain(|e| !e.target().within(target));
    store(project, info, &edits)
}

/// A new element was renamed: follow it to its new path.
pub fn renamed(
    project: &Path,
    info: &ModInfo,
    from: &Target,
    to_path: &str,
    name: &str,
) -> Result<EditsView, String> {
    let mut edits = load(project);
    for edit in &mut edits {
        match edit {
            Edit::Set { target, .. }
            | Edit::Enable { target, .. }
            | Edit::Active { target, .. }
            | Edit::Attach { target, .. } => {
                if target.within(from) {
                    *target = target.moved(from, to_path);
                }
            }
            Edit::Create {
                parent,
                made,
                name: made_name,
                ..
            } => {
                if made == from {
                    *made_name = name.to_owned();
                }
                if made.within(from) {
                    *made = made.moved(from, to_path);
                }
                if let Some(parent) = parent
                    && parent.within(from)
                {
                    *parent = parent.moved(from, to_path);
                }
            }
        }
    }
    store(project, info, &edits)
}

pub fn set_keep(
    project: &Path,
    info: &ModInfo,
    index: usize,
    keep_it: bool,
) -> Result<EditsView, String> {
    let mut edits = load(project);
    if let Some(Edit::Set { keep, .. }) = edits.get_mut(index) {
        *keep = keep_it;
    }
    store(project, info, &edits)
}

/// A script attached to an object in the live editor: the file made for it, and the changes.
#[derive(Serialize)]
pub struct Attached {
    /// The new script, relative to the project.
    pub path: String,
    pub view: EditsView,
}

/// Attaches a new script to an object, like Godot's "Attach Script": a file in the mod's
/// language (named after the object) with a `ready` that runs when the object appears and
/// a `process` that runs every frame while it's there, and the change that runs it there.
/// C# mods get a MonoBehaviour (Unity's own scripts: Start and Update).
pub fn attach(
    project: &Path,
    info: &ModInfo,
    target: Target,
    object: &str,
) -> Result<Attached, String> {
    let failed = |e: std::io::Error| format!("Couldn't make the script: {e}");
    let words = words(object);
    let where_ = format!(
        "{} (in {}, {})",
        object.trim(),
        target.scene,
        target.path.replace("\\/", "/")
    );
    let (path, name, text) = match info.script {
        Some(Language::Lua) => {
            let module = unused(project, &snake(&words), |m| format!("scripts/{m}.lua"));
            let text = format!(
                "-- Attached to {where_} in the live editor.
-- The game runs `ready` when the object appears, and `process` every frame while it's there,
-- like a Godot script's _ready and _process. `node` is the object, `dt` the seconds since
-- the last frame.
local script = {{}}

function script.ready(node)
end

function script.process(node, dt)
end

return script
"
            );
            (
                format!("scripts/{module}.lua"),
                format!("scripts/{module}"),
                text,
            )
        }
        Some(Language::Python) => {
            let module = unused(project, &snake(&words), |m| format!("scripts/{m}.py"));
            let package = project.join("scripts").join("__init__.py");
            if !package.is_file() {
                fs::create_dir_all(project.join("scripts")).map_err(failed)?;
                fs::write(
                    &package,
                    "# The scripts attached to objects in the live editor (a package, so they import).\n",
                )
                .map_err(failed)?;
            }
            let text = format!(
                "# Attached to {where_} in the live editor.
# The game calls `ready` when the object appears, and `process` every frame while it's there,
# like a Godot script's _ready and _process. `node` is the object, `dt` the seconds since
# the last frame.


def ready(node):
    pass


def process(node, dt):
    pass
"
            );
            (format!("scripts/{module}.py"), module, text)
        }
        Some(Language::Rust) => {
            let module = unused(project, &snake(&words), |m| format!("src/scripts/{m}.rs"));
            add_rust_module(project, &module).map_err(failed)?;
            let text = format!(
                "//! Attached to {where_} in the live editor.
//! The game calls `ready` when the object appears, and `process` every frame while it's
//! there, like a Godot script's _ready and _process. `node` is the object, `dt` the seconds
//! since the last frame.

#[allow(unused_imports)]
use toto::*;

#[allow(unused_variables)]
pub fn ready(node: Obj) {{}}

#[allow(unused_variables)]
pub fn process(node: Obj, dt: f32) {{}}
"
            );
            (format!("src/scripts/{module}.rs"), module, text)
        }
        None => {
            let class = unused(project, &format!("{}Script", pascal(&words)), |c| {
                format!("Scripts/{c}.cs")
            });
            let text = format!(
                "using UnityEngine;

namespace {ns}.Scripts;

/// <summary>
/// Attached to {where_} in the live editor: your mod adds it to the object whenever it
/// appears. Unity runs Start once, then Update every frame, like a Godot script's _ready
/// and _process.
/// </summary>
public sealed class {class} : MonoBehaviour
{{
    private void Start()
    {{
    }}

    private void Update()
    {{
    }}
}}
",
                ns = info.namespace
            );
            (format!("Scripts/{class}.cs"), class, text)
        }
    };
    let file = project.join(&path);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    fs::write(&file, text).map_err(failed)?;
    let view = record(
        project,
        info,
        Edit::Attach {
            target,
            script: path.clone(),
            name,
        },
    )?;
    Ok(Attached { path, view })
}

/// A name's words, ASCII letters and digits only ("Hornet Needle (1)" → Hornet, Needle, 1).
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            // camelCase and PascalCase split too.
            if c.is_ascii_uppercase() && previous_lower && !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
            word.push(c);
        } else if !word.is_empty() {
            out.push(std::mem::take(&mut word));
            previous_lower = false;
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    if out.is_empty() {
        out.push("node".to_owned());
    }
    out
}

/// hornet_needle_1 (a name for Lua, Python and Rust).
fn snake(words: &[String]) -> String {
    let name = words
        .iter()
        .map(|w| w.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join("_");
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("node_{name}")
    } else {
        name
    }
}

/// HornetNeedle1 (a C# class name).
fn pascal(words: &[String]) -> String {
    let name: String = words
        .iter()
        .map(|w| {
            let mut chars = w.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect();
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("Node{name}")
    } else {
        name
    }
}

/// `base`, or base_2, base_3… (Base2… for C#) when that file is taken.
fn unused(project: &Path, base: &str, file: impl Fn(&str) -> String) -> String {
    let separator = if base.contains('_') || base.chars().all(|c| !c.is_ascii_uppercase()) {
        "_"
    } else {
        ""
    };
    let mut name = base.to_owned();
    let mut n = 2;
    while project.join(file(&name)).exists() {
        name = format!("{base}{separator}{n}");
        n += 1;
    }
    name
}

/// A Rust mod's attached scripts are modules of `src/scripts/`: lists the new one in
/// `src/scripts/mod.rs`, and `mod scripts;` in `src/lib.rs` the first time.
fn add_rust_module(project: &Path, module: &str) -> std::io::Result<()> {
    let dir = project.join("src").join("scripts");
    fs::create_dir_all(&dir)?;
    let list = dir.join("mod.rs");
    let mut text = fs::read_to_string(&list).unwrap_or_else(|_| {
        "//! The scripts attached to objects in the live editor (LiveEdits runs them).\n\n"
            .to_owned()
    });
    let line = format!("pub mod {module};");
    if !text.lines().any(|l| l.trim() == line) {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        text.push('\n');
        fs::write(&list, text)?;
    }
    let lib = project.join("src").join("lib.rs");
    let source = fs::read_to_string(&lib)?;
    if !source
        .lines()
        .any(|l| matches!(l.trim(), "mod scripts;" | "pub mod scripts;"))
    {
        // After the file's leading doc comments and attributes, before the code.
        let mut at = 0;
        for line in source.split_inclusive('\n') {
            let t = line.trim_start();
            if t.starts_with("//!") || t.starts_with("#![") || t.trim().is_empty() {
                at += line.len();
            } else {
                break;
            }
        }
        let mut patched = String::with_capacity(source.len() + 16);
        patched.push_str(&source[..at]);
        patched.push_str("mod scripts;\n");
        if !source[at..].starts_with('\n') {
            patched.push('\n');
        }
        patched.push_str(&source[at..]);
        fs::write(&lib, patched)?;
    }
    Ok(())
}

/// Writes LiveEdits.cs, or removes it when there are no changes (a plugin that
/// does nothing would only slow the game's start). Returns its path in the project.
fn write_code(project: &Path, info: &ModInfo, edits: &[Edit]) -> Result<Option<String>, String> {
    let file = match info.script {
        Some(Language::Lua) => LUA_FILE,
        Some(Language::Python) => PYTHON_FILE,
        Some(Language::Rust) => RUST_FILE,
        None => CODE_FILE,
    };
    let path = project.join(FOLDER).join(file);
    if edits.is_empty() && info.script != Some(Language::Rust) {
        let _ = fs::remove_file(&path);
        return Ok(None);
    }
    let code = match info.script {
        Some(Language::Lua) => generate_lua(edits),
        Some(Language::Python) => generate_python(edits),
        Some(Language::Rust) => generate_rust(edits),
        None => generate(edits, info),
    };
    if fs::read_to_string(&path).ok().as_deref() != Some(code.as_str()) {
        fs::write(&path, code).map_err(|e| format!("Couldn't write {file}: {e}"))?;
    }
    Ok(Some(format!("{FOLDER}/{file}")))
}

// --- The C# ---

/// Changes grouped by the object they apply to, in the order they were made.
struct Block<'a> {
    target: &'a Target,
    edits: Vec<&'a Edit>,
}

fn blocks<'a>(edits: impl Iterator<Item = &'a Edit>) -> Vec<Block<'a>> {
    let mut list: Vec<Block<'a>> = Vec::new();
    for edit in edits {
        if let Edit::Attach { .. } = edit {
            continue;
        }
        if let Edit::Create { .. } = edit {
            // Each new element is its own step, in order.
            list.push(Block {
                target: edit.target(),
                edits: vec![edit],
            });
            continue;
        }
        match list
            .iter_mut()
            .find(|b| b.target == edit.target() && !matches!(b.edits[0], Edit::Create { .. }))
        {
            Some(block) => block.edits.push(edit),
            None => list.push(Block {
                target: edit.target(),
                edits: vec![edit],
            }),
        }
    }
    list
}

/// The scripts attached to objects: (object, file, what the code calls it).
fn attached(edits: &[Edit]) -> Vec<(&Target, &str, &str)> {
    edits
        .iter()
        .filter_map(|e| match e {
            Edit::Attach {
                target,
                script,
                name,
            } => Some((target, script.as_str(), name.as_str())),
            _ => None,
        })
        .collect()
}

pub fn generate(edits: &[Edit], info: &ModInfo) -> String {
    let mut once = String::new();
    for block in blocks(edits.iter().filter(|e| !e.keeps())) {
        write_block(&mut once, &block, "When");
    }
    for (target, script, name) in attached(edits) {
        if !once.is_empty() {
            once.push('\n');
        }
        let _ = writeln!(
            once,
            "        // Script attached to {} ({}): {script}",
            target.label().replace("\\/", "/"),
            target.scene
        );
        let _ = writeln!(
            once,
            "        When({}, {}, go => Attach<global::{}.Scripts.{name}>(go));",
            cs_string(&target.scene),
            cs_string(&target.path),
            info.namespace
        );
    }
    let mut every = String::new();
    for block in blocks(edits.iter().filter(|e| e.keeps())) {
        write_block(&mut every, &block, "Every");
    }
    let mut out = String::new();
    let _ = write!(
        out,
        "{HEADER}namespace {ns}.LiveEdits;

/// <summary>
/// Makes the changes from the live editor whenever their objects appear in the game.
/// </summary>
[BepInPlugin({guid}, {name}, {version})]
public sealed class LiveEditsPlugin : BaseUnityPlugin
{{
    private void Awake() => StartCoroutine(Watch());

    // Objects come and go with scenes and menus, so look for them twice a second.
    private IEnumerator Watch()
    {{
        var wait = new WaitForSecondsRealtime(0.5f);
        while (true)
        {{
            ApplyChanges();
            yield return wait;
        }}
    }}

    private void LateUpdate() => KeepChanges();

    /// <summary>Changes made once to each object.</summary>
    private void ApplyChanges()
    {{
{once}    }}

    /// <summary>Changes set again every frame, because the game keeps changing them back.</summary>
    private void KeepChanges()
    {{
{every}    }}
{HELPERS}}}
",
        ns = info.namespace,
        guid = cs_string(&format!("{}.liveedits", info.guid)),
        name = cs_string(&format!("{} (live edits)", info.name)),
        version = cs_string(&info.version),
    );
    out
}

fn write_block(out: &mut String, block: &Block, helper: &str) {
    const IN: &str = "        ";
    if !out.is_empty() {
        out.push('\n');
    }
    if let [
        Edit::Create {
            parent,
            element,
            name,
            ..
        },
    ] = block.edits.as_slice()
    {
        let _ = writeln!(out, "{IN}// New {element}: {name}");
        let make = format!("Make({}, {{0}}, {})", cs_string(element), cs_string(name));
        match parent {
            Some(parent) => {
                let _ = writeln!(
                    out,
                    "{IN}When({}, {}, parent => {});",
                    cs_string(&parent.scene),
                    cs_string(&parent.path),
                    make.replace("{0}", "parent")
                );
            }
            None => {
                let _ = writeln!(out, "{IN}Once(() => {});", make.replace("{0}", "null"));
            }
        }
        return;
    }
    let _ = writeln!(
        out,
        "{IN}// {} ({})",
        block.target.label().replace("\\/", "/"),
        block.target.scene
    );
    let _ = writeln!(
        out,
        "{IN}{helper}({}, {}, go =>",
        cs_string(&block.target.scene),
        cs_string(&block.target.path)
    );
    let _ = writeln!(out, "{IN}{{");
    for edit in &block.edits {
        let _ = writeln!(out, "{IN}    {}", statement(edit));
    }
    let _ = writeln!(out, "{IN}}});");
}

fn component_expr(component: &str, index: u32, public: bool) -> String {
    match (public, index) {
        (true, 0) => format!("go.GetComponent<{component}>()"),
        (true, n) => format!("Nth<{component}>(go, {n})"),
        (false, n) => format!("Nth(go, {}, {n})", cs_string(component)),
    }
}

fn statement(edit: &Edit) -> String {
    match edit {
        Edit::Active { active, .. } => format!("go.SetActive({active});"),
        Edit::Enable {
            component,
            index,
            component_public,
            enabled,
            ..
        } => {
            let c = component_expr(component, *index, *component_public);
            if *component_public {
                format!("{c}.enabled = {enabled};")
            } else {
                format!("SetMember({c}, \"enabled\", {enabled});")
            }
        }
        Edit::Set {
            component,
            index,
            component_public,
            member,
            member_public,
            value_kind,
            value_type,
            value_type_public,
            value,
            ..
        } => {
            let c = component_expr(component, *index, *component_public);
            let direct = *component_public && *member_public;
            let literal = literal(value_kind, value_type, *value_type_public, value);
            if value_kind == "asset" && !value.is_null() && direct {
                // Keep the current one if the game hasn't loaded the asset yet.
                format!("{c}.{member} = {literal} ?? {c}.{member};")
            } else if direct {
                format!("{c}.{member} = {literal};")
            } else {
                format!("SetMember({c}, {}, {literal});", cs_string(member))
            }
        }
        Edit::Create { .. } | Edit::Attach { .. } => String::new(),
    }
}

/// A C# expression for a value from the inspector.
fn literal(kind: &str, ty: &str, type_public: bool, value: &Value) -> String {
    let numbers = || -> Vec<f64> {
        value
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
            .unwrap_or_default()
    };
    let floats = |n: usize| {
        let mut list = numbers();
        list.resize(n, 0.0);
        list.iter()
            .map(|x| float(*x))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let ints = |n: usize| {
        let mut list = numbers();
        list.resize(n, 0.0);
        list.iter()
            .map(|x| format!("{}", x.round() as i64))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match kind {
        "bool" => value.as_bool().unwrap_or(false).to_string(),
        "int" => {
            let n = value.as_f64().unwrap_or(0.0).round() as i64;
            match ty {
                "System.Int64" => format!("{n}L"),
                "System.UInt32" => format!("{n}u"),
                "System.Int16" => format!("(short){n}"),
                "System.UInt16" => format!("(ushort){n}"),
                "System.Byte" => format!("(byte){n}"),
                "System.SByte" => format!("(sbyte){n}"),
                "UnityEngine.LayerMask" => format!("(LayerMask){n}"),
                _ => n.to_string(),
            }
        }
        "float" => {
            let x = value.as_f64().unwrap_or(0.0);
            if ty == "System.Double" {
                format!("{}d", number(x))
            } else {
                float(x)
            }
        }
        "string" => cs_string(value.as_str().unwrap_or_default()),
        "enum" => {
            let name = value.as_str().unwrap_or_default();
            let names: Vec<&str> = name.split(',').map(str::trim).collect();
            if type_public && names.iter().all(|n| is_identifier(n)) {
                names
                    .iter()
                    .map(|n| format!("{ty}.{n}"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            } else {
                format!("EnumValue({}, {})", cs_string(ty), cs_string(name))
            }
        }
        "vector2" => format!("new Vector2({})", floats(2)),
        "vector3" => format!("new Vector3({})", floats(3)),
        "vector4" => format!("new Vector4({})", floats(4)),
        "vector2i" => format!("new Vector2Int({})", ints(2)),
        "vector3i" => format!("new Vector3Int({})", ints(3)),
        "rect" => format!("new Rect({})", floats(4)),
        "rotation" => format!("Quaternion.Euler({})", floats(3)),
        "color" => {
            if ty == "UnityEngine.Color32" {
                let bytes = numbers()
                    .iter()
                    .map(|x| format!("{}", (x * 255.0).round().clamp(0.0, 255.0) as u8))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("new Color32({bytes})")
            } else {
                format!("new Color({})", floats(4))
            }
        }
        "asset" => {
            let name = value.get("name").and_then(Value::as_str).or(value.as_str());
            match name {
                None => "null".to_owned(),
                Some(name) if type_public => format!("Asset<{ty}>({})", cs_string(name)),
                Some(name) => format!("Asset({}, {})", cs_string(ty), cs_string(name)),
            }
        }
        _ => "default".to_owned(),
    }
}

fn number(x: f64) -> String {
    if x.is_finite() {
        // Rust never writes exponents here, so this is valid C#.
        let text = format!("{x}");
        if text == "-0" { "0".to_owned() } else { text }
    } else {
        "0".to_owned()
    }
}

fn float(x: f64) -> String {
    if x.is_nan() {
        "float.NaN".to_owned()
    } else if x.is_infinite() {
        if x > 0.0 {
            "float.PositiveInfinity".to_owned()
        } else {
            "float.NegativeInfinity".to_owned()
        }
    } else {
        // At float precision (the shortest text that reads back as the same float):
        // 327.70115375959796 → 327.70114. Rust writes no exponents, so it's valid C#.
        let value = x.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32;
        let text = value.to_string();
        format!("{}f", if text == "-0" { "0" } else { &text })
    }
}

fn is_identifier(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn cs_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The last name in a path, with its escapes and "#n" left in.
fn last_segment(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'/' => start = i + 1,
            _ => {}
        }
        i += 1;
    }
    &path[start..]
}

const HEADER: &str = "// <auto-generated>
// Written by the live editor in Toto's Mod Loader, from LiveEdits/edits.json.
// Make changes in the live editor: it replaces this file when you save there.
// Your own code goes in other files.
// </auto-generated>
#nullable disable
using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using BepInEx;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.UI;
using Object = UnityEngine.Object;

";

/// The same in every LiveEdits.cs. `Make` matches the live editor's (bridge/Builder.cs).
const HELPERS: &str = r##"
    /// <summary>Adds a script of the mod to an object (once: it stays while the object does).</summary>
    private static void Attach<T>(GameObject go) where T : Component
    {
        if (go.GetComponent<T>() == null)
        {
            go.AddComponent<T>();
        }
    }
    // --- How the changes find their objects (the same in every LiveEdits.cs) ---

    private readonly HashSet<long> done = new HashSet<long>();
    private readonly Dictionary<int, GameObject> kept = new Dictionary<int, GameObject>();
    private readonly Dictionary<int, float> nextLook = new Dictionary<int, float>();

    /// <summary>Runs <paramref name="change"/> once on each object found at the path.</summary>
    private void When(string scene, string path, Action<GameObject> change, [CallerLineNumber] int line = 0)
    {
        var go = Find(scene, path);
        if (go == null || !done.Add(((long)line << 32) | (uint)go.GetInstanceID()))
        {
            return;
        }
        try
        {
            change(go);
        }
        catch (Exception e)
        {
            Logger.LogWarning($"Couldn't change {path}: {e.Message}");
        }
    }

    /// <summary>Runs <paramref name="change"/> once.</summary>
    private void Once(Action change, [CallerLineNumber] int line = 0)
    {
        if (done.Add((long)line << 32))
        {
            change();
        }
    }

    /// <summary>Runs <paramref name="change"/> every frame while the object is there.</summary>
    private void Every(string scene, string path, Action<GameObject> change, [CallerLineNumber] int line = 0)
    {
        kept.TryGetValue(line, out var go);
        if (go == null)
        {
            nextLook.TryGetValue(line, out float next);
            if (Time.unscaledTime < next)
            {
                return;
            }
            nextLook[line] = Time.unscaledTime + 0.5f;
            kept[line] = go = Find(scene, path);
            if (go == null)
            {
                return;
            }
        }
        try
        {
            change(go);
        }
        catch (Exception e)
        {
            kept[line] = null;
            nextLook[line] = Time.unscaledTime + 5f;
            Logger.LogWarning($"Couldn't change {path}: {e.Message}");
        }
    }

    /// <summary>The object at a path ("Canvas/Panel"; "#n" for the n-th child with a name), or null.</summary>
    private GameObject Find(string scene, string path)
    {
        var parts = Split(path);
        Transform at = null;
        var roots = new List<Transform>();
        if (scene == "DontDestroyOnLoad")
        {
            foreach (var root in gameObject.scene.GetRootGameObjects())
            {
                roots.Add(root.transform);
            }
        }
        else
        {
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                var s = SceneManager.GetSceneAt(i);
                if (s.isLoaded && s.name == scene)
                {
                    foreach (var root in s.GetRootGameObjects())
                    {
                        roots.Add(root.transform);
                    }
                }
            }
        }
        for (int p = 0; p < parts.Count; p++)
        {
            var candidates = roots;
            if (p > 0)
            {
                if (at == null)
                {
                    return null;
                }
                candidates = new List<Transform>();
                for (int i = 0; i < at.childCount; i++)
                {
                    candidates.Add(at.GetChild(i));
                }
            }
            at = null;
            int n = 0;
            foreach (var c in candidates)
            {
                if (c.name == parts[p].Name && n++ == parts[p].Index)
                {
                    at = c;
                    break;
                }
            }
        }
        return at != null ? at.gameObject : null;
    }

    private static List<(string Name, int Index)> Split(string path)
    {
        var parts = new List<(string, int)>();
        var name = new System.Text.StringBuilder();
        string index = null;
        for (int i = 0; i <= path.Length; i++)
        {
            char c = i < path.Length ? path[i] : '/';
            if (c == '\\' && i + 1 < path.Length)
            {
                name.Append(path[++i]);
            }
            else if (c == '/')
            {
                parts.Add((name.ToString(), index == null ? 0 : int.Parse(index)));
                name.Clear();
                index = null;
            }
            else if (c == '#' && index == null)
            {
                index = "";
            }
            else if (index != null)
            {
                index += c;
            }
            else
            {
                name.Append(c);
            }
        }
        return parts;
    }

    /// <summary>The index-th component of exactly type T.</summary>
    private static T Nth<T>(GameObject go, int index) where T : Component
    {
        int n = 0;
        foreach (var c in go.GetComponents<T>())
        {
            if (c.GetType() == typeof(T) && n++ == index)
            {
                return c;
            }
        }
        return null;
    }

    /// <summary>A component the mod can't name in code (a private type).</summary>
    private static Component Nth(GameObject go, string type, int index)
    {
        int n = 0;
        foreach (var c in go.GetComponents<Component>())
        {
            if (c != null && c.GetType().FullName.Replace('+', '.') == type && n++ == index)
            {
                return c;
            }
        }
        return null;
    }

    /// <summary>Sets a field or property code can't reach directly (a private one).</summary>
    private static void SetMember(object target, string name, object value)
    {
        const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
        for (var t = target.GetType(); t != null; t = t.BaseType)
        {
            var field = t.GetField(name, flags);
            if (field != null)
            {
                field.SetValue(target, value);
                return;
            }
            var property = t.GetProperty(name, flags);
            if (property != null)
            {
                property.SetValue(target, value, null);
                return;
            }
        }
        throw new MissingMemberException(target.GetType().Name, name);
    }

    /// <summary>A loaded asset (sprite, font…) by name, or null if the game hasn't loaded it.</summary>
    private static T Asset<T>(string name) where T : Object
    {
        foreach (var o in Resources.FindObjectsOfTypeAll<T>())
        {
            if (o.name == name)
            {
                return o;
            }
        }
        return null;
    }

    private static Object Asset(string type, string name)
    {
        foreach (var o in Resources.FindObjectsOfTypeAll(FindType(type)))
        {
            if (o.name == name)
            {
                return o;
            }
        }
        return null;
    }

    private static object EnumValue(string type, string name) => Enum.Parse(FindType(type), name);

    private static Type FindType(string name)
    {
        foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
        {
            var type = assembly.GetType(name, false) ?? assembly.GetType(NestedName(name), false);
            if (type != null)
            {
                return type;
            }
        }
        throw new TypeLoadException(name);
    }

    private static string NestedName(string name)
    {
        int dot = name.LastIndexOf('.');
        return dot < 0 ? name : name.Substring(0, dot) + "+" + name.Substring(dot + 1);
    }

    // --- New interface elements (as the live editor makes them) ---

    private static GameObject Make(string kind, GameObject parent, string name)
    {
        if (kind == "canvas")
        {
            var root = new GameObject(name, typeof(RectTransform));
            var canvas = root.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            canvas.sortingOrder = 100;
            var scaler = root.AddComponent<CanvasScaler>();
            scaler.uiScaleMode = CanvasScaler.ScaleMode.ScaleWithScreenSize;
            scaler.referenceResolution = new Vector2(1920, 1080);
            scaler.matchWidthOrHeight = 0.5f;
            root.AddComponent<GraphicRaycaster>();
            if (parent != null)
            {
                root.transform.SetParent(parent.transform, false);
            }
            else
            {
                DontDestroyOnLoad(root);
            }
            return root;
        }
        var go = new GameObject(name, typeof(RectTransform));
        go.layer = parent.layer;
        var rect = (RectTransform)go.transform;
        rect.SetParent(parent.transform, false);
        switch (kind)
        {
            case "panel":
                rect.sizeDelta = new Vector2(500, 300);
                go.AddComponent<Image>().color = new Color(0.08f, 0.08f, 0.1f, 0.8f);
                break;
            case "image":
                rect.sizeDelta = new Vector2(100, 100);
                go.AddComponent<Image>().raycastTarget = false;
                break;
            case "text":
                rect.sizeDelta = new Vector2(400, 80);
                AddText(go, "New text", 36);
                break;
            case "button":
            {
                rect.sizeDelta = new Vector2(260, 70);
                var background = go.AddComponent<Image>();
                background.color = new Color(0.2f, 0.2f, 0.25f, 0.9f);
                go.AddComponent<Button>().targetGraphic = background;
                var label = new GameObject("Label", typeof(RectTransform));
                label.layer = go.layer;
                var labelRect = (RectTransform)label.transform;
                labelRect.SetParent(rect, false);
                labelRect.anchorMin = Vector2.zero;
                labelRect.anchorMax = Vector2.one;
                labelRect.offsetMin = Vector2.zero;
                labelRect.offsetMax = Vector2.zero;
                AddText(label, "Button", 30);
                break;
            }
            default:
                rect.sizeDelta = new Vector2(100, 100);
                break;
        }
        return go;
    }

    private static Font font;

    // Unity's classic Text, like the game's own menus, in the font most of the game's text uses.
    private static void AddText(GameObject go, string text, int size)
    {
        var label = go.AddComponent<UnityEngine.UI.Text>();
        if (font == null)
        {
            var uses = new Dictionary<Font, int>();
            foreach (var other in FindObjectsByType<UnityEngine.UI.Text>(FindObjectsSortMode.None))
            {
                if (other.font != null)
                {
                    uses.TryGetValue(other.font, out int n);
                    uses[other.font] = n + 1;
                }
            }
            foreach (var pair in uses)
            {
                if (font == null || pair.Value > uses[font])
                {
                    font = pair.Key;
                }
            }
            if (font == null)
            {
                font = Resources.GetBuiltinResource<Font>("LegacyRuntime.ttf");
            }
        }
        label.font = font;
        label.text = text;
        label.fontSize = size;
        label.color = Color.white;
        label.alignment = TextAnchor.MiddleCenter;
        label.horizontalOverflow = HorizontalWrapMode.Wrap;
        label.verticalOverflow = VerticalWrapMode.Overflow;
        label.raycastTarget = false;
    }
"##;

// --- The Lua ---

const LUA_HEADER: &str =
    "-- Written by the live editor in Toto's Mod Loader, from LiveEdits/edits.json.
-- Make changes in the live editor: it replaces this file when you record more.
-- Your own code goes in main.lua; the game runs this file after it.
";

/// The changes as Lua for the runtime (lua/README.md has its functions).
pub fn generate_lua(edits: &[Edit]) -> String {
    let mut out = LUA_HEADER.to_owned();
    for block in blocks(edits.iter().filter(|e| !e.keeps())) {
        write_lua_block(&mut out, &block, "when");
    }
    let kept: Vec<&Edit> = edits.iter().filter(|e| e.keeps()).collect();
    if !kept.is_empty() {
        out.push_str("\n-- Set again every frame, because the game keeps changing them back.\n");
        for block in blocks(kept.into_iter()) {
            write_lua_block(&mut out, &block, "every");
        }
    }
    for (target, script, name) in attached(edits) {
        let (scene, path) = (lua_string(&target.scene), lua_string(&target.path));
        let _ = write!(
            out,
            "
-- Script attached to {} ({}): {script}
do
\tlocal script = require({})
\twhen({scene}, {path}, function(node)
\t\tif script.ready then script.ready(node) end
\tend)
\tevery({scene}, {path}, function(node)
\t\tif script.process then script.process(node, class(\"Time\").deltaTime) end
\tend)
end
",
            target.label().replace("\\/", "/"),
            target.scene,
            lua_string(name)
        );
    }
    out
}

fn write_lua_block(out: &mut String, block: &Block, helper: &str) {
    out.push('\n');
    if let [
        Edit::Create {
            parent,
            element,
            name,
            ..
        },
    ] = block.edits.as_slice()
    {
        let _ = writeln!(out, "-- New {element}: {name}");
        match parent {
            Some(parent) => {
                let _ = writeln!(
                    out,
                    "when({}, {}, function(parent)\n    make({}, parent, {})\nend)",
                    lua_string(&parent.scene),
                    lua_string(&parent.path),
                    lua_string(element),
                    lua_string(name)
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "make({}, nil, {})",
                    lua_string(element),
                    lua_string(name)
                );
            }
        }
        return;
    }
    let _ = writeln!(
        out,
        "-- {} ({})",
        block.target.label().replace("\\/", "/"),
        block.target.scene
    );
    let _ = writeln!(
        out,
        "{helper}({}, {}, function(go)",
        lua_string(&block.target.scene),
        lua_string(&block.target.path)
    );
    for edit in &block.edits {
        let _ = writeln!(out, "    {}", lua_statement(edit));
    }
    let _ = writeln!(out, "end)");
}

fn lua_component(component: &str, index: u32) -> String {
    if index == 0 {
        format!("component(go, {})", lua_string(component))
    } else {
        format!("component(go, {}, {})", lua_string(component), index + 1)
    }
}

fn lua_statement(edit: &Edit) -> String {
    match edit {
        Edit::Active { active, .. } => format!("go:SetActive({active})"),
        Edit::Enable {
            component,
            index,
            enabled,
            ..
        } => format!(
            "set({}, \"enabled\", {enabled})",
            lua_component(component, *index)
        ),
        Edit::Set {
            component,
            index,
            member,
            value_kind,
            value_type,
            value,
            ..
        } => {
            let c = lua_component(component, *index);
            let m = lua_string(member);
            let v = lua_literal(value_kind, value_type, value);
            if value_kind == "asset" && !value.is_null() {
                // Keep the current one if the game hasn't loaded the asset yet.
                format!("set({c}, {m}, {v} or get({c}, {m}))")
            } else {
                format!("set({c}, {m}, {v})")
            }
        }
        Edit::Create { .. } | Edit::Attach { .. } => String::new(),
    }
}

/// A Lua expression for a value from the inspector; the runtime's set() turns it
/// into the member's type (a string into an enum value, a Color into a Color32…).
fn lua_literal(kind: &str, ty: &str, value: &Value) -> String {
    let numbers = |n: usize, whole: bool| {
        let mut list: Vec<f64> = value
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
            .unwrap_or_default();
        list.resize(n, 0.0);
        list.iter()
            .map(|x| {
                if whole {
                    format!("{}", x.round() as i64)
                } else {
                    lua_number(*x)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    match kind {
        "bool" => value.as_bool().unwrap_or(false).to_string(),
        "int" => format!("{}", value.as_f64().unwrap_or(0.0).round() as i64),
        "float" => lua_number(value.as_f64().unwrap_or(0.0)),
        "string" | "enum" => lua_string(value.as_str().unwrap_or_default()),
        "vector2" => format!("vec2({})", numbers(2, false)),
        "vector3" => format!("vec3({})", numbers(3, false)),
        "vector4" => format!("vec4({})", numbers(4, false)),
        "vector2i" => format!("vec2({})", numbers(2, true)),
        "vector3i" => format!("vec3({})", numbers(3, true)),
        "rect" => format!("rect({})", numbers(4, false)),
        "rotation" => format!("rotation({})", numbers(3, false)),
        "color" => format!("color({})", numbers(4, false)),
        "asset" => match value.get("name").and_then(Value::as_str).or(value.as_str()) {
            Some(name) => format!("asset({}, {})", lua_string(ty), lua_string(name)),
            None => "nil".to_owned(),
        },
        _ => "nil".to_owned(),
    }
}

/// At float precision, like the C# (Unity's values are floats): 327.70115375959796 → 327.70114.
fn lua_number(x: f64) -> String {
    if x.is_nan() {
        "0/0".to_owned()
    } else if x.is_infinite() {
        if x > 0.0 { "math.huge" } else { "-math.huge" }.to_owned()
    } else {
        let value = x.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32;
        let text = value.to_string();
        if text == "-0" { "0".to_owned() } else { text }
    }
}

fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\{:03}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// --- The Python ---

const PYTHON_HEADER: &str =
    "# Written by the live editor in Toto's Mod Loader, from LiveEdits/edits.json.
# Make changes in the live editor: it replaces this file when you record more.
# Your own code goes in main.py; the game runs this file after it.
";

/// The changes as Python for the runtime (python/README.md has its functions).
pub fn generate_python(edits: &[Edit]) -> String {
    let mut out = PYTHON_HEADER.to_owned();
    for block in blocks(edits.iter().filter(|e| !e.keeps())) {
        write_python_block(&mut out, &block, "when");
    }
    let kept: Vec<&Edit> = edits.iter().filter(|e| e.keeps()).collect();
    if !kept.is_empty() {
        out.push_str("\n\n# Set again every frame, because the game keeps changing them back.\n");
        for block in blocks(kept.into_iter()) {
            write_python_block(&mut out, &block, "every");
        }
    }
    let scripts = attached(edits);
    if !scripts.is_empty() {
        out.push_str("\n\nfrom UnityEngine import Time as _Time\n");
    }
    for (n, (target, script, name)) in scripts.into_iter().enumerate() {
        let (scene, path) = (python_string(&target.scene), python_string(&target.path));
        let n = n + 1;
        let _ = write!(
            out,
            "

# Script attached to {} ({}): {script}
from scripts import {name} as _script_{n}


@when({scene}, {path})
def _script_{n}_ready(node):
    if hasattr(_script_{n}, \"ready\"):
        _script_{n}.ready(node)


@every({scene}, {path})
def _script_{n}_process(node):
    if hasattr(_script_{n}, \"process\"):
        _script_{n}.process(node, _Time.deltaTime)
",
            target.label().replace("\\/", "/"),
            target.scene,
        );
    }
    out
}

fn write_python_block(out: &mut String, block: &Block, helper: &str) {
    out.push_str("\n\n");
    if let [
        Edit::Create {
            parent,
            element,
            name,
            ..
        },
    ] = block.edits.as_slice()
    {
        let _ = writeln!(out, "# New {element}: {name}");
        match parent {
            Some(parent) => {
                let _ = writeln!(
                    out,
                    "@when({}, {})\ndef _(parent):\n    make({}, parent, {})",
                    python_string(&parent.scene),
                    python_string(&parent.path),
                    python_string(element),
                    python_string(name)
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "make({}, None, {})",
                    python_string(element),
                    python_string(name)
                );
            }
        }
        return;
    }
    let _ = writeln!(
        out,
        "# {} ({})",
        block.target.label().replace("\\/", "/"),
        block.target.scene
    );
    let _ = writeln!(
        out,
        "@{helper}({}, {})\ndef _(go):",
        python_string(&block.target.scene),
        python_string(&block.target.path)
    );
    for edit in &block.edits {
        let _ = writeln!(out, "    {}", python_statement(edit));
    }
}

fn python_component(component: &str, index: u32) -> String {
    if index == 0 {
        format!("component(go, {})", python_string(component))
    } else {
        format!("component(go, {}, {index})", python_string(component))
    }
}

fn python_statement(edit: &Edit) -> String {
    match edit {
        Edit::Active { active, .. } => {
            format!("go.SetActive({})", if *active { "True" } else { "False" })
        }
        Edit::Enable {
            component,
            index,
            enabled,
            ..
        } => format!(
            "private({}).enabled = {}",
            python_component(component, *index),
            if *enabled { "True" } else { "False" }
        ),
        Edit::Set {
            component,
            index,
            member,
            value_kind,
            value_type,
            value,
            ..
        } => {
            let target = format!("private({}).{member}", python_component(component, *index));
            let v = python_literal(value_kind, value_type, value);
            if value_kind == "asset" && !value.is_null() {
                // Keep the current one if the game hasn't loaded the asset yet.
                format!("{target} = {v} or {target}")
            } else {
                format!("{target} = {v}")
            }
        }
        Edit::Create { .. } | Edit::Attach { .. } => String::new(),
    }
}

/// A Python expression for a value from the inspector; private() turns it into the
/// member's type (a string into an enum value, a Color into a Color32…).
fn python_literal(kind: &str, ty: &str, value: &Value) -> String {
    let numbers = |n: usize, whole: bool| {
        let mut list: Vec<f64> = value
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
            .unwrap_or_default();
        list.resize(n, 0.0);
        list.iter()
            .map(|x| {
                if whole {
                    format!("{}", x.round() as i64)
                } else {
                    python_number(*x)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    match kind {
        "bool" => if value.as_bool().unwrap_or(false) {
            "True"
        } else {
            "False"
        }
        .to_owned(),
        "int" => format!("{}", value.as_f64().unwrap_or(0.0).round() as i64),
        "float" => python_number(value.as_f64().unwrap_or(0.0)),
        "string" | "enum" => python_string(value.as_str().unwrap_or_default()),
        "vector2" => format!("vec2({})", numbers(2, false)),
        "vector3" => format!("vec3({})", numbers(3, false)),
        "vector4" => format!("vec4({})", numbers(4, false)),
        "vector2i" => format!(
            "find_class(\"UnityEngine.Vector2Int\")({})",
            numbers(2, true)
        ),
        "vector3i" => format!(
            "find_class(\"UnityEngine.Vector3Int\")({})",
            numbers(3, true)
        ),
        "rect" => format!("rect({})", numbers(4, false)),
        "rotation" => format!("rotation({})", numbers(3, false)),
        "color" => format!("color({})", numbers(4, false)),
        "asset" => match value.get("name").and_then(Value::as_str).or(value.as_str()) {
            Some(name) => format!("asset({}, {})", python_string(ty), python_string(name)),
            None => "None".to_owned(),
        },
        _ => "None".to_owned(),
    }
}

/// At float precision, like the C# (Unity's values are floats).
fn python_number(x: f64) -> String {
    if x.is_nan() {
        "float(\"nan\")".to_owned()
    } else if x.is_infinite() {
        if x > 0.0 {
            "float(\"inf\")"
        } else {
            "float(\"-inf\")"
        }
        .to_owned()
    } else {
        let value = x.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32;
        let text = value.to_string();
        if text == "-0" { "0".to_owned() } else { text }
    }
}

fn python_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// --- The Rust ---

const RUST_HEADER: &str =
    "// Written by the live editor in Toto's Mod Loader, from LiveEdits/edits.json.
// Make changes in the live editor: it replaces this file when you record more.
// Your own code goes in src/lib.rs; toto::entry! runs this after main.
#[allow(unused_imports)]
use toto::*;

pub fn apply() {";

/// The changes as Rust for the toto crate (rust/README.md has its functions). With no
/// changes, an `apply` that does nothing: every Rust mod has this file.
pub fn generate_rust(edits: &[Edit]) -> String {
    let mut out = RUST_HEADER.to_owned();
    let mut first = true;
    for block in blocks(edits.iter().filter(|e| !e.keeps())) {
        write_rust_block(&mut out, &block, "when_in", &mut first);
    }
    let kept: Vec<&Edit> = edits.iter().filter(|e| e.keeps()).collect();
    if !kept.is_empty() {
        out.push_str(
            "\n\n    // Set again every frame, because the game keeps changing them back.",
        );
        first = true;
        for block in blocks(kept.into_iter()) {
            write_rust_block(&mut out, &block, "every_in", &mut first);
        }
    }
    for (target, script, name) in attached(edits) {
        let (scene, path) = (rust_string(&target.scene), rust_string(&target.path));
        let _ = write!(
            out,
            "{}
    // Script attached to {} ({}): {script}
    when_in({scene}, {path}, |node| crate::scripts::{name}::ready(node));
    every_in({scene}, {path}, |node| crate::scripts::{name}::process(node, delta_time()));",
            if first { "" } else { "\n" },
            target.label().replace("\\/", "/"),
            target.scene,
        );
        first = false;
    }
    out.push_str(if edits.is_empty() { "}\n" } else { "\n}\n" });
    out
}

fn write_rust_block(out: &mut String, block: &Block, helper: &str, first: &mut bool) {
    out.push_str(if *first { "\n" } else { "\n\n" });
    *first = false;
    if let [
        Edit::Create {
            parent,
            element,
            name,
            ..
        },
    ] = block.edits.as_slice()
    {
        let _ = writeln!(out, "    // New {element}: {name}");
        match parent {
            Some(parent) => {
                let _ = write!(
                    out,
                    "    when_in({}, {}, |parent| {{\n        make({}, Some(&parent), {});\n    }});",
                    rust_string(&parent.scene),
                    rust_string(&parent.path),
                    rust_string(element),
                    rust_string(name)
                );
            }
            None => {
                let _ = write!(
                    out,
                    "    make({}, None, {});",
                    rust_string(element),
                    rust_string(name)
                );
            }
        }
        return;
    }
    let _ = writeln!(
        out,
        "    // {} ({})",
        block.target.label().replace("\\/", "/"),
        block.target.scene
    );
    let _ = writeln!(
        out,
        "    {helper}({}, {}, |go| {{",
        rust_string(&block.target.scene),
        rust_string(&block.target.path)
    );
    for edit in &block.edits {
        out.push_str(&rust_statement(edit));
    }
    out.push_str("    });");
}

fn rust_component(component: &str, index: u32) -> String {
    if index == 0 {
        format!("go.component({})", rust_string(component))
    } else {
        format!("go.component_at({}, {index})", rust_string(component))
    }
}

fn rust_statement(edit: &Edit) -> String {
    match edit {
        Edit::Active { active, .. } => format!("        go.set_active({active});\n"),
        Edit::Enable {
            component,
            index,
            enabled,
            ..
        } => format!(
            "        if let Some(c) = {} {{\n            c.set(\"enabled\", {enabled});\n        }}\n",
            rust_component(component, *index)
        ),
        Edit::Set {
            component,
            index,
            member,
            value_kind,
            value_type,
            value,
            ..
        } => {
            let get = rust_component(component, *index);
            let member = rust_string(member);
            if value_kind == "asset"
                && let Some(name) = value.get("name").and_then(Value::as_str).or(value.as_str())
            {
                // Keep the current one if the game hasn't loaded the asset yet.
                return format!(
                    "        if let (Some(c), Some(asset)) = ({get}, asset({}, {})) {{\n            c.set({member}, asset);\n        }}\n",
                    rust_string(value_type),
                    rust_string(name)
                );
            }
            format!(
                "        if let Some(c) = {get} {{\n            c.set({member}, {});\n        }}\n",
                rust_literal(value_kind, value)
            )
        }
        Edit::Create { .. } | Edit::Attach { .. } => String::new(),
    }
}

/// A Rust expression for a value from the inspector; the runtime turns it into the
/// member's type (text into an enum value, a Color into a Color32…).
fn rust_literal(kind: &str, value: &Value) -> String {
    let numbers = |n: usize, whole: bool| {
        let mut list: Vec<f64> = value
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
            .unwrap_or_default();
        list.resize(n, 0.0);
        list.iter()
            .map(|x| {
                if whole {
                    format!("{}", x.round() as i64)
                } else {
                    rust_number(*x)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    match kind {
        "bool" => value.as_bool().unwrap_or(false).to_string(),
        "int" => format!("{}", value.as_f64().unwrap_or(0.0).round() as i64),
        "float" => rust_number(value.as_f64().unwrap_or(0.0)),
        "string" | "enum" => rust_string(value.as_str().unwrap_or_default()),
        "vector2" => format!("vec2({})", numbers(2, false)),
        "vector3" => format!("vec3({})", numbers(3, false)),
        "vector4" => format!("vec4({})", numbers(4, false)),
        "vector2i" => format!(
            "class(\"UnityEngine.Vector2Int\").new(({}))",
            numbers(2, true)
        ),
        "vector3i" => format!(
            "class(\"UnityEngine.Vector3Int\").new(({}))",
            numbers(3, true)
        ),
        "rect" => format!("rect({})", numbers(4, false)),
        "rotation" => format!("rotation({})", numbers(3, false)),
        "color" => format!("color({})", numbers(4, false)),
        _ => "Value::Null".to_owned(),
    }
}

/// An f32 literal (Unity's values are floats), always with a decimal point.
fn rust_number(x: f64) -> String {
    if x.is_nan() {
        "f32::NAN".to_owned()
    } else if x.is_infinite() {
        if x > 0.0 {
            "f32::INFINITY"
        } else {
            "f32::NEG_INFINITY"
        }
        .to_owned()
    } else {
        let value = x.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32;
        let text = format!("{value:?}");
        if text == "-0.0" {
            "0.0".to_owned()
        } else {
            text
        }
    }
}

fn rust_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The mod's details for the generated plugin, read from its project.
pub fn mod_info(
    project: &Path,
    id: &str,
    name: &str,
    version: &str,
    team: &str,
    script: Option<Language>,
) -> ModInfo {
    let plugin = fs::read_to_string(project.join(format!("{id}Plugin.cs"))).unwrap_or_default();
    let guid = plugin
        .split("id:")
        .nth(1)
        .and_then(|rest| rest.split('"').nth(1))
        .filter(|g| !g.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}.{}", team.to_lowercase(), id.to_lowercase()));
    ModInfo {
        namespace: id.to_owned(),
        name: name.to_owned(),
        version: version.to_owned(),
        guid,
        script,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(path: &str) -> Target {
        Target {
            scene: "DontDestroyOnLoad".to_owned(),
            path: path.to_owned(),
        }
    }

    fn set(path: &str, member: &str, value: Value, before: Value) -> Edit {
        Edit::Set {
            target: target(path),
            component: "UnityEngine.RectTransform".to_owned(),
            index: 0,
            component_public: true,
            member: member.to_owned(),
            member_public: true,
            value_kind: "vector2".to_owned(),
            value_type: "UnityEngine.Vector2".to_owned(),
            value_type_public: true,
            value,
            before,
            keep: false,
        }
    }

    fn info() -> ModInfo {
        ModInfo {
            namespace: "MyMod".to_owned(),
            name: "MyMod".to_owned(),
            version: "1.0.0".to_owned(),
            guid: "io.github.me.mymod".to_owned(),
            script: None,
        }
    }

    #[test]
    fn later_changes_replace_earlier_ones_and_undo_removes() {
        let mut edits = Vec::new();
        add(
            &mut edits,
            set(
                "Hud/Health",
                "anchoredPosition",
                json!([10, 0]),
                json!([0, 0]),
            ),
        );
        add(
            &mut edits,
            set(
                "Hud/Health",
                "anchoredPosition",
                json!([20, 5]),
                json!([10, 0]),
            ),
        );
        assert_eq!(edits.len(), 1);
        let Edit::Set { value, before, .. } = &edits[0] else {
            panic!()
        };
        assert_eq!(value, &json!([20, 5]));
        assert_eq!(before, &json!([0, 0]), "keeps the original value");
        // Back to the original: nothing left to do.
        add(
            &mut edits,
            set(
                "Hud/Health",
                "anchoredPosition",
                json!([0, 0]),
                json!([20, 5]),
            ),
        );
        assert!(edits.is_empty());
    }

    #[test]
    fn writes_readable_code() {
        let edits = vec![
            set(
                "Hud Canvas/Health",
                "anchoredPosition",
                json!([120, -40.5]),
                json!([0, 0]),
            ),
            Edit::Active {
                target: target("Hud Canvas/Health"),
                active: false,
                before: true,
            },
            Edit::Create {
                parent: None,
                element: "canvas".to_owned(),
                name: "My \"canvas\"".to_owned(),
                made: target("My canvas"),
            },
            Edit::Create {
                parent: Some(target("My canvas")),
                element: "text".to_owned(),
                name: "Counter".to_owned(),
                made: target("My canvas/Counter"),
            },
            Edit::Set {
                target: target("My canvas/Counter"),
                component: "TMPro.TextMeshProUGUI".to_owned(),
                index: 0,
                component_public: true,
                member: "alignment".to_owned(),
                member_public: true,
                value_kind: "enum".to_owned(),
                value_type: "TMPro.TextAlignmentOptions".to_owned(),
                value_type_public: true,
                value: json!("Left"),
                before: json!("Center"),
                keep: true,
            },
            Edit::Set {
                target: target("Hero"),
                component: "HeroController".to_owned(),
                index: 0,
                component_public: true,
                member: "secretSpeed".to_owned(),
                member_public: false,
                value_kind: "float".to_owned(),
                value_type: "System.Single".to_owned(),
                value_type_public: true,
                value: json!(2.5),
                before: json!(1),
                keep: false,
            },
        ];
        let code = generate(&edits, &info());
        assert!(code.contains("namespace MyMod.LiveEdits;"));
        assert!(code.contains(
            "[BepInPlugin(\"io.github.me.mymod.liveedits\", \"MyMod (live edits)\", \"1.0.0\")]"
        ));
        assert!(code.contains(
            "        When(\"DontDestroyOnLoad\", \"Hud Canvas/Health\", go =>\n        {\n            go.GetComponent<UnityEngine.RectTransform>().anchoredPosition = new Vector2(120f, -40.5f);\n            go.SetActive(false);\n        });"
        ));
        assert!(code.contains("Once(() => Make(\"canvas\", null, \"My \\\"canvas\\\"\"));"));
        assert!(code.contains(
            "When(\"DontDestroyOnLoad\", \"My canvas\", parent => Make(\"text\", parent, \"Counter\"));"
        ));
        assert!(code.contains("Every(\"DontDestroyOnLoad\", \"My canvas/Counter\", go =>"));
        assert!(code.contains(
            "go.GetComponent<TMPro.TextMeshProUGUI>().alignment = TMPro.TextAlignmentOptions.Left;"
        ));
        assert!(
            code.contains("SetMember(go.GetComponent<HeroController>(), \"secretSpeed\", 2.5f);")
        );
    }

    #[test]
    fn floats_are_written_at_float_precision() {
        assert_eq!(float(327.70115375959796), "327.70114f");
        assert_eq!(float(-130.0), "-130f");
        assert_eq!(float(-0.0), "0f");
        assert_eq!(float(0.1), "0.1f");
        assert_eq!(float(f64::NAN), "float.NaN");
        assert_eq!(float(1e40), "340282350000000000000000000000000000000f");
    }

    #[test]
    fn follows_renames_and_deletes() {
        let dir = std::env::temp_dir().join(format!("live-edits-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let info = info();
        record(
            &dir,
            &info,
            Edit::Create {
                parent: Some(target("Canvas")),
                element: "panel".to_owned(),
                name: "Box".to_owned(),
                made: target("Canvas/Box"),
            },
        )
        .unwrap();
        record(
            &dir,
            &info,
            set("Canvas/Box", "sizeDelta", json!([1, 2]), json!([5, 5])),
        )
        .unwrap();
        let view = renamed(&dir, &info, &target("Canvas/Box"), "Canvas/Card", "Card").unwrap();
        let edits = load(&dir);
        assert!(
            matches!(&edits[0], Edit::Create { name, made, .. } if name == "Card" && made.path == "Canvas/Card")
        );
        assert_eq!(edits[1].target().path, "Canvas/Card");
        // The mod's code follows every change.
        assert_eq!(view.code.as_deref(), Some("LiveEdits/LiveEdits.cs"));
        let code = fs::read_to_string(dir.join("LiveEdits/LiveEdits.cs")).unwrap();
        assert!(code.contains("When(\"DontDestroyOnLoad\", \"Canvas/Card\", go =>"));
        let view = forget_object(&dir, &info, &target("Canvas/Card")).unwrap();
        assert!(load(&dir).is_empty());
        // No changes left: no code either.
        assert_eq!(view.code, None);
        assert!(!dir.join("LiveEdits/LiveEdits.cs").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_the_last_name_in_a_path() {
        assert_eq!(last_segment("A/B\\/C#2"), "B\\/C#2");
        assert_eq!(last_segment("Root"), "Root");
    }

    #[test]
    fn writes_valid_python_for_python_mods() {
        let edits = vec![
            set(
                "Hud/Health",
                "anchoredPosition",
                json!([10.5, -2]),
                json!([0, 0]),
            ),
            Edit::Active {
                target: target("Hud/Health"),
                active: false,
                before: true,
            },
            Edit::Create {
                parent: Some(target("Hud")),
                element: "text".to_owned(),
                name: "Label".to_owned(),
                made: target("Hud/Label"),
            },
            Edit::Create {
                parent: None,
                element: "canvas".to_owned(),
                name: "My canvas".to_owned(),
                made: target("My canvas"),
            },
            Edit::Set {
                target: target("Menu/Title"),
                component: "UnityEngine.UI.Text".to_owned(),
                index: 1,
                component_public: true,
                member: "text".to_owned(),
                member_public: true,
                value_kind: "string".to_owned(),
                value_type: "System.String".to_owned(),
                value_type_public: true,
                value: json!("Say \"hi\"\nnow"),
                before: json!(""),
                keep: true,
            },
        ];
        let python = generate_python(&edits);
        assert!(crate::python::check(&python).is_empty(), "{python}");
        assert!(python.contains(
            "@when(\"DontDestroyOnLoad\", \"Hud/Health\")\ndef _(go):\n    private(component(go, \"UnityEngine.RectTransform\")).anchoredPosition = vec2(10.5, -2)\n    go.SetActive(False)\n"
        ), "{python}");
        assert!(
            python.contains("    make(\"text\", parent, \"Label\")"),
            "{python}"
        );
        assert!(
            python.contains("make(\"canvas\", None, \"My canvas\")"),
            "{python}"
        );
        // Kept changes come last, every frame; the second Text is index 1.
        assert!(python.contains(
            "@every(\"DontDestroyOnLoad\", \"Menu/Title\")\ndef _(go):\n    private(component(go, \"UnityEngine.UI.Text\", 1)).text = \"Say \\\"hi\\\"\\nnow\""
        ), "{python}");
    }

    #[test]
    fn writes_rust_for_rust_mods() {
        let edits = vec![
            set(
                "Hud/Health",
                "anchoredPosition",
                json!([10.5, -2]),
                json!([0, 0]),
            ),
            Edit::Active {
                target: target("Hud/Health"),
                active: false,
                before: true,
            },
            Edit::Create {
                parent: Some(target("Hud")),
                element: "text".to_owned(),
                name: "Label".to_owned(),
                made: target("Hud/Label"),
            },
            Edit::Create {
                parent: None,
                element: "canvas".to_owned(),
                name: "My canvas".to_owned(),
                made: target("My canvas"),
            },
            Edit::Set {
                target: target("Menu/Title"),
                component: "UnityEngine.UI.Text".to_owned(),
                index: 1,
                component_public: true,
                member: "text".to_owned(),
                member_public: true,
                value_kind: "string".to_owned(),
                value_type: "System.String".to_owned(),
                value_type_public: true,
                value: json!("Say \"hi\"\nnow"),
                before: json!(""),
                keep: true,
            },
        ];
        let rust = generate_rust(&edits);
        if let Ok(path) = std::env::var("LIVE_EDITS_RUST_OUT") {
            std::fs::write(path, &rust).unwrap();
        }
        assert!(rust.contains(
            "    when_in(\"DontDestroyOnLoad\", \"Hud/Health\", |go| {\n        if let Some(c) = go.component(\"UnityEngine.RectTransform\") {\n            c.set(\"anchoredPosition\", vec2(10.5, -2.0));\n        }\n        go.set_active(false);\n    });"
        ), "{rust}");
        assert!(
            rust.contains("        make(\"text\", Some(&parent), \"Label\");"),
            "{rust}"
        );
        assert!(
            rust.contains("    make(\"canvas\", None, \"My canvas\");"),
            "{rust}"
        );
        // Kept changes come last, every frame; the second Text is index 1.
        assert!(rust.contains(
            "    every_in(\"DontDestroyOnLoad\", \"Menu/Title\", |go| {\n        if let Some(c) = go.component_at(\"UnityEngine.UI.Text\", 1) {\n            c.set(\"text\", \"Say \\\"hi\\\"\\nnow\");"
        ), "{rust}");
        assert!(rust.trim_end().ends_with('}'), "{rust}");
        // No changes: an apply that does nothing (every Rust mod has the file).
        assert!(generate_rust(&[]).contains("pub fn apply() {}\n"));
    }

    #[test]
    fn writes_valid_lua_for_lua_mods() {
        let text = Edit::Set {
            target: target("Menu/Title"),
            component: "UnityEngine.UI.Text".to_owned(),
            index: 1,
            component_public: true,
            member: "text".to_owned(),
            member_public: true,
            value_kind: "string".to_owned(),
            value_type: "System.String".to_owned(),
            value_type_public: true,
            value: json!("Say \"hi\"\nnow"),
            before: json!(""),
            keep: true,
        };
        let edits = vec![
            set(
                "Hud/Health",
                "anchoredPosition",
                json!([10.5, -2]),
                json!([0, 0]),
            ),
            Edit::Active {
                target: target("Hud/Health"),
                active: false,
                before: true,
            },
            Edit::Create {
                parent: Some(target("Hud")),
                element: "text".to_owned(),
                name: "Label".to_owned(),
                made: target("Hud/Label"),
            },
            Edit::Create {
                parent: None,
                element: "canvas".to_owned(),
                name: "My canvas".to_owned(),
                made: target("My canvas"),
            },
            text,
        ];
        let lua = generate_lua(&edits);
        assert!(crate::lua::check(&lua).is_empty(), "{lua}");
        assert!(lua.contains(
            "when(\"DontDestroyOnLoad\", \"Hud/Health\", function(go)\n    set(component(go, \"UnityEngine.RectTransform\"), \"anchoredPosition\", vec2(10.5, -2))\n    go:SetActive(false)\nend)"
        ), "{lua}");
        assert!(
            lua.contains("    make(\"text\", parent, \"Label\")"),
            "{lua}"
        );
        assert!(
            lua.contains("make(\"canvas\", nil, \"My canvas\")"),
            "{lua}"
        );
        // Kept changes come last, every frame; the second Text is component number 2.
        assert!(lua.contains(
            "every(\"DontDestroyOnLoad\", \"Menu/Title\", function(go)\n    set(component(go, \"UnityEngine.UI.Text\", 2), \"text\", \"Say \\\"hi\\\"\\nnow\")"
        ), "{lua}");
    }

    #[test]
    fn names_scripts_after_their_objects() {
        let w = words("Hornet Needle (1)");
        assert_eq!(snake(&w), "hornet_needle_1");
        assert_eq!(pascal(&w), "HornetNeedle1");
        assert_eq!(snake(&words("msk_generic_soft")), "msk_generic_soft");
        assert_eq!(snake(&words("HeroLight")), "hero_light");
        assert_eq!(snake(&words("3 Bells")), "node_3_bells");
        assert_eq!(pascal(&words("(())")), "Node");
    }

    #[test]
    fn attaches_scripts_in_every_language() {
        let bell = Target {
            scene: "Bellway_01".to_owned(),
            path: "Hornet_Core_bell_ball/Bell".to_owned(),
        };
        for language in [
            None,
            Some(Language::Lua),
            Some(Language::Python),
            Some(Language::Rust),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "attach-test-{:?}-{}",
                language,
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(dir.join("src/lib.rs"), "//! My mod.\n\nuse toto::*;\n").unwrap();
            let info = ModInfo {
                script: language,
                ..info()
            };
            let first = attach(&dir, &info, bell.clone(), "Bell").unwrap();
            // A second script on another object of the same name gets its own file.
            let second = attach(&dir, &info, target("Other/Bell"), "Bell").unwrap();
            assert_ne!(first.path, second.path);
            assert!(dir.join(&first.path).is_file());
            assert_eq!(second.view.edits.len(), 2);
            let code = |file: &str| fs::read_to_string(dir.join(FOLDER).join(file)).unwrap();
            match language {
                None => {
                    assert_eq!(first.path, "Scripts/BellScript.cs");
                    assert_eq!(second.path, "Scripts/BellScript2.cs");
                    let script = fs::read_to_string(dir.join(&first.path)).unwrap();
                    assert!(script.contains("namespace MyMod.Scripts;"));
                    assert!(script.contains("public sealed class BellScript : MonoBehaviour"));
                    let cs = code(CODE_FILE);
                    assert!(
                        cs.contains("When(\"Bellway_01\", \"Hornet_Core_bell_ball/Bell\", go => Attach<global::MyMod.Scripts.BellScript>(go));"),
                        "{cs}"
                    );
                    assert!(cs.contains("private static void Attach<T>(GameObject go)"));
                }
                Some(Language::Lua) => {
                    assert_eq!(first.path, "scripts/bell.lua");
                    assert_eq!(second.path, "scripts/bell_2.lua");
                    let lua = code(LUA_FILE);
                    assert!(
                        lua.contains("local script = require(\"scripts/bell\")"),
                        "{lua}"
                    );
                    assert!(lua.contains(
                        "when(\"Bellway_01\", \"Hornet_Core_bell_ball/Bell\", function(node)"
                    ));
                    assert!(lua.contains("script.process(node, class(\"Time\").deltaTime)"));
                }
                Some(Language::Python) => {
                    assert_eq!(first.path, "scripts/bell.py");
                    assert!(dir.join("scripts/__init__.py").is_file());
                    let py = code(PYTHON_FILE);
                    assert!(py.contains("from scripts import bell as _script_1"), "{py}");
                    assert!(py.contains("@every(\"Bellway_01\", \"Hornet_Core_bell_ball/Bell\")"));
                    assert!(py.contains("_script_1.process(node, _Time.deltaTime)"));
                }
                Some(Language::Rust) => {
                    assert_eq!(first.path, "src/scripts/bell.rs");
                    let list = fs::read_to_string(dir.join("src/scripts/mod.rs")).unwrap();
                    assert!(list.contains("pub mod bell;") && list.contains("pub mod bell_2;"));
                    let lib = fs::read_to_string(dir.join("src/lib.rs")).unwrap();
                    assert_eq!(lib, "//! My mod.\n\nmod scripts;\n\nuse toto::*;\n");
                    let rs = code(RUST_FILE);
                    assert!(
                        rs.contains("when_in(\"Bellway_01\", \"Hornet_Core_bell_ball/Bell\", |node| crate::scripts::bell::ready(node));"),
                        "{rs}"
                    );
                    assert!(rs.contains("crate::scripts::bell::process(node, delta_time())"));
                    assert!(rs.trim_end().ends_with('}'));
                }
            }
            // Detaching (forgetting the change) keeps the file.
            let view = forget(&dir, &info, 0).unwrap();
            assert_eq!(view.edits.len(), 1);
            assert!(dir.join(&first.path).is_file());
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}
