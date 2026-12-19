//! Mods written in Python: a folder with `main.py`, run by the Python runtime plugin
//! (`python/` in this repository; Thunderstore package [`RUNTIME`]), which is IronPython
//! 3.4. What script mods have in common (packing, testing, the game's classes) is in
//! scripts.rs; this is Python's own: starting a mod, checking scripts (and what IronPython
//! doesn't have), and suggestions.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use rustpython_ast::{
    Arguments, Constant, ExprAwait, ExprConstant, ExprNamedExpr, Ranged, StmtAsyncFor,
    StmtAsyncFunctionDef, StmtAsyncWith, StmtImport, StmtImportFrom, StmtMatch, Visitor,
};
use rustpython_parser::{Mode, ParseErrorType, ast::Mod};

use crate::scripts::{
    self, ApiFunction, Suggestion, Symbols, SyntaxError, classes, field, first_string, hookable,
    members, open_call, split_at,
};

/// The runtime on Thunderstore, which Python mods list as a dependency.
pub const RUNTIME: &str = "Totoriel-PythonRuntime";
pub const RUNTIME_VERSION: &str = "1.0.0";
/// The runtime's plugin folder, zipped: the runtime, IronPython and its standard library.
const RUNTIME_ZIP: &[u8] = include_bytes!("../resources/python/runtime.zip");
/// The icon new Python mods start with (the publish checks ask for a real one).
pub const PLACEHOLDER_ICON: &[u8] = include_bytes!("../resources/python/mod-icon.png");

/// The file the runtime runs first.
pub const ENTRY: &str = "main.py";

/// Where the runtime lists the game's classes, in a profile's BepInEx folder (shared/Symbols.cs).
pub const SYMBOLS_FILE: &str = "cache/python-symbols.json";

// --- New projects ---

/// Writes a new Python project into `dir` (which must not exist yet).
pub fn create(dir: &Path, name: &str, author: &str, description: &str) -> Result<(), String> {
    let description = scripts::description_or_default(name, description);
    let readme = format!("# {}\n\n{description}\n", name.replace('_', " "));
    let toml = scripts::manifest_toml(
        name,
        author,
        &description,
        "Python",
        (RUNTIME, RUNTIME_VERSION),
    );
    scripts::write_new(
        dir,
        &[
            (ENTRY, starter(name).as_bytes()),
            ("README.md", readme.as_bytes()),
            ("thunderstore/thunderstore.toml", toml.as_bytes()),
            ("thunderstore/icon.png", PLACEHOLDER_ICON),
            (".gitignore", b"thunderstore/dist/\n__pycache__/\n"),
        ],
    )
}

fn starter(name: &str) -> String {
    let title = name.replace('_', " ");
    format!(
        r#"# {title}: a Hollow Knight: Silksong mod, in Python.
#
# The game runs this file when it starts. While the game runs
# (▶ Test in game), each change you save starts the mod again.
# log() writes to the Game log below. Start typing for suggestions;
# everything mods can do is in the Python runtime's guide:
# https://github.com/totoriel/TotosModLoader/blob/main/python/README.md

log("{title} is running!")


# Each time a scene (a room, a menu) finishes loading.
@on_scene
def scene_loaded(name):
    log("Now in " + name)


# Press F5 in the game.
@on_key("F5")
def f5_pressed():
    log("F5 pressed!")
"#
    )
}

// --- Checking scripts ---

/// The mistakes in a Python script: syntax errors (Python 3), and what IronPython 3.4,
/// the game's Python, doesn't have.
pub fn check(code: &str) -> Vec<SyntaxError> {
    match rustpython_parser::parse(code, Mode::Module, "main.py") {
        Err(e) => vec![at(code, e.offset.to_usize(), message(&e.error))],
        Ok(Mod::Module(module)) => {
            let mut finder = Unsupported {
                code,
                found: Vec::new(),
            };
            for statement in module.body {
                finder.visit_stmt(statement);
            }
            finder.found
        }
        Ok(_) => Vec::new(),
    }
}

/// A mistake at a byte offset, as a line and column (both from 1).
fn at(code: &str, offset: usize, message: String) -> SyntaxError {
    let offset = offset.min(code.len());
    let before = &code[..code.floor_char_boundary(offset)];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    SyntaxError {
        line: u32::try_from(before.matches('\n').count() + 1).unwrap_or(u32::MAX),
        col: u32::try_from(before[line_start..].chars().count() + 1).unwrap_or(1),
        message,
    }
}

