//! The code editor (CodeMirror 6, bundled from /editor into
//! public/editor/code-editor.js) wrapped for the Rust UI.

use std::future::Future;

use js_sys::Function;
use leptos::{html, prelude::*};
use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::ipc::{Problem, Suggestion};

#[wasm_bindgen]
extern "C" {
    /// One editor view; each open file keeps its own text, undo history and selection.
    type CodeWorkspace;

    #[wasm_bindgen(js_namespace = CodeEditor, js_name = create, catch)]
    fn create_workspace(
        parent: &web_sys::Element,
        on_change: &Function,
        on_save: &Function,
        complete: &JsValue,
        details: &JsValue,
        on_breakpoints: &JsValue,
    ) -> Result<CodeWorkspace, JsValue>;
    #[wasm_bindgen(method)]
    fn open(this: &CodeWorkspace, key: &str, text: &str, language: &str);
    #[wasm_bindgen(method)]
    fn text(this: &CodeWorkspace, key: &str) -> Option<String>;
    #[wasm_bindgen(method)]
    fn close(this: &CodeWorkspace, key: &str);
    #[wasm_bindgen(method, js_name = setProblems)]
    fn set_problems(this: &CodeWorkspace, problems: &JsValue);
    #[wasm_bindgen(method, js_name = goTo)]
    fn go_to(this: &CodeWorkspace, line: u32, col: u32);
    #[wasm_bindgen(method, js_name = setBreakpoints)]
    fn set_breakpoints(this: &CodeWorkspace, key: &str, lines: &JsValue);
    #[wasm_bindgen(method, js_name = showPaused)]
    fn show_paused(this: &CodeWorkspace, key: &str, line: JsValue);
    #[wasm_bindgen(method)]
    fn destroy(this: &CodeWorkspace);
}

type Callbacks = (Closure<dyn FnMut(String)>, Closure<dyn FnMut(String)>);
type CompleteFn = Closure<dyn FnMut(String, String, u32, u32, bool) -> js_sys::Promise>;
type DetailsFn = Closure<dyn FnMut(String, String) -> js_sys::Promise>;
type BreakpointsFn = Closure<dyn FnMut(String, JsValue)>;

/// A handle to one editor. Copy, so event handlers can use it freely.
#[derive(Clone, Copy)]
pub struct Editor {
    view: StoredValue<Option<CodeWorkspace>, LocalStorage>,
    callbacks: StoredValue<Option<Callbacks>, LocalStorage>,
    /// Code suggestions, when the editor has them (C# projects).
    suggestions: StoredValue<Option<(CompleteFn, DetailsFn)>, LocalStorage>,
    /// A file opened before the editor was on screen: (key, text, language).
    pending: StoredValue<Option<(String, String, String)>, LocalStorage>,
    /// Told when a Lua file's breakpoints change.
    breakpoints: StoredValue<Option<BreakpointsFn>, LocalStorage>,
}

impl Editor {
    /// `on_change(key)` runs when an open file's text changes; `on_save(key)` on Ctrl+S.
    pub fn new(
        on_change: impl FnMut(String) + 'static,
        on_save: impl FnMut(String) + 'static,
    ) -> Self {
        Self {
            view: StoredValue::new_local(None),
            callbacks: StoredValue::new_local(Some((
                Closure::new(on_change),
                Closure::new(on_save),
            ))),
            suggestions: StoredValue::new_local(None),
            pending: StoredValue::new_local(None),
            breakpoints: StoredValue::new_local(None),
        }
    }

    /// `on_breakpoints(key, lines)` runs when a Lua file's breakpoints change (lines from 1).
    pub fn with_breakpoints(
        self,
        mut on_breakpoints: impl FnMut(String, Vec<u32>) + 'static,
    ) -> Self {
        let callback: BreakpointsFn = Closure::new(move |key: String, lines: JsValue| {
            on_breakpoints(
                key,
                serde_wasm_bindgen::from_value(lines).unwrap_or_default(),
            );
        });
        self.breakpoints.set_value(Some(callback));
        self
    }

    /// Adds code suggestions. `complete(file, text, line, column, invoked)` returns
    /// suggestions (None while unavailable); `details(file, key)` a suggestion's signature.
    pub fn with_suggestions<C, CF, D, DF>(self, mut complete: C, mut details: D) -> Self
    where
        C: FnMut(String, String, u32, u32, bool) -> CF + 'static,
        CF: Future<Output = Option<Vec<Suggestion>>> + 'static,
        D: FnMut(String, String) -> DF + 'static,
        DF: Future<Output = Option<String>> + 'static,
    {
        let complete: CompleteFn = Closure::new(move |file, text, line, col, invoked| {
            let pending = complete(file, text, line, col, invoked);
            wasm_bindgen_futures::future_to_promise(async move {
                Ok(match pending.await {
                    Some(items) => serde_wasm_bindgen::to_value(&items).unwrap_or(JsValue::NULL),
                    None => JsValue::NULL,
                })
            })
        });
        let details: DetailsFn = Closure::new(move |file, key| {
            let pending = details(file, key);
            wasm_bindgen_futures::future_to_promise(async move {
                Ok(pending
                    .await
                    .map_or(JsValue::NULL, |text| JsValue::from_str(&text)))
            })
        });
        self.suggestions.set_value(Some((complete, details)));
        self
    }

