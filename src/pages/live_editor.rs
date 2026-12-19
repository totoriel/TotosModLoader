//! The live editor: the running game's objects in a tree, a live picture of the
//! game (click to select, drag to move), and an inspector for every component,
//! like a game engine's editor. In a mod's workspace the changes are recorded into
//! the mod (src-tauri/src/live_edits.rs); from the Create page it explores any
//! profile's game without keeping anything. The game side is the plugin in bridge/.
//!
//! Like Godot, it shows one of two copies of the game, switched at the top of the tree:
//! - Local: the editor's own copy (src-tauri/src/editing.rs), started when the editor
//!   opens, out of sight. It shows any room (Rooms), without Hornet: scrolling zooms and
//!   dragging empty space looks around. The mod's kept changes are made in it, and what's
//!   changed here is kept in the mod (and made in the running game too).
//! - Remote: the game being played (▶ Test in game), while it runs. What's changed there
//!   lasts until it closes, unless "Keep in the mod" is on.
//!
//! The tree and inspector show objects the way a Godot project has them: one node per
//! object with a Godot type, its other parts as child nodes, the game's code as its
//! script (bridge/GodotNodes.cs); changes still go to the Unity components underneath.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use leptos::{
    ev::{DragEvent, KeyboardEvent, MouseEvent, PointerEvent, WheelEvent},
    html,
    prelude::*,
    task::spawn_local,
};
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::{
    components::plural,
    ipc::{
        self, ComponentRef, CopyState, Edit, EditsView, FrameHeader, GameCopy, GodotPart,
        GodotScript, Inspected, LIVE_NOT_RUNNING, LOCAL_NOT_OPEN, LiveComponent, LiveFound,
        LiveHello, LiveMember, LiveMoved, LiveNode, LiveScene, Room, SaveSlot, ScriptOutline,
        Target,
    },
    pages::workspace::{Edge, recall, splitter},
    state::AppState,
};

/// What "+ Add" can make: (kind for the game, label).
const ELEMENTS: [(&str, &str); 6] = [
    ("canvas", "Canvas (a new layer of interface)"),
    ("panel", "Panel"),
    ("text", "Text"),
    ("image", "Image"),
    ("button", "Button"),
    ("empty", "Empty group"),
];

const SPEEDS: [(f64, &str); 6] = [
    (0.0, "Paused"),
    (0.1, "0.1×"),
    (0.25, "0.25×"),
    (0.5, "0.5×"),
    (1.0, "1×"),
    (2.0, "2×"),
];

/// The editor's copy of the game (Local) while it isn't connected.
#[derive(Clone, PartialEq)]
enum Opening {
    /// Not asked for yet.
    Idle,
    /// Asked for at this time (ms): waiting for it to open and connect.
    Starting(f64),
    /// It couldn't start, or closed ("Try again" starts it again).
    Failed(String),
}

const VIEW_CLOSED: &str = "The editor's copy of the game closed.";

/// How long the editor's copy gets to open (it loads the game, and BepInEx the first time).
const OPENING_TIME: f64 = 150_000.0;

thread_local! {
    /// Live editors on screen: the editor's copy of the game closes a moment after the
    /// last one goes (not between two mods).
    static OPEN_EDITORS: Cell<u32> = const { Cell::new(0) };
}

#[derive(Clone, PartialEq)]
struct Frame {
    url: String,
    header: FrameHeader,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Move,
}

/// A row of the object tree.
#[derive(Clone, PartialEq)]
enum Row {
    Scene {
        name: String,
        active: bool,
        /// The Interface group (every canvas, whatever its scene), not a scene.
        interface: bool,
        count: usize,
        open: bool,
    },
    Node {
        node: LiveNode,
        depth: usize,
        open: bool,
        /// Under the Interface group (the same object is also in its scene).
        interface: bool,
        /// Where it is: its scene and path (as the game's code finds it).
        scene: String,
        path: String,
    },
    /// One of an object's components, shown as a child node (Godot style).
    Part {
        id: i64,
        part: GodotPart,
        depth: usize,
        interface: bool,
    },
}

/// The list of everything under the pointer, from a right-click on the game picture.
#[derive(Clone, PartialEq)]
struct Under {
    /// Where it was asked for, in window pixels: the list opens there.
    at: (f64, f64),
    /// None while the game answers.
    items: Option<Vec<LiveFound>>,
}

/// A pointer press on the game picture: a click, or a drag that moves the selection.
#[derive(Clone, Default)]
struct Drag {
    start: (f64, f64),
    last: (f64, f64),
    /// Game pixels per picture pixel.
    scale: f64,
    moved: bool,
    moving: bool,
    /// Moving the editing copy's camera, not an object.
    panning: bool,
    /// The middle button (it only pans).
    middle: bool,
    pending: (f64, f64),
    in_flight: bool,
    ended: bool,
    before: Option<Value>,
    result: Option<LiveMoved>,
}

/// Camera moves for the editing copy, gathered while one is on its way.
#[derive(Clone, Copy)]
struct CameraMove {
    /// The picture dragged by these fractions of its size.
    dx: f64,
    dy: f64,
    /// Above 1 closer, below 1 farther, around (fx, fy).
    zoom: f64,
    fx: f64,
    fy: f64,
}

/// A change made in the editor, for undo and redo: the copy it was made in, and whether it
/// was kept in the mod.
#[derive(Clone)]
struct Step {
    copy: GameCopy,
    edit: Edit,
    kept: bool,
}

/// The game's scripts on an object, as outlines (names only), while they're shown.
#[derive(Clone, PartialEq)]
struct OutlineView {
    object: String,
    /// Each script's name, and its outline once read.
    scripts: Vec<(String, Option<Result<ScriptOutline, String>>)>,
}

/// Which component a change goes to.
#[derive(Clone)]
struct Slot {
    full: String,
    index: u32,
    public: bool,
}

#[derive(Clone)]
struct Picker {
    slot: Slot,
    member: LiveMember,
}

pub(crate) async fn sleep(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// "anchoredPosition" → "Anchored Position", "m_Color" → "Color", like Unity's inspector.
fn pretty(name: &str) -> String {
    let name = name.strip_prefix("m_").unwrap_or(name);
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous_lower = false;
    for (i, c) in name.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c == '_' {
            out.push(' ');
        } else if c.is_uppercase() && previous_lower {
            out.push(' ');
            out.push(c);
        } else {
            out.push(c);
        }
        previous_lower = c.is_lowercase() || c.is_ascii_digit();
    }
    out
}

fn number_text(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        let text = format!("{x:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn numbers(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
        .unwrap_or_default()
}

fn hex_color(rgba: &[f64]) -> String {
    let byte =
        |i: usize| (rgba.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(0), byte(1), byte(2))
}

fn parse_hex(hex: &str) -> Option<[f64; 3]> {
    let hex = hex.trim_start_matches('#');
    let part = |i: usize| {
        u8::from_str_radix(hex.get(i..i + 2)?, 16)
            .ok()
            .map(|b| f64::from(b) / 255.0)
    };
    Some([part(0)?, part(2)?, part(4)?])
}

/// A short text for a value, for the list of changes.
fn value_text(value: &Value) -> String {
    match value {
        Value::Null => "none".to_owned(),
        Value::Bool(b) => if *b { "on" } else { "off" }.to_owned(),
        Value::Number(n) => number_text(n.as_f64().unwrap_or(0.0)),
        Value::String(s) if s.chars().count() > 40 => {
            format!("“{}…”", s.chars().take(40).collect::<String>())
        }
        Value::String(s) => format!("“{s}”"),
        Value::Array(items) => format!(
            "({})",
            items
                .iter()
                .map(|v| number_text(v.as_f64().unwrap_or(0.0)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(map) => map
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("…")
            .to_owned(),
    }
}

/// The last name in a path, readable: "Health/Mask#2" → "Mask (3)" (the third Mask).
fn short_name(path: &str) -> String {
    let mut name = String::new();
    let mut index: Option<String> = None;
    let mut escaped = false;
    for c in path.chars() {
        match (escaped, c) {
            (true, c) => {
                name.push(c);
                escaped = false;
            }
            (false, '\\') => escaped = true,
            (false, '/') => {
                name.clear();
                index = None;
            }
            (false, '#') if index.is_none() => index = Some(String::new()),
            (false, c) => match &mut index {
                Some(digits) => digits.push(c),
                None => name.push(c),
            },
        }
    }
    match index.and_then(|i| i.parse::<u32>().ok()) {
        Some(n) => format!("{name} ({})", n + 1),
        None => name,
    }
}

/// The name of what a path's last object is in: "Menu/Start/Text" → "Start".
fn parent_name(path: &str) -> Option<String> {
    let mut escaped = false;
    let mut cut = None;
    for (i, c) in path.char_indices() {
        match (escaped, c) {
            (true, _) => escaped = false,
            (false, '\\') => escaped = true,
            (false, '/') => cut = Some(i),
            _ => {}
        }
    }
    cut.map(|i| short_name(&path[..i]))
}

/// What a change does, in words: (object, what).
pub fn describe(edit: &Edit) -> (String, String) {
    let short_type = |full: &str| full.rsplit('.').next().unwrap_or(full).to_owned();
    match edit {
        Edit::Set {
            target,
            component,
            member,
            value,
            ..
        } => (
            short_name(&target.path),
            format!(
                "{} · {} → {}",
                short_type(component),
                pretty(member),
                value_text(value)
            ),
        ),
        Edit::Enable {
            target,
            component,
            enabled,
            ..
        } => (
            short_name(&target.path),
            format!(
                "{} switched {}",
                short_type(component),
                if *enabled { "on" } else { "off" }
            ),
        ),
        Edit::Active { target, active, .. } => (
            short_name(&target.path),
            if *active { "Shown" } else { "Hidden" }.to_owned(),
        ),
        Edit::Create { element, name, .. } => (name.clone(), format!("New {element}")),
        Edit::Attach { target, script, .. } => (
            short_name(&target.path),
            format!("Script attached: {script}"),
        ),
    }
}

/// The same change the other way round (what undoing it does).
fn inverse(edit: &Edit) -> Edit {
    let mut back = edit.clone();
    match &mut back {
        Edit::Set { value, before, .. } => std::mem::swap(value, before),
        Edit::Enable {
            enabled, before, ..
        } => std::mem::swap(enabled, before),
        Edit::Active { active, before, .. } => std::mem::swap(active, before),
        Edit::Create { .. } | Edit::Attach { .. } => {}
    }
    back
}

/// Makes a change in a copy of the game, if its object is there (a new element's change
/// deletes it: that's what taking it back means). Returns whether the object was there.
async fn apply_change(copy: GameCopy, edit: &Edit) -> Result<bool, String> {
    let target = match edit {
        Edit::Set { target, .. }
        | Edit::Enable { target, .. }
        | Edit::Active { target, .. }
        | Edit::Attach { target, .. } => target,
        Edit::Create { made, .. } => made,
    };
    if let Edit::Attach { .. } = edit {
        return Ok(true);
    }
    let id: Option<i64> = ipc::live_on(
        copy,
        "resolve",
        json!({ "scene": target.scene, "path": target.path }),
    )
    .await?;
    let Some(id) = id else {
        return Ok(false);
    };
    match edit {
        Edit::Set {
            component,
            index,
            member,
            value,
            ..
        } => {
            ipc::live_on::<Value>(
                copy,
                "set",
                json!({ "id": id, "type": component, "index": index, "member": member, "value": value }),
            )
            .await?;
        }
        Edit::Enable {
            component,
            index,
            enabled,
            ..
        } => {
            ipc::live_on::<Value>(
                copy,
                "enable",
                json!({ "id": id, "type": component, "index": index, "enabled": enabled }),
            )
            .await?;
        }
        Edit::Active { active, .. } => {
            ipc::live_on::<Value>(copy, "activate", json!({ "id": id, "active": active })).await?;
        }
        Edit::Create { .. } => {
            ipc::live_on::<Value>(copy, "delete", json!({ "id": id })).await?;
        }
        Edit::Attach { .. } => {}
    }
    Ok(true)
}

/// Makes a new element again (redoing it), in its parent if that's there. Returns the
/// change as made now.
async fn recreate(copy: GameCopy, edit: &Edit) -> Result<Edit, String> {
    let Edit::Create {
        parent,
        element,
        name,
        ..
    } = edit
    else {
        return Err("Only new elements are made again.".to_owned());
    };
    let mut args = json!({ "kind": element, "name": name });
    if let Some(parent) = parent {
        let id: Option<i64> = ipc::live_on(
            copy,
            "resolve",
            json!({ "scene": parent.scene, "path": parent.path }),
        )
        .await?;
        args["parent"] = json!(id.ok_or("Its parent isn't in the game right now.")?);
    }
    let node: LiveNode = ipc::live_on(copy, "create", args).await?;
    Ok(Edit::Create {
        parent: parent.clone(),
        element: element.clone(),
        name: node.name.clone(),
        made: Target {
            scene: node.scene.clone().unwrap_or_default(),
            path: node.path.clone().unwrap_or_default(),
        },
    })
}

/// Puts the game back as it was before a change (if the game is running and the
/// object is loaded). Best effort: the change is forgotten either way.
pub async fn revert(edit: &Edit) -> Result<(), String> {
    apply_change(ipc::shown_copy(), &inverse(edit))
        .await
        .map(drop)
}

/// A name for a variable: "Hornet Needle (1)" → hornet_needle_1 (camel_case for C#).
fn variable_name(name: &str, camel: bool) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut out = if camel {
        words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                if i == 0 {
                    w.clone()
                } else {
                    let mut c = w.chars();
                    c.next().map_or(String::new(), |f| {
                        f.to_ascii_uppercase().to_string() + c.as_str()
                    })
                }
            })
            .collect::<String>()
    } else {
        words.join("_")
    };
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, if camel { "node" } else { "node_" });
    }
    out
}

/// A string literal for code: quotes, with backslashes and quotes escaped.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What dropping a node into a script writes, in the mod's language: (the code that finds
/// it, a variable holding it). Like Godot's drag (`$Path`) and Ctrl+drag (`@onready var`).
fn node_code(language: Option<&str>, scene: &str, path: &str, name: &str) -> (String, String) {
    match language {
        Some("lua") => {
            let find = format!("find({}, {})", quoted(scene), quoted(path));
            let declaration = format!("local {} = {find}", variable_name(name, false));
            (find, declaration)
        }
        Some("python") => {
            let find = format!("find({}, {})", quoted(scene), quoted(path));
            let declaration = format!("{} = {find}", variable_name(name, false));
            (find, declaration)
        }
        Some("rust") => {
            let find = format!("find_in({}, {})", quoted(scene), quoted(path));
            let declaration = format!("let {} = {find};", variable_name(name, false));
            (find, declaration)
        }
        Some(_) => {
            // Unity's own finding, from the root (the active scenes' objects).
            let plain = path.replace("\\/", "/").replace("\\#", "#");
            let find = format!("GameObject.Find({})", quoted(&format!("/{plain}")));
            let declaration = format!("var {} = {find};", variable_name(name, true));
            (find, declaration)
        }
        None => {
            let place = format!("{scene} · {path}");
            (place.clone(), place)
        }
    }
}

/// Code that hooks one of the game's methods, in the mod's language.
fn hook_code(language: Option<&str>, class: &str, method: &str, after: bool) -> String {
    let name = format!("{class}.{method}");
    match (language, after) {
        (Some("lua"), false) => format!("before({}, function(self, args)\n\t\nend)", quoted(&name)),
        (Some("lua"), true) => format!(
            "after({}, function(self, args, result)\n\t\nend)",
            quoted(&name)
        ),
        (Some("python"), false) => format!(
            "@before({})\ndef before_{}(self, args):\n    pass",
            quoted(&name),
            variable_name(method, false)
        ),
        (Some("python"), true) => format!(
            "@after({})\ndef after_{}(self, args, result):\n    pass",
            quoted(&name),
            variable_name(method, false)
        ),
        (Some("rust"), false) => format!("before({}, |hook| {{\n    \n}});", quoted(&name)),
        (Some("rust"), true) => format!("after({}, |hook| {{\n    \n}});", quoted(&name)),
        (Some(_), _) => {
            let short = class.rsplit('.').next().unwrap_or(class);
            format!(
                "[HarmonyPatch(typeof({class}), {})]\ninternal static class {short}{method}Patch\n{{\n    private static void {}()\n    {{\n    }}\n}}",
                quoted(method),
                if after { "Postfix" } else { "Prefix" }
            )
        }
        (None, _) => name,
    }
}

// --- Godot's view of the game's objects ---

/// Which part of a Unity value a Godot property shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Take {
    All,
    /// x and y of a 3D vector (Godot 2D's Position, Scale).
    Xy,
    /// z of a 3D vector (Rotation, and how far back a thing sits).
    Z,
    /// The opposite of a yes/no (Godot's "Disabled" for Unity's "interactable").
    Not,
}

impl Take {
    /// The member as the property shows it.
    fn project(self, member: &LiveMember) -> LiveMember {
        let mut shown = member.clone();
        let parts = numbers(&member.value);
        match self {
            Take::All => {}
            Take::Xy => {
                shown.kind = "vector2".to_owned();
                shown.value = json!([
                    parts.first().copied().unwrap_or(0.0),
                    parts.get(1).copied().unwrap_or(0.0)
                ]);
            }
            Take::Z => {
                shown.kind = "float".to_owned();
                shown.value = json!(parts.get(2).copied().unwrap_or(0.0));
            }
            Take::Not => shown.value = json!(!member.value.as_bool().unwrap_or(false)),
        }
        shown
    }

    /// The whole value, with the property's new part in it.
    fn merge(self, whole: &Value, part: Value) -> Value {
        let mut all = numbers(whole);
        all.resize(3, 0.0);
        match self {
            Take::All => part,
            Take::Xy => {
                let xy = numbers(&part);
                all[0] = xy.first().copied().unwrap_or(all[0]);
                all[1] = xy.get(1).copied().unwrap_or(all[1]);
                json!(all)
            }
            Take::Z => {
                all[2] = part.as_f64().unwrap_or(all[2]);
                json!(all)
            }
            Take::Not => json!(!part.as_bool().unwrap_or(true)),
        }
    }
}