/// The parser's messages, a little friendlier.
fn message(error: &ParseErrorType) -> String {
    let text = match error {
        ParseErrorType::Eof => {
            "The file ends too early: is a bracket, string or block left open?".to_owned()
        }
        other => other
            .to_string()
            .replace(". Got unexpected token ", ": unexpected ")
            .replace("Got extraneous token: ", "Unexpected "),
    };
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Syntax error".to_owned(),
    }
}

/// Modules mods can't import: newer than IronPython 3.4, or left out of the runtime.
const MISSING_MODULES: &[(&str, &str)] = &[
    (
        "dataclasses",
        "IronPython 3.4 has no dataclasses: write the class with an __init__.",
    ),
    ("contextvars", "IronPython 3.4 has no contextvars."),
    ("graphlib", "IronPython 3.4 has no graphlib."),
    ("zoneinfo", "IronPython 3.4 has no zoneinfo."),
    ("tomllib", "IronPython 3.4 has no tomllib."),
    ("tkinter", "Mods can't open windows with tkinter."),
    ("turtle", "Mods can't open windows with turtle."),
    ("idlelib", "IDLE isn't part of the game's Python."),
    ("unittest", "unittest isn't part of the game's Python."),
    ("doctest", "doctest isn't part of the game's Python."),
    ("pydoc", "pydoc isn't part of the game's Python."),
    ("distutils", "distutils isn't part of the game's Python."),
    ("ensurepip", "Mods can't install packages."),
    ("venv", "Mods can't make virtual environments."),
    ("lib2to3", "lib2to3 isn't part of the game's Python."),
];

/// Finds what IronPython 3.4 doesn't have, though newer Pythons do.
struct Unsupported<'a> {
    code: &'a str,
    found: Vec<SyntaxError>,
}

impl Unsupported<'_> {
    fn flag(&mut self, offset: usize, message: &str) {
        self.found.push(at(self.code, offset, message.to_owned()));
    }

    fn module(&mut self, offset: usize, name: &str) {
        let top = name.split('.').next().unwrap_or(name);
        if let Some((_, why)) = MISSING_MODULES.iter().find(|(m, _)| *m == top) {
            self.flag(offset, why);
        }
    }
}

const NO_ASYNC: &str = "IronPython 3.4 has no async and await: for things that take time, use @start and yield wait(…).";

impl Visitor for Unsupported<'_> {
    fn visit_expr_named_expr(&mut self, node: ExprNamedExpr) {
        self.flag(
            node.start().to_usize(),
            "IronPython 3.4 has no := : assign on a line of its own, then use the name.",
        );
        self.generic_visit_expr_named_expr(node);
    }

    fn visit_stmt_match(&mut self, node: StmtMatch) {
        self.flag(
            node.start().to_usize(),
            "IronPython 3.4 has no match … case: use if … elif … else.",
        );
        self.generic_visit_stmt_match(node);
    }

    fn visit_stmt_async_function_def(&mut self, node: StmtAsyncFunctionDef) {
        self.flag(node.start().to_usize(), NO_ASYNC);
        self.generic_visit_stmt_async_function_def(node);
    }

    fn visit_stmt_async_for(&mut self, node: StmtAsyncFor) {
        self.flag(node.start().to_usize(), NO_ASYNC);
        self.generic_visit_stmt_async_for(node);
    }

    fn visit_stmt_async_with(&mut self, node: StmtAsyncWith) {
        self.flag(node.start().to_usize(), NO_ASYNC);
        self.generic_visit_stmt_async_with(node);
    }

    fn visit_expr_await(&mut self, node: ExprAwait) {
        self.flag(node.start().to_usize(), NO_ASYNC);
        self.generic_visit_expr_await(node);
    }

    fn visit_arguments(&mut self, node: Arguments) {
        if let Some(first) = node.posonlyargs.first() {
            self.flag(
                first.def.start().to_usize(),
                "IronPython 3.4 has no positional-only parameters: take the / out.",
            );
        }
        for default in node
            .posonlyargs
            .into_iter()
            .chain(node.args)
            .chain(node.kwonlyargs)
            .filter_map(|a| a.default)
        {
            self.visit_expr(*default);
        }
    }

    fn visit_expr_constant(&mut self, node: ExprConstant) {
        let numeric = matches!(
            node.value,
            Constant::Int(_) | Constant::Float(_) | Constant::Complex { .. }
        );
        let range = node.range();
        let text = self
            .code
            .get(range.start().to_usize()..range.end().to_usize())
            .unwrap_or("");
        if numeric && text.contains('_') {
            self.flag(
                range.start().to_usize(),
                "IronPython 3.4 has no _ in numbers: write 1000000, not 1_000_000.",
            );
        }
    }

    fn visit_stmt_import(&mut self, node: StmtImport) {
        for alias in &node.names {
            self.module(alias.start().to_usize(), alias.name.as_str());
        }
    }

    fn visit_stmt_import_from(&mut self, node: StmtImportFrom) {
        if let Some(module) = &node.module
            && node.level.is_none_or(|l| l.to_u32() == 0)
        {
            self.module(node.start().to_usize(), module.as_str());
        }
    }
}

