//! The active profile's page: its mods, their settings and the game's log, with
//! Play, Share and the profile's other actions on top.

use leptos::{
    ev::{KeyboardEvent, MouseEvent},
    prelude::*,
    task::spawn_local,
};

use crate::{
    app::Page,
    components::{
        EmptyState, INFO_ICON, Icon, MenuButton, MenuItem, PLAY_ICON, PLUS_ICON, SHARE_ICON, plural,
    },
    ipc::{self, GameInstall, InstalledMod, Store},
    pages::{game_log::LogView, mod_settings::ModSettings},
    state::{AppState, ProfileDialog},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Mods,
    Settings,
    Log,
}

#[component]
pub fn LibraryPage(page: RwSignal<Page>) -> impl IntoView {
    let state = AppState::get();
    let tab = RwSignal::new(Tab::Mods);
    // Changes only when another profile becomes active (not on every install).
    let active_profile = Memo::new(move |_| state.profiles.with(|p| p.active.clone()));
    // Outer None: still looking. Inner None: not found.
    let game = RwSignal::new(None::<Option<GameInstall>>);
    spawn_local(async move { game.set(Some(ipc::get_game().await.ok().flatten())) });

    let mod_count = move || {
        state
            .installed
            .with(|mods| mods.iter().filter(|m| !m.is_loader()).count())
    };
    let loader = move || {
        state.installed.with(|mods| {
            mods.iter()
                .find(|m| m.is_loader())
                .map(|m| m.version.clone())
        })
    };
    let meta = move || {
        let mut parts = vec![plural(mod_count(), "mod")];
        if let Some(version) = loader() {
            parts.push(format!("BepInEx {version}"));
        }
        if let Some(Some(install)) = game.get() {
            parts.push(
                match install.store {
                    Store::Steam => "Game found in Steam",
                    Store::Gog => "Game found in GOG",
                    Store::Xbox => "Game found in the Xbox app",
                    Store::Manual => "Game in a folder you chose",
                }
                .to_owned(),
            );
        }
        parts.join(" · ")
    };

    let play = move |vanilla: bool| state.play(vanilla, false);
    let share = move |_| {
        let name = state.active_profile();
        spawn_local(async move {
            match ipc::share_profile(&name).await {
                Ok(code) => {
                    let copied = ipc::copy_text(&code).await.is_ok();
                    state
                        .profile_dialog
                        .set(Some(ProfileDialog::Share { name, code, copied }));
                }
                Err(e) => state.notify(e, true),
            }
        })
    };
    let delete = move || {
        let name = state.active_profile();
        state.confirm(
            format!("Delete “{name}”?"),
            "Its mods and their settings are deleted from this PC. This can't be undone.",
            "Delete profile",
            move || {
                spawn_local(async move {
                    match ipc::delete_profile(&name).await {
                        Ok(view) => {
                            state.profiles.set(view);
                            state.updates.set(Vec::new());
                            state.reload().await;
                            state.notify(format!("Deleted “{name}”."), false);
                        }
                        Err(e) => state.notify(e, true),
                    }
                })
            },
        );
    };

    let tab_button = move |value: Tab, label: &'static str| {
        view! {
            <button
                class="tab"
                role="tab"
                class:active=move || tab.get() == value
                aria-selected=move || (tab.get() == value).to_string()
                on:click=move |_| tab.set(value)
            >
                {label}
                {(value == Tab::Mods).then(|| view! { <span class="tab-count">{mod_count}</span> })}
            </button>
        }
    };

    view! {
        <header class="page-head">
            <div class="page-head-text">
                <h1>{move || active_profile.get()}</h1>
                <p class="page-sub">
                    {meta}
                    <Show when=move || game.get() == Some(None)>
                        " · "
                        <button class="text-button" on:click=move |_| page.set(Page::Settings)>
                            "Game not found: choose its folder"
                        </button>
                    </Show>
                </p>
            </div>
            <div class="page-actions">
                <button class="button subtle" on:click=share>
                    <span class="icon" inner_html=SHARE_ICON></span>
                    "Share"
                </button>
                <MenuButton
                    label="More for this profile"
                    items=vec![MenuItem::danger("Delete profile…", delete)]
                />
                <button class="button" disabled=move || state.busy.get() on:click=move |_| play(true)>
                    "Play without mods"
                </button>
                <button
                    class="button primary play-button"
                    disabled=move || state.busy.get()
                    on:click=move |_| play(false)
                >
                    <span class="icon" inner_html=PLAY_ICON></span>
                    "Play"
                </button>
            </div>
        </header>
        <UpdatesBar/>
        <div class="pivot-row">
            <nav class="tabs" role="tablist" aria-label="This profile">
                {tab_button(Tab::Mods, "Mods")}
                {tab_button(Tab::Settings, "Mod settings")}
                {tab_button(Tab::Log, "Game log")}
            </nav>
            <button class="button subtle accent-text small" on:click=move |_| page.set(Page::Browse)>
                <span class="icon" inner_html=PLUS_ICON></span>
                "Add mods"
            </button>
        </div>
        {move || match tab.get() {
            Tab::Mods => view! { <InstalledMods page=page/> }.into_any(),
            Tab::Settings => view! { <ModSettings profile=active_profile.get()/> }.into_any(),
            Tab::Log => {
                view! {
                    <div class="card log-card">
                        <LogView profile=Some(active_profile.get()) active=true/>
                    </div>
                }
                    .into_any()
            }
        }}
    }
}

