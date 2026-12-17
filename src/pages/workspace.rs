//! The mod workspace: one project's files, the code editor, build output and
//! problems, the game log, the publish checks, and the live editor (changes made
//! in the running game, kept in the mod).

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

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
        game_log::LogView,
        live_editor::{ChangesView, LiveEditor},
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
}

/// What the workspace's main area shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Code,
    Live,
}

#[component]
pub fn Workspace(
    project: ProjectInfo,
    open: RwSignal<Option<ProjectInfo>>,
    #[prop(into)] visible: Signal<bool>,
) -> impl IntoView {
    let state = AppState::get();
    let id = StoredValue::new(project.id.clone());
    let dev_profile = StoredValue::new(project.dev_profile.clone());
    let files = RwSignal::new(Vec::<FileEntry>::new());
    let collapsed = RwSignal::new(HashSet::from([".github".to_owned(), ".config".to_owned()]));
    let tabs = RwSignal::new(Vec::<Tab>::new());
    let active = RwSignal::new(None::<String>);
    let problems = RwSignal::new(Vec::<Problem>::new());
    let panel = RwSignal::new(Panel::Output);
    let publishing = RwSignal::new(false);
    let report = RwSignal::new(None::<Result<PublishReport, String>>);
    let new_file = RwSignal::new(None::<String>);
    let confirm_close = RwSignal::new(None::<String>);
    // Errors as you type, by file; fresher than the last build's, so shown first.
    let live = RwSignal::new(HashMap::<String, Vec<Problem>>::new());
    // Panel sizes, remembered between sessions.
    let files_width = RwSignal::new(recall("workspace.files", 230.0, 150.0, 520.0));
    let panel_height = RwSignal::new(recall("workspace.panel", 230.0, 90.0, 900.0));
    let resizing = RwSignal::new(false);
    let mode = RwSignal::new(Mode::Code);
    // The live editor starts the first time its tab is opened, then stays.
    let live_opened = RwSignal::new(false);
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
    let save_file = move |path: String| async move {
        let Some(editor) = editor_slot.get_value() else {
            return Ok(());
        };
        let Some(text) = editor.text(&path) else {
            return Ok(());
        };
        ipc::write_project_file(&id.get_value(), &path, &text).await?;
        tabs.update(|all| {
            if let Some(tab) = all.iter_mut().find(|t| t.path == path) {
                tab.dirty = false;
            }
        });
        Ok::<(), String>(())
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
    // Sends a C# file's text to the code-suggestions server, which answers with its errors.
    let send_text = move |path: String| {
        if !path.ends_with(".cs") {
            return;
        }
        let Some(text) = editor_slot.get_value().and_then(|e| e.text(&path)) else {
            return;
        };
        spawn_local(async move { ipc::code_update(&id.get_value(), &path, &text).await });
    };
    let typing = StoredValue::new(0u32);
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
                    if let Err(e) = save_file(key).await {
                        state.notify(e, true);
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
        );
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

    // Opens a file in a tab (or switches to it), and optionally jumps to a line.
    let open_file = move |path: String, at: Option<(u32, u32)>| {
        publishing.set(false);
        let show = move |path: String| {
            active.set(Some(path.clone()));
            editor.show_problems(&problems_in(&path));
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

    // Open the plugin class right away: that's where every mod starts.
    {
        let plugin = format!("{}Plugin.cs", project.id);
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
    let check_publish = move || {
        publishing.set(true);
        report.set(None);
        spawn_local(async move {
            if let Err(e) = save_all().await {
                state.notify(e, true);
            }
            report.set(Some(ipc::publish_check(&id.get_value()).await));
        });
    };
    let dev_kit = move |_| {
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
    let leave = move |_| {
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
                    open_file(created, None);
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

    let panel_max = || {
        let window_height = window()
            .inner_height()
            .ok()
            .and_then(|h| h.as_f64())
            .unwrap_or(900.0);
        window_height - 280.0
    };
    let live_profile = project.dev_profile.clone();
    let live_project = project.id.clone();

    view! {
        <div
            class="workspace"
            class:resizing=move || resizing.get()
            style:grid-template-rows=move || format!("auto minmax(0, 1fr) 8px {}px", panel_height.get())
        >
            <header class="ws-bar">
                <button class="back-button inline" on:click=leave>"← All mods"</button>
                <div class="ws-title">
                    <h2>{project.name.replace('_', " ")}</h2>
                    <span class="hint">{format!("v{} · {} · {}", project.version, project.team, project.path)}</span>
                </div>
                <div class="segmented ws-modes" role="tablist">
                    <button
                        role="tab"
                        class:on=move || mode.get() == Mode::Code && !publishing.get()
                        on:click=move |_| {
                            publishing.set(false);
                            mode.set(Mode::Code);
                        }
                    >
                        "Code"
                    </button>
                    <button
                        role="tab"
                        class:on=move || mode.get() == Mode::Live && !publishing.get()
                        title="See and change the running game: every object, live"
                        on:click=move |_| {
                            publishing.set(false);
                            mode.set(Mode::Live);
                            live_opened.set(true);
                        }
                    >
                        "Live game"
                    </button>
                </div>
                <div class="ws-actions">
                    <button
                        class="button small"
                        disabled=move || !any_dirty()
                        title="Save every changed file (Ctrl+S saves the one on screen)"
                        on:click=move |_| spawn_local(async move {
                            if let Err(e) = save_all().await { state.notify(e, true) }
                        })
                    >
                        "Save"
                    </button>
                    <button class="button small" disabled=busy on:click=move |_| build(false, false)>"Build"</button>
                    <button
                        class="button small primary"
                        disabled=busy
                        title=format!("Builds, installs into the “{}” profile and starts the game", project.dev_profile)
                        on:click=move |_| test_in_game()
                    >
                        "▶ Test in game"
                    </button>
                    <button class="button small" class:active-tool=move || publishing.get() on:click=move |_| check_publish()>
                        "Publish"
                    </button>
                    <span class="ws-divider"></span>
                    <button
                        class="button small ghost"
                        disabled=busy
                        title="Adds DebugMod, Configuration Manager and Unity Explorer to the test profile"
                        on:click=dev_kit
                    >
                        "Debugging tools"
                    </button>
                    <button class="button small ghost" on:click=move |_| open_folder(false)>"Open folder"</button>
                </div>
            </header>

            <div
                class="ws-body"
                class:hidden=move || publishing.get() || mode.get() == Mode::Live
                style:grid-template-columns=move || format!("{}px 8px minmax(0, 1fr)", files_width.get())
            >
                <aside class="ws-files">
                    <div class="ws-files-head">
                        <span>"Files"</span>
                        <button
                            class="icon-button"
                            title="New file"
                            on:click=move |_| new_file.set(Some(String::new()))
                        >
                            "+"
                        </button>
                    </div>
                    {move || {
                        new_file
                            .get()
                            .map(|_| {
                                view! {
                                    <form class="new-file" on:submit=create_file>
                                        <input
                                            class="input small"
                                            placeholder="e.g. Patches/PlayerPatch.cs"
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
                                                open_file(path.clone(), None);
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
                </aside>
                {splitter(files_width, resizing, Edge::Columns, 150.0, || 520.0, 230.0, "workspace.files")}
                <section class="ws-editor">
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
                </section>
            </div>

            <Show when=move || live_opened.get()>
                <div class="ws-live" class:hidden=move || publishing.get() || mode.get() != Mode::Live>
                    <LiveEditor
                        profile=live_profile.clone()
                        project=Some(live_project.clone())
                        edits=edits
                        visible=Signal::derive(move || visible.get() && !publishing.get() && mode.get() == Mode::Live)
                        start=move |()| test_in_game()
                        start_label="▶ Test in game"
                    />
                </div>
            </Show>

            <div class:hidden=move || publishing.get()>
                {splitter(panel_height, resizing, Edge::Rows, 90.0, panel_max, 230.0, "workspace.panel")}
            </div>
            <section class="ws-panel" class:hidden=move || publishing.get()>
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
                        title="What you changed in the Live game tab, kept in your mod"
                        on:click=move |_| panel.set(Panel::Changes)
                    >
                        "Changes"
                        {move || {
                            let count = edits.with(|e| e.edits.len());
                            (count > 0).then(|| view! { <span class="count">{count}</span> })
                        }}
                    </button>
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
                                                    open_file(file, Some((target.line, target.col)));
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
                            active=Signal::derive(move || visible.get() && !publishing.get() && panel.get() == Panel::GameLog)
                        />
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
                                mode.set(Mode::Code);
                                open_file(path, None);
                            }
                        />
                    </div>
                </div>
            </section>

            <Show when=move || publishing.get()>
                <PublishView report=report publishing=publishing recheck=move || check_publish() open_folder=open_folder/>
            </Show>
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
    publishing: RwSignal<bool>,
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
                <button class="back-button inline" on:click=move |_| publishing.set(false)>"← Back to the code"</button>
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