// --- Packing and testing ---

/// Packs the mod into `thunderstore/dist/<Team>-<Name>-<Version>.zip`. Returns its path.
pub fn pack(dir: &Path, on_line: &dyn Fn(String)) -> Result<PathBuf, String> {
    scripts::pack(dir, on_line, &|_, bytes| bytes)
}

/// The licenses of what the Python runtime ships (IronPython, the DLR, Python's library…).
pub const NOTICES: &str = include_str!("../../python/THIRD-PARTY-LICENSES.txt");

/// Puts the launcher's copy of the Python runtime into a profile (or updates it), with
/// its libraries' license notices.
pub fn add_runtime(profile_dir: &Path) -> Result<(), String> {
    scripts::unpack_runtime(profile_dir, RUNTIME, RUNTIME_ZIP, NOTICES, "Python")
}

/// Copies a saved file into the test profile's copy of the mod (see [`scripts::mirror`]).
pub fn mirror(profile_dir: &Path, installed_as: &str, relative: &str, text: &str) -> bool {
    scripts::mirror(
        profile_dir,
        installed_as,
        relative,
        text,
        ENTRY,
        &|_, text| text.to_owned(),
    )
}

// --- Suggestions in the editor ---

/// What every Python mod has without importing anything. Keep in step with
/// python/prelude.py and python/README.md.
pub const API: &[ApiFunction] = &[
    ApiFunction {
        name: "log",
        signature: "log(...)",
        doc: "Writes to the game's log (the Game log panel). print() does the same.",
    },
    ApiFunction {
        name: "warn",
        signature: "warn(...)",
        doc: "Writes a warning to the game's log.",
    },
    ApiFunction {
        name: "on_update",
        signature: "@on_update\ndef tick(dt):",
        doc: "Runs the function every frame. dt is the seconds since the last frame.",
    },
    ApiFunction {
        name: "on_scene",
        signature: "@on_scene\ndef loaded(name):",
        doc: "Runs the function each time a scene (a room, a menu) finishes loading.",
    },
    ApiFunction {
        name: "on_key",
        signature: "@on_key(\"F5\")\ndef pressed():",
        doc: "Runs the function when a key is pressed: \"F5\", \"Space\", \"A\", \"1\", \"LeftShift\"…",
    },
    ApiFunction {
        name: "later",
        signature: "@later(seconds)  ·  later(seconds, fn)",
        doc: "Runs the function once, after that many seconds (real seconds, even while the game is paused).",
    },
    ApiFunction {
        name: "start",
        signature: "@start\ndef steps():\n    yield wait(2)",
        doc: "Runs a function with yield in it alongside the game: yield wait(seconds) pauses, a bare yield waits a frame, yield wait_until(lambda: …) waits until something is true.",
    },
    ApiFunction {
        name: "wait",
        signature: "yield wait(seconds)",
        doc: "In a @start function: carries on after that many real seconds.",
    },
    ApiFunction {
        name: "wait_until",
        signature: "yield wait_until(lambda: …)",
        doc: "In a @start function: carries on once the function returns something true (checked every frame).",
    },
    ApiFunction {
        name: "find",
        signature: "find(path)  ·  find(scene, path)",
        doc: "The game object at a path, like the live editor shows it (\"_UIManager/UICanvas\"), or None. With a scene (\"DontDestroyOnLoad\" for objects kept between scenes), looks only there.",
    },
    ApiFunction {
        name: "component",
        signature: "component(obj, \"Text\")  ·  component(obj, \"Image\", 1)",
        doc: "One of the object's components, by class or class name; the number picks the second, third… of that class (from 0).",
    },
    ApiFunction {
        name: "add_component",
        signature: "add_component(obj, \"Image\")",
        doc: "Adds a component to a game object and returns it.",
    },
    ApiFunction {
        name: "find_class",
        signature: "find_class(\"HeroController\")",
        doc: "One of the game's (or Unity's) classes, by name: find_class(\"Time\").timeScale = 0.5. Classes also import: from UnityEngine import Time; import HeroController.",
    },
    ApiFunction {
        name: "private",
        signature: "private(thing).name",
        doc: "Reads or changes any field or property of an object, component or class, private ones too; private(thing).Method(…) calls any method.",
    },
    ApiFunction {
        name: "asset",
        signature: "asset(\"Sprite\", \"name\")",
        doc: "A sprite, font, sound… the game has loaded, by name, or None.",
    },
    ApiFunction {
        name: "make",
        signature: "make(kind, parent, name)",
        doc: "A new interface element: \"canvas\" (needs no parent), \"panel\", \"text\", \"image\", \"button\" or \"empty\". It goes away when the mod starts again.",
    },
    ApiFunction {
        name: "listen",
        signature: "@listen(button.onClick)  ·  @listen(obj, \"EventName\")",
        doc: "Runs the function when one of the game's events fires (a button's onClick, a slider's onValueChanged…) or a C# event. It stops listening when the mod starts again.",
    },
    ApiFunction {
        name: "when",
        signature: "@when(scene, path)\ndef found(obj):",
        doc: "Runs the function once each time an object at that path appears. Leave the scene out to look in every scene.",
    },
    ApiFunction {
        name: "every",
        signature: "@every(scene, path)\ndef each(obj):",
        doc: "Runs the function every frame while the object is there, for values the game keeps changing back.",
    },
    ApiFunction {
        name: "before",
        signature: "@before(\"Class.Method\")\ndef hook(self, args):",
        doc: "Runs before one of the game's methods. args[0], args[1]… are its arguments (change them to change what it gets). return False skips the game's method; return False, value also gives its result.",
    },
    ApiFunction {
        name: "after",
        signature: "@after(\"Class.Method\")\ndef hook(self, args, result):",
        doc: "Runs after one of the game's methods. Return a value to replace its result.",
    },
    ApiFunction {
        name: "setting",
        signature: "setting(\"Name\", default, \"what it does\")",
        doc: "A setting players can change in the mod's config file (Mod settings in the launcher). Returns its value; the default is a number, True/False or text.",
    },
    ApiFunction {
        name: "vec2",
        signature: "vec2(x, y)",
        doc: "A Vector2.",
    },
    ApiFunction {
        name: "vec3",
        signature: "vec3(x, y, z)",
        doc: "A Vector3. Positions are copies: set the whole value (transform.position = vec3(…)).",
    },
    ApiFunction {
        name: "vec4",
        signature: "vec4(x, y, z, w)",
        doc: "A Vector4.",
    },
    ApiFunction {
        name: "color",
        signature: "color(r, g, b, a)",
        doc: "A color, each part from 0 to 1 (a, the opacity, is 1 if left out).",
    },
    ApiFunction {
        name: "rotation",
        signature: "rotation(x, y, z)",
        doc: "A rotation from angles in degrees.",
    },
    ApiFunction {
        name: "rect",
        signature: "rect(x, y, width, height)",
        doc: "A Rect.",
    },
    ApiFunction {
        name: "mod",
        signature: "mod.name  ·  mod.folder",
        doc: "This mod's name, and the folder its files are in (for open() and friends).",
    },
];

