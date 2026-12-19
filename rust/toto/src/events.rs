//! When things happen: every frame, a scene, a key, a timer, an event, an object.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ffi::{self, Op};
use crate::obj::Obj;
use crate::value::{Func, IntoValue, Returns, Value, func_of, ok};

type Callback = Rc<RefCell<Box<dyn FnMut(Vec<Value>) -> Value>>>;
type Update = Rc<RefCell<Box<dyn FnMut(f32)>>>;
type Timer = (f64, Box<dyn FnOnce()>);

thread_local! {
    /// The mod's functions the game can call, by number (from 1).
    static CALLBACKS: RefCell<Vec<Callback>> = const { RefCell::new(Vec::new()) };
    static UPDATES: RefCell<Vec<Update>> = const { RefCell::new(Vec::new()) };
    static TIMERS: RefCell<Vec<Timer>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn register(f: impl FnMut(Vec<Value>) -> Value + 'static) -> u32 {
    CALLBACKS.with(|list| {
        let mut list = list.borrow_mut();
        list.push(Rc::new(RefCell::new(Box::new(f))));
        list.len() as u32
    })
}

/// The game calls function `id` with arguments it left waiting. Answers with the
/// function's value, or `u64::MAX` when the function is already running (a function
/// can't run inside itself: the game then goes on without it).
pub(crate) fn call(id: u32, len: u32) -> u64 {
    let args = ok(ffi::arguments(len));
    let Some(callback) =
        CALLBACKS.with(|list| list.borrow().get(id.wrapping_sub(1) as usize).cloned())
    else {
        return u64::MAX;
    };
    let Ok(mut f) = callback.try_borrow_mut() else {
        return u64::MAX;
    };
    let value = f(args);
    drop(f);
    ffi::answer(&value)
}

/// Each frame: the on_update functions, then the timers that are due.
pub(crate) fn frame(dt: f32) {
    let updates = UPDATES.with(|list| list.borrow().clone());
    for update in updates {
        if let Ok(mut f) = update.try_borrow_mut() {
            f(dt);
        }
    }
    let now = crate::tasks::now();
    let due: Vec<Box<dyn FnOnce()>> = TIMERS.with(|timers| {
        let mut timers = timers.borrow_mut();
        let mut due = Vec::new();
        let mut i = 0;
        while i < timers.len() {
            if timers[i].0 <= now {
                due.push(timers.remove(i).1);
            } else {
                i += 1;
            }
        }
        due
    });
    for f in due {
        f();
    }
}

/// A function for the game's code, which wants one (a C# delegate): give it where C#
/// expects an `Action`, a `UnityAction`, a `Func<…>`… It gets the delegate's arguments
/// and may return a value.
///
/// ```no_run
/// # use toto::*;
/// # let button: Obj = find("Button").unwrap();
/// let on_click: Obj = button.component("Button").unwrap().get("onClick");
/// on_click.call("AddListener", func(|_| log!("Clicked!")));
/// ```
///
/// Prefer [`listen`] for the game's events: it also takes the function away when the
/// mod starts again.
pub fn func<R: Returns>(mut f: impl FnMut(&[Value]) -> R + 'static) -> Func {
    func_of(move |args| f(&args).into_return())
}

pub(crate) fn handler(mut f: impl FnMut(&[Value]) + 'static) -> Func {
    func_of(move |args| {
        f(&args);
        Value::Null
    })
}

/// Runs `f` every frame, with the seconds since the last frame (`dt`, which follows the
/// game's speed: 0 while it's paused).
pub fn on_update(f: impl FnMut(f32) + 'static) {
    UPDATES.with(|list| list.borrow_mut().push(Rc::new(RefCell::new(Box::new(f)))));
}

/// Runs `f` each time a scene (a room, a menu) finishes loading, with its name.
#[track_caller]
pub fn on_scene(mut f: impl FnMut(&str) + 'static) {
    let func = func_of(move |args| {
        if let Some(Value::Str(name)) = args.first() {
            f(name);
        }
        Value::Null
    });
    ok(ffi::op(Op::OnScene, &[Value::Func(func)]).map(drop));
}

/// Runs `f` when a key is pressed: `"F5"`, `"Space"`, `"A"`, `"Alpha1"`, `"LeftShift"`…
/// ([Unity's names](https://docs.unity3d.com/ScriptReference/KeyCode.html)).
#[track_caller]
pub fn on_key(key: &str, mut f: impl FnMut() + 'static) {
    let func = func_of(move |_| {
        f();
        Value::Null
    });
    ok(ffi::op(Op::OnKey, &[key.into_value(), Value::Func(func)]).map(drop));
}

/// Runs `f` once, after that many seconds (real seconds: they pass while the game is
/// paused too).
pub fn later(seconds: f64, f: impl FnOnce() + 'static) {
    let due = crate::tasks::now() + seconds.max(0.0);
    TIMERS.with(|timers| timers.borrow_mut().push((due, Box::new(f))));
}

/// Runs `f` each time one of the game's events fires: a button's `onClick`, a slider's
/// `onValueChanged`… It gets the event's arguments. The function goes away when the
/// mod starts again. (For a C# event, use [`Obj::listen`].)
///
/// ```no_run
/// # use toto::*;
/// let canvas = make("canvas", None, "My menu");
/// let button = make("button", Some(&canvas), "Hello");
/// listen(&button.component("Button").unwrap().get("onClick"), |_| log!("Hello!"));
/// ```
#[track_caller]
pub fn listen(event: &Obj, f: impl FnMut(&[Value]) + 'static) {
    let func = handler(f);
    ok(ffi::op(
        Op::Listen,
        &[Value::Obj(event.clone()), Value::Null, Value::Func(func)],
    )
    .map(drop));
}

fn watch(scene: Option<&str>, path: &str, every: bool, mut f: impl FnMut(Obj) + 'static) {
    let func = func_of(move |args| {
        if let Some(Value::Obj(obj)) = args.into_iter().next() {
            f(obj);
        }
        Value::Null
    });
    ok(ffi::op(
        Op::Watch,
        &[
            scene.into_value(),
            path.into_value(),
            Value::Func(func),
            Value::Bool(every),
        ],
    )
    .map(drop));
}

/// Runs `f` once for each time an object at `path` appears, in any loaded scene. Good
/// for changing something the game makes again and again (a menu, a room's object).
pub fn when(path: &str, f: impl FnMut(Obj) + 'static) {
    watch(None, path, false, f);
}

/// [`when`] for one scene (`"DontDestroyOnLoad"` for objects kept between scenes).
pub fn when_in(scene: &str, path: &str, f: impl FnMut(Obj) + 'static) {
    watch(Some(scene), path, false, f);
}

/// Runs `f` every frame while an object at `path` is there: for values the game keeps
/// changing back.
pub fn every(path: &str, f: impl FnMut(Obj) + 'static) {
    watch(None, path, true, f);
}

/// [`every`] for one scene.
pub fn every_in(scene: &str, path: &str, f: impl FnMut(Obj) + 'static) {
    watch(Some(scene), path, true, f);
}