/// Godot properties for Unity members: (component, member, part, Godot class, group,
/// label). A component ending in "*" means any in that namespace.
const PROPS: &[(&str, &str, Take, &str, &str, &str)] = &[
    (
        "UnityEngine.Transform",
        "localPosition",
        Take::Xy,
        "Node2D",
        "Transform",
        "Position",
    ),
    (
        "UnityEngine.Transform",
        "localEulerAngles",
        Take::Z,
        "Node2D",
        "Transform",
        "Rotation",
    ),
    (
        "UnityEngine.Transform",
        "localScale",
        Take::Xy,
        "Node2D",
        "Transform",
        "Scale",
    ),
    (
        "UnityEngine.Transform",
        "localPosition",
        Take::Z,
        "Node2D",
        "Transform",
        "Depth (z)",
    ),
    (
        "UnityEngine.RectTransform",
        "anchoredPosition",
        Take::All,
        "Control",
        "Layout",
        "Position",
    ),
    (
        "UnityEngine.RectTransform",
        "sizeDelta",
        Take::All,
        "Control",
        "Layout",
        "Size",
    ),
    (
        "UnityEngine.RectTransform",
        "anchorMin",
        Take::All,
        "Control",
        "Layout",
        "Anchor Min",
    ),
    (
        "UnityEngine.RectTransform",
        "anchorMax",
        Take::All,
        "Control",
        "Layout",
        "Anchor Max",
    ),
    (
        "UnityEngine.RectTransform",
        "pivot",
        Take::All,
        "Control",
        "Layout",
        "Pivot",
    ),
    (
        "UnityEngine.RectTransform",
        "localEulerAngles",
        Take::Z,
        "Control",
        "Transform",
        "Rotation",
    ),
    (
        "UnityEngine.RectTransform",
        "localScale",
        Take::Xy,
        "Control",
        "Transform",
        "Scale",
    ),
    (
        "UnityEngine.SpriteRenderer",
        "sprite",
        Take::All,
        "Sprite2D",
        "",
        "Texture",
    ),
    (
        "UnityEngine.SpriteRenderer",
        "flipX",
        Take::All,
        "Sprite2D",
        "",
        "Flip H",
    ),
    (
        "UnityEngine.SpriteRenderer",
        "flipY",
        Take::All,
        "Sprite2D",
        "",
        "Flip V",
    ),
    (
        "UnityEngine.SpriteRenderer",
        "color",
        Take::All,
        "CanvasItem",
        "Visibility",
        "Modulate",
    ),
    (
        "UnityEngine.SpriteRenderer",
        "sortingOrder",
        Take::All,
        "CanvasItem",
        "Ordering",
        "Z Index",
    ),
    (
        "UnityEngine.SpriteRenderer",
        "sortingLayerName",
        Take::All,
        "CanvasItem",
        "Ordering",
        "Sorting Layer",
    ),
    (
        "UnityEngine.MeshRenderer",
        "sortingOrder",
        Take::All,
        "CanvasItem",
        "Ordering",
        "Z Index",
    ),
    (
        "UnityEngine.MeshRenderer",
        "sortingLayerName",
        Take::All,
        "CanvasItem",
        "Ordering",
        "Sorting Layer",
    ),
    (
        "UnityEngine.UI.Text",
        "text",
        Take::All,
        "Label",
        "",
        "Text",
    ),
    (
        "UnityEngine.UI.Text",
        "font",
        Take::All,
        "Label",
        "",
        "Font",
    ),
    (
        "UnityEngine.UI.Text",
        "fontSize",
        Take::All,
        "Label",
        "",
        "Font Size",
    ),
    (
        "UnityEngine.UI.Text",
        "alignment",
        Take::All,
        "Label",
        "",
        "Alignment",
    ),
    (
        "UnityEngine.UI.Text",
        "color",
        Take::All,
        "Label",
        "Theme Overrides",
        "Font Color",
    ),
    (
        "TMPro.TextMeshProUGUI",
        "text",
        Take::All,
        "Label",
        "",
        "Text",
    ),
    (
        "TMPro.TextMeshProUGUI",
        "font",
        Take::All,
        "Label",
        "",
        "Font",
    ),
    (
        "TMPro.TextMeshProUGUI",
        "fontSize",
        Take::All,
        "Label",
        "",
        "Font Size",
    ),
    (
        "TMPro.TextMeshProUGUI",
        "alignment",
        Take::All,
        "Label",
        "",
        "Alignment",
    ),
    (
        "TMPro.TextMeshProUGUI",
        "color",
        Take::All,
        "Label",
        "Theme Overrides",
        "Font Color",
    ),
    ("TMPro.TextMeshPro", "text", Take::All, "Label", "", "Text"),
    (
        "TMPro.TextMeshPro",
        "fontSize",
        Take::All,
        "Label",
        "",
        "Font Size",
    ),
    (
        "TMPro.TextMeshPro",
        "color",
        Take::All,
        "Label",
        "Theme Overrides",
        "Font Color",
    ),
    (
        "UnityEngine.UI.Image",
        "sprite",
        Take::All,
        "TextureRect",
        "",
        "Texture",
    ),
    (
        "UnityEngine.UI.Image",
        "preserveAspect",
        Take::All,
        "TextureRect",
        "",
        "Keep Aspect",
    ),
    (
        "UnityEngine.UI.Image",
        "type",
        Take::All,
        "TextureRect",
        "",
        "Stretch Mode",
    ),
    (
        "UnityEngine.UI.Image",
        "color",
        Take::All,
        "CanvasItem",
        "Visibility",
        "Modulate",
    ),
    (
        "UnityEngine.UI.RawImage",
        "texture",
        Take::All,
        "TextureRect",
        "",
        "Texture",
    ),
    (
        "UnityEngine.UI.RawImage",
        "color",
        Take::All,
        "CanvasItem",
        "Visibility",
        "Modulate",
    ),
    (
        "UnityEngine.CanvasGroup",
        "alpha",
        Take::All,
        "CanvasItem",
        "Visibility",
        "Opacity",
    ),
    (
        "UnityEngine.UI.*",
        "interactable",
        Take::Not,
        "BaseButton",
        "",
        "Disabled",
    ),
    (
        "UnityEngine.UI.Toggle",
        "isOn",
        Take::All,
        "BaseButton",
        "",
        "Button Pressed",
    ),
    (
        "UnityEngine.Canvas",
        "sortingOrder",
        Take::All,
        "CanvasLayer",
        "",
        "Layer",
    ),
    (
        "UnityEngine.Canvas",
        "renderMode",
        Take::All,
        "CanvasLayer",
        "",
        "Mode",
    ),
    (
        "UnityEngine.Camera",
        "orthographicSize",
        Take::All,
        "Camera2D",
        "",
        "Size",
    ),
    (
        "UnityEngine.Camera",
        "fieldOfView",
        Take::All,
        "Camera2D",
        "",
        "Field of View",
    ),
    (
        "UnityEngine.Camera",
        "backgroundColor",
        Take::All,
        "Camera2D",
        "",
        "Background",
    ),
    (
        "UnityEngine.AudioSource",
        "clip",
        Take::All,
        "AudioStreamPlayer2D",
        "",
        "Stream",
    ),
    (
        "UnityEngine.AudioSource",
        "volume",
        Take::All,
        "AudioStreamPlayer2D",
        "",
        "Volume",
    ),
    (
        "UnityEngine.AudioSource",
        "pitch",
        Take::All,
        "AudioStreamPlayer2D",
        "",
        "Pitch Scale",
    ),
    (
        "UnityEngine.AudioSource",
        "playOnAwake",
        Take::All,
        "AudioStreamPlayer2D",
        "",
        "Autoplay",
    ),
    (
        "UnityEngine.AudioSource",
        "loop",
        Take::All,
        "AudioStreamPlayer2D",
        "",
        "Loop",
    ),
    (
        "UnityEngine.Rigidbody2D",
        "bodyType",
        Take::All,
        "RigidBody2D",
        "",
        "Body Type",
    ),
    (
        "UnityEngine.Rigidbody2D",
        "mass",
        Take::All,
        "RigidBody2D",
        "",
        "Mass",
    ),
    (
        "UnityEngine.Rigidbody2D",
        "gravityScale",
        Take::All,
        "RigidBody2D",
        "",
        "Gravity Scale",
    ),
    (
        "UnityEngine.Rigidbody2D",
        "linearVelocity",
        Take::All,
        "RigidBody2D",
        "Linear",
        "Velocity",
    ),
    (
        "UnityEngine.Rigidbody2D",
        "freezeRotation",
        Take::All,
        "RigidBody2D",
        "",
        "Lock Rotation",
    ),
    (
        "UnityEngine.BoxCollider2D",
        "size",
        Take::All,
        "CollisionShape2D",
        "Shape",
        "Size",
    ),
    (
        "UnityEngine.BoxCollider2D",
        "offset",
        Take::All,
        "CollisionShape2D",
        "",
        "Position",
    ),
    (
        "UnityEngine.BoxCollider2D",
        "isTrigger",
        Take::All,
        "CollisionShape2D",
        "",
        "Trigger Only",
    ),
    (
        "UnityEngine.CircleCollider2D",
        "radius",
        Take::All,
        "CollisionShape2D",
        "Shape",
        "Radius",
    ),
    (
        "UnityEngine.CircleCollider2D",
        "offset",
        Take::All,
        "CollisionShape2D",
        "",
        "Position",
    ),
    (
        "UnityEngine.CircleCollider2D",
        "isTrigger",
        Take::All,
        "CollisionShape2D",
        "",
        "Trigger Only",
    ),
    (
        "UnityEngine.CapsuleCollider2D",
        "size",
        Take::All,
        "CollisionShape2D",
        "Shape",
        "Size",
    ),
    (
        "UnityEngine.CapsuleCollider2D",
        "offset",
        Take::All,
        "CollisionShape2D",
        "",
        "Position",
    ),
    (
        "UnityEngine.CapsuleCollider2D",
        "isTrigger",
        Take::All,
        "CollisionShape2D",
        "",
        "Trigger Only",
    ),
    (
        "UnityEngine.PolygonCollider2D",
        "offset",
        Take::All,
        "CollisionPolygon2D",
        "",
        "Position",
    ),
    (
        "UnityEngine.PolygonCollider2D",
        "isTrigger",
        Take::All,
        "CollisionPolygon2D",
        "",
        "Trigger Only",
    ),
    (
        "UnityEngine.Animator",
        "speed",
        Take::All,
        "AnimationPlayer",
        "",
        "Speed Scale",
    ),
];

/// Godot's order: the node's own class first, the ones it builds on after.
const CLASS_ORDER: &[&str] = &[
    "CanvasLayer",
    "BaseButton",
    "Label",
    "TextureRect",
    "Sprite2D",
    "Camera2D",
    "AudioStreamPlayer2D",
    "RigidBody2D",
    "CollisionShape2D",
    "CollisionPolygon2D",
    "AnimationPlayer",
    "Control",
    "Node2D",
    "CanvasItem",
];

/// One row of the Godot inspector.
#[derive(Clone)]
struct GodotRow {
    label: &'static str,
    slot: Slot,
    member: LiveMember,
    take: Take,
}

/// A class's section of the Godot inspector, in groups ("" for no group).
struct GodotSection {
    class: &'static str,
    groups: Vec<(&'static str, Vec<GodotRow>)>,
}

/// The Godot inspector's sections for an object (or, with `part`, one of its components
/// shown as its own node).
fn godot_sections(info: &Inspected, part: Option<&ComponentRef>) -> Vec<GodotSection> {
    let shows = |c: &LiveComponent| match part {
        Some(p) => p.full == c.full && p.index == c.index,
        // An older plugin says nothing: everything is the node's.
        None if info.godot.own.is_empty() => true,
        None => info
            .godot
            .own
            .iter()
            .any(|o| o.full == c.full && o.index == c.index),
    };
    let mut sections: Vec<GodotSection> = Vec::new();
    for c in info.components.iter().filter(|c| shows(c)) {
        let slot = Slot {
            full: c.full.clone(),
            index: c.index,
            public: c.public,
        };
        for &(component, member, take, class, group, label) in PROPS {
            let matches = match component.strip_suffix('*') {
                Some(prefix) => c.full.starts_with(prefix),
                None => c.full == component,
            };
            let Some(m) = matches
                .then(|| c.members.iter().find(|m| m.name == member))
                .flatten()
            else {
                continue;
            };
            let row = GodotRow {
                label,
                slot: slot.clone(),
                member: m.clone(),
                take,
            };
            let at = match sections.iter().position(|s| s.class == class) {
                Some(i) => i,
                None => {
                    sections.push(GodotSection {
                        class,
                        groups: Vec::new(),
                    });
                    sections.len() - 1
                }
            };
            let groups = &mut sections[at].groups;
            match groups.iter_mut().find(|(g, _)| *g == group) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((group, vec![row])),
            }
        }
    }
    let rank = |class: &str| {
        CLASS_ORDER
            .iter()
            .position(|c| *c == class)
            .unwrap_or(CLASS_ORDER.len())
    };
    sections.sort_by_key(|s| rank(s.class));
    for s in &mut sections {
        // Ungrouped properties first, as in Godot.
        s.groups.sort_by_key(|(g, _)| !g.is_empty());
    }
    sections
}

/// Godot's editor icons the app has (public/icons/godot: Godot 4.4's, MIT).
const ICONS: &[&str] = &[
    "AnimatedSprite2D",
    "AnimationPlayer",
    "Area2D",
    "AudioStreamPlayer2D",
    "BaseButton",
    "Button",
    "Camera2D",
    "CanvasItem",
    "CanvasLayer",
    "CharacterBody2D",
    "CheckBox",
    "CollisionPolygon2D",
    "CollisionShape2D",
    "ColorRect",
    "Control",
    "GPUParticles2D",
    "GridContainer",
    "HBoxContainer",
    "HScrollBar",
    "HSlider",
    "Label",
    "Line2D",
    "LineEdit",
    "MeshInstance2D",
    "Node",
    "Node2D",
    "OptionButton",
    "PinJoint2D",
    "PointLight2D",
    "RigidBody2D",
    "ScrollContainer",
    "Sprite2D",
    "StaticBody2D",
    "TextureRect",
    "TileMapLayer",
    "VBoxContainer",
    "VSlider",
];

/// Godot's icon for a node type (Node's for a type it has none for).
fn godot_icon(type_name: &str) -> &'static str {
    match type_name {
        "ScrollBar" => "HScrollBar",
        _ => ICONS
            .iter()
            .find(|i| **i == type_name)
            .copied()
            .unwrap_or("Node"),
    }
}

/// One of Godot's editor icons (by its file name in public/icons/godot).
fn icon(name: &str) -> impl IntoView + use<> {
    view! {
        <img
            class="gd-icon"
            src=format!("/public/icons/godot/{name}.svg")
            alt=""
            draggable="false"
        />
    }
}

/// Godot's fold arrow for the tree.
fn arrow(open: bool) -> impl IntoView + use<> {
    view! {
        <img
            class="gd-arrow"
            src=if open {
                "/public/icons/godot/GuiTreeArrowDown.svg"
            } else {
                "/public/icons/godot/GuiTreeArrowRight.svg"
            }
            alt=""
            draggable="false"
        />
    }
}

/// Godot's eye: shown or hidden.
fn eye(shown: bool) -> impl IntoView + use<> {
    icon(if shown {
        "GuiVisibilityVisible"
    } else {
        "GuiVisibilityHidden"
    })
}

