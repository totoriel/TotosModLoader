//! The game's objects and classes.

use std::fmt;
use std::rc::Rc;

use crate::events;
use crate::ffi::{self, Op};
use crate::math::Vec3;
use crate::value::{Args, Error, FromValue, IntoValue, Value, ok};

/// One of the game's objects: a game object, a component, a list, a C# struct… Read and
/// change its fields and properties with [`get`](Obj::get) and [`set`](Obj::set), and
/// call its methods with [`call`](Obj::call), private ones included.
///
/// Cloning one is cheap: the clones are the same object.
#[derive(Clone)]
pub struct Obj(Rc<Handle>);

/// The game's number for an object the mod holds; the game forgets it once dropped.
struct Handle(u32);

impl Drop for Handle {
    fn drop(&mut self) {
        ffi::release(self.0);
    }
}

impl Obj {
    pub(crate) fn from_handle(handle: u32) -> Self {
        Self(Rc::new(Handle(handle)))
    }

    pub(crate) fn handle(&self) -> u32 {
        self.0.0
    }

    fn op<T: FromValue>(&self, op: Op, rest: Vec<Value>) -> Result<T, Error> {
        let mut args = Vec::with_capacity(rest.len() + 1);
        args.push(Value::Obj(self.clone()));
        args.extend(rest);
        ffi::op(op, &args)?.try_to()
    }

    /// A field or property, as a Rust type: `let hp: i32 = hero.get("health");`.
    /// Private ones too. Panics if there's none by that name or it isn't that type.
    #[track_caller]
    pub fn get<T: FromValue>(&self, name: &str) -> T {
        ok(self.try_get(name))
    }

    /// [`get`](Obj::get), saying why it didn't work instead of panicking.
    pub fn try_get<T: FromValue>(&self, name: &str) -> Result<T, Error> {
        self.op(Op::Get, vec![name.into_value()])
    }

    /// Changes a field or property: `hero.set("health", 5)`. Private ones too.
    #[track_caller]
    pub fn set(&self, name: &str, value: impl IntoValue) {
        ok(self.try_set(name, value))
    }

    /// [`set`](Obj::set), saying why it didn't work instead of panicking.
    pub fn try_set(&self, name: &str, value: impl IntoValue) -> Result<(), Error> {
        self.op(Op::Set, vec![name.into_value(), value.into_value()])
    }

    /// Calls a method with arguments (`()` for none, one value, or a tuple):
    /// `obj.call("SetActive", false)`. Private ones too. Returns what it returns; turn it
    /// into a Rust type with `.to()`: `let n: i32 = list.call("IndexOf", item).to();`.
    ///
    /// A method with `ref` or `out` parameters returns a list: what it returned, then
    /// those parameters' values.
    #[track_caller]
    pub fn call(&self, name: &str, args: impl Args) -> Value {
        ok(self.try_call(name, args))
    }

    /// [`call`](Obj::call), saying why it didn't work instead of panicking.
    pub fn try_call(&self, name: &str, args: impl Args) -> Result<Value, Error> {
        self.op(
            Op::Call,
            vec![name.into_value(), Value::List(args.into_args())],
        )
    }

    /// An item of an array, list or dictionary: `list.item(0)`, `table.item("key")`.
    #[track_caller]
    pub fn item(&self, key: impl IntoValue) -> Value {
        ok(self.op(Op::Index, vec![key.into_value()]))
    }

    /// Changes an item of an array, list or dictionary.
    #[track_caller]
    pub fn set_item(&self, key: impl IntoValue, value: impl IntoValue) {
        ok(self.op::<()>(Op::SetIndex, vec![key.into_value(), value.into_value()]))
    }

    /// How many items an array, list, dictionary or text has.
    #[track_caller]
    pub fn len(&self) -> usize {
        ok(self.op(Op::Len, Vec::new()))
    }

    /// Whether [`len`](Obj::len) is 0.
    #[track_caller]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Everything C# could loop over in it (`foreach`): a list's items, a transform's
    /// children…
    #[track_caller]
    pub fn items(&self) -> Vec<Value> {
        ok(self.op(Op::Items, Vec::new()))
    }

