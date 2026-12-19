# What every Python mod can use without importing anything. The runtime runs this before
# a mod's main.py and puts the names in __all__ into builtins, so all of the mod's files
# have them. _api is the C# side (PyApi.cs). README.md describes these for modders and the
# launcher suggests them (src-tauri/src/python.rs): keep the three in step.

import builtins as _builtins
import clr as _clr

__all__ = [
    'log', 'warn', 'mod',
    'on_update', 'on_scene', 'on_key', 'later', 'start', 'wait', 'wait_until',
    'find', 'component', 'add_component', 'find_class', 'private', 'asset', 'make',
    'listen', 'when', 'every', 'before', 'after', 'setting',
    'vec2', 'vec3', 'vec4', 'color', 'rotation', 'rect',
]


def _callable(fn, name):
    if not callable(fn):
        raise TypeError(name + '() needs a function, not ' + repr(fn))
    return fn


def _positional(fn):
    """How many arguments fn takes (None: any number), so hooks may leave some out."""
    code = getattr(fn, '__code__', None)
    if code is None or code.co_flags & 0x04:
        return None
    count = code.co_argcount
    if getattr(fn, '__self__', None) is not None:
        count -= 1
    return count


def _class_name(cls, name):
    if isinstance(cls, str):
        return cls
    try:
        return _clr.GetClrType(cls).FullName
    except Exception:
        raise TypeError(name + '() needs a class or its name, not ' + repr(cls))


# --- Messages (the launcher's Game log shows them; so does print) ---

def log(*values):
    """log(...): writes a line to the game's log."""
    _api.Log(' '.join(str(v) for v in values))


def warn(*values):
    """warn(...): writes a warning to the game's log."""
    _api.Warn(' '.join(str(v) for v in values))


class _Mod(object):
    """About this mod: mod.name, mod.folder."""
    __slots__ = ('name', 'folder')

    def __repr__(self):
        return 'mod ' + repr(self.name)


mod = _Mod()
mod.name = _api.ModName
mod.folder = _api.ModFolder


# --- When things happen ---

def on_update(fn):
    """@on_update: fn(dt) runs every frame; dt is the seconds since the last one."""
    _api.OnUpdate(_callable(fn, 'on_update'))
    return fn


def on_scene(fn):
    """@on_scene: fn(name) runs whenever a scene finishes loading."""
    _api.OnScene(_callable(fn, 'on_scene'))
    return fn


def on_key(key, fn=None):
    """@on_key("F5"): fn() runs when the key is pressed."""
    def register(f):
        _api.OnKey(key, _callable(f, 'on_key'))
        return f
    return register(fn) if fn is not None else register


def later(seconds, fn=None):
    """later(2, fn) or @later(2): fn() runs once, that many seconds from now."""
    def register(f):
        _api.Later(float(seconds), _callable(f, 'later'))
        return f
    return register(fn) if fn is not None else register


def _is_generator(value):
    return hasattr(value, '__next__') and hasattr(value, 'send')


def start(routine, *args):
    """start(fn) or @start: runs a function with yield in it a step at a time.
    In it, `yield wait(2)` carries on 2 seconds later and `yield` on the next frame."""
    if _is_generator(routine):
        _api.Start(routine)
        return routine
    code = getattr(_callable(routine, 'start'), '__code__', None)
    if code is not None and not code.co_flags & 0x20:
        raise TypeError('start() needs a function with yield in it, like:\n'
                        '    def blink():\n        while True:\n            yield wait(1)')
    _api.Start(routine(*args))
    return routine


def wait(seconds=0):
    """`yield wait(2)` in a start() function: carries on 2 seconds later."""
    return float(seconds)


def wait_until(test):
    """`yield wait_until(lambda: ...)` in a start() function: carries on once test() is true."""
    return _api.Until(_callable(test, 'wait_until'))


# --- The game's objects ---

def find(scene_or_path, path=None):
    """find("Hud Canvas/Health") looks in every scene; find("Menu_Title", "Canvas/Logo")
    in one. None if it isn't there."""
    if path is None:
        return _api.Find(None, scene_or_path)
    return _api.Find(scene_or_path, path)


def component(obj, cls, index=0):
    """component(obj, "Text"): the object's component of that class (or the index-th one)."""
    return _api.Component(obj, _class_name(cls, 'component'), index)


def add_component(obj, cls):
    """add_component(obj, "Image"): gives the object a new component and returns it."""
    return _api.AddComponent(obj, _class_name(cls, 'add_component'))


def find_class(name):
    """find_class("HeroController"): one of the game's classes, by name."""
    return _clr.GetPythonType(_api.FindType(name))


