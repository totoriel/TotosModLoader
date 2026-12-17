//! The live editor: the running game's objects in a tree, a live picture of the
//! game (click to select, drag to move), and an inspector for every component,
//! like a game engine's editor. In a mod's workspace the changes are recorded into
//! the mod (src-tauri/src/live_edits.rs); from the Create page it explores any
//! profile's game without keeping anything. The game side is the plugin in bridge/.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use leptos::{ev::PointerEvent, html, prelude::*, task::spawn_local};
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::{
    components::plural,
    ipc::{
        self, Edit, EditsView, FrameHeader, Inspected, LIVE_NOT_RUNNING, LiveComponent, LiveFound,
        LiveHello, LiveMember, LiveMoved, LiveNode, LiveScene, Target,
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
        count: usize,
        closed: bool,
    },
    Node {
        node: LiveNode,
        depth: usize,
        open: bool,
    },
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
    pending: (f64, f64),
    in_flight: bool,
    ended: bool,
    before: Option<Value>,
    result: Option<LiveMoved>,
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

async fn sleep(ms: i32) {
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
    }
}

/// Puts the game back as it was before a change (if the game is running and the
/// object is loaded). Best effort: the change is forgotten either way.
pub async fn revert(edit: &Edit) -> Result<(), String> {
    let target = match edit {
        Edit::Set { target, .. } | Edit::Enable { target, .. } | Edit::Active { target, .. } => {
            target
        }
        Edit::Create { made, .. } => made,
    };
    let id: Option<i64> = ipc::live(
        "resolve",
        json!({ "scene": target.scene, "path": target.path }),
    )
    .await?;
    let Some(id) = id else {
        return Ok(());
    };
    match edit {
        Edit::Set {
            component,
            index,
            member,
            before,
            ..
        } => {
            ipc::live::<Value>(
                "set",
                json!({ "id": id, "type": component, "index": index, "member": member, "value": before }),
            )
            .await?;
        }
        Edit::Enable {
            component,
            index,
            before,
            ..
        } => {
            ipc::live::<Value>(
                "enable",
                json!({ "id": id, "type": component, "index": index, "enabled": before }),
            )
            .await?;
        }
        Edit::Active { before, .. } => {
            ipc::live::<Value>("activate", json!({ "id": id, "active": before })).await?;
        }
        Edit::Create { .. } => {
            ipc::live::<Value>("delete", json!({ "id": id })).await?;
        }
    }
    Ok(())
}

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
    let state = AppState::get();
    let project = StoredValue::new(project);
    let connected = RwSignal::new(None::<LiveHello>);
    let status = RwSignal::new("Looking for the game…".to_owned());
    let scenes = RwSignal::new(Vec::<LiveScene>::new());
    let children = RwSignal::new(HashMap::<i64, Vec<LiveNode>>::new());
    let expanded = RwSignal::new(HashSet::<i64>::new());
    let closed_scenes = RwSignal::new(HashSet::<String>::new());
    let selected = RwSignal::new(None::<i64>);
    let inspected = RwSignal::new(None::<Inspected>);
    let inspect_error = RwSignal::new(None::<String>);
    let show_all = RwSignal::new(false);
    let folded = RwSignal::new(HashSet::<String>::new());
    let frame = RwSignal::new(None::<Frame>);
    let box_size = RwSignal::new((960.0, 540.0));
    let tool = RwSignal::new(Tool::Select);
    let query = RwSignal::new(String::new());
    let found = RwSignal::new(None::<Vec<LiveFound>>);
    let recording = RwSignal::new(project.with_value(Option::is_some));
    let adding = RwSignal::new(false);
    let picker = RwSignal::new(None::<Picker>);
    let picker_query = RwSignal::new(String::new());
    let picker_items = RwSignal::new(None::<Result<Vec<String>, String>>);
    let tree_width = RwSignal::new(recall("live.tree", 260.0, 160.0, 640.0));
    let inspector_width = RwSignal::new(recall("live.inspector", 340.0, 240.0, 760.0));
    let resizing = RwSignal::new(false);
    let drag = StoredValue::new(None::<Drag>);
    let last_click = StoredValue::new(None::<(f64, f64)>);

    let view_box = NodeRef::<html::Section>::new();
    let stage = NodeRef::<html::Div>::new();
    let tree_box = NodeRef::<html::Div>::new();
    let inspector_box = NodeRef::<html::Aside>::new();

    // --- Recording changes into the mod ---
    let record = move |edit: Edit| {
        let Some(id) = project.get_value() else {
            return;
        };
        if !recording.get_untracked() {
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
            if let Ok(list) = ipc::live::<Vec<LiveScene>>("scenes", json!({})).await {
                scenes.set(list);
                for id in expanded.get_untracked() {
                    load_children(id);
                }
            }
        })
    };
    let lost = move |message: String| {
        connected.set(None);
        frame.set(None);
        scenes.set(Vec::new());
        children.set(HashMap::new());
        expanded.set(HashSet::new());
        selected.set(None);
        inspected.set(None);
        found.set(None);
        status.set(message);
    };
    // News from the game: scenes loaded, or the game closed.
    Effect::new(move |_| {
        let (count, event) = state.live_event.get();
        if count == 0 || connected.get_untracked().is_none() {
            return;
        }
        match event.as_str() {
            "scenes" => load_scenes(),
            "closed" => lost(LIVE_NOT_RUNNING.to_owned()),
            _ => {}
        }
    });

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
                        closed_scenes.update(|s| {
                            s.remove(&info.scene);
                        });
                        for ancestor in &info.ancestors {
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

    // --- Talking to the game: connect, then pictures as fast as they come ---
    let alive = Arc::new(AtomicBool::new(true));
    {
        let alive = alive.clone();
        on_cleanup(move || {
            alive.store(false, Ordering::Relaxed);
            spawn_local(ipc::live_disconnect());
        });
    }
    spawn_local({
        let alive = alive.clone();
        async move {
            let mut shown: Vec<String> = Vec::new();
            let mut last_refresh = 0.0;
            while alive.load(Ordering::Relaxed) {
                if !visible.get_untracked() {
                    sleep(300).await;
                    continue;
                }
                if connected.get_untracked().is_none() {
                    let result = ipc::live_connect(&profile.get_untracked()).await;
                    if !alive.load(Ordering::Relaxed) {
                        break;
                    }
                    match result {
                        Ok(hello) => {
                            connected.set(Some(hello));
                            status.set(String::new());
                            load_scenes();
                        }
                        Err(e) => {
                            status.set(e);
                            sleep(1500).await;
                            continue;
                        }
                    }
                }
                let width = view_box.get_untracked().map_or(960.0, |el| {
                    let r = el.get_bounding_client_rect();
                    box_size.set((r.width(), r.height()));
                    r.width()
                });
                let wanted = (width * window().device_pixel_ratio())
                    .round()
                    .clamp(320.0, 1920.0) as u32;
                let result = ipc::live_frame(wanted, selected.get_untracked()).await;
                if !alive.load(Ordering::Relaxed) {
                    if let Ok((_, url)) = result {
                        let _ = web_sys::Url::revoke_object_url(&url);
                    }
                    break;
                }
                match result {
                    Ok((header, url)) => {
                        frame.set(Some(Frame {
                            url: url.clone(),
                            header,
                        }));
                        shown.push(url);
                        // The picture before the one on screen is no longer needed.
                        while shown.len() > 2 {
                            let _ = web_sys::Url::revoke_object_url(&shown.remove(0));
                        }
                    }
                    Err(e) if e == LIVE_NOT_RUNNING => {
                        lost(e);
                        continue;
                    }
                    Err(e) => {
                        status.set(e);
                        sleep(800).await;
                        continue;
                    }
                }
                // Keep the inspector's values fresh (things move in a game).
                let now = js_sys::Date::now();
                if now - last_refresh > 700.0 {
                    last_refresh = now;
                    if let Some(id) = selected.get_untracked()
                        && !editing()
                        && drag.with_value(Option::is_none)
                        && picker.with_untracked(Option::is_none)
                    {
                        inspect(id, false);
                    }
                }
                sleep(30).await;
            }
            for url in shown {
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
    let stage_point = move |ev: &PointerEvent| {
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
    let pointer_down = move |ev: PointerEvent| {
        if ev.button() != 0 || connected.get_untracked().is_none() {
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
        drag.set_value(Some(Drag {
            start: (x, y),
            last: (x, y),
            scale: screen_w / w.max(1.0),
            moving: selected.get_untracked().is_some()
                && (tool.get_untracked() == Tool::Move || inside),
            ..Drag::default()
        }));
    };
    let pointer_move = move |ev: PointerEvent| {
        let Some(mut d) = drag.get_value() else {
            return;
        };
        let Some((x, y, _, _)) = stage_point(&ev) else {
            return;
        };
        if !d.moved && (x - d.start.0).hypot(y - d.start.1) > 3.0 {
            d.moved = true;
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
            if let Some((x, y, w, h)) = stage_point(&ev) {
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
        fn push(
            out: &mut Vec<Row>,
            node: &LiveNode,
            depth: usize,
            open: &HashSet<i64>,
            kids: &HashMap<i64, Vec<LiveNode>>,
        ) {
            let is_open = open.contains(&node.id);
            out.push(Row::Node {
                node: node.clone(),
                depth,
                open: is_open,
            });
            if is_open && let Some(list) = kids.get(&node.id) {
                for child in list {
                    push(out, child, depth + 1, open, kids);
                }
            }
        }
        let open = expanded.get();
        let closed = closed_scenes.get();
        let mut out = Vec::new();
        children.with(|kids| {
            scenes.with(|list| {
                for scene in list {
                    let is_closed = closed.contains(&scene.name);
                    out.push(Row::Scene {
                        name: scene.name.clone(),
                        active: scene.active,
                        count: scene.roots.len(),
                        closed: is_closed,
                    });
                    if !is_closed {
                        for root in &scene.roots {
                            push(&mut out, root, 0, &open, kids);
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
            closed,
            count,
            ..
        } => format!("s{name}:{closed}:{count}"),
        Row::Node { node, open, depth } => format!(
            "n{}:{}:{}:{}:{}:{}:{depth}",
            node.id, node.name, node.active, node.visible, node.kids, open
        ),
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
    let member_editor = move |slot: Slot, member: LiveMember| -> AnyView {
        let readonly = member.readonly;
        let kind = member.kind.clone();
        let commit = {
            let (slot, member) = (slot.clone(), member.clone());
            Callback::new(move |value: Value| set_member(slot.clone(), member.clone(), value))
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

    let component_view = move |c: LiveComponent| {
        let key = StoredValue::new(format!("{}#{}", c.full, c.index));
        let is_folded = move || key.with_value(|k| folded.with(|f| f.contains(k)));
        let slot = Slot {
            full: c.full.clone(),
            index: c.index,
            public: c.public,
        };
        let enable_slot = slot.clone();
        let title = if c.index > 0 {
            format!("{} ({})", c.type_name, c.index + 1)
        } else {
            c.type_name.clone()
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
                    <span class="insp-arrow">{move || if is_folded() { "▸" } else { "▾" }}</span>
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
                                view! {
                                    <div class="insp-row" class:readonly=m.readonly>
                                        <span class="insp-label" title=tip>{label}</span>
                                        <div class="insp-value">{member_editor(slot.clone(), m.clone())}</div>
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

    view! {
        <div
            class="live"
            class:resizing=move || resizing.get()
            style:grid-template-columns=move || {
                format!("{}px 8px minmax(0, 1fr) 8px {}px", tree_width.get(), inspector_width.get())
            }
        >
            // The object tree
            <aside class="live-tree">
                <form class="live-search" on:submit=move |ev| {
                    ev.prevent_default();
                    search();
                }>
                    <input
                        class="input small"
                        type="search"
                        placeholder="Find an object by name…"
                        prop:value=move || query.get()
                        disabled=move || connected.get().is_none()
                        on:input=move |ev| {
                            query.set(event_target_value(&ev));
                            if query.with_untracked(String::is_empty) {
                                found.set(None);
                            }
                        }
                    />
                </form>
                <div class="live-rows" node_ref=tree_box>
                    {move || match found.get() {
                        Some(list) => {
                            let count = list.len();
                            view! {
                                <div class="live-found-head">
                                    <span>{format!("{} found", plural(count, "object"))}</span>
                                    <button class="icon-button" title="Back to the tree" on:click=move |_| {
                                        found.set(None);
                                        query.set(String::new());
                                    }>"×"</button>
                                </div>
                                {list
                                    .into_iter()
                                    .map(|f| {
                                        let id = f.id;
                                        view! {
                                            <button
                                                class="live-row found"
                                                class:selected=move || selected.get() == Some(id)
                                                class:hidden-object=!f.visible
                                                title=format!("{} · {}", f.scene.clone().unwrap_or_default(), f.path)
                                                on:click=move |_| select(Some(id), true)
                                            >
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
                                    Row::Scene { name, active, count, closed } => {
                                        let scene = name.clone();
                                        view! {
                                            <button
                                                class="live-scene"
                                                title=if active { "The active scene" } else { "A loaded scene" }
                                                on:click=move |_| closed_scenes.update(|s| {
                                                    if !s.remove(&scene) {
                                                        s.insert(scene.clone());
                                                    }
                                                })
                                            >
                                                <span class="live-arrow">{if closed { "▸" } else { "▾" }}</span>
                                                <span class="live-scene-name">{name}</span>
                                                {active.then(|| view! { <span class="chip">"active"</span> })}
                                                <span class="hint">{count}</span>
                                            </button>
                                        }
                                            .into_any()
                                    }
                                    Row::Node { node, depth, open } => {
                                        let id = node.id;
                                        let shown = node.active;
                                        view! {
                                            <div
                                                class="live-row"
                                                class:selected=move || selected.get() == Some(id)
                                                class:hidden-object=!node.visible
                                                data-id=id.to_string()
                                                style:padding-left=format!("{}px", 8 + depth * 14)
                                                on:click=move |_| select(Some(id), false)
                                            >
                                                <span
                                                    class="live-arrow"
                                                    class:empty={node.kids == 0}
                                                    on:click=move |ev| {
                                                        ev.stop_propagation();
                                                        toggle_node(id);
                                                    }
                                                >
                                                    {if node.kids == 0 { "" } else if open { "▾" } else { "▸" }}
                                                </span>
                                                <span class=format!("live-icon icon-{}", node.icon)></span>
                                                <span class="live-name">{node.name.clone()}</span>
                                                {node.made.then(|| view! { <span class="live-made" title="Added in the live editor">"new"</span> })}
                                                <button
                                                    class="live-eye"
                                                    class:off=!shown
                                                    title=if shown { "Hide it" } else { "Show it" }
                                                    on:click=move |ev| {
                                                        ev.stop_propagation();
                                                        set_active(id, !shown, shown);
                                                    }
                                                >
                                                    {if shown { "●" } else { "○" }}
                                                </button>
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
            {splitter(tree_width, resizing, Edge::Columns, 160.0, || 640.0, 260.0, "live.tree")}

            // The game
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
                    <select
                        class="select tiny"
                        title="Game speed"
                        disabled=move || connected.get().is_none()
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
                            disabled=move || connected.get().is_none()
                            on:click=move |_| adding.update(|a| *a = !*a)
                        >
                            "+ Add"
                        </button>
                        <Show when=move || adding.get()>
                            <div class="add-menu card" on:mouseleave=move |_| adding.set(false)>
                                <p class="hint">"Added inside the selected object (a canvas always goes on top)."</p>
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
                    {has_project.then(|| view! {
                        <button
                            class="rec"
                            class:on=move || recording.get()
                            title="While on, what you change here is kept in your mod (see Changes below)"
                            on:click=move |_| recording.update(|r| *r = !*r)
                        >
                            <span class="rec-dot"></span>
                            {move || if recording.get() { "Recording into the mod" } else { "Not recording" }}
                        </button>
                    })}
                    <span class="live-game hint">
                        {move || connected.get().map(|h| {
                            let size = h.screen.iter().map(u32::to_string).collect::<Vec<_>>().join("×");
                            format!("{} · Unity {} · {size}", h.game, h.unity)
                        })}
                    </span>
                </div>
                <section class="live-view" node_ref=view_box>
                    <Show
                        when=move || connected.get().is_some()
                        fallback=move || view! {
                            <div class="live-waiting">
                                <div class="live-waiting-icon"></div>
                                <h3>"Start the game to edit it live"</h3>
                                <p>
                                    {move || format!(
                                        "The live editor works inside the running game. “{start_label}” starts it with the “{}” profile and the live editor.",
                                        profile_name()
                                    )}
                                </p>
                                <button class="button primary" disabled=move || state.busy.get() on:click=move |_| start.run(())>
                                    {start_label}
                                </button>
                                <p class="hint">{move || status.get()}</p>
                            </div>
                        }
                    >
                        <div
                            class="live-stage"
                            class:moving=move || tool.get() == Tool::Move
                            node_ref=stage
                            style:width=move || fit.get().map(|(w, _, _)| format!("{w}px"))
                            style:height=move || fit.get().map(|(_, h, _)| format!("{h}px"))
                            on:pointerdown=pointer_down
                            on:pointermove=pointer_move
                            on:pointerup=pointer_up
                            on:pointercancel=move |_| drag.set_value(None)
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
                            <Show when=move || frame.with(|f| f.is_none())>
                                <p class="live-loading">"Waiting for the game's picture…"</p>
                            </Show>
                        </div>
                    </Show>
                </section>
                <p class="live-help hint">
                    "Click something to select it · click the same spot again for what's underneath · drag the selected thing to move it"
                </p>
            </div>
            {splitter(inspector_width, resizing, Edge::ColumnsRight, 240.0, || 760.0, 340.0, "live.inspector")}

            // The inspector
            <aside class="live-inspector" node_ref=inspector_box>
                {move || match (inspected.get(), inspect_error.get()) {
                    (Some(info), _) => {
                        let id = info.id;
                        let active = info.active;
                        let path = format!("{} · {}", info.scene, info.path);
                        let copy_path = info.path.clone();
                        let rename_info = info.clone();
                        let delete_info = info.clone();
                        view! {
                            <div class="insp-head">
                                <input
                                    type="checkbox"
                                    class="insp-check"
                                    title="Shown in the game"
                                    prop:checked=active
                                    on:change=move |ev| set_active(id, event_target_checked(&ev), active)
                                />
                                {if info.made {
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
                                    view! { <h3 class="insp-name">{info.name.clone()}</h3> }.into_any()
                                }}
                                {info.made.then(|| view! {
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
                            <div class="insp-meta">
                                <span class="hint">{format!("Layer {}", info.layer)}</span>
                                <label class="insp-all">
                                    <input type="checkbox" prop:checked=move || show_all.get() on:change=move |ev| show_all.set(event_target_checked(&ev))/>
                                    "Show private fields"
                                </label>
                            </div>
                            {info.components.into_iter().map(component_view).collect_view()}
                        }
                            .into_any()
                    }
                    (None, Some(e)) => view! { <p class="live-empty">{e}</p> }.into_any(),
                    (None, None) if selected.get().is_some() => {
                        view! { <p class="live-empty">"Reading…"</p> }.into_any()
                    }
                    (None, None) => view! {
                        <div class="live-empty">
                            <h3>"Inspector"</h3>
                            <p>"Click something in the game picture, or pick it in the tree, to see and change everything about it."</p>
                        </div>
                    }
                        .into_any(),
                }}
            </aside>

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
        </div>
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
                            "No changes yet. Change something in the Live game tab while recording, and it's kept here and "
                            "written into your mod (LiveEdits/LiveEdits.cs), so players get it too."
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
}
