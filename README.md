# Toto's Mod Loader

A mod manager for Hollow Knight: Silksong, for Windows and Linux, built with
[Tauri 2](https://tauri.app) and [Leptos](https://leptos.dev).
Unofficial: not affiliated with or endorsed by Team Cherry.

- **Mods and modpacks** from [Thunderstore](https://thunderstore.io/c/hollow-knight-silksong/),
  with in-app mod pages, profiles, and mod settings as forms.
- **Making mods** without leaving the app: a new-mod wizard on the community template, a code
  editor with suggestions, build and test in the game, and a publish checklist.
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

The app has no icon yet. Windows builds require `src-tauri/icons/icon.ico`, so that file is an
empty icon (no images), and Windows shows its default program icon. Linux builds require a
picture, so `src-tauri/icons/icon.png` is a blank one (used through `tauri.linux.conf.json`).
To add a real icon, run `cargo tauri icon <picture.png>`, which makes every size.

## Where things are

| Path | What it holds |
|---|---|
| `src/` | The UI, written in Leptos and compiled to WebAssembly |
| `src/pages/` | One file per page: Library (with mod settings and the game log), Browse, Profiles, Create (with the mod workspace), Settings, and the mod page |
| `src/editor.rs` | The code editor, wrapped for the Rust UI |
| `src/format.rs` | Numbers and dates as short text ("12.3K", "3 days ago") |
| `src/state.rs` | State the pages share: profiles, installed mods, progress, .NET output |
| `src/ipc.rs` | How the UI calls the Rust backend, and the types they share |
| `styles.css` | All styling; theme colors are variables at the top |
| `editor/` | Source of the code editor (CodeMirror 6, JavaScript). Its build output is `public/editor/code-editor.js` |
| `src-tauri/tauri.conf.json` | App name, window size, security policy, installer settings |
| `src-tauri/tauri.linux.conf.json` | Linux-only settings (the blank icon, package dependencies) |
| `src-tauri/src/lib.rs` | The backend commands the UI can call |
| `src-tauri/src/game.rs` | Finds the game: Steam, GOG, Xbox app (Linux: Steam, including Flatpak and Snap), or a folder the user picks |
| `src-tauri/src/thunderstore.rs` | Downloads and searches the Thunderstore mod list; mod details and READMEs; plans installs |
| `src-tauri/src/markdown.rs` | Turns READMEs into sanitized HTML before the UI shows them |
| `src-tauri/src/install.rs` | Downloads packages (or takes a local build) and unpacks them into a profile |
| `src-tauri/src/profiles.rs` | Profiles: one folder each, with its own BepInEx and mods |
| `src-tauri/src/sharing.rs` | Share codes (a profile's mod list in one line of text) |
| `src-tauri/src/launch.rs` | Starts the game with a profile's mods, or without mods |
| `src-tauri/src/dotnet.rs` | Finds or downloads the .NET SDK that builds mods |
| `src-tauri/src/projects.rs` | Mod projects: creating, files, building, publish checks |
| `src-tauri/src/code_intel.rs` | Code suggestions and errors as you type, from a C# language server |
| `src-tauri/src/live.rs` | The live editor's connection to the running game |
| `src-tauri/src/live_edits.rs` | Changes made in the live editor, written into a mod as `LiveEdits/LiveEdits.cs` |
| `src/pages/live_editor.rs` | The live editor's screen: object tree, game picture, inspector, change list |
| `bridge/` | The live editor's game side: a BepInEx plugin (C#). Its build is `src-tauri/resources/TotosModLoader.LiveEditor.dll` |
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

- **.NET:** projects come from the community's official template
  ([Silksong.Modding.Templates](https://www.nuget.org/packages/Silksong.Modding.Templates), `dotnet new silksongplugin`),
  which needs the .NET 10 SDK. If the PC doesn't have it, "Set up modding" downloads Microsoft's official SDK into
  `%LOCALAPPDATA%\com.totosmodloader.desktop\dotnet`, checked against Microsoft's SHA-512.
- **Projects** live in `Documents\Silksong Mods\<name>`. Each gets a test profile, "<name> (dev)": **Test in game**
  installs the built package into it (with its dependencies) and starts the game. If the game is already running, it
  asks first, then closes the game and starts it again with the new build. **Play** in the sidebar asks the same way.
- **Building** is the template's own `dotnet build -c Release`, which also packs the Thunderstore zip into
  `thunderstore/dist`. The launcher turns off the template's copy into the game's plugins folder, so a build never
  fails on a DLL the running game has locked. Errors are read from MSBuild's output and shown in the editor.
- **Suggestions and live errors** come from [csharp-ls](https://github.com/razzmatazz/csharp-language-server)
  (MIT), installed on first use as a .NET tool in `%LOCALAPPDATA%\com.totosmodloader.desktop\tools`. It's pinned to
  0.28.0, the last release that runs on .NET 10. It reads the project, so it knows BepInEx, Unity and the game's
  own classes. The editor adds a few modding snippets (`log`, `harmonypatch`, `harmonysetup`, `configbind`).
- **Panels** in the workspace (files, editor, output/problems/game log) can be resized by dragging the lines between
  them; double-click a line to reset it. Sizes are remembered.
- **Publishing** checks the project against Thunderstore's rules; the upload itself happens on Thunderstore's site.

### The live editor

Like a game engine's editor, but for the running game: an object tree of every loaded scene,
a live picture of the game (click to select, click again for what's underneath, drag to move),
and an inspector for every component's fields. It can also add interface elements (canvas,
panel, text, image, button). It's in a mod's workspace (the **Live game** tab) and on its own
from the Create page (for any profile).

- **How it connects.** The launcher puts a small plugin (`bridge/`) into the profile when it
  starts the game for editing (**Test in game**, or **Start the game** in the live editor) and
  takes it out again for normal **Play**. The plugin listens on 127.0.0.1 only, on a random
  port, and answers only a launcher that sends the random password it writes into the
  profile's `BepInEx/live-editor.json`. Pictures are copied on the GPU, read back without
  waiting and compressed on another thread, so the game keeps its frame rate.
- **Keeping changes.** In a mod's workspace, changes are recorded (the **Recording** switch)
  into `LiveEdits/edits.json` and written out as `LiveEdits/LiveEdits.cs`: a second plugin
  class in the mod's DLL that makes the same changes whenever the objects appear, in plain
  Unity C#. **Changes** (bottom panel) lists them; × undoes one (also in the running game),
  and "Keep applying" sets a value every frame for things the game keeps changing back.
- **Finding objects again.** Changes name objects by scene and path (`Hud Canvas/Health`;
  `#n` picks the n-th of several children with one name). New text uses Unity's classic
  `Text` in the game's own font: Silksong's menus use it, and TextMeshPro fonts aren't
  always loaded.

To change the game side, edit `bridge/`, then run `dotnet build -c Release` there (it needs
the .NET 10 SDK; the one the launcher sets up works). That copies the new DLL into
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

The code editor's bundled libraries keep their own licenses:
see `public/editor/THIRD-PARTY-LICENSES.txt`.
