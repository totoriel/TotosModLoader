//! Write Hollow Knight: Silksong mods in Rust.
//!
//! A Rust mod is a library compiled to WebAssembly (`mod.wasm`), which the game runs
//! through the Rust runtime (Totoriel-RustRuntime). This crate is how the mod reaches the
//! game: every object, class, field and method of the game and of Unity, by name.
//!
//! ```no_run
//! use toto::*;
//!
//! toto::entry!(main);
//!
//! fn main() {
//!     log!("Hello from {}!", mod_name());
//!
//!     // F5 hides or shows the game's menus.
//!     on_key("F5", || {
//!         if let Some(menus) = find("_UIManager/UICanvas") {
//!             menus.set_active(!menus.active());
//!         }
//!     });
//!
//!     // Say so whenever Hornet gets hurt.
//!     before("HeroController.TakeDamage", |_hook| log!("Ouch!"));
//! }
//! ```
//!
//! The game's objects are [`Obj`]s and its classes [`Class`]es: read and change any field
//! or property with [`Obj::get`] and [`Obj::set`], call any method with [`Obj::call`],
//! private ones too. Values travel as [`Value`]s, which turn into Rust's own types:
//! `let hp: i32 = hero.get("health");`.
//!
//! A mistake the game can't go along with (a misspelled name, a value of the wrong kind)
//! is a panic, like an index out of bounds: the game log says what and where, the mod
//! stops, and it starts again when you save a fix. The `try_` versions return a
//! `Result` instead, for things that may legitimately fail.

#![warn(missing_docs)]

mod events;
mod ffi;
mod game;
mod hooks;
mod math;
mod obj;
mod tasks;
mod value;

pub use events::{
    every, every_in, func, later, listen, on_key, on_scene, on_update, when, when_in,
};
pub use game::{
    Setting, asset, class, delta_time, find, find_in, frame, key_down, key_held, make, mod_folder,
    mod_name, random, random_int, random_range, read_file, read_text, scene, setting, time,
    try_class, write_file, write_text,
};
pub use hooks::{Hook, after, before};
pub use math::{Color, Quat, Rect, Vec2, Vec3, Vec4, color, rect, rotation, vec2, vec3, vec4};
pub use obj::{Class, Obj};
pub use tasks::{NextFrame, Wait, WaitUntil, next_frame, start, wait, wait_until};
pub use value::{Args, Error, FromValue, Func, IntoValue, Returns, Value};

/// Makes `main` the mod's starting point: the game runs it when the mod loads (when
/// the game starts, and again each time a new build of the mod arrives).
///
/// It also applies what the launcher's live editor saved for the mod
/// (`LiveEdits/live_edits.rs`, which every Rust mod has). Put it once in `src/lib.rs`:
///
/// ```ignore
/// toto::entry!(main);
/// ```
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        // In an unnamed block: exported to the game, but nothing the mod's own code (or its
        // suggestions) sees.
        const _: () = {
            #[allow(unused_imports, dead_code, clippy::all)]
            mod live_edits {
                include!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/LiveEdits/live_edits.rs"
                ));
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn toto_main(time: f64) {
                $crate::__private::main(time, || {
                    $main();
                    live_edits::apply();
                });
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn toto_call(id: u32, len: u32) -> u64 {
                $crate::__private::call(id, len)
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn toto_frame(time: f64, dt: f64) {
                $crate::__private::frame(time, dt)
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn toto_abi() -> u32 {
                $crate::__private::ABI
            }
        };
    };
}

/// Writes to the game's log (the launcher's Game log), like `format!`:
/// `log!("Hornet has {hp} health")`.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::__private::log(0, &::std::format!($($arg)*))
    };
}

/// Writes a warning to the game's log, like `format!`.
#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => {
        $crate::__private::log(1, &::std::format!($($arg)*))
    };
}

/// Writes an error to the game's log, like `format!`. The mod keeps running (a panic
/// would stop it).
#[macro_export]
macro_rules! error {
    ($($arg:tt)*) => {
        $crate::__private::log(2, &::std::format!($($arg)*))
    };
}

/// What [`entry!`] and the macros use. Not part of the API.
#[doc(hidden)]
pub mod __private {
    /// The version of the contract between this crate and the runtime.
    pub const ABI: u32 = 1;

    pub fn main(time: f64, run: impl FnOnce()) {
        crate::ffi::begin();
        crate::tasks::set_clock(time, 0.0);
        std::panic::set_hook(Box::new(|info| {
            let _ = crate::ffi::op(
                crate::ffi::Op::Panic,
                &[crate::Value::Str(info.to_string())],
            );
        }));
        run();
    }

    pub fn call(id: u32, len: u32) -> u64 {
        crate::ffi::begin();
        crate::events::call(id, len)
    }

    pub fn frame(time: f64, dt: f64) {
        crate::ffi::begin();
        crate::tasks::set_clock(time, dt);
        crate::events::frame(dt as f32);
        crate::tasks::tick();
    }

    pub fn log(level: i64, text: &str) {
        crate::game::log(level, text);
    }
}
