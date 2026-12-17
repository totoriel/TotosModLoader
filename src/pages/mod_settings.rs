//! Mod settings for a profile: a form for each mod's BepInEx `.cfg` file, and
//! the code editor for any other config file (or for a `.cfg` as plain text).

use std::collections::HashMap;

use leptos::{prelude::*, task::spawn_local};

use crate::{
    editor::{CodeEditorView, Editor},
    ipc::{self, ConfigChange, ConfigEntry, ConfigFile, ConfigSummary},
    state::AppState,
};

#[component]
pub fn ModSettings(profile: String) -> impl IntoView {
    let state = AppState::get();
    let profile = StoredValue::new(profile);
    let files = RwSignal::new(None::<Result<Vec<ConfigSummary>, String>>);
    let selected = RwSignal::new(None::<ConfigSummary>);
    let as_text = RwSignal::new(false);

    spawn_local(async move {
        let result = ipc::config_files(Some(&profile.get_value())).await;
        if let Ok(list) = &result {
            selected.set(list.first().cloned());
        }
        files.set(Some(result));
    });

    // One code editor for text mode; Ctrl+S saves the file on screen.
    let text_dirty = RwSignal::new(false);
    let editor_slot = StoredValue::new_local(None::<Editor>);
    let save_text = move || {
        let (Some(editor), Some(file)) = (editor_slot.get_value(), selected.get_untracked()) else {
            return;
        };
        let Some(text) = editor.text(&file.file) else {
            return;
        };
        spawn_local(async move {
            match ipc::write_config_text(Some(&profile.get_value()), &file.file, &text).await {
                Ok(()) => {
                    text_dirty.set(false);
                    state.notify(
                        format!(
                            "Saved {}. It takes effect the next time the game starts.",
                            file.file
                        ),
                        false,
                    );
                }
                Err(e) => state.notify(e, true),
            }
        });
    };
    let editor = Editor::new(move |_| text_dirty.set(true), move |_| save_text());
    editor_slot.set_value(Some(editor));

    // Show the file in the editor whenever text mode is on (or the file isn't a .cfg).
    Effect::new(move |_| {
        let Some(file) = selected.get() else { return };
        if file.is_cfg && !as_text.get() {
            return;
        }
        text_dirty.set(false);
        spawn_local(async move {
            match ipc::read_config_text(Some(&profile.get_value()), &file.file).await {
                Ok(content) => editor.open(&file.file, &content.text, &content.language),
                Err(e) => state.notify(e, true),
            }
        });
    });

    view! {
        {move || match files.get() {
            None => view! { <p class="result-count">"Loading settings…"</p> }.into_any(),
            Some(Err(e)) => view! { <section class="card empty-state"><p>{e}</p></section> }.into_any(),
            Some(Ok(list)) if list.is_empty() => {
                view! {
                    <section class="card empty-state">
                        <h2>"No settings yet"</h2>
                        <p>"Mods create their settings files the first time the game runs with them. Play once, then come back."</p>
                    </section>
                }
                    .into_any()
            }
            Some(Ok(list)) => {
                view! {
                    <div class="settings-layout">
                        <nav class="card settings-files">
                            {list
                                .into_iter()
                                .map(|file| {
                                    let for_click = file.clone();
                                    let name = file.file.clone();
                                    view! {
                                        <button
                                            class="settings-file"
                                            class:active=move || selected.with(|s| s.as_ref().is_some_and(|s| s.file == name))
                                            on:click=move |_| {
                                                as_text.set(false);
                                                selected.set(Some(for_click.clone()));
                                            }
                                        >
                                            <span class="settings-file-title">{file.title}</span>
                                            <span class="settings-file-name">{file.file}</span>
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </nav>
                        <div class="settings-main">
                            {move || {
                                selected
                                    .get()
                                    .map(|file| {
                                        if file.is_cfg && !as_text.get() {
                                            view! { <ConfigForm profile=profile.get_value() file=file.file as_text=as_text/> }.into_any()
                                        } else {
                                            view! {
                                                <div class="settings-header">
                                                    <div>
                                                        <h2>{file.title.clone()}</h2>
                                                        <span class="settings-file-name">{file.file.clone()}</span>
                                                    </div>
                                                    <div class="setting-actions">
                                                        {file.is_cfg.then(|| view! {
                                                            <button class="button small" on:click=move |_| as_text.set(false)>"Back to the form"</button>
                                                        })}
                                                        <button class="button small primary" disabled=move || !text_dirty.get() on:click=move |_| save_text()>
                                                            "Save"
                                                        </button>
                                                    </div>
                                                </div>
                                                <div class="card text-editor-card">
                                                    <CodeEditorView editor=editor/>
                                                </div>
                                            }
                                                .into_any()
                                        }
                                    })
                            }}
                        </div>
                    </div>
                }
                    .into_any()
            }
        }}
    }
}

/// The form for one BepInEx `.cfg` file.
#[component]
fn ConfigForm(profile: String, file: String, as_text: RwSignal<bool>) -> impl IntoView {
    let state = AppState::get();
    let target = StoredValue::new((profile, file));
    let config = RwSignal::new(None::<Result<ConfigFile, String>>);
    // Unsaved values, by (section, key).
    let edits = RwSignal::new(HashMap::<(String, String), String>::new());

    spawn_local(async move {
        let (profile, file) = target.get_value();
        config.set(Some(ipc::read_config(Some(&profile), &file).await));
    });

    let save = move |_| {
        let changes: Vec<ConfigChange> = edits
            .get_untracked()
            .into_iter()
            .map(|((section, key), value)| ConfigChange {
                section,
                key,
                value,
            })
            .collect();
        spawn_local(async move {
            let (profile, file) = target.get_value();
            match ipc::save_config(Some(&profile), &file, &changes).await {
                Ok(saved) => {
                    config.set(Some(Ok(saved)));
                    edits.set(HashMap::new());
                    state.notify(
                        "Saved. Changes take effect the next time the game starts.",
                        false,
                    );
                }
                Err(e) => state.notify(e, true),
            }
        });
    };

    move || match config.get() {
        None => view! { <p class="result-count">"Loading…"</p> }.into_any(),
        Some(Err(e)) => view! { <section class="card empty-state"><p>{e}</p></section> }.into_any(),
        Some(Ok(config)) => {
            let ConfigFile {
                file,
                title,
                sections,
            } = config;
            view! {
                <div class="settings-header">
                    <div>
                        <h2>{title}</h2>
                        <span class="settings-file-name">{file}</span>
                    </div>
                    <div class="setting-actions">
                        <button class="button small ghost" on:click=move |_| as_text.set(true)>"Edit as text"</button>
                        <button
                            class="button small"
                            disabled=move || edits.with(HashMap::is_empty)
                            on:click=move |_| edits.set(HashMap::new())
                        >
                            "Discard"
                        </button>
                        <button class="button small primary" disabled=move || edits.with(HashMap::is_empty) on:click=save>
                            {move || match edits.with(HashMap::len) {
                                0 => "Save".to_owned(),
                                1 => "Save 1 change".to_owned(),
                                n => format!("Save {n} changes"),
                            }}
                        </button>
                    </div>
                </div>
                {sections
                    .into_iter()
                    .map(|section| {
                        let name = section.name.clone();
                        view! {
                            <section class="card settings-section">
                                <h3>{section.name}</h3>
                                {section
                                    .entries
                                    .into_iter()
                                    .map(|entry| view! { <Setting section=name.clone() entry=entry edits=edits/> })
                                    .collect_view()}
                            </section>
                        }
                    })
                    .collect_view()}
            }
                .into_any()
        }
    }
}

/// One setting: its name, description and the right control for its type.
#[component]
fn Setting(
    section: String,
    entry: ConfigEntry,
    edits: RwSignal<HashMap<(String, String), String>>,
) -> impl IntoView {
    let id = StoredValue::new((section, entry.key.clone()));
    let saved = entry.value.clone();
    let value = {
        let saved = saved.clone();
        move || {
            edits.with(|e| {
                id.with_value(|id| e.get(id).cloned())
                    .unwrap_or_else(|| saved.clone())
            })
        }
    };
    let set = move |new: String| {
        edits.update(|e| {
            let key = id.get_value();
            if new == saved {
                e.remove(&key);
            } else {
                e.insert(key, new);
            }
        });
    };
    let changed = move || edits.with(|e| id.with_value(|id| e.contains_key(id)));
    let default = entry.default.clone();
    let is_default = {
        let value = value.clone();
        let default = default.clone();
        move || {
            default
                .as_deref()
                .is_none_or(|d| d.eq_ignore_ascii_case(&value()))
        }
    };

    let control = match entry.kind.as_str() {
        "bool" => {
            let value = value.clone();
            let set = set.clone();
            view! {
                <label class="switch">
                    <input
                        type="checkbox"
                        prop:checked=move || value().eq_ignore_ascii_case("true")
                        on:change=move |ev| set(if event_target_checked(&ev) { "true" } else { "false" }.to_owned())
                    />
                    <span class="switch-track"></span>
                </label>
            }
                .into_any()
        }
        "choice" => {
            let value = value.clone();
            let set = set.clone();
            let choices = entry.choices.clone();
            view! {
                <select class="select small" on:change=move |ev| set(event_target_value(&ev))>
                    {choices
                        .into_iter()
                        .map(|choice| {
                            let value = value.clone();
                            let (this, attr) = (choice.clone(), choice.clone());
                            view! { <option value=attr prop:selected=move || value() == this>{choice}</option> }
                        })
                        .collect_view()}
                </select>
            }
                .into_any()
        }
        // Several choices at once ("Warn, Error"): one toggle chip per choice.
        "flags" => {
            let choices = StoredValue::new(entry.choices.clone());
            let chips = entry
                .choices
                .iter()
                .map(|choice| {
                    let (value, set) = (value.clone(), set.clone());
                    let (this, toggled) = (choice.clone(), choice.clone());
                    let on = {
                        let value = value.clone();
                        move || value().split(',').any(|v| v.trim() == this)
                    };
                    view! {
                        <button
                            class="flag"
                            class:on=on
                            on:click=move |_| {
                                let current = value();
                                let mut picked: Vec<&str> =
                                    current.split(',').map(str::trim).filter(|v| !v.is_empty()).collect();
                                match picked.iter().position(|v| *v == toggled) {
                                    Some(i) => {
                                        picked.remove(i);
                                    }
                                    None => picked.push(&toggled),
                                }
                                // Keep the mod's own order; nothing picked means "None" when that exists.
                                let ordered: Vec<String> = choices.with_value(|all| {
                                    all.iter().filter(|c| picked.contains(&c.as_str())).cloned().collect()
                                });
                                let has_none = choices.with_value(|all| all.iter().any(|c| c == "None"));
                                let next = match (ordered.is_empty(), has_none) {
                                    (true, true) => "None".to_owned(),
                                    _ => ordered.join(", "),
                                };
                                if !next.is_empty() {
                                    set(next);
                                }
                            }
                        >
                            {choice.clone()}
                        </button>
                    }
                })
                .collect_view();
            view! { <div class="flag-group">{chips}</div> }.into_any()
        }
        "int" | "float" => {
            let step = if entry.kind == "int" {
                "1".to_owned()
            } else {
                match (entry.min, entry.max) {
                    (Some(min), Some(max)) if max > min => format!("{}", (max - min) / 100.0),
                    _ => "any".to_owned(),
                }
            };
            let slider = match (entry.min, entry.max) {
                (Some(min), Some(max)) => {
                    let (value, set, step) = (value.clone(), set.clone(), step.clone());
                    Some(view! {
                        <input
                            class="slider"
                            type="range"
                            min=min.to_string()
                            max=max.to_string()
                            step=step
                            prop:value=value
                            on:input=move |ev| set(event_target_value(&ev))
                        />
                    })
                }
                _ => None,
            };
            let (value, set) = (value.clone(), set.clone());
            view! {
                <div class="number-control">
                    {slider}
                    <input
                        class="input small number"
                        type="number"
                        step=step
                        min=entry.min.map(|m| m.to_string())
                        max=entry.max.map(|m| m.to_string())
                        prop:value=value
                        on:change=move |ev| set(event_target_value(&ev))
                    />
                </div>
            }
            .into_any()
        }
        _ => {
            let (value, set) = (value.clone(), set.clone());
            view! {
                <input
                    class="input small text-setting"
                    prop:value=value
                    on:change=move |ev| set(event_target_value(&ev))
                />
            }
            .into_any()
        }
    };

    let reset = {
        let default = default.clone();
        move |_| {
            if let Some(d) = &default {
                set(d.clone());
            }
        }
    };
    view! {
        <div class="setting-row config-setting" class:changed=changed>
            <div class="setting-text">
                <div class="setting-label">{entry.key.clone()}</div>
                {(!entry.description.is_empty()).then(|| view! { <div class="setting-help">{entry.description.clone()}</div> })}
                {default.clone().map(|d| {
                    view! {
                        <div class="setting-default">
                            "Default: " {d}
                            <Show when=move || !is_default()>
                                <button class="text-button" on:click=reset.clone()>"Reset"</button>
                            </Show>
                        </div>
                    }
                })}
            </div>
            <div class="setting-control">{control}</div>
        </div>
    }
}
