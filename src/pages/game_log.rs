//! The game's live log (BepInEx's LogOutput.log) for a profile.

use std::time::Duration;

use leptos::{html, prelude::*, task::spawn_local};

use crate::ipc;

/// Keep at most this many lines on screen.
const MAX_LINES: usize = 4000;

#[derive(Clone, PartialEq)]
struct Line {
    n: u64,
    text: String,
    /// CSS class: "error", "warning", "debug", "message" or "".
    level: &'static str,
}

fn level(text: &str) -> &'static str {
    let tag = text.trim_start();
    if tag.starts_with("[Error") || tag.starts_with("[Fatal") {
        "error"
    } else if tag.starts_with("[Warning") {
        "warning"
    } else if tag.starts_with("[Debug") {
        "debug"
    } else if tag.starts_with("[Message") {
        "message"
    } else {
        ""
    }
}

/// `profile: None` follows the active profile. Polls only while `active` is true.
#[component]
pub fn LogView(profile: Option<String>, #[prop(into)] active: Signal<bool>) -> impl IntoView {
    let lines = RwSignal::new(Vec::<Line>::new());
    let exists = RwSignal::new(true);
    let filter = RwSignal::new(String::new());
    let problems_only = RwSignal::new(false);
    let offset = StoredValue::new(0u64);
    let counter = StoredValue::new(0u64);
    // The end of the last read when it stopped mid-line.
    let partial = StoredValue::new(String::new());
    let reading = StoredValue::new(false);
    let scroller = NodeRef::<html::Div>::new();
    let profile = StoredValue::new(profile);

    let poll = move || {
        if !active.get_untracked() || reading.get_value() {
            return;
        }
        reading.set_value(true);
        spawn_local(async move {
            let at = offset.get_value();
            let chunk = profile.with_value(|p| p.clone());
            let result = ipc::read_log(chunk.as_deref(), at).await;
            reading.set_value(false);
            let Ok(chunk) = result else { return };
            exists.set(chunk.exists);
            if chunk.reset {
                lines.set(Vec::new());
                partial.set_value(String::new());
            }
            offset.set_value(chunk.offset);
            if chunk.text.is_empty() {
                return;
            }
            let mut text = partial.get_value();
            text.push_str(&chunk.text);
            let complete = text.ends_with('\n');
            let mut parts: Vec<&str> = text.lines().collect();
            let tail = if complete { None } else { parts.pop() };
            partial.set_value(tail.unwrap_or_default().to_owned());

            // Follow the newest line, unless the user scrolled up to read.
            let at_bottom = scroller
                .get_untracked()
                .is_none_or(|el| el.scroll_height() - el.scroll_top() - el.client_height() < 40);
            lines.update(|all| {
                for part in parts {
                    counter.update_value(|n| *n += 1);
                    all.push(Line {
                        n: counter.get_value(),
                        text: part.to_owned(),
                        level: level(part),
                    });
                }
                if all.len() > MAX_LINES {
                    all.drain(..all.len() - MAX_LINES);
                }
            });
            if at_bottom {
                request_animation_frame(move || {
                    if let Some(el) = scroller.get_untracked() {
                        el.set_scroll_top(el.scroll_height());
                    }
                });
            }
        });
    };
    poll();
    if let Ok(handle) = set_interval_with_handle(poll, Duration::from_millis(1000)) {
        on_cleanup(move || handle.clear());
    }
    // Catch up right away when the view becomes visible again.
    Effect::new(move |_| {
        if active.get() {
            poll();
        }
    });

    let shown = move || {
        let needle = filter.get().to_lowercase();
        let only = problems_only.get();
        lines
            .get()
            .into_iter()
            .filter(|l| !only || matches!(l.level, "error" | "warning"))
            .filter(|l| needle.is_empty() || l.text.to_lowercase().contains(&needle))
            .collect::<Vec<_>>()
    };

    view! {
        <div class="log-view">
            <div class="log-toolbar">
                <input
                    class="input small"
                    type="search"
                    placeholder="Filter the log"
                    prop:value=move || filter.get()
                    on:input=move |ev| filter.set(event_target_value(&ev))
                />
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || problems_only.get()
                        on:change=move |ev| problems_only.set(event_target_checked(&ev))
                    />
                    "Errors and warnings only"
                </label>
                <button class="button small ghost" on:click=move |_| lines.set(Vec::new())>
                    "Clear"
                </button>
            </div>
            <div class="log-lines" node_ref=scroller>
                <Show
                    when=move || exists.get() || !lines.with(Vec::is_empty)
                    fallback=|| {
                        view! {
                            <p class="log-empty">
                                "No log yet. It appears here while the game runs with this profile."
                            </p>
                        }
                    }
                >
                    <For
                        each=shown
                        key=|l| l.n
                        children=|l| view! { <div class=format!("log-line {}", l.level)>{l.text}</div> }
                    />
                </Show>
            </div>
        </div>
    }
}
