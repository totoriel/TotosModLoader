//! Changing the game's code: functions that run before or after its methods.

use crate::ffi::{self, Op};
use crate::obj::Obj;
use crate::value::{FromValue, IntoValue, Value, func_of, ok};

/// A call to one of the game's methods, as a [`before`] or [`after`] function sees it.
pub struct Hook {
    this: Option<Obj>,
    args: Vec<Value>,
    changed: Vec<bool>,
    result: Value,
    after: bool,
    skip: bool,
    has_result: bool,
}

impl Hook {
    /// The object the method runs on (`None` for a static method).
    pub fn this(&self) -> Option<&Obj> {
        self.this.as_ref()
    }

    /// Argument `i` (from 0), as a Rust type: `let amount: i32 = hook.arg(1);`.
    #[track_caller]
    pub fn arg<T: FromValue>(&self, i: usize) -> T {
        match self.args.get(i) {
            Some(value) => value.clone().to(),
            None => panic!(
                "The method has {} arguments, so there's no argument {i}.",
                self.args.len()
            ),
        }
    }

    /// All the arguments.
    pub fn args(&self) -> &[Value] {
        &self.args
    }

    /// Changes argument `i`. In [`before`], the method gets the new value. In [`after`],
    /// it's for `ref` and `out` arguments: the caller gets the new value.
    #[track_caller]
    pub fn set_arg(&mut self, i: usize, value: impl IntoValue) {
        if i >= self.args.len() {
            panic!(
                "The method has {} arguments, so there's no argument {i}.",
                self.args.len()
            );
        }
        self.args[i] = value.into_value();
        self.changed[i] = true;
    }

    /// In [`before`]: don't run the game's method (nor later hooks on it). It returns
    /// its type's default (0, null…) unless you [`set_result`](Hook::set_result).
    pub fn skip(&mut self) {
        self.skip = true;
    }

    /// In [`after`]: what the method returned.
    #[track_caller]
    pub fn result<T: FromValue>(&self) -> T {
        self.result.clone().to()
    }

    /// Gives the method's caller this result instead. In [`before`], the game's method
    /// is then skipped.
    pub fn set_result(&mut self, value: impl IntoValue) {
        self.result = value.into_value();
        self.has_result = true;
        if !self.after {
            self.skip = true;
        }
    }

    /// Whether it runs after the method.
    pub fn is_after(&self) -> bool {
        self.after
    }
}

fn hook(target: &str, after: bool, mut f: impl FnMut(&mut Hook) + 'static) {
    let func = func_of(move |args| {
        let mut args = args.into_iter();
        let this = args
            .next()
            .and_then(|v| v.try_to::<Option<Obj>>().ok().flatten());
        let call_args = match args.next() {
            Some(Value::List(items)) => items,
            _ => Vec::new(),
        };
        let result = args.next().unwrap_or_default();
        let mut hook = Hook {
            this,
            changed: vec![false; call_args.len()],
            args: call_args,
            result,
            after,
            skip: false,
            has_result: false,
        };
        f(&mut hook);
        let changed = hook
            .changed
            .iter()
            .enumerate()
            .filter(|(_, changed)| **changed)
            .map(|(i, _)| Value::List(vec![Value::Int(i as i64), hook.args[i].clone()]))
            .collect();
        Value::List(vec![
            Value::Bool(hook.skip),
            Value::Bool(hook.has_result),
            if hook.has_result {
                hook.result
            } else {
                Value::Null
            },
            Value::List(changed),
        ])
    });
    ok(ffi::op(
        Op::Hook,
        &[target.into_value(), Value::Func(func), Value::Bool(after)],
    )
    .map(drop));
}

/// Runs `f` before the game's method `target` ("Class.Method") each time it's called.
/// `f` can read and change the arguments, or skip the method. Every method with that
/// name is hooked (all its overloads); `"Class.new"` hooks its constructors, and a
/// property's code is `"Class.get_Name"` and `"Class.set_Name"`.
///
/// ```no_run
/// # use toto::*;
/// // Hornet takes no damage.
/// before("HeroController.TakeDamage", |hook| hook.skip());
/// ```
#[track_caller]
pub fn before(target: &str, f: impl FnMut(&mut Hook) + 'static) {
    hook(target, false, f);
}

/// Runs `f` after the game's method `target` each time it's called. `f` can read and
/// change its result.
///
/// ```no_run
/// # use toto::*;
/// // Every geo counts twice.
/// after("PlayerData.GetInt", |hook| {
///     if hook.arg::<String>(0) == "geo" {
///         let geo: i32 = hook.result();
///         hook.set_result(geo * 2);
///     }
/// });
/// ```
#[track_caller]
pub fn after(target: &str, f: impl FnMut(&mut Hook) + 'static) {
    hook(target, true, f);
}