    fn attach(&self, parent: &web_sys::Element) -> Result<(), String> {
        if self.view.with_value(Option::is_some) {
            return Ok(());
        }
        let workspace = self.callbacks.with_value(|callbacks| {
            let (change, save) = callbacks
                .as_ref()
                .expect("callbacks live as long as the editor");
            self.suggestions.with_value(|suggestions| {
                let (complete, details) = match suggestions {
                    Some((c, d)) => (c.as_ref().clone(), d.as_ref().clone()),
                    None => (JsValue::NULL, JsValue::NULL),
                };
                let on_breakpoints = self
                    .breakpoints
                    .with_value(|b| b.as_ref().map_or(JsValue::NULL, |b| b.as_ref().clone()));
                create_workspace(
                    parent,
                    change.as_ref().unchecked_ref(),
                    save.as_ref().unchecked_ref(),
                    &complete,
                    &details,
                    &on_breakpoints,
                )
            })
        });
        let workspace = workspace.map_err(|_| "The code editor didn't load.".to_owned())?;
        if let Some(Some((key, text, language))) = self.pending.try_update_value(Option::take) {
            workspace.open(&key, &text, &language);
        }
        self.view.set_value(Some(workspace));
        Ok(())
    }

    /// Shows a file; `text` and `language` are used the first time it opens.
    pub fn open(&self, key: &str, text: &str, language: &str) {
        let shown = self
            .view
            .with_value(|v| v.as_ref().map(|v| v.open(key, text, language)).is_some());
        if !shown {
            self.pending
                .set_value(Some((key.to_owned(), text.to_owned(), language.to_owned())));
        }
    }

    /// An open file's current text.
    pub fn text(&self, key: &str) -> Option<String> {
        self.view
            .with_value(|v| v.as_ref().and_then(|v| v.text(key)))
    }

    pub fn close(&self, key: &str) {
        self.view.with_value(|v| {
            if let Some(v) = v {
                v.close(key);
            }
        });
    }

    /// Marks these problems in the file on screen (pass only that file's problems).
    pub fn show_problems(&self, problems: &[Problem]) {
        #[derive(Serialize)]
        struct Mark<'a> {
            line: u32,
            col: u32,
            severity: &'a str,
            message: String,
        }
        let marks: Vec<Mark> = problems
            .iter()
            .map(|p| Mark {
                line: p.line,
                col: p.col,
                severity: if p.severity == "error" {
                    "error"
                } else {
                    "warning"
                },
                message: format!("{} {}", p.code, p.message).trim().to_owned(),
            })
            .collect();
        let Ok(value) = serde_wasm_bindgen::to_value(&marks) else {
            return;
        };
        self.view.with_value(|v| {
            if let Some(v) = v {
                v.set_problems(&value);
            }
        });
    }

    pub fn go_to(&self, line: u32, col: u32) {
        self.view.with_value(|v| {
            if let Some(v) = v {
                v.go_to(line, col);
            }
        });
    }

    /// Sets an open Lua file's breakpoints (lines from 1).
    pub fn set_breakpoints(&self, key: &str, lines: &[u32]) {
        let Ok(value) = serde_wasm_bindgen::to_value(lines) else {
            return;
        };
        self.view.with_value(|v| {
            if let Some(v) = v {
                v.set_breakpoints(key, &value);
            }
        });
    }

    /// Marks the line the game is paused at in a file; None takes the mark away.
    pub fn show_paused(&self, key: &str, line: Option<u32>) {
        self.view.with_value(|v| {
            if let Some(v) = v {
                v.show_paused(key, line.map_or(JsValue::NULL, JsValue::from));
            }
        });
    }

    fn destroy(&self) {
        if let Some(Some(view)) = self.view.try_update_value(Option::take) {
            view.destroy();
        }
    }
}

/// Where an [`Editor`] draws itself.
#[component]
pub fn CodeEditorView(editor: Editor) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let failed = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if let Some(div) = host.get()
            && let Err(e) = editor.attach(&div)
        {
            failed.set(Some(e));
        }
    });
    on_cleanup(move || editor.destroy());
    view! {
        <div class="code-editor" node_ref=host></div>
        {move || failed.get().map(|e| view! { <div class="editor-empty error-text">{e}</div> })}
    }
}
