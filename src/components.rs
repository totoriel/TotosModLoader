//! Small building blocks shared by the pages.

use leptos::prelude::*;

pub use crate::format::plural;

/// A mod icon, or a plain tile when there isn't one.
#[component]
pub fn Icon(url: String, class: &'static str) -> impl IntoView {
    if url.is_empty() {
        view! { <div class=format!("{class} icon-placeholder")></div> }.into_any()
    } else {
        view! { <img class=class src=url alt="" loading="lazy"/> }.into_any()
    }
}

#[component]
pub fn PageHeader(title: &'static str, subtitle: &'static str) -> impl IntoView {
    view! {
        <header class="page-header">
            <h1>{title}</h1>
            <p>{subtitle}</p>
        </header>
    }
}

#[component]
pub fn EmptyState(
    icon: &'static str,
    title: &'static str,
    body: &'static str,
    children: Children,
) -> impl IntoView {
    view! {
        <section class="card empty-state">
            <div class="empty-icon" inner_html=icon></div>
            <h2>{title}</h2>
            <p>{body}</p>
            {children()}
        </section>
    }
}
