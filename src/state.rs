//! App-wide state the pages share: profiles, the active profile's mods, the
//! running job (install, import, launch) and the message shown after it, and
//! the mod pages the user has opened.

use std::{future::Future, time::Duration};

use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::{JsCast, closure::Closure};

use crate::ipc::{
    self, CodeStatus, InstalledMod, LiveDiagnostics, ModUpdate, ProfilesView, Progress, RustBuilt,
    RustSetupLine, SetupProgress,
};

#[derive(Clone, PartialEq)]
pub struct Notice {
    id: u32,
    pub text: String,
    pub error: bool,
}

/// An open mod page, and where the view under it was scrolled to.
#[derive(Clone, PartialEq)]
struct OpenPage {
    full_name: String,
    scroll_below: i32,
}

#[derive(Clone, Copy)]
pub struct AppState {
    pub profiles: RwSignal<ProfilesView>,
    /// Mods in the active profile.
    pub installed: RwSignal<Vec<InstalledMod>>,
    /// The active profile's mods that have a newer version on Thunderstore.
    pub updates: RwSignal<Vec<ModUpdate>>,
    /// The look the user picked: "light", "dark", or `None` to follow the system.
    pub theme: RwSignal<Option<String>>,
    /// The profile dialog on screen (new profile, import, share code), if any.
    pub profile_dialog: RwSignal<Option<ProfileDialog>>,
    /// True while a job runs; only one runs at a time.
    pub busy: RwSignal<bool>,
    /// Progress of the install that's running, if any.
    pub progress: RwSignal<Option<Progress>>,
    pub notice: RwSignal<Option<Notice>>,
    notice_count: StoredValue<u32>,
    /// What the running job is doing, for the progress panel ("Building…").
    pub task: RwSignal<Option<String>>,
    /// Output lines from .NET (creating and building mods), newest last.
    pub dotnet_output: RwSignal<Vec<String>>,
    /// Progress of the .NET download, while modding is being set up.
    pub setup_progress: RwSignal<Option<SetupProgress>>,
    /// What code suggestions are doing, for the open project.
    pub code_status: RwSignal<Option<CodeStatus>>,
    /// The latest errors-as-you-type for one file.
    pub code_problems: RwSignal<Option<LiveDiagnostics>>,
    /// The last build of a Rust mod after a save ("rust-built").
    pub rust_built: RwSignal<Option<RustBuilt>>,
    /// What rustup said last while it sets Rust up ("rust-setup").
    pub rust_setup: RwSignal<Option<String>>,
    /// The latest news from the game's live editor ("scenes" changed, or "closed"),
    /// with a counter so the same news twice still counts.
    pub live_event: RwSignal<(u32, String)>,
    /// The question on screen, if any; answered with [`AppState::answer`].
    pub dialog: RwSignal<Option<Dialog>>,
    dialog_action: StoredValue<Option<Box<dyn FnOnce()>>, LocalStorage>,
    /// Mod pages opened on top of the current page, newest last. Back closes the newest.
    open_pages: RwSignal<Vec<OpenPage>>,
    /// A mod is open in its workspace, which then takes the whole window.
    pub editing: RwSignal<bool>,
}

/// The profile dialogs, opened from the sidebar and the profile page.
#[derive(Clone, PartialEq)]
pub enum ProfileDialog {
    New,
    Import,
    /// A share code just made, and whether it's already on the clipboard.
    Share {
        name: String,
        code: String,
        copied: bool,
    },
}

/// A yes/no question shown in the middle of the window.
#[derive(Clone, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub body: String,
    pub confirm: String,
}

/// Keep at most this many lines of .NET output.
const MAX_OUTPUT_LINES: usize = 3000;

impl AppState {
    /// Creates the state, loads it, and makes it available to every component.
    pub fn provide() -> Self {
        let state = Self {
            profiles: RwSignal::new(ProfilesView::default()),
            installed: RwSignal::new(Vec::new()),
            updates: RwSignal::new(Vec::new()),
            theme: RwSignal::new(None),
            profile_dialog: RwSignal::new(None),
            busy: RwSignal::new(false),
            progress: RwSignal::new(None),
            notice: RwSignal::new(None),
            notice_count: StoredValue::new(0),
            task: RwSignal::new(None),
            dotnet_output: RwSignal::new(Vec::new()),
            setup_progress: RwSignal::new(None),
            code_status: RwSignal::new(None),
            code_problems: RwSignal::new(None),
            rust_built: RwSignal::new(None),
            rust_setup: RwSignal::new(None),
            live_event: RwSignal::new((0, String::new())),
            dialog: RwSignal::new(None),
            dialog_action: StoredValue::new_local(None),
            open_pages: RwSignal::new(Vec::new()),
            editing: RwSignal::new(false),
        };
        provide_context(state);
        state.follow_theme();
        ipc::on_install_progress(move |p| state.progress.set(Some(p)));
        ipc::listen("dotnet-output", move |line: String| {
            state.dotnet_output.update(|lines| {
                lines.push(line);
                if lines.len() > MAX_OUTPUT_LINES {
                    lines.drain(..lines.len() - MAX_OUTPUT_LINES);
                }
            });
        });
        ipc::listen("setup-progress", move |p: SetupProgress| {
            state.setup_progress.set(Some(p))
        });
        ipc::listen("code-status", move |s: CodeStatus| {
            state.code_status.set(Some(s))
        });
        ipc::listen("code-diagnostics", move |d: LiveDiagnostics| {
            state.code_problems.set(Some(d))
        });
        ipc::listen("rust-built", move |b: RustBuilt| {
            state.rust_built.set(Some(b))
        });
        ipc::listen("rust-setup", move |l: RustSetupLine| {
            state.rust_setup.set(Some(l.line))
        });
        ipc::listen("live-event", move |event: String| {
            state.live_event.update(|(n, last)| {
                *n += 1;
                *last = event;
            })
        });
        spawn_local(state.reload());
        state
    }

