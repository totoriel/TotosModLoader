//! Profiles: separate mod setups. Click one to use it, drag to reorder, and
//! create, delete or share them as codes.

use leptos::{
    ev::{KeyboardEvent, PointerEvent, SubmitEvent},
    prelude::*,
    task::spawn_local,
};
use wasm_bindgen::JsCast;

use crate::{
    components::{PageHeader, plural},
    ipc,
    state::AppState,
};

/// Space between profile cards, in pixels (matches `.profile-list` in styles.css).
const CARD_GAP: f64 = 10.0;
/// How far the pointer must move before a press counts as a drag instead of a click.
const DRAG_THRESHOLD: i32 = 4;
const GRIP_ICON: &str = r#"<svg viewBox="0 0 24 24"><circle cx="9" cy="6" r="1.6"/><circle cx="15" cy="6" r="1.6"/><circle cx="9" cy="12" r="1.6"/><circle cx="15" cy="12" r="1.6"/><circle cx="9" cy="18" r="1.6"/><circle cx="15" cy="18" r="1.6"/></svg>"#;

/// A profile card being pressed or dragged.
#[derive(Clone, PartialEq)]
struct Drag {
    name: String,
    from: usize,
    start_y: i32,
    /// How far the pointer has moved since the press.
    dy: i32,
    /// One card's height plus the gap: how far a card moves to swap places.
    slot: f64,
    /// False until the pointer moves past `DRAG_THRESHOLD` (until then it's a click).
    moving: bool,
}

impl Drag {
    /// The position the card would land in if dropped now.
    fn target(&self, count: usize) -> usize {
        let steps = (f64::from(self.dy) / self.slot).round() as i64;
        (self.from as i64 + steps).clamp(0, count.saturating_sub(1) as i64) as usize
    }

    /// Where the dragged card is drawn: it follows the pointer, but stays within the
    /// list. Past either end it only gives a little, to show the end was reached.
    fn follow(&self, count: usize) -> f64 {
        let dy = f64::from(self.dy);
        let top = -(self.from as f64) * self.slot;
        let bottom = count.saturating_sub(1).saturating_sub(self.from) as f64 * self.slot;
        let give = |past: f64| (past * 0.15).min(14.0);
        if dy < top {
            top - give(top - dy)
        } else if dy > bottom {
            bottom + give(dy - bottom)
        } else {
            dy
        }
    }