    /// Its class's name: "HeroController", "GameObject"…
    pub fn class_name(&self) -> String {
        self.op(Op::TypeName, Vec::new())
            .unwrap_or_else(|_| "object".to_owned())
    }

    /// Its class (for its static members, or to compare).
    #[track_caller]
    pub fn class(&self) -> crate::Class {
        ok(self.op(Op::ClassOf, Vec::new()))
    }

    /// Whether it's of that class, or of one that comes from it: `obj.is("Component")`.
    pub fn is(&self, class: &str) -> bool {
        self.op(Op::Is, vec![class.into_value()]).unwrap_or(false)
    }

    /// Runs `f` each time the C# event called `event` fires (`listen` is for the game's
    /// Unity events, like a button's `onClick`). It gets the event's arguments.
    #[track_caller]
    pub fn listen(&self, event: &str, f: impl FnMut(&[Value]) + 'static) {
        let f = events::handler(f);
        ok(ffi::op(
            Op::Listen,
            &[Value::Obj(self.clone()), event.into_value(), Value::Func(f)],
        )
        .map(drop));
    }

    // --- Game objects (these also work on a component, for its game object) ---

    /// The game object itself (for a component, the one it's on).
    #[track_caller]
    pub fn game_object(&self) -> Obj {
        ok(self.op(Op::GameObject, Vec::new()))
    }

    /// Its name.
    #[track_caller]
    pub fn name(&self) -> String {
        self.get("name")
    }

    /// Renames it.
    #[track_caller]
    pub fn set_name(&self, name: &str) {
        self.set("name", name);
    }

    /// Whether its game object is switched on (`activeSelf`).
    #[track_caller]
    pub fn active(&self) -> bool {
        self.game_object().get("activeSelf")
    }

    /// Switches its game object on or off.
    #[track_caller]
    pub fn set_active(&self, on: bool) {
        self.game_object().call("SetActive", on);
    }

    /// Its transform: where it is, how it's turned and scaled, and its parent.
    #[track_caller]
    pub fn transform(&self) -> Obj {
        self.get("transform")
    }

    /// Where it is in the world.
    #[track_caller]
    pub fn position(&self) -> Vec3 {
        self.transform().get("position")
    }

    /// Moves it.
    #[track_caller]
    pub fn set_position(&self, position: Vec3) {
        self.transform().set("position", position);
    }

    /// Its first component of a class (short or full name): `obj.component("Text")`.
    #[track_caller]
    pub fn component(&self, class: &str) -> Option<Obj> {
        self.component_at(class, 0)
    }

    /// Its n-th component of a class (0 is the first).
    #[track_caller]
    pub fn component_at(&self, class: &str, index: usize) -> Option<Obj> {
        ok(self.op(Op::Component, vec![class.into_value(), index.into_value()]))
    }

    /// Adds a component and returns it: `obj.add_component("Image")`.
    #[track_caller]
    pub fn add_component(&self, class: &str) -> Obj {
        ok(self.op(Op::AddComponent, vec![class.into_value()]))
    }

    /// A child (or a child's child: "Panel/Title"), if it has one by that name.
    #[track_caller]
    pub fn child(&self, path: &str) -> Option<Obj> {
        ok(self.op(Op::Child, vec![path.into_value()]))
    }

    /// Its children (game objects), in order.
    #[track_caller]
    pub fn children(&self) -> Vec<Obj> {
        ok(self.op(Op::Children, Vec::new()))
    }

    /// The game object it's in, if any.
    #[track_caller]
    pub fn parent(&self) -> Option<Obj> {
        let parent: Option<Obj> = self.transform().get("parent");
        parent.map(|p| p.game_object())
    }

    /// Destroys it (a game object, or a component).
    #[track_caller]
    pub fn destroy(&self) {
        ok(self.op::<()>(Op::Destroy, Vec::new()));
    }
}

