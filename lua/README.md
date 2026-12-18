# Lua mods for Silksong

Runs Hollow Knight: Silksong mods written in [Lua](https://www.lua.org/manual/5.2/), a small
scripting language that is easy to learn. Mod managers install this package along with any
Lua mod, so players never need to install it by hand.

Modders make Lua mods in [Toto's Mod Loader](https://github.com/totoriel/TotosModLoader):
**Create → New mod → Lua**. There's no compiler to set up, and while the game runs, every
saved change goes straight into it.

## How a Lua mod works

A Lua mod is a folder with a `main.lua`. The game runs `main.lua` when it starts, and again
whenever one of the mod's `.lua` files changes. Other files load with
`require("name")` (for `name.lua` in the mod's folder). Each mod runs on its own, so mods
can't break each other.

Mods are written in Lua 5.4. The runtime is [MoonSharp](https://www.moonsharp.org/) (Lua
5.2), and the launcher rewrites the newer syntax for it when it packs a mod or copies a saved
file into the game: `a // b`, the bitwise operators `& | ~ << >>` (on 32-bit numbers) and
`<const>`. Lua 5.3 and 5.4's library additions are there too: `utf8`, `math.tointeger`,
`math.type`, `math.ult`, `table.move`, `coroutine.isyieldable`, `coroutine.close`. Numbers are
all floats (whole ones up to 2^53 count as integers), and `<close>` is a plain local.

Mods also get all of Lua's library: `string`, `table`, `math`, `coroutine`, `bit32`, and `io`
and `os`, so a mod can read and write files like a C# mod can (`mod.folder` is its own
folder). Text is Unicode: `#text` and string positions count characters. And they reach all of the game's
code and Unity's: any object's fields, properties and methods, any class's static ones,
new objects, events, and hooks on any method.

```lua
log("Hello from my mod!")

-- F5 hides or shows the game's menus.
on_key("F5", function()
    local menus = find("_UIManager/UICanvas")
    if menus then
        menus:SetActive(not menus.activeSelf)
    end
end)
```

Errors show in the game's log (the launcher's **Game log**) with the file and line, and the
rest of the game keeps running. Fix the line and save.

## Reference

### Messages

| | |
|---|---|
| `log(...)` | Writes to the game's log. `print(...)` does the same. |
| `warn(...)` | Writes a warning. |

### When things happen

| | |
|---|---|
| `on_update(function(dt) end)` | Every frame. `dt` is the seconds since the last frame. |
| `on_scene(function(name) end)` | Each time a scene (a room, a menu) finishes loading. |
| `on_key("F5", function() end)` | When a key is pressed: `"F5"`, `"Space"`, `"A"`, `"1"`, `"LeftShift"`… ([all names](https://docs.unity3d.com/ScriptReference/KeyCode.html)) |
| `later(2, function() end)` | Once, after that many seconds (real seconds, even while the game is paused). |
| `start(function() end)` | Runs the function alongside the game: inside it, `wait(seconds)` pauses (no number: until the next frame) and `wait_until(function() return … end)` pauses until something is true. |

```lua
-- A message, another one two seconds later, then one once the game's menus are there.
start(function()
    log("Ready…")
    wait(2)
    log("Go!")
    wait_until(function() return find("_UIManager") ~= nil end)
    log("The menus are here.")
end)
```

### The game's objects

Objects are named by their path, the way the launcher's live editor shows them:
`"_UIManager/UICanvas/MainMenuScreen"`. `#2` picks the third of several objects with one
name (`"Health/Mask#2"`).

| | |
|---|---|
| `find(path)` | The object at that path in any loaded scene, or `nil`. |
| `find(scene, path)` | The same in one scene (`"DontDestroyOnLoad"` for objects kept between scenes). |
| `component(object, "Text")` | One of the object's components, by class name; `component(object, "Image", 2)` is the second Image. |
| `get(thing, "name")` | Any field or property of an object, component or class, private ones too. |
| `set(thing, "name", value)` | Changes one. Lua values become the right kind: `{x, y}` becomes a vector, `"Overlay"` an enum value… |
| `class("HeroController")` | A class of the game or of Unity, for its static members: `class("Time").timeScale = 0.5`. |
| `new("Class", …)` | A new object: `new("UnityEngine.GameObject", "My object")`. The values go to the first constructor they fit. |
| `add_component(object, "Class")` | Adds a component to an object and returns it: `add_component(object, "UnityEngine.UI.Image")`. |
| `typeof("Class")` | The class itself (a `System.Type`), for C# methods that ask for one. |
| `asset("Sprite", "name")` | A sprite, font, sound… the game has loaded, by name, or `nil`. |
| `make(kind, parent, name)` | A new interface element: `"canvas"` (no parent needed), `"panel"`, `"text"`, `"image"`, `"button"` or `"empty"`. It goes away when the mod reloads. |
| `when(scene, path, function(object) end)` | Runs once for each time an object at that path appears. |
| `every(scene, path, function(object) end)` | Runs every frame while the object is there, for values the game keeps changing back. |

Objects, components and everything else from the game work like in C#:
`object.name`, `object:SetActive(false)`, `object.transform.position`,
`component(object, "Text").text = "Hi"`. Unity's values have helpers: `vec2(x, y)`,
`vec3(x, y, z)`, `vec4(x, y, z, w)`, `color(r, g, b, a)` (0 to 1), `rotation(x, y, z)`
(degrees) and `rect(x, y, width, height)`.

A position is a copy: `object.transform.position.x = 5` changes nothing. Set the whole
value: `object.transform.position = vec3(5, 0, 0)`.

### Events and buttons

Lua functions go wherever C# expects a function (a delegate):
`button.onClick:AddListener(function() log("Clicked!") end)` works. `listen` does the same
and also takes the function away again when the mod starts over, so prefer it:

```lua
local canvas = make("canvas", nil, "My menu")
local button = make("button", canvas, "Hello")
listen(component(button, "Button").onClick, function()
    log("Hello!")
end)
```

| | |
|---|---|
| `listen(event, function(…) end)` | Runs the function when one of the game's events fires: a button's `onClick`, a slider's `onValueChanged`… |
| `delegate("Class", function(…) end)` | The function as a C# delegate of that class, for the rare C# that needs one made by hand. |

### Changing the game's code

| | |
|---|---|
| `before("Class.Method", function(self, args) end)` | Runs before the game's method. `self` is the object (`nil` for static methods) and `args[1]`, `args[2]`… its arguments; change them to change what the method gets. `return false` skips the game's method, and `return false, value` also gives its result. |
| `after("Class.Method", function(self, args, result) end)` | Runs after it. Return a value to replace the result. |

Every method with that name is hooked (all its overloads). `"Class.new"` hooks its
constructors (as each object is made), and a property's code is `"Class.get_Name"` (when it's
read) and `"Class.set_Name"` (when it's changed). Arguments passed by `ref` or `out` work
both ways: in `before`, changing them changes what the method gets; in `after`, they hold
what the method set, and changing them changes what the caller gets back. Find classes and methods with the launcher's suggestions (type
`before("` and a few letters), the live editor's inspector, or a .NET decompiler.

```lua
-- Say so whenever Hornet gets hurt.
before("HeroController.TakeDamage", function(hero, args)
    log("Ouch!")
end)
```

### Settings players can change

```lua
local speed = setting("Speed", 1.5, "How fast everything runs")
```

The value comes from `BepInEx/config/<the mod's folder>.cfg` (the launcher's **Mod
settings** page edits it); the default is used until a player changes it. Defaults can be
numbers, `true`/`false` or text.

## Debugging

In the launcher, click left of a line number in a Lua file to put a breakpoint there. When
the game reaches that line it holds still, and the workspace's **Debugger** panel shows where
it stopped, the functions that led there, and the values of the variables. Then go on line
by line: **Step over** (F10) runs the line, **Step into** (F11) goes inside the function it
calls, **Step out** (Shift+F11) runs to the end of the function, **Continue** (F5) runs to the
next breakpoint. **Pause** stops the next time the mod's code runs. The debugger only exists
while a modder tests (it needs the launcher's live editor); players' games run at full speed.
If the launcher closes while the game is paused, the game goes on by itself.

## Trying things out

The launcher's **Lua console** (in a Lua mod's workspace, under the code) runs a line of Lua
in the game right away, with all of the above: `find("_UIManager")` shows what it finds,
`class("Time").timeScale = 0.5` slows the game down. Its functions, hooks and objects stay
until you press Reset.

While a Lua mod is tested, this runtime also lists the game's classes for the launcher
(`BepInEx/cache/lua-symbols.json` in the test profile), so the editor can suggest them:
class names in `class("…")`, `component(object, "…")` and `before("…")`, methods after
`before("HeroController.`, and members after `self.` in a hook, or after a name set from
`class(…)`, `component(…)`, `new(…)` or `find(…)`.

## For players

Nothing to do: Lua mods list this package as a dependency, so mod managers install it.
It only runs mods made for it, and doesn't change the game by itself.

## License

GPL-3.0-only. It includes [MoonSharp](https://www.moonsharp.org/) (BSD 3-clause); see
THIRD-PARTY-LICENSES.txt.
