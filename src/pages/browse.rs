//! Browse: searches Thunderstore's Silksong mods and modpacks, and installs them.

use leptos::{
    ev::{KeyboardEvent, MouseEvent},
    prelude::*,
    task::spawn_local,
};

use crate::{
    app::Page,
    components::{PageHeader, plural},
    format,
    ipc::{self, Kind, ModSummary, SortOrder},
    state::AppState,
};

const PAGE_SIZE: usize = 30;

#[derive(Clone, PartialEq)]
enum Status {
    Loading,
    Ready,
    Failed(String),
}

#[component]
pub fn BrowsePage() -> impl IntoView {
    let kind = RwSignal::new(Kind::Mods);
    let query = RwSignal::new(String::new());
    let sort = RwSignal::new(SortOrder::Downloads);
    let mods = RwSignal::new(Vec::<ModSummary>::new());
    let total = RwSignal::new(0usize);
    // What the list on screen holds, which lags behind `kind` until results arrive.
    let shown_kind = RwSignal::new(Kind::Mods);
    let status = RwSignal::new(Status::Loading);
    let loading_more = RwSignal::new(false);
    // Bumped by every new search, so replies to older searches are dropped.
    let generation = StoredValue::new(0u32);

    let set_status = move |next: Status| {
        // Re-setting the same status would redraw the whole list.
        if status.get_untracked() != next {
            status.set(next);
        }
    };

    // `append` loads the next page of the current search instead of starting a new one.
    let search = move |append: bool| {
        if !append {
            generation.update_value(|g| *g += 1);
        }
        let id = generation.get_value();
        let offset = if append {
            mods.with_untracked(Vec::len)
        } else {
            0
        };
        let text = query.get_untracked();
        let what = kind.get_untracked();
        let order = sort.get_untracked();
        loading_more.set(append);
        spawn_local(async move {
            let result = ipc::search_mods(&text, what, order, offset, PAGE_SIZE).await;
            loading_more.set(false);
            if generation.get_value() != id {
                return;
            }
            match result {
                Ok(page) => {
                    total.set(page.total);
                    shown_kind.set(what);
                    if append {
                        mods.update(|list| list.extend(page.items));
                    } else {
                        mods.set(page.items);
                    }
                    set_status(Status::Ready);
                }
                Err(err) => set_status(Status::Failed(err)),
            }
        });
    };

    // Search again whenever the tab, the text or the sort order changes (and once at the start).
    Effect::new(move |_| {
        kind.track();
        query.track();
        sort.track();
        search(false);
    });

    let tab = move |value: Kind, label: &'static str| {
        view! {
            <button
                class="segment"
                class:active=move || kind.get() == value
                on:click=move |_| kind.set(value)
            >
                {label}
            </button>
        }
    };

    view! {
        <PageHeader title="Browse" subtitle="Mods and modpacks for Hollow Knight: Silksong from Thunderstore."/>
        <div class="toolbar">
            <div class="segmented" role="tablist">
                {tab(Kind::Mods, "Mods")} {tab(Kind::Modpacks, "Modpacks")}
            </div>
            <label class="search">
                <span class="search-icon" inner_html=Page::Browse.icon()></span>
                <input
                    type="search"
                    placeholder=move || {
                        if kind.get() == Kind::Modpacks { "Search modpacks" } else { "Search mods" }
                    }
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                />
            </label>
            <select
                class="select"
                aria-label="Sort by"
                on:change=move |ev| sort.set(SortOrder::from_key(&event_target_value(&ev)))
            >
                {SortOrder::ALL
                    .into_iter()
                    .map(|s| {
                        view! {
                            <option value=s.key() selected=move || sort.get() == s>
                                {s.label()}
                            </option>
                        }
                    })
                    .collect_view()}
            </select>
        </div>
        {move || match status.get() {
            Status::Loading => view! { <ModListSkeleton/> }.into_any(),
            Status::Failed(err) => {
                view! {
                    <section class="card empty-state">
                        <h2>"Couldn't load mods"</h2>
                        <p>{err}</p>
                        <button class="button" on:click=move |_| search(false)>
                            "Try again"
                        </button>
                    </section>
                }
                    .into_any()
            }
            Status::Ready => {
                view! {
                    <p class="result-count">
                        {move || count_text(total.get(), &query.get(), shown_kind.get())}
                    </p>
                    <Show
                        when=move || { total.get() > 0 }
                        fallback=|| {
                            view! {
                                <section class="card empty-state">
                                    <h2>"Nothing matches your search"</h2>
                                    <p>"Try fewer or different words."</p>
                                </section>
                            }
                        }
                    >
                        <div class="mod-list">
                            <For
                                each=move || mods.get()
                                key=|m| m.full_name.clone()
                                children=move |m| view! { <ModCard m=m/> }
                            />
                        </div>
                        <Show when=move || { mods.with(Vec::len) < total.get() }>
                            <button
                                class="button load-more"
                                disabled=move || loading_more.get()
                                on:click=move |_| search(true)
                            >
                                {move || if loading_more.get() { "Loading…" } else { "Show more" }}
                            </button>
                        </Show>
                    </Show>
                }
                    .into_any()
            }
        }}
    }
}