impl PartialEq for Obj {
    /// The same object (or equal, for values like numbers in boxes).
    fn eq(&self, other: &Self) -> bool {
        self.handle() == other.handle()
            || ffi::op(
                Op::Same,
                &[Value::Obj(self.clone()), Value::Obj(other.clone())],
            )
            .and_then(Value::try_to)
            .unwrap_or(false)
    }
}

impl fmt::Display for Obj {
    /// What C#'s `ToString()` says: an enum's name, "Hornet (GameObject)"…
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text: String = self
            .op(Op::Text, Vec::new())
            .unwrap_or_else(|_| "(an object)".to_owned());
        f.write_str(&text)
    }
}

impl fmt::Debug for Obj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Obj({self})")
    }
}

/// A class of the game or of Unity, for its static fields, properties and methods, and
/// to make new objects: `class("Time").set("timeScale", 0.5)`. Get one with
/// [`class`](crate::class).
#[derive(Clone)]
pub struct Class(Obj);

impl Class {
    pub(crate) fn from_obj(obj: Obj) -> Self {
        Self(obj)
    }

    pub(crate) fn obj(&self) -> &Obj {
        &self.0
    }

    fn op<T: FromValue>(&self, op: Op, rest: Vec<Value>) -> Result<T, Error> {
        let mut args = Vec::with_capacity(rest.len() + 1);
        args.push(Value::Class(self.clone()));
        args.extend(rest);
        ffi::op(op, &args)?.try_to()
    }

    /// Its full name: "UnityEngine.Time".
    pub fn name(&self) -> String {
        self.op(Op::ClassName, Vec::new()).unwrap_or_default()
    }

    /// A static field or property: `let paused: f32 = class("Time").get("timeScale");`.
    #[track_caller]
    pub fn get<T: FromValue>(&self, name: &str) -> T {
        ok(self.try_get(name))
    }

    /// [`get`](Class::get), saying why it didn't work instead of panicking.
    pub fn try_get<T: FromValue>(&self, name: &str) -> Result<T, Error> {
        self.op(Op::Get, vec![name.into_value()])
    }

    /// Changes a static field or property.
    #[track_caller]
    pub fn set(&self, name: &str, value: impl IntoValue) {
        ok(self.try_set(name, value))
    }

    /// [`set`](Class::set), saying why it didn't work instead of panicking.
    pub fn try_set(&self, name: &str, value: impl IntoValue) -> Result<(), Error> {
        self.op(Op::Set, vec![name.into_value(), value.into_value()])
    }

    /// Calls a static method: `class("GameObject").call("Find", "Hero")`.
    #[track_caller]
    pub fn call(&self, name: &str, args: impl Args) -> Value {
        ok(self.try_call(name, args))
    }

    /// [`call`](Class::call), saying why it didn't work instead of panicking.
    pub fn try_call(&self, name: &str, args: impl Args) -> Result<Value, Error> {
        self.op(
            Op::Call,
            vec![name.into_value(), Value::List(args.into_args())],
        )
    }

    /// Makes a new object of this class with the arguments its constructor takes:
    /// `class("GameObject").new("My object")`.
    #[track_caller]
    #[allow(clippy::new_ret_no_self)] // An object of the class, not another class.
    pub fn new(&self, args: impl Args) -> Obj {
        ok(self.try_new(args))
    }

    /// [`new`](Class::new), saying why it didn't work instead of panicking.
    pub fn try_new(&self, args: impl Args) -> Result<Obj, Error> {
        self.op(Op::New, vec![Value::List(args.into_args())])
    }

    /// Runs `f` each time this class's static C# event called `event` fires.
    #[track_caller]
    pub fn listen(&self, event: &str, f: impl FnMut(&[Value]) + 'static) {
        let f = events::handler(f);
        ok(ffi::op(
            Op::Listen,
            &[
                Value::Class(self.clone()),
                event.into_value(),
                Value::Func(f),
            ],
        )
        .map(drop));
    }
}

impl PartialEq for Class {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

impl fmt::Debug for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Class({})", self.name())
    }
}
