//! Small building blocks shared by the pages.

use std::rc::Rc;

use leptos::{
    ev::{KeyboardEvent, MouseEvent},
    prelude::*,
};
use wasm_bindgen::JsCast;

pub use crate::format::plural;

/// 24×24 icons; they take their color from the surrounding text.
pub const PLAY_ICON: &str = r#"<svg viewBox="0 0 24 24" class="solid"><path d="M7.5 5.2v13.6a.8.8 0 0 0 1.2.7l10.6-6.8a.8.8 0 0 0 0-1.4L8.7 4.5a.8.8 0 0 0-1.2.7z"/></svg>"#;
pub const PLUS_ICON: &str = r#"<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>"#;
pub const MORE_ICON: &str = r#"<svg viewBox="0 0 24 24" class="solid"><circle cx="5.5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="18.5" cy="12" r="1.6"/></svg>"#;
pub const SHARE_ICON: &str = r#"<svg viewBox="0 0 24 24"><path d="M12 4v11"/><path d="m7.5 8.5 4.5-4.5 4.5 4.5"/><path d="M5 13v5.5A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5V13"/></svg>"#;
pub const INFO_ICON: &str = r#"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.5"/></svg>"#;

/// A mod icon, or a plain tile when there isn't one.
#[component]
pub fn Icon(url: String, class: &'static str) -> impl IntoView {
    if url.is_empty() {
        view! { <div class=format!("{class} icon-placeholder")></div> }.into_any()
    } else {
        view! { <img class=class src=url alt="" loading="lazy"/> }.into_any()
    }
}

/// A page's title, a line under it, and the page's own buttons on the right.
#[component]
pub fn PageHeader(
    title: &'static str,
    #[prop(optional)] subtitle: &'static str,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <header class="page-head">
            <div class="page-head-text">
                <h1>{title}</h1>
                {(!subtitle.is_empty()).then(|| view! { <p class="page-sub">{subtitle}</p> })}
            </div>
            {children.map(|buttons| view! { <div class="page-actions">{buttons()}</div> })}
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

/// One choice in a [`MenuButton`]'s menu.
#[derive(Clone)]
pub struct MenuItem {
    label: String,
    danger: bool,
    action: Rc<dyn Fn()>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, action: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            danger: false,
            action: Rc::new(action),
        }
    }

    /// A choice that deletes or removes something: shown in red.
    pub fn danger(label: impl Into<String>, action: impl Fn() + 'static) -> Self {
        Self {
            danger: true,
            ..Self::new(label, action)
        }
    }
}

/// A "⋯" button with a small menu under it. Clicks and keys inside it don't
/// reach what it sits in (a clickable row, for example).
#[component]
pub fn MenuButton(#[prop(into)] label: String, items: Vec<MenuItem>) -> impl IntoView {
    let open = RwSignal::new(false);
    let items = StoredValue::new_local(items);
    let menu = NodeRef::<leptos::html::Div>::new();
    let button = NodeRef::<leptos::html::Button>::new();

    // Opening puts the focus on the first choice, as menus do.
    Effect::new(move |_| {
        if open.get() {
            request_animation_frame(move || {
                let first = menu
                    .get_untracked()
                    .and_then(|m| m.query_selector(".pop-item").ok().flatten())
                    .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok());
                if let Some(first) = first {
                    let _ = first.focus();
                }
            });
        }
    });
    let close = move |refocus: bool| {
        open.set(false);
        if refocus && let Some(button) = button.get_untracked() {
            let _ = button.focus();
        }
    };
    let keys = move |ev: KeyboardEvent| {
        ev.stop_propagation();
        if !open.get_untracked() {
            return;
        }
        match ev.key().as_str() {
            "Escape" => close(true),
            key @ ("ArrowDown" | "ArrowUp") => {
                ev.prevent_default();
                move_focus(menu, key == "ArrowDown");
            }
            _ => {}
        }
    };

    view! {
        <div class="pop-anchor" on:click=|ev: MouseEvent| ev.stop_propagation() on:keydown=keys>
            <button
                class="icon-btn"
                node_ref=button
                aria-label=label.clone()
                title=label
                aria-haspopup="menu"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|o| *o = !*o)
                inner_html=MORE_ICON
            ></button>
            <Show when=move || open.get()>
                <div class="pop-backdrop" on:click=move |_| close(false)></div>
                <div class="pop-menu" role="menu" node_ref=menu>
                    {items
                        .with_value(|items| {
                            items
                                .iter()
                                .map(|item| {
                                    let action = item.action.clone();
                                    view! {
                                        <button
                                            class="pop-item"
                                            class:danger=item.danger
                                            role="menuitem"
                                            on:click=move |_| {
                                                close(false);
                                                action();
                                            }
                                        >
                                            {item.label.clone()}
                                        </button>
                                    }
                                })
                                .collect_view()
                        })}
                </div>
            </Show>
        </div>
    }
}

/// Moves the focus to the next (or previous) choice of an open menu.
fn move_focus(menu: NodeRef<leptos::html::Div>, down: bool) {
    let Some(menu) = menu.get_untracked() else {
        return;
    };
    let Ok(list) = menu.query_selector_all(".pop-item") else {
        return;
    };
    let items: Vec<web_sys::HtmlElement> = (0..list.length())
        .filter_map(|i| list.item(i))
        .filter_map(|node| node.dyn_into().ok())
        .collect();
    if items.is_empty() {
        return;
    }
    let focused = document().active_element();
    let at = items
        .iter()
        .position(|item| focused.as_ref() == Some(item.unchecked_ref()));
    let next = match (at, down) {
        (Some(i), true) => (i + 1) % items.len(),
        (Some(i), false) => (i + items.len() - 1) % items.len(),
        (None, true) => 0,
        (None, false) => items.len() - 1,
    };
    let _ = items[next].focus();
}