/// "BONETOWN" or "BONE_FOREST" → "Bonetown", "Bone Forest".
fn zone_label(zone: &str) -> String {
    zone.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A list kept in the app's local storage (room tabs).
fn recall_list(key: &str) -> Vec<String> {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(key).ok().flatten())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_list(key: &str, list: &[String]) {
    if let (Some(storage), Ok(text)) = (
        window().local_storage().ok().flatten(),
        serde_json::to_string(list),
    ) {
        let _ = storage.set_item(key, &text);
    }
}

/// The live editor on its own: tree, game and inspector side by side.
#[component]
pub fn LiveEditor(
    /// The profile whose running game to connect to.
    #[prop(into)]
    profile: Signal<String>,
    /// The mod project changes are recorded into; None only changes the running game.
    project: Option<String>,
    /// The project's recorded changes, kept up to date here.
    edits: RwSignal<EditsView>,
    #[prop(into)] visible: Signal<bool>,
    /// What "Start the game" does.
    #[prop(into)]
    start: Callback<()>,
    /// What starting the game is called here ("Test in game"…).
    start_label: &'static str,
) -> impl IntoView {
    let parts = live_parts(LiveSetup {
        profile,
        project,
        edits,
        active: visible,
        picture: visible,
        start,
        start_label,
        language: None,
        open_file: None,
    });
    let tree_width = RwSignal::new(recall("live.tree", 260.0, 160.0, 640.0));
    let inspector_width = RwSignal::new(recall("live.inspector", 340.0, 240.0, 760.0));
    let resizing = RwSignal::new(false);
    view! {
        <div
            class="live"
            class:resizing=move || resizing.get()
            style:grid-template-columns=move || {
                format!("{}px 8px minmax(0, 1fr) 8px {}px", tree_width.get(), inspector_width.get())
            }
        >
            <div class="live-left">
                {parts.tree}
                <div class="dock-head"><span>"Rooms"</span></div>
                {parts.rooms}
            </div>
            {splitter(tree_width, resizing, Edge::Columns, 160.0, || 640.0, 260.0, "live.tree")}
            {parts.game}
            {splitter(inspector_width, resizing, Edge::ColumnsRight, 240.0, || 760.0, 340.0, "live.inspector")}
            {parts.inspector}
            {parts.overlays}
        </div>
    }
}

/// What the live editor needs: see [`LiveEditor`]'s props.
pub struct LiveSetup {
    pub profile: Signal<String>,
    pub project: Option<String>,
    pub edits: RwSignal<EditsView>,
    /// Whether to stay connected to the game (and keep the inspector fresh).
    pub active: Signal<bool>,
    /// Whether the game's picture is on screen (pictures are only fetched then).
    pub picture: Signal<bool>,
    pub start: Callback<()>,
    pub start_label: &'static str,
    /// The mod's language ("csharp", "lua", "python", "rust"): what code dropping a node
    /// into a script, or a hook from a script's outline, is written in.
    pub language: Option<&'static str>,
    /// Opens a file of the mod in the code editor (attached scripts).
    pub open_file: Option<Callback<String>>,
}

/// The live editor in pieces, for a layout to place: the object tree, the game's rooms,
/// the game (toolbar and picture), the inspector, and what floats over everything (keep
/// those always in the page: the inspector opens them too).
pub struct LiveParts {
    pub tree: AnyView,
    pub rooms: AnyView,
    pub game: AnyView,
    pub inspector: AnyView,
    pub overlays: AnyView,
}

/// Starts the live editor (connecting while `active`) and makes its pieces.
pub fn live_parts(setup: LiveSetup) -> LiveParts {
    let LiveSetup {
        profile,
        project,
        edits,
        active,
        picture,
        start,
        start_label,
        language,
        open_file,
    } = setup;
    let state = AppState::get();
    let project = StoredValue::new(project);
    // The played copy (Remote), while it's connected.
    let remote = RwSignal::new(None::<LiveHello>);
    // The editor's copy (Local): connected, and where it is.
    let local_on = RwSignal::new(false);
    let local_at = RwSignal::new(CopyState::default());
    // Which one the tree, picture and inspector show.
    let shown = RwSignal::new(GameCopy::Local);
    ipc::show_copy(GameCopy::Local);
    let ready = Memo::new(move |_| match shown.get() {
        GameCopy::Local => local_on.get(),
        GameCopy::Remote => remote.with(Option::is_some),
    });
    let status = RwSignal::new("Looking for the game…".to_owned());
    let scenes = RwSignal::new(Vec::<LiveScene>::new());
    let children = RwSignal::new(HashMap::<i64, Vec<LiveNode>>::new());
    let expanded = RwSignal::new(HashSet::<i64>::new());
    // Scenes start folded (a level has thousands of objects); the interface starts open.
    let open_scenes = RwSignal::new(HashSet::<String>::new());
    let interface_open = RwSignal::new(true);
    let selected = RwSignal::new(None::<i64>);
    // A component of the selected object shown as its own node (Godot style).
    let selected_part = RwSignal::new(None::<ComponentRef>);
    let inspected = RwSignal::new(None::<Inspected>);
    let inspect_error = RwSignal::new(None::<String>);
    let show_all = RwSignal::new(false);
    let folded = RwSignal::new(HashSet::<String>::new());
    let frame = RwSignal::new(None::<Frame>);
    let box_size = RwSignal::new((960.0, 540.0));
    let tool = RwSignal::new(Tool::Select);
    let query = RwSignal::new(String::new());
    let found = RwSignal::new(None::<Vec<LiveFound>>);
    // In Remote, whether changes are kept in the mod too (in Local they always are).
    let keep_remote = RwSignal::new(false);
    let adding = RwSignal::new(false);
    let picker = RwSignal::new(None::<Picker>);
    let picker_query = RwSignal::new(String::new());
    let picker_items = RwSignal::new(None::<Result<Vec<String>, String>>);
    let drag = StoredValue::new(None::<Drag>);
    let last_click = StoredValue::new(None::<(f64, f64)>);
    let under = RwSignal::new(None::<Under>);
    let hovered = RwSignal::new(None::<i64>);
    let opening = RwSignal::new(Opening::Idle);
    // The game's rooms and saves (from the editor's copy), the rooms opened as tabs, and
    // the room whose camera is framed once it's in.
    let rooms = RwSignal::new(None::<Vec<Room>>);
    let saves = RwSignal::new(Vec::<SaveSlot>::new());
    let save_slot = RwSignal::new(None::<i64>);
    let room_query = RwSignal::new(String::new());
    let open_zones = RwSignal::new(HashSet::<String>::new());
    let tabs_key = format!(
        "rooms.{}",
        project
            .with_value(|p| p.clone())
            .unwrap_or_else(|| "explorer".to_owned())
    );
    let room_tabs = RwSignal::new(recall_list(&tabs_key));
    let tabs_key = StoredValue::new(tabs_key);
    let frame_when_in = StoredValue::new(None::<(String, Option<f64>)>);
    // Scenes whose tree was opened by itself once (the room being edited).
    let auto_opened = StoredValue::new(HashSet::<String>::new());
    // Undo and redo: every change made here, in order (its copy, and whether it was kept).
    let undo_stack = StoredValue::new(Vec::<Step>::new());
    let redo_stack = StoredValue::new(Vec::<Step>::new());
    let steps = RwSignal::new((0usize, 0usize));
    let count_steps = move || {
        steps.set((
            undo_stack.with_value(Vec::len),
            redo_stack.with_value(Vec::len),
        ))
    };
    // Where the camera was before Frame room or Game camera (None: the game's own camera).
    let camera_back = StoredValue::new(Vec::<Option<Vec<f64>>>::new());
    let back_count = RwSignal::new(0usize);
    // The player's camera last told to Local (to frame their view there).
    let player_sent = StoredValue::new(None::<Vec<f64>>);
    // A game script's outline (names only), while it's shown.
    let outline = RwSignal::new(None::<OutlineView>);
    let camera_pending = StoredValue::new(None::<CameraMove>);
    let camera_busy = StoredValue::new(false);

    let view_box = NodeRef::<html::Section>::new();
    let stage = NodeRef::<html::Div>::new();
    let tree_box = NodeRef::<html::Div>::new();
    let inspector_box = NodeRef::<html::Div>::new();
    let under_menu = NodeRef::<html::Div>::new();

    // --- Keeping changes in the mod ---
    // Local changes always are; Remote ones only with "Keep in the mod".
    let record = move |edit: Edit| {
        let copy = shown.get_untracked();
        let kept = project.with_value(Option::is_some)
            && (copy == GameCopy::Local || keep_remote.get_untracked());
        undo_stack.update_value(|u| {
            u.push(Step {
                copy,
                edit: edit.clone(),
                kept,
            });
            if u.len() > 300 {
                u.remove(0);
            }
        });
        redo_stack.update_value(Vec::clear);
        count_steps();
        let Some(id) = project.get_value() else {
            return;
        };
        if !kept {
            return;
        }
        spawn_local(async move {
            match ipc::live_record(&id, &edit).await {
                Ok(view) => edits.set(view),
                Err(e) => state.notify(e, true),
            }
        });
    };
    let target_of = |info: &Inspected| Target {
        scene: info.scene.clone(),
        path: info.path.clone(),
    };

    // --- The tree ---
    let load_children = move |id: i64| {
        spawn_local(async move {
            match ipc::live::<Vec<LiveNode>>("children", json!({ "id": id })).await {
                Ok(list) => children.update(|c| {
                    c.insert(id, list);
                }),
                Err(_) => {
                    expanded.update(|e| {
                        e.remove(&id);
                    });
                    children.update(|c| {
                        c.remove(&id);
                    });
                }
            }
        })
    };
    let load_scenes = move || {
        spawn_local(async move {
            let copy = shown.get_untracked();
            if let Ok(list) = ipc::live::<Vec<LiveScene>>("scenes", json!({})).await {
                if shown.get_untracked() != copy {
                    return;
                }
                // The room being edited starts open, like a Godot scene's root.
                if let Some(active) = list.iter().find(|s| s.active && !s.interface) {
                    let name = active.name.clone();
                    if auto_opened.with_value(|a| !a.contains(&name)) {
                        auto_opened.update_value(|a| {
                            a.insert(name.clone());
                        });
                        open_scenes.update(|o| {
                            o.insert(name);
                        });
                    }
                }
                scenes.set(list);
                for id in expanded.get_untracked() {
                    load_children(id);
                }
            }
        })
    };
    // What the tree, picture and inspector showed of a copy: gone with it.
    let clear_view = move || {
        frame.set(None);
        scenes.set(Vec::new());
        children.set(HashMap::new());
        expanded.set(HashSet::new());
        selected.set(None);
        selected_part.set(None);
        inspected.set(None);
        found.set(None);
        under.set(None);
        hovered.set(None);
        auto_opened.set_value(HashSet::new());
    };
    // The Local/Remote switch.
    let show = move |copy: GameCopy| {
        if shown.get_untracked() == copy {
            return;
        }
        ipc::show_copy(copy);
        shown.set(copy);
        clear_view();
        if ready.get_untracked() {
            load_scenes();
        }
    };
    let local_lost = move |problem: String| {
        local_on.set(false);
        rooms.set(None);
        if shown.get_untracked() == GameCopy::Local {
            clear_view();
        }
        opening.set(Opening::Failed(problem));
    };
    // The game closed: back to Local, as Godot does when the game stops.
    let remote_lost = move || {
        remote.set(None);
        status.set(LIVE_NOT_RUNNING.to_owned());
        if shown.get_untracked() == GameCopy::Remote {
            show(GameCopy::Local);
        }
    };
    // News from the game: scenes loaded, or a copy of it closed.
    Effect::new(move |_| {
        let (count, event) = state.live_event.get();
        if count == 0 {
            return;
        }
        match event.as_str() {
            "scenes" if ready.get_untracked() => load_scenes(),
            "closed" if remote.with_untracked(Option::is_some) => remote_lost(),
            "view-closed" if local_on.get_untracked() => local_lost(VIEW_CLOSED.to_owned()),
            _ => {}
        }
    });

    // The mod's kept changes, made by the editor's copy itself (it doesn't run the mod).
    let push_edits = move || {
        if !local_on.get_untracked() {
            return;
        }
        let list = edits.with_untracked(|v| v.edits.clone());
        spawn_local(async move {
            let result =
                ipc::live_on::<Value>(GameCopy::Local, "local-edits", json!({ "edits": list }))
                    .await;
            if let Err(e) = result
                && e != LOCAL_NOT_OPEN
            {
                state.notify(
                    format!("The editor's copy couldn't show your changes: {e}"),
                    true,
                );
            }
        });
    };
    Effect::new(move |_| {
        edits.track();
        push_edits();
    });

    // --- Rooms (in the editor's copy) ---
    let load_rooms = move || {
        spawn_local(async move {
            if let Ok(list) = ipc::live_on::<Vec<Room>>(GameCopy::Local, "rooms", json!({})).await {
                rooms.set(Some(list));
            }
            if let Ok(list) =
                ipc::live_on::<Vec<SaveSlot>>(GameCopy::Local, "saves", json!({})).await
            {
                saves.set(list);
            }
        })
    };
    let remember_tabs = move || {
        let list = room_tabs.get_untracked();
        tabs_key.with_value(|key| save_list(key, &list));
    };
    let frame_room = move || {
        spawn_local(async move {
            if let Err(e) = ipc::live_on::<Value>(GameCopy::Local, "view-frame", json!({})).await {
                state.notify(e, true);
            }
        })
    };
    let open_room = move |name: String| {
        if !room_tabs.with_untracked(|t| t.contains(&name)) {
            room_tabs.update(|t| t.push(name.clone()));
            remember_tabs();
        }
        show(GameCopy::Local);
        // The save chosen, or the last one played.
        let slot = save_slot
            .get_untracked()
            .or_else(|| saves.with_untracked(|s| s.first().map(|s| s.slot)));
        let Some(slot) = slot else {
            state.notify(
                "No save to open rooms with: play the game once (any save), then try again.",
                true,
            );
            return;
        };
        frame_when_in.set_value(Some((name.clone(), None)));
        spawn_local(async move {
            let args = json!({ "slot": slot, "scene": name, "gate": "" });
            if let Err(e) = ipc::live_on::<Value>(GameCopy::Local, "view-go", args).await {
                frame_when_in.set_value(None);
                state.notify(e, true);
            }
        });
    };
    let close_tab = move |name: String| {
        room_tabs.update(|t| t.retain(|n| *n != name));
        remember_tabs();
    };
    let title_screen = move || {
        show(GameCopy::Local);
        frame_when_in.set_value(None);
        spawn_local(async move {
            if let Err(e) = ipc::live_on::<Value>(GameCopy::Local, "view-title", json!({})).await {
                state.notify(e, true);
            }
        })
    };
    let to_player = move || {
        show(GameCopy::Local);
        frame_when_in.set_value(None);
        spawn_local(async move {
            if let Err(e) = ipc::local_to_player().await {
                state.notify(e, true);
            }
        })
    };
    // Where the camera was, before Frame room or Game camera, for Back.
    let remember_camera = move || {
        let at = local_at.get_untracked();
        if !at.gameplay {
            return;
        }
        camera_back.update_value(|b| {
            b.push(if at.free_camera {
                at.camera.clone()
            } else {
                None
            });
            if b.len() > 50 {
                b.remove(0);
            }
        });
        back_count.set(camera_back.with_value(Vec::len));
    };
    let frame_view = move || {
        remember_camera();
        frame_room();
    };
    let camera_go_back = move || {
        let mut popped = None;
        camera_back.update_value(|b| popped = b.pop());
        back_count.set(camera_back.with_value(Vec::len));
        let Some(previous) = popped else {
            return;
        };
        spawn_local(async move {
            let result = match previous {
                Some(c) if c.len() == 3 => {
                    ipc::live_on::<Value>(
                        GameCopy::Local,
                        "view-place",
                        json!({ "x": c[0], "y": c[1], "z": c[2] }),
                    )
                    .await
                }
                _ => {
                    ipc::live_on::<Value>(GameCopy::Local, "view-camera", json!({ "reset": true }))
                        .await
                }
            };
            if let Err(e) = result {
                state.notify(e, true);
            }
        });
    };
    // The game's own camera again (it follows the game, as when playing).
    let game_camera = move || {
        remember_camera();
        spawn_local(async move {
            if let Err(e) =
                ipc::live_on::<Value>(GameCopy::Local, "view-camera", json!({ "reset": true }))
                    .await
            {
                state.notify(e, true);
            }
        });
    };
    // Once a room opened from Rooms is in (and the game has settled), the whole room is shown.
    let arrived = move |at: &CopyState| {
        let Some((room, since)) = frame_when_in.get_value() else {
            return;
        };
        let here = at.scene.as_deref() == Some(room.as_str())
            && at.gameplay
            && at.state.as_deref() == Some("PLAYING");
        let now = js_sys::Date::now();
        match since {
            _ if !here => {}
            None => frame_when_in.set_value(Some((room, Some(now)))),
            Some(t) if now - t > 1200.0 => {
                frame_when_in.set_value(None);
                frame_room();
            }
            Some(_) => {}
        }
    };

    let scroll_to_selection = move || {
        request_animation_frame(move || {
            let (Some(tree), Some(id)) = (tree_box.get_untracked(), selected.get_untracked())
            else {
                return;
            };
            let Ok(Some(row)) = tree.query_selector(&format!("[data-id=\"{id}\"]")) else {
                return;
            };
            let Ok(row) = row.dyn_into::<web_sys::HtmlElement>() else {
                return;
            };
            let (top, height) = (row.offset_top(), row.offset_height());
            if top < tree.scroll_top() {
                tree.set_scroll_top(top - 8);
            } else if top + height > tree.scroll_top() + tree.client_height() {
                tree.set_scroll_top(top + height - tree.client_height() + 8);
            }
        });
    };

    // --- Selecting and inspecting ---
    let inspect = move |id: i64, reveal: bool| {
        spawn_local(async move {
            let result = ipc::live::<Inspected>(
                "inspect",
                json!({ "id": id, "all": show_all.get_untracked() }),
            )
            .await;
            if selected.get_untracked() != Some(id) {
                return;
            }
            match result {
                Ok(info) => {
                    inspect_error.set(None);
                    if reveal {
                        // Interface is shown under its canvas in the Interface group
                        // (without unfolding its whole scene); the rest in its scene.
                        let canvas = info.canvas.filter(|canvas| {
                            scenes.with_untracked(|list| {
                                list.iter()
                                    .filter(|s| s.interface)
                                    .any(|s| s.roots.iter().any(|r| r.id == *canvas))
                            })
                        });
                        let path = match canvas {
                            Some(canvas) => {
                                interface_open.set(true);
                                // From the canvas down (nothing to open if it's the canvas).
                                let from = info
                                    .ancestors
                                    .iter()
                                    .position(|a| *a == canvas)
                                    .unwrap_or(info.ancestors.len());
                                &info.ancestors[from..]
                            }
                            None => {
                                open_scenes.update(|s| {
                                    s.insert(info.scene.clone());
                                });
                                &info.ancestors[..]
                            }
                        };
                        for ancestor in path {
                            if !children.with_untracked(|c| c.contains_key(ancestor))
                                && let Ok(list) = ipc::live::<Vec<LiveNode>>(
                                    "children",
                                    json!({ "id": ancestor }),
                                )
                                .await
                            {
                                children.update(|c| {
                                    c.insert(*ancestor, list);
                                });
                            }
                            expanded.update(|e| {
                                e.insert(*ancestor);
                            });
                        }
                        scroll_to_selection();
                    }
                    if inspected.with_untracked(|i| i.as_ref() != Some(&info)) {
                        inspected.set(Some(info));
                    }
                }
                Err(e) => {
                    inspected.set(None);
                    inspect_error.set(Some(e));
                }
            }
        })
    };
    let select = move |id: Option<i64>, reveal: bool| {
        selected.set(id);
        selected_part.set(None);
        inspected.set(None);
        inspect_error.set(None);
        if let Some(id) = id {
            inspect(id, reveal);
        }
    };
    Effect::new(move |previous: Option<bool>| {
        let all = show_all.get();
        if previous.is_some()
            && let Some(id) = selected.get_untracked()
        {
            inspect(id, false);
        }
        all
    });

    // Whether the user is typing in the inspector (then don't refresh it under them).
    let editing = move || {
        let (Some(panel), Some(focused)) =
            (inspector_box.get_untracked(), document().active_element())
        else {
            return false;
        };
        let tag = focused.tag_name();
        panel.contains(Some(&focused)) && matches!(tag.as_str(), "INPUT" | "SELECT" | "TEXTAREA")
    };

    // --- Talking to the game: both copies, then pictures as fast as they come ---
    let alive = Arc::new(AtomicBool::new(true));
    OPEN_EDITORS.with(|n| n.set(n.get() + 1));
    {
        let alive = alive.clone();
        on_cleanup(move || {
            alive.store(false, Ordering::Relaxed);
            spawn_local(async {
                ipc::live_disconnect().await;
                // The editor's copy goes with the last editor (not between two mods).
                OPEN_EDITORS.with(|n| n.set(n.get().saturating_sub(1)));
                sleep(4000).await;
                if OPEN_EDITORS.with(Cell::get) == 0 {
                    ipc::stop_local_copy().await;
                }
            });
        });
    }
    // Set when a picture from Local fails: its state is looked at right away.
    let poke = Rc::new(Cell::new(false));
    spawn_local({
        let alive = alive.clone();
        let poke = poke.clone();
        async move {
            let mut last_refresh = 0.0;
            let mut last_status = 0.0;
            let mut last_remote = 0.0;
            while alive.load(Ordering::Relaxed) {
                if !active.get_untracked() {
                    sleep(300).await;
                    continue;
                }
                // The editor's copy (Local): started once, connected once it's up. If it
                // closes, it isn't started again on its own (it could keep failing): "Try
                // again" does.
                if poke.replace(false) || js_sys::Date::now() - last_status > 1000.0 {
                    last_status = js_sys::Date::now();
                    let result = ipc::local_status().await;
                    if !alive.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(s) = result {
                        if s.local != local_on.get_untracked() {
                            if s.local {
                                local_on.set(true);
                                opening.set(Opening::Idle);
                                if shown.get_untracked() == GameCopy::Local {
                                    clear_view();
                                    load_scenes();
                                }
                                push_edits();
                                load_rooms();
                            } else {
                                local_lost(VIEW_CLOSED.to_owned());
                            }
                        }
                        if let Some(at) = s.state {
                            arrived(&at);
                            // Another room: its objects (the game says so too, as it loads).
                            let moved = local_at.with_untracked(|a| a.scene != at.scene);
                            if local_at.get_untracked() != at {
                                local_at.set(at);
                            }
                            if moved && shown.get_untracked() == GameCopy::Local {
                                load_scenes();
                            }
                            if moved {
                                camera_back.set_value(Vec::new());
                                back_count.set(0);
                            }
                        }
                        // The player's view, framed in Local while they're in the same room.
                        let here = local_at.with_untracked(|a| a.scene.clone());
                        let wanted = s
                            .player
                            .as_ref()
                            .filter(|p| p.gameplay && p.scene.is_some() && p.scene == here)
                            .and_then(|p| p.camera.clone())
                            .filter(|c| c.len() == 3);
                        if s.local && wanted != player_sent.get_value() {
                            player_sent.set_value(wanted.clone());
                            let args = match &wanted {
                                Some(c) => json!({ "x": c[0], "y": c[1], "z": c[2] }),
                                None => json!({}),
                            };
                            spawn_local(async move {
                                let _ = ipc::live_on::<Value>(GameCopy::Local, "view-player", args)
                                    .await;
                            });
                        }
                        if !s.local {
                            let now = js_sys::Date::now();
                            match opening.get_untracked() {
                                Opening::Idle if !s.running => {
                                    opening.set(Opening::Starting(now));
                                    match ipc::start_local_copy().await {
                                        Ok(_) => {
                                            opening.set(Opening::Starting(js_sys::Date::now()))
                                        }
                                        Err(e) => opening.set(Opening::Failed(e)),
                                    }
                                }
                                // Running from before: it's connected to as soon as it can.
                                Opening::Idle => opening.set(Opening::Starting(now)),
                                Opening::Starting(since) if !s.running && now - since > 8000.0 => {
                                    opening.set(Opening::Failed(
                                        "The editor's copy of the game closed while opening (is Steam running?)."
                                            .to_owned(),
                                    ));
                                }
                                Opening::Starting(since) if now - since > OPENING_TIME => {
                                    opening.set(Opening::Failed(
                                        "The editor's copy of the game didn't open in time."
                                            .to_owned(),
                                    ));
                                }
                                _ => {}
                            }
                        }
                        if !s.remote && remote.with_untracked(Option::is_some) {
                            remote_lost();
                        }
                    }
                }
                // The played copy (Remote), while it runs.
                if remote.with_untracked(Option::is_none)
                    && js_sys::Date::now() - last_remote > 1500.0
                {
                    last_remote = js_sys::Date::now();
                    let result = ipc::live_connect(&profile.get_untracked()).await;
                    if !alive.load(Ordering::Relaxed) {
                        break;
                    }
                    match result {
                        Ok(hello) => {
                            remote.set(Some(hello));
                            status.set(String::new());
                            // Already showing Remote (waiting for the game): its objects.
                            if shown.get_untracked() == GameCopy::Remote {
                                clear_view();
                                load_scenes();
                            }
                        }
                        Err(e) => status.set(e),
                    }
                }
                // Keep the inspector's values fresh (things move in a game).
                let now = js_sys::Date::now();
                if now - last_refresh > 700.0 {
                    last_refresh = now;
                    if let Some(id) = selected.get_untracked()
                        && ready.get_untracked()
                        && !editing()
                        && drag.with_value(Option::is_none)
                        && picker.with_untracked(Option::is_none)
                    {
                        inspect(id, false);
                    }
                }
                sleep(100).await;
            }
        }
    });
    // The picture, on its own so nothing above holds it up: the game streams it, and each
    // one is asked for as soon as the last is shown (the newest the game drew meanwhile).
    spawn_local({
        let alive = alive.clone();
        let poke = poke.clone();
        async move {
            let mut shown_urls: Vec<String> = Vec::new();
            while alive.load(Ordering::Relaxed) {
                // Only while it's on screen; the tree and inspector work without.
                let showing =
                    active.get_untracked() && picture.get_untracked() && ready.get_untracked();
                if !showing {
                    sleep(100).await;
                    continue;
                }
                let width = view_box.get_untracked().map_or(960.0, |el| {
                    let r = el.get_bounding_client_rect();
                    let size = (r.width(), r.height());
                    if box_size.get_untracked() != size {
                        box_size.set(size);
                    }
                    r.width()
                });
                let wanted = (width * window().device_pixel_ratio())
                    .round()
                    .clamp(320.0, 1920.0) as u32;
                let copy = shown.get_untracked();
                let result = ipc::live_frame(copy, wanted, selected.get_untracked()).await;
                let stale = shown.get_untracked() != copy;
                if !alive.load(Ordering::Relaxed) || stale {
                    if let Ok((_, url)) = result {
                        let _ = web_sys::Url::revoke_object_url(&url);
                    }
                    if stale {
                        continue;
                    }
                    break;
                }
                match result {
                    Ok((header, url)) => {
                        frame.set(Some(Frame {
                            url: url.clone(),
                            header,
                        }));
                        shown_urls.push(url);
                        // The picture before the one on screen is no longer needed.
                        while shown_urls.len() > 2 {
                            let _ = web_sys::Url::revoke_object_url(&shown_urls.remove(0));
                        }
                    }
                    // The copy closed: the loop above notices which (and says so).
                    Err(e)
                        if copy == GameCopy::Local
                            && (e == LOCAL_NOT_OPEN || e == LIVE_NOT_RUNNING) =>
                    {
                        poke.set(true);
                        sleep(200).await;
                    }
                    Err(e) if e == LIVE_NOT_RUNNING => remote_lost(),
                    Err(e) => {
                        status.set(e);
                        sleep(800).await;
                    }
                }
            }
            for url in shown_urls {
                let _ = web_sys::Url::revoke_object_url(&url);
            }
        }
    });

    // --- Changing things ---
    let set_member = move |slot: Slot, member: LiveMember, value: Value| {
        let Some(info) = inspected.get_untracked() else {
            return;
        };
        spawn_local(async move {
            let result = ipc::live::<Value>(
                "set",
                json!({ "id": info.id, "type": slot.full, "index": slot.index, "member": member.name, "value": value }),
            )
            .await;
            match result {
                Ok(now) => {
                    inspected.update(|i| {
                        if let Some(i) = i
                            && let Some(c) = i
                                .components
                                .iter_mut()
                                .find(|c| c.full == slot.full && c.index == slot.index)
                            && let Some(m) = c.members.iter_mut().find(|m| m.name == member.name)
                        {
                            m.value = now.clone();
                        }
                    });
                    record(Edit::Set {
                        target: target_of(&info),
                        component: slot.full,
                        index: slot.index,
                        component_public: slot.public,
                        member: member.name,
                        member_public: member.public,
                        value_kind: member.kind,
                        value_type: member.type_name,
                        value_type_public: member.type_public,
                        value: now,
                        before: member.value,
                        keep: false,
                    });
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let set_enabled = move |slot: Slot, enabled: bool, before: bool| {
        let Some(info) = inspected.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match ipc::live::<bool>(
                "enable",
                json!({ "id": info.id, "type": slot.full, "index": slot.index, "enabled": enabled }),
            )
            .await
            {
                Ok(now) => {
                    inspect(info.id, false);
                    if now != before {
                        record(Edit::Enable {
                            target: target_of(&info),
                            component: slot.full,
                            index: slot.index,
                            component_public: slot.public,
                            enabled: now,
                            before,
                        });
                    }
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    // Updates a node's "shown" flag wherever the tree has it.
    let patch_node = move |id: i64, active: bool| {
        let fix = |list: &mut Vec<LiveNode>| {
            for n in list.iter_mut().filter(|n| n.id == id) {
                n.active = active;
            }
        };
        children.update(|c| c.values_mut().for_each(fix));
        scenes.update(|s| s.iter_mut().for_each(|scene| fix(&mut scene.roots)));
    };
    let set_active = move |id: i64, active: bool, before: bool| {
        spawn_local(async move {
            match ipc::live::<bool>("activate", json!({ "id": id, "active": active })).await {
                Ok(now) => {
                    patch_node(id, now);
                    let info = match inspected.get_untracked().filter(|i| i.id == id) {
                        Some(info) => Some(info),
                        None => ipc::live::<Inspected>("inspect", json!({ "id": id }))
                            .await
                            .ok(),
                    };
                    if selected.get_untracked() == Some(id) {
                        inspect(id, false);
                    }
                    if let Some(info) = info
                        && now != before
                    {
                        record(Edit::Active {
                            target: target_of(&info),
                            active: now,
                            before,
                        });
                    }
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let refresh_parent = move |info: &Inspected| match info.ancestors.last() {
        Some(parent) => load_children(*parent),
        None => load_scenes(),
    };
    let add = move |kind: &'static str| {
        adding.set(false);
        let parent = if kind == "canvas" {
            None
        } else {
            inspected.get_untracked()
        };
        spawn_local(async move {
            let args = match &parent {
                Some(p) => json!({ "kind": kind, "parent": p.id }),
                None => json!({ "kind": kind }),
            };
            match ipc::live::<LiveNode>("create", args).await {
                Ok(node) => {
                    record(Edit::Create {
                        parent: parent.as_ref().map(target_of),
                        element: kind.to_owned(),
                        name: node.name.clone(),
                        made: Target {
                            scene: node.scene.clone().unwrap_or_default(),
                            path: node.path.clone().unwrap_or_default(),
                        },
                    });
                    match &parent {
                        Some(p) => {
                            expanded.update(|e| {
                                e.insert(p.id);
                            });
                            load_children(p.id);
                        }
                        None => load_scenes(),
                    }
                    select(Some(node.id), true);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let delete = move |info: Inspected| {
        spawn_local(async move {
            match ipc::live::<Value>("delete", json!({ "id": info.id })).await {
                Ok(_) => {
                    if let Some(id) = project.get_value() {
                        match ipc::live_forget_object(&id, &target_of(&info)).await {
                            Ok(view) => edits.set(view),
                            Err(e) => state.notify(e, true),
                        }
                    }
                    select(None, false);
                    refresh_parent(&info);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let rename = move |info: Inspected, name: String| {
        if name.trim().is_empty() || name == info.name {
            return;
        }
        spawn_local(async move {
            match ipc::live::<LiveNode>("rename", json!({ "id": info.id, "name": name })).await {
                Ok(node) => {
                    if let Some(id) = project.get_value() {
                        let to = node.path.clone().unwrap_or_default();
                        match ipc::live_renamed(&id, &target_of(&info), &to, &node.name).await {
                            Ok(view) => edits.set(view),
                            Err(e) => state.notify(e, true),
                        }
                    }
                    refresh_parent(&info);
                    inspect(info.id, false);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let set_speed = move |scale: f64| {
        spawn_local(async move {
            if let Err(e) = ipc::live::<f64>("time", json!({ "scale": scale })).await {
                state.notify(e, true);
            }
        })
    };
    let search = move || {
        let text = query.get_untracked();
        if text.trim().is_empty() {
            found.set(None);
            return;
        }
        spawn_local(async move {
            match ipc::live::<Vec<LiveFound>>("find", json!({ "query": text.trim() })).await {
                Ok(list) => found.set(Some(list)),
                Err(e) => state.notify(e, true),
            }
        });
    };

    // --- Undo and redo ---
    // A step made again backwards (undo) or forwards (redo), in the copy it was made in; what
    // the mod keeps follows.
    let replay = move |step: Step, backwards: bool| {
        spawn_local(async move {
            let outcome: Result<Option<Edit>, String> = match (&step.edit, backwards) {
                (Edit::Create { .. }, false) => recreate(step.copy, &step.edit).await.map(Some),
                // Taking a new element back deletes it.
                (Edit::Create { .. }, true) => {
                    apply_change(step.copy, &step.edit).await.map(|_| None)
                }
                _ => {
                    let edit = if backwards {
                        inverse(&step.edit)
                    } else {
                        step.edit.clone()
                    };
                    match apply_change(step.copy, &edit).await {
                        Ok(true) => Ok(Some(edit)),
                        Ok(false) => {
                            Err("its object isn't in the game right now (another room?)."
                                .to_owned())
                        }
                        Err(e) => Err(e),
                    }
                }
            };
            match outcome {
                Ok(done) => {
                    if step.kept
                        && let Some(id) = project.get_value()
                    {
                        let view = match (&step.edit, backwards, done) {
                            (Edit::Create { made, .. }, true, _) => {
                                Some(ipc::live_forget_object(&id, made).await)
                            }
                            (_, _, Some(edit)) => Some(ipc::live_record(&id, &edit).await),
                            _ => None,
                        };
                        match view {
                            Some(Ok(view)) => edits.set(view),
                            Some(Err(e)) => state.notify(e, true),
                            None => {}
                        }
                    }
                    if shown.get_untracked() == step.copy {
                        load_scenes();
                        if let Some(id) = selected.get_untracked() {
                            inspect(id, false);
                        }
                    }
                }
                Err(e) => state.notify(
                    format!("Couldn't {}: {e}", if backwards { "undo" } else { "redo" }),
                    true,
                ),
            }
        });
    };
    let undo = move || {
        let mut popped = None;
        undo_stack.update_value(|u| popped = u.pop());
        let Some(step) = popped else {
            return;
        };
        redo_stack.update_value(|r| r.push(step.clone()));
        count_steps();
        replay(step, true);
    };
    let redo = move || {
        let mut popped = None;
        redo_stack.update_value(|r| popped = r.pop());
        let Some(step) = popped else {
            return;
        };
        undo_stack.update_value(|u| u.push(step.clone()));
        count_steps();
        replay(step, false);
    };
    let step_title = move |redoing: bool| {
        steps.track();
        let stack = if redoing { redo_stack } else { undo_stack };
        stack
            .with_value(|s| s.last().map(|step| describe(&step.edit)))
            .map_or_else(
                || {
                    if redoing {
                        "Nothing to redo"
                    } else {
                        "Nothing to undo"
                    }
                    .to_owned()
                },
                |(object, what)| {
                    format!(
                        "{} {object}: {what} ({})",
                        if redoing { "Redo" } else { "Undo" },
                        if redoing { "Ctrl+Shift+Z" } else { "Ctrl+Z" }
                    )
                },
            )
    };
    // Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y, where the live editor is in use (never while typing,
    // nor in the code editor: they have their own undo).
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        if !active.get_untracked() || !(ev.ctrl_key() || ev.meta_key()) || ev.alt_key() {
            return;
        }
        let redoing = match ev.key().to_lowercase().as_str() {
            "z" => ev.shift_key(),
            "y" => true,
            _ => return,
        };
        let focused = document().active_element();
        if let Some(el) = &focused {
            let tag = el.tag_name();
            if matches!(tag.as_str(), "INPUT" | "TEXTAREA" | "SELECT")
                || el.closest(".cm-editor").ok().flatten().is_some()
            {
                return;
            }
        }
        let in_editor = focused
            .and_then(|el| el.closest(".live-tree, .live-inspector").ok().flatten())
            .is_some();
        if !picture.get_untracked() && !in_editor {
            return;
        }
        ev.prevent_default();
        if redoing {
            redo();
        } else {
            undo();
        }
    });
    on_cleanup(move || keys.remove());

    // The original value of what's changed on an object (the mod's kept changes know the
    // game's own; then this session's first change), for the inspector's revert icons.
    let originals_for = move |info: &Inspected| -> HashMap<(String, u32, String), Value> {
        let here = target_of(info);
        let copy = shown.get_untracked();
        let mut map = HashMap::new();
        steps.track();
        undo_stack.with_value(|u| {
            for step in u.iter().filter(|s| s.copy == copy) {
                if let Edit::Set {
                    target,
                    component,
                    index,
                    member,
                    before,
                    ..
                } = &step.edit
                    && *target == here
                {
                    map.entry((component.clone(), *index, member.clone()))
                        .or_insert_with(|| before.clone());
                }
            }
        });
        edits.with(|v| {
            for e in &v.edits {
                if let Edit::Set {
                    target,
                    component,
                    index,
                    member,
                    before,
                    ..
                } = e
                    && *target == here
                {
                    map.insert((component.clone(), *index, member.clone()), before.clone());
                }
            }
        });
        map
    };

    // --- Scripts: attached ones (the mod's), and the game's (as outlines) ---
    let attach_script = move || {
        let (Some(id), Some(info)) = (project.get_value(), inspected.get_untracked()) else {
            state.notify("Select a node first, in the tree or the picture.", true);
            return;
        };
        spawn_local(async move {
            match ipc::live_attach(&id, &target_of(&info), &info.name).await {
                Ok(done) => {
                    edits.set(done.view);
                    state.notify(
                        format!(
                            "Attached {} to {}. It runs on it in the game (Test in game); Local shows the game without your mod's code, as Godot's editor doesn't run scripts.",
                            done.path, info.name
                        ),
                        false,
                    );
                    if let Some(open) = open_file {
                        open.run(done.path);
                    }
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let detach_script = move |index: usize| {
        let Some(id) = project.get_value() else {
            return;
        };
        spawn_local(async move {
            match ipc::live_forget(&id, index).await {
                Ok(view) => edits.set(view),
                Err(e) => state.notify(e, true),
            }
        });
    };
    let show_outline = move |id: i64, object: String, scripts: Vec<GodotScript>| {
        outline.set(Some(OutlineView {
            object,
            scripts: scripts.iter().map(|s| (s.name.clone(), None)).collect(),
        }));
        for (n, script) in scripts.into_iter().enumerate() {
            spawn_local(async move {
                let result = ipc::live::<ScriptOutline>(
                    "script-outline",
                    json!({ "id": id, "type": script.full, "index": script.index }),
                )
                .await;
                outline.update(|o| {
                    if let Some(o) = o
                        && let Some(slot) = o.scripts.get_mut(n)
                    {
                        slot.1 = Some(result);
                    }
                });
            });
        }
    };
    // The script icon in the tree: the attached script's file, else the game's scripts.
    let open_script = move |id: i64, object: String, here: Target, scripts: Vec<GodotScript>| {
        let attached = edits.with_untracked(|v| {
            v.edits.iter().find_map(|e| match e {
                Edit::Attach { target, script, .. } if *target == here => Some(script.clone()),
                _ => None,
            })
        });
        if let (Some(path), Some(open)) = (attached, open_file) {
            open.run(path);
            return;
        }
        if !scripts.is_empty() {
            show_outline(id, object, scripts);
        }
    };
    let copy_hook = move |class: String, method: String, after: bool| {
        let code = hook_code(language, &class, &method, after);
        spawn_local(async move {
            match ipc::copy_text(&code).await {
                Ok(()) => state.notify("Hook copied: paste it into your script.", false),
                Err(e) => state.notify(e, true),
            }
        })
    };
    // Objects with a script of the mod attached (the tree shows a script icon on them).
    let attached_at = Memo::new(move |_| {
        edits.with(|v| {
            v.edits
                .iter()
                .filter_map(|e| match e {
                    Edit::Attach { target, .. } => {
                        Some((target.scene.clone(), target.path.clone()))
                    }
                    _ => None,
                })
                .collect::<HashSet<_>>()
        })
    });

    // --- Asset picker (sprites, fonts…) ---
    let load_assets = move || {
        let Some(p) = picker.get_untracked() else {
            return;
        };
        let text = picker_query.get_untracked();
        spawn_local(async move {
            let list = ipc::live::<Vec<String>>(
                "assets",
                json!({ "type": p.member.type_name, "query": text }),
            )
            .await;
            picker_items.set(Some(list));
        });
    };
    let open_picker = move |slot: Slot, member: LiveMember| {
        picker_query.set(String::new());
        picker_items.set(None);
        picker.set(Some(Picker { slot, member }));
        load_assets();
    };
    let choose_asset = move |name: Option<String>| {
        if let Some(p) = picker.get_untracked() {
            set_member(
                p.slot,
                p.member,
                name.map_or(Value::Null, |n| json!({ "name": n })),
            );
        }
        picker.set(None);
    };

    // --- The game picture: click to select, drag to move ---
    let fit = Memo::new(move |_| {
        let (bw, bh) = box_size.get();
        frame.with(|f| {
            f.as_ref().map(|f| {
                let sw = f.header.screen.first().copied().unwrap_or(1920.0).max(1.0);
                let sh = f.header.screen.get(1).copied().unwrap_or(1080.0).max(1.0);
                let scale = ((bw - 24.0) / sw).min((bh - 24.0) / sh).max(0.05);
                (sw * scale, sh * scale, scale)
            })
        })
    });
    let stage_point = move |ev: &MouseEvent| {
        let r = stage.get_untracked()?.get_bounding_client_rect();
        Some((
            f64::from(ev.client_x()) - r.left(),
            f64::from(ev.client_y()) - r.top(),
            r.width(),
            r.height(),
        ))
    };
    let pick = move |x: f64, y: f64| {
        // Clicking the same spot again picks what's underneath.
        let again = last_click
            .get_value()
            .is_some_and(|(px, py)| (px - x).abs() < 0.004 && (py - y).abs() < 0.004);
        last_click.set_value(Some((x, y)));
        spawn_local(async move {
            match ipc::live::<Vec<LiveFound>>("pick", json!({ "x": x, "y": y })).await {
                Ok(list) if list.is_empty() => select(None, false),
                Ok(list) => {
                    // Show the tree, where the pick is revealed.
                    found.set(None);
                    let current = selected.get_untracked();
                    let at = if again {
                        list.iter()
                            .position(|f| Some(f.id) == current)
                            .map_or(0, |i| (i + 1) % list.len())
                    } else {
                        0
                    };
                    select(Some(list[at].id), true);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    // Right-click: a list of everything under the pointer, for things stacked on
    // top of each other (hover one to see its outline, click to select it).
    let close_under = move || {
        under.set(None);
        hovered.set(None);
    };
    let open_under = move |ev: MouseEvent| {
        ev.prevent_default();
        if !ready.get_untracked() {
            return;
        }
        let Some((x, y, w, h)) = stage_point(&ev) else {
            return;
        };
        let at = (f64::from(ev.client_x()), f64::from(ev.client_y()));
        let (x, y) = ((x / w).clamp(0.0, 1.0), (y / h).clamp(0.0, 1.0));
        under.set(Some(Under { at, items: None }));
        hovered.set(None);
        request_animation_frame(move || {
            if let Some(menu) = under_menu.get_untracked() {
                let _ = menu.focus();
            }
        });
        spawn_local(async move {
            let result = ipc::live::<Vec<LiveFound>>("pick", json!({ "x": x, "y": y })).await;
            if under.with_untracked(|u| u.as_ref().is_none_or(|u| u.at != at)) {
                return;
            }
            match result {
                Ok(list) => under.update(|u| {
                    if let Some(u) = u {
                        u.items = Some(list);
                    }
                }),
                Err(e) => {
                    close_under();
                    state.notify(e, true);
                }
            }
        });
    };
    // The list stays put while its items arrive (and keeps the keyboard focus).
    let under_at = Memo::new(move |_| under.with(|u| u.as_ref().map(|u| u.at)));
    let choose_under = move |id: i64| {
        close_under();
        found.set(None);
        select(Some(id), true);
    };
    // Arrow keys go through the list.
    let step_under = move |forward: bool| {
        let Some(menu) = under_menu.get_untracked() else {
            return;
        };
        let is_item = |el: &web_sys::Element| el.matches(".under-item").unwrap_or(false);
        let next = |el: &web_sys::Element| {
            if forward {
                el.next_element_sibling()
            } else {
                el.previous_element_sibling()
            }
        };
        let list = menu.query_selector(".under-list").ok().flatten();
        let focused = document()
            .active_element()
            .filter(|el| is_item(el) && menu.contains(Some(el)));
        let mut candidate = match (&focused, &list) {
            (Some(el), _) => next(el),
            (None, Some(list)) if forward => list.first_element_child(),
            (None, Some(list)) => list.last_element_child(),
            (None, None) => None,
        };
        while let Some(el) = candidate {
            if is_item(&el) {
                if let Ok(el) = el.dyn_into::<web_sys::HtmlElement>() {
                    let _ = el.focus();
                }
                return;
            }
            candidate = next(&el);
        }
    };
    let finish_drag = move |d: Drag| {
        let (Some(result), Some(before), Some(info)) =
            (d.result, d.before, inspected.get_untracked())
        else {
            return;
        };
        let value_type = if result.kind == "vector2" {
            "UnityEngine.Vector2"
        } else {
            "UnityEngine.Vector3"
        };
        record(Edit::Set {
            target: target_of(&info),
            component: result.type_name,
            index: 0,
            component_public: true,
            member: result.member,
            member_public: true,
            value_kind: result.kind,
            value_type: value_type.to_owned(),
            value_type_public: true,
            value: result.value,
            before,
            keep: false,
        });
        inspect(info.id, false);
    };
    // Sends the drag to the game, one move at a time.
    let pump = move || {
        if drag.with_value(|d| d.as_ref().is_none_or(|d| d.in_flight)) {
            return;
        }
        drag.update_value(|d| {
            if let Some(d) = d {
                d.in_flight = true;
            }
        });
        spawn_local(async move {
            loop {
                let Some(Some(d)) = drag.try_get_value() else {
                    return;
                };
                let (dx, dy) = d.pending;
                if dx == 0.0 && dy == 0.0 {
                    if d.ended {
                        drag.set_value(None);
                        finish_drag(d);
                    } else {
                        drag.update_value(|d| {
                            if let Some(d) = d {
                                d.in_flight = false;
                            }
                        });
                    }
                    return;
                }
                drag.update_value(|d| {
                    if let Some(d) = d {
                        d.pending = (0.0, 0.0);
                    }
                });
                let Some(id) = selected.get_untracked() else {
                    drag.set_value(None);
                    return;
                };
                match ipc::live::<LiveMoved>("move", json!({ "id": id, "dx": dx, "dy": dy })).await
                {
                    Ok(moved) => drag.update_value(|d| {
                        if let Some(d) = d {
                            if d.before.is_none() {
                                d.before = Some(moved.before.clone());
                            }
                            d.result = Some(moved);
                        }
                    }),
                    Err(e) => {
                        state.notify(e, true);
                        drag.set_value(None);
                        return;
                    }
                }
            }
        });
    };
    // The editing copy's camera: moves go one at a time, the ones made meanwhile together.
    let camera_pump = move || {
        if camera_busy.get_value() {
            return;
        }
        camera_busy.set_value(true);
        spawn_local(async move {
            while let Some(m) = camera_pending.try_get_value().flatten() {
                camera_pending.set_value(None);
                let args =
                    json!({ "dx": m.dx, "dy": m.dy, "zoom": m.zoom, "fx": m.fx, "fy": m.fy });
                if let Err(e) = ipc::live::<Value>("view-camera", args).await {
                    state.notify(e, true);
                    let _ = camera_pending.try_update_value(|p| *p = None);
                    break;
                }
            }
            let _ = camera_busy.try_update_value(|b| *b = false);
        });
    };
    let move_camera = move |dx: f64, dy: f64, zoom: f64, fx: f64, fy: f64| {
        camera_pending.update_value(|pending| {
            let m = pending.get_or_insert(CameraMove {
                dx: 0.0,
                dy: 0.0,
                zoom: 1.0,
                fx,
                fy,
            });
            m.dx += dx;
            m.dy += dy;
            m.zoom *= zoom;
            m.fx = fx;
            m.fy = fy;
        });
        camera_pump();
    };
    // Scrolling zooms the editor's copy around the pointer.
    let wheel = move |ev: WheelEvent| {
        if shown.get_untracked() != GameCopy::Local || !local_on.get_untracked() {
            return;
        }
        ev.prevent_default();
        let Some((x, y, w, h)) = stage_point(&ev) else {
            return;
        };
        // Pixels (most mice and touchpads) or lines.
        let notches = ev.delta_y() / if ev.delta_mode() == 0 { 100.0 } else { 3.0 };
        let zoom = 1.15f64.powf(-notches.clamp(-6.0, 6.0));
        move_camera(
            0.0,
            0.0,
            zoom,
            (x / w).clamp(0.0, 1.0),
            (y / h).clamp(0.0, 1.0),
        );
    };
    let pointer_down = move |ev: PointerEvent| {
        let editing = shown.get_untracked() == GameCopy::Local;
        let middle = ev.button() == 1;
        if (ev.button() != 0 && !(middle && editing)) || !ready.get_untracked() {
            return;
        }
        let Some((x, y, w, h)) = stage_point(&ev) else {
            return;
        };
        ev.prevent_default();
        if let Some(el) = stage.get_untracked() {
            let _ = el.set_pointer_capture(ev.pointer_id());
        }
        let (screen_w, inside) = frame.with_untracked(|f| {
            let Some(f) = f else {
                return (w, false);
            };
            let screen_w = f.header.screen.first().copied().unwrap_or(w);
            let scale = w / screen_w;
            let inside = f.header.selection.as_ref().is_some_and(|s| {
                s.len() == 4
                    && x >= s[0] * scale
                    && x <= (s[0] + s[2]) * scale
                    && y >= s[1] * scale
                    && y <= (s[1] + s[3]) * scale
            });
            (screen_w, inside)
        });
        let _ = h;
        let moving = !middle
            && selected.get_untracked().is_some()
            && (tool.get_untracked() == Tool::Move || inside);
        drag.set_value(Some(Drag {
            start: (x, y),
            last: (x, y),
            scale: screen_w / w.max(1.0),
            moving,
            // In the editor's copy, dragging anything else looks around.
            panning: editing && !moving && (middle || tool.get_untracked() == Tool::Select),
            middle,
            ..Drag::default()
        }));
    };
    let pointer_move = move |ev: PointerEvent| {
        let Some(mut d) = drag.get_value() else {
            return;
        };
        let Some((x, y, w, h)) = stage_point(&ev) else {
            return;
        };
        if !d.moved && (x - d.start.0).hypot(y - d.start.1) > 3.0 {
            d.moved = true;
        }
        if d.moved && d.panning {
            move_camera(
                (x - d.last.0) / w.max(1.0),
                (y - d.last.1) / h.max(1.0),
                1.0,
                0.5,
                0.5,
            );
        }
        if d.moved && d.moving {
            d.pending.0 += (x - d.last.0) * d.scale;
            d.pending.1 += (y - d.last.1) * d.scale;
        }
        d.last = (x, y);
        let send = d.moved && d.moving;
        drag.set_value(Some(d));
        if send {
            pump();
        }
    };
    let pointer_up = move |ev: PointerEvent| {
        let Some(d) = drag.get_value() else {
            return;
        };
        if !d.moved {
            drag.set_value(None);
            if !d.middle
                && let Some((x, y, w, h)) = stage_point(&ev)
            {
                pick((x / w).clamp(0.0, 1.0), (y / h).clamp(0.0, 1.0));
            }
            return;
        }
        if !d.moving {
            drag.set_value(None);
            return;
        }
        drag.update_value(|d| {
            if let Some(d) = d {
                d.ended = true;
            }
        });
        pump();
    };

    // --- Tree rows ---
    let rows = Memo::new(move |_| {
        /// A node's segment of a path: its name escaped, and "#n" when siblings share it.
        fn segment(node: &LiveNode, siblings: &[LiveNode]) -> String {
            let name = node
                .name
                .replace('\\', "\\\\")
                .replace('/', "\\/")
                .replace('#', "\\#");
            let same: Vec<&LiveNode> = siblings.iter().filter(|s| s.name == node.name).collect();
            match same.iter().position(|s| s.id == node.id) {
                Some(n) if same.len() > 1 => format!("{name}#{n}"),
                _ => name,
            }
        }
        #[allow(clippy::too_many_arguments)]
        fn push(
            out: &mut Vec<Row>,
            node: &LiveNode,
            scene: &str,
            path: String,
            depth: usize,
            interface: bool,
            open: &HashSet<i64>,
            kids: &HashMap<i64, Vec<LiveNode>>,
        ) {
            let is_open = open.contains(&node.id);
            out.push(Row::Node {
                node: node.clone(),
                depth,
                open: is_open,
                interface,
                scene: scene.to_owned(),
                path: path.clone(),
            });
            if !is_open {
                return;
            }
            // Its parts first, as Godot lists a body's CollisionShape2D, then its children.
            for part in &node.godot.parts {
                out.push(Row::Part {
                    id: node.id,
                    part: part.clone(),
                    depth: depth + 1,
                    interface,
                });
            }
            if let Some(list) = kids.get(&node.id) {
                for child in list {
                    let child_path = format!("{path}/{}", segment(child, list));
                    push(
                        out,
                        child,
                        scene,
                        child_path,
                        depth + 1,
                        interface,
                        open,
                        kids,
                    );
                }
            }
        }
        let open = expanded.get();
        let open_scenes = open_scenes.get();
        let interface_open = interface_open.get();
        let mut out = Vec::new();
        children.with(|kids| {
            scenes.with(|list| {
                for scene in list {
                    let is_open = if scene.interface {
                        interface_open
                    } else {
                        open_scenes.contains(&scene.name)
                    };
                    out.push(Row::Scene {
                        name: scene.name.clone(),
                        active: scene.active,
                        interface: scene.interface,
                        count: scene.roots.len(),
                        open: is_open,
                    });
                    if is_open {
                        for root in &scene.roots {
                            // The Interface group's canvases say where they are themselves.
                            let (in_scene, path) = match (&root.scene, &root.path) {
                                (Some(s), Some(p)) => (s.clone(), p.clone()),
                                _ => (scene.name.clone(), segment(root, &scene.roots)),
                            };
                            push(
                                &mut out,
                                root,
                                &in_scene,
                                path,
                                0,
                                scene.interface,
                                &open,
                                kids,
                            );
                        }
                    }
                }
            })
        });
        out
    });
    let row_key = |row: &Row| match row {
        Row::Scene {
            name,
            interface,
            open,
            count,
            ..
        } => format!("s{interface}:{name}:{open}:{count}"),
        Row::Node {
            node,
            open,
            depth,
            interface,
            scene,
            path,
        } => format!(
            "n{interface}:{scene}:{path}:{}:{}:{}:{}:{}:{}:{}:{}:{depth}",
            node.id,
            node.name,
            node.active,
            node.visible,
            node.kids,
            open,
            node.godot.type_name,
            node.godot.parts.len() + node.godot.scripts.len() * 1000
        ),
        Row::Part {
            id,
            part,
            depth,
            interface,
        } => format!(
            "p{interface}:{id}:{}:{}:{:?}:{depth}",
            part.full, part.index, part.enabled
        ),
    };
    let toggle_section = move |name: String, interface: bool| {
        let opening = if interface {
            interface_open.update(|o| *o = !*o);
            interface_open.get_untracked()
        } else {
            let opening = !open_scenes.with_untracked(|s| s.contains(&name));
            open_scenes.update(|s| {
                if opening {
                    s.insert(name);
                } else {
                    s.remove(&name);
                }
            });
            opening
        };
        // What's there now: canvases and objects come and go while the game runs.
        if opening {
            load_scenes();
        }
    };
    let toggle_node = move |id: i64| {
        let open = expanded.with_untracked(|e| e.contains(&id));
        expanded.update(|e| {
            if open {
                e.remove(&id);
            } else {
                e.insert(id);
            }
        });
        if !open {
            load_children(id);
        }
    };

    // --- Inspector ---
    // `take`: the part of the value a Godot property shows (Position is a 3D position's
    // x and y…); a change puts it back into the whole value.
    let member_editor = move |slot: Slot, member: LiveMember, take: Take| -> AnyView {
        let original = member.clone();
        let member = take.project(&member);
        let readonly = member.readonly;
        let kind = member.kind.clone();
        let commit = {
            let slot = slot.clone();
            Callback::new(move |value: Value| {
                let whole = take.merge(&original.value, value);
                set_member(slot.clone(), original.clone(), whole);
            })
        };
        if let Some(error) = &member.error {
            return view! { <span class="insp-error" title=error.clone()>"Can't read this"</span> }
                .into_any();
        }
        match kind.as_str() {
            "bool" => {
                let on = member.value.as_bool().unwrap_or(false);
                view! {
                    <input
                        type="checkbox"
                        class="insp-check"
                        prop:checked=on
                        disabled=readonly
                        on:change=move |ev| commit.run(json!(event_target_checked(&ev)))
                    />
                }
                .into_any()
            }
            "int" | "float" => {
                let whole = kind == "int";
                let shown = member.value.as_f64().map(number_text).unwrap_or_default();
                view! {
                    <input
                        class="input tiny"
                        type="number"
                        step=if whole { "1" } else { "any" }
                        prop:value=shown
                        disabled=readonly
                        on:change=move |ev| {
                            if let Ok(x) = event_target_value(&ev).trim().parse::<f64>() {
                                commit.run(if whole { json!(x.round() as i64) } else { json!(x) });
                            }
                        }
                    />
                }
                .into_any()
            }
            "string" => {
                let text = member.value.as_str().unwrap_or_default().to_owned();
                if text.contains('\n') || text.chars().count() > 48 {
                    view! {
                        <textarea
                            class="input tiny"
                            rows="3"
                            prop:value=text
                            disabled=readonly
                            on:change=move |ev| commit.run(json!(event_target_value(&ev)))
                        ></textarea>
                    }
                    .into_any()
                } else {
                    view! {
                        <input
                            class="input tiny"
                            type="text"
                            prop:value=text
                            disabled=readonly
                            on:change=move |ev| commit.run(json!(event_target_value(&ev)))
                        />
                    }
                    .into_any()
                }
            }
            "enum" => {
                let current = member.value.as_str().unwrap_or_default().to_owned();
                let mut options = member.options.clone();
                if !current.is_empty() && !options.contains(&current) {
                    options.insert(0, current.clone());
                }
                view! {
                    <select
                        class="select tiny"
                        disabled=readonly
                        on:change=move |ev| commit.run(json!(event_target_value(&ev)))
                    >
                        {options
                            .into_iter()
                            .map(|o| {
                                let chosen = o == current;
                                view! { <option value=o.clone() selected=chosen>{pretty(&o)}</option> }
                            })
                            .collect_view()}
                    </select>
                }
                    .into_any()
            }
            "vector2" | "vector3" | "vector4" | "vector2i" | "vector3i" | "rect" | "rotation" => {
                let labels: &[&str] = match kind.as_str() {
                    "vector2" | "vector2i" => &["X", "Y"],
                    "vector4" => &["X", "Y", "Z", "W"],
                    "rect" => &["X", "Y", "W", "H"],
                    _ => &["X", "Y", "Z"],
                };
                let whole = kind.ends_with('i');
                let mut values = numbers(&member.value);
                values.resize(labels.len(), 0.0);
                let values = StoredValue::new(values);
                view! {
                    <div class="vec">
                        {labels
                            .iter()
                            .enumerate()
                            .map(|(i, label)| {
                                view! {
                                    <label class="vec-part">
                                        <span>{*label}</span>
                                        <input
                                            class="input tiny"
                                            type="number"
                                            step=if whole { "1" } else { "any" }
                                            prop:value=number_text(values.with_value(|v| v[i]))
                                            disabled=readonly
                                            on:change=move |ev| {
                                                if let Ok(x) = event_target_value(&ev).trim().parse::<f64>() {
                                                    let mut all = values.get_value();
                                                    all[i] = if whole { x.round() } else { x };
                                                    values.set_value(all.clone());
                                                    commit.run(json!(all));
                                                }
                                            }
                                        />
                                    </label>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                    .into_any()
            }
            "color" => {
                let mut rgba = numbers(&member.value);
                rgba.resize(4, 1.0);
                let rgba = StoredValue::new(rgba);
                view! {
                    <div class="color-edit">
                        <input
                            type="color"
                            class="color-swatch"
                            prop:value=hex_color(&rgba.get_value())
                            disabled=readonly
                            on:change=move |ev| {
                                if let Some([r, g, b]) = parse_hex(&event_target_value(&ev)) {
                                    let mut all = rgba.get_value();
                                    all[0] = r;
                                    all[1] = g;
                                    all[2] = b;
                                    rgba.set_value(all.clone());
                                    commit.run(json!(all));
                                }
                            }
                        />
                        <label class="vec-part" title="Opacity: 0 is invisible, 1 is solid">
                            <span>"A"</span>
                            <input
                                class="input tiny"
                                type="number"
                                step="0.05"
                                min="0"
                                max="1"
                                prop:value=number_text(rgba.with_value(|v| v[3]))
                                disabled=readonly
                                on:change=move |ev| {
                                    if let Ok(a) = event_target_value(&ev).trim().parse::<f64>() {
                                        let mut all = rgba.get_value();
                                        all[3] = a.clamp(0.0, 1.0);
                                        rgba.set_value(all.clone());
                                        commit.run(json!(all));
                                    }
                                }
                            />
                        </label>
                    </div>
                }
                .into_any()
            }
            "asset" => {
                let name = member
                    .value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("None")
                    .to_owned();
                let (slot, member) = (slot.clone(), member.clone());
                view! {
                    <button
                        class="asset-pick"
                        disabled=readonly
                        title="Pick another one the game has loaded"
                        on:click=move |_| open_picker(slot.clone(), member.clone())
                    >
                        {name}
                    </button>
                }
                .into_any()
            }
            "ref" => match member
                .value
                .get("id")
                .and_then(Value::as_i64)
                .filter(|id| *id != 0)
            {
                Some(id) => {
                    let name = member
                        .value
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    view! {
                        <button
                            class="ref-link"
                            title="Select it"
                            on:click=move |_| {
                                found.set(None);
                                select(Some(id), true);
                            }
                        >
                            {format!("→ {name}")}
                        </button>
                    }
                    .into_any()
                }
                None => view! { <span class="insp-text">"None"</span> }.into_any(),
            },
            _ => {
                let text = member
                    .value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| member.value.to_string());
                view! { <span class="insp-text" title=text.clone()>{text.clone()}</span> }
                    .into_any()
            }
        }
    };

    let component_view =
        move |c: LiveComponent,
              name: Option<String>,
              originals: HashMap<(String, u32, String), Value>| {
            let key = StoredValue::new(format!("{}#{}", c.full, c.index));
            let is_folded = move || key.with_value(|k| folded.with(|f| f.contains(k)));
            let slot = Slot {
                full: c.full.clone(),
                index: c.index,
                public: c.public,
            };
            let enable_slot = slot.clone();
            let base = name.unwrap_or_else(|| c.type_name.clone());
            let title = if c.index > 0 {
                format!("{base} ({})", c.index + 1)
            } else {
                base
            };
            let members = c.members.clone();
            let empty = members.is_empty();
            view! {
                <section class="insp-comp">
                    <header
                        class="insp-comp-head"
                        title=c.full.clone()
                        on:click=move |_| folded.update(|f| {
                            let k = key.get_value();
                            if !f.remove(&k) {
                                f.insert(k);
                            }
                        })
                    >
                        <span class="insp-arrow">{move || arrow(!is_folded())}</span>
                        {c.enabled.map(|on| {
                            let slot = enable_slot.clone();
                            view! {
                                <input
                                    type="checkbox"
                                    class="insp-check"
                                    title="Switch this component on or off"
                                    prop:checked=on
                                    on:click=|ev| ev.stop_propagation()
                                    on:change=move |ev| set_enabled(slot.clone(), event_target_checked(&ev), on)
                                />
                            }
                        })}
                        <span class="insp-comp-name">{title}</span>
                    </header>
                    <Show when=move || !is_folded()>
                        {if empty {
                            view! { <p class="insp-none">"Nothing to edit here."</p> }.into_any()
                        } else {
                            members
                                .iter()
                                .map(|m| {
                                    let label = pretty(&m.name);
                                    let tip = format!("{} ({}){}", m.name, m.type_name, if m.public { "" } else { " · private" });
                                    let original = originals
                                        .get(&(slot.full.clone(), slot.index, m.name.clone()))
                                        .cloned()
                                        .filter(|o| *o != m.value);
                                    let (back_slot, member) = (slot.clone(), m.clone());
                                    let changed = original.is_some();
                                    view! {
                                        <div class="insp-row" class:readonly=m.readonly class:changed=changed>
                                            <span class="insp-label" title=tip>{label}</span>
                                            <div class="insp-value">{member_editor(slot.clone(), m.clone(), Take::All)}</div>
                                            {original.map(|o| view! {
                                                <button
                                                    class="gd-revert"
                                                    title=format!("Back to the game's value: {}", value_text(&o))
                                                    on:click=move |_| set_member(back_slot.clone(), member.clone(), o.clone())
                                                >
                                                    {icon("Reload")}
                                                </button>
                                            })}
                                        </div>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </Show>
                </section>
            }
        };

    let profile_name = move || profile.get();
    let has_project = project.with_value(Option::is_some);
    let is_local = move || shown.get() == GameCopy::Local;

    // A part (component shown as a child node): selected like a node of its own.
    let select_part = move |id: i64, part: &GodotPart| {
        if selected.get_untracked() != Some(id) {
            select(Some(id), false);
        }
        selected_part.set(Some(ComponentRef {
            full: part.full.clone(),
            index: part.index,
        }));
    };
    // Its eye in the tree: switches the component on or off.
    let toggle_part = move |id: i64, part: GodotPart| {
        let Some(before) = part.enabled else {
            return;
        };
        spawn_local(async move {
            let args =
                json!({ "id": id, "type": part.full, "index": part.index, "enabled": !before });
            match ipc::live::<bool>("enable", args).await {
                Ok(now) => {
                    let info = match inspected.get_untracked().filter(|i| i.id == id) {
                        Some(info) => Some(info),
                        None => ipc::live::<Inspected>("inspect", json!({ "id": id }))
                            .await
                            .ok(),
                    };
                    if let Some(parent) = info.as_ref().and_then(|i| i.ancestors.last()) {
                        load_children(*parent);
                    } else {
                        load_scenes();
                    }
                    if selected.get_untracked() == Some(id) {
                        inspect(id, false);
                    }
                    if let Some(info) = info
                        && now != before
                    {
                        let public = info
                            .components
                            .iter()
                            .find(|c| c.full == part.full && c.index == part.index)
                            .is_some_and(|c| c.public);
                        record(Edit::Enable {
                            target: target_of(&info),
                            component: part.full,
                            index: part.index,
                            component_public: public,
                            enabled: now,
                            before,
                        });
                    }
                }
                Err(e) => state.notify(e, true),
            }
        });
    };

    // The object tree, with the Local/Remote switch on top (as in Godot's Scene dock)
    let tree = view! {
            <aside class="live-tree">
                <div class="dock-head">
                    <span>"Scene"</span>
                    {has_project.then(|| view! {
                        <button
                            class="icon-button gd-attach"
                            title="Attach a new script to the selected node"
                            disabled=move || selected.get().is_none()
                            on:click=move |_| attach_script()
                        >
                            {icon("ScriptCreate")}
                        </button>
                    })}
                    <div class="segmented copy-switch" role="tablist" aria-label="Which copy of the game">
                        <button
                            role="tab"
                            class:on=move || shown.get() == GameCopy::Local
                            title="The editor's own copy of the game: open any room in Rooms. What you change here is kept in your mod."
                            on:click=move |_| show(GameCopy::Local)
                        >
                            "Local"
                        </button>
                        <button
                            role="tab"
                            class:on=move || shown.get() == GameCopy::Remote
                            class:live=move || remote.with(Option::is_some)
                            title=move || if remote.with(Option::is_some) {
                                "The game you're playing, live. What you change here lasts until it closes.".to_owned()
                            } else {
                                format!("The game you're playing, while it runs (“{start_label}”).")
                            }
                            on:click=move |_| show(GameCopy::Remote)
                        >
                            <span class="copy-dot"></span>
                            "Remote"
                        </button>
                    </div>
                </div>
                <form class="live-search" on:submit=move |ev| {
                    ev.prevent_default();
                    search();
                }>
                    <input
                        class="input small"
                        type="search"
                        placeholder="Filter nodes…"
                        prop:value=move || query.get()
                        disabled=move || !ready.get()
                        on:input=move |ev| {
                            query.set(event_target_value(&ev));
                            if query.with_untracked(String::is_empty) {
                                found.set(None);
                            }
                        }
                    />
                </form>
                <Show when=move || !ready.get()>
                    <p class="live-tree-empty">
                        {move || if is_local() {
                            "The game's objects show here once the editor's copy of the game is open.".to_owned()
                        } else {
                            format!("The running game's objects show here while it runs (“{start_label}”).")
                        }}
                    </p>
                </Show>
                <div class="live-rows" node_ref=tree_box>
                    {move || match found.get() {
                        Some(list) => {
                            let count = list.len();
                            view! {
                                <div class="live-found-head">
                                    <span>{format!("{} found", plural(count, "node"))}</span>
                                    <button class="icon-button" title="Back to the tree" on:click=move |_| {
                                        found.set(None);
                                        query.set(String::new());
                                    }>"×"</button>
                                </div>
                                {list
                                    .into_iter()
                                    .map(|f| {
                                        let id = f.id;
                                        let kind = godot_icon(f.type_name.as_deref().unwrap_or_default());
                                        view! {
                                            <button
                                                class="live-row found"
                                                class:selected=move || selected.get() == Some(id)
                                                class:hidden-object=!f.visible
                                                title=format!("{} · {}", f.scene.clone().unwrap_or_default(), f.path)
                                                on:click=move |_| select(Some(id), true)
                                            >
                                                {icon(kind)}
                                                <span class="live-name">{f.name.clone()}</span>
                                                <span class="live-found-path">{f.path.clone()}</span>
                                            </button>
                                        }
                                    })
                                    .collect_view()}
                            }
                                .into_any()
                        }
                        None => view! {
                            <For
                                each=move || rows.get()
                                key=row_key
                                children=move |row| match row {
                                    Row::Scene { name, active, interface, count, open } => {
                                        let section = name.clone();
                                        let (label, title, class, scene_icon) = if interface {
                                            ("Interface".to_owned(), "Every CanvasLayer of the game's interface (menus, HUD…), the ones drawn on top first. Each is also in its room below.", "interface", "CanvasLayer")
                                        } else if name == "DontDestroyOnLoad" {
                                            ("Kept between rooms".to_owned(), "What the game keeps from room to room (the HUD, cameras, managers), like Godot's autoloads.", "autoload", "Node")
                                        } else if active {
                                            (name.clone(), "The room being shown: this scene's root", "room", "PackedScene")
                                        } else {
                                            (name.clone(), "Another scene loaded with the room", "room", "PackedScene")
                                        };
                                        view! {
                                            <button
                                                class=format!("live-scene {class}")
                                                class:interface=interface
                                                title=title
                                                on:click=move |_| toggle_section(section.clone(), interface)
                                            >
                                                <span class="live-arrow">{arrow(open)}</span>
                                                {icon(scene_icon)}
                                                <span class="live-scene-name">{label}</span>
                                                <span class="hint">{count}</span>
                                            </button>
                                        }
                                            .into_any()
                                    }
                                    Row::Node { node, depth, open, scene, path, .. } => {
                                        let id = node.id;
                                        let key = (scene.clone(), path.clone());
                                        let here = Target { scene: scene.clone(), path: path.clone() };
                                        let script_list = node.godot.scripts.clone();
                                        let object = node.name.clone();
                                        let drag = {
                                            let (scene, path, name) = (scene.clone(), path.clone(), node.name.clone());
                                            move |ev: DragEvent| {
                                                let (find, declaration) = node_code(language, &scene, &path, &name);
                                                if let Some(data) = ev.data_transfer() {
                                                    let _ = data.set_data("text/plain", &find);
                                                    let _ = data.set_data(
                                                        "application/x-toto-node",
                                                        &json!({ "find": find, "declaration": declaration }).to_string(),
                                                    );
                                                    data.set_effect_allowed("copy");
                                                }
                                            }
                                        };
                                        let shown_now = node.active;
                                        let godot = node.godot.clone();
                                        let has_kids = node.kids > 0 || !godot.parts.is_empty();
                                        // The Interface group's canvases say where they are.
                                        let place = node.path.as_ref().map(|path| {
                                            format!("{} · {path}", node.scene.as_deref().unwrap_or_default())
                                        });
                                        let type_name = if godot.type_name.is_empty() { "Node".to_owned() } else { godot.type_name.clone() };
                                        let title = match place {
                                            Some(place) => format!("{} ({type_name}) · {place}", node.name),
                                            None => format!("{} ({type_name})", node.name),
                                        } + " · drag it into a script to find it in code (Ctrl while dropping: a variable)";
                                        let scripts = godot.scripts.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
                                        view! {
                                            <div
                                                class="live-row"
                                                class:selected=move || selected.get() == Some(id) && selected_part.with(Option::is_none)
                                                class:hidden-object=!node.visible
                                                data-id=id.to_string()
                                                title=title
                                                style:padding-left=format!("{}px", 8 + depth * 14)
                                                draggable="true"
                                                on:dragstart=drag
                                                on:click=move |_| select(Some(id), false)
                                            >
                                                <span
                                                    class="live-arrow"
                                                    class:empty=!has_kids
                                                    on:click=move |ev| {
                                                        ev.stop_propagation();
                                                        toggle_node(id);
                                                    }
                                                >
                                                    {has_kids.then(|| arrow(open))}
                                                </span>
                                                {icon(godot_icon(&godot.type_name))}
                                                <span class="live-name">{node.name.clone()}</span>
                                                {node.made.then(|| view! { <span class="live-made" title="Added in the editor">"new"</span> })}
                                                {move || {
                                                    let attached = attached_at.with(|a| a.contains(&key));
                                                    (attached || !scripts.is_empty()).then(|| {
                                                        let (object, here, list) = (object.clone(), here.clone(), script_list.clone());
                                                        let tip = if attached {
                                                            "Your script: click to open it".to_owned()
                                                        } else {
                                                            format!("The game's script: {} (click for its outline)", scripts.join(", "))
                                                        };
                                                        view! {
                                                            <button
                                                                class="gd-script"
                                                                class:mine=attached
                                                                title=tip
                                                                on:click=move |ev| {
                                                                    ev.stop_propagation();
                                                                    open_script(id, object.clone(), here.clone(), list.clone());
                                                                }
                                                            >
                                                                {icon("Script")}
                                                            </button>
                                                        }
                                                    })
                                                }}
                                                <button
                                                    class="live-eye"
                                                    class:off=!shown_now
                                                    title=if shown_now { "Hide it" } else { "Show it" }
                                                    on:click=move |ev| {
                                                        ev.stop_propagation();
                                                        set_active(id, !shown_now, shown_now);
                                                    }
                                                >
                                                    {eye(shown_now)}
                                                </button>
                                            </div>
                                        }
                                            .into_any()
                                    }
                                    Row::Part { id, part, depth, .. } => {
                                        let on = part.enabled.unwrap_or(true);
                                        let (full, index) = (part.full.clone(), part.index);
                                        let short = part.full.rsplit('.').next().unwrap_or_default().to_owned();
                                        let label = part.type_name.clone();
                                        let pick = part.clone();
                                        let switched = part.clone();
                                        view! {
                                            <div
                                                class="live-row part"
                                                class:selected=move || selected.get() == Some(id)
                                                    && selected_part.with(|p| p.as_ref().is_some_and(|p| p.full == full && p.index == index))
                                                class:hidden-object=!on
                                                title=format!("{label} (the object's {short})")
                                                style:padding-left=format!("{}px", 8 + depth * 14)
                                                on:click=move |_| select_part(id, &pick)
                                            >
                                                <span class="live-arrow empty"></span>
                                                {icon(godot_icon(&part.type_name))}
                                                <span class="live-name">{part.type_name.clone()}</span>
                                                {part.enabled.is_some().then(|| view! {
                                                    <button
                                                        class="live-eye"
                                                        class:off=!on
                                                        title=if on { "Switch it off" } else { "Switch it on" }
                                                        on:click=move |ev| {
                                                            ev.stop_propagation();
                                                            toggle_part(id, switched.clone());
                                                        }
                                                    >
                                                        {eye(on)}
                                                    </button>
                                                })}
                                            </div>
                                        }
                                            .into_any()
                                    }
                                }
                            />
                        }
                            .into_any(),
                    }}
                </div>
            </aside>
    }
    .into_any();

    // The game's rooms (opened in the editor's copy), like scenes in Godot's FileSystem dock
    let rooms_view = view! {
            <section class="live-rooms">
                <div class="live-rooms-bar">
                    <input
                        class="input small live-rooms-search"
                        type="search"
                        placeholder="Find a room…"
                        prop:value=move || room_query.get()
                        on:input=move |ev| room_query.set(event_target_value(&ev))
                    />
                    <select
                        class="select tiny"
                        title="The save rooms are opened with (a room looks as it does at that point of the game). The editor's copy never saves."
                        disabled=move || saves.with(Vec::is_empty)
                        on:change=move |ev| save_slot.set(event_target_value(&ev).parse::<i64>().ok())
                    >
                        <option value="" selected=move || save_slot.get().is_none()>
                            {move || saves.with(|s| match s.first() {
                                Some(last) => format!("Save {} (last played)", last.slot),
                                None => "No saves".to_owned(),
                            })}
                        </option>
                        {move || saves.get().into_iter().map(|s| {
                            let slot = s.slot;
                            view! { <option value=slot.to_string() selected=move || save_slot.get() == Some(slot)>{format!("Save {slot}")}</option> }
                        }).collect_view()}
                    </select>
                </div>
                <div class="live-rooms-list">
                    {move || {
                        let Some(list) = rooms.get() else {
                            return view! {
                                <p class="live-tree-empty">
                                    {move || if local_on.get() { "Reading the game's rooms…" } else { "The game's rooms show here once the editor's copy of the game is open." }}
                                </p>
                            }
                                .into_any();
                        };
                        let query = room_query.get().trim().to_lowercase();
                        let here = local_at.with(|a| a.scene.clone());
                        // Rooms with changes kept in the mod.
                        let changed: HashSet<String> = edits.with(|v| v.edits.iter().map(|e| match e {
                            Edit::Set { target, .. } | Edit::Enable { target, .. } | Edit::Active { target, .. } | Edit::Attach { target, .. } => target.scene.clone(),
                            Edit::Create { made, .. } => made.scene.clone(),
                        }).collect());
                        let mut zones: Vec<(String, Vec<Room>)> = Vec::new();
                        let matches = |r: &Room| {
                            query.is_empty()
                                || r.name.to_lowercase().contains(&query)
                                || r.zone.as_deref().is_some_and(|z| zone_label(z).to_lowercase().contains(&query))
                        };
                        for room in list.into_iter().filter(matches) {
                            let zone = room
                                .zone
                                .as_deref()
                                .filter(|z| *z != "NONE")
                                .map(zone_label)
                                .unwrap_or_else(|| "Other".to_owned());
                            match zones.iter_mut().find(|(z, _)| *z == zone) {
                                Some((_, rooms)) => rooms.push(room),
                                None => zones.push((zone, vec![room])),
                            }
                        }
                        zones.sort_by(|a, b| (a.0 == "Other").cmp(&(b.0 == "Other")).then_with(|| a.0.cmp(&b.0)));
                        let searching = !query.is_empty();
                        view! {
                            <button class="room-row title" title="The game's title screen and menus" on:click=move |_| title_screen()>
                                {icon("CanvasLayer")}
                                <span class="live-name">"Title screen"</span>
                            </button>
                            {zones.into_iter().map(|(zone, rooms)| {
                                let key = zone.clone();
                                let open = searching || open_zones.with(|o| o.contains(&zone));
                                let count = rooms.len();
                                view! {
                                    <button class="room-zone" on:click=move |_| open_zones.update(|o| {
                                        if !o.remove(&key) {
                                            o.insert(key.clone());
                                        }
                                    })>
                                        <span class="live-arrow">{arrow(open)}</span>
                                        {icon("Folder")}
                                        <span class="room-zone-name">{zone}</span>
                                        <span class="hint">{count}</span>
                                    </button>
                                    {open.then(|| rooms.into_iter().map(|room| {
                                        let name = room.name.clone();
                                        let current = here.as_deref() == Some(room.name.as_str());
                                        let has_changes = changed.contains(&room.name);
                                        view! {
                                            <button
                                                class="room-row"
                                                class:current=current
                                                title="Open this room in the editor's copy of the game"
                                                on:click=move |_| open_room(name.clone())
                                            >
                                                {icon("PackedScene")}
                                                <span class="live-name">{room.name.clone()}</span>
                                                {has_changes.then(|| view! { <span class="room-changed" title="Your mod changes something here"></span> })}
                                            </button>
                                        }
                                    }).collect_view())}
                                }
                            }).collect_view()}
                        }
                            .into_any()
                    }}
                </div>
            </section>
    }
    .into_any();

    // The game: toolbar, room tabs (Local) and picture
    let game = view! {
            <div class="live-center">
                <div class="live-toolbar">
                    <div class="segmented" title="What dragging in the picture does">
                        <button class:on=move || tool.get() == Tool::Select on:click=move |_| tool.set(Tool::Select) title="Click to select; drag the selected thing to move it">
                            "Select"
                        </button>
                        <button class:on=move || tool.get() == Tool::Move on:click=move |_| tool.set(Tool::Move) title="Drag anywhere to move the selected thing">
                            "Move"
                        </button>
                    </div>
                    <div class="tool-pair">
                        <button
                            class="icon-tool"
                            title=move || step_title(false)
                            disabled=move || steps.get().0 == 0
                            on:click=move |_| undo()
                        >
                            {icon("UndoRedo")}
                        </button>
                        <button
                            class="icon-tool flip"
                            title=move || step_title(true)
                            disabled=move || steps.get().1 == 0
                            on:click=move |_| redo()
                        >
                            {icon("UndoRedo")}
                        </button>
                    </div>
                    <select
                        class="select tiny"
                        title="Game speed"
                        disabled=move || !ready.get()
                        on:change=move |ev| {
                            if let Ok(scale) = event_target_value(&ev).parse::<f64>() {
                                set_speed(scale);
                            }
                        }
                    >
                        {SPEEDS
                            .iter()
                            .map(|(scale, label)| {
                                let scale = *scale;
                                view! {
                                    <option
                                        value=scale.to_string()
                                        selected=move || frame.with(|f| f.as_ref().is_some_and(|f| (f.header.time_scale - scale).abs() < 0.001))
                                    >
                                        {*label}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                    <div class="add-wrap">
                        <button
                            class="button small"
                            disabled=move || !ready.get()
                            on:click=move |_| adding.update(|a| *a = !*a)
                        >
                            "+ Add"
                        </button>
                        <Show when=move || adding.get()>
                            <div class="add-menu card" on:mouseleave=move |_| adding.set(false)>
                                <p class="hint">"Added inside the selected node (a CanvasLayer always goes on top)."</p>
                                {ELEMENTS
                                    .iter()
                                    .map(|(kind, label)| {
                                        let kind = *kind;
                                        view! { <button class="add-item" on:click=move |_| add(kind)>{*label}</button> }
                                    })
                                    .collect_view()}
                            </div>
                        </Show>
                    </div>
                    <Show when=move || is_local() && local_on.get()>
                        <button
                            class="button small"
                            title="Show the whole room (F)"
                            on:click=move |_| frame_view()
                        >
                            "Frame room"
                        </button>
                        <button
                            class="button small with-icon"
                            title="Back to where the camera was before (Frame room, Game camera)"
                            disabled=move || back_count.get() == 0
                            on:click=move |_| camera_go_back()
                        >
                            {icon("Back")}
                            "Back"
                        </button>
                        <button
                            class="button small with-icon"
                            title="The game's own camera again: it follows the game, as when playing"
                            disabled=move || !local_at.with(|a| a.free_camera)
                            on:click=move |_| game_camera()
                        >
                            {icon("Camera2D")}
                            "Game camera"
                        </button>
                        <Show when=move || remote.with(Option::is_some)>
                            <button
                                class="button small"
                                title="Open the room the player is in, seen as the player sees it"
                                on:click=move |_| to_player()
                            >
                                "Go to the player"
                            </button>
                        </Show>
                    </Show>
                    {has_project.then(|| view! {
                        <Show when=move || !is_local()>
                            <button
                                class="rec"
                                class:on=move || keep_remote.get()
                                title="Off: changes here last until the game closes. On: they're kept in your mod too (see Changes below)."
                                on:click=move |_| keep_remote.update(|r| *r = !*r)
                            >
                                <span class="rec-dot"></span>
                                {move || if keep_remote.get() { "Keeping in the mod" } else { "This run only" }}
                            </button>
                        </Show>
                    })}
                    <span class="live-game hint">
                        {move || if is_local() {
                            if !local_on.get() {
                                return Some("Local · opening…".to_owned());
                            }
                            let at = local_at.get();
                            let here = at.scene.clone().unwrap_or_default();
                            let going = at.going_to.clone().filter(|g| !g.is_empty() && *g != here);
                            Some(match going {
                                Some(scene) => format!("Local · opening {scene}…"),
                                None if !at.gameplay => "Local · title screen (open a room in Rooms)".to_owned(),
                                None if at.physics_paused => format!("Local · {here} · physics paused"),
                                None => format!("Local · {here}"),
                            })
                        } else {
                            remote.get().map(|h| {
                                let size = h.screen.iter().map(u32::to_string).collect::<Vec<_>>().join("×");
                                format!("Remote · {} · Unity {} · {size}", h.game, h.unity)
                            })
                        }}
                    </span>
                </div>
                <Show when=move || is_local() && room_tabs.with(|t| !t.is_empty())>
                    <div class="room-tabs" role="tablist">
                        <For
                            each=move || room_tabs.get()
                            key=|name| name.clone()
                            children=move |name| {
                                let (here, to_open, to_close) = (name.clone(), name.clone(), name.clone());
                                view! {
                                    <div
                                        class="room-tab"
                                        class:on=move || local_at.with(|a| a.scene.as_deref() == Some(here.as_str()))
                                        role="tab"
                                        on:click=move |_| open_room(to_open.clone())
                                    >
                                        {icon("PackedScene")}
                                        <span>{name}</span>
                                        <button
                                            class="tab-close"
                                            title="Close the tab"
                                            on:click=move |ev| {
                                                ev.stop_propagation();
                                                close_tab(to_close.clone());
                                            }
                                        >
                                            "×"
                                        </button>
                                    </div>
                                }
                            }
                        />
                    </div>
                </Show>
                <section class="live-view" node_ref=view_box tabindex="-1" on:keydown=move |ev: KeyboardEvent| {
                    if ev.key() == "f" && !ev.ctrl_key() && is_local() && local_on.get_untracked() {
                        frame_view();
                    }
                }>
                    {move || (is_local() && !local_on.get()).then(|| match opening.get() {
                        Opening::Failed(problem) => view! {
                            <div class="live-waiting">
                                <div class="live-waiting-icon"></div>
                                <h3>"The editor's copy of the game isn't open"</h3>
                                <p>{problem}</p>
                                <button class="button primary" on:click=move |_| opening.set(Opening::Idle)>
                                    "Try again"
                                </button>
                            </div>
                        }
                            .into_any(),
                        _ => view! {
                            <div class="live-waiting">
                                <div class="live-waiting-icon opening"></div>
                                <h3>"Opening the editor's copy of the game"</h3>
                                <p>
                                    "The editor runs its own copy of the game, out of sight. Open any room in Rooms and change it: what you change is kept in your mod. Scroll to zoom, drag empty space to look around."
                                </p>
                                <p class="hint">"This takes about half a minute (longer the first time). It never saves your game."</p>
                            </div>
                        }
                            .into_any(),
                    })}
                    {move || (!is_local() && remote.with(Option::is_none)).then(|| view! {
                        <div class="live-waiting">
                            <div class="live-waiting-icon"></div>
                            <h3>"Start the game to see it here"</h3>
                            <p>
                                {move || format!(
                                    "Remote shows the game you're playing, live. “{start_label}” starts it with the “{}” profile.",
                                    profile_name()
                                )}
                            </p>
                            <button class="button primary" disabled=move || state.busy.get() on:click=move |_| start.run(())>
                                {start_label}
                            </button>
                            <p class="hint">{move || status.get()}</p>
                        </div>
                    })}
                    <Show when=move || ready.get()>
                        <div
                            class="live-stage"
                            class:moving=move || tool.get() == Tool::Move
                            class:looking=move || is_local() && tool.get() == Tool::Select
                            node_ref=stage
                            style:width=move || fit.get().map(|(w, _, _)| format!("{w}px"))
                            style:height=move || fit.get().map(|(_, h, _)| format!("{h}px"))
                            on:pointerdown=pointer_down
                            on:pointermove=pointer_move
                            on:pointerup=pointer_up
                            on:pointercancel=move |_| drag.set_value(None)
                            on:wheel=wheel
                            on:contextmenu=open_under
                        >
                            <img
                                class="live-frame"
                                alt=""
                                draggable="false"
                                src=move || frame.with(|f| f.as_ref().map(|f| f.url.clone()))
                            />
                            {move || {
                                let box_ = frame.with(|f| f.as_ref().and_then(|f| f.header.selection.clone()));
                                let scale = fit.get().map(|(_, _, s)| s);
                                box_.zip(scale).filter(|(s, _)| s.len() == 4).map(|(s, scale)| {
                                    view! {
                                        <div
                                            class="live-selection"
                                            style:left=format!("{}px", s[0] * scale)
                                            style:top=format!("{}px", s[1] * scale)
                                            style:width=format!("{}px", (s[2] * scale).max(2.0))
                                            style:height=format!("{}px", (s[3] * scale).max(2.0))
                                        ></div>
                                    }
                                })
                            }}
                            // What the game's camera shows (while the view is moved) and what the
                            // player sees, framed like Godot's Camera2D.
                            {move || {
                                let scale = fit.get()?.2;
                                let (game, player) = frame.with(|f| {
                                    f.as_ref().map(|f| (f.header.game_view.clone(), f.header.player_view.clone()))
                                })?;
                                let framed = |r: Option<Vec<f64>>, class: &'static str, label: &'static str| {
                                    r.filter(|r| r.len() == 4).map(|r| view! {
                                        <div
                                            class=format!("cam-frame {class}")
                                            style:left=format!("{}px", r[0] * scale)
                                            style:top=format!("{}px", r[1] * scale)
                                            style:width=format!("{}px", (r[2] * scale).max(2.0))
                                            style:height=format!("{}px", (r[3] * scale).max(2.0))
                                        >
                                            <span class="cam-label">{label}</span>
                                        </div>
                                    })
                                };
                                Some(view! {
                                    {framed(game, "game", "Game camera")}
                                    {framed(player, "player", "Player")}
                                })
                            }}
                            // The outline of what's hovered in the right-click list
                            {move || {
                                let id = hovered.get()?;
                                let scale = fit.get()?.2;
                                let b = under.with(|u| {
                                    u.as_ref()?.items.as_ref()?.iter().find(|f| f.id == id)?.bounds.clone()
                                })?;
                                (b.len() == 4).then(|| view! {
                                    <div
                                        class="live-hover"
                                        style:left=format!("{}px", b[0] * scale)
                                        style:top=format!("{}px", b[1] * scale)
                                        style:width=format!("{}px", (b[2] * scale).max(2.0))
                                        style:height=format!("{}px", (b[3] * scale).max(2.0))
                                    ></div>
                                })
                            }}
                            <Show when=move || frame.with(|f| f.is_none())>
                                <p class="live-loading">"Waiting for the game's picture…"</p>
                            </Show>
                        </div>
                    </Show>
                </section>
                <p class="live-help hint">
                    {move || if is_local() {
                        "Click to select what's in front · click again for what's behind · right-click to list everything there · drag the selection to move it · scroll to zoom · drag empty space to look around · F frames the room"
                    } else {
                        "The running game · click to select what's in front · click again for what's behind · right-click to list everything there · drag the selection to move it"
                    }}
                </p>
            </div>
    }
    .into_any();

    // A Godot class's section of the inspector; `visible` adds CanvasItem's Visible.
    let section_view =
        move |section: GodotSection,
              visible: Option<(bool, Callback<bool>)>,
              originals: HashMap<(String, u32, String), Value>| {
            let originals = StoredValue::new(originals);
            let key = StoredValue::new(format!("gd:{}", section.class));
            let is_folded = move || key.with_value(|k| folded.with(|f| f.contains(k)));
            let class = section.class;
            let mut groups = section.groups;
            if visible.is_some() && !groups.iter().any(|(g, _)| *g == "Visibility") {
                groups.push(("Visibility", Vec::new()));
            }
            let groups = StoredValue::new(groups);
            view! {
                <section class="gd-class">
                    <header class="gd-class-head" on:click=move |_| folded.update(|f| {
                        let k = key.get_value();
                        if !f.remove(&k) {
                            f.insert(k);
                        }
                    })>
                        <span class="insp-arrow">{move || arrow(!is_folded())}</span>
                        {icon(godot_icon(class))}
                        <span>{class}</span>
                    </header>
                    <Show when=move || !is_folded()>
                        {groups.get_value().into_iter().map(|(group, rows)| {
                            // Godot's CanvasItem › Visibility › Visible, for the node (or part) itself.
                            let visible_row = (group == "Visibility").then_some(visible).flatten().map(|(on, set)| view! {
                                <div class="insp-row">
                                    <span class="insp-label" title="Shown in the game">"Visible"</span>
                                    <div class="insp-value">
                                        <input type="checkbox" class="insp-check" prop:checked=on on:change=move |ev| set.run(event_target_checked(&ev))/>
                                    </div>
                                </div>
                            });
                            view! {
                                <div class="gd-group">
                                    {(!group.is_empty()).then(|| view! { <p class="gd-group-name">{group}</p> })}
                                    {visible_row}
                                    {rows.into_iter().map(|r| {
                                        let original = originals.with_value(|o| {
                                            o.get(&(r.slot.full.clone(), r.slot.index, r.member.name.clone())).cloned()
                                        }).filter(|o| *o != r.member.value);
                                        let (slot, member) = (r.slot.clone(), r.member.clone());
                                        let changed = original.is_some();
                                        view! {
                                            <div class="insp-row" class:readonly=r.member.readonly class:changed=changed>
                                                <span class="insp-label" title=format!("{} ({})", r.member.name, r.slot.full)>{r.label}</span>
                                                <div class="insp-value">{member_editor(r.slot.clone(), r.member.clone(), r.take)}</div>
                                                {original.map(|o| view! {
                                                    <button
                                                        class="gd-revert"
                                                        title=format!("Back to the game's value: {}", value_text(&o))
                                                        on:click=move |_| set_member(slot.clone(), member.clone(), o.clone())
                                                    >
                                                        {icon("Reload")}
                                                    </button>
                                                })}
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            }
                        }).collect_view()}
                    </Show>
                </section>
            }
        };

    let inspector = view! {
            <aside class="live-inspector">
                <div class="dock-head"><span>"Inspector"</span></div>
                <div class="live-inspector-body" node_ref=inspector_box>
                {move || match (inspected.get(), inspect_error.get()) {
                    (Some(info), _) => {
                        let id = info.id;
                        let active = info.active;
                        let part = selected_part.get();
                        let path = format!("{} · {}", info.scene, info.path);
                        let copy_path = info.path.clone();
                        let rename_info = info.clone();
                        let delete_info = info.clone();
                        let part_component = part.as_ref().and_then(|p| {
                            info.components.iter().find(|c| c.full == p.full && c.index == p.index).cloned()
                        });
                        let part_type = part.as_ref().and_then(|p| {
                            info.godot.parts.iter().find(|g| g.full == p.full && g.index == p.index).map(|g| g.type_name.clone())
                        });
                        let node_type = part_type.clone().unwrap_or_else(|| {
                            if info.godot.type_name.is_empty() { "Node".to_owned() } else { info.godot.type_name.clone() }
                        });
                        let mut sections = godot_sections(&info, part.as_ref());
                        let originals = originals_for(&info);
                        // Visible: the object shown or hidden; for a part, the component on or off.
                        let visible: Option<(bool, Callback<bool>)> = match &part_component {
                            Some(c) => c.enabled.map(|on| {
                                let slot = Slot { full: c.full.clone(), index: c.index, public: c.public };
                                (on, Callback::new(move |now: bool| set_enabled(slot.clone(), now, on)))
                            }),
                            None => Some((active, Callback::new(move |now: bool| set_active(id, now, active)))),
                        };
                        if visible.is_some() && !sections.iter().any(|s| s.class == "CanvasItem") {
                            sections.push(GodotSection { class: "CanvasItem", groups: Vec::new() });
                        }
                        let scripts: Vec<(LiveComponent, String)> = if part.is_some() {
                            Vec::new()
                        } else {
                            info.godot.scripts.iter().filter_map(|s| {
                                info.components.iter().find(|c| c.full == s.full && c.index == s.index).map(|c| (c.clone(), s.name.clone()))
                            }).collect()
                        };
                        let details: Vec<LiveComponent> = match &part_component {
                            Some(c) => vec![c.clone()],
                            None => info.components.clone(),
                        };
                        let shown_name = match &part_type {
                            Some(t) => format!("{t} (on {})", info.name),
                            None => info.name.clone(),
                        };
                        view! {
                            <div class="insp-head">
                                {icon(godot_icon(&node_type))}
                                {if info.made && part.is_none() {
                                    view! {
                                        <input
                                            class="input small insp-name-input"
                                            prop:value=info.name.clone()
                                            title="Rename"
                                            on:change=move |ev| rename(rename_info.clone(), event_target_value(&ev))
                                        />
                                    }
                                        .into_any()
                                } else {
                                    view! { <h3 class="insp-name">{shown_name}</h3> }.into_any()
                                }}
                                <span class="chip gd-type">{node_type.clone()}</span>
                                {(info.made && part.is_none()).then(|| view! {
                                    <button class="button small danger" on:click=move |_| delete(delete_info.clone())>"Delete"</button>
                                })}
                            </div>
                            <div class="insp-path">
                                <span title=path.clone()>{path.clone()}</span>
                                <button
                                    class="icon-button"
                                    title="Copy the path"
                                    on:click=move |_| {
                                        let text = copy_path.clone();
                                        spawn_local(async move {
                                            match ipc::copy_text(&text).await {
                                                Ok(()) => state.notify("Path copied.", false),
                                                Err(e) => state.notify(e, true),
                                            }
                                        })
                                    }
                                >
                                    "⧉"
                                </button>
                            </div>
                            {sections.into_iter().map(|s| {
                                let vis = if s.class == "CanvasItem" { visible } else { None };
                                section_view(s, vis, originals.clone())
                            }).collect_view()}
                            {scripts.into_iter().map(|(c, name)| view! {
                                <div class="gd-script-section">
                                    {component_view(c, Some(format!("Script · {name}")), originals.clone())}
                                </div>
                            }).collect_view()}
                            // Script: the mod's scripts attached here, the game's, and Attach.
                            {part.is_none().then(|| {
                                let here = target_of(&info);
                                let mine: Vec<(usize, String)> = edits.with(|v| {
                                    v.edits.iter().enumerate().filter_map(|(i, e)| match e {
                                        Edit::Attach { target, script, .. } if *target == here => Some((i, script.clone())),
                                        _ => None,
                                    }).collect()
                                });
                                let game_scripts = info.godot.scripts.clone();
                                let (object, outline_list) = (info.name.clone(), info.godot.scripts.clone());
                                view! {
                                    <section class="gd-class gd-script-box">
                                        <header class="gd-class-head still">
                                            {icon("Script")}
                                            <span>"Script"</span>
                                        </header>
                                        <div class="gd-group">
                                            {mine.into_iter().map(|(index, path)| {
                                                let open_path = path.clone();
                                                view! {
                                                    <div class="insp-row script-row">
                                                        <button
                                                            class="link-row inline"
                                                            title="Open it in the code editor"
                                                            disabled=open_file.is_none()
                                                            on:click=move |_| {
                                                                if let Some(open) = open_file {
                                                                    open.run(open_path.clone());
                                                                }
                                                            }
                                                        >
                                                            {path}
                                                        </button>
                                                        <button
                                                            class="icon-button"
                                                            title="Detach it (the file stays in your mod)"
                                                            on:click=move |_| detach_script(index)
                                                        >
                                                            {icon("ScriptRemove")}
                                                        </button>
                                                    </div>
                                                }
                                            }).collect_view()}
                                            {(!game_scripts.is_empty()).then(|| {
                                                let names = game_scripts.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", ");
                                                view! {
                                                    <div class="insp-row script-row">
                                                        <span class="insp-text" title="The game's own scripts (their code isn't shown)">{names}</span>
                                                        <button
                                                            class="button small"
                                                            title="Their methods, to hook from your mod"
                                                            on:click=move |_| show_outline(id, object.clone(), outline_list.clone())
                                                        >
                                                            "Outline"
                                                        </button>
                                                    </div>
                                                }
                                            })}
                                            {has_project.then(|| view! {
                                                <button class="button small with-icon attach-new" on:click=move |_| attach_script()>
                                                    {icon("ScriptCreate")}
                                                    "Attach a new script"
                                                </button>
                                            })}
                                        </div>
                                    </section>
                                }
                            })}
                            <details class="gd-unity">
                                <summary>"Unity details"</summary>
                                <div class="insp-meta">
                                    <span class="hint">{format!("Layer {}", info.layer)}</span>
                                    <label class="insp-all">
                                        <input type="checkbox" prop:checked=move || show_all.get() on:change=move |ev| show_all.set(event_target_checked(&ev))/>
                                        "Show private fields"
                                    </label>
                                </div>
                                {details.into_iter().map(|c| component_view(c, None, originals.clone())).collect_view()}
                            </details>
                        }
                            .into_any()
                    }
                    (None, Some(e)) => view! { <p class="live-empty">{e}</p> }.into_any(),
                    (None, None) if selected.get().is_some() => {
                        view! { <p class="live-empty">"Reading…"</p> }.into_any()
                    }
                    (None, None) => view! {
                        <div class="live-empty">
                            <p>"Click something in the game picture, or pick a node in the tree, to see and change everything about it."</p>
                        </div>
                    }
                        .into_any(),
                }}
                </div>
            </aside>
    }
    .into_any();

    let overlays = view! {
            // Everything under the pointer (right-click on the picture)
            {move || under_at.get().map(|(x, y)| {
                let (w, h) = (
                    window().inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1280.0),
                    window().inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(800.0),
                );
                // Opens toward the side with room.
                let left = x + 300.0 <= w;
                let down = y <= h * 0.55;
                view! {
                    <div
                        class="under-backdrop"
                        on:click=move |_| close_under()
                        on:contextmenu=move |ev| {
                            ev.prevent_default();
                            close_under();
                        }
                    ></div>
                    <div
                        class="under-menu card"
                        node_ref=under_menu
                        tabindex="-1"
                        role="menu"
                        aria-label="Everything under the pointer"
                        style:left=if left { format!("{x}px") } else { "auto".to_owned() }
                        style:right=if left { "auto".to_owned() } else { format!("{}px", w - x) }
                        style:top=if down { format!("{y}px") } else { "auto".to_owned() }
                        style:bottom=if down { "auto".to_owned() } else { format!("{}px", h - y) }
                        style:max-height=format!("{}px", if down { h - y } else { y } - 12.0)
                        on:keydown=move |ev: KeyboardEvent| match ev.key().as_str() {
                            "Escape" => {
                                ev.prevent_default();
                                close_under();
                            }
                            "ArrowDown" | "ArrowUp" => {
                                ev.prevent_default();
                                step_under(ev.key() == "ArrowDown");
                            }
                            _ => {}
                        }
                    >
                        <p class="under-title">"Everything here, topmost first"</p>
                        <div class="under-list">
                            {move || match under.with(|u| u.as_ref().and_then(|u| u.items.clone())) {
                                None => view! { <p class="under-note">"Looking…"</p> }.into_any(),
                                Some(list) if list.is_empty() => {
                                    view! { <p class="under-note">"Nothing here."</p> }.into_any()
                                }
                                Some(list) => {
                                    let mut group = None;
                                    list.into_iter()
                                        .map(|f| {
                                            // "Interface" and "World" headings, interface first.
                                            let heading = (group != Some(f.ui))
                                                .then_some(if f.ui { "Interface" } else { "World" });
                                            group = Some(f.ui);
                                            let id = f.id;
                                            let kind = godot_icon(f.type_name.as_deref().unwrap_or_default());
                                            let place = format!("{} · {}", f.scene.clone().unwrap_or_default(), f.path);
                                            view! {
                                                {heading.map(|h| view! { <p class="under-group">{h}</p> })}
                                                <button
                                                    class="under-item"
                                                    class:selected=move || selected.get() == Some(id)
                                                    role="menuitem"
                                                    title=place
                                                    on:mouseenter=move |_| hovered.set(Some(id))
                                                    on:mouseleave=move |_| hovered.set(None)
                                                    on:focus=move |_| hovered.set(Some(id))
                                                    on:click=move |_| choose_under(id)
                                                >
                                                    {icon(kind)}
                                                    <span class="under-name">{f.name.clone()}</span>
                                                    {parent_name(&f.path).map(|p| view! { <span class="under-parent">{format!("in {p}")}</span> })}
                                                </button>
                                            }
                                        })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </div>
                    </div>
                }
            })}

            // A game script's outline: names only (its code isn't shown), with hooks to copy.
            {move || outline.get().map(|o| view! {
                <div class="dialog-backdrop" on:click=move |_| outline.set(None)>
                    <div class="dialog card outline-dialog" on:click=|ev| ev.stop_propagation()>
                        <h2>{format!("Scripts on {}", o.object)}</h2>
                        <p class="hint">
                            "The game's own code isn't shown: only the names your mod can use. Hook a method to run your code before or after it (the code is copied, ready to paste into your script)."
                        </p>
                        <div class="outline-list">
                            {o.scripts.into_iter().map(|(name, result)| view! {
                                <section class="outline-script">
                                    <h3>{icon("Script")}{name}</h3>
                                    {match result {
                                        None => view! { <p class="hint">"Reading…"</p> }.into_any(),
                                        Some(Err(e)) => view! { <p class="error-text">{e}</p> }.into_any(),
                                        Some(Ok(found)) => {
                                            let class = found.type_name.clone();
                                            view! {
                                                {(!found.bases.is_empty()).then(|| view! {
                                                    <p class="hint">{format!("{} · builds on {}", found.type_name, found.bases.join(" → "))}</p>
                                                })}
                                                <div class="outline-methods">
                                                    {found.methods.into_iter().map(|m| {
                                                        let (before_class, after_class) = (class.clone(), class.clone());
                                                        let (before_name, after_name) = (m.name.clone(), m.name.clone());
                                                        view! {
                                                            <div class="outline-method">
                                                                {icon("MemberMethod")}
                                                                <span class="outline-sig">
                                                                    <b>{m.name.clone()}</b>
                                                                    {format!("({})", m.params)}
                                                                    <span class="hint">{format!(" → {}", m.returns)}</span>
                                                                </span>
                                                                {m.is_static.then(|| view! { <span class="chip">"static"</span> })}
                                                                <button class="button small" title="Copy code that runs before it" on:click=move |_| copy_hook(before_class.clone(), before_name.clone(), false)>"Before"</button>
                                                                <button class="button small" title="Copy code that runs after it" on:click=move |_| copy_hook(after_class.clone(), after_name.clone(), true)>"After"</button>
                                                            </div>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            }
                                                .into_any()
                                        }
                                    }}
                                </section>
                            }).collect_view()}
                        </div>
                        <div class="outline-actions">
                            <button class="button" on:click=move |_| outline.set(None)>"Close"</button>
                        </div>
                    </div>
                </div>
            })}

            // Picking a sprite, font… the game has loaded
            {move || picker.get().map(|p| {
                let title = format!("Pick a {}", p.member.type_name.rsplit('.').next().unwrap_or("value"));
                view! {
                    <div class="dialog-backdrop" on:click=move |_| picker.set(None)>
                        <div class="dialog card asset-dialog" on:click=|ev| ev.stop_propagation()>
                            <h2>{title}</h2>
                            <form on:submit=move |ev| {
                                ev.prevent_default();
                                load_assets();
                            }>
                                <input
                                    class="input"
                                    type="search"
                                    placeholder="Search by name, then Enter"
                                    autofocus=true
                                    prop:value=move || picker_query.get()
                                    on:input=move |ev| picker_query.set(event_target_value(&ev))
                                />
                            </form>
                            <div class="asset-list">
                                <button class="asset-item none" on:click=move |_| choose_asset(None)>"None"</button>
                                {move || match picker_items.get() {
                                    None => view! { <p class="hint">"Looking…"</p> }.into_any(),
                                    Some(Err(e)) => view! { <p class="hint">{e}</p> }.into_any(),
                                    Some(Ok(list)) if list.is_empty() => view! { <p class="hint">"Nothing loaded by that name."</p> }.into_any(),
                                    Some(Ok(list)) => list
                                        .into_iter()
                                        .map(|name| {
                                            let chosen = name.clone();
                                            view! { <button class="asset-item" on:click=move |_| choose_asset(Some(chosen.clone()))>{name}</button> }
                                        })
                                        .collect_view()
                                        .into_any(),
                                }}
                            </div>
                            <p class="hint">"Only what the game has loaded right now is listed."</p>
                        </div>
                    </div>
                }
            })}
    }
    .into_any();

    LiveParts {
        tree,
        rooms: rooms_view,
        game,
        inspector,
        overlays,
    }
}

/// The workspace's list of recorded changes, with undo and "keep applying".
#[component]
pub fn ChangesView(
    project: String,
    edits: RwSignal<EditsView>,
    /// Opens a file of the project in the editor.
    #[prop(into)]
    open_file: Callback<String>,
) -> impl IntoView {
    let state = AppState::get();
    let project = StoredValue::new(project);
    let remove = move |index: usize, edit: Edit| {
        spawn_local(async move {
            // Put the game back as it was, if it's running.
            let _ = revert(&edit).await;
            match ipc::live_forget(&project.get_value(), index).await {
                Ok(view) => edits.set(view),
                Err(e) => state.notify(e, true),
            }
        })
    };
    let keep = move |index: usize, on: bool| {
        spawn_local(async move {
            match ipc::live_keep(&project.get_value(), index, on).await {
                Ok(view) => edits.set(view),
                Err(e) => state.notify(e, true),
            }
        })
    };
    view! {
        <div class="changes">
            {move || {
                let view = edits.get();
                if view.edits.is_empty() {
                    return view! {
                        <p class="log-empty">
                            "No changes yet. Change something on the Game screen (Local), and it's kept here and "
                            "written into your mod's code, so players get it too. Ctrl+Z undoes a change."
                        </p>
                    }
                        .into_any();
                }
                let code = view.code.clone();
                view! {
                    <div class="changes-head">
                        <span>
                            {format!("{} in your mod", plural(view.edits.len(), "change"))}
                        </span>
                        {code.map(|file| {
                            let shown = file.clone();
                            view! {
                                <button class="link-row inline" on:click=move |_| open_file.run(file.clone())>
                                    {format!("See the code ({shown})")}
                                </button>
                            }
                        })}
                    </div>
                    <div class="changes-list">
                        {view
                            .edits
                            .into_iter()
                            .enumerate()
                            .map(|(index, edit)| {
                                let (object, what) = describe(&edit);
                                let keeps = match &edit {
                                    Edit::Set { keep, .. } => Some(*keep),
                                    _ => None,
                                };
                                let undo = edit.clone();
                                view! {
                                    <div class="change">
                                        <span class="change-object">{object}</span>
                                        <span class="change-what">{what}</span>
                                        {keeps.map(|on| view! {
                                            <label class="change-keep" title="Set it again every frame, for values the game keeps changing back">
                                                <input type="checkbox" prop:checked=on on:change=move |ev| keep(index, event_target_checked(&ev))/>
                                                "Keep applying"
                                            </label>
                                        })}
                                        <button class="icon-button" title="Undo this change" on:click=move |_| remove(index, undo.clone())>
                                            "×"
                                        </button>
                                    </div>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                    .into_any()
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_like_unitys_inspector() {
        assert_eq!(pretty("anchoredPosition"), "Anchored Position");
        assert_eq!(pretty("m_Color"), "Color");
        assert_eq!(pretty("fontSize"), "Font Size");
        assert_eq!(pretty("max_hp"), "Max hp");
    }

    #[test]
    fn short_names_and_numbers() {
        assert_eq!(short_name("Hud\\/Bar/Health#1"), "Health (2)");
        assert_eq!(short_name("A\\/B"), "A/B");
        assert_eq!(short_name("A/B\\#C"), "B#C");
        assert_eq!(number_text(120.0), "120");
        assert_eq!(number_text(-40.5), "-40.5");
        assert_eq!(number_text(0.123456), "0.1235");
        assert_eq!(hex_color(&[1.0, 0.5, 0.0, 1.0]), "#ff8000");
        assert_eq!(parse_hex("#ff8000"), Some([1.0, 128.0 / 255.0, 0.0]));
    }

    #[test]
    fn parent_names() {
        assert_eq!(
            parent_name("UICanvas/Menu/Start#1/Text").as_deref(),
            Some("Start (2)")
        );
        assert_eq!(parent_name("A\\/B/C").as_deref(), Some("A/B"));
        assert_eq!(parent_name("Top\\/Level"), None);
        assert_eq!(parent_name("Hud"), None);
    }
}
