//! Values that go between the mod and the game, and how Rust's types become them and
//! come from them.

use std::fmt;

use crate::events;
use crate::ffi::{self, Op};
use crate::math::{Color, Quat, Rect, Vec2, Vec3, Vec4};
use crate::obj::{Class, Obj};

/// A value from the game or for it: a number, text, one of the game's objects…
///
/// Turn one into a Rust type with [`Value::to`] (`let hp: i32 = value.to();`); most of
/// the API does that for you (`hero.get::<i32>("health")`).
#[derive(Clone, Debug, Default)]
pub enum Value {
    /// C#'s `null` (and "nothing", for methods that return nothing).
    #[default]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A whole number (any of C#'s integer types).
    Int(i64),
    /// A number with a fraction (`float` or `double` in C#).
    Float(f64),
    /// Text.
    Str(String),
    /// One of the game's objects (anything that isn't one of the other kinds).
    Obj(Obj),
    /// A class, for its static fields and methods.
    Class(Class),
    /// Unity's `Vector2`.
    Vec2(Vec2),
    /// Unity's `Vector3`.
    Vec3(Vec3),
    /// Unity's `Vector4`.
    Vec4(Vec4),
    /// Unity's `Color`.
    Color(Color),
    /// Unity's `Quaternion` (a rotation).
    Quat(Quat),
    /// Unity's `Rect`.
    Rect(Rect),
    /// Several values: becomes a C# array or list.
    List(Vec<Value>),
    /// Bytes: becomes a C# `byte[]`.
    Bytes(Vec<u8>),
    /// A function of the mod, for C# code that wants one (a delegate). See [`crate::func`].
    Func(Func),
}

/// A function of the mod that the game can call (made with [`crate::func`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Func(pub(crate) u32);

/// Why something the mod asked of the game didn't work, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// The explanation.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Panics with the error's message, blaming the caller's line.
#[track_caller]
pub(crate) fn ok<T>(result: Result<T, Error>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{error}"),
    }
}

impl Value {
    /// This value as a Rust type: `let hp: i32 = value.to();`. Panics if it isn't one
    /// (`try_to` says so instead).
    #[track_caller]
    pub fn to<T: FromValue>(self) -> T {
        ok(T::from_value(self))
    }

    /// This value as a Rust type, or why it isn't one.
    pub fn try_to<T: FromValue>(self) -> Result<T, Error> {
        T::from_value(self)
    }

    /// Whether it's C#'s `null` (a destroyed object of the game counts).
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The object, if it is one.
    pub fn as_obj(&self) -> Option<&Obj> {
        match self {
            Value::Obj(obj) => Some(obj),
            _ => None,
        }
    }

