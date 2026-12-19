//! Settings: where the game is installed, the launcher's look, and the licenses
//! of what the app ships.

use leptos::{ev::MouseEvent, prelude::*, task::spawn_local};

use crate::{
    components::PageHeader,
    ipc::{self, GameInstall, Notice},
    state::AppState,
};

#[component]
pub fn SettingsPage() -> impl IntoView {
    let game = RwSignal::new(None::<GameInstall>);
    let found = RwSignal::new(Vec::<GameInstall>::new());
    let scanning = RwSignal::new(true);
    let error = RwSignal::new(None::<String>);

    let scan = move || {
        scanning.set(true);
        error.set(None);
        spawn_local(async move {
            match ipc::get_game().await {
                Ok(current) => game.set(current),
                Err(e) => error.set(Some(e)),
            }
            match ipc::detect_games().await {
                Ok(list) => found.set(list),
                Err(e) => error.set(Some(e)),
            }
            scanning.set(false);
        });
    };
    scan();

    let apply = move |result: Result<Option<GameInstall>, String>| match result {
        Ok(Some(install)) => {
            game.set(Some(install));
            error.set(None);
        }
        Ok(None) => {} // picker cancelled
        Err(e) => error.set(Some(e)),
    };
    let choose_folder =
        move |_: MouseEvent| spawn_local(async move { apply(ipc::pick_game_folder().await) });
    let use_install =
        move |path: String| spawn_local(async move { apply(ipc::set_game(&path).await.map(Some)) });
    let open_folder = move |_: MouseEvent| {
        spawn_local(async move {
            if let Err(e) = ipc::open_game_folder().await {
                error.set(Some(e));
            }
        })
    };

    view! {
        <PageHeader title="Settings" subtitle="Where the game is, and how the launcher looks."/>
        <h2 class="group-title">"Game"</h2>
        <section class="card">
            <div class="setting-row">
                <div class="setting-text">
                    <div class="setting-label">"Game folder"</div>
                    {move || match game.get() {
                        Some(install) => {
                            view! {
                                <div class="game-path">{install.path}</div>
                                <div class="tags">
                                    <span class="badge">{install.store.label()}</span>
                                    {if install.bepinex {
                                        view! { <span class="badge ok">"BepInEx installed"</span> }
                                            .into_any()
                                    } else {
                                        view! { <span class="badge">"BepInEx not installed"</span> }
                                            .into_any()
                                    }}
                                </div>
                            }
                                .into_any()
                        }
                        None if scanning.get() => {
                            view! { <div class="setting-help">"Looking for the game…"</div> }.into_any()
                        }
                        None => {
                            view! {
                                <div class="setting-help">
                                    "Not found in Steam, GOG or the Xbox app. If you installed it another way, "
                                    "for example the DRM-free download from Humble, choose its folder."
                                </div>
                            }
                                .into_any()
                        }
                    }}
                </div>
                <div class="setting-actions">
                    <Show when=move || game.with(Option::is_some)>
                        <button class="button" on:click=open_folder>
                            "Open folder"
                        </button>
                    </Show>
                    <button class="button" on:click=choose_folder>
                        "Choose folder…"
                    </button>
                </div>
            </div>
            {move || {
                let current = game.with(|g| g.as_ref().map(|g| g.path.clone()));
                let others: Vec<GameInstall> = found
                    .get()
                    .into_iter()
                    .filter(|install| Some(&install.path) != current.as_ref())
                    .collect();
                (!others.is_empty())
                    .then(|| {
                        view! {
                            <div class="setting-row stacked">
                                <div class="setting-label">"Other installs found"</div>
                                {others
                                    .into_iter()
                                    .map(|install| {
                                        let path = install.path.clone();
                                        view! {
                                            <div class="install-row">
                                                <span class="badge">{install.store.label()}</span>
                                                <span class="game-path">{install.path}</span>
                                                <button
                                                    class="button small"
                                                    on:click=move |_| use_install(path.clone())
                                                >
                                                    "Use this one"
                                                </button>
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                    })
            }}
            <div class="setting-row">
                <span class="error-text">{move || error.get()}</span>
                <button class="button" disabled=move || scanning.get() on:click=move |_| scan()>
                    {move || if scanning.get() { "Scanning…" } else { "Scan again" }}
                </button>
            </div>
        </section>
        <h2 class="group-title">"Appearance"</h2>
        <Appearance/>
        <h2 class="group-title">"About"</h2>
        <Licenses/>
    }
}

/// Light, dark, or the computer's own setting.
#[component]
fn Appearance() -> impl IntoView {
    let state = AppState::get();
    let choice = move || state.theme.get().unwrap_or_else(|| "system".to_owned());
    view! {
        <section class="card">
            <div class="setting-row">
                <div class="setting-text">
                    <label class="setting-label" for="theme-select">"Theme"</label>
                    <div class="setting-help">
                        "System follows your computer's light or dark setting."
                    </div>
                </div>
                <select
                    id="theme-select"
                    class="select"
                    on:change=move |ev| {
                        let value = event_target_value(&ev);
                        state.set_theme((value != "system").then_some(value));
                    }
                >
                    <option value="system" prop:selected=move || choice() == "system">"System"</option>
                    <option value="light" prop:selected=move || choice() == "light">"Light"</option>
                    <option value="dark" prop:selected=move || choice() == "dark">"Dark"</option>
                </select>
            </div>
        </section>
    }
}

/// "Open-source licenses": the app's own, and those of everything it ships, each one's
/// full text a click away.
#[component]
fn Licenses() -> impl IntoView {
    let notices = RwSignal::new(Vec::<Notice>::new());
    // The one shown, and its text once loaded.
    let open = RwSignal::new(None::<(String, Option<Result<String, String>>)>);
    spawn_local(async move {
        if let Ok(list) = ipc::licenses().await {
            notices.set(list);
        }
    });
    let toggle = move |id: String| {
        if open.with_untracked(|o| o.as_ref().is_some_and(|(shown, _)| *shown == id)) {
            open.set(None);
            return;
        }
        open.set(Some((id.clone(), None)));
        spawn_local(async move {
            let text = ipc::license_text(&id).await;
            open.update(|o| {
                if let Some((shown, loaded)) = o
                    && *shown == id
                {
                    *loaded = Some(text);
                }
            });
        });
    };
    view! {
        <section class="card licenses">
            <div class="setting-row stacked">
                <h3 class="setting-label">"Open-source licenses"</h3>
                <div class="setting-help">
                    "Toto's Mod Loader is free software under the GNU General Public License, version 3. "
                    "It's made with, and ships, the work of many other people, under these licenses."
                </div>
            </div>
            {move || notices.get().into_iter().map(|notice| {
                let id = notice.id.clone();
                let shown_id = notice.id.clone();
                let is_open = move || open.with(|o| o.as_ref().is_some_and(|(shown, _)| *shown == shown_id));
                let text_id = notice.id.clone();
                view! {
                    <div class="license-row">
                        <div class="license-head">
                            <div class="setting-text">
                                <div class="license-title">{notice.title}</div>
                                <div class="setting-help">{notice.what}</div>
                            </div>
                            <span class="badge">{notice.license}</span>
                            <button class="button small" on:click=move |_| toggle(id.clone())>
                                {move || if is_open() { "Hide" } else { "Show" }}
                            </button>
                        </div>
                        {move || open.with(|o| match o {
                            Some((shown, loaded)) if *shown == text_id => Some(match loaded {
                                None => view! { <p class="setting-help">"Loading…"</p> }.into_any(),
                                Some(Ok(text)) => view! { <pre class="license-text">{text.clone()}</pre> }.into_any(),
                                Some(Err(e)) => view! { <p class="error-text">{e.clone()}</p> }.into_any(),
                            }),
                            _ => None,
                        })}
                    </div>
                }
            }).collect_view()}
        </section>
    }
}