    /// Starts the game with the active profile (or without mods when `vanilla`),
    /// asking first if it's already running. With `live`, the live editor comes along.
    pub fn play(self, vanilla: bool, live: bool) {
        let start = move |restart: bool| {
            let task = if restart {
                "Restarting the game…"
            } else {
                "Starting the game…"
            };
            self.run_as(task, move || async move {
                ipc::launch_game(vanilla, restart, live).await?;
                Ok(if vanilla {
                    "Starting the game without mods…".to_owned()
                } else if live {
                    format!(
                        "Starting the game with “{}” and the live editor…",
                        self.active_profile()
                    )
                } else {
                    format!("Starting the game with “{}”…", self.active_profile())
                })
            })
        };
        spawn_local(async move {
            if ipc::game_running().await {
                self.confirm(
                    "Restart the game?",
                    match (vanilla, live) {
                        (true, _) => "Silksong is already running. Restart it without mods? Anything since your last save in the game will be lost.",
                        (false, true) => "Silksong is already running. Restart it with the live editor? Anything since your last save in the game will be lost.",
                        (false, false) => "Silksong is already running. Restart it with your current mods? Anything since your last save in the game will be lost.",
                    },
                    "Restart the game",
                    move || start(true),
                );
            } else {
                start(false);
            }
        });
    }

    /// Asks a yes/no question; runs `on_confirm` if the user confirms.
    pub fn confirm(
        self,
        title: impl Into<String>,
        body: impl Into<String>,
        confirm: impl Into<String>,
        on_confirm: impl FnOnce() + 'static,
    ) {
        self.dialog_action.set_value(Some(Box::new(on_confirm)));
        self.dialog.set(Some(Dialog {
            title: title.into(),
            body: body.into(),
            confirm: confirm.into(),
        }));
    }

    /// Closes the question; with `yes`, does what it asked about.
    pub fn answer(self, yes: bool) {
        let action = self.dialog_action.try_update_value(Option::take).flatten();
        self.dialog.set(None);
        if yes && let Some(action) = action {
            action();
        }
    }

    pub fn get() -> Self {
        expect_context()
    }

    /// Reads the profiles and the active profile's mods from the backend again,
    /// then looks for updates in the background.
    pub async fn reload(self) {
        match ipc::get_profiles().await {
            Ok(view) => self.profiles.set(view),
            Err(e) => self.notify(e, true),
        }
        match ipc::installed_mods().await {
            Ok(mods) => self.installed.set(mods),
            Err(e) => self.notify(e, true),
        }
        spawn_local(async move {
            // Offline, or Thunderstore is down: the last answer stays.
            if let Ok(list) = ipc::mod_updates().await {
                self.updates.set(list);
            }
        });
    }

    /// Makes `name` the active profile and loads its mods. False (after saying
    /// why) if that failed.
    pub async fn switch_profile(self, name: &str) -> bool {
        match ipc::switch_profile(name).await {
            Ok(view) => {
                self.profiles.set(view);
                // The last profile's updates aren't this one's.
                self.updates.set(Vec::new());
                self.reload().await;
                true
            }
            Err(e) => {
                self.notify(e, true);
                false
            }
        }
    }

    // --- Theme ---

    /// Keeps `data-theme` on the page in step with the user's pick, or with the
    /// system's look when they picked none.
    fn follow_theme(self) {
        apply_theme(None);
        spawn_local(async move { self.theme.set(ipc::get_theme().await) });
        Effect::new(move |_| apply_theme(self.theme.get().as_deref()));
        if let Ok(Some(query)) = window().match_media(DARK_QUERY) {
            let changed = Closure::<dyn Fn()>::new(move || {
                apply_theme(self.theme.get_untracked().as_deref())
            });
            query.set_onchange(Some(changed.as_ref().unchecked_ref()));
            // Both live as long as the page.
            changed.forget();
            std::mem::forget(query);
        }
    }

    /// Saves the user's pick ("light", "dark" or `None` for the system's) and
    /// gives it to the window too (its title bar).
    pub fn set_theme(self, theme: Option<String>) {
        self.theme.set(theme.clone());
        spawn_local(async move {
            if let Err(e) = ipc::set_theme(theme.as_deref()).await {
                self.notify(e, true);
            }
        });
    }

