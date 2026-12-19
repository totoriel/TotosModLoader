//! Profiles: separate mod setups, listed in the sidebar. Click one to open it
//! (it becomes the one Play and installs use), drag to reorder, and create,
//! import or share them in the dialogs below.

use leptos::{
    ev::{KeyboardEvent, PointerEvent, SubmitEvent},
    prelude::*,
    task::spawn_local,
};
use wasm_bindgen::JsCast;

use crate::{
    app::Page,
    components::{PLAY_ICON, plural},
    ipc,
    state::{AppState, ProfileDialog},
};

/// Space between profile rows, in pixels (matches `.profile-list` in styles.css).
const ROW_GAP: f64 = 2.0;
/// How far the pointer must move before a press counts as a drag instead of a click.
const DRAG_THRESHOLD: i32 = 4;
/// Dot colors, picked by name so a profile keeps its color when the list is reordered.
const DOTS: [&str; 7] = [
    "#7b6cf0", "#1f9c8a", "#d0632f", "#2b84d6", "#c94a92", "#4f9a2f", "#b8860b",
];

fn dot_color(name: &str) -> &'static str {
    let hash = name
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    DOTS[hash as usize % DOTS.len()]
}

/// A profile row being pressed or dragged.
#[derive(Clone, PartialEq)]
struct Drag {
    name: String,
    from: usize,
    start_y: i32,
    /// How far the pointer has moved since the press.
    dy: i32,
    /// One row's height plus the gap: how far a row moves to swap places.
    slot: f64,
    /// False until the pointer moves past `DRAG_THRESHOLD` (until then it's a click).
    moving: bool,
}

impl Drag {
    /// The position the row would land in if dropped now.
    fn target(&self, count: usize) -> usize {
        let steps = (f64::from(self.dy) / self.slot).round() as i64;
        (self.from as i64 + steps).clamp(0, count.saturating_sub(1) as i64) as usize
    }

    /// Where the dragged row is drawn: it follows the pointer, but stays within the
    /// list. Past either end it only gives a little, to show the end was reached.
    fn follow(&self, count: usize) -> f64 {
        let dy = f64::from(self.dy);
        let top = -(self.from as f64) * self.slot;
        let bottom = count.saturating_sub(1).saturating_sub(self.from) as f64 * self.slot;
        let give = |past: f64| (past * 0.15).min(10.0);
        if dy < top {
            top - give(top - dy)
        } else if dy > bottom {
            bottom + give(dy - bottom)
        } else {
            dy
        }
    }

    /// How far the row at `index` moves to make room (or follows the pointer, if it's this one).
    fn offset(&self, name: &str, index: usize, count: usize) -> f64 {
        if !self.moving {
            return 0.0;
        }
        if name == self.name {
            return self.follow(count);
        }
        let to = self.target(count);
        if self.from < to && index > self.from && index <= to {
            -self.slot
        } else if self.from > to && index >= to && index < self.from {
            self.slot
        } else {
            0.0
        }
    }
}

