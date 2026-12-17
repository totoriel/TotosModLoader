//! Create: make your own mods. One-time setup, your projects, the new-mod
//! wizard, and the workspace when a project is open.

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};

use crate::{
    components::PageHeader,
    format,
    ipc::{self, EditsView, ProjectInfo, SdkStatus},
    pages::{live_editor::LiveEditor, workspace::Workspace},
    state::AppState,
};

const BEPINEX_DOCS: &str = "https://docs.bepinex.dev/articles/dev_guide/plugin_tutorial/index.html";
const HARMONY_DOCS: &str = "https://harmony.pardeike.net/articles/intro.html";

#[component]
pub fn CreatePage(#[prop(into)] visible: Signal<bool>) -> impl IntoView {
    let state = AppState::get();
    let sdk = RwSignal::new(None::<SdkStatus>);
    let projects = RwSignal::new(None::<Vec<ProjectInfo>>);
    let open = RwSignal::new(None::<ProjectInfo>);
    let exploring = RwSignal::new(false);

    let load = move || {
        spawn_local(async move {
            if let Ok(status) = ipc::modding_status().await {
                sdk.set(Some(status));
            }
            match ipc::list_projects().await {
                Ok(list) => projects.set(Some(list)),
                Err(e) => state.notify(e, true),
            }
        })
    };
    // Load when the page is first shown, and refresh whenever the user comes back to the list.
    let open_id = Memo::new(move |_| open.with(|o| o.as_ref().map(|p| p.id.clone())));
    Effect::new(move |_| {
        if visible.get() && open_id.get().is_none() {
            load();
        }
    });

    move || match (open_id.get(), exploring.get()) {
        (Some(_), _) => {
            let project = open.get_untracked().expect("open_id is Some");
            view! { <Workspace project=project open=open visible=visible/> }.into_any()
        }
        (None, true) => view! { <LiveExplorer exploring=exploring visible=visible/> }.into_any(),
        (None, false) => {
            view! { <CreateHome sdk=sdk projects=projects open=open exploring=exploring/> }
                .into_any()
        }
    }
}

/// The live editor on its own: look inside the game running with any profile.
/// Changes last until the game closes; a mod's workspace is where they're kept.
#[component]
fn LiveExplorer(exploring: RwSignal<bool>, #[prop(into)] visible: Signal<bool>) -> impl IntoView {
    let state = AppState::get();
    let edits = RwSignal::new(EditsView::default());
    let profile = Signal::derive(move || state.profiles.with(|p| p.active.clone()));
    view! {
        <div class="explorer">
            <header class="ws-bar">
                <button class="back-button inline" on:click=move |_| exploring.set(false)>"← Create"</button>
                <div class="ws-title">
                    <h2>"Live editor"</h2>
                    <span class="hint">
                        {move || format!(
                            "The game running with “{}”. Changes here last until the game closes; to keep them, make them in your mod's Live game tab.",
                            profile.get()
                        )}
                    </span>
                </div>
            </header>
            <LiveEditor
                profile=profile
                project=None
                edits=edits
                visible=visible
                start=move |()| state.play(false, true)
                start_label="Start the game"
            />
        </div>
    }
}

