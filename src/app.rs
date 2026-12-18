use leptos::{prelude::*, task::spawn_local};

use crate::{
    ipc,
    pages::{BrowsePage, CreatePage, LibraryPage, ModPage, ProfilesPage, SettingsPage},
    state::AppState,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Library,
    Browse,
    Profiles,
    Create,
    Settings,
}

impl Page {
    const ALL: [Page; 5] = [
        Page::Library,
        Page::Browse,
        Page::Profiles,
        Page::Create,
        Page::Settings,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Library => "Library",
            Page::Browse => "Browse",
            Page::Profiles => "Profiles",
            Page::Create => "Create",
            Page::Settings => "Settings",
        }
    }

    /// 24×24 stroke icons; they take their color from the surrounding text.
    pub fn icon(self) -> &'static str {
        match self {
            Page::Library => {
                r#"<svg viewBox="0 0 24 24"><rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/></svg>"#
            }
            Page::Browse => {
                r#"<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/></svg>"#
            }
            Page::Profiles => {
                r#"<svg viewBox="0 0 24 24"><path d="M12 3.5 3.5 8l8.5 4.5L20.5 8z"/><path d="m3.5 12.5 8.5 4.5 8.5-4.5"/><path d="m3.5 16.5 8.5 4.5 8.5-4.5"/></svg>"#
            }
            Page::Create => {
                r#"<svg viewBox="0 0 24 24"><path d="m8.5 7-5 5 5 5"/><path d="m15.5 7 5 5-5 5"/><path d="m13.5 4.5-3 15"/></svg>"#
            }
            Page::Settings => {
                r#"<svg viewBox="0 0 24 24"><path d="M4 7h16M4 17h16"/><circle class="knob" cx="9" cy="7" r="2.5"/><circle class="knob" cx="15" cy="17" r="2.5"/></svg>"#
            }
        }
    }
}

const PLAY_ICON: &str = r#"<svg viewBox="0 0 24 24"><path d="M8 5.5v13l10.5-6.5z"/></svg>"#;

#[component]
pub fn App() -> impl IntoView {
    let state = AppState::provide();
    let page = RwSignal::new(Page::Library);
    let version = RwSignal::new(None::<String>);

    spawn_local(async move {
        if let Ok(v) = ipc::app_version().await {
            version.set(Some(v));
        }
    });

    view! {
        // An open mod's workspace takes the whole window, like a game engine's editor.
        <div
            class="shell"
            class:editing=move || {
                state.editing.get() && page.get() == Page::Create && state.current_page().is_none()
            }
        >
            <Sidebar page=page version=version/>
            <main class="content">
                // Kept (hidden) under a mod page, so Back returns to the same search and scroll.
                <div class:hidden=move || state.current_page().is_some() || page.get() == Page::Create>
                    {move || match page.get() {
                        Page::Library => view! { <LibraryPage page=page/> }.into_any(),
                        Page::Browse => view! { <BrowsePage/> }.into_any(),
                        Page::Profiles => view! { <ProfilesPage/> }.into_any(),
                        Page::Settings => view! { <SettingsPage/> }.into_any(),
                        // Always loaded below, so open files and unsaved edits survive page switches.
                        Page::Create => ().into_any(),
                    }}
                </div>
                <div class:hidden=move || page.get() != Page::Create || state.current_page().is_some()>
                    <CreatePage visible=Signal::derive(move || {
                        page.get() == Page::Create && state.current_page().is_none()
                    })/>
                </div>
                {move || state.current_page().map(|full_name| view! { <ModPage full_name=full_name/> })}
            </main>
        </div>
        <Toasts/>
        <ConfirmDialog/>
    }
}