#[component]
fn ModCard(m: ModSummary) -> impl IntoView {
    let state = AppState::get();
    let ModSummary {
        full_name,
        name,
        owner,
        description,
        icon_url,
        version,
        downloads,
        rating,
        updated,
        categories,
        is_modpack,
        contents,
        ..
    } = m;
    let installed = {
        let full_name = full_name.clone();
        Memo::new(move |_| state.is_installed(&full_name))
    };
    let show_contents = RwSignal::new(false);
    let content_count = contents.len();

    // The whole card opens the mod's page; the buttons inside it don't.
    let open = {
        let full_name = full_name.clone();
        move || state.open_mod(full_name.clone())
    };
    let open_on_enter = {
        let open = open.clone();
        move |ev: KeyboardEvent| {
            if ev.key() == "Enter" {
                open();
            }
        }
    };
    let title = name.clone();
    let install = move |ev: MouseEvent| {
        ev.stop_propagation();
        state.install(full_name.clone(), title.clone(), is_modpack, None);
    };

    view! {
        <article
            class="card mod-card clickable"
            tabindex="0"
            on:click=move |_| open()
            on:keydown=open_on_enter
        >
            <img class="mod-icon" src=icon_url alt="" loading="lazy"/>
            <div class="mod-body">
                <div class="mod-heading">
                    <h3>{name}</h3>
                    <span class="mod-owner">"by " {owner}</span>
                </div>
                <p class="mod-desc">{description}</p>
                <div class="mod-meta">
                    <span>{format::count(downloads)} " downloads"</span>
                    <span>{format::count(u64::from(rating))} " likes"</span>
                    <span>"Updated " {format::time_ago(&updated)}</span>
                    // Some packs ship their own files instead of listing other mods.
                    {(is_modpack && content_count > 0)
                        .then(|| {
                            view! {
                                <button
                                    class="text-button chip-button"
                                    aria-expanded=move || show_contents.get().to_string()
                                    on:click=move |ev: MouseEvent| {
                                        ev.stop_propagation();
                                        show_contents.update(|s| *s = !*s);
                                    }
                                >
                                    {plural(content_count, "mod")}
                                    {move || if show_contents.get() { " ▴" } else { " ▾" }}
                                </button>
                            }
                        })}
                    {categories
                        .into_iter()
                        .take(3)
                        .map(|c| view! { <span class="chip">{c}</span> })
                        .collect_view()}
                </div>
                <Show when=move || show_contents.get()>
                    <ul class="pack-contents">
                        {contents.iter().map(|c| view! { <li>{c.clone()}</li> }).collect_view()}
                    </ul>
                </Show>
            </div>
            <div class="mod-side">
                <span class="mod-version">"v" {version}</span>
                <div class="mod-actions">
                    {move || {
                        if !is_modpack && installed.get() {
                            view! { <span class="badge ok">"Installed"</span> }.into_any()
                        } else {
                            view! {
                                <button
                                    class="button small primary"
                                    disabled=move || state.busy.get()
                                    on:click=install.clone()
                                >
                                    {if is_modpack { "Install pack" } else { "Install" }}
                                </button>
                            }
                                .into_any()
                        }
                    }}
                </div>
            </div>
        </article>
    }
}

#[component]
fn ModListSkeleton() -> impl IntoView {
    view! {
        <div class="mod-list" aria-busy="true">
            {(0..6)
                .map(|_| {
                    view! {
                        <div class="card mod-card">
                            <div class="sk sk-icon"></div>
                            <div class="mod-body">
                                <div class="sk sk-line w40"></div>
                                <div class="sk sk-line w80"></div>
                                <div class="sk sk-line w60"></div>
                            </div>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

fn count_text(total: usize, query: &str, kind: Kind) -> String {
    let query = query.trim();
    let noun = if kind == Kind::Modpacks {
        "modpack"
    } else {
        "mod"
    };
    if query.is_empty() {
        plural(total, noun)
    } else {
        format!("{} for “{query}”", plural(total, "result"))
    }
}