#[component]
fn CreateHome(
    sdk: RwSignal<Option<SdkStatus>>,
    projects: RwSignal<Option<Vec<ProjectInfo>>>,
    open: RwSignal<Option<ProjectInfo>>,
    exploring: RwSignal<bool>,
) -> impl IntoView {
    let state = AppState::get();
    let name = RwSignal::new(String::new());
    let author = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let hook_style = RwSignal::new("harmony".to_owned());
    let creating = RwSignal::new(false);

    // Suggest the author name used last time.
    Effect::new(move |_| {
        if author.with_untracked(String::is_empty)
            && let Some(team) =
                projects.with(|p| p.as_ref().and_then(|p| p.first().map(|p| p.team.clone())))
        {
            author.set(team);
        }
    });

    let setup = move |_| {
        state.run_as("Setting up modding…", move || async move {
            state.setup_progress.set(None);
            let status = ipc::setup_modding().await;
            state.setup_progress.set(None);
            let status = status?;
            let version = status.version.clone().unwrap_or_default();
            sdk.set(Some(status));
            Ok(format!("Modding is ready (.NET {version})."))
        })
    };

    let identifier = |text: &str| {
        !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let name_problem = move || {
        let n = name.get();
        if n.is_empty() {
            None
        } else if !identifier(&n) || !n.starts_with(|c: char| c.is_ascii_alphabetic()) {
            Some("Start with a letter; use only letters, numbers and _ (no spaces).")
        } else if n.len() > 32 {
            Some("Up to 32 characters.")
        } else {
            None
        }
    };
    let author_problem = move || {
        let a = author.get();
        (!a.is_empty() && !identifier(&a)).then_some("Use only letters, numbers and _.")
    };
    let can_create = move || {
        sdk.with(|s| s.as_ref().is_some_and(|s| s.ready))
            && !name.with(String::is_empty)
            && !author.with(String::is_empty)
            && name_problem().is_none()
            && author_problem().is_none()
            && description.with(|d| d.chars().count() <= 250)
            && !state.busy.get()
    };

    let create = move |ev: SubmitEvent| {
        ev.prevent_default();
        let (n, a, d, h) = (
            name.get_untracked(),
            author.get_untracked(),
            description.get_untracked(),
            hook_style.get_untracked(),
        );
        state.dotnet_output.set(Vec::new());
        creating.set(true);
        state.run_as("Creating your mod…", move || async move {
            let result = ipc::create_project(&n, &a, &d, &h).await;
            creating.set(false);
            let info = result?;
            name.set(String::new());
            description.set(String::new());
            open.set(Some(info.clone()));
            Ok(format!(
                "Created {}. Its code is in Documents › Silksong Mods › {}.",
                info.name, info.id
            ))
        });
    };

    let learn = move |url: &'static str| {
        move |_| {
            spawn_local(async move {
                if let Err(e) = ipc::open_url(url).await {
                    state.notify(e, true);
                }
            })
        }
    };

    view! {
        <PageHeader
            title="Create"
            subtitle="Make your own mods: write the code, build it, test it in the game and publish it, all in here."
        />
        {move || match sdk.get() {
            None => view! { <p class="result-count">"Checking your modding setup…"</p> }.into_any(),
            Some(status) if status.ready => {
                let source = if status.source.as_deref() == Some("launcher") { "set up by the launcher" } else { "already on this PC" };
                view! {
                    <p class="result-count ready-line">
                        <span class="dot-ok"></span>
                        {format!("Ready to build mods: .NET {} ({source}).", status.version.unwrap_or_default())}
                    </p>
                }
                    .into_any()
            }
            Some(_) => {
                view! {
                    <section class="card setup-card">
                        <div class="setup-text">
                            <h2>"One-time setup"</h2>
                            <p>
                                "Building mods needs Microsoft's free .NET 10 SDK. The launcher downloads the official one for you "
                                "(about 290 MB) into its own folder, checks it against Microsoft's checksum, and nothing else on your PC changes."
                            </p>
                            {move || {
                                state.setup_progress.get().map(|p| {
                                    let percent = (p.done * 100).checked_div(p.total).unwrap_or(0);
                                    let detail = if p.stage == "Downloading" {
                                        format!("Downloading… {} of {}", format::size(p.done), format::size(p.total))
                                    } else {
                                        format!("{}… {percent}%", p.stage)
                                    };
                                    view! {
                                        <div class="progress big"><div class="progress-bar" style:width=format!("{percent}%")></div></div>
                                        <p class="hint">{detail}</p>
                                    }
                                })
                            }}
                        </div>
                        <button class="button primary big" disabled=move || state.busy.get() on:click=setup>
                            "Set up modding"
                        </button>
                    </section>
                }
                    .into_any()
            }
        }}
        <div class="create-grid">
            <section>
                <h2 class="section-title">"Your mods"</h2>
                {move || match projects.get() {
                    None => view! { <p class="result-count">"Loading…"</p> }.into_any(),
                    Some(list) if list.is_empty() => {
                        view! {
                            <div class="card empty-state small">
                                <p>"No mods yet. Make your first one with the form."</p>
                            </div>
                        }
                            .into_any()
                    }
                    Some(list) => {
                        view! {
                            <div class="project-list">
                                {list
                                    .into_iter()
                                    .map(|p| {
                                        let target = p.clone();
                                        view! {
                                            <article class="card project-card clickable" on:click=move |_| open.set(Some(target.clone()))>
                                                <div class="project-icon">"</>"</div>
                                                <div class="mod-body">
                                                    <div class="mod-heading">
                                                        <h3>{p.name.replace('_', " ")}</h3>
                                                        <span class="mod-owner">{format!("v{} · by {}", p.version, p.team)}</span>
                                                    </div>
                                                    <p class="mod-desc one-line">{p.description.clone()}</p>
                                                    <p class="hint one-line">{p.path.clone()}</p>
                                                </div>
                                                <button class="button small">"Open"</button>
                                            </article>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                            .into_any()
                    }
                }}
                <section class="card learn-card live-card">
                    <div>
                        <h3>"Look inside the game"</h3>
                        <p class="setting-help">
                            "The live editor shows every object of the running game. Click things to see what they're made of, "
                            "change any value and watch it update, move the interface around, or add your own. Works with any profile."
                        </p>
                    </div>
                    <button class="button" on:click=move |_| exploring.set(true)>"Open the live editor"</button>
                </section>
                <section class="card learn-card">
                    <h3>"New to modding?"</h3>
                    <p class="setting-help">
                        "Mods are small C# programs that BepInEx loads into the game. Your mod's "
                        <code>"Awake"</code>
                        " method runs when the game starts; from there you change how the game behaves, usually by "
                        "“patching” the game's own methods with Harmony. Press Test in game to try your mod: it builds, "
                        "goes into its own test profile, and the game starts with it."
                    </p>
                    <div class="setting-actions">
                        <button class="link-row inline" on:click=learn(BEPINEX_DOCS)>"BepInEx plugin tutorial ↗"</button>
                        <button class="link-row inline" on:click=learn(HARMONY_DOCS)>"Harmony patching guide ↗"</button>
                    </div>
                </section>
            </section>

            <form class="card form-card new-mod" on:submit=create>
                <h2>"New mod"</h2>
                <p class="setting-help">"Made from the community's official Silksong mod template."</p>
                <label class="field">
                    <span class="field-label">"Mod name"</span>
                    <input
                        class="input"
                        placeholder="e.g. FasterHornet"
                        maxlength="32"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                    />
                    {move || name_problem().map(|p| view! { <span class="field-error">{p}</span> })}
                </label>
                <label class="field">
                    <span class="field-label">"Your name"</span>
                    <input
                        class="input"
                        placeholder="Your Thunderstore team, e.g. Totor"
                        maxlength="64"
                        prop:value=move || author.get()
                        on:input=move |ev| author.set(event_target_value(&ev))
                    />
                    {move || author_problem().map(|p| view! { <span class="field-error">{p}</span> })}
                    <span class="hint">"Used as the publisher name on Thunderstore."</span>
                </label>
                <label class="field">
                    <span class="field-label">"What does it do?"</span>
                    <textarea
                        class="input"
                        rows="3"
                        maxlength="250"
                        placeholder="One or two sentences for the mod list"
                        prop:value=move || description.get()
                        on:input=move |ev| description.set(event_target_value(&ev))
                    ></textarea>
                    <span class="hint">{move || format!("{} / 250", description.with(|d| d.chars().count()))}</span>
                </label>
                <label class="field">
                    <span class="field-label">"How it changes the game"</span>
                    <select class="select" on:change=move |ev| hook_style.set(event_target_value(&ev))>
                        <option value="harmony" selected=true>"Harmony (recommended for beginners)"</option>
                        <option value="monodetour">"MonoDetour (advanced)"</option>
                    </select>
                </label>
                <button class="button primary" type="submit" disabled=move || !can_create()>
                    {move || if creating.get() { "Creating…" } else { "Create mod" }}
                </button>
                <Show when=move || creating.get()>
                    <pre class="output small">{move || state.dotnet_output.with(|l| l.join("\n"))}</pre>
                </Show>
            </form>
        </div>
    }
}
