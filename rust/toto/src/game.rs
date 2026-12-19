//! The game's objects, classes, files and settings.

use crate::ffi::{self, Op};
use crate::obj::{Class, Obj};
use crate::value::{Error, IntoValue, Value, ok};

pub(crate) fn log(level: i64, text: &str) {
    let _ = ffi::op(Op::Log, &[Value::Int(level), text.into_value()]);
}

fn info() -> Vec<Value> {
    ffi::op(Op::ModInfo, &[])
        .and_then(Value::try_to)
        .unwrap_or_default()
}

/// The mod's name.
pub fn mod_name() -> String {
    info()
        .into_iter()
        .next()
        .and_then(|v| v.try_to().ok())
        .unwrap_or_default()
}

/// The mod's folder in the game (where `mod.wasm` is). Files the mod brings are there.
pub fn mod_folder() -> String {
    info()
        .into_iter()
        .nth(1)
        .and_then(|v| v.try_to().ok())
        .unwrap_or_default()
}

/// The object at `path` in any loaded scene, the way the launcher's live editor shows
/// it: `find("_UIManager/UICanvas/MainMenuScreen")`. `#2` picks the third of several
/// objects with one name (`"Health/Mask#2"`).
#[track_caller]
pub fn find(path: &str) -> Option<Obj> {
    ok(ffi::op(Op::Find, &[Value::Null, path.into_value()]).and_then(Value::try_to))
}

/// [`find`] in one scene (`"DontDestroyOnLoad"` for objects kept between scenes).
#[track_caller]
pub fn find_in(scene: &str, path: &str) -> Option<Obj> {
    ok(ffi::op(Op::Find, &[scene.into_value(), path.into_value()]).and_then(Value::try_to))
}

/// A class of the game or of Unity by name (short or full): `class("HeroController")`,
/// `class("UnityEngine.Time")`. Panics if there's none by that name.
#[track_caller]
pub fn class(name: &str) -> Class {
    ok(ffi::op(Op::Class, &[name.into_value(), Value::Bool(true)]).and_then(Value::try_to))
}

/// A class by name, or `None`.
pub fn try_class(name: &str) -> Option<Class> {
    ffi::op(Op::Class, &[name.into_value(), Value::Bool(false)])
        .and_then(Value::try_to)
        .ok()
        .flatten()
}

/// A new interface element: `"canvas"` (no parent needed), `"panel"`, `"text"`,
/// `"image"`, `"button"` or `"empty"`, inside `parent`. It goes away when the mod starts
/// again.
#[track_caller]
pub fn make(kind: &str, parent: Option<&Obj>, name: &str) -> Obj {
    ok(ffi::op(
        Op::Make,
        &[kind.into_value(), parent.into_value(), name.into_value()],
    )
    .and_then(Value::try_to))
}

/// A sprite, font, sound… the game has loaded, by its class and name:
/// `asset("Sprite", "Geo")`.
#[track_caller]
pub fn asset(class: &str, name: &str) -> Option<Obj> {
    ok(ffi::op(Op::Asset, &[class.into_value(), name.into_value()]).and_then(Value::try_to))
}

/// The name of the scene the game shows (the active one).
pub fn scene() -> String {
    ffi::op(Op::Scene, &[])
        .and_then(Value::try_to)
        .unwrap_or_default()
}

/// Seconds since the game started (real seconds: they pass while it's paused).
pub fn time() -> f64 {
    crate::tasks::now()
}

/// Seconds since the last frame, at the game's speed (0 while it's paused).
pub fn delta_time() -> f32 {
    crate::tasks::delta() as f32
}

/// How many frames the mod has seen.
pub fn frame() -> u64 {
    crate::tasks::frame_number()
}

/// Whether a key was pressed this frame (see [`crate::on_key`] for the names).
#[track_caller]
pub fn key_down(key: &str) -> bool {
    ok(ffi::op(Op::Key, &[key.into_value(), Value::Bool(false)]).and_then(Value::try_to))
}

/// Whether a key is held down.
#[track_caller]
pub fn key_held(key: &str) -> bool {
    ok(ffi::op(Op::Key, &[key.into_value(), Value::Bool(true)]).and_then(Value::try_to))
}

/// A random number from 0 up to (not including) 1.
pub fn random() -> f64 {
    ffi::op(Op::Random, &[])
        .and_then(Value::try_to)
        .unwrap_or(0.0)
}

/// A random number from `min` up to (not including) `max`.
pub fn random_range(min: f64, max: f64) -> f64 {
    min + random() * (max - min)
}

/// A random whole number from `min` up to (not including) `max`.
pub fn random_int(min: i64, max: i64) -> i64 {
    if max <= min {
        return min;
    }
    (min + (random() * (max - min) as f64) as i64).min(max - 1)
}

/// A file's bytes. A relative path is in the mod's folder.
pub fn read_file(path: &str) -> Result<Vec<u8>, Error> {
    ffi::op(Op::ReadFile, &[path.into_value()]).and_then(Value::try_to)
}

/// A text file's text. A relative path is in the mod's folder.
pub fn read_text(path: &str) -> Result<String, Error> {
    read_file(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Writes a file (making its folder if needed). A relative path is in the mod's folder.
pub fn write_file(path: &str, bytes: impl AsRef<[u8]>) -> Result<(), Error> {
    ffi::op(
        Op::WriteFile,
        &[path.into_value(), Value::Bytes(bytes.as_ref().to_vec())],
    )
    .map(drop)
}

/// Writes a text file. A relative path is in the mod's folder.
pub fn write_text(path: &str, text: &str) -> Result<(), Error> {
    write_file(path, text.as_bytes())
}

/// Kinds of values settings can have: `bool`, `i32`, `f32`, `f64` and text.
pub trait Setting {
    /// What the setting gives back.
    type Value;
    #[doc(hidden)]
    fn default_value(self) -> Value;
    #[doc(hidden)]
    fn read(value: Value) -> Result<Self::Value, Error>;
}

macro_rules! setting_kind {
    ($($t:ty => $out:ty),*) => {$(
        impl Setting for $t {
            type Value = $out;
            fn default_value(self) -> Value {
                self.into_value()
            }
            fn read(value: Value) -> Result<$out, Error> {
                value.try_to()
            }
        }
    )*};
}
setting_kind!(bool => bool, i32 => i32, f32 => f32, f64 => f64, &str => String, String => String);

/// A setting players can change, in `BepInEx/config/<the mod's folder>.cfg` (the
/// launcher's Mod settings page edits it). `default` is used until a player changes it.
///
/// ```no_run
/// # use toto::*;
/// let speed = setting("Speed", 1.5, "How fast everything runs");
/// ```
#[track_caller]
pub fn setting<T: Setting>(key: &str, default: T, description: &str) -> T::Value {
    ok(ffi::op(
        Op::Setting,
        &[
            key.into_value(),
            default.default_value(),
            description.into_value(),
        ],
    )
    .and_then(T::read))
}