/// The profiles in the sidebar. `showing` is true while the active profile's page
/// is on screen; `open` shows it.
#[component]
pub fn ProfileList(
    #[prop(into)] showing: Signal<bool>,
    open: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let state = AppState::get();

    // Opens the profile's page, making it the active profile first.
    let select = move |name: String| {
        open();
        if state.busy.get_untracked() || state.active_profile() == name {
            return;
        }
        spawn_local(async move {
            state.switch_profile(&name).await;
        });
    };
    // ▶ on a row: plays that profile, making it the active one first.
    let play = move |name: String| {
        if state.busy.get_untracked() {
            return;
        }
        spawn_local(async move {
            if state.active_profile() == name || state.switch_profile(&name).await {
                state.play(false, false);
            }
        });
    };

    // Moves a profile from one position to another and saves the new order.
    let reorder = move |from: usize, to: usize| {
        let count = state.profiles.with_untracked(|v| v.profiles.len());
        if from == to || from >= count || to >= count {
            return;
        }
        state.profiles.update(|v| {
            let moved = v.profiles.remove(from);
            v.profiles.insert(to, moved);
        });
        let names: Vec<String> = state
            .profiles
            .with_untracked(|v| v.profiles.iter().map(|p| p.name.clone()).collect());
        spawn_local(async move {
            match ipc::reorder_profiles(&names).await {
                Ok(view) => state.profiles.set(view),
                Err(e) => {
                    state.notify(e, true);
                    state.reload().await;
                }
            }
        });
    };
    let position = move |name: &str| {
        state
            .profiles
            .with_untracked(|v| v.profiles.iter().position(|p| p.name == name))
    };
    let count = move || state.profiles.with_untracked(|v| v.profiles.len());
    let drag = RwSignal::new(None::<Drag>);

    view! {
        <div
            class="profile-list"
            role="list"
            aria-label="Profiles"
            class:sorting=move || drag.with(|d| d.as_ref().is_some_and(|d| d.moving))
        >
            <For
                each=move || state.profiles.get().profiles
                key=|p| (p.name.clone(), p.mod_count)
                children=move |p| {
                    let name = StoredValue::new(p.name.clone());
                    let is_active = Memo::new(move |_| {
                        state.profiles.with(|v| name.with_value(|n| v.active == *n))
                    });
                    let is_dragged = Memo::new(move |_| {
                        drag.with(|d| d.as_ref().is_some_and(|d| d.moving && name.with_value(|n| d.name == *n)))
                    });
                    let transform = move || {
                        drag.with(|d| {
                            let Some(d) = d else { return String::new() };
                            let index = name.with_value(|n| position(n)).unwrap_or(0);
                            let offset = name.with_value(|n| d.offset(n, index, count()));
                            if offset == 0.0 { String::new() } else { format!("translateY({offset}px)") }
                        })
                    };

                    let press = move |ev: PointerEvent| {
                        if ev.button() != 0 {
                            return;
                        }
                        // The ▶ button stays a plain button.
                        let on_button = ev
                            .target()
                            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                            .is_some_and(|t| t.closest("button").ok().flatten().is_some());
                        let row = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                        let (Some(row), false) = (row, on_button) else { return };
                        let Some(from) = name.with_value(|n| position(n)) else { return };
                        let _ = row.set_pointer_capture(ev.pointer_id());
                        drag.set(Some(Drag {
                            name: name.get_value(),
                            from,
                            start_y: ev.client_y(),
                            dy: 0,
                            slot: row.get_bounding_client_rect().height() + ROW_GAP,
                            moving: false,
                        }));
                    };
                    let pointer_move = move |ev: PointerEvent| {
                        let ours = drag.with_untracked(|d| d.as_ref().is_some_and(|d| name.with_value(|n| d.name == *n)));
                        if ours {
                            drag.update(|d| {
                                if let Some(d) = d {
                                    d.dy = ev.client_y() - d.start_y;
                                    d.moving |= d.dy.abs() > DRAG_THRESHOLD;
                                }
                            });
                        }
                    };
                    let release = move |_: PointerEvent| {
                        let Some(d) = drag.get_untracked() else { return };
                        if name.with_value(|n| d.name != *n) {
                            return;
                        }
                        drag.set(None);
                        if d.moving {
                            reorder(d.from, d.target(count()));
                        } else {
                            select(d.name);
                        }
                    };
                    let keys = move |ev: KeyboardEvent| {
                        let Some(index) = name.with_value(|n| position(n)) else { return };
                        let to = match ev.key().as_str() {
                            "Enter" | " " => {
                                ev.prevent_default();
                                select(name.get_value());
                                return;
                            }
                            "ArrowUp" if ev.alt_key() && index > 0 => index - 1,
                            "ArrowDown" if ev.alt_key() && index + 1 < count() => index + 1,
                            _ => return,
                        };
                        ev.prevent_default();
                        reorder(index, to);
                        // Moving the row in the page drops its focus; give it back.
                        request_animation_frame(move || focus_profile(&name.get_value()));
                    };
                    let play_label = format!("Play with “{}”", p.name);

                    view! {
                        <div
                            class="profile-row"
                            role="listitem"
                            class:active=move || is_active.get()
                            class:current=move || is_active.get() && showing.get()
                            class:dragging=move || is_dragged.get()
                            style:transform=transform
                            data-profile=p.name.clone()
                            on:pointerdown=press
                            on:pointermove=pointer_move
                            on:pointerup=release
                            on:pointercancel=move |_| drag.set(None)
                        >
                            <div
                                class="profile-item"
                                role="button"
                                tabindex="0"
                                aria-current=move || (is_active.get() && showing.get()).then_some("page")
                                title="Click to open this profile. Drag to reorder (or Alt+↑/↓)."
                                on:keydown=keys
                            >
                                <span class="profile-dot" style:background=dot_color(&p.name)></span>
                                <span class="profile-name">{p.name.clone()}</span>
                                <span class="profile-count" title=plural(p.mod_count, "mod")>{p.mod_count}</span>
                            </div>
                            <button
                                class="profile-play"
                                title=play_label.clone()
                                aria-label=play_label
                                disabled=move || state.busy.get()
                                on:click=move |_| play(name.get_value())
                                inner_html=PLAY_ICON
                            ></button>
                        </div>
                    }
                }
            />
        </div>
    }
}

fn focus_profile(name: &str) {
    // Profile names can't contain quotes or backslashes, so this selector is safe.
    let selector = format!(r#".profile-row[data-profile="{name}"] .profile-item"#);
    if let Some(item) = document()
        .query_selector(&selector)
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = item.focus();
    }
}