    pub fn is_installed(self, full_name: &str) -> bool {
        self.installed
            .with(|mods| mods.iter().any(|m| m.full_name == full_name))
    }

    /// The version of `full_name` in the active profile, if it's installed.
    pub fn installed_version(self, full_name: &str) -> Option<String> {
        self.installed.with(|mods| {
            mods.iter()
                .find(|m| m.full_name == full_name)
                .map(|m| m.version.clone())
        })
    }

    /// The active profile's name, read once (not reactively).
    pub fn active_profile(self) -> String {
        self.profiles.with_untracked(|p| p.active.clone())
    }

    // --- Mod pages ---

    /// The mod page on screen, if any.
    pub fn current_page(self) -> Option<String> {
        self.open_pages
            .with(|pages| pages.last().map(|p| p.full_name.clone()))
    }

    pub fn open_mod(self, full_name: impl Into<String>) {
        let page = OpenPage {
            full_name: full_name.into(),
            scroll_below: content_scroll(),
        };
        self.open_pages.update(|pages| pages.push(page));
        set_content_scroll(0);
    }

    /// Closes the newest mod page and puts the view under it back where it was.
    pub fn back(self) {
        if let Some(Some(page)) = self.open_pages.try_update(Vec::pop) {
            request_animation_frame(move || set_content_scroll(page.scroll_below));
        }
    }

    /// Closes every mod page (when the user picks a page in the sidebar).
    pub fn close_mod_pages(self) {
        if self.open_pages.with_untracked(|pages| !pages.is_empty()) {
            self.open_pages.set(Vec::new());
        }
    }

    // --- Jobs ---

    /// Installs a mod into the active profile, or a modpack into a new profile of
    /// its own. `version: None` means the latest.
    pub fn install(
        self,
        full_name: String,
        name: String,
        is_modpack: bool,
        version: Option<String>,
    ) {
        let label = match &version {
            Some(v) => format!("{name} v{v}"),
            None => name,
        };
        self.run(move || async move {
            if is_modpack {
                let view = ipc::install_modpack(&full_name, version.as_deref()).await?;
                Ok(format!(
                    "Installed {label} in its own profile, “{}”.",
                    view.active
                ))
            } else {
                ipc::install_mod(&full_name, version.as_deref()).await?;
                Ok(format!("Installed {label} in “{}”.", self.active_profile()))
            }
        });
    }

    /// Shows a message for a few seconds (longer for errors).
    pub fn notify(self, text: impl Into<String>, error: bool) {
        self.notice_count.update_value(|n| *n += 1);
        let id = self.notice_count.get_value();
        self.notice.set(Some(Notice {
            id,
            text: text.into(),
            error,
        }));
        let seconds = if error { 10 } else { 5 };
        set_timeout(
            move || {
                if self
                    .notice
                    .with_untracked(|n| n.as_ref().is_some_and(|n| n.id == id))
                {
                    self.notice.set(None);
                }
            },
            Duration::from_secs(seconds),
        );
    }

    /// Runs a job that changes profiles or starts the game. Ignored while another runs.
    /// Afterwards reloads the state and shows the job's message (or its error).
    pub fn run<F, Fut>(self, job: F)
    where
        F: FnOnce() -> Fut + 'static,
        Fut: Future<Output = Result<String, String>> + 'static,
    {
        self.run_as("Getting ready…", job);
    }

    /// Like [`run`](Self::run), with `task` shown in the progress panel while it runs.
    pub fn run_as<F, Fut>(self, task: &str, job: F)
    where
        F: FnOnce() -> Fut + 'static,
        Fut: Future<Output = Result<String, String>> + 'static,
    {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.task.set(Some(task.to_owned()));
        self.progress.set(None);
        self.notice.set(None);
        spawn_local(async move {
            let result = job().await;
            self.reload().await;
            self.busy.set(false);
            self.task.set(None);
            self.progress.set(None);
            match result {
                Ok(message) => self.notify(message, false),
                Err(error) => self.notify(error, true),
            }
        });
    }
}

const DARK_QUERY: &str = "(prefers-color-scheme: dark)";

/// Sets `data-theme` ("light" or "dark") on the page, which picks the colors in
/// styles.css. `None` follows the system.
fn apply_theme(theme: Option<&str>) {
    let dark = match theme {
        Some("light") => false,
        Some("dark") => true,
        _ => window()
            .match_media(DARK_QUERY)
            .ok()
            .flatten()
            .is_some_and(|query| query.matches()),
    };
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("data-theme", if dark { "dark" } else { "light" });
    }
}

/// How far the main content area is scrolled.
fn content_scroll() -> i32 {
    document()
        .query_selector(".content")
        .ok()
        .flatten()
        .map_or(0, |content| content.scroll_top())
}

fn set_content_scroll(top: i32) {
    if let Ok(Some(content)) = document().query_selector(".content") {
        content.set_scroll_top(top);
    }
}