/// The documentation shown for a suggestion: its signature, then what it does.
pub fn details(name: &str) -> Option<String> {
    API.iter()
        .find(|f| f.name == name)
        .map(|f| format!("{}\n\n{}", f.signature, f.doc))
}

/// Suggestions at a position (0-based line, UTF-16 column). None when nothing fits,
/// so the editor offers the file's own words instead.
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
    if let Some(list) = in_import(head, word, symbols) {
        return (!list.is_empty()).then_some(list);
    }
    if let Some((call, inside)) = in_string(head) {
        let list = in_quotes(call, inside, word, symbols?);
        return (!list.is_empty()).then_some(list);
    }
    if let Some(receiver) = receiver(head) {
        if receiver == "mod" {
            return Some(vec![
                field("name", "mod.name: this mod's name"),
                field("folder", "mod.folder: the folder this mod's files are in"),
            ]);
        }
        let symbols = symbols?;
        let (class, statics) = infer(upto, &receiver, symbols)?;
        let list = members(symbols, &class, statics, false, word);
        return (!list.is_empty()).then_some(list);
    }
    Some(general())
}

/// The runtime's functions, then Python's own words.
fn general() -> Vec<Suggestion> {
    const PYTHON: &[&str] = &[
        "False",
        "None",
        "True",
        "and",
        "as",
        "assert",
        "break",
        "class",
        "continue",
        "def",
        "del",
        "elif",
        "else",
        "except",
        "finally",
        "for",
        "from",
        "global",
        "if",
        "import",
        "in",
        "is",
        "lambda",
        "nonlocal",
        "not",
        "or",
        "pass",
        "raise",
        "return",
        "try",
        "while",
        "with",
        "yield",
        "print",
        "len",
        "range",
        "str",
        "int",
        "float",
        "bool",
        "list",
        "dict",
        "set",
        "tuple",
        "isinstance",
        "enumerate",
        "zip",
        "sorted",
        "min",
        "max",
        "abs",
        "round",
        "sum",
        "any",
        "all",
        "getattr",
        "setattr",
        "hasattr",
        "type",
        "super",
        "open",
        "repr",
        "self",
    ];
    API.iter()
        .map(|f| {
            let kind = if f.name == "mod" { 6 } else { 3 };
            (f.name.to_owned(), kind, f.name.to_owned(), details(f.name))
        })
        .chain(
            PYTHON
                .iter()
                .map(|w| ((*w).to_owned(), 14, (*w).to_owned(), None)),
        )
        .collect()
}

