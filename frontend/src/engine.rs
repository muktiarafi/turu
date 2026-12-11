//! A player loop without a window: a desktop tab's client, the desktop's `--headless` and an
//! Android slot's engine thread. One thread owns the process's player ([`Players`]: one since
//! M6, each tab a process of its own) and runs this loop: it ticks the player when a frame is due
//! (at the hidden tab's rate while the tab isn't seen), and in between polls the player's futures
//! (downloads, sockets), answers the bot's Flash calls and the frontend's tab requests. The
//! frontend builds the player (with [`Executor`] and, when nobody can answer a dialog,
//! [`NoDialogs`]) and installs [`flash_host`] on the tab's bot.

use crate::players::Players;
use crate::turu::{self, TabId, TabRequest, TuruFlashCall};
use ruffle_core::backend::navigator::OwnedFuture;
use ruffle_core::{FloatDuration, Player};
use ruffle_frontend_utils::backends::navigator::{FutureSpawner, NavigatorInterface};
use std::fs::File;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use url::Url;

/// turu.swf's stage.
pub const STAGE: (u32, u32) = (958, 550);

/// Work for the loop from other threads.
pub enum EngineEvent {
    /// A future of the tab's player is ready to be polled.
    TaskPoll(async_task::Runnable<TabId>),
    /// A bot thread calls one of turu.swf's callbacks (in its tab's player: `call.tab()`).
    TuruFlashCall(TuruFlashCall),
    /// The frontend's work on the active tab's player (input, a new surface), run between ticks.
    Run(Box<dyn FnOnce(&mut Player) + Send>),
    /// The UI opens, selects or closes a tab (`turu::request_tab`).
    Tab(TabRequest),
}

/// The tab's Flash host: its calls go to the loop through `sender`.
pub fn flash_host(sender: Sender<EngineEvent>, tab: TabId) -> turu::TuruFlashHost {
    turu::TuruFlashHost::new(tab, move |call| sender.send(EngineEvent::TuruFlashCall(call)).is_ok())
}

/// Ticks the players when a frame is due and handles events in between, until every sender is
/// gone, calling `after_tick` with the active player after each of its ticks. Tab requests are
/// ignored: `--headless` has one tab.
pub fn run_loop_with<E>(
    players: &mut Players<E>,
    events: &Receiver<EngineEvent>,
    mut after_tick: impl FnMut(&mut Player),
) {
    run_loop_paced(
        players,
        events,
        |player, step| {
            if let Step::Ticked { .. } = step {
                after_tick(player);
            }
            None
        },
        |_, _| tracing::warn!("This client has one tab: the request is ignored"),
    );
}

/// What [`run_loop_paced`]'s loop just did.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// The player ticked; `frame_ms` is the total wall time (ms) of `Player::tick` when it ran
    /// SWF frames (`frames > 0`), `frames` how many SWF frames it ran (`0` on timer/socket-only
    /// ticks), and `started` when `Player::tick` began.
    Ticked {
        /// Total wall time (ms) of `Player::tick` when it ran SWF frames (`frames > 0`).
        frame_ms: Option<f64>,
        /// How many SWF frames `Player::tick` ran (`0` on timer/socket-only ticks).
        frames: u64,
        /// When `Player::tick` began.
        started: Instant,
    },
    /// The time the callback asked for came, before the next frame.
    Due,
    /// Work ran on the active tab's player between frames ([`EngineEvent::Run`]: input, the
    /// UI's actions): the callback says when it wants to be called next (Android draws its UI
    /// soon after a touch, not at the game's next frame, 500 ms away at Headless Mode's 2 FPS).
    Event,
}

