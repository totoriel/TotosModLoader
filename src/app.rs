use leptos::{prelude::*, task::spawn_local};

use crate::{
    components::PLUS_ICON,
    ipc,
    pages::{
        BrowsePage, CreatePage, LibraryPage, ModPage, ProfileDialogs, ProfileList, SettingsPage,
    },
    state::{AppState, ProfileDialog},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The active profile: its mods, their settings, the game's log, and Play.
    Library,
    Browse,
    Create,
    Settings,
}

impl Page {
    /// 24×24 stroke icons; they take their color from the surrounding text.
    pub fn icon(self) -> &'static str {
        match self {
            Page::Library => {
                r#"<svg viewBox="0 0 24 24"><rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/></svg>"#
            }
            Page::Browse => {
                r#"<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/></svg>"#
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
                <div
                    class="page"
                    class:hidden=move || state.current_page().is_some() || page.get() == Page::Create
                >
                    {move || match page.get() {
                        Page::Library => view! { <LibraryPage page=page/> }.into_any(),
                        Page::Browse => view! { <BrowsePage/> }.into_any(),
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
        <ProfileDialogs page=page/>
    }
}

/// The left column: the profiles (the active one is what Play and installs use),
/// then the other pages.
#[component]
fn Sidebar(page: RwSignal<Page>, version: RwSignal<Option<String>>) -> impl IntoView {
    let state = AppState::get();
    let go = move |p: Page| {
        page.set(p);
        state.close_mod_pages();
    };
    let showing = move |p: Page| page.get() == p && state.current_page().is_none();
    let nav = move |p: Page, label: &'static str| {
        view! {
            <button
                class="side-item"
                class:active=move || showing(p)
                aria-current=move || showing(p).then_some("page")
                on:click=move |_| go(p)
            >
                <span class="side-icon" inner_html=p.icon()></span>
                {label}
            </button>
        }
    };

    view! {
        <aside class="sidebar">
            <div class="brand">
                <span class="brand-name">"Toto's Mod Loader"</span>
                <span class="brand-version">{move || version.get().map(|v| format!("v{v}"))}</span>
            </div>
            <div class="side-head">
                <span class="side-title">"Profiles"</span>
                <button
                    class="icon-btn"
                    title="New profile"
                    aria-label="New profile"
                    on:click=move |_| state.profile_dialog.set(Some(ProfileDialog::New))
                    inner_html=PLUS_ICON
                ></button>
            </div>
            <ProfileList
                showing=Signal::derive(move || showing(Page::Library))
                open=move || go(Page::Library)
            />
            <button
                class="side-link"
                on:click=move |_| state.profile_dialog.set(Some(ProfileDialog::Import))
            >
                "Import a share code"
            </button>
            <div class="side-sep" role="separator"></div>
            {nav(Page::Browse, "Browse mods")}
            {nav(Page::Create, "Create")}
            <div class="side-spacer"></div>
            {nav(Page::Settings, "Settings")}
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
                        <div class="dialog-body">
                            <h2>{dialog.title}</h2>
                            <p>{dialog.body}</p>
                        </div>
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