/// In an import line: namespaces and classes to import. `import Te` offers namespaces and
/// classes with none (most of the game's), `from UnityEngine import Ti` the namespace's
/// classes, `from Unity` namespaces.
fn in_import(head: &str, word: &str, symbols: Option<&Symbols>) -> Option<Vec<Suggestion>> {
    let line = head.trim_start();
    if let Some(rest) = line.strip_prefix("from ") {
        let rest = rest.trim_start();
        return Some(match rest.find(" import ") {
            Some(at) => {
                let namespace = rest[..at].trim();
                symbols.map_or_else(Vec::new, |s| {
                    scripts::children(s, &format!("{namespace}."), word, false)
                })
            }
            // Still typing the namespace (no spaces in it).
            None if !rest.contains(char::is_whitespace) => {
                symbols.map_or_else(Vec::new, |s| scripts::children(s, rest, word, true))
            }
            None => Vec::new(),
        });
    }
    if let Some(rest) = line.strip_prefix("import ") {
        let current = rest.rsplit(',').next().unwrap_or(rest).trim_start();
        if current.contains(char::is_whitespace) {
            return Some(Vec::new());
        }
        return Some(symbols.map_or_else(Vec::new, |s| scripts::children(s, current, word, false)));
    }
    None
}

/// If the line ends inside a string: the code before its opening quote, and the
/// string's text so far.
fn in_string(head: &str) -> Option<(&str, &str)> {
    let mut open: Option<(usize, char)> = None;
    let mut escaped = false;
    for (i, c) in head.char_indices() {
        match open {
            Some((_, quote)) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == quote {
                    open = None;
                }
            }
            None if c == '"' || c == '\'' => open = Some((i, c)),
            None if c == '#' => return None,
            None => {}
        }
    }
    open.map(|(i, _)| (&head[..i], &head[i + 1..]))
}

/// Inside a string: class names for find_class("…"), components for
/// component(obj, "…"), "Class.Method" for before("…") and after("…").
fn in_quotes(call: &str, inside: &str, word: &str, symbols: &Symbols) -> Vec<Suggestion> {
    let Some((function, argument)) = open_call(call) else {
        return Vec::new();
    };
    match (function, argument) {
        ("find_class" | "asset", 1) => classes(symbols, inside, word, false),
        ("component" | "add_component", 2) => classes(symbols, inside, word, true),
        ("before" | "after", 1) => match inside.rfind('.') {
            Some(dot) if symbols.find(&inside[..dot]).is_some() => {
                hookable(symbols, &inside[..dot], word)
            }
            _ => classes(symbols, inside, word, false),
        },
        _ => Vec::new(),
    }
}

