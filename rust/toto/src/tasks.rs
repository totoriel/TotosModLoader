//! Things that take a while: `async` blocks that run alongside the game, a frame at a time.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

type Task = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    static TASKS: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
    static CLOCK: Cell<f64> = const { Cell::new(0.0) };
    static DELTA: Cell<f64> = const { Cell::new(0.0) };
    static FRAME: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn set_clock(time: f64, dt: f64) {
    CLOCK.set(time);
    DELTA.set(dt);
    FRAME.set(FRAME.get() + 1);
}

/// Seconds since the game started, at this frame (real seconds).
pub(crate) fn now() -> f64 {
    CLOCK.get()
}

pub(crate) fn delta() -> f64 {
    DELTA.get()
}

pub(crate) fn frame_number() -> u64 {
    FRAME.get()
}

fn poll(task: &mut Task) -> Poll<()> {
    task.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}

/// Runs an `async` block alongside the game: it goes on until its first `.await` right
/// away, then picks up again on later frames. Inside, [`wait`], [`next_frame`] and
/// [`wait_until`] pause it without pausing the game.
///
/// ```no_run
/// # use toto::*;
/// start(async {
///     log!("Ready…");
///     wait(2.0).await;
///     log!("Go!");
///     wait_until(|| find("_UIManager").is_some()).await;
///     log!("The menus are here.");
/// });
/// ```
pub fn start(task: impl Future<Output = ()> + 'static) {
    let mut task: Task = Box::pin(task);
    if poll(&mut task).is_pending() {
        TASKS.with(|tasks| tasks.borrow_mut().push(task));
    }
}

/// Each frame, every waiting task gets a turn.
pub(crate) fn tick() {
    let waiting = TASKS.with(|tasks| std::mem::take(&mut *tasks.borrow_mut()));
    if waiting.is_empty() {
        return;
    }
    let mut still = Vec::with_capacity(waiting.len());
    for mut task in waiting {
        if poll(&mut task).is_pending() {
            still.push(task);
        }
    }
    TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        // Tasks started during this turn are already in the list: keep them after.
        let started = std::mem::replace(&mut *tasks, still);
        tasks.extend(started);
    });
}

/// Pauses a task for that many seconds (real seconds): `wait(1.5).await`.
pub fn wait(seconds: f64) -> Wait {
    Wait {
        seconds,
        until: None,
    }
}

/// See [`wait`].
#[must_use = "it only waits with .await"]
pub struct Wait {
    seconds: f64,
    until: Option<f64>,
}

impl Future for Wait {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        let now = now();
        let seconds = self.seconds;
        let until = *self.until.get_or_insert(now + seconds);
        if now >= until {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// Pauses a task until the next frame: `next_frame().await`.
pub fn next_frame() -> NextFrame {
    NextFrame { after: None }
}

/// See [`next_frame`].
#[must_use = "it only waits with .await"]
pub struct NextFrame {
    after: Option<u64>,
}

impl Future for NextFrame {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        let frame = frame_number();
        let after = *self.after.get_or_insert(frame);
        if frame > after {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// Pauses a task until `test` says yes (it's asked once a frame):
/// `wait_until(|| find("Boss").is_some()).await`.
pub fn wait_until<F: FnMut() -> bool>(test: F) -> WaitUntil<F> {
    WaitUntil { test }
}

/// See [`wait_until`].
#[must_use = "it only waits with .await"]
pub struct WaitUntil<F> {
    test: F,
}

impl<F: FnMut() -> bool + Unpin> Future for WaitUntil<F> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if (self.test)() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
