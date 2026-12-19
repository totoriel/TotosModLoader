//! A mod's or modpack's own page inside the app: its description, its versions,
//! and for modpacks the mods it includes. Other sites only open from "Links".

use leptos::{ev::KeyboardEvent, prelude::*, task::spawn_local};

use crate::{
    components::Icon,
    format,
    ipc::{self, DependencyInfo, ModDetails, VersionInfo},
    state::AppState,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// Modpacks only: the mods the pack installs.
    Contents,
    Description,
    Versions,
}

#[component]
pub fn ModPage(full_name: String) -> impl IntoView {
    let state = AppState::get();
    let details = RwSignal::new(None::<Result<ModDetails, String>>);
    let tab = RwSignal::new(Tab::Description);

    spawn_local(async move {
        let result = ipc::mod_details(&full_name).await;
        if result.as_ref().is_ok_and(|d| d.summary.is_modpack) {
            tab.set(Tab::Contents);
        }
        details.set(Some(result));
    });

    view! {
        <div class="page mod-page">
            <button class="back-button" on:click=move |_| state.back()>
                <span aria-hidden="true">"←"</span>
                " Back"
            </button>
            {move || match details.get() {
                None => view! { <PageSkeleton/> }.into_any(),
                Some(Err(err)) => {
                    view! {
                        <section class="card empty-state">
                            <h2>"Couldn't load this mod"</h2>
                            <p>{err}</p>
                        </section>
                    }
                        .into_any()
                }
                Some(Ok(d)) => view! { <PageBody d=d tab=tab/> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn PageBody(d: ModDetails, tab: RwSignal<Tab>) -> impl IntoView {
    let state = AppState::get();
    let ModDetails {
        summary,
        created,
        website_url,
        donation_link,
        deprecated,
        versions,
        dependencies,
    } = d;
    let full_name = summary.full_name.clone();
    let name = summary.name.clone();
    let latest = summary.version.clone();
    let is_modpack = summary.is_modpack;
    let can_install = !ipc::is_loader(&full_name);
    let included: Vec<DependencyInfo> = dependencies
        .iter()
        .filter(|d| !d.is_loader)
        .cloned()
        .collect();

    // The description loads the first time its tab is shown.
    let readme = RwSignal::new(None::<Result<String, String>>);
    let readme_requested = StoredValue::new(false);
    {
        let (full_name, latest) = (full_name.clone(), latest.clone());
        Effect::new(move |_| {
            if tab.get() == Tab::Description && !readme_requested.get_value() {
                readme_requested.set_value(true);
                let (full_name, latest) = (full_name.clone(), latest.clone());
                spawn_local(async move {
                    readme.set(Some(ipc::mod_readme(&full_name, &latest).await));
                });
            }
        });
    }

    let install_area = {
        let (full_name, name, latest) = (full_name.clone(), name.clone(), latest.clone());
        move || {
            let busy = state.busy.get();
            let (f, n) = (full_name.clone(), name.clone());
            if !can_install {
                return view! { <span class="badge big">"Included in every profile"</span> }
                    .into_any();
            }
            if is_modpack {
                return view! {
                    <button
                        class="button primary big"
                        disabled=busy
                        on:click=move |_| state.install(f.clone(), n.clone(), true, None)
                    >
                        "Install pack"
                    </button>
                    <span class="hint">"Goes into a new profile of its own"</span>
                }
                .into_any();
            }
            match state.installed_version(&full_name) {
                None => {
                    view! {
                        <button
                            class="button primary big"
                            disabled=busy
                            on:click=move |_| state.install(f.clone(), n.clone(), false, None)
                        >
                            "Install"
                        </button>
                        <span class="hint">{format!("Into “{}”", state.profiles.with(|p| p.active.clone()))}</span>
                    }
                        .into_any()
                }
                Some(installed) if installed == latest => {
                    view! { <span class="badge ok big">{format!("Installed · v{installed}")}</span> }.into_any()
                }
                Some(installed) => {
                    view! {
                        <button
                            class="button primary big"
                            disabled=busy
                            on:click=move |_| state.install(f.clone(), n.clone(), false, None)
                        >
                            {format!("Update to v{latest}")}
                        </button>
                        <span class="hint">{format!("You have v{installed}")}</span>
                    }
                        .into_any()
                }
            }
        }
    };

    let tab_button = move |value: Tab, label: String| {
        view! {
            <button
                class="tab"
                role="tab"
                class:active=move || tab.get() == value
                aria-selected=move || (tab.get() == value).to_string()
                on:click=move |_| tab.set(value)
            >
                {label}
            </button>
        }
    };
    let version_count = versions.len();
    let contents_label = format!("Included mods ({})", included.len());

    let requires: Vec<DependencyInfo> = if is_modpack { Vec::new() } else { dependencies };
    let categories = summary.categories.clone();
    let page_url = summary.page_url.clone();
    let owner = summary.owner.clone();

    view! {
        <header class="mod-hero">
            <Icon url=summary.icon_url.clone() class="mod-hero-icon"/>
            <div class="mod-hero-text">
                <h1>
                    {summary.name.clone()}
                    {deprecated.then(|| view! { <span class="badge warn">"Deprecated"</span> })}
                </h1>
                <p class="mod-hero-desc">{summary.description.clone()}</p>
                <div class="mod-meta">
                    <span>{format::count(summary.downloads)} " downloads"</span>
                    <span>{format::count(u64::from(summary.rating))} " likes"</span>
                    <span>"by " {owner.clone()}</span>
                    {categories.iter().map(|c| view! { <span class="chip">{c.clone()}</span> }).collect_view()}
                </div>
            </div>
            <div class="mod-hero-actions">{install_area}</div>
        </header>
        <nav class="tabs" role="tablist" aria-label="About this mod">
            {is_modpack.then(|| tab_button(Tab::Contents, contents_label))}
            {tab_button(Tab::Description, "Description".to_owned())}
            {tab_button(Tab::Versions, format!("Versions ({version_count})"))}
        </nav>
        <div class="mod-layout">
            <div class="mod-main">
                {
                    let (full_name, name) = (full_name.clone(), name.clone());
                    move || match tab.get() {
                        Tab::Contents => view! { <IncludedMods mods=included.clone()/> }.into_any(),
                        Tab::Description => view! { <Description readme=readme/> }.into_any(),
                        Tab::Versions => {
                            view! {
                                <Versions
                                    full_name=full_name.clone()
                                    name=name.clone()
                                    is_modpack=is_modpack
                                    can_install=can_install
                                    versions=versions.clone()
                                />
                            }
                                .into_any()
                        }
                    }
                }
            </div>
            <aside class="mod-aside">
                <section class="aside-section">
                    <h3>"Details"</h3>
                    <dl class="facts">
                        <dt>"Latest version"</dt>
                        <dd>"v" {latest.clone()}</dd>
                        <dt>"Updated"</dt>
                        <dd title=format::date(&summary.updated)>{format::time_ago(&summary.updated)}</dd>
                        <dt>"Published"</dt>
                        <dd>{format::date(&created)}</dd>
                        <dt>"Downloads"</dt>
                        <dd>{format::count(summary.downloads)}</dd>
                    </dl>
                </section>
                {(!requires.is_empty())
                    .then(|| {
                        view! {
                            <section class="aside-section">
                                <h3>"Requires"</h3>
                                <div class="dep-rows">
                                    {requires.into_iter().map(|dep| view! { <DependencyRow dep=dep/> }).collect_view()}
                                </div>
                            </section>
                        }
                    })}
                <section class="aside-section">
                    <h3>"Links"</h3>
                    <ExternalLink label="Thunderstore page" url=page_url/>
                    {(!website_url.is_empty()).then(|| view! { <ExternalLink label="Website" url=website_url/> })}
                    {donation_link.map(|url| view! { <ExternalLink label="Support the author" url=url/> })}
                </section>
                <section class="aside-section">
                    <h3>"Creator"</h3>
                    <div class="creator">
                        <span class="avatar">{owner.chars().next().map(|c| c.to_ascii_uppercase().to_string())}</span>
                        <span>{owner.clone()}</span>
                    </div>
                </section>
            </aside>
        </div>
    }
}

/// The mods a modpack installs, each one opening its own page.
#[component]
fn IncludedMods(mods: Vec<DependencyInfo>) -> impl IntoView {
    let state = AppState::get();
    view! {
        <p class="result-count">
            {format!("Installing this pack sets up {}, plus BepInEx (the mod loader).", format::plural(mods.len(), "mod"))}
        </p>
        <div class="dep-grid">
            {mods
                .into_iter()
                .map(|m| {
                    let target = m.full_name.clone();
                    let target_for_key = m.full_name.clone();
                    let available = m.available;
                    view! {
                        <article
                            class="card dep-card"
                            class:clickable=available
                            tabindex=available.then_some("0")
                            on:click=move |_| {
                                if available {
                                    state.open_mod(target.clone());
                                }
                            }
                            on:keydown=move |ev: KeyboardEvent| {
                                if available && ev.key() == "Enter" {
                                    state.open_mod(target_for_key.clone());
                                }
                            }
                        >
                            <Icon url=m.icon_url class="mod-icon small"/>
                            <div class="mod-body">
                                <h3>{m.name}</h3>
                                <div class="mod-owner">
                                    "by " {m.owner} {m.version.map(|v| format!(" · v{v}"))}
                                </div>
                                <p class="mod-desc">
                                    {if available { m.description } else { "No longer on Thunderstore.".to_owned() }}
                                </p>
                            </div>
                        </article>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[component]
fn Description(readme: RwSignal<Option<Result<String, String>>>) -> impl IntoView {
    move || match readme.get() {
        None => view! {
            <div class="card markdown" aria-busy="true">
                <div class="sk sk-line w60"></div>
                <div class="sk sk-line w80"></div>
                <div class="sk sk-line w40"></div>
            </div>
        }
        .into_any(),
        Some(Err(err)) => view! {
            <section class="card empty-state">
                <h2>"Couldn't load the description"</h2>
                <p>{err}</p>
            </section>
        }
        .into_any(),
        Some(Ok(html)) if html.trim().is_empty() => view! {
            <section class="card empty-state">
                <p>"The author didn't write a description."</p>
            </section>
        }
        .into_any(),
        // The backend sanitized this HTML (see src-tauri/src/markdown.rs).
        Some(Ok(html)) => {
            view! { <article class="card markdown" inner_html=html></article> }.into_any()
        }
    }
}

#[component]
fn Versions(
    full_name: String,
    name: String,
    is_modpack: bool,
    can_install: bool,
    versions: Vec<VersionInfo>,
) -> impl IntoView {
    let state = AppState::get();
    let installed = {
        let full_name = full_name.clone();
        Memo::new(move |_| state.installed_version(&full_name))
    };
    view! {
        <div class="card versions">
            <div class="version-row head">
                <span>"Version"</span>
                <span>"Released"</span>
                <span>"Downloads"</span>
                <span>"Size"</span>
                <span></span>
            </div>
            {versions
                .into_iter()
                .enumerate()
                .map(|(i, v)| {
                    let (f, n, this) = (full_name.clone(), name.clone(), v.version.clone());
                    view! {
                        <div class="version-row">
                            <span class="version-name">
                                "v" {v.version.clone()}
                                {(i == 0).then(|| view! { <span class="badge ok">"Latest"</span> })}
                            </span>
                            <span title=format::date(&v.date)>{format::time_ago(&v.date)}</span>
                            <span>{format::count(v.downloads)}</span>
                            <span>{format::size(v.file_size)}</span>
                            <span class="version-action">
                                {move || {
                                    if !can_install {
                                        return ().into_any();
                                    }
                                    if !is_modpack && installed.get().as_deref() == Some(this.as_str()) {
                                        return view! { <span class="badge">"Installed"</span> }.into_any();
                                    }
                                    let (f, n, version) = (f.clone(), n.clone(), this.clone());
                                    view! {
                                        <button
                                            class="button small"
                                            disabled=move || state.busy.get()
                                            on:click=move |_| state.install(f.clone(), n.clone(), is_modpack, Some(version.clone()))
                                        >
                                            "Install"
                                        </button>
                                    }
                                        .into_any()
                                }}
                            </span>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

/// A row in "Requires": opens that mod's page.
#[component]
fn DependencyRow(dep: DependencyInfo) -> impl IntoView {
    let state = AppState::get();
    let target = dep.full_name.clone();
    let label = if dep.is_loader {
        format!("{} (mod loader)", dep.name)
    } else {
        dep.name.clone()
    };
    view! {
        <button
            class="dep-row"
            disabled=!dep.available
            title=if dep.available { "" } else { "No longer on Thunderstore" }
            on:click=move |_| state.open_mod(target.clone())
        >
            <Icon url=dep.icon_url class="dep-icon"/>
            <span class="dep-name">{label}</span>
            <span class="dep-version">{dep.version.map(|v| format!("v{v}"))}</span>
        </button>
    }
}

/// A link that leaves the app, so it says so (↗) and opens in the browser.
#[component]
fn ExternalLink(label: &'static str, url: String) -> impl IntoView {
    let state = AppState::get();
    view! {
        <button
            class="link-row"
            title=url.clone()
            on:click=move |_| {
                let url = url.clone();
                spawn_local(async move {
                    if let Err(e) = ipc::open_url(&url).await {
                        state.notify(e, true);
                    }
                });
            }
        >
            {label}
            <span aria-hidden="true">" ↗"</span>
        </button>
    }
}

#[component]
fn PageSkeleton() -> impl IntoView {
    view! {
        <div class="mod-hero" aria-busy="true">
            <div class="sk mod-hero-icon"></div>
            <div class="mod-hero-text">
                <div class="sk sk-line w40"></div>
                <div class="sk sk-line w80"></div>
                <div class="sk sk-line w60"></div>
            </div>
        </div>
    }
}