/// What's before the `.` at the end of `head`: a name, a dotted name
/// (`UnityEngine.Time`), or a call like `find_class("T")`.
fn receiver(head: &str) -> Option<String> {
    let before = head.strip_suffix('.')?;
    if before.ends_with(')') {
        let mut depth = 0;
        for (i, c) in before.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        let start = before[..i]
                            .char_indices()
                            .rev()
                            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '.')
                            .last()
                            .map_or(i, |(j, _)| j);
                        return Some(before[start..].to_owned());
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    let len: usize = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
        .map(char::len_utf8)
        .sum();
    let name = &before[before.len() - len..];
    let ok = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        && !name.contains("..");
    ok.then(|| name.to_owned())
}

/// The class a name (or call) holds, and whether it's the class itself (static members).
fn infer(upto: &str, receiver: &str, symbols: &Symbols) -> Option<(String, bool)> {
    let imports = imports(upto);
    if receiver.contains('(') {
        return from_call(receiver, &imports, symbols);
    }
    if receiver.contains('.') {
        // UnityEngine.Time.… or an imported name's member: only classes are known.
        let full = match receiver.split_once('.') {
            Some((first, rest)) if imports.contains_key(first) => {
                format!("{}.{rest}", imports[first])
            }
            _ => receiver.to_owned(),
        };
        return symbols.find(&full).map(|_| (full, true));
    }
    if let Some(class) = hook_parameter(upto, receiver) {
        return Some((class, false));
    }
    if let Some(value) = assigned(upto, receiver) {
        return from_call(value, &imports, symbols);
    }
    let full = imports
        .get(receiver)
        .cloned()
        .unwrap_or_else(|| receiver.to_owned());
    symbols.find(&full).map(|_| (full, true))
}

/// The names the file's imports bring in, and what they stand for:
/// `from UnityEngine import Time` → Time: UnityEngine.Time.
fn imports(code: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in code.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("from ")
            && let Some((namespace, names)) = rest.split_once(" import ")
        {
            let namespace = namespace.trim();
            for name in names.trim_matches(['(', ')', ' ']).split(',') {
                let mut parts = name.split_whitespace();
                if let Some(original) = parts.next() {
                    let local = match (parts.next(), parts.next()) {
                        (Some("as"), Some(alias)) => alias,
                        _ => original,
                    };
                    out.insert(local.to_owned(), format!("{namespace}.{original}"));
                }
            }
        } else if let Some(rest) = line.strip_prefix("import ") {
            for name in rest.split(',') {
                let mut parts = name.split_whitespace();
                if let Some(original) = parts.next() {
                    let local = match (parts.next(), parts.next()) {
                        (Some("as"), Some(alias)) => alias,
                        _ => original,
                    };
                    out.insert(local.to_owned(), original.to_owned());
                }
            }
        }
    }
    out
}

/// In a function hooked with @before("Class.Method") or @after(…), its first parameter
/// is a Class: the hooked object.
fn hook_parameter(upto: &str, name: &str) -> Option<String> {
    let def = upto.rfind("def ")?;
    let params = &upto[def..];
    let open = params.find('(')?;
    let first = params[open + 1..]
        .split([',', ')', ':', '='])
        .next()?
        .trim();
    if first != name {
        return None;
    }
    // The decorator lines just above the def.
    let above = &upto[..def];
    for line in above.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !line.starts_with('@') {
            break;
        }
        if line.starts_with("@before(") || line.starts_with("@after(") {
            let target = first_string(line)?;
            let dot = target.rfind('.')?;
            return Some(target[..dot].to_owned());
        }
    }
    None
}

/// What the last `name = …` before the cursor set it to.
fn assigned<'a>(upto: &'a str, name: &str) -> Option<&'a str> {
    let mut end = upto.len();
    while let Some(i) = upto[..end].rfind(name) {
        let after = &upto[i + name.len()..];
        let boundary = upto[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'));
        let value = after
            .trim_start_matches([' ', '\t'])
            .strip_prefix('=')
            .filter(|rest| !rest.starts_with('='));
        if boundary && let Some(rest) = value {
            return Some(rest.lines().next().unwrap_or("").trim());
        }
        end = i;
    }
    None
}

