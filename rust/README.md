# Rust mods for Silksong

Runs Hollow Knight: Silksong mods written in [Rust](https://www.rust-lang.org/), compiled
to WebAssembly. Mod managers install this package along with any Rust mod, so players
never need to install it by hand.

Modders make Rust mods in [Toto's Mod Loader](https://github.com/totoriel/TotosModLoader):
**Create → New mod → Rust**. The launcher uses the Rust already on your PC, or installs its
own copy in its folder (nothing else on your PC changes). Its editor has rust-analyzer's
suggestions and error checks, and while the game runs, every saved change is built and
goes straight into it.

## How a Rust mod works

A Rust mod is a Cargo project: a library built for WebAssembly (`wasm32-unknown-unknown`)
into a `mod.wasm`. The game runs it with [WACS](https://github.com/kelnishi/WACS), a
WebAssembly interpreter written in C#, so one `mod.wasm` works on every PC the game runs
on. Each mod runs on its own, in its own memory: mods can't break each other, and a mod's
crash can't take the game down.

Mods reach the game through the **toto** crate, which the launcher keeps a copy of in the
project (`.toto/`). Its `entry!` macro names the function the game runs when the mod
loads:

```rust
use toto::*;

toto::entry!(main);

fn main() {
    log!("Hello from {}!", mod_name());

    // F5 hides or shows the game's menus.
    on_key("F5", || {
        if let Some(menus) = find("_UIManager/UICanvas") {
            menus.set_active(!menus.active());
        }
    });
}
```

Everything Rust has works, with the standard library minus what a sandbox doesn't have:
threads, `std::fs` and `std::time::Instant` (the toto crate has its own files and time),
and `println!` (use `log!`). Crates from crates.io work too, unless they need a web
browser (wasm-bindgen) or the operating system. Random numbers come from `random()`.

**Panics stop the mod.** In Rust, a panic means "this can't go on", so when one happens
(an `unwrap()` on `None`, an index out of bounds, or a misspelled field name, below), the
game log says what and where (`panicked at src/lib.rs:12:5: …`), the mod stops and takes
back what it did (hooks, listeners, the interface it made), and it starts again when you
save a fix. The rest of the game keeps running. A mod stuck in a loop that never ends is
stopped too, after a while.

## The game's objects

The game's objects are `Obj`s, and its classes `Class`es. Read and change any field or
property, and call any method, by name; private ones too:

```rust
let hero: Obj = class("HeroController").get("instance");
let health: i32 = hero.get("health");
hero.set("health", health + 1);
hero.call("SetActive", true);                 // one argument
hero.call("Move", (vec2(1.0, 0.0), 2.5));      // several: a tuple
let name: String = hero.call("ToString", ()).to();
```

`get` gives whatever Rust type you ask for: numbers, `bool`, `String`, `Obj`, Unity's
values (`Vec2`, `Vec3`, `Vec4`, `Color`, `Quat`, `Rect`), `Option<T>` when it can be null,
`Vec<T>` for arrays, lists and anything C# can loop over, or `Value` to look at it
yourself. `call` returns a `Value`: `.to()` turns it into a type. Values you pass become
what C# expects: a number becomes an `int`, `float` or enum, text becomes an enum value or
a class, a `Vec` becomes an array or list, and `func(|args| …)` becomes a function
(a delegate).

A mistake, like a name that isn't there or a value of the wrong kind, is a panic at your
line. For things that may fail, the `try_` versions return a `Result` instead:
`hero.try_get::<i32>("health")`. Methods with `out` or `ref` parameters return a list:
what they returned, then those parameters' values.

Objects are named by their path, the way the launcher's live editor shows them:
`"_UIManager/UICanvas/MainMenuScreen"`. `#2` picks the third of several objects with one
name (`"Health/Mask#2"`).

| | |
|---|---|
| `find(path)` | The object at that path in any loaded scene, or `None`. |
| `find_in(scene, path)` | The same in one scene (`"DontDestroyOnLoad"` for objects kept between scenes). |
| `class(name)` | A class of the game or of Unity by name (`"HeroController"`, `"UnityEngine.Time"`), for its static fields and methods: `class("Time").set("timeScale", 0.5)`. `.new(args)` makes one of its objects. `try_class` gives `None` instead of panicking. |
| `obj.get(name)`, `obj.set(name, value)`, `obj.call(name, args)` | Fields, properties and methods, private ones included. |
| `obj.item(key)`, `obj.set_item(key, value)`, `obj.len()`, `obj.items()` | Arrays, lists and dictionaries. |
| `obj.class_name()`, `obj.is("Component")` | What it is. |
| `obj.component("Text")`, `obj.component_at("Image", 1)`, `obj.add_component("Image")` | A game object's components (they work on a component too, for its game object). |
| `obj.name()`, `obj.active()`, `obj.set_active(on)`, `obj.transform()`, `obj.position()`, `obj.set_position(v)` | Game objects. |
| `obj.child("Panel/Title")`, `obj.children()`, `obj.parent()`, `obj.destroy()` | Around a game object. |
| `asset("Sprite", "name")` | A sprite, font, sound… the game has loaded, by name, or `None`. |
| `make(kind, parent, name)` | A new interface element: `"canvas"` (no parent: `None`), `"panel"`, `"text"`, `"image"`, `"button"` or `"empty"` inside `Some(&parent)`. It goes away when the mod starts again. |

Unity's values: `vec2(x, y)`, `vec3(x, y, z)`, `vec4(x, y, z, w)`, `color(r, g, b, a)`
(0 to 1, or `Color::hex("#ff8800")`), `rotation(x, y, z)` (degrees) and
`rect(x, y, width, height)`. Vectors add, subtract and multiply like numbers. A position
is a copy: change it and set it back: `obj.set_position(obj.position() + vec3(1.0, 0.0, 0.0))`.

## When things happen

| | |
|---|---|
| `on_update(\|dt\| …)` | Every frame, with the seconds since the last one (at the game's speed: 0 while it's paused). |
| `on_scene(\|name\| …)` | Each time a scene (a room, a menu) finishes loading. |
| `on_key("F5", \|\| …)` | When a key is pressed: `"F5"`, `"Space"`, `"A"`, `"Alpha1"`, `"LeftShift"`… ([all names](https://docs.unity3d.com/ScriptReference/KeyCode.html)). `key_down(key)` and `key_held(key)` ask right away. |
| `later(2.0, \|\| …)` | Once, after that many seconds (real seconds: they pass while the game is paused). |
| `when(path, \|obj\| …)` | Once for each time an object at that path appears (`when_in(scene, path, …)` for one scene). |
| `every(path, \|obj\| …)` | Every frame while an object is there, for values the game keeps changing back (`every_in` for one scene). |
| `listen(&event, \|args\| …)` | When one of the game's events fires: a button's `onClick`, a slider's `onValueChanged`… `obj.listen("Name", …)` and `class.listen("Name", …)` are for C# events. They go away when the mod starts again. |

Closures that keep something between calls own it (`move`); to share it, use `Rc<Cell<…>>`
or `Rc<RefCell<…>>`.

### Things that take a while

`start` runs an `async` block alongside the game: it runs right away until its first
`.await`, then picks up again on later frames.

```rust
start(async {
    log!("Ready…");
    wait(2.0).await;                                   // two seconds
    log!("Go!");
    next_frame().await;                                // the next frame
    wait_until(|| find("_UIManager").is_some()).await; // once it's true
    log!("The menus are here.");
});
```

## Changing the game's code

| | |
|---|---|
| `before("Class.Method", \|hook\| …)` | Runs before the game's method each time it's called. |
| `after("Class.Method", \|hook\| …)` | Runs after it. |

The `hook` has the object (`hook.this()`, `None` for static methods) and the arguments
(`hook.arg::<i32>(0)`, `hook.args()`). In `before`, `hook.set_arg(i, value)` changes what
the method gets, `hook.skip()` skips it, and `hook.set_result(value)` skips it and gives
that result. In `after`, `hook.result()` is what it returned, and `hook.set_result(value)`
replaces it; `set_arg` changes `ref` and `out` arguments the caller gets back.

```rust
// Hornet takes half the damage.
before("HeroController.TakeDamage", |hook| {
    let amount: i32 = hook.arg(1);
    hook.set_arg(1, amount / 2);
});
```

Every method with that name is hooked (all its overloads). `"Class.new"` hooks its
constructors, and a property's code is `"Class.get_Name"` and `"Class.set_Name"`. A hook
doesn't run inside itself: if the hooked method runs again while its hook is running, it
runs as it is. Find classes and methods with the launcher's suggestions (type
`before("` and a few letters), the live editor's inspector, or a .NET decompiler.

## Settings, files and more

```rust
let speed = setting("Speed", 1.5, "How fast everything runs");
```

The value comes from `BepInEx/config/<the mod's folder>.cfg` (the launcher's **Mod
settings** page edits it); the default is used until a player changes it. Defaults can be
`bool`, `i32`, `f32`, `f64` or text.

| | |
|---|---|
| `mod_name()`, `mod_folder()` | The mod's name, and its folder in the game. |
| `read_text(path)`, `read_file(path)`, `write_text(path, text)`, `write_file(path, bytes)` | Files; a relative path is in the mod's folder. Files the mod brings go in the project's `assets/` folder: they're packed with it (`read_file("assets/data.json")`). |
| `random()`, `random_range(min, max)`, `random_int(min, max)` | Random numbers. |
| `time()`, `delta_time()`, `frame()` | Seconds since the game started (real), the last frame's seconds (game speed), frames so far. |
| `scene()` | The active scene's name. |
| `log!`, `warn!`, `error!` | Write to the game's log, like `format!`. |

## Building

The launcher builds mods for you (**Build**, and on every save while the game runs). By
hand, in the project's folder: `cargo build --release` (`.cargo/config.toml` makes it build
for WebAssembly), then the mod is `target/wasm32-unknown-unknown/release/<name>.wasm`: put
it in the game's `BepInEx/plugins/<Team>-<Mod>/` folder as `mod.wasm`.

While a Rust mod is tested, this runtime also lists the game's classes for the launcher
(`BepInEx/cache/rust-symbols.json` in the test profile), so the editor can suggest them in
strings like `class("…")` and `obj.get("…")`.

## For players

Nothing to do: Rust mods list this package as a dependency, so mod managers install it.
It only runs mods made for it, and doesn't change the game by itself.

## License

GPL-3.0-only. It includes [WACS](https://github.com/kelnishi/WACS) and FluentValidation
(Apache 2.0) and Microsoft.Extensions.ObjectPool (MIT); see THIRD-PARTY-LICENSES.txt. The
toto crate (`toto/`) is MIT or Apache 2.0, so mods can use any license.