    /// A few words saying what it is, for error messages.
    pub fn describe(&self) -> String {
        match self {
            Value::Null => "null".to_owned(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => f.to_string(),
            Value::Str(s) if s.chars().count() > 40 => {
                format!("text \"{}…\"", s.chars().take(40).collect::<String>())
            }
            Value::Str(s) => format!("text \"{s}\""),
            Value::Obj(obj) => format!("a {}", obj.class_name()),
            Value::Class(class) => format!("class {}", class.name()),
            Value::Vec2(v) => format!("{v:?}"),
            Value::Vec3(v) => format!("{v:?}"),
            Value::Vec4(v) => format!("{v:?}"),
            Value::Color(c) => format!("{c:?}"),
            Value::Quat(q) => format!("{q:?}"),
            Value::Rect(r) => format!("{r:?}"),
            Value::List(items) => format!("a list of {}", items.len()),
            Value::Bytes(bytes) => format!("{} bytes", bytes.len()),
            Value::Func(_) => "a function".to_owned(),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Str(s) => f.write_str(s),
            Value::Obj(obj) => write!(f, "{obj}"),
            Value::List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            other => f.write_str(&other.describe()),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Int(a), Value::Float(b)) | (Value::Float(b), Value::Int(a)) => *a as f64 == *b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Obj(a), Value::Obj(b)) => a == b,
            (Value::Class(a), Value::Class(b)) => a == b,
            (Value::Vec2(a), Value::Vec2(b)) => a == b,
            (Value::Vec3(a), Value::Vec3(b)) => a == b,
            (Value::Vec4(a), Value::Vec4(b)) => a == b,
            (Value::Color(a), Value::Color(b)) => a == b,
            (Value::Quat(a), Value::Quat(b)) => a == b,
            (Value::Rect(a), Value::Rect(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            (Value::Func(a), Value::Func(b)) => a == b,
            _ => false,
        }
    }
}

// --- Rust types from values ---

/// Rust types a [`Value`] can turn into: numbers, `bool`, `String`, [`Obj`], Unity's
/// values, `Option<T>` (null is `None`), `Vec<T>` (from arrays, lists and anything C#
/// can loop over), and `()` (anything, ignored).
pub trait FromValue: Sized {
    /// The value as this type, or why it isn't one. (Use `value.to()` or `value.try_to()`.)
    #[doc(hidden)]
    fn from_value(value: Value) -> Result<Self, Error>;
}

fn expected<T>(what: &str, value: &Value) -> Result<T, Error> {
    Err(Error::new(format!(
        "Expected {what}, got {}.",
        value.describe()
    )))
}

impl FromValue for Value {
    fn from_value(value: Value) -> Result<Self, Error> {
        Ok(value)
    }
}

impl FromValue for () {
    fn from_value(_: Value) -> Result<Self, Error> {
        Ok(())
    }
}

impl FromValue for bool {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Bool(b) => Ok(b),
            other => expected("true or false", &other),
        }
    }
}

/// A whole number from a value: enums of the game count (their number).
fn whole(value: Value) -> Result<i64, Error> {
    match value {
        Value::Int(i) => Ok(i),
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e18 => Ok(f as i64),
        Value::Float(f) => Err(Error::new(format!(
            "Expected a whole number, got {f}: use f32 or f64 for it."
        ))),
        Value::Obj(obj) => whole(ffi::op(Op::Number, &[Value::Obj(obj)])?),
        other => expected("a whole number", &other),
    }
}

macro_rules! from_integer {
    ($($t:ty),*) => {$(
        impl FromValue for $t {
            fn from_value(value: Value) -> Result<Self, Error> {
                let n = whole(value)?;
                <$t>::try_from(n).map_err(|_| {
                    Error::new(format!("{n} doesn't fit in {}.", stringify!($t)))
                })
            }
        }
    )*};
}
from_integer!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

fn number(value: Value) -> Result<f64, Error> {
    match value {
        Value::Int(i) => Ok(i as f64),
        Value::Float(f) => Ok(f),
        Value::Obj(obj) => number(ffi::op(Op::Number, &[Value::Obj(obj)])?),
        other => expected("a number", &other),
    }
}

impl FromValue for f64 {
    fn from_value(value: Value) -> Result<Self, Error> {
        number(value)
    }
}

impl FromValue for f32 {
    fn from_value(value: Value) -> Result<Self, Error> {
        number(value).map(|f| f as f32)
    }
}

impl FromValue for String {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Str(s) => Ok(s),
            // An enum's name, or whatever the object says it is.
            Value::Obj(obj) => Ok(obj.to_string()),
            Value::Class(class) => Ok(class.name()),
            other => expected("text", &other),
        }
    }
}

impl FromValue for Obj {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Obj(obj) => Ok(obj),
            Value::Class(class) => Ok(class.obj().clone()),
            Value::Null => Err(Error::new(
                "Got null (nothing there). Ask for an Option<Obj> where that can happen.",
            )),
            other => expected("one of the game's objects", &other),
        }
    }
}

impl FromValue for Class {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Class(class) => Ok(class),
            Value::Obj(obj) => ffi::op(Op::AsClass, &[Value::Obj(obj)])?.try_to(),
            other => expected("a class", &other),
        }
    }
}

