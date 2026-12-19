//! The mod workspace, laid out like a game engine's editor and taking the whole
//! window: menus, the main screens (Code, Game, Publish) and the run buttons on
//! top; the game's objects and the mod's files docked on the left, the inspector
//! on the right, and build output, problems, the game log and the live editor's
//! changes in the panel under the main screen.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;

use leptos::{
    ev::{PointerEvent, SubmitEvent},
    html,
    prelude::*,
    task::spawn_local,
};
use wasm_bindgen::JsCast;

use crate::{
    components::{Icon, plural},
    editor::{CodeEditorView, Editor},
    ipc::{self, EditsView, FileEntry, Problem, ProjectInfo, PublishReport},
    pages::{
        create::{BEPINEX_DOCS, HARMONY_DOCS},
        game_log::LogView,
        live_editor::{ChangesView, LiveSetup, live_parts, sleep},
    },
    state::AppState,
};

const THUNDERSTORE_UPLOAD: &str = "https://thunderstore.io/package/create/";

#[derive(Clone, PartialEq)]
struct Tab {
    path: String,
    dirty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Output,
    Problems,
    GameLog,
    Changes,
    /// Code typed here runs in the game (Lua and Python mods).
    Console,
    /// Where a Lua script is paused, and its variables (Lua mods).
    Debugger,
}

/// Where a Lua script is paused, from the runtime's debugger (lua/Debugger.cs).
#[derive(Clone, PartialEq, Deserialize)]
struct DebugState {
    paused: bool,
    /// The mod's folder in the game ("Team-Name").
    #[serde(default, rename = "mod")]
    in_mod: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: u32,
    #[serde(default)]
    stack: Vec<DebugFrame>,
    #[serde(default)]
    locals: Vec<DebugLocal>,
    /// The values of the watches typed in the Debugger panel.
    #[serde(default)]
    watches: Vec<DebugLocal>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct DebugFrame {
    name: String,
    file: String,
    line: u32,
}

#[derive(Clone, PartialEq, Deserialize)]
struct DebugLocal {
    name: String,
    value: String,
}

/// A project's breakpoints, kept between sessions: file → lines.
fn saved_breakpoints(project: &str) -> HashMap<String, Vec<u32>> {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| {
            storage
                .get_item(&format!("breakpoints.{project}"))
                .ok()
                .flatten()
        })
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The Debugger panel's watches (expressions shown at each pause), kept between sessions.
fn saved_watches(project: &str) -> Vec<String> {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| {
            storage
                .get_item(&format!("watches.{project}"))
                .ok()
                .flatten()
        })
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_watches(project: &str, watches: &[String]) {
    if let (Ok(Some(storage)), Ok(text)) =
        (window().local_storage(), serde_json::to_string(watches))
    {
        let _ = storage.set_item(&format!("watches.{project}"), &text);
    }
}

fn save_breakpoints(project: &str, breakpoints: &HashMap<String, Vec<u32>>) {
    if let (Ok(Some(storage)), Ok(text)) =
        (window().local_storage(), serde_json::to_string(breakpoints))
    {
        let _ = storage.set_item(&format!("breakpoints.{project}"), &text);
    }
}

/// A line of the console.
#[derive(Clone, PartialEq)]
struct ConsoleLine {
    /// "typed", "output", "warning" or "error".
    kind: &'static str,
    text: String,
}

/// The main screen, in the middle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Code,
    /// The running game (the live editor's picture).
    Game,
    Publish,
}

/// The top bar's menus.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Mod,
    Help,
}

// 24×24 stroke icons, like the launcher's own (app.rs).
const CODE_ICON: &str = r#"<svg viewBox="0 0 24 24"><path d="m8.5 7-5 5 5 5"/><path d="m15.5 7 5 5-5 5"/><path d="m13.5 4.5-3 15"/></svg>"#;
const GAME_ICON: &str = r#"<svg viewBox="0 0 24 24"><rect x="3" y="4.5" width="18" height="12.5" rx="2"/><path d="M8.5 20.5h7M12 17v3.5"/></svg>"#;
const PUBLISH_ICON: &str = r#"<svg viewBox="0 0 24 24"><path d="M12 15V4.5"/><path d="m7.5 9 4.5-4.5L16.5 9"/><path d="M4.5 14.5v4a1.5 1.5 0 0 0 1.5 1.5h12a1.5 1.5 0 0 0 1.5-1.5v-4"/></svg>"#;
const PLAY_ICON: &str = r#"<svg viewBox="0 0 24 24"><path d="M8 5.5v13l10.5-6.5z"/></svg>"#;