    /// How far the card at `index` moves to make room (or follows the pointer, if it's this one).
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

#[component]
pub fn ProfilesPage() -> impl IntoView {
    let state = AppState::get();
    let new_name = RwSignal::new(String::new());
    let code_input = RwSignal::new(String::new());
    // The share code last made: (profile name, code).
    let shared = RwSignal::new(None::<(String, String)>);
    // The profile whose Delete button was clicked once and now asks for confirmation.
    let confirm_delete = RwSignal::new(None::<String>);

    let after_change = move |result: Result<ipc::ProfilesView, String>, message: String| {
        spawn_local(async move {
            match result {
                Ok(view) => {
                    state.profiles.set(view);
                    state.reload().await;
                    state.notify(message, false);
                }
                Err(e) => state.notify(e, true),
            }
        })
    };

    let create = move |ev: SubmitEvent| {
        ev.prevent_default();
        let name = new_name.get_untracked();
        spawn_local(async move {
            let result = ipc::create_profile(&name).await;
            if result.is_ok() {
                new_name.set(String::new());
            }
            after_change(
                result,
                format!("Created “{}” and switched to it.", name.trim()),
            );
        });
    };
    // Clicking a card makes it the active profile.
    let select = move |name: String| {
        if state.busy.get_untracked() || state.active_profile() == name {
            return;
        }
        spawn_local(async move {
            let result = ipc::switch_profile(&name).await;
            after_change(result, format!("Switched to “{name}”."));
        })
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
    let delete = move |name: String| {
        if confirm_delete.get_untracked().as_deref() != Some(name.as_str()) {
            confirm_delete.set(Some(name));
            return;
        }
        confirm_delete.set(None);
        spawn_local(async move {
            let result = ipc::delete_profile(&name).await;
            if shared.with_untracked(|s| s.as_ref().is_some_and(|(n, _)| *n == name)) {
                shared.set(None);
            }
            after_change(result, format!("Deleted “{name}”."));
        });
    };
    let share = move |name: String| {
        spawn_local(async move {
            match ipc::share_profile(&name).await {
                Ok(code) => {
                    let copied = ipc::copy_text(&code).await.is_ok();
                    shared.set(Some((name, code)));
                    state.notify(
                        if copied {
                            "Share code copied."
                        } else {
                            "Share code ready: copy it below."
                        },
                        false,
                    );
                }
                Err(e) => state.notify(e, true),
            }
        })
    };
    let import = move |ev: SubmitEvent| {
        ev.prevent_default();
        let code = code_input.get_untracked();
        state.run(move || async move {
            let view = ipc::import_profile(&code).await?;
            code_input.set(String::new());
            Ok(format!("Imported the shared mods as “{}”.", view.active))
        });
    };

    view! {
        <PageHeader
            title="Profiles"
            subtitle="Separate mod setups. Share yours with a code, or paste someone else's."
        />
        <p class="result-count">"Click a profile to use it. Drag profiles to reorder them."</p>
        <div class="profile-list" class:sorting=move || drag.with(|d| d.as_ref().is_some_and(|d| d.moving))>
            <For
                each=move || state.profiles.get().profiles
                key=|p| (p.name.clone(), p.mod_count)
                children=move |p| {
                    let name = StoredValue::new(p.name.clone());
                    let is_active = Memo::new(move |_| {
                        state.profiles.with(|v| name.with_value(|n| v.active == *n))
                    });
                    let asks_confirm = Memo::new(move |_| {
                        confirm_delete.with(|c| name.with_value(|n| c.as_deref() == Some(n.as_str())))
                    });
                    let is_dragged = Memo::new(move |_| {
                        drag.with(|d| d.as_ref().is_some_and(|d| d.moving && name.with_value(|n| d.name == *n)))
                    });
                    let transform = move || {
                        drag.with(|d| {
                            let Some(d) = d else { return String::new() };
                            let index = name.with_value(|n| position(n)).unwrap_or(0);
                            let offset = name.with_value(|n| d.offset(n, index, count()));
                            match (offset, d.moving && name.with_value(|n| d.name == *n)) {
                                (_, true) => format!("translateY({offset}px) scale(1.015)"),
                                (0.0, false) => String::new(),
                                _ => format!("translateY({offset}px)"),
                            }
                        })
                    };

                    let press = move |ev: PointerEvent| {
                        if ev.button() != 0 {
                            return;
                        }
                        // Buttons inside the card (Share, Delete) stay plain buttons.
                        let on_button = ev
                            .target()
                            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                            .is_some_and(|t| t.closest("button").ok().flatten().is_some());
                        let card = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                        let (Some(card), false) = (card, on_button) else { return };
                        let Some(from) = name.with_value(|n| position(n)) else { return };
                        let _ = card.set_pointer_capture(ev.pointer_id());
                        drag.set(Some(Drag {
                            name: name.get_value(),
                            from,
                            start_y: ev.client_y(),
                            dy: 0,
                            slot: card.get_bounding_client_rect().height() + CARD_GAP,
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
                        // Keys pressed on the buttons inside the card are theirs.
                        if ev.target() != ev.current_target() {
                            return;
                        }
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
                        // Moving the card in the page drops its focus; give it back.
                        request_animation_frame(move || focus_profile_card(&name.get_value()));
                    };

                    view! {
                        <article
                            class="card profile-card"
                            class:active=move || is_active.get()
                            class:dragging=move || is_dragged.get()
                            style:transform=transform
                            data-profile=p.name.clone()
                            tabindex="0"
                            title="Click to use this profile. Drag to reorder (or Alt+↑/↓)."
                            on:pointerdown=press
                            on:pointermove=pointer_move
                            on:pointerup=release
                            on:pointercancel=move |_| drag.set(None)
                            on:keydown=keys
                        >
                            <span class="grip" aria-hidden="true" inner_html=GRIP_ICON></span>
                            <div class="profile-main">
                                <h3>{p.name.clone()}</h3>
                                <span class="setting-help">{plural(p.mod_count, "mod")}</span>
                                <Show when=move || is_active.get()>
                                    <span class="badge ok">"Active"</span>
                                </Show>
                            </div>
                            <div class="setting-actions">
                                <button class="button small" on:click=move |_| share(name.get_value())>
                                    "Share"
                                </button>
                                <button
                                    class="button small danger"
                                    disabled=move || state.busy.get()
                                    on:click=move |_| delete(name.get_value())
                                >
                                    {move || if asks_confirm.get() { "Click again to delete" } else { "Delete" }}
                                </button>
                            </div>
                        </article>
                    }
                }
            />
        </div>
        {move || {
            shared
                .get()
                .map(|(name, code)| {
                    view! {
                        <section class="card share-panel">
                            <div class="setting-label">"Share code for “" {name} "”"</div>
                            <textarea class="input code" readonly rows="3" prop:value=code></textarea>
                            <p class="setting-help">
                                "Anyone with this launcher can paste it under Import to get the same mods, at the same versions."
                            </p>
                        </section>
                    }
                })
        }}
        <div class="form-grid">
            <form class="card form-card" on:submit=create>
                <h2>"New profile"</h2>
                <p class="setting-help">"Starts empty, with just the mod loader."</p>
                <input
                    class="input"
                    placeholder="Name, e.g. Speedrun"
                    maxlength="40"
                    prop:value=move || new_name.get()
                    on:input=move |ev| new_name.set(event_target_value(&ev))
                />
                <button
                    class="button primary"
                    type="submit"
                    disabled=move || new_name.with(|n| n.trim().is_empty())
                >
                    "Create"
                </button>
            </form>
            <form class="card form-card" on:submit=import>
                <h2>"Import a share code"</h2>
                <p class="setting-help">"Creates a new profile with the same mods."</p>
                <textarea
                    class="input code"
                    rows="2"
                    placeholder="MODLIST1:…"
                    prop:value=move || code_input.get()
                    on:input=move |ev| code_input.set(event_target_value(&ev))
                ></textarea>
                <button
                    class="button"
                    type="submit"
                    disabled=move || state.busy.get() || code_input.with(|c| c.trim().is_empty())
                >
                    "Import"
                </button>
            </form>
        </div>
    }
}

fn focus_profile_card(name: &str) {
    // Profile names can't contain quotes or backslashes, so this selector is safe.
    let selector = format!(r#".profile-card[data-profile="{name}"]"#);
    if let Some(card) = document()
        .query_selector(&selector)
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = card.focus();
    }
}