/// The class a call gives: find_class("T") (the class), component(x, "T") or
/// add_component(x, "T"), find(…) or make(…) (a GameObject), or `Class(…)` (a new one).
fn from_call(
    call: &str,
    imports: &HashMap<String, String>,
    symbols: &Symbols,
) -> Option<(String, bool)> {
    let name_end = call.find('(')?;
    let args = &call[name_end + 1..];
    let class_named = |text: &str| -> Option<String> {
        let text = text.trim().trim_end_matches(')').trim();
        if text.starts_with(['"', '\'']) {
            return first_string(text);
        }
        let full = imports
            .get(text)
            .cloned()
            .unwrap_or_else(|| text.to_owned());
        symbols.find(&full).map(|_| full)
    };
    match &call[..name_end] {
        "find_class" => Some((first_string(args)?, true)),
        "component" | "add_component" => {
            let second = args.split(',').nth(1)?;
            Some((class_named(second)?, false))
        }
        "find" | "make" => Some(("UnityEngine.GameObject".to_owned(), false)),
        name => {
            let full = imports
                .get(name)
                .cloned()
                .unwrap_or_else(|| name.to_owned());
            symbols.find(&full).map(|_| (full, false))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_runtime_goes_in_with_its_licenses() {
        let profile = std::env::temp_dir().join(format!("python-runtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        add_runtime(&profile).unwrap();
        let dir = scripts::runtime_dir(&profile, RUNTIME);
        assert!(dir.join("IronPython.dll").is_file());
        let notices = dir.join(scripts::NOTICES_FILE);
        assert_eq!(fs::read_to_string(&notices).unwrap(), NOTICES);
        assert!(
            NOTICES.contains("Python Software Foundation") && NOTICES.contains("System.Buffers")
        );
        // Put back even when the runtime itself is up to date.
        fs::remove_file(&notices).unwrap();
        add_runtime(&profile).unwrap();
        assert!(notices.is_file());
        fs::remove_dir_all(&profile).unwrap();
    }

    #[test]
    fn finds_syntax_errors_and_what_ironpython_lacks() {
        assert!(check("x = 1\nlog(f'{x}')\n").is_empty());
        let errors = check("log('hi')\nif x\n    pass\n");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].line, 2, "{errors:?}");
        assert!(errors[0].message.starts_with(char::is_uppercase));
        assert!(!check("def f(:\n").is_empty());
        let lacking = |code: &str| {
            let found = check(code);
            assert_eq!(found.len(), 1, "{code}: {found:?}");
            (found[0].line, found[0].col)
        };
        assert_eq!(lacking("x = 1\nif (n := 3) > 2:\n    pass\n"), (2, 5));
        assert_eq!(lacking("match x:\n    case 1:\n        pass\n"), (1, 1));
        assert_eq!(lacking("async def f():\n    pass\n"), (1, 1));
        assert_eq!(lacking("def f(a, /, b):\n    pass\n"), (1, 7));
        assert_eq!(lacking("n = 1_000\n"), (1, 5));
        assert_eq!(lacking("from dataclasses import dataclass\n"), (1, 1));
        assert!(check("import json, re\nfrom .helpers import thing\n").is_empty());
    }

    #[test]
    fn makes_packs_and_tests_a_project() {
        let dir = std::env::temp_dir().join(format!("python-project-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create(&dir, "My_Mod", "Me", "").unwrap();
        assert_eq!(
            scripts::Language::detect(&dir),
            Some(scripts::Language::Python)
        );
        assert!(check(&fs::read_to_string(dir.join(ENTRY)).unwrap()).is_empty());
        let toml = scripts::read_toml(&dir).package;
        assert_eq!(
            toml.dependencies.get(RUNTIME).map(String::as_str),
            Some(RUNTIME_VERSION)
        );
        fs::create_dir_all(dir.join("__pycache__")).unwrap();
        fs::write(dir.join("__pycache__/helpers.pyc"), "").unwrap();
        fs::write(dir.join("helpers.py"), "def twice(x):\n    return x * 2\n").unwrap();
        assert_eq!(scripts::package_files(&dir), ["helpers.py", "main.py"]);
        let zip_path = pack(&dir, &|_| {}).unwrap();
        let archive = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        assert!(
            archive
                .file_names()
                .any(|n| n.is_ok_and(|n| n == "plugins/main.py"))
        );
        fs::remove_dir_all(&dir).unwrap();

        let profile =
            std::env::temp_dir().join(format!("python-profile-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        assert!(!mirror(&profile, "Me-My_Mod", "main.py", "log(1)"));
        let installed = profile.join("BepInEx/plugins/Me-My_Mod");
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join(ENTRY), "log(0)").unwrap();
        assert!(mirror(&profile, "Me-My_Mod", "main.py", "log(1)"));
        assert_eq!(fs::read_to_string(installed.join(ENTRY)).unwrap(), "log(1)");
        add_runtime(&profile).unwrap();
        let runtime = scripts::runtime_dir(&profile, RUNTIME);
        assert!(runtime.join("TotosModLoader.Python.dll").is_file());
        assert!(runtime.join("IronPython.dll").is_file());
        assert!(runtime.join("Lib/json/__init__.py").is_file());
        // A second time, the stamp says it's there already.
        fs::remove_file(runtime.join("IronPython.dll")).unwrap();
        add_runtime(&profile).unwrap();
        assert!(!runtime.join("IronPython.dll").is_file());
        fs::remove_dir_all(&profile).unwrap();
    }

    fn labels(text: &str) -> Vec<String> {
        let symbols = scripts::symbols_for_tests();
        let lines: Vec<&str> = text.split('\n').collect();
        let line = lines.len() as u32 - 1;
        let character = lines.last().unwrap().encode_utf16().count() as u32;
        complete(text, line, character, Some(&symbols))
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.0)
            .collect()
    }

    #[test]
    fn suggests_the_games_classes_and_members_where_they_fit() {
        // Imports.
        assert!(labels("from Unity").contains(&"UnityEngine".to_owned()));
        assert_eq!(labels("from UnityEngine import Ti"), ["Time"]);
        assert!(labels("from UnityEngine import GameObject, ").contains(&"Time".to_owned()));
        assert!(labels("from UnityEngine.UI import ").contains(&"Text".to_owned()));
        assert!(labels("import Hero").contains(&"HeroController".to_owned()));
        assert!(
            !labels("import Te").contains(&"Text".to_owned()),
            "Text is in a namespace"
        );
        // Strings.
        assert!(labels("@before(\"Hero").contains(&"HeroController".to_owned()));
        assert_eq!(labels("@before(\"HeroController.Ta"), ["TakeDamage"]);
        assert_eq!(labels("t = component(go, \"Te"), ["Text"]);
        // Members.
        assert_eq!(
            labels("from UnityEngine import Time\nTime.ti"),
            ["timeScale"]
        );
        assert_eq!(
            labels("import UnityEngine\nUnityEngine.Time.ti"),
            ["timeScale"]
        );
        assert_eq!(labels("find_class(\"Time\").ti"), ["timeScale"]);
        assert_eq!(labels("T = find_class(\"Time\")\nT.t"), ["timeScale"]);
        assert_eq!(labels("go = find(\"Hud\")\ngo.Se"), ["SetActive"]);
        assert_eq!(
            labels("from UnityEngine.UI import Text\ntext = component(go, Text)\ntext.te"),
            ["text"]
        );
        assert_eq!(
            labels("from UnityEngine import GameObject\ngo = GameObject(\"x\")\ngo.act"),
            ["activeSelf"]
        );
        let hook = "@before(\"HeroController.TakeDamage\")\ndef ouch(hero, args):\n    hero.";
        let found = labels(hook);
        assert!(
            found.contains(&"hp".to_owned()) && found.contains(&"gameObject".to_owned()),
            "{found:?}"
        );
        assert!(!found.contains(&"instance".to_owned()));
        assert_eq!(
            labels("import HeroController\nHeroController.ins"),
            ["instance"]
        );
        assert_eq!(labels("mod."), ["name", "folder"]);
        // The runtime's functions anywhere else; nothing inside other strings.
        assert!(labels("on_").contains(&"on_update".to_owned()));
        assert!(labels("@").contains(&"before".to_owned()));
        assert!(labels("log(\"Hero").is_empty());
        let symbols = scripts::symbols_for_tests();
        assert!(complete("thing.x", 0, 7, Some(&symbols)).is_none());
    }

    #[test]
    fn every_function_is_documented_once() {
        let mut names: Vec<&str> = API.iter().map(|f| f.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), API.len());
        assert!(details("before").unwrap().contains("return False"));
        // The prelude exports exactly these.
        let prelude = include_str!("../../python/prelude.py");
        for f in API {
            assert!(prelude.contains(&format!("'{}'", f.name)), "{}", f.name);
        }
    }
}