impl FromValue for Func {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Func(f) => Ok(f),
            other => expected("a function", &other),
        }
    }
}

impl<T: FromValue> FromValue for Option<T> {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Null => Ok(None),
            other => T::from_value(other).map(Some),
        }
    }
}

impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::List(items) => items.into_iter().map(T::from_value).collect(),
            Value::Bytes(bytes) => bytes
                .into_iter()
                .map(|b| T::from_value(Value::Int(b.into())))
                .collect(),
            Value::Obj(obj) => Vec::<T>::from_value(ffi::op(Op::Items, &[Value::Obj(obj)])?),
            other => expected("a list", &other),
        }
    }
}

macro_rules! from_struct {
    ($($t:ident),*) => {$(
        impl FromValue for $t {
            fn from_value(value: Value) -> Result<Self, Error> {
                match value {
                    Value::$t(v) => Ok(v),
                    other => expected(concat!("a ", stringify!($t)), &other),
                }
            }
        }
    )*};
}
from_struct!(Vec4, Color, Quat, Rect);

impl FromValue for Vec2 {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Vec2(v) => Ok(v),
            Value::Vec3(v) => Ok(Vec2::new(v.x, v.y)),
            other => expected("a Vec2", &other),
        }
    }
}

impl FromValue for Vec3 {
    fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Vec3(v) => Ok(v),
            Value::Vec2(v) => Ok(Vec3::new(v.x, v.y, 0.0)),
            other => expected("a Vec3", &other),
        }
    }
}

// --- Values from Rust types ---

/// Rust types that become a [`Value`]: numbers, `bool`, text, [`Obj`], Unity's values,
/// `Option<T>` (`None` is null), `Vec<T>` and arrays (a C# array or list), [`Func`].
pub trait IntoValue {
    /// The value.
    #[doc(hidden)]
    fn into_value(self) -> Value;
}

impl IntoValue for Value {
    fn into_value(self) -> Value {
        self
    }
}

impl IntoValue for &Value {
    fn into_value(self) -> Value {
        self.clone()
    }
}

impl IntoValue for bool {
    fn into_value(self) -> Value {
        Value::Bool(self)
    }
}

macro_rules! into_integer {
    ($($t:ty),*) => {$(
        impl IntoValue for $t {
            fn into_value(self) -> Value {
                Value::Int(self as i64)
            }
        }
    )*};
}
into_integer!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl IntoValue for f32 {
    fn into_value(self) -> Value {
        Value::Float(self.into())
    }
}

impl IntoValue for f64 {
    fn into_value(self) -> Value {
        Value::Float(self)
    }
}

impl IntoValue for char {
    fn into_value(self) -> Value {
        Value::Str(self.to_string())
    }
}

impl IntoValue for &str {
    fn into_value(self) -> Value {
        Value::Str(self.to_owned())
    }
}

impl IntoValue for String {
    fn into_value(self) -> Value {
        Value::Str(self)
    }
}

impl IntoValue for &String {
    fn into_value(self) -> Value {
        Value::Str(self.clone())
    }
}

impl IntoValue for Obj {
    fn into_value(self) -> Value {
        Value::Obj(self)
    }
}

impl IntoValue for &Obj {
    fn into_value(self) -> Value {
        Value::Obj(self.clone())
    }
}

impl IntoValue for Class {
    fn into_value(self) -> Value {
        Value::Class(self)
    }
}

impl IntoValue for &Class {
    fn into_value(self) -> Value {
        Value::Class(self.clone())
    }
}

impl IntoValue for Func {
    fn into_value(self) -> Value {
        Value::Func(self)
    }
}

macro_rules! into_struct {
    ($($t:ident),*) => {$(
        impl IntoValue for $t {
            fn into_value(self) -> Value {
                Value::$t(self)
            }
        }
    )*};
}
into_struct!(Vec2, Vec3, Vec4, Color, Quat, Rect);

impl<T: IntoValue> IntoValue for Option<T> {
    fn into_value(self) -> Value {
        self.map_or(Value::Null, IntoValue::into_value)
    }
}

