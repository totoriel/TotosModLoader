//! Settings: where the game is installed.

use leptos::{ev::MouseEvent, prelude::*, task::spawn_local};

use crate::{
    components::PageHeader,
    ipc::{self, GameInstall},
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
        <PageHeader title="Settings" subtitle="Game location and launcher preferences."/>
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
    }
}