class private(object):
    """private(obj).name reads or changes a field or property, even one the game keeps
    private; private(obj).Method(...) calls a method. private(SomeClass) is for static ones."""
    __slots__ = ('_target', '_type')

    def __init__(self, target):
        if isinstance(target, type):
            object.__setattr__(self, '_target', None)
            object.__setattr__(self, '_type', _clr.GetClrType(target))
        else:
            object.__setattr__(self, '_target', target)
            object.__setattr__(self, '_type', _clr.GetClrType(type(target)))

    def __getattr__(self, name):
        if _api.IsMethod(self._type, name):
            target, cls = self._target, self._type
            return lambda *args: _api.CallPrivate(target, cls, name, list(args))
        return _api.GetPrivate(self._target, self._type, name)

    def __setattr__(self, name, value):
        _api.SetPrivate(self._target, self._type, name, value)

    def __repr__(self):
        return 'private(' + repr(self._type if self._target is None else self._target) + ')'


def asset(cls, name):
    """asset("Sprite", "name"): an asset the game has loaded, by class and name."""
    return _api.Asset(_class_name(cls, 'asset'), name)


def make(kind, parent=None, name=None):
    """make("text", parent): a new canvas, panel, text, image, button or empty object.
    It goes away when the mod stops."""
    return _api.Make(kind, parent, name)


def listen(event, name_or_fn=None, fn=None):
    """listen(button.onClick, fn) or @listen(button.onClick): fn runs when the event
    happens, until the mod stops. listen(obj, "SomeEvent", fn) is for a C# event."""
    if isinstance(name_or_fn, str):
        owner = None if isinstance(event, type) else event
        cls = _clr.GetClrType(event if isinstance(event, type) else type(event))

        def register_event(f):
            _api.ListenEvent(owner, cls, name_or_fn, _callable(f, 'listen'))
            return f
        return register_event(fn) if fn is not None else register_event

    def register(f):
        _api.Listen(event, _callable(f, 'listen'))
        return f
    return register(name_or_fn) if name_or_fn is not None else register


def _watch(name, every, args):
    fn = args[-1] if args and callable(args[-1]) else None
    where = args[:-1] if fn is not None else args
    if len(where) == 1:
        scene, path = None, where[0]
    elif len(where) == 2:
        scene, path = where
    else:
        raise TypeError(name + '() needs a path, or a scene and a path, like '
                        + name + '("Hud Canvas/Health")')

    def register(f):
        _api.Watch(scene, path, _callable(f, name), every)
        return f
    return register(fn) if fn is not None else register


def when(*args):
    """@when("Scene", "Path/To/Object"): fn(obj) runs once for each time the object shows up.
    Leave the scene out to look in every scene."""
    return _watch('when', False, args)


def every(*args):
    """@every("Scene", "Path/To/Object"): fn(obj) runs every frame while the object is there."""
    return _watch('every', True, args)


# --- Changing the game's code ---

def _hook(name, target, fn, after):
    def register(f):
        _api.Hook(target, _callable(f, name), after, _positional(f))
        return f
    return register(fn) if fn is not None else register


def before(target, fn=None):
    """@before("Class.Method"): fn(self, args) runs before the game's method. Change
    args[n] to change what it gets; return False to skip it, or False, value to also
    give its result."""
    return _hook('before', target, fn, False)


def after(target, fn=None):
    """@after("Class.Method"): fn(self, args, result) runs after the game's method.
    Return a value to replace its result."""
    return _hook('after', target, fn, True)


# --- Settings players can change ---

def setting(key, default, description=''):
    """setting("Speed", 1.5, "How fast"): the player's value (BepInEx/config), or default."""
    return _api.Setting(key, default, description)


# --- Unity's values ---

try:
    from UnityEngine import Vector2 as _Vector2, Vector3 as _Vector3, Vector4 as _Vector4
    from UnityEngine import Color as _Color, Quaternion as _Quaternion, Rect as _Rect
except ImportError:
    # Outside the game (the runtime's tests).
    pass


def vec2(x=0, y=0):
    return _Vector2(x, y)


def vec3(x=0, y=0, z=0):
    return _Vector3(x, y, z)


def vec4(x=0, y=0, z=0, w=0):
    return _Vector4(x, y, z, w)


def color(r=0, g=0, b=0, a=1):
    """color(1, 0.5, 0): red, green, blue (and alpha), each from 0 to 1."""
    return _Color(r, g, b, a)


def rotation(x=0, y=0, z=0):
    """rotation(0, 0, 90): a rotation from angles in degrees."""
    return _Quaternion.Euler(x, y, z)


def rect(x=0, y=0, width=0, height=0):
    return _Rect(x, y, width, height)


for _name in __all__:
    setattr(_builtins, _name, globals()[_name])