/// New profile, Import a share code, and a share code just made.
#[component]
pub fn ProfileDialogs(page: RwSignal<Page>) -> impl IntoView {
    let state = AppState::get();
    let new_name = RwSignal::new(String::new());
    let code_input = RwSignal::new(String::new());
    let field = NodeRef::<leptos::html::Input>::new();
    let code_field = NodeRef::<leptos::html::Textarea>::new();

    let close = move || state.profile_dialog.set(None);
    let show_profile = move || {
        page.set(Page::Library);
        state.close_mod_pages();
    };
    // Each dialog starts with the focus in its field.
    Effect::new(move |_| {
        let kind = state.profile_dialog.with(|d| match d {
            Some(ProfileDialog::New) => 1,
            Some(ProfileDialog::Import) => 2,
            _ => 0,
        });
        request_animation_frame(move || {
            let _ = match kind {
                1 => field.get_untracked().map(|input| input.focus()),
                2 => code_field.get_untracked().map(|input| input.focus()),
                _ => None,
            };
        });
    });

    let create = move |ev: SubmitEvent| {
        ev.prevent_default();
        let name = new_name.get_untracked();
        spawn_local(async move {
            match ipc::create_profile(&name).await {
                Ok(view) => {
                    new_name.set(String::new());
                    close();
                    show_profile();
                    state.profiles.set(view);
                    state.updates.set(Vec::new());
                    state.reload().await;
                    state.notify(format!("Created “{}”.", name.trim()), false);
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let import = move |ev: SubmitEvent| {
        ev.prevent_default();
        let code = code_input.get_untracked();
        close();
        show_profile();
        state.run(move || async move {
            let view = ipc::import_profile(&code).await?;
            code_input.set(String::new());
            Ok(format!("Imported the shared mods as “{}”.", view.active))
        });
    };
    let copy = move |code: String| {
        spawn_local(async move {
            match ipc::copy_text(&code).await {
                Ok(()) => state.notify("Share code copied.", false),
                Err(e) => state.notify(e, true),
            }
        })
    };

    move || {
        state.profile_dialog.get().map(|dialog| {
            let body = match dialog {
                ProfileDialog::New => view! {
                    <form class="dialog card" role="dialog" aria-modal="true" aria-labelledby="profile-dialog-title" on:submit=create>
                        <div class="dialog-body">
                            <h2 id="profile-dialog-title">"New profile"</h2>
                            <p>"A separate set of mods. It starts empty, with just the mod loader."</p>
                            <label class="field">
                                <span class="field-label">"Name"</span>
                                <input
                                    class="input"
                                    node_ref=field
                                    placeholder="e.g. Speedrun"
                                    maxlength="40"
                                    prop:value=move || new_name.get()
                                    on:input=move |ev| new_name.set(event_target_value(&ev))
                                />
                            </label>
                        </div>
                        <div class="dialog-actions">
                            <button type="button" class="button" on:click=move |_| close()>"Cancel"</button>
                            <button
                                type="submit"
                                class="button primary"
                                disabled=move || new_name.with(|n| n.trim().is_empty())
                            >
                                "Create"
                            </button>
                        </div>
                    </form>
                }
                .into_any(),
                ProfileDialog::Import => view! {
                    <form class="dialog card" role="dialog" aria-modal="true" aria-labelledby="profile-dialog-title" on:submit=import>
                        <div class="dialog-body">
                            <h2 id="profile-dialog-title">"Import a share code"</h2>
                            <p>"Paste a code someone shared. You get a new profile with the same mods, at the same versions."</p>
                            <label class="field">
                                <span class="field-label">"Share code"</span>
                                <textarea
                                    class="input code"
                                    node_ref=code_field
                                    rows="4"
                                    placeholder="MODLIST1:…"
                                    prop:value=move || code_input.get()
                                    on:input=move |ev| code_input.set(event_target_value(&ev))
                                ></textarea>
                            </label>
                        </div>
                        <div class="dialog-actions">
                            <button type="button" class="button" on:click=move |_| close()>"Cancel"</button>
                            <button
                                type="submit"
                                class="button primary"
                                disabled=move || state.busy.get() || code_input.with(|c| c.trim().is_empty())
                            >
                                "Import"
                            </button>
                        </div>
                    </form>
                }
                .into_any(),
                ProfileDialog::Share { name, code, copied } => {
                    let again = code.clone();
                    view! {
                        <div class="dialog card" role="dialog" aria-modal="true" aria-labelledby="profile-dialog-title">
                            <div class="dialog-body">
                                <h2 id="profile-dialog-title">{format!("Share “{name}”")}</h2>
                                <p>
                                    {if copied { "The code is on your clipboard. " } else { "" }}
                                    "Anyone with this launcher can import it to get the same mods, at the same versions."
                                </p>
                                <textarea class="input code" readonly rows="4" aria-label="Share code" prop:value=code></textarea>
                            </div>
                            <div class="dialog-actions">
                                <button type="button" class="button" on:click=move |_| copy(again.clone())>
                                    {if copied { "Copy again" } else { "Copy" }}
                                </button>
                                <button type="button" class="button primary" on:click=move |_| close()>"Done"</button>
                            </div>
                        </div>
                    }
                    .into_any()
                }
            };
            view! {
                <div
                    class="dialog-backdrop"
                    on:click=move |ev| {
                        // Only a click on the backdrop itself, not one inside the dialog.
                        if ev.target() == ev.current_target() {
                            close();
                        }
                    }
                    on:keydown=move |ev| {
                        if ev.key() == "Escape" {
                            close();
                        }
                    }
                >
                    {body}
                </div>
            }
        })
    }
}