#[component]
fn Sidebar(page: RwSignal<Page>, version: RwSignal<Option<String>>) -> impl IntoView {
    let state = AppState::get();

    let switch_profile = move |name: String| {
        spawn_local(async move {
            match ipc::switch_profile(&name).await {
                Ok(view) => {
                    state.profiles.set(view);
                    state.reload().await;
                }
                Err(e) => state.notify(e, true),
            }
        })
    };
    let play = move |vanilla: bool| state.play(vanilla, false);

    view! {
        <aside class="sidebar">
            <div class="brand">
                <span class="brand-name">"Toto's Mod Loader"</span>
            </div>
            <nav class="nav">
                {Page::ALL
                    .into_iter()
                    .map(|p| {
                        view! {
                            <button
                                class="nav-item"
                                class:active=move || page.get() == p
                                on:click=move |_| {
                                    page.set(p);
                                    state.close_mod_pages();
                                }
                            >
                                <span class="nav-icon" inner_html=p.icon()></span>
                                {p.label()}
                            </button>
                        }
                    })
                    .collect_view()}
            </nav>
            <div class="play-area">
                <label class="field-label" for="profile-select">
                    "Profile"
                </label>
                <select
                    id="profile-select"
                    class="select"
                    disabled=move || state.busy.get()
                    on:change=move |ev| switch_profile(event_target_value(&ev))
                >
                    <For
                        each=move || state.profiles.get().profiles
                        key=|p| p.name.clone()
                        children=move |p| {
                            let name = p.name.clone();
                            let value = p.name.clone();
                            view! {
                                <option
                                    value=value
                                    prop:selected=move || state.profiles.with(|v| v.active == name)
                                >
                                    {p.name}
                                </option>
                            }
                        }
                    />
                </select>
                <button
                    class="button primary play"
                    disabled=move || state.busy.get()
                    on:click=move |_| play(false)
                >
                    <span class="play-icon" inner_html=PLAY_ICON></span>
                    "Play"
                </button>
                <button
                    class="text-button"
                    disabled=move || state.busy.get()
                    on:click=move |_| play(true)
                >
                    "Play without mods"
                </button>
            </div>
            <div class="sidebar-footer">{move || version.get().map(|v| format!("v{v}"))}</div>
        </aside>
    }
}

/// A yes/no question over the whole window (see `AppState::confirm`).
#[component]
fn ConfirmDialog() -> impl IntoView {
    let state = AppState::get();
    let confirm_button = NodeRef::<leptos::html::Button>::new();
    // Put the focus on the main button, so Enter confirms and Escape cancels.
    Effect::new(move |_| {
        if state.dialog.with(Option::is_some) {
            request_animation_frame(move || {
                if let Some(button) = confirm_button.get_untracked() {
                    let _ = button.focus();
                }
            });
        }
    });
    move || {
        state.dialog.get().map(|dialog| {
            view! {
                <div
                    class="dialog-backdrop"
                    on:click=move |_| state.answer(false)
                    on:keydown=move |ev| {
                        if ev.key() == "Escape" {
                            state.answer(false);
                        }
                    }
                >
                    <div
                        class="dialog card"
                        role="alertdialog"
                        aria-modal="true"
                        on:click=move |ev| ev.stop_propagation()
                    >
                        <h2>{dialog.title}</h2>
                        <p>{dialog.body}</p>
                        <div class="dialog-actions">
                            <button class="button" on:click=move |_| state.answer(false)>"Cancel"</button>
                            <button class="button primary" node_ref=confirm_button on:click=move |_| state.answer(true)>
                                {dialog.confirm}
                            </button>
                        </div>
                    </div>
                </div>
            }
        })
    }
}

/// Bottom-right corner: progress of the running job, then its result.
#[component]
fn Toasts() -> impl IntoView {
    let state = AppState::get();
    view! {
        <div class="toasts" aria-live="polite">
            <Show when=move || state.busy.get()>
                <div class="toast">
                    {move || match state.progress.get() {
                        Some(p) if p.total > 0 => {
                            let percent = p.done * 100 / p.total;
                            view! {
                                <div class="toast-title">"Installing " {p.current}</div>
                                <div class="progress">
                                    <div class="progress-bar" style:width=format!("{percent}%")></div>
                                </div>
                                <div class="toast-sub">{format!("{} of {}", p.done + 1, p.total)}</div>
                            }
                                .into_any()
                        }
                        _ => {
                            let task = state.task.get().unwrap_or_else(|| "Working…".to_owned());
                            view! { <div class="toast-title">{task}</div> }.into_any()
                        }
                    }}
                </div>
            </Show>
            {move || {
                state
                    .notice
                    .get()
                    .map(|n| {
                        view! {
                            <div class="toast" class:error=n.error>
                                <div class="toast-title">{n.text}</div>
                                <button
                                    class="toast-close"
                                    aria-label="Dismiss"
                                    on:click=move |_| state.notice.set(None)
                                >
                                    "×"
                                </button>
                            </div>
                        }
                    })
            }}
        </div>
    }
}
