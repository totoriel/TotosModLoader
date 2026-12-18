//! The bridge to the runtime. Three functions come from the game: `op` runs one of the
//! operations below with encoded arguments and leaves its encoded answer waiting, `take`
//! copies the waiting bytes into the mod's memory, and `release` lets the game forget
//! objects the mod no longer holds. The game calls the mod through the functions
//! [`crate::entry!`] exports.

use std::cell::RefCell;

use crate::value::{self, Error, Value};

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "toto")]
unsafe extern "C" {
    #[link_name = "op"]
    fn host_op(code: u32, ptr: *const u8, len: usize) -> i32;
    #[link_name = "take"]
    fn host_take(ptr: *mut u8);
    #[link_name = "release"]
    fn host_release(ptr: *const u32, count: usize);
}

// Outside the game (tests, documentation), there's no game to ask.
#[cfg(not(target_arch = "wasm32"))]
unsafe fn host_op(_code: u32, _ptr: *const u8, _len: usize) -> i32 {
    panic!("toto only works inside the game: build the mod for wasm32-unknown-unknown")
}
#[cfg(not(target_arch = "wasm32"))]
unsafe fn host_take(_ptr: *mut u8) {}
#[cfg(not(target_arch = "wasm32"))]
unsafe fn host_release(_ptr: *const u32, _count: usize) {}

/// What the game can do for the mod. Keep in step with rust/Ops.cs.
#[derive(Clone, Copy)]
#[repr(u32)]
pub(crate) enum Op {
    Log = 1,
    Panic = 2,
    ModInfo = 3,
    Find = 4,
    Class = 5,
    Get = 6,
    Set = 7,
    Call = 8,
    New = 9,
    Index = 10,
    SetIndex = 11,
    Len = 12,
    Items = 13,
    Text = 14,
    Number = 15,
    TypeName = 16,
    Is = 17,
    Same = 18,
    AsClass = 19,
    Listen = 20,
    Component = 21,
    AddComponent = 22,
    GameObject = 23,
    Child = 24,
    Children = 25,
    Destroy = 26,
    Make = 27,
    Asset = 28,
    OnScene = 29,
    OnKey = 30,
    Watch = 31,
    Hook = 32,
    Setting = 33,
    ReadFile = 34,
    WriteFile = 35,
    Random = 36,
    Scene = 37,
    Key = 38,
    ClassName = 39,
    ClassOf = 40,
}

thread_local! {
    /// Objects the mod let go of, for the game to forget at the next chance (not right
    /// away: a value being handed back to the game may still name them).
    static RELEASED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// The answer to the game's last call, kept until the next one.
    static ANSWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn release(handle: u32) {
    let _ = RELEASED.try_with(|list| list.borrow_mut().push(handle));
}

/// Called whenever the game calls the mod: the game has read everything the mod
/// handed it before, so objects let go of since then can go.
pub(crate) fn begin() {
    let handles = RELEASED.with(|list| std::mem::take(&mut *list.borrow_mut()));
    if !handles.is_empty() {
        unsafe { host_release(handles.as_ptr(), handles.len()) };
    }
}

/// Runs an operation in the game. Its error is the game's explanation, ready to show.
pub(crate) fn op(code: Op, args: &[Value]) -> Result<Value, Error> {
    let bytes = value::encode_list(args);
    let n = unsafe { host_op(code as u32, bytes.as_ptr(), bytes.len()) };
    let (len, failed) = if n >= 0 {
        (n as usize, false)
    } else {
        ((-(n as i64) - 1) as usize, true)
    };
    let mut answer = vec![0u8; len];
    if len > 0 {
        unsafe { host_take(answer.as_mut_ptr()) };
    }
    if failed {
        Err(Error::new(String::from_utf8_lossy(&answer).into_owned()))
    } else if answer.is_empty() {
        Ok(Value::Null)
    } else {
        value::decode(&answer)
    }
}

/// The arguments of a call from the game, which it left waiting (`len` bytes).
pub(crate) fn arguments(len: u32) -> Result<Vec<Value>, Error> {
    let mut bytes = vec![0u8; len as usize];
    if len > 0 {
        unsafe { host_take(bytes.as_mut_ptr()) };
    }
    value::decode_list(&bytes)
}

/// Hands a value back to the game: where it is in memory (high half) and its length.
pub(crate) fn answer(value: &Value) -> u64 {
    ANSWER.with(|answer| {
        let mut answer = answer.borrow_mut();
        answer.clear();
        value::encode_into(&mut answer, value);
        ((answer.as_ptr() as u64) << 32) | answer.len() as u64
    })
}
