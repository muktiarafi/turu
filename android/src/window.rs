//! The shell's window in a slot: attached and let go as the shell asks over Binder (`SlotService`,
//! on its main thread), carried out by the engine when it gets to it. Nothing waits here: each
//! request has an ID, and its answer goes to `SlotService.answered` once it's known. What's
//! wanted meanwhile is `turu_frontend::window_requests`' (tested on the host).

use crate::screen::Screen;
use crate::{memory, perf_hint, set_heard, set_touchable, thermal, with_screen};
use ndk::native_window::NativeWindow;
use ruffle_core::Player;
use std::sync::{Mutex, MutexGuard, PoisonError};
use turu_frontend::turu;
use turu_frontend::window_requests::WindowRequests;
use turu_frontend::window_target::Retirer;

static REQUESTS: Mutex<WindowRequests<NativeWindow>> = Mutex::new(WindowRequests::new());
/// Stops the paints in the window the engine draws in, without waiting for the engine.
static DRAWN_IN: Mutex<Option<Retirer>> = Mutex::new(None);

fn requests() -> MutexGuard<'static, WindowRequests<NativeWindow>> {
    REQUESTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn drawn_in() -> MutexGuard<'static, Option<Retirer>> {
    DRAWN_IN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The engine has a new target to draw in (`screen.rs`).
pub(crate) fn draws_in(target: Retirer) {
    *drawn_in() = Some(target);
}

/// The answer to request `id`, sent once: also when the work that would have given it never ran (a
/// Flashless tab drops the engine's work; it has the window as soon as it's asked).
struct Answer(Option<i32>);

impl Answer {
    fn new(id: i32) -> Self {
        Self(Some(id))
    }

    fn send(mut self, done: bool) {
        self.give(done);
    }

    fn give(&mut self, done: bool) {
        // (0: nobody asked, the shell is gone.)
        if let Some(id) = self.0.take().filter(|&id| id != 0) {
            crate::slots::answered(id, done);
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.give(turu::is_protocol_tab());
    }
}

/// Request `id`: draw in `window` from now on.
pub(crate) fn attach(id: i32, window: Option<NativeWindow>) {
    let answer = Answer::new(id);
    if turu::is_protocol_tab() {
        turu::set_tab_shown(true);
        return answer.send(true);
    }
    let Some(window) = window else {
        tracing::warn!(
            "Slot {:?}: no window from the surface",
            crate::slots::slot()
        );
        return answer.send(false);
    };
    tracing::info!(
        "Slot {:?}: surface attached ({}x{})",
        crate::slots::slot(),
        window.width(),
        window.height()
    );
    requests().attach(id, window);
    crate::run_on_engine(move |player| {
        let window = requests().begin(id);
        answer.send(window.is_some_and(|window| draw(player, id, &window)));
    });
}

/// Draws in request `id`'s window, which the engine just got to; whether it does.
fn draw(player: &mut Player, id: i32, window: &NativeWindow) -> bool {
    if !crate::draw_in(player, window) {
        requests().failed(id);
        return false;
    }
    // Asked back while the surface was made, which [`detach`] couldn't retire yet: it's next, maybe
    // with another window after it.
    if requests().wanted() != Some(id)
        && let Some(target) = drawn_in().take()
    {
        target.retire();
    }
    true
}

/// Request `id`: let the window go. Answered at once when the engine never got to it; else
/// nothing new is drawn from now on, and the engine answers when it has let go.
pub(crate) fn detach(id: i32) {
    let answer = Answer::new(id);
    if turu::is_protocol_tab() {
        let _ = requests().take();
        turu::set_tab_shown(false);
        return answer.send(true);
    }
    if requests().detach() {
        return answer.send(true);
    }
    if let Some(target) = drawn_in().take() {
        target.retire();
    }
    let started = std::time::Instant::now();
    crate::run_on_engine(move |player| {
        let mut gone = true;
        with_screen(|screen| {
            screen.touch(player, crate::input::Touch::Cancel);
            gone = screen.detach();
        });
        requests().let_go();
        hide(player);
        tracing::info!(
            "Slot {:?}: surface detached (let go: {gone}, after {} ms)",
            crate::slots::slot(),
            started.elapsed().as_millis()
        );
        answer.send(gone);
        // Nothing is drawn until a window comes back. After the answer, which needn't wait for it.
        memory::trim(player, "the window went away");
    });
}

/// No window shows the game.
pub(crate) fn hide(player: &mut Player) {
    // Not drawn: nothing to draw more lightly, until the shell says so again on screen.
    thermal::off_screen();
    perf_hint::off_screen();
    // The game slows down like a hidden tab's (`api::options`).
    turu::bot().state.lock().hidden_tab = true;
    // No longer the tab on screen (a window it hands the shell's pages waits here).
    turu::set_tab_shown(false);
    set_heard(player, false);
    set_touchable(player, false);
}

/// The engine is up: draws in the window that came meanwhile, if one did (its request, next in the
/// engine's queue, answers). Without one the game stays muted.
pub(crate) fn at_start(player: &mut Player) {
    let window = {
        let mut requests = requests();
        requests
            .wanted()
            .and_then(|id| Some((id, requests.begin(id)?)))
    };
    match window {
        Some((id, window)) => {
            draw(player, id, &window);
        }
        None => {
            turu::bot().state.lock().hidden_tab = true;
            turu::set_tab_shown(false);
            set_heard(player, false);
            set_touchable(player, false);
        }
    }
}

/// A Flashless tab draws in no window: gives back one that came before it was known to be such a
/// tab, which is on screen all the same.
pub(crate) fn give_back() {
    let taken = requests().take();
    if let Some(id) = taken {
        turu::set_tab_shown(true);
        crate::slots::answered(id, true);
    }
}

/// The window changed size.
pub(crate) fn resize(player: &mut Player) {
    with_screen(|screen: &mut Screen| screen.resize(player));
}