/// "2 updates available", with a button that installs them all.
#[component]
fn UpdatesBar() -> impl IntoView {
    let state = AppState::get();
    let update_all = move |_| {
        state.run_as("Updating mods…", move || async move {
            let list = state.updates.get_untracked();
            for update in &list {
                ipc::install_mod(&update.full_name, None).await?;
            }
            Ok(match list.as_slice() {
                [one] => format!("Updated {} to v{}.", one.name, one.latest),
                _ => format!("Updated {} mods.", list.len()),
            })
        })
    };
    move || {
        let list = state.updates.get();
        (!list.is_empty()).then(|| {
            let count = list.len();
            // The first few by name; the rest as a number.
            let mut names = list
                .iter()
                .take(3)
                .map(|u| format!("{} v{}", u.name, u.latest))
                .collect::<Vec<_>>()
                .join(", ");
            if count > 3 {
                names.push_str(&format!(" and {} more", count - 3));
            }
            view! {
                <div class="info-bar" role="status">
                    <span class="icon info-icon" inner_html=INFO_ICON></span>
                    <span class="info-text">
                        <strong>
                            {if count == 1 {
                                "1 update available.".to_owned()
                            } else {
                                format!("{count} updates available.")
                            }}
                        </strong>
                        " "
                        {names}
                    </span>
                    <button class="button small" disabled=move || state.busy.get() on:click=update_all>
                        {if count == 1 { "Update" } else { "Update all" }}
                    </button>
                </div>
            }
        })
    }
}

#[component]
fn InstalledMods(page: RwSignal<Page>) -> impl IntoView {
    let state = AppState::get();
    let mods = move || {
        state
            .installed
            .get()
            .into_iter()
            .filter(|m| !m.is_loader())
            .collect::<Vec<_>>()
    };

    view! {
        <Show
            when=move || state.installed.with(|mods| mods.iter().any(|m| !m.is_loader()))
            fallback=move || {
                view! {
                    <EmptyState
                        icon=Page::Library.icon()
                        title="No mods in this profile yet"
                        body="Find mods or a modpack in Browse and they will show up here."
                    >
                        <button class="button primary" on:click=move |_| page.set(Page::Browse)>
                            "Browse mods"
                        </button>
                    </EmptyState>
                }
            }
        >
            <ul class="list-card">
                <For
                    each=mods
                    key=|m| (m.full_name.clone(), m.version.clone())
                    children=move |m| view! { <ModRow m=m/> }
                />
            </ul>
        </Show>
    }
}

/// One installed mod. Clicking it opens its page (mods built on this PC have none).
#[component]
fn ModRow(m: InstalledMod) -> impl IntoView {
    let state = AppState::get();
    let has_page = !m.local;
    let update = {
        let full_name = m.full_name.clone();
        Memo::new(move |_| {
            state.updates.with(|list| {
                list.iter()
                    .find(|u| u.full_name == full_name)
                    .map(|u| u.latest.clone())
            })
        })
    };
    let open = {
        let full_name = m.full_name.clone();
        move || {
            if has_page {
                state.open_mod(full_name.clone());
            }
        }
    };
    let remove = {
        let (full_name, name) = (m.full_name.clone(), m.name.clone());
        move || {
            let (full_name, name) = (full_name.clone(), name.clone());
            state.run(move || async move {
                ipc::uninstall_mod(&full_name).await?;
                Ok(format!("Removed {name}."))
            })
        }
    };
    let install_update = {
        let (full_name, name) = (m.full_name.clone(), m.name.clone());
        move |ev: MouseEvent| {
            ev.stop_propagation();
            state.install(full_name.clone(), name.clone(), false, None);
        }
    };
    let mut items = Vec::new();
    if has_page {
        items.push(MenuItem::new("Mod page", open.clone()));
    }
    items.push(MenuItem::danger("Remove", remove));
    let on_enter = {
        let open = open.clone();
        move |ev: KeyboardEvent| {
            if ev.key() == "Enter" {
                open();
            }
        }
    };

    view! {
        <li
            class="list-row"
            class:clickable=has_page
            tabindex=has_page.then_some("0")
            on:click=move |_| open()
            on:keydown=on_enter
        >
            <Icon url=m.icon_url.clone() class="row-icon"/>
            <div class="row-main">
                <div class="row-title">
                    <span class="row-name">{m.name.clone()}</span>
                    <span class="row-by">"by " {m.owner.clone()}</span>
                    {m.local.then(|| view! { <span class="badge ok">"Your mod"</span> })}
                </div>
                <div class="row-desc">{m.description.clone()}</div>
            </div>
            <div class="row-side">
                {move || {
                    update
                        .get()
                        .map(|latest| {
                            view! {
                                <button
                                    class="button small accent-text"
                                    disabled=move || state.busy.get()
                                    on:click=install_update.clone()
                                >
                                    {format!("Update to v{latest}")}
                                </button>
                            }
                        })
                }}
                <span class="row-version">"v" {m.version.clone()}</span>
                <MenuButton label=format!("More for {}", m.name) items=items/>
            </div>
        </li>
    }
}