impl<T: IntoValue> IntoValue for Vec<T> {
    fn into_value(self) -> Value {
        Value::List(self.into_iter().map(IntoValue::into_value).collect())
    }
}

impl<T: IntoValue + Clone> IntoValue for &[T] {
    fn into_value(self) -> Value {
        Value::List(self.iter().cloned().map(IntoValue::into_value).collect())
    }
}

impl<T: IntoValue, const N: usize> IntoValue for [T; N] {
    fn into_value(self) -> Value {
        Value::List(self.into_iter().map(IntoValue::into_value).collect())
    }
}

/// The arguments of a call: `()` for none, one value, or a tuple of them
/// (`obj.call("SetPositionAndRotation", (position, rotation))`). A `Vec` or an array is
/// one argument (a C# array).
pub trait Args {
    /// The values.
    #[doc(hidden)]
    fn into_args(self) -> Vec<Value>;
}

impl Args for () {
    fn into_args(self) -> Vec<Value> {
        Vec::new()
    }
}

impl<T: IntoValue> Args for T {
    fn into_args(self) -> Vec<Value> {
        vec![self.into_value()]
    }
}

macro_rules! tuple_args {
    ($($name:ident),+) => {
        impl<$($name: IntoValue),+> Args for ($($name,)+) {
            #[allow(non_snake_case)]
            fn into_args(self) -> Vec<Value> {
                let ($($name,)+) = self;
                vec![$($name.into_value()),+]
            }
        }
    };
}
tuple_args!(A);
tuple_args!(A, B);
tuple_args!(A, B, C);
tuple_args!(A, B, C, D);
tuple_args!(A, B, C, D, E);
tuple_args!(A, B, C, D, E, F);
tuple_args!(A, B, C, D, E, F, G);
tuple_args!(A, B, C, D, E, F, G, H);
tuple_args!(A, B, C, D, E, F, G, H, I);
tuple_args!(A, B, C, D, E, F, G, H, I, J);

/// What a function given to the game may return: nothing, or a value.
pub trait Returns {
    /// The value it gives the game.
    #[doc(hidden)]
    fn into_return(self) -> Value;
}

impl Returns for () {
    fn into_return(self) -> Value {
        Value::Null
    }
}

impl<T: IntoValue> Returns for T {
    fn into_return(self) -> Value {
        self.into_value()
    }
}

// --- The encoding (keep in step with rust/Wire.cs) ---

const NULL: u8 = 0;
const BOOL: u8 = 1;
const INT: u8 = 2;
const FLOAT: u8 = 3;
const STR: u8 = 4;
const OBJ: u8 = 5;
const CLASS: u8 = 6;
const VEC2: u8 = 7;
const VEC3: u8 = 8;
const VEC4: u8 = 9;
const COLOR: u8 = 10;
const QUAT: u8 = 11;
const RECT: u8 = 12;
const LIST: u8 = 13;
const BYTES: u8 = 14;
const FUNC: u8 = 15;

pub(crate) fn encode_list(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 * values.len() + 4);
    out.extend((values.len() as u32).to_le_bytes());
    for value in values {
        encode_into(&mut out, value);
    }
    out
}

fn floats(out: &mut Vec<u8>, tag: u8, values: &[f32]) {
    out.push(tag);
    for f in values {
        out.extend(f.to_le_bytes());
    }
}

