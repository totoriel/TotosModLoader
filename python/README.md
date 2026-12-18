# Python mods for Silksong

Runs Hollow Knight: Silksong mods written in [Python](https://docs.python.org/3/tutorial/),
a popular language that reads almost like English. Mod managers install this package along
with any Python mod, so players never need to install it by hand.

Modders make Python mods in [Toto's Mod Loader](https://github.com/totoriel/TotosModLoader):
**Create → New mod → Python**. There's no compiler to set up, and while the game runs, every
saved change goes straight into it.

## How a Python mod works

A Python mod is a folder with a `main.py`. The game runs `main.py` when it starts, and again
whenever one of the mod's `.py` files changes. The mod's other files are modules:
`import helpers` loads `helpers.py` from the mod's folder. Each mod runs on its own, so mods
can't break each other.

The runtime is [IronPython](https://ironpython.net/) 3.4: Python 3.4, plus f-strings, type
hints and `*`/`**` unpacking from later versions. Not there: `:=`, `match`, `async` and
`await`, `1_000`-style numbers, positional-only parameters (`/`) and `dataclasses`. Mods have
most of Python's standard library (`json`, `re`, `random`, `math`, `collections`,
`itertools`, `datetime`, `os`, `pathlib`…), so a mod can read and write files like a C# mod
can (`mod.folder` is its own folder). And they reach all of the game's code and Unity's:
any object's fields, properties and methods, any class's static ones, new objects, events,
and hooks on any method.

```python
from UnityEngine import Time

log("Hello from my mod!")

# F5 hides or shows the game's menus.
@on_key("F5")
def toggle_menus():
    menus = find("_UIManager/UICanvas")
    if menus:
        menus.SetActive(not menus.activeSelf)
```

Errors show in the game's log (the launcher's **Game log**) with the file and line, and the
rest of the game keeps running. Fix the line and save.

## The game's classes

Python imports them like modules. Unity's are in namespaces:
`from UnityEngine import GameObject, Vector3, Time`. Most of the game's own classes have no
namespace, so they're imported by name: `import HeroController`, then
`HeroController.instance`. `find_class("HeroController")` finds one by name wherever it is.

Then they work like in C#: `hero.transform.position`, `obj.SetActive(False)`,
`Time.timeScale = 0.5`, `GameObject("My object")` makes an object, generic methods take
the class in brackets: `obj.GetComponent[Text]()`. Python's numbers, text and functions
become what C# expects. A position is a copy: `obj.transform.position.x = 5` fails; set the
whole value: `obj.transform.position = vec3(5, 0, 0)`.

## Reference

These are there in every file of a mod, without importing anything.

### Messages

| | |
|---|---|
| `log(...)` | Writes to the game's log. `print(...)` does the same. |
| `warn(...)` | Writes a warning. |

### When things happen

Each of these is a decorator: put it on the line above a `def`.

| | |
|---|---|
| `@on_update` | Every frame: `def tick(dt)`, where `dt` is the seconds since the last frame. |
| `@on_scene` | Each time a scene (a room, a menu) finishes loading: `def loaded(name)`. |
| `@on_key("F5")` | When a key is pressed: `"F5"`, `"Space"`, `"A"`, `"1"`, `"LeftShift"`… ([all names](https://docs.unity3d.com/ScriptReference/KeyCode.html)) |
| `@later(2)` | Once, after that many seconds (real seconds, even while the game is paused). `later(2, fn)` works too. |
| `@start` | Runs a function with `yield` in it alongside the game: `yield wait(2)` pauses for two seconds, `yield` until the next frame, and `yield wait_until(lambda: ...)` until something is true. `start(fn)` works too. |

```python
# A message, another one two seconds later, then one once the game's menus are there.
@start
def countdown():
    log("Ready…")
    yield wait(2)
    log("Go!")
    yield wait_until(lambda: find("_UIManager") is not None)
    log("The menus are here.")
```

### The game's objects

Objects are named by their path, the way the launcher's live editor shows them:
`"_UIManager/UICanvas/MainMenuScreen"`. `#2` picks the third of several objects with one
name (`"Health/Mask#2"`).

| | |
|---|---|
| `find(path)` | The object at that path in any loaded scene, or `None`. |
| `find(scene, path)` | The same in one scene (`"DontDestroyOnLoad"` for objects kept between scenes). |
| `component(obj, "Text")` | One of the object's components, by class (or class name); `component(obj, "Image", 1)` is the second Image. |
| `add_component(obj, "Image")` | Adds a component to an object and returns it. |
| `private(thing).name` | Any field or property of an object, component or class, private ones too; set it to change it. `private(thing).Method(...)` calls any method. |
| `find_class("HeroController")` | A class of the game or of Unity, by name. |
| `asset("Sprite", "name")` | A sprite, font, sound… the game has loaded, by name, or `None`. |
| `make(kind, parent, name)` | A new interface element: `"canvas"` (no parent needed), `"panel"`, `"text"`, `"image"`, `"button"` or `"empty"`. It goes away when the mod reloads. |
| `@when(scene, path)` | `def found(obj)` runs once for each time an object at that path appears. Leave the scene out to look in every scene. |
| `@every(scene, path)` | `def each(obj)` runs every frame while the object is there, for values the game keeps changing back. |

Unity's values have helpers: `vec2(x, y)`, `vec3(x, y, z)`, `vec4(x, y, z, w)`,
`color(r, g, b, a)` (0 to 1), `rotation(x, y, z)` (degrees) and `rect(x, y, width, height)`.

### Events and buttons

Python functions go wherever C# expects a function: `button.onClick.AddListener(fn)` and
`obj.SomeEvent += fn` work. `listen` does the same and also takes the function away again
when the mod starts over, so prefer it:

```python
canvas = make("canvas", None, "My menu")
button = make("button", canvas, "Hello")

@listen(component(button, "Button").onClick)
def clicked():
    log("Hello!")
```

| | |
|---|---|
| `@listen(event)` | Runs the function when one of the game's events fires: a button's `onClick`, a slider's `onValueChanged`… |
| `@listen(obj, "Name")` | The same for a C# event (`listen(SomeClass, "Name")` for a static one). |

### Changing the game's code

| | |
|---|---|
| `@before("Class.Method")` | `def hook(self, args)` runs before the game's method. `self` is the object (`None` for static methods) and `args[0]`, `args[1]`… its arguments; change them to change what the method gets. `return False` skips the game's method, and `return False, value` also gives its result. |
| `@after("Class.Method")` | `def hook(self, args, result)` runs after it. Return a value to replace the result. |

A hook may leave out the arguments it doesn't need: `def hook(self)` is fine. Every method
with that name is hooked (all its overloads). `"Class.new"` hooks its constructors (as each
object is made), and a property's code is `"Class.get_Name"` (when it's read) and
`"Class.set_Name"` (when it's changed). Arguments passed by `ref` or `out` work both ways:
in `before`, changing them changes what the method gets; in `after`, they hold what the
method set, and changing them changes what the caller gets back. Find classes and methods
with the launcher's suggestions (type `@before("` and a few letters), the live editor's
inspector, or a .NET decompiler.

```python
# Say so whenever Hornet gets hurt.
@before("HeroController.TakeDamage")
def ouch(hero, args):
    log("Ouch!")
```

### Settings players can change

```python
speed = setting("Speed", 1.5, "How fast everything runs")
```

The value comes from `BepInEx/config/<the mod's folder>.cfg` (the launcher's **Mod
settings** page edits it); the default is used until a player changes it. Defaults can be
numbers, `True`/`False` or text.

## Trying things out

The launcher's **Python console** (in a Python mod's workspace, under the code) runs Python
in the game right away, with all of the above: `find("_UIManager")` shows what it finds,
`find_class("Time").timeScale = 0.5` slows the game down. Its functions, hooks and objects
stay until you press Reset.

While a Python mod is tested, this runtime also lists the game's classes for the launcher
(`BepInEx/cache/python-symbols.json` in the test profile), so the editor can suggest them.

## For players

Nothing to do: Python mods list this package as a dependency, so mod managers install it.
It only runs mods made for it, and doesn't change the game by itself.

## License

GPL-3.0-only. It includes [IronPython](https://ironpython.net/) and the Dynamic Language
Runtime (Apache 2.0), part of Python's standard library (PSF License) and System.Buffers
(MIT); see THIRD-PARTY-LICENSES.txt.
