//! The licenses of what the app ships, for the Settings page: the app's own (GPL-3.0),
//! and the notices of everyone else's code and icons it includes, as their licenses ask.
//! The runtimes' notices also go into profiles next to their libraries (lua.rs,
//! python.rs, rust.rs).

use serde::Serialize;

/// Something the app ships, and its license text.
#[derive(Serialize)]
pub struct Notice {
    pub id: &'static str,
    pub title: &'static str,
    /// What it is, in the app.
    pub what: &'static str,
    /// Its licenses, in short.
    pub license: &'static str,
    #[serde(skip)]
    pub text: &'static str,
}

pub const NOTICES: &[Notice] = &[
    Notice {
        id: "app",
        title: "Toto's Mod Loader",
        what: "This app. Free software: you can share and change it under the GPL.",
        license: "GPL-3.0",
        text: include_str!("../../LICENSE"),
    },
    Notice {
        id: "rust-crates",
        title: "Rust libraries",
        what: "Built into the app: Tauri, Leptos, serde and the libraries they use.",
        license: "MIT, Apache-2.0, MPL-2.0, Unicode, zlib and others",
        text: include_str!("../licenses/rust-crates.txt"),
    },
    Notice {
        id: "code-editor",
        title: "Code editor",
        what: "CodeMirror 6 and the libraries the code editor bundles.",
        license: "MIT",
        text: include_str!("../../public/editor/THIRD-PARTY-LICENSES.txt"),
    },
    Notice {
        id: "godot-icons",
        title: "Godot Engine editor icons",
        what: "The live editor's node icons.",
        license: "MIT",
        text: include_str!("../../public/icons/godot/LICENSE.txt"),
    },
    Notice {
        id: "lua-runtime",
        title: "Lua runtime",
        what: "Runs Lua mods in the game: MoonSharp.",
        license: "BSD-3-Clause",
        text: crate::lua::NOTICES,
    },
    Notice {
        id: "python-runtime",
        title: "Python runtime",
        what: "Runs Python mods in the game: IronPython, the Dynamic Language Runtime, part of Python's standard library, System.Buffers.",
        license: "Apache-2.0, PSF-2.0, MIT",
        text: crate::python::NOTICES,
    },
    Notice {
        id: "rust-runtime",
        title: "Rust runtime",
        what: "Runs Rust mods in the game: WACS, FluentValidation, Microsoft.Extensions.ObjectPool.",
        license: "Apache-2.0, MIT",
        text: crate::rust::NOTICES,
    },
];

/// The text of one of [`NOTICES`].
pub fn text(id: &str) -> Option<&'static str> {
    NOTICES.iter().find(|n| n.id == id).map(|n| n.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_notice_has_its_text() {
        for notice in NOTICES {
            assert!(notice.text.len() > 500, "{} has no license text", notice.id);
            assert_eq!(text(notice.id), Some(notice.text));
        }
        assert!(text("app").unwrap().contains("GNU GENERAL PUBLIC LICENSE"));
        // The generated list covers the libraries built in.
        let crates = text("rust-crates").unwrap();
        for name in ["tauri ", "leptos ", "serde "] {
            assert!(crates.contains(name), "{name} is missing");
        }
    }
}
