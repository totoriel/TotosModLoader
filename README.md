# Toto's Mod Loader

A mod manager for Hollow Knight: Silksong, for Windows and Linux, built with
[Tauri 2](https://tauri.app) and [Leptos](https://leptos.dev).
Unofficial: not affiliated with or endorsed by Team Cherry.

- **Mods and modpacks** from [Thunderstore](https://thunderstore.io/c/hollow-knight-silksong/),
  with in-app mod pages, profiles (shared as codes), update checks, and mod settings as forms.
  Light or dark, following Windows by default.
- **Making mods** without leaving the app, in Lua or Python (no setup; saved changes go
  straight into the running game), Rust (compiled to WebAssembly, rebuilt into the running
  game on save) or C# (on the community template): a code editor with suggestions, build and
  test in the game, and a publish checklist.
- **A live editor** that looks inside the running game: an object tree, a live picture, and an
  inspector for every component, like a game engine's editor. Changes can be kept as mod code.

## Download

Get the latest build from [Releases](https://github.com/totoriel/TotosModLoader/releases):

- **Windows:** the `-setup.exe` installer. The app isn't code-signed yet, so Windows may say it
  "protected your PC": choose **More info**, then **Run anyway**.
- **Linux:** the `.AppImage` (any distribution: make it executable and run it), or the `.deb`
  (Debian, Ubuntu) or `.rpm` (Fedora, openSUSE) package.

### Linux notes

- It works with the **native Linux version** of the game. A Steam copy that runs the Windows
  version through Proton can't be modded from here yet: in the game's Steam Properties >
  Compatibility, turn the compatibility tool off so Steam downloads the Linux version.
- Modded Steam copies start directly rather than through Steam (Steam can't pass BepInEx on
  to the game), so keep Steam running. The app adds `steam_appid.txt` to the game folder for
  this. Without mods, the game starts through Steam as usual.
- The Linux version hasn't been tested with the game yet. Reports are welcome in
  [Issues](https://github.com/totoriel/TotosModLoader/issues).

## Building from source

1. Install [rustup](https://rustup.rs). This repo pins its Rust version in `rust-toolchain.toml`.
   - **Windows:** also the Visual Studio C++ build tools.
   - **Linux:** also the system libraries Tauri needs, on Debian or Ubuntu:
     `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev patchelf`
     (other distributions: [Tauri's list](https://v2.tauri.app/start/prerequisites/#linux)).
2. Install the build tools once:

   ```
   cargo install trunk --locked
   cargo install tauri-cli --version "^2" --locked
   ```

3. Start the app with live reload:

   ```
   cargo tauri dev
   ```

`cargo tauri build` produces the installers in `target/release/bundle/`.
`.github/workflows/build.yml` builds both platforms on GitHub for every push, and publishes a
release for every tag like `v0.2.0`.

After adding or updating a Rust dependency, refresh the list of the libraries built into the
app and their licenses (shown on the Settings page) with
[cargo-about](https://github.com/EmbarkStudios/cargo-about):

```
cargo install cargo-about --locked --features cli
cargo about generate --offline --fail --workspace -c src-tauri/licenses/about.toml src-tauri/licenses/about.hbs -o src-tauri/licenses/rust-crates.txt
```

It stops if a library has a license that isn't in `src-tauri/licenses/about.toml`'s list.

The app has no icon yet. Windows builds require `src-tauri/icons/icon.ico`, so that file is an
empty icon (no images), and Windows shows its default program icon. Linux builds require a
picture, so `src-tauri/icons/icon.png` is a blank one (used through `tauri.linux.conf.json`).
To add a real icon, run `cargo tauri icon <picture.png>`, which makes every size.

## Where things are

| Path | What it holds |
|---|---|
| `src/` | The UI, written in Leptos and compiled to WebAssembly |
| `src/pages/` | One file per page: Library (the active profile's page, with mod settings and the game log), Browse, Create (with the mod workspace), Settings, and the mod page; `profiles.rs` is the sidebar's profile list and the profile dialogs |
| `src/editor.rs` | The code editor, wrapped for the Rust UI |
| `src/format.rs` | Numbers and dates as short text ("12.3K", "3 days ago") |
| `src/state.rs` | State the pages share: profiles, installed mods, progress, .NET output |
| `src/ipc.rs` | How the UI calls the Rust backend, and the types they share |
| `styles.css` | All styling; the light and dark colors are variables at the top (the code editor's colors too) |
| `editor/` | Source of the code editor (CodeMirror 6, JavaScript). Its build output is `public/editor/code-editor.js` |
| `public/icons/godot/` | The Godot Engine's editor icons, for the live editor's nodes (MIT, see its `LICENSE.txt`) |
| `src-tauri/tauri.conf.json` | App name, window size, security policy, installer settings |
| `src-tauri/tauri.linux.conf.json` | Linux-only settings (the blank icon, package dependencies) |
| `src-tauri/src/lib.rs` | The backend commands the UI can call |
| `src-tauri/src/licenses.rs`, `src-tauri/licenses/` | The licenses of what the app ships (the Settings page's list), and cargo-about's settings for the Rust libraries' list |
| `src-tauri/src/game.rs` | Finds the game: Steam, GOG, Xbox app (Linux: Steam, including Flatpak and Snap), or a folder the user picks |
| `src-tauri/src/thunderstore.rs` | Downloads and searches the Thunderstore mod list; mod details and READMEs; plans installs |
| `src-tauri/src/markdown.rs` | Turns READMEs into sanitized HTML before the UI shows them |
| `src-tauri/src/install.rs` | Downloads packages (or takes a local build) and unpacks them into a profile |
| `src-tauri/src/profiles.rs` | Profiles: one folder each, with its own BepInEx and mods |
| `src-tauri/src/sharing.rs` | Share codes (a profile's mod list in one line of text) |
| `src-tauri/src/launch.rs` | Starts the game with a profile's mods, or without mods |
| `src-tauri/src/dotnet.rs` | Finds or downloads the .NET SDK that builds mods |
| `src-tauri/src/projects.rs` | Mod projects: creating, files, building, publish checks |
| `src-tauri/src/scripts.rs` | What Lua, Python and Rust mods share: packing, test profiles, the game's class list, suggestion helpers |
| `src-tauri/src/lua.rs` | Lua mods: new projects, script checks, Lua 5.4 → 5.2, the runtime for test profiles, suggestions |
| `src-tauri/src/python.rs` | Python mods: new projects, script checks (and what IronPython lacks), the runtime for test profiles, suggestions |
| `src-tauri/src/rust.rs` | Rust mods: new projects, finding or installing Rust, Cargo builds, the runtime for test profiles, the game's names in strings |
| `src-tauri/src/code_intel.rs` | Code suggestions and errors as you type (csharp-ls for C#, rust-analyzer for Rust; Lua and Python through `scripts.rs`) |
| `src-tauri/src/live.rs` | The live editor's connection to the running game (and to the editing copy) |
| `src-tauri/src/editing.rs` | The editing copy: a second copy of the game the live editor shows |
| `src-tauri/src/live_edits.rs` | Changes made in the live editor, written into a mod as `LiveEdits/LiveEdits.cs` (or `live_edits.lua`, `live_edits.py`, `live_edits.rs`) |
| `src/pages/live_editor.rs` | The live editor's screen: object tree, game picture, inspector, change list |
| `bridge/` | The live editor's game side: a BepInEx plugin (C#). Its build is `src-tauri/resources/TotosModLoader.LiveEditor.dll` |
| `lua/` | The Lua runtime: the BepInEx plugin that runs Lua mods (C#, with MoonSharp). Its build is in `src-tauri/resources/lua/`; `lua/README.md` documents what scripts can do |
| `python/` | The Python runtime: the BepInEx plugin that runs Python mods (C#, with IronPython 3.4). Its build is `src-tauri/resources/python/runtime.zip`; `python/README.md` documents what scripts can do |
| `rust/` | The Rust runtime: the BepInEx plugin that runs Rust mods compiled to WebAssembly (C#, with the [WACS](https://github.com/kelnishi/WACS) interpreter), and `rust/toto`, the crate mods are written with. Its build is `src-tauri/resources/rust/runtime.zip`; `rust/README.md` documents what mods can do |
| `shared/` | C# the runtimes compile in: finding objects, hooks (Harmony), the game's class list |
| `src-tauri/src/configs.rs` | Mods' settings files (BepInEx `.cfg`), read and edited as forms |
| `src-tauri/src/logs.rs` | The game's live log |
| `src-tauri/src/settings.rs` | Saved settings (`%APPDATA%\com.totosmodloader.desktop\settings.json`) |
| `src-tauri/src/migrate.rs` | Moves data from the folders of the app's old name (Mod Launcher, `com.modlauncher.desktop`) on first start |

## How mods are loaded

Each profile lives in `%APPDATA%\com.totosmodloader.desktop\profiles\<name>\` with its own
`BepInEx` folder. **Play** starts the game with Doorstop's launch options pointing at that
profile, so the game folder itself is never changed. The one exception: if the game folder has
no Doorstop yet, the launcher adds `winhttp.dll` and a `doorstop_config.ini` that is switched
off, so starting the game from Steam stays unmodded.

On Linux (`~/.local/share/com.totosmodloader.desktop/profiles/<name>/`), the native game has no
`winhttp.dll`: **Play** starts it with `libdoorstop.so` from the profile preloaded and Doorstop's
settings in environment variables, the same way BepInEx's own `run_bepinex.sh` does
(`src-tauri/src/launch.rs`).

## Making mods (the Create page)

New mods are written in **Lua** (the default), **Python**, **Rust** or **C#**.

- **Lua mods** are scripts: `main.lua` runs when the game starts, through the Lua runtime
  (`lua/`, Thunderstore package `Totoriel-LuaRuntime`, which Lua mods list as a dependency).
  Nothing needs installing to make one. **Build** checks the scripts for errors and packs the
  Thunderstore zip; **Test in game** installs it in the mod's test profile along with the
  launcher's own copy of the runtime (so mods can be tested before the runtime is on
  Thunderstore). While the game runs, saving a script copies it into the test profile and the
  runtime starts that mod again with it. Recorded live edits become `LiveEdits/live_edits.lua`.
  Lua's errors show as you type (the [full_moon](https://github.com/Kampfkarren/full-moon)
  parser, MPL-2.0). The editor suggests the runtime's functions and, once a Lua mod has been
  tested, the game's own classes and members (the runtime lists them in the test profile's
  `BepInEx/cache/lua-symbols.json`). The **Lua console** (bottom panel) runs Lua in the game
  through the live editor's connection, and the **Debugger** panel pauses the game at
  breakpoints set in the editor's margin (the runtime's debugger answers on the live editor's
  network thread, since the game's main thread is the one holding still). Lua mods are
  written in Lua 5.4: `lua.rs` rewrites `//`, the bitwise operators and `<const>` for the
  runtime's Lua 5.2 when it packs a mod or copies a saved file. They can use all of Lua, `io`
  and `os` included, and everything in the game; `lua/README.md` is the guide.
- **Python mods** work the same way: `main.py` runs through the Python runtime (`python/`,
  Thunderstore package `Totoriel-PythonRuntime`), which is [IronPython](https://ironpython.net/)
  3.4 (Apache-2.0) with most of Python's standard library. Its decorators (`@on_update`,
  `@on_key("F5")`, `@before("Class.Method")`…) mirror the Lua functions, and game classes
  import like modules (`from UnityEngine import Time`, `import HeroController`). Errors show as
  you type ([rustpython-parser](https://github.com/RustPython/Parser), MIT), along with what
  IronPython 3.4 doesn't have (`:=`, `match`, `async`, `1_000`…). Suggestions cover the
  runtime's functions, imports, and the game's classes (the runtime lists them in
  `BepInEx/cache/python-symbols.json`; Lua's list does too). The **Python console** runs Python in the
  game. Recorded live edits become `LiveEdits/live_edits.py`. There's no step-by-step
  debugger for Python yet. `python/README.md` is the guide.
- **Rust mods** are compiled: a Cargo project (a `cdylib` built for `wasm32-unknown-unknown`)
  whose `mod.wasm` runs through the Rust runtime (`rust/`, Thunderstore package
  `Totoriel-RustRuntime`) on [WACS](https://github.com/kelnishi/WACS) (Apache-2.0), a
  WebAssembly interpreter written in C#, so one `mod.wasm` works wherever the game does and
  a mod's crash can't take the game down. Mods use the `toto` crate (`rust/toto`, MIT or
  Apache-2.0, so mods can use any license; each project keeps a copy in `.toto/` that the
  launcher updates), whose functions mirror the Lua ones: `find`, `class("X").get("y")`,
  `before("Class.Method", |hook| …)`, `start(async { wait(1.0).await; … })`. The launcher uses
  the PC's Rust if it can build for WebAssembly (it can add the target and rust-analyzer with
  rustup), or installs its own copy with the official rustup into
  `%LOCALAPPDATA%\com.totosmodloader.desktop\rust` (on Windows the GNU toolchain, which
  brings its own linker). **Build** runs `cargo build --release` and packs `mod.wasm` (and
  an `assets/` folder) for Thunderstore. While the game runs, saving builds the mod again in
  the background and swaps the new `mod.wasm` into the test profile; the runtime starts the
  mod again with it. Suggestions and errors come from rust-analyzer (which runs `cargo check`
  on save), plus the game's classes and members inside strings like `class("…")` and
  `obj.get("…")` (the runtime lists them in `BepInEx/cache/rust-symbols.json`). A panic stops
  the mod (and takes back its hooks and interface) until the next build; so does a loop that
  never ends. Recorded live edits become `LiveEdits/live_edits.rs`, which `toto::entry!`
  compiles in. There's no console or debugger for Rust. `rust/README.md` is the guide.
- **C# mods** use the community's template and .NET, as below.

- **.NET:** projects come from the community's official template
  ([Silksong.Modding.Templates](https://www.nuget.org/packages/Silksong.Modding.Templates), `dotnet new silksongplugin`),
  which needs the .NET 10 SDK. If the PC doesn't have it, "Set up modding" downloads Microsoft's official SDK into
  `%LOCALAPPDATA%\com.totosmodloader.desktop\dotnet`, checked against Microsoft's SHA-512.
- **Projects** live in `Documents\Silksong Mods\<name>`. Each gets a test profile, "<name> (dev)": **Test in game**
  installs the built package into it (with its dependencies) and starts the game. If the game is already running, it
  asks first, then closes the game and starts it again with the new build. **Play** on a profile asks the same way.
- **Building** is the template's own `dotnet build -c Release`, which also packs the Thunderstore zip into
  `thunderstore/dist`. The launcher turns off the template's copy into the game's plugins folder, so a build never
  fails on a DLL the running game has locked. Errors are read from MSBuild's output and shown in the editor.
- **Suggestions and live errors** come from [csharp-ls](https://github.com/razzmatazz/csharp-language-server)
  (MIT), installed on first use as a .NET tool in `%LOCALAPPDATA%\com.totosmodloader.desktop\tools`. It's pinned to
  0.28.0, the last release that runs on .NET 10. It reads the project, so it knows BepInEx, Unity and the game's
  own classes. The editor adds a few modding snippets (`log`, `harmonypatch`, `harmonysetup`, `configbind`).
- **The workspace** takes the whole window while a mod is open, laid out like a game engine's editor: menus
  (Mod, Help) and the main screens (**Code**, **Game**, **Publish**) along the top, with Save, Build and Test in game
  on the right; the game's objects and the mod's files docked on the left, the inspector on the right, and
  output/problems/game log/changes under the main screen. **← Launcher** (or Mod › Close the mod) goes back.
- **Panels** in the workspace can be resized by dragging the lines between them; double-click a line to reset it.
  Sizes are remembered.
- **Publishing** checks the project against Thunderstore's rules; the upload itself happens on Thunderstore's site.

### The live editor

Like Godot's editor, but for the game: a scene tree, a live picture of the game (click to
select what's in front, click again for what's behind, right-click for a list of everything
under the pointer, drag to move), and an inspector. It can also add interface elements
(canvas, panel, text, image, button). It's in a mod's workspace (the **Game** screen) and on
its own from the Create page.

- **Local and Remote.** As in Godot, a switch on top of the tree picks which game it shows.
  **Local** is the editor's own copy of the game: it starts when a mod opens (out of sight,
  from a profile of the launcher's own with only BepInEx and the live editor, so a mod being
  built is never locked by it), shows any room, and what's changed there is kept in the mod.
  **Remote** is the game started with **Test in game**: what's changed there lasts until it
  closes, unless **Keep in the mod** is on. When the game closes, the editor goes back to
  Local. While Local runs, Test in game starts the game from its program rather than through
  Steam (Steam would think it's already running).
- **Rooms.** Next to **Files**: every room of the game, by area (from the game's own map of
  its rooms), opened in Local with a save (the last one played unless another is picked).
  Rooms opened stay as tabs over the picture; **Frame room** (F) shows the whole room, **Go
  to the player** opens the room the player is in. Local never saves, and its doors are off,
  so the hidden Hornet stays in the room shown.
- **Nodes, not GameObjects.** The tree and inspector show the game the way a Godot project
  is made (`bridge/GodotNodes.cs`): each object is one node with a Godot type (Sprite2D,
  Label, Button, Area2D, CanvasLayer…), its other components are child nodes (a collider is
  a CollisionShape2D), and the game's own code on it is its script. The inspector has
  Godot's sections (Node2D › Transform, CanvasItem › Visibility…), with every Unity value
  still under **Unity details**. Changes are kept as the Unity values underneath.
- **Clicking what's in front.** The plugin sorts what's under the pointer the way Unity
  draws it (camera, sorting layer and order, distance) and reads each one's pixel there on
  the GPU, so see-through parts don't catch clicks; faint layers (fog, haze, soft shadows)
  come after what's clearly visible.
- **Like Godot's editor.** Ctrl+Z / Ctrl+Shift+Z undo and redo every change (what's kept in
  the mod follows); a changed property gets Godot's revert icon. In Local, once the view is
  moved (scroll, drag, **Frame room**), the game's interface is shown in the room, inside the
  game camera's frame, as Godot shows a CanvasLayer (`bridge/InterfaceView.cs`); **Back**
  and **Game camera** return. Frames show what the game's camera and the player see. Physics
  holds still once Local is in a room, so edits to things with physics stay put.
- **Scripts.** Drag a node from the tree into the code editor for the code that finds it
  (Ctrl while dropping: a variable). **Attach Script** makes a script for an object in the
  mod's language (`ready` when it appears, `process` every frame; a MonoBehaviour for C#
  mods), run on it by the LiveEdits code; Local doesn't run scripts, as Godot's editor
  doesn't. The script icon on the game's own objects shows their scripts as an outline:
  names your mod can hook, never their code.

- **How it connects.** The launcher puts a small plugin (`bridge/`) into the profile when it
  starts the game for editing (**Test in game**, or **Start the game** in the live editor) and
  takes it out again for normal **Play**. The plugin listens on 127.0.0.1 only, on a random
  port, and answers only a launcher that sends the random password it writes into the
  profile's `BepInEx/live-editor.json`. Pictures are copied on the GPU, read back without
  waiting and compressed on another thread, so the game keeps its frame rate.
- **Keeping changes.** In a mod's workspace, changes are kept in `LiveEdits/edits.json` and
  written out as code that makes the same changes whenever the objects appear: for a C# mod
  `LiveEdits/LiveEdits.cs`, a second plugin class in the mod's DLL in plain Unity C# (Lua,
  Python and Rust mods get the same in their language). Local doesn't run the mod, so the
  plugin makes the kept changes there itself (`bridge/LocalEdits.cs`). **Changes** (bottom
  panel) lists them; × undoes one (also in the running game), and "Keep applying" sets a
  value every frame for things the game keeps changing back.
- **Finding objects again.** Changes name objects by scene and path (`Hud Canvas/Health`;
  `#n` picks the n-th of several children with one name). New text uses Unity's classic
  `Text` in the game's own font: Silksong's menus use it, and TextMeshPro fonts aren't
  always loaded.
- **The picture.** The game streams it: while the live editor shows it, the plugin copies
  each frame it draws (up to 60 a second) on the GPU, reads it back without waiting,
  compresses it to JPEG on other threads and sends it, and the launcher hands the UI the
  newest one each time it asks (`FrameGrabber` in `bridge/Viewport.cs`, `Live::frame` in
  `src-tauri/src/live.rs`). The game stops on its own 1.5 s after the launcher last asked,
  so it does no work while nobody looks. Each picture's header also says how many frames
  the game drew in the last second (`fps`) and how many it couldn't send because too many
  were still under way (`skipped`). A game running an older plugin sends one picture per
  request instead.
- **The editing copy.** The picture is always a second copy of the game, the editing view:
  once the live editor is connected to the game being played, it starts that copy by itself
  with the same profile and shows it, like a game engine's scene view next to its game
  view. It's never a window to switch to: on Windows the launcher keeps its window off every
  screen, out of the taskbar and Alt+Tab, and unable to take clicks or focus
  (`editing::keep_out_of_sight`; it still draws, which the picture is copied from), so it's
  only used through the picture (on Linux its window stays where it opens). Hornet is hidden
  there; scrolling zooms around the pointer and dragging empty space (or with the middle
  button) looks around, while a click still selects. It follows the player: it loads the
  played copy's save and goes to its room, entering by the same door (**To the player**
  also puts its camera where the player's is). Changes made in it go to the played copy too
  (the launcher finds the same object there by scene and path: object ids differ between
  copies). It closes when the played copy does. If it can't start or closes, the picture
  shows the played copy instead, with **Try again**. Its game side is `bridge/ViewMode.cs`,
  turned on by `--toto-view`: it never saves (it blocks the game's save, restore-point,
  shared-data and settings writers), makes no sound, ignores the keyboard and gamepads, and
  draws 60 frames a second; its connection file is `BepInEx/live-view.json`. Starting it
  needs two workarounds, both undone (`src-tauri/src/editing.rs`): the game's `boot.config`
  has Unity's `single-instance=` line, which is left out only while the copy starts (a copy
  of the file is kept in the launcher's folder and written back at the next start after a
  crash), and Unity saves the copy's window as the game's screen settings, so the played
  copy's are written back once the copy has started, when it quits, and when the launcher
  closes (which closes the copy too). The copy starts from the game's program itself, since
  Steam won't start a second copy.

To change the game side, edit `bridge/`, then run `dotnet build -c Release` there (it needs
the .NET 10 SDK; the one the launcher sets up works). The Lua runtime works the same way in
`lua/`, where the Release build also packs its Thunderstore zip into `lua/dist/`; `lua/tests/`
checks its hooks outside the game (`dotnet run` there, Windows). The Python runtime too, in
`python/` (`python/dist/`, `python/tests/`), and the Rust runtime in `rust/` (`rust/dist/`;
`rust/tests/` builds a test mod with the toto crate and runs it on .NET 8, so it needs Rust
with the `wasm32-unknown-unknown` target). That copies the new builds into
`src-tauri/resources/`, which the launcher embeds when it's built. `Builder.Make` in
`bridge/Builder.cs` and `Make` in `live_edits.rs` build new elements the same way; keep them
in step.

### Changing the code editor

The editor is plain JavaScript, bundled once and saved in `public/editor/`, so building the app needs only Rust.
To change it, edit `editor/src/index.js`, then in `editor/`: `npm install` and `npm run build`
(this also refreshes `public/editor/THIRD-PARTY-LICENSES.txt`).

## Showing mod descriptions safely

Mod READMEs are written by anyone, so they get three layers of protection:

1. `markdown.rs` cleans the HTML (no scripts, event handlers, `javascript:` or relative links).
2. The Content Security Policy in `tauri.conf.json` only lets the window run the app's own code.
3. Any link that would navigate the window opens in the user's browser instead (`external_links` in `lib.rs`).

## License

Copyright (C) 2026 Totoriel

This program is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, version 3.
It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the
implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE).

Everything else the app ships keeps its own license, and the app shows them all on its
**Settings** page (**Open-source licenses**, `src-tauri/src/licenses.rs`):

- the Rust libraries built into the app: `src-tauri/licenses/rust-crates.txt` (made by
  cargo-about, see Building from source);
- the code editor's bundled libraries: `public/editor/THIRD-PARTY-LICENSES.txt`;
- what the Lua, Python and Rust runtimes ship (MoonSharp; IronPython, the Dynamic Language
  Runtime, part of Python's standard library, System.Buffers; WACS, FluentValidation,
  Microsoft.Extensions.ObjectPool): `lua/`, `python/` and `rust/THIRD-PARTY-LICENSES.txt`.
  The launcher also puts that file next to the runtime whenever it installs one in a profile,
  and each runtime's Thunderstore package includes it.

The live editor's node icons (`public/icons/godot/`) are the [Godot Engine](https://godotengine.org)'s
editor icons, from its 4.4-stable release, used unchanged under the MIT license
(Copyright (c) 2014-present Godot Engine contributors, (c) 2007-2014 Juan Linietsky, Ariel Manzur):
see `public/icons/godot/LICENSE.txt`.