pub(crate) fn encode_into(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Null => out.push(NULL),
        Value::Bool(b) => out.extend([BOOL, u8::from(*b)]),
        Value::Int(i) => {
            out.push(INT);
            out.extend(i.to_le_bytes());
        }
        Value::Float(f) => {
            out.push(FLOAT);
            out.extend(f.to_le_bytes());
        }
        Value::Str(s) => {
            out.push(STR);
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s.as_bytes());
        }
        Value::Obj(obj) => {
            out.push(OBJ);
            out.extend(obj.handle().to_le_bytes());
        }
        Value::Class(class) => {
            out.push(CLASS);
            out.extend(class.obj().handle().to_le_bytes());
        }
        Value::Vec2(v) => floats(out, VEC2, &[v.x, v.y]),
        Value::Vec3(v) => floats(out, VEC3, &[v.x, v.y, v.z]),
        Value::Vec4(v) => floats(out, VEC4, &[v.x, v.y, v.z, v.w]),
        Value::Color(c) => floats(out, COLOR, &[c.r, c.g, c.b, c.a]),
        Value::Quat(q) => floats(out, QUAT, &[q.x, q.y, q.z, q.w]),
        Value::Rect(r) => floats(out, RECT, &[r.x, r.y, r.width, r.height]),
        Value::List(items) => {
            out.push(LIST);
            out.extend((items.len() as u32).to_le_bytes());
            for item in items {
                encode_into(out, item);
            }
        }
        Value::Bytes(bytes) => {
            out.push(BYTES);
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
        }
        Value::Func(f) => {
            out.push(FUNC);
            out.extend(f.0.to_le_bytes());
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&end| end <= self.bytes.len());
        let end = end.ok_or_else(|| Error::new("The game sent a damaged value."))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().unwrap_or_default(),
        ))
    }

    fn f32s<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        let mut out = [0.0; N];
        for f in &mut out {
            *f = f32::from_le_bytes(self.take(4)?.try_into().unwrap_or_default());
        }
        Ok(out)
    }

    fn value(&mut self) -> Result<Value, Error> {
        Ok(match self.u8()? {
            NULL => Value::Null,
            BOOL => Value::Bool(self.u8()? != 0),
            INT => Value::Int(i64::from_le_bytes(
                self.take(8)?.try_into().unwrap_or_default(),
            )),
            FLOAT => Value::Float(f64::from_le_bytes(
                self.take(8)?.try_into().unwrap_or_default(),
            )),
            STR => {
                let len = self.u32()? as usize;
                Value::Str(String::from_utf8_lossy(self.take(len)?).into_owned())
            }
            OBJ => Value::Obj(Obj::from_handle(self.u32()?)),
            CLASS => Value::Class(Class::from_obj(Obj::from_handle(self.u32()?))),
            VEC2 => {
                let [x, y] = self.f32s()?;
                Value::Vec2(Vec2::new(x, y))
            }
            VEC3 => {
                let [x, y, z] = self.f32s()?;
                Value::Vec3(Vec3::new(x, y, z))
            }
            VEC4 => {
                let [x, y, z, w] = self.f32s()?;
                Value::Vec4(Vec4::new(x, y, z, w))
            }
            COLOR => {
                let [r, g, b, a] = self.f32s()?;
                Value::Color(Color::new(r, g, b, a))
            }
            QUAT => {
                let [x, y, z, w] = self.f32s()?;
                Value::Quat(Quat { x, y, z, w })
            }
            RECT => {
                let [x, y, width, height] = self.f32s()?;
                Value::Rect(Rect::new(x, y, width, height))
            }
            LIST => {
                let count = self.u32()? as usize;
                let mut items = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    items.push(self.value()?);
                }
                Value::List(items)
            }
            BYTES => {
                let len = self.u32()? as usize;
                Value::Bytes(self.take(len)?.to_vec())
            }
            FUNC => Value::Func(Func(self.u32()?)),
            other => {
                return Err(Error::new(format!(
                    "The game sent a value of an unknown kind ({other}): is the Rust runtime newer than this mod's toto crate?"
                )));
            }
        })
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Value, Error> {
    Reader { bytes, at: 0 }.value()
}

pub(crate) fn decode_list(bytes: &[u8]) -> Result<Vec<Value>, Error> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = Reader { bytes, at: 0 };
    let count = reader.u32()? as usize;
    let mut out = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        out.push(reader.value()?);
    }
    Ok(out)
}

// So a closure given to the game can be called (see events.rs).
pub(crate) fn func_of(f: impl FnMut(Vec<Value>) -> Value + 'static) -> Func {
    Func(events::register(f))
}