/// Runs the process's player until every sender is gone. It ticks at its frame rate, and `step`
/// is called with it after each tick and at the time it returns (if that comes before the next
/// frame): the screen's in-between pictures with frame interpolation (`crate::pacing`). `on_tab`
/// handles the UI's tab requests ([`EngineEvent::Tab`]; a shell's tab sends them to the shell).
pub fn run_loop_paced<E>(
    players: &mut Players<E>,
    events: &Receiver<EngineEvent>,
    mut step: impl FnMut(&mut Player, Step) -> Option<Instant>,
    mut on_tab: impl FnMut(&mut Players<E>, TabRequest),
) {
    let mut time = Instant::now();
    loop {
        let now = Instant::now();
        let (next_frame, mut next_step) = match players.get() {
            Some(mut player) => {
                let frames_before = player.frames_run();
                player.tick(FloatDuration::from_std(now.duration_since(time)));
                let took = now.elapsed();
                let frames = player.frames_run().saturating_sub(frames_before);
                let frame_ms = (frames > 0).then_some(took.as_secs_f64() * 1000.0);
                let next_step = step(
                    &mut player,
                    Step::Ticked {
                        frame_ms,
                        frames,
                        started: now,
                    },
                );
                let next_frame = now + player.time_til_next_frame();
                drop(player);
                players.record_tick(took);
                (next_frame, next_step)
            }
            // No player yet: only events.
            None => (now + crate::players::HIDDEN_TICK_MAX, None),
        };
        time = now;
        let mut task_polled = false;
        loop {
            let wake = [Some(next_frame), next_step]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(next_frame);
            let wait = if task_polled {
                Duration::ZERO
            } else {
                wake.saturating_duration_since(Instant::now())
            };
            match events.recv_timeout(wait) {
                Ok(EngineEvent::TaskPoll(task)) => {
                    // A closed tab's futures are dropped (which cancels them).
                    let tab = *task.metadata();
                    if players.slots().iter().any(|slot| slot.tab() == Some(tab)) {
                        task.run();
                        task_polled = true;
                    }
                }
                Ok(EngineEvent::TuruFlashCall(call)) => {
                    let mut player = players.get_tab(call.tab());
                    turu::answer_flash_call(call, player.as_deref_mut());
                }
                Ok(EngineEvent::Run(work)) => {
                    if let Some(mut player) = players.get() {
                        work(&mut player);
                        next_step = step(&mut player, Step::Event);
                    }
                }
                Ok(EngineEvent::Tab(request)) => {
                    on_tab(players, request);
                    // Another player may be the active one: it ticks (and is drawn) now.
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    if now >= next_frame || task_polled {
                        break;
                    }
                    if next_step.is_some_and(|at| at <= now) {
                        next_step = match players.get() {
                            Some(mut player) => step(&mut player, Step::Due),
                            None => None,
                        };
                    }
                }
                // Senders live as long as the players and the bots.
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// Runs the player's futures (downloads, sockets) on the loop's thread.
pub struct Executor {
    sender: Sender<EngineEvent>,
    /// The tab whose player the futures belong to: they run with its thread-local state.
    tab: TabId,
}

impl Executor {
    /// The executor of `tab`'s player.
    pub fn new(sender: Sender<EngineEvent>, tab: TabId) -> Self {
        Self { sender, tab }
    }
}

impl<E: std::error::Error + 'static> FutureSpawner<E> for Executor {
    fn spawn(&self, future: OwnedFuture<(), E>) {
        let future = async {
            if let Err(e) = future.await {
                tracing::error!("Async error: {}", e);
            }
        };
        let sender = self.sender.clone();
        let schedule = move |task| {
            if sender.send(EngineEvent::TaskPoll(task)).is_err() {
                tracing::error!("Couldn't schedule task - the loop has stopped");
            }
        };
        let (runnable, task) = async_task::Builder::new()
            .metadata(self.tab)
            .spawn_local(|_| future, schedule);
        task.detach();
        runnable.schedule();
    }
}

/// No dialogs: files and sockets are allowed; websites (the game's links: upgrade, buying AC,
/// account pages) open through the platform when `open_links` says so (a desktop tab's client,
/// whose shell opens them, unless Options deny it), else aren't opened.
#[derive(Clone, Default)]
pub struct NoDialogs {
    pub open_links: bool,
}

impl NavigatorInterface for NoDialogs {
    fn navigate_to_website(&self, url: Url) {
        // Turu: the window asks first (Options' "Ask"); a client has nobody to ask in, so a page
        // opens, as a client's `display_unsupported_video` opens it. Web pages only.
        if self.open_links && matches!(url.scheme(), "http" | "https") {
            tracing::info!("The game opens {url}");
            crate::host::host().open_url(url.as_str());
        } else {
            tracing::info!("The game wants to open {url} (not opened)");
        }
    }

    async fn open_file(&self, path: &Path) -> std::io::Result<File> {
        File::open(path)
    }

    async fn confirm_socket(&self, _host: &str, _port: u16) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::players::Slot;
    use ruffle_core::PlayerBuilder;
    use std::sync::mpsc;

    #[test]
    fn task_poll_ticks_player_promptly_at_low_frame_rate() {
        let tab = TabId::for_test(9999);
        let (event_tx, event_rx) = mpsc::channel();
        let (step_tx, step_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);

        let thread_tx = event_tx.clone();
        let handle = std::thread::spawn(move || {
            let player = PlayerBuilder::new().with_frame_rate(Some(2.0)).build();
            let mut players = Players::new();
            players.add(Slot::new(Some(tab), player, ()));

            // Spawn the future on the engine thread (`Executor` uses `spawn_local`).
            let executor = Executor::new(thread_tx, tab);
            executor.spawn(Box::pin(async move {
                let _ = wake_rx.recv().await;
                Ok::<(), std::io::Error>(())
            }));
            drop(executor);

            run_loop_paced(
                &mut players,
                &event_rx,
                |_, step| {
                    if let Step::Ticked { frame_ms, frames, .. } = step {
                        let _ = step_tx.send((frame_ms, frames));
                    }
                    None
                },
                |_, _| {},
            );
        });

        // 1) Initial tick when the loop starts; 2) 0-frame tick after the future's initial poll
        // parks on `wake_rx.recv()`.
        step_rx.recv_timeout(Duration::from_secs(2)).expect("initial tick");
        step_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("initial TaskPoll tick");

        // Let the loop settle into its 500 ms wait for the next 2-FPS frame.
        std::thread::sleep(Duration::from_millis(20));
        let sent_at = Instant::now();
        wake_tx.try_send(()).expect("wake future");

        let (frame_ms, frames) = step_rx
            .recv_timeout(Duration::from_millis(150))
            .expect("TaskPoll should trigger an immediate 0-frame tick well before 500 ms");
        assert_eq!(frames, 0);
        assert!(frame_ms.is_none());
        assert!(
            sent_at.elapsed() < Duration::from_millis(150),
            "tick arrived too late: {:?}",
            sent_at.elapsed()
        );

        drop(wake_tx);
        drop(event_tx);
        handle.join().expect("engine loop exits cleanly when all senders drop");
    }
}
