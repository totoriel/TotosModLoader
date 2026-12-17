//! Library: the active profile's mods, their settings, and the game's log.

use leptos::{
    ev::{KeyboardEvent, MouseEvent},
    prelude::*,
};

use crate::{
    app::Page,
    components::{EmptyState, Icon, plural},
    ipc,
    pages::{game_log::LogView, mod_settings::ModSettings},
    state::AppState,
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

    let tab_button = move |value: Tab, label: &'static str| {
        view! {
            <button class="tab" class:active=move || tab.get() == value on:click=move |_| tab.set(value)>
                {label}
            </button>
        }
    };

    view! {
        <header class="page-header">
            <h1>"Library"</h1>
            <p>
                {move || {
                    let count = state.installed.with(|m| m.iter().filter(|m| !m.is_loader()).count());
                    format!("{} in the “{}” profile.", plural(count, "mod"), active_profile.get())
                }}
            </p>
        </header>
        <nav class="tabs" role="tablist">
            {tab_button(Tab::Mods, "Mods")}
            {tab_button(Tab::Settings, "Mod settings")}
            {tab_button(Tab::Log, "Game log")}
        </nav>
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

#[component]
fn InstalledMods(page: RwSignal<Page>) -> impl IntoView {
    let state = AppState::get();
    let has_mods = move || {
        state
            .installed
            .with(|mods| mods.iter().any(|m| !m.is_loader()))
    };
    let remove = move |full_name: String, name: String| {
        state.run(move || async move {
            ipc::uninstall_mod(&full_name).await?;
            Ok(format!("Removed {name}."))
        })
    };

    view! {
        <Show
            when=has_mods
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
            <div class="mod-list">
                <For
                    each=move || state.installed.get()
                    key=|m| (m.full_name.clone(), m.version.clone())
                    children=move |m| {
                        let is_loader = m.is_loader();
                        // Mods built on this PC have no Thunderstore page to open.
                        let has_page = !m.local;
                        let full_name = m.full_name.clone();
                        let name = m.name.clone();
                        let (to_open, to_open_on_enter) = (m.full_name.clone(), m.full_name.clone());
                        view! {
                            <article
                                class="card mod-card compact"
                                class:clickable=has_page
                                tabindex=has_page.then_some("0")
                                on:click=move |_| {
                                    if has_page {
                                        state.open_mod(to_open.clone());
                                    }
                                }
                                on:keydown=move |ev: KeyboardEvent| {
                                    if has_page && ev.key() == "Enter" {
                                        state.open_mod(to_open_on_enter.clone());
                                    }
                                }
                            >
                                <Icon url=m.icon_url.clone() class="mod-icon small"/>
                                <div class="mod-body">
                                    <div class="mod-heading">
                                        <h3>{m.name}</h3>
                                        <span class="mod-owner">"by " {m.owner}</span>
                                        {m.local.then(|| view! { <span class="badge ok">"Your mod"</span> })}
                                    </div>
                                    <p class="mod-desc one-line">{m.description}</p>
                                </div>
                                <div class="mod-side inline">
                                    <span class="mod-version">"v" {m.version}</span>
                                    {if is_loader {
                                        view! { <span class="badge">"Mod loader"</span> }.into_any()
                                    } else {
                                        view! {
                                            <button
                                                class="button small"
                                                disabled=move || state.busy.get()
                                                on:click=move |ev: MouseEvent| {
                                                    ev.stop_propagation();
                                                    remove(full_name.clone(), name.clone());
                                                }
                                            >
                                                "Remove"
                                            </button>
                                        }
                                            .into_any()
                                    }}
                                </div>
                            </article>
                        }
                    }
                />
            </div>
        </Show>
    }
}