#[component]
pub fn Workspace(
    project: ProjectInfo,
    open: RwSignal<Option<ProjectInfo>>,
    #[prop(into)] visible: Signal<bool>,
) -> impl IntoView {
    let state = AppState::get();
    let id = StoredValue::new(project.id.clone());
    let dev_profile = StoredValue::new(project.dev_profile.clone());
    let is_rust = project.is_rust();
    let files = RwSignal::new(Vec::<FileEntry>::new());
    let collapsed = RwSignal::new(HashSet::from([".github".to_owned(), ".config".to_owned()]));
    let tabs = RwSignal::new(Vec::<Tab>::new());
    let active = RwSignal::new(None::<String>);
    let problems = RwSignal::new(Vec::<Problem>::new());
    let panel = RwSignal::new(Panel::Output);
    let screen = RwSignal::new(Screen::Code);
    let menu = RwSignal::new(None::<Menu>);
    let report = RwSignal::new(None::<Result<PublishReport, String>>);
    let new_file = RwSignal::new(None::<String>);
    let confirm_close = RwSignal::new(None::<String>);
    // Errors as you type, by file; fresher than the last build's, so shown first.
    let live = RwSignal::new(HashMap::<String, Vec<Problem>>::new());
    // Dock and panel sizes, remembered between sessions.
    let left_width = RwSignal::new(recall("workspace.files", 260.0, 180.0, 560.0));
    let files_height = RwSignal::new(recall("workspace.files.height", 300.0, 90.0, 1200.0));
    let inspector_width = RwSignal::new(recall("workspace.inspector", 320.0, 240.0, 640.0));
    let panel_height = RwSignal::new(recall("workspace.panel", 230.0, 90.0, 900.0));
    let resizing = RwSignal::new(false);
    // The launcher's own pages make way while the mod is open.
    state.editing.set(true);
    on_cleanup(move || state.editing.set(false));
    let edits = RwSignal::new(EditsView::default());
    spawn_local(async move {
        if let Ok(view) = ipc::live_edits(&id.get_value()).await {
            edits.set(view);
        }
    });

    let refresh_files = move || {
        spawn_local(async move {
            match ipc::project_files(&id.get_value()).await {
                Ok(list) => files.set(list),
                Err(e) => state.notify(e, true),
            }
        })
    };
    refresh_files();
    // The live editor's code file comes and goes with the first and last change.
    let has_live_code = Memo::new(move |_| edits.with(|e| e.code.is_some()));
    Effect::new(move |previous: Option<bool>| {
        let now = has_live_code.get();
        if previous.is_some_and(|before| before != now) {
            refresh_files();
        }
        now
    });

    let problems_in = move |path: &str| {
        if let Some(found) = live.with_untracked(|l| l.get(path).cloned()) {
            return found;
        }
        problems.with_untracked(|all| {
            all.iter()
                .filter(|p| p.file.as_deref() == Some(path))
                .cloned()
                .collect::<Vec<_>>()
        })
    };

    // --- Editing and saving ---
    let editor_slot = StoredValue::new_local(None::<Editor>);
    // Returns whether a script mod's file also went into its test profile (see ipc).
    let save_file = move |path: String| async move {
        let Some(editor) = editor_slot.get_value() else {
            return Ok(false);
        };
        let Some(text) = editor.text(&path) else {
            return Ok(false);
        };
        let mirrored = ipc::write_project_file(&id.get_value(), &path, &text).await?;
        tabs.update(|all| {
            if let Some(tab) = all.iter_mut().find(|t| t.path == path) {
                tab.dirty = false;
            }
        });
        Ok::<bool, String>(mirrored)
    };
    let save_all = move || async move {
        let dirty: Vec<String> = tabs.with_untracked(|all| {
            all.iter()
                .filter(|t| t.dirty)
                .map(|t| t.path.clone())
                .collect()
        });
        for path in dirty {
            save_file(path).await?;
        }
        Ok::<(), String>(())
    };
    // Sends a C#, Lua, Python or Rust file's text to be checked; its errors come back as you type.
    let send_text = move |path: String| {
        if ![".cs", ".lua", ".py", ".rs"]
            .iter()
            .any(|ext| path.ends_with(ext))
        {
            return;
        }
        let Some(text) = editor_slot.get_value().and_then(|e| e.text(&path)) else {
            return;
        };
        spawn_local(async move { ipc::code_update(&id.get_value(), &path, &text).await });
    };
    let typing = StoredValue::new(0u32);
    // --- The Lua debugger: breakpoints here, pauses in the game ---
    let installed_as = StoredValue::new(format!("{}-{}", project.team, project.name));
    let breakpoints = RwSignal::new(saved_breakpoints(&project.id));
    let paused = RwSignal::new(None::<DebugState>);
    let watches = RwSignal::new(saved_watches(&project.id));
    let watch_input = RwSignal::new(String::new());
    let send_watches = move || {
        spawn_local(async move {
            let code = watches.get_untracked().join("\n");
            let _ = ipc::live::<serde_json::Value>(
                "lua-debug-watches",
                serde_json::json!({ "code": code }),
            )
            .await;
        })
    };
    let set_watches = move |list: Vec<String>| {
        save_watches(&id.get_value(), &list);
        watches.set(list);
        send_watches();
    };
    let send_breakpoints = move |file: String, lines: Vec<u32>| {
        spawn_local(async move {
            let lines = lines
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let _ = ipc::live::<serde_json::Value>(
                "lua-debug-breakpoints",
                serde_json::json!({ "mod": installed_as.get_value(), "file": file, "lines": lines }),
            )
            .await;
        })
    };
    let debug = move |action: &'static str| {
        spawn_local(async move {
            if let Err(e) = ipc::live::<serde_json::Value>(
                "lua-debug-command",
                serde_json::json!({ "action": action }),
            )
            .await
            {
                state.notify(e, true);
            }
        })
    };
    let editor =
        Editor::new(
            move |key: String| {
                let already =
                    tabs.with_untracked(|all| all.iter().any(|t| t.path == key && t.dirty));
                if !already {
                    tabs.update(|all| {
                        if let Some(tab) = all.iter_mut().find(|t| t.path == key) {
                            tab.dirty = true;
                        }
                    });
                }
                // Check for errors once typing pauses.
                typing.update_value(|n| *n += 1);
                let this_edit = typing.get_value();
                set_timeout(
                    move || {
                        if typing.get_value() == this_edit {
                            send_text(key);
                        }
                    },
                    Duration::from_millis(600),
                );
            },
            move |key: String| {
                spawn_local(async move {
                    match save_file(key).await {
                        // A Rust mod's build goes to the test profile ("rust-built" says
                        // how it went).
                        Ok(true) if is_rust => {
                            state.notify("Saved. Building it for the game…", false);
                        }
                        // A script mod starts again in the running game with what was saved.
                        Ok(true) if ipc::game_running().await => {
                            state.notify("Saved. The game starts the mod again with it.", false);
                        }
                        Ok(_) => {}
                        Err(e) => state.notify(e, true),
                    }
                })
            },
        )
        .with_suggestions(
            move |file: String, text: String, line, col, invoked| async move {
                ipc::code_complete(&id.get_value(), &file, &text, line, col, invoked).await
            },
            move |_file: String, key: String| async move {
                ipc::code_details(&id.get_value(), &key).await
            },
        )
        .with_breakpoints(move |file: String, lines: Vec<u32>| {
            let changed = breakpoints.with_untracked(|all| {
                all.get(&file)
                    .map_or(!lines.is_empty(), |now| *now != lines)
            });
            if !changed {
                return;
            }
            breakpoints.update(|all| {
                if lines.is_empty() {
                    all.remove(&file);
                } else {
                    all.insert(file.clone(), lines.clone());
                }
                save_breakpoints(&id.get_value(), all);
            });
            send_breakpoints(file, lines);
        });
    editor_slot.set_value(Some(editor));

    // Code suggestions run while the project is open.
    spawn_local(async move {
        let _ = ipc::code_start(&id.get_value()).await;
    });
    on_cleanup(move || spawn_local(ipc::code_stop()));
    let code_status = move || {
        state
            .code_status
            .with(|s| s.as_ref().filter(|s| s.project == id.get_value()).cloned())
    };
    // Once the server runs, give it the open C# files so it checks them right away.
    Effect::new(move |_| {
        if code_status().is_some_and(|s| s.state == "loading" || s.state == "ready") {
            for tab in tabs.get_untracked() {
                send_text(tab.path);
            }
        }
    });
    // Errors as you type, from the server.
    Effect::new(move |_| {
        let Some(found) = state.code_problems.get() else {
            return;
        };
        if found.project != id.get_value() {
            return;
        }
        let file = found.file.clone();
        let list: Vec<Problem> = found
            .problems
            .into_iter()
            .map(|p| Problem {
                file: Some(file.clone()),
                line: p.line,
                col: p.col,
                severity: p.severity,
                code: p.code,
                message: p.message,
            })
            .collect();
        live.update(|l| {
            l.insert(file.clone(), list.clone());
        });
        if active.get_untracked().as_deref() == Some(file.as_str()) {
            editor.show_problems(&list);
        }
    });
    // A Rust mod built after a save, for the running game (not one from before this opened).
    Effect::new(move |seen: Option<()>| {
        let Some(built) = state.rust_built.get() else {
            return;
        };
        if seen.is_none() || built.project != id.get_value() {
            return;
        }
        problems.set(built.problems.clone());
        if let Some(path) = active.get_untracked() {
            editor.show_problems(&problems_in(&path));
        }
        if !built.success {
            panel.set(Panel::Problems);
        }
        state.notify(built.message, !built.success);
    });

    // Opens a file in a tab (or switches to it), and optionally jumps to a line.
    let open_file = move |path: String, at: Option<(u32, u32)>| {
        let show = move |path: String| {
            active.set(Some(path.clone()));
            editor.show_problems(&problems_in(&path));
            if path.ends_with(".lua") {
                let lines =
                    breakpoints.with_untracked(|all| all.get(&path).cloned().unwrap_or_default());
                editor.set_breakpoints(&path, &lines);
            }
            if let Some((line, col)) = at {
                editor.go_to(line, col);
            }
        };
        if tabs.with_untracked(|all| all.iter().any(|t| t.path == path)) {
            editor.open(&path, "", "text");
            show(path);
            return;
        }
        spawn_local(async move {
            match ipc::read_project_file(&id.get_value(), &path).await {
                Ok(content) => {
                    editor.open(&path, &content.text, &content.language);
                    tabs.update(|all| {
                        all.push(Tab {
                            path: path.clone(),
                            dirty: false,
                        })
                    });
                    send_text(path.clone());
                    show(path);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };

    let close_tab = move |path: String| {
        let dirty = tabs.with_untracked(|all| all.iter().any(|t| t.path == path && t.dirty));
        if dirty && confirm_close.get_untracked().as_deref() != Some(path.as_str()) {
            confirm_close.set(Some(path));
            state.notify(
                "Unsaved changes. Press Ctrl+S to save, or click × again to close without saving.",
                false,
            );
            return;
        }
        confirm_close.set(None);
        editor.close(&path);
        tabs.update(|all| all.retain(|t| t.path != path));
        if active.get_untracked().as_deref() == Some(path.as_str()) {
            match tabs.with_untracked(|all| all.last().map(|t| t.path.clone())) {
                Some(next) => open_file(next, None),
                None => active.set(None),
            }
        }
    };

    // Open where every mod starts right away: main.lua, main.py, or the plugin class.
    {
        let plugin = project
            .entry_file()
            .map_or_else(|| format!("{}Plugin.cs", project.id), str::to_owned);
        Effect::new(move |_| {
            if files.with(|all| all.iter().any(|f| f.path == plugin))
                && active.get_untracked().is_none()
            {
                open_file(plugin.clone(), None);
            }
        });
    }

    // --- Build, test, publish ---
    // `restart` closes the running game, but only once the build has worked.
    let build = move |and_play: bool, restart: bool| {
        let task = if and_play {
            "Building and starting the game…"
        } else {
            "Building…"
        };
        state.run_as(task, move || async move {
            save_all().await?;
            state.dotnet_output.set(Vec::new());
            panel.set(Panel::Output);
            let result = ipc::build_project(&id.get_value()).await?;
            problems.set(result.problems.clone());
            if let Some(path) = active.get_untracked() {
                editor.show_problems(&problems_in(&path));
            }
            refresh_files();
            let count = |level: &str| {
                result
                    .problems
                    .iter()
                    .filter(|p| p.severity == level)
                    .count()
            };
            if !result.success {
                panel.set(Panel::Problems);
                return Err(match count("error") {
                    0 => "The build failed. See Output for details.".to_owned(),
                    n => format!(
                        "The build failed with {}. See Problems.",
                        plural(n, "error")
                    ),
                });
            }
            if and_play {
                if restart {
                    state.task.set(Some("Restarting the game…".to_owned()));
                    ipc::close_game().await?;
                }
                let message = ipc::play_project(&id.get_value(), true).await?;
                panel.set(Panel::GameLog);
                return Ok(message);
            }
            Ok(match count("warning") {
                0 => format!("Built in {:.0} s.", result.seconds),
                n => format!(
                    "Built in {:.0} s, with {}.",
                    result.seconds,
                    plural(n, "warning")
                ),
            })
        });
    };
    let test_in_game = move || {
        spawn_local(async move {
            if ipc::game_running().await {
                state.confirm(
                    "Restart the game?",
                    "Silksong is already running. Restart it with your new build? Anything since your last save in the game will be lost.",
                    "Restart with my changes",
                    move || build(true, true),
                );
            } else {
                build(true, false);
            }
        })
    };
    // Opens a file the user asked for, on the Code screen.
    let show_file = move |path: String, at: Option<(u32, u32)>| {
        screen.set(Screen::Code);
        open_file(path, at);
    };
    let save_everything = move || {
        spawn_local(async move {
            if let Err(e) = save_all().await {
                state.notify(e, true);
            }
        })
    };
    // Lua mods: ask the game whether a script is paused (the runtime answers even while
    // the game is frozen), and show where. The game gets the breakpoints when it starts.
    if project.is_lua() {
        let alive = Arc::new(AtomicBool::new(true));
        {
            let alive = alive.clone();
            on_cleanup(move || alive.store(false, Ordering::Relaxed));
        }
        spawn_local(async move {
            let mut reachable = false;
            let mut shown: Option<(String, u32)> = None;
            while alive.load(Ordering::Relaxed) {
                sleep(if shown.is_some() { 250 } else { 500 }).await;
                if !alive.load(Ordering::Relaxed) {
                    break;
                }
                if !visible.get_untracked() {
                    continue;
                }
                let answer = ipc::live::<String>("lua-debug-state", serde_json::json!({})).await;
                let state = match answer {
                    Ok(text) => {
                        if !reachable {
                            reachable = true;
                            for (file, lines) in breakpoints.get_untracked() {
                                send_breakpoints(file, lines);
                            }
                            send_watches();
                        }
                        serde_json::from_str::<DebugState>(&text)
                            .ok()
                            .filter(|s| s.paused && s.in_mod == installed_as.get_value())
                    }
                    Err(_) => {
                        reachable = false;
                        None
                    }
                };
                let at = state.as_ref().map(|s| (s.file.clone(), s.line));
                if at != shown {
                    if let Some((file, _)) = &shown {
                        editor.show_paused(file, None);
                    }
                    if let Some((file, line)) = &at
                        && !file.is_empty()
                    {
                        show_file(file.clone(), Some((*line, 1)));
                        panel.set(Panel::Debugger);
                    }
                    shown = at.clone();
                }
                // Again each time: the file may only just have opened.
                if let Some((file, line)) = &at {
                    editor.show_paused(file, Some(*line));
                }
                if paused.with_untracked(|p| *p != state) {
                    paused.set(state);
                }
            }
        });
    }

    let check_publish = move || {
        screen.set(Screen::Publish);
        report.set(None);
        spawn_local(async move {
            if let Err(e) = save_all().await {
                state.notify(e, true);
            }
            report.set(Some(ipc::publish_check(&id.get_value()).await));
        });
    };
    let dev_kit = move || {
        state.run_as("Adding debugging tools…", move || async move {
            ipc::install_dev_kit(&dev_profile.get_value()).await
        })
    };
    let open_folder = move |packages: bool| {
        spawn_local(async move {
            if let Err(e) = ipc::open_project_folder(&id.get_value(), packages).await {
                state.notify(e, true);
            }
        })
    };
    let open_link = move |url: &'static str| {
        spawn_local(async move {
            if let Err(e) = ipc::open_url(url).await {
                state.notify(e, true);
            }
        })
    };
    let leave = move || {
        if tabs.with_untracked(|all| all.iter().any(|t| t.dirty)) {
            state.notify(
                "Save your changes first (Ctrl+S), or close their tabs.",
                true,
            );
            return;
        }
        spawn_local(ipc::code_stop());
        open.set(None);
    };
    let create_file = move |ev: SubmitEvent| {
        ev.prevent_default();
        let Some(path) = new_file.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match ipc::new_project_file(&id.get_value(), &path).await {
                Ok(created) => {
                    new_file.set(None);
                    refresh_files();
                    show_file(created, None);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };

    // Keep the build output scrolled to its end.
    let output_box = NodeRef::<html::Pre>::new();
    Effect::new(move |_| {
        state.dotnet_output.track();
        request_animation_frame(move || {
            if let Some(el) = output_box.get_untracked() {
                el.set_scroll_top(el.scroll_height());
            }
        });
    });

    let shown_files = move || {
        let closed = collapsed.get();
        files.with(|all| {
            all.iter()
                .filter(|f| !closed.iter().any(|c| f.path.starts_with(&format!("{c}/"))))
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let numbered_problems = move || problems.get().into_iter().enumerate().collect::<Vec<_>>();
    let busy = move || state.busy.get();
    let any_dirty = move || tabs.with(|all| all.iter().any(|t| t.dirty));
    let counts = move || {
        problems.with(|all| {
            (
                all.iter().filter(|p| p.severity == "error").count(),
                all.iter().filter(|p| p.severity != "error").count(),
            )
        })
    };

    // Room left for the main screen when panels grow.
    let window_height = || {
        window()
            .inner_height()
            .ok()
            .and_then(|h| h.as_f64())
            .unwrap_or(900.0)
    };
    let panel_max = move || window_height() - 220.0;
    let files_max = move || window_height() - 200.0;

    // The live editor's pieces, placed in the docks below. It stays connected while
    // the workspace is open; the game's picture only comes on the Game screen.
    let is_lua = project.is_lua();
    let is_script = project.is_script();
    let language_name = project.language_name();
    // What a script mod can do: its runtime's guide.
    let guide: Option<&'static str> = match language_name {
        "Lua" => Some("https://github.com/totoriel/TotosModLoader/blob/main/lua/README.md"),
        "Python" => Some("https://github.com/totoriel/TotosModLoader/blob/main/python/README.md"),
        "Rust" => Some("https://github.com/totoriel/TotosModLoader/blob/main/rust/README.md"),
        _ => None,
    };

    // --- The console: a line of Lua or Python, run in the game through the live editor ---
    let console_language = StoredValue::new(project.kind.clone());
    let console = RwSignal::new(Vec::<ConsoleLine>::new());
    let console_input = RwSignal::new(String::new());
    let history = StoredValue::new(Vec::<String>::new());
    let history_at = StoredValue::new(None::<usize>);
    let console_box = NodeRef::<html::Div>::new();
    let console_add = move |kind: &'static str, text: String| {
        console.update(|lines| {
            lines.push(ConsoleLine { kind, text });
            let extra = lines.len().saturating_sub(500);
            lines.drain(..extra);
        });
        request_animation_frame(move || {
            if let Some(el) = console_box.get_untracked() {
                el.set_scroll_top(el.scroll_height());
            }
        });
    };
    let console_run = move |ev: SubmitEvent| {
        ev.prevent_default();
        let code = console_input.get_untracked();
        if code.trim().is_empty() {
            return;
        }
        console_input.set(String::new());
        history.update_value(|h| {
            if h.last() != Some(&code) {
                h.push(code.clone());
            }
        });
        history_at.set_value(None);
        console_add("typed", code.clone());
        spawn_local(async move {
            match ipc::script_console(&console_language.get_value(), &code).await {
                Ok(answer) => {
                    for line in answer.lines() {
                        if let Some(rest) = line.strip_prefix("error: ") {
                            console_add("error", rest.to_owned());
                        } else if let Some(rest) = line.strip_prefix("warning: ") {
                            console_add("warning", rest.to_owned());
                        } else {
                            console_add("output", line.to_owned());
                        }
                    }
                }
                Err(e) if e == ipc::LIVE_NOT_RUNNING => console_add(
                    "error",
                    "The game isn't running. Start it with ▶ Test in game, then try again."
                        .to_owned(),
                ),
                Err(e) => console_add("error", e),
            }
        });
    };
    let console_reset = move |_| {
        spawn_local(async move {
            let reset = format!("{}-reset", console_language.get_value());
            match ipc::live::<serde_json::Value>(&reset, serde_json::json!({})).await {
                Ok(_) => {
                    console.set(Vec::new());
                    console_add(
                        "output",
                        "The console starts fresh: what it made, hooked or kept is gone."
                            .to_owned(),
                    );
                }
                Err(e) => console_add("error", e),
            }
        });
    };
    let console_rows = move || console.get().into_iter().enumerate().collect::<Vec<_>>();
    // Up and Down go through what was typed before.
    let console_keys = move |ev: leptos::ev::KeyboardEvent| {
        let up = match ev.key().as_str() {
            "ArrowUp" => true,
            "ArrowDown" => false,
            _ => return,
        };
        ev.prevent_default();
        let lines = history.get_value();
        if lines.is_empty() {
            return;
        }
        let at = match (history_at.get_value(), up) {
            (None, true) => Some(lines.len() - 1),
            (None, false) => None,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i + 1 < lines.len() => Some(i + 1),
            (Some(_), false) => None,
        };
        history_at.set_value(at);
        console_input.set(at.map(|i| lines[i].clone()).unwrap_or_default());
    };

    // The bottom-left panel: the mod's files, or the game's rooms.
    let rooms_tab = RwSignal::new(false);
    let live = live_parts(LiveSetup {
        profile: project.dev_profile.clone().into(),
        project: Some(project.id.clone()),
        edits,
        active: visible,
        // While a script is paused the game is frozen: no pictures to fetch.
        picture: Signal::derive(move || {
            visible.get() && screen.get() == Screen::Game && paused.with(Option::is_none)
        }),
        start: Callback::new(move |()| test_in_game()),
        start_label: "▶ Test in game",
        language: Some(match project.kind.as_str() {
            "lua" => "lua",
            "python" => "python",
            "rust" => "rust",
            _ => "csharp",
        }),
        // Attached scripts: a new file shows in the list, and opens on the Code screen.
        open_file: Some(Callback::new(move |path: String| {
            refresh_files();
            show_file(path, None);
        })),
    });

    let toggle_menu = move |m: Menu| {
        menu.update(|open| *open = if *open == Some(m) { None } else { Some(m) });
    };
    // While a menu is open, pointing at another opens that one instead.
    let hover_menu = move |m: Menu| {
        if menu.get_untracked().is_some_and(|open| open != m) {
            menu.set(Some(m));
        }
    };
    let screen_tab =
        move |which: Screen, icon: &'static str, label: &'static str, tip: &'static str| {
            view! {
                <button
                    role="tab"
                    class="ws-screen-tab"
                    class:on=move || screen.get() == which
                    title=tip
                    on:click=move |_| {
                        if which == Screen::Publish {
                            check_publish();
                        } else {
                            screen.set(which);
                        }
                    }
                >
                    <span class="ws-icon" inner_html=icon></span>
                    {label}
                </button>
            }
        };

    view! {
        <div
            class="workspace"
            class:resizing=move || resizing.get()
            on:keydown=move |ev| {
                if ev.key() == "Escape" && menu.get_untracked().is_some() {
                    menu.set(None);
                }
                // The debugger's keys, while a script is paused.
                if paused.with_untracked(Option::is_some) {
                    let action = match (ev.key().as_str(), ev.shift_key()) {
                        ("F5", _) => Some("continue"),
                        ("F10", _) => Some("over"),
                        ("F11", false) => Some("into"),
                        ("F11", true) => Some("out"),
                        _ => None,
                    };
                    if let Some(action) = action {
                        ev.prevent_default();
                        debug(action);
                    }
                }
            }
        >
            <header class="ws-top">
                <div class="ws-top-left">
                    <button
                        class="ws-leave"
                        title="Close this mod and go back to the launcher"
                        on:click=move |_| leave()
                    >
                        "← Launcher"
                    </button>
                    <div class="ws-project" title=project.path.clone()>
                        <span class="ws-project-name">{project.name.replace('_', " ")}</span>
                        <span class="ws-project-meta">{format!("v{} · {}", project.version, project.team)}</span>
                    </div>
                    <nav class="ws-menus">
                        <div class="ws-menu">
                            <button
                                class="ws-menu-button"
                                class:open=move || menu.get() == Some(Menu::Mod)
                                on:click=move |_| toggle_menu(Menu::Mod)
                                on:mouseenter=move |_| hover_menu(Menu::Mod)
                            >
                                "Mod"
                            </button>
                            <Show when=move || menu.get() == Some(Menu::Mod)>
                                <div class="menu-list card" role="menu">
                                    <button class="menu-item" role="menuitem" disabled=move || !any_dirty() on:click=move |_| {
                                        menu.set(None);
                                        save_everything();
                                    }>
                                        "Save all"
                                    </button>
                                    <button class="menu-item" role="menuitem" disabled=busy on:click=move |_| {
                                        menu.set(None);
                                        build(false, false);
                                    }>
                                        "Build"
                                    </button>
                                    <button class="menu-item" role="menuitem" disabled=busy on:click=move |_| {
                                        menu.set(None);
                                        test_in_game();
                                    }>
                                        "Test in game"
                                    </button>
                                    <button class="menu-item" role="menuitem" on:click=move |_| {
                                        menu.set(None);
                                        check_publish();
                                    }>
                                        "Publish on Thunderstore…"
                                    </button>
                                    <div class="menu-sep"></div>
                                    <button class="menu-item" role="menuitem" on:click=move |_| {
                                        menu.set(None);
                                        open_folder(false);
                                    }>
                                        "Open the mod's folder"
                                    </button>
                                    <button
                                        class="menu-item"
                                        role="menuitem"
                                        disabled=busy
                                        title="Adds DebugMod, Configuration Manager and Unity Explorer to the test profile"
                                        on:click=move |_| {
                                            menu.set(None);
                                            dev_kit();
                                        }
                                    >
                                        "Add debugging tools"
                                    </button>
                                    <div class="menu-sep"></div>
                                    <button class="menu-item" role="menuitem" on:click=move |_| {
                                        menu.set(None);
                                        leave();
                                    }>
                                        "Close the mod"
                                    </button>
                                </div>
                            </Show>
                        </div>
                        <div class="ws-menu">
                            <button
                                class="ws-menu-button"
                                class:open=move || menu.get() == Some(Menu::Help)
                                on:click=move |_| toggle_menu(Menu::Help)
                                on:mouseenter=move |_| hover_menu(Menu::Help)
                            >
                                "Help"
                            </button>
                            <Show when=move || menu.get() == Some(Menu::Help)>
                                <div class="menu-list card" role="menu">
                                    {guide.map(|url| view! {
                                        <button class="menu-item" role="menuitem" on:click=move |_| {
                                            menu.set(None);
                                            open_link(url);
                                        }>
                                            {format!("{language_name} mods guide ↗")}
                                        </button>
                                    })}
                                    <button class="menu-item" role="menuitem" on:click=move |_| {
                                        menu.set(None);
                                        open_link(BEPINEX_DOCS);
                                    }>
                                        "BepInEx plugin tutorial ↗"
                                    </button>
                                    <button class="menu-item" role="menuitem" on:click=move |_| {
                                        menu.set(None);
                                        open_link(HARMONY_DOCS);
                                    }>
                                        "Harmony patching guide ↗"
                                    </button>
                                </div>
                            </Show>
                        </div>
                    </nav>
                </div>
                <div class="ws-screens" role="tablist">
                    {screen_tab(Screen::Code, CODE_ICON, "Code", "Your mod's code")}
                    {screen_tab(Screen::Game, GAME_ICON, "Game", "The game: any room (Local) or the running game (Remote), live")}
                    {screen_tab(Screen::Publish, PUBLISH_ICON, "Publish", "Check your mod and publish it on Thunderstore")}
                </div>
                <div class="ws-run">
                    {move || paused.get().map(|p| view! {
                        <div class="ws-paused" title="A script is paused at a breakpoint: the game holds still">
                            <span class="ws-paused-dot"></span>
                            {format!("Paused · {}:{}", p.file, p.line)}
                            <button class="button small" title="Continue (F5)" on:click=move |_| debug("continue")>"Continue"</button>
                        </div>
                    })}
                    <button
                        class="button small"
                        disabled=move || !any_dirty()
                        title="Save every changed file (Ctrl+S saves the one on screen)"
                        on:click=move |_| save_everything()
                    >
                        "Save"
                    </button>
                    <button
                        class="button small"
                        disabled=busy
                        title=if is_script { "Check the scripts and pack the mod" } else { "Build the mod" }
                        on:click=move |_| build(false, false)
                    >
                        "Build"
                    </button>
                    <button
                        class="button small primary ws-play"
                        disabled=busy
                        title=format!("Builds, installs into the “{}” profile and starts the game", project.dev_profile)
                        on:click=move |_| test_in_game()
                    >
                        <span class="ws-icon solid" inner_html=PLAY_ICON></span>
                        "Test in game"
                    </button>
                </div>
            </header>
            <Show when=move || menu.get().is_some()>
                <div class="menu-backdrop" on:click=move |_| menu.set(None)></div>
            </Show>

            <div
                class="ws-main"
                style:grid-template-columns=move || {
                    format!("{}px 8px minmax(0, 1fr) 8px {}px", left_width.get(), inspector_width.get())
                }
            >
                // Left: the game's objects over the mod's files
                <div
                    class="dock dock-left"
                    style:grid-template-rows=move || format!("minmax(0, 1fr) 8px {}px", files_height.get())
                >
                    <section class="dock-panel">{live.tree}</section>
                    {splitter(files_height, resizing, Edge::Rows, 90.0, files_max, 300.0, "workspace.files.height")}
                    <section class="dock-panel ws-files">
                        <div class="dock-head">
                            <div class="dock-tabs" role="tablist">
                                <button
                                    role="tab"
                                    class:on=move || !rooms_tab.get()
                                    title="Your mod's files"
                                    on:click=move |_| rooms_tab.set(false)
                                >
                                    "Files"
                                </button>
                                <button
                                    role="tab"
                                    class:on=move || rooms_tab.get()
                                    title="Every room of the game: open one to change it (Game screen, Local)"
                                    on:click=move |_| rooms_tab.set(true)
                                >
                                    "Rooms"
                                </button>
                            </div>
                            <Show when=move || !rooms_tab.get()>
                                <button
                                    class="icon-button"
                                    title="New file"
                                    on:click=move |_| new_file.set(Some(String::new()))
                                >
                                    "+"
                                </button>
                            </Show>
                        </div>
                        <div class="ws-rooms" class:hidden=move || !rooms_tab.get()>{live.rooms}</div>
                        <div class="ws-files-body" class:hidden=move || rooms_tab.get()>
                        {move || {
                            new_file
                                .get()
                                .map(|_| {
                                    view! {
                                        <form class="new-file" on:submit=create_file>
                                            <input
                                                class="input small"
                                                placeholder=match language_name {
                                                    "Lua" => "e.g. helpers.lua",
                                                    "Python" => "e.g. helpers.py",
                                                    "Rust" => "e.g. src/helpers.rs",
                                                    _ => "e.g. Patches/PlayerPatch.cs",
                                                }
                                                autofocus=true
                                                prop:value=move || new_file.get().unwrap_or_default()
                                                on:input=move |ev| new_file.set(Some(event_target_value(&ev)))
                                                on:keydown=move |ev| {
                                                    if ev.key() == "Escape" {
                                                        new_file.set(None);
                                                    }
                                                }
                                            />
                                        </form>
                                    }
                                })
                        }}
                        <div class="tree">
                            <For
                                each=shown_files
                                key=|f| f.path.clone()
                                children=move |f| {
                                    let path = f.path.clone();
                                    let row_path = f.path.clone();
                                    let is_dir = f.is_dir;
                                    let ext = f.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
                                    view! {
                                        <button
                                            class="tree-row"
                                            class:active=move || active.with(|a| a.as_deref() == Some(row_path.as_str()))
                                            style:padding-left=format!("{}px", 10 + f.depth * 14)
                                            title=f.path.clone()
                                            on:click=move |_| {
                                                if is_dir {
                                                    collapsed.update(|c| {
                                                        if !c.remove(&path) {
                                                            c.insert(path.clone());
                                                        }
                                                    });
                                                } else {
                                                    show_file(path.clone(), None);
                                                }
                                            }
                                        >
                                            {if is_dir {
                                                let dir = f.path.clone();
                                                view! {
                                                    <span class="tree-icon">
                                                        {move || if collapsed.with(|c| c.contains(&dir)) { "▸" } else { "▾" }}
                                                    </span>
                                                }
                                                    .into_any()
                                            } else {
                                                view! { <span class=format!("tree-icon file ext-{ext}")>"●"</span> }.into_any()
                                            }}
                                            <span class="tree-name">{f.name}</span>
                                        </button>
                                    }
                                }
                            />
                        </div>
                        </div>
                    </section>
                </div>
                {splitter(left_width, resizing, Edge::Columns, 180.0, || 560.0, 260.0, "workspace.files")}

                // Middle: the main screen over the bottom panel
                <div
                    class="ws-center"
                    style:grid-template-rows=move || format!("minmax(0, 1fr) 8px {}px", panel_height.get())
                >
                    <section class="ws-screen">
                        <div class="ws-editor" class:hidden=move || screen.get() != Screen::Code>
                            <div class="ws-tabs">
                                <For
                                    each=move || tabs.get()
                                    key=|t| (t.path.clone(), t.dirty)
                                    children=move |t| {
                                        let (path, to_open, to_close) = (t.path.clone(), t.path.clone(), t.path.clone());
                                        let name = t.path.rsplit('/').next().unwrap_or(&t.path).to_owned();
                                        view! {
                                            <div
                                                class="ws-tab"
                                                class:active=move || active.with(|a| a.as_deref() == Some(path.as_str()))
                                                title=t.path.clone()
                                                on:click=move |_| open_file(to_open.clone(), None)
                                            >
                                                <span>{name}</span>
                                                {t.dirty.then(|| view! { <span class="dirty-dot" title="Unsaved changes">"●"</span> })}
                                                <button
                                                    class="tab-close"
                                                    title="Close"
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
                                {move || {
                                    code_status().map(|s| {
                                        let label = match s.state.as_str() {
                                            "ready" => "Suggestions on",
                                            "failed" => "Suggestions off",
                                            "installing" => "Setting up suggestions…",
                                            "loading" => "Reading your project…",
                                            _ => "Starting suggestions…",
                                        };
                                        view! {
                                            <span class=format!("code-status {}", s.state) title=s.message>
                                                <span class="code-status-dot"></span>
                                                {label}
                                            </span>
                                        }
                                    })
                                }}
                            </div>
                            <div class="ws-editor-host">
                                <CodeEditorView editor=editor/>
                                <Show when=move || active.with(Option::is_none)>
                                    <div class="editor-empty">"Pick a file on the left to edit it."</div>
                                </Show>
                            </div>
                        </div>
                        <div class="ws-game" class:hidden=move || screen.get() != Screen::Game>
                            {live.game}
                        </div>
                        <Show when=move || screen.get() == Screen::Publish>
                            <PublishView report=report recheck=move || check_publish() open_folder=open_folder/>
                        </Show>
                    </section>
                    {splitter(panel_height, resizing, Edge::Rows, 90.0, panel_max, 230.0, "workspace.panel")}
                    <section class="ws-panel">
                        <div class="ws-panel-tabs">
                            <button class="panel-tab" class:active=move || panel.get() == Panel::Output on:click=move |_| panel.set(Panel::Output)>
                                "Output"
                            </button>
                            <button class="panel-tab" class:active=move || panel.get() == Panel::Problems on:click=move |_| panel.set(Panel::Problems)>
                                "Problems"
                                {move || {
                                    let (errors, warnings) = counts();
                                    (errors + warnings > 0)
                                        .then(|| view! { <span class="count" class:has-errors={errors > 0}>{errors + warnings}</span> })
                                }}
                            </button>
                            <button class="panel-tab" class:active=move || panel.get() == Panel::GameLog on:click=move |_| panel.set(Panel::GameLog)>
                                "Game log"
                            </button>
                            <button
                                class="panel-tab"
                                class:active=move || panel.get() == Panel::Changes
                                title="What you changed on the Game screen, kept in your mod"
                                on:click=move |_| panel.set(Panel::Changes)
                            >
                                "Changes"
                                {move || {
                                    let count = edits.with(|e| e.edits.len());
                                    (count > 0).then(|| view! { <span class="count">{count}</span> })
                                }}
                            </button>
                            {is_script.then(|| view! {
                                <button
                                    class="panel-tab"
                                    class:active=move || panel.get() == Panel::Console
                                    title=format!("Run {language_name} in the game right now")
                                    on:click=move |_| panel.set(Panel::Console)
                                >
                                    {format!("{language_name} console")}
                                </button>
                            })}
                            {is_lua.then(|| view! {
                                <button
                                    class="panel-tab"
                                    class:active=move || panel.get() == Panel::Debugger
                                    title="Breakpoints: pause the game at a line, then step through"
                                    on:click=move |_| panel.set(Panel::Debugger)
                                >
                                    "Debugger"
                                    {move || paused.with(Option::is_some).then(|| view! { <span class="count paused">"paused"</span> })}
                                </button>
                            })}
                        </div>
                        <div class="ws-panel-body">
                            <pre class="output" node_ref=output_box class:hidden=move || panel.get() != Panel::Output>
                                {move || {
                                    state.dotnet_output.with(|lines| {
                                        if lines.is_empty() {
                                            "Build output appears here.".to_owned()
                                        } else {
                                            lines.join("\n")
                                        }
                                    })
                                }}
                            </pre>
                            <div class="problems" class:hidden=move || panel.get() != Panel::Problems>
                                <Show
                                    when=move || !problems.with(Vec::is_empty)
                                    fallback=|| view! { <p class="log-empty">"No problems. Build to check your code."</p> }
                                >
                                    <For
                                        each=numbered_problems
                                        key={|entry: &(usize, Problem)| (entry.0, entry.1.message.clone())}
                                        children={move |entry: (usize, Problem)| {
                                            let p = entry.1;
                                            let location = p.file.as_ref().map(|f| format!("{f}:{}", p.line));
                                            let target = p.clone();
                                            view! {
                                                <button
                                                    class=format!("problem {}", p.severity)
                                                    disabled=p.file.is_none()
                                                    on:click=move |_| {
                                                        if let Some(file) = target.file.clone() {
                                                            show_file(file, Some((target.line, target.col)));
                                                        }
                                                    }
                                                >
                                                    <span class="problem-icon">{if p.severity == "error" { "✕" } else { "!" }}</span>
                                                    <span class="problem-message">{p.message.clone()}</span>
                                                    <span class="problem-code">{p.code.clone()}</span>
                                                    <span class="problem-where">{location}</span>
                                                </button>
                                            }
                                        }}
                                    />
                                </Show>
                            </div>
                            <div class="ws-log" class:hidden=move || panel.get() != Panel::GameLog>
                                <LogView
                                    profile=Some(project.dev_profile.clone())
                                    active=Signal::derive(move || visible.get() && panel.get() == Panel::GameLog)
                                />
                            </div>
                            <div class="ws-debugger" class:hidden=move || panel.get() != Panel::Debugger>
                                <div class="debug-controls">
                                    {move || match paused.get() {
                                        Some(p) => view! {
                                            <span class="debug-where">
                                                {format!("Paused at {}:{}", p.file, p.line)}
                                                {p.stack.first().map(|f| format!(" · {}", f.name))}
                                            </span>
                                            <button class="button small primary" title="Continue (F5)" on:click=move |_| debug("continue")>"Continue"</button>
                                            <button class="button small" title="Step over: run this line, stop at the next (F10)" on:click=move |_| debug("over")>"Step over"</button>
                                            <button class="button small" title="Step into: go inside the function this line calls (F11)" on:click=move |_| debug("into")>"Step into"</button>
                                            <button class="button small" title="Step out: run to the end of this function (Shift+F11)" on:click=move |_| debug("out")>"Step out"</button>
                                            <button class="button small ghost" title="Take away every breakpoint and let the game go on" on:click=move |_| {
                                                debug("stop");
                                                for (file, _) in breakpoints.get_untracked() {
                                                    editor.set_breakpoints(&file, &[]);
                                                }
                                                breakpoints.set(HashMap::new());
                                                save_breakpoints(&id.get_value(), &HashMap::new());
                                            }>
                                                "Stop debugging"
                                            </button>
                                        }
                                            .into_any(),
                                        None => view! {
                                            <span class="debug-where hint">
                                                {move || {
                                                    let count: usize = breakpoints.with(|all| all.values().map(Vec::len).sum());
                                                    format!("{} · the game runs", plural(count, "breakpoint"))
                                                }}
                                            </span>
                                            <button class="button small" title="Pause the next time one of this mod's scripts runs" on:click=move |_| debug("pause")>"Pause"</button>
                                            <button class="button small ghost" title="Take away every breakpoint" on:click=move |_| {
                                                for (file, _) in breakpoints.get_untracked() {
                                                    editor.set_breakpoints(&file, &[]);
                                                    send_breakpoints(file, Vec::new());
                                                }
                                                breakpoints.set(HashMap::new());
                                                save_breakpoints(&id.get_value(), &HashMap::new());
                                            }>
                                                "Remove all breakpoints"
                                            </button>
                                        }
                                            .into_any(),
                                    }}
                                </div>
                                {move || match paused.get() {
                                    Some(p) => view! {
                                        <div class="debug-columns three">
                                            <section>
                                                <h4>"Call stack"</h4>
                                                {p.stack.into_iter().map(|f| {
                                                    let (file, line) = (f.file.clone(), f.line);
                                                    view! {
                                                        <button
                                                            class="debug-frame"
                                                            disabled=file.is_empty()
                                                            on:click=move |_| show_file(file.clone(), Some((line, 1)))
                                                        >
                                                            <span>{f.name}</span>
                                                            <span class="hint">{format!("{}:{}", f.file, f.line)}</span>
                                                        </button>
                                                    }
                                                }).collect_view()}
                                            </section>
                                            <section>
                                                <h4>"Variables"</h4>
                                                {if p.locals.is_empty() {
                                                    view! { <p class="hint">"None here."</p> }.into_any()
                                                } else {
                                                    p.locals.into_iter().map(|l| view! {
                                                        <div class="debug-local">
                                                            <span class="debug-name">{l.name}</span>
                                                            <span class="debug-value" title=l.value.clone()>{l.value.clone()}</span>
                                                        </div>
                                                    }).collect_view().into_any()
                                                }}
                                            </section>
                                            <section>
                                                <h4>"Watch"</h4>
                                                {p.watches.into_iter().enumerate().map(|(i, w)| view! {
                                                    <div class="debug-local">
                                                        <span class="debug-name">{w.name}</span>
                                                        <span class="debug-value" title=w.value.clone()>{w.value.clone()}</span>
                                                        <button
                                                            class="icon-button debug-unwatch"
                                                            title="Stop watching"
                                                            on:click=move |_| {
                                                                let mut list = watches.get_untracked();
                                                                if i < list.len() {
                                                                    list.remove(i);
                                                                }
                                                                set_watches(list);
                                                            }
                                                        >
                                                            "×"
                                                        </button>
                                                    </div>
                                                }).collect_view()}
                                                <form class="debug-watch" on:submit=move |ev: SubmitEvent| {
                                                    ev.prevent_default();
                                                    let text = watch_input.get_untracked().trim().to_owned();
                                                    if text.is_empty() {
                                                        return;
                                                    }
                                                    let mut list = watches.get_untracked();
                                                    if !list.contains(&text) {
                                                        list.push(text);
                                                    }
                                                    watch_input.set(String::new());
                                                    set_watches(list);
                                                }>
                                                    <input
                                                        class="input small"
                                                        placeholder="Watch an expression…"
                                                        spellcheck="false"
                                                        prop:value=move || watch_input.get()
                                                        on:input=move |ev| watch_input.set(event_target_value(&ev))
                                                    />
                                                </form>
                                            </section>
                                        </div>
                                    }
                                        .into_any(),
                                    None => view! {
                                        <p class="log-empty">
                                            "Click left of a line number in a Lua file to put a breakpoint there (a red dot). "
                                            "When the game reaches that line it holds still, and this shows where it stopped and the values of its "
                                            "variables. Then go on line by line: F10 steps over, F11 steps into, Shift+F11 steps out, F5 continues."
                                        </p>
                                    }
                                        .into_any(),
                                }}
                            </div>
                            <div class="ws-console" class:hidden=move || panel.get() != Panel::Console>
                                <div class="console-lines" node_ref=console_box>
                                    <Show when=move || console.with(Vec::is_empty)>
                                        <p class="log-empty">
                                            {format!("Type {language_name} and press Enter: it runs in the game right now, with everything a mod can use. ")}
                                            "Try "
                                            <code>"find(\"_UIManager\")"</code>
                                            " or "
                                            <code>
                                                {if is_lua {
                                                    "class(\"Time\").timeScale = 0.5"
                                                } else {
                                                    "find_class(\"Time\").timeScale = 0.5"
                                                }}
                                            </code>
                                            ". ↑ and ↓ bring back earlier lines."
                                        </p>
                                    </Show>
                                    <For
                                        each=console_rows
                                        key=|(i, line)| (*i, line.text.clone())
                                        children=move |(_, line)| {
                                            view! {
                                                <div class=format!("console-line {}", line.kind)>
                                                    {(line.kind == "typed").then_some("> ")}
                                                    {line.text}
                                                </div>
                                            }
                                        }
                                    />
                                </div>
                                <form class="console-input" on:submit=console_run>
                                    <span class="console-prompt">">"</span>
                                    <input
                                        class="input small"
                                        placeholder=format!("{language_name} to run in the game…")
                                        spellcheck="false"
                                        prop:value=move || console_input.get()
                                        on:input=move |ev| console_input.set(event_target_value(&ev))
                                        on:keydown=console_keys
                                    />
                                    <button type="button" class="button small ghost" title="Clear the lines above" on:click=move |_| console.set(Vec::new())>
                                        "Clear"
                                    </button>
                                    <button
                                        type="button"
                                        class="button small ghost"
                                        title="Forget what the console made, hooked or kept (your mod isn't affected)"
                                        on:click=console_reset
                                    >
                                        "Reset"
                                    </button>
                                </form>
                            </div>
                            <div class="ws-changes" class:hidden=move || panel.get() != Panel::Changes>
                                <ChangesView
                                    project=project.id.clone()
                                    edits=edits
                                    open_file=move |path: String| {
                                        // Read it again: the live editor rewrites it.
                                        if tabs.with_untracked(|all| all.iter().any(|t| t.path == path && !t.dirty)) {
                                            close_tab(path.clone());
                                        }
                                        show_file(path, None);
                                    }
                                />
                            </div>
                        </div>
                    </section>
                </div>
                {splitter(inspector_width, resizing, Edge::ColumnsRight, 240.0, || 640.0, 320.0, "workspace.inspector")}

                // Right: the inspector
                <aside class="dock dock-right">{live.inspector}</aside>
            </div>
            {live.overlays}
        </div>
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    /// Between side-by-side panels, sizing the one on the left: drag right to grow it.
    Columns,
    /// Between side-by-side panels, sizing the one on the right: drag left to grow it.
    ColumnsRight,
    /// Between stacked panels: drag up and down. Dragging up grows the panel below.
    Rows,
}

/// A bar to drag to resize a panel. Double-click puts the default size back.
/// The size is remembered under `key` for next time.
pub(crate) fn splitter(
    size: RwSignal<f64>,
    resizing: RwSignal<bool>,
    edge: Edge,
    min: f64,
    max: impl Fn() -> f64 + Copy + 'static,
    default: f64,
    key: &'static str,
) -> impl IntoView {
    // Where the drag started: (pointer position, size at that moment).
    let start = StoredValue::new(None::<(f64, f64)>);
    let position = move |ev: &PointerEvent| match edge {
        Edge::Columns | Edge::ColumnsRight => f64::from(ev.client_x()),
        Edge::Rows => f64::from(ev.client_y()),
    };
    let finish = move || {
        if start.get_value().is_some() {
            start.set_value(None);
            resizing.set(false);
            remember(key, size.get_untracked());
        }
    };
    view! {
        <div
            class=if edge == Edge::Rows { "splitter rows" } else { "splitter columns" }
            role="separator"
            title="Drag to resize · double-click to reset"
            on:pointerdown=move |ev: PointerEvent| {
                if ev.button() != 0 {
                    return;
                }
                ev.prevent_default();
                if let Some(bar) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                    let _ = bar.set_pointer_capture(ev.pointer_id());
                }
                start.set_value(Some((position(&ev), size.get_untracked())));
                resizing.set(true);
            }
            on:pointermove=move |ev: PointerEvent| {
                if let Some((from, initial)) = start.get_value() {
                    let moved = position(&ev) - from;
                    let wanted = if edge == Edge::Columns { initial + moved } else { initial - moved };
                    size.set(wanted.clamp(min, max().max(min)));
                }
            }
            on:pointerup=move |_| finish()
            on:pointercancel=move |_| finish()
            on:dblclick=move |_| {
                size.set(default);
                remember(key, default);
            }
        ></div>
    }
}

fn remember(key: &str, value: f64) {
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item(key, &value.round().to_string());
    }
}

pub(crate) fn recall(key: &str, default: f64, min: f64, max: f64) -> f64 {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| storage.get_item(key).ok().flatten())
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}

/// The publish checks, the package, and a preview of the mod's Thunderstore page.
#[component]
fn PublishView(
    report: RwSignal<Option<Result<PublishReport, String>>>,
    recheck: impl Fn() + Copy + Send + Sync + 'static,
    open_folder: impl Fn(bool) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let state = AppState::get();
    let upload = move |_| {
        spawn_local(async move {
            if let Err(e) = ipc::open_url(THUNDERSTORE_UPLOAD).await {
                state.notify(e, true);
            }
        })
    };
    view! {
        <div class="publish-view">
            <div class="publish-head">
                <h2>"Publish on Thunderstore"</h2>
                <button class="button small" on:click=move |_| recheck()>"Check again"</button>
            </div>
            {move || match report.get() {
                None => view! { <p class="result-count">"Checking…"</p> }.into_any(),
                Some(Err(e)) => view! { <section class="card empty-state"><p>{e}</p></section> }.into_any(),
                Some(Ok(report)) => {
                    let preview = report.preview.clone();
                    let package_name = report
                        .package
                        .as_ref()
                        .and_then(|p| p.rsplit(['\\', '/']).next().map(str::to_owned));
                    view! {
                        <div class="publish-grid">
                            <div class="publish-column">
                                <section class="card checks">
                                    <h3>{if report.ready { "Ready to publish" } else { "Fix these before publishing" }}</h3>
                                    {report
                                        .checks
                                        .into_iter()
                                        .map(|c| {
                                            let icon = match c.level.as_str() {
                                                "ok" => "✓",
                                                "warning" => "!",
                                                _ => "✕",
                                            };
                                            view! {
                                                <div class=format!("check-row {}", c.level)>
                                                    <span class="check-icon">{icon}</span>
                                                    <div>
                                                        <div class="check-title">{c.title}</div>
                                                        <div class="setting-help">{c.detail}</div>
                                                    </div>
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </section>
                                <section class="card package-card">
                                    <h3>"Package"</h3>
                                    {match package_name {
                                        Some(name) => view! { <p class="game-path">{name}</p> }.into_any(),
                                        None => view! { <p class="setting-help">"Build the mod to make its package."</p> }.into_any(),
                                    }}
                                    <ol class="steps">
                                        <li>"Sign in on Thunderstore and join (or create) the team named in your project."</li>
                                        <li>"Upload the package zip from the folder below."</li>
                                        <li>"Pick the Hollow Knight: Silksong community and submit."</li>
                                    </ol>
                                    <div class="setting-actions">
                                        <button class="button small" on:click=move |_| open_folder(true)>"Show the zip"</button>
                                        <button class="button small primary" disabled=!report.ready on:click=upload>
                                            "Upload on Thunderstore ↗"
                                        </button>
                                    </div>
                                </section>
                            </div>
                            <section class="card preview-card">
                                <h3>"Preview"</h3>
                                <div class="preview-hero">
                                    <Icon url=preview.icon.clone().unwrap_or_default() class="mod-icon"/>
                                    <div>
                                        <div class="preview-name">{preview.name.clone()}</div>
                                        <div class="mod-owner">{format!("by {} · v{}", preview.team, preview.version)}</div>
                                        <p class="mod-desc">{preview.description.clone()}</p>
                                    </div>
                                </div>
                                {(!preview.dependencies.is_empty()).then(|| view! {
                                    <div class="preview-deps">
                                        <span class="hint">"Requires: "</span>
                                        {preview.dependencies.iter().map(|d| view! { <span class="chip">{d.clone()}</span> }).collect_view()}
                                    </div>
                                })}
                                // Sanitized by the backend (markdown.rs).
                                <article class="markdown preview-readme" inner_html=preview.readme_html.clone()></article>
                            </section>
                        </div>
                    }
                        .into_any()
                }
            }}
        </div>
    }
}
