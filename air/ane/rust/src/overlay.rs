//! Turu's windows over the game in AIR (docs/AIR_PROPOSAL.md, "The UI over AIR"): the nav rail and
//! the bot windows (`turu_egui::gui::turu::TuruUi`, egui), drawn with wgpu into a transparent
//! view over AIR's (Kotlin's `TuruOverlay`), as the Ruffle build draws them over its game
//! (`android/src/screen.rs`) minus the game's picture: AIR draws the game itself, its view moved
//! right of the rail ([`game_insets`]).
//!
//! A thread of its own runs egui and draws: at once after a touch, when egui asks, and at least
//! [`IDLE_FRAME`] apart (the logs change without input). Kotlin asks [`on_ui`] when a finger comes
//! down: the UI's touches come here, the others go to AIR's view below.
//!
//! As the Ruffle build's screen: the rail grows by the display cutout on its side; a window whose
//! text box isn't one of Turu's (egui's own) moves up above the soft keyboard when that box has
//! the focus (`android/src/pan.rs`). Turu's own text boxes are typed in through a native field above the keyboard, Kotlin's `NativeField`
//! (`turu_egui::gui::turu::native_field`, as the Ruffle build's `ui_field.rs`); so are the
//! game's own (AIR's), which the host SWF keeps in step with the focused one.

use crate::host::BRIDGE;
use crate::java::Bridge;
use jni::Env;
use ndk::native_window::NativeWindow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use turu_egui::gui::turu::TuruUi;
use turu_egui::gui::turu::native_field::{self, Change, Contents, Kind, NativeField};
use turu_frontend::crash_reports::{SHARE_BYTES, shareable};
use wgpu::rwh::{AndroidDisplayHandle, HasWindowHandle, RawDisplayHandle};

/// The longest the UI goes undrawn: its logs and status change without input.
const IDLE_FRAME: Duration = Duration::from_millis(200);

/// What Kotlin and the host hand the drawing thread.
struct Shared {
    /// The overlay's surface, while there is one, and a count of the ones it had.
    window: Option<NativeWindow>,
    window_count: u64,
    /// The count of surfaces the drawing thread has taken in (dropping the old one's).
    applied: u64,
    pixels_per_point: f32,
    events: Vec<egui::Event>,
    wake: bool,
    /// Whether AIR's activity is visible (false once stopped: the drawing thread parks).
    visible: bool,
    /// The soft keyboard's height, and the display cutout's left and right insets, in pixels.
    keyboard: f32,
    cutout: (f32, f32),
    /// What the native field for Turu's text boxes did, in order.
    field: Vec<FieldAction>,
    /// Where the native text field above the keyboard starts, in pixels from the overlay's top
    /// and left edge, while one is up: the overlay draws nothing there ([`set_field_place`]).
    field_place: Option<(f32, f32)>,
}

/// What the native field for Turu's text boxes did (Kotlin's `Bridge`, its UI target).
pub(crate) enum FieldAction {
    /// Its text or selection changed.
    Edited(Contents),
    /// The keyboard's Send.
    Enter,
    /// Back: done typing.
    Closed,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    window: None,
    window_count: 0,
    applied: 0,
    pixels_per_point: 1.0,
    events: Vec::new(),
    wake: false,
    visible: true,
    keyboard: 0.0,
    cutout: (0.0, 0.0),
    field: Vec::new(),
    field_place: None,
});
static WAKE: Condvar = Condvar::new();
/// The drawing thread took a surface change in.
static APPLIED: Condvar = Condvar::new();
/// How long Kotlin waits for the drawing thread to let a surface go.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(2);
/// egui's context, for [`on_ui`] (Kotlin's thread) and the drawing thread.
static EGUI: OnceLock<egui::Context> = OnceLock::new();
/// What's above and left of the game, in pixels, as last drawn.
static INSETS: Mutex<(f32, f32)> = Mutex::new((0.0, 0.0));
/// Headless Mode's screen covers the game, as last drawn: it takes the game's touches, for
/// [`on_ui`] (Kotlin's thread, which shouldn't wait on a bot's state).
static COVERED: AtomicBool = AtomicBool::new(false);

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The overlay's surface came (or changed) or went (`window` None), at `pixels_per_point`.
/// Returns once the drawing thread has taken the change in: after `surfaceDestroyed` returns,
/// Android may free the surface, and a frame still drawing into it crashed the app on a phone
/// (Samsung Galaxy S24 FE) coming back from the background.
pub(crate) fn set_window(window: Option<NativeWindow>, pixels_per_point: f32) {
    start();
    let mut shared = shared();
    shared.window = window;
    shared.window_count += 1;
    shared.pixels_per_point = pixels_per_point.max(0.5);
    shared.wake = true;
    let count = shared.window_count;
    WAKE.notify_one();
    let deadline = Instant::now() + RELEASE_TIMEOUT;
    while shared.applied < count {
        let now = Instant::now();
        if now >= deadline {
            tracing::warn!("The UI's thread didn't let its surface go in time");
            break;
        }
        shared = APPLIED
            .wait_timeout(shared, deadline - now)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

/// Whether AIR's activity is visible to the user (false once stopped: the drawing thread parks
/// instead of running egui and wgpu in the background).
pub(crate) fn set_visible(visible: bool) {
    {
        let mut shared = shared();
        if shared.visible == visible {
            return;
        }
        shared.visible = visible;
        shared.wake = true;
    }
    WAKE.notify_one();
}

/// The window's insets changed: the soft keyboard's height and the display cutout's sides, in
/// pixels.
pub(crate) fn set_insets(keyboard: f32, cutout: (f32, f32)) {
    {
        let mut shared = shared();
        shared.keyboard = keyboard.max(0.0);
        shared.cutout = (cutout.0.max(0.0), cutout.1.max(0.0));
        shared.wake = true;
    }
    WAKE.notify_one();
}

/// A finger (`phase`), at (`x`, `y`) in the overlay's pixels.
pub(crate) fn touch(phase: egui::TouchPhase, x: f32, y: f32) {
    {
        let mut shared = shared();
        let ppp = shared.pixels_per_point;
        let pos = egui::pos2(x / ppp, y / ppp);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // As touches too: egui's ScrollArea drags only on a touch screen.
        let touch = egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: None,
        };
        let events = match phase {
            egui::TouchPhase::Start => vec![touch, egui::Event::PointerMoved(pos), button(true)],
            egui::TouchPhase::Move => vec![touch, egui::Event::PointerMoved(pos)],
            egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                vec![touch, button(false), egui::Event::PointerGone]
            }
        };
        shared.events.extend(events);
        shared.wake = true;
    }
    WAKE.notify_one();
}

/// The native field for Turu's text boxes did `action`: the drawing thread passes it on.
pub(crate) fn field_action(action: FieldAction) {
    {
        let mut shared = shared();
        shared.field.push(action);
        shared.wake = true;
    }
    WAKE.notify_one();
}

/// A native text field above the keyboard is up at (`top`, `left`) (pixels from the overlay's
/// top and left edge), or none is. The overlay is a surface on top of every view
/// (`setZOrderOnTop`), so it would draw Turu's windows over the field: it leaves that strip (and
/// the keyboard below it) clear; the rail left of it still shows.
pub(crate) fn set_field_place(place: Option<(f32, f32)>) {
    {
        let mut shared = shared();
        if shared.field_place == place {
            return;
        }
        shared.field_place = place;
        shared.wake = true;
    }
    WAKE.notify_one();
}

/// Events from the soft keyboard, for the UI's focused text box.
pub(crate) fn input(events: Vec<egui::Event>) {
    {
        let mut shared = shared();
        shared.events.extend(events);
        shared.wake = true;
    }
    WAKE.notify_one();
}

/// Whether a finger coming down at (`x`, `y`) (pixels) is on Turu's UI: the rail or the bar, or a
/// window, menu or popup (egui's root covers the screen on its background layer, which doesn't
/// count), as the Ruffle build decides.
pub(crate) fn on_ui(x: f32, y: f32) -> bool {
    let (left, top) = *INSETS.lock().unwrap_or_else(|e| e.into_inner());
    if x < left || y < top || COVERED.load(Ordering::Relaxed) {
        return true;
    }
    let Some(egui) = EGUI.get() else {
        return false;
    };
    let ppp = shared().pixels_per_point;
    egui.layer_id_at(egui::pos2(x / ppp, y / ppp))
        .is_some_and(|layer| layer.order != egui::Order::Background)
}

fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("Turu UI".into())
            .spawn(run);
        if let Err(e) = spawned {
            tracing::error!("Couldn't start the UI thread: {e}");
        }
    });
}

/// The GPU, made with the first surface (OpenGL ES needs one to pick an adapter).
struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// egui's renderer, for the surfaces' format: kept across surfaces, as egui uploads its
    /// textures (the fonts) once. A new one per surface drew nothing after the app came back from
    /// the background ("Missing texture: Managed(0)").
    renderer: Option<(wgpu::TextureFormat, egui_wgpu::Renderer)>,
    /// The renderer is new and hasn't egui's font atlas yet: egui sends it once, to the first.
    needs_fonts: bool,
}

/// The GPU device was lost (a phone's driver may drop it while the app is off screen): the UI's
/// thread makes a new one in the same window, else nothing is drawn again.
static DEVICE_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The surface in the overlay's current window.
struct Target {
    surface: wgpu::Surface<'static>,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    /// Whether the last `configure` took.
    configured: bool,
    /// Keeps the window alive as long as the surface on it.
    _window: NativeWindow,
}

fn run() {
    let egui = EGUI.get_or_init(egui::Context::default).clone();
    egui.set_fonts(system_fonts());
    let mut ui = TuruUi::new();
    let started = Instant::now();
    let mut gpu: Option<Gpu> = None;
    let mut target: Option<Target> = None;
    let mut target_for = 0;
    let mut next = Instant::now();
    let mut keyboard_shown = false;
    let mut sent_insets = (u32::MAX, u32::MAX);
    let mut panned: Option<(egui::LayerId, f32)> = None;
    let mut field = NativeField::default();
    let mut last_cockpit_visible: Option<bool> = None;
    loop {
        // Wait for input, a new window, or the next frame (park indefinitely when off-screen or
        // without a surface so the UI thread never wakes in the background).
        let has_target = gpu.is_some() && target.is_some();
        let (events, ppp, window, visible, keyboard, cutout, actions, field_place) = {
            let mut shared = shared();
            while !shared.wake {
                if !has_target || !shared.visible {
                    shared = WAKE.wait(shared).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let now = Instant::now();
                if now >= next {
                    break;
                }
                shared = WAKE
                    .wait_timeout(shared, next - now)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            shared.wake = false;
            let window = (shared.window_count != target_for).then(|| {
                target_for = shared.window_count;
                shared.window.clone()
            });
            (
                std::mem::take(&mut shared.events),
                shared.pixels_per_point,
                window,
                shared.visible,
                shared.keyboard,
                shared.cutout,
                std::mem::take(&mut shared.field),
                shared.field_place,
            )
        };
        for action in actions {
            match action {
                FieldAction::Edited(contents) => field.edited(&egui, contents),
                FieldAction::Enter => native_field::enter(&egui),
                FieldAction::Closed => field.closed(&egui),
            }
        }
        if let Some(window) = window {
            drop_target(
                gpu.as_ref(),
                &mut target,
                DEVICE_LOST.load(Ordering::SeqCst),
            );
            // A new view may be in a new activity (the app swiped away and opened again, the
            // process kept by the service), whose game view has no margins yet: send them again.
            sent_insets = (u32::MAX, u32::MAX);
            if let Some(window) = window {
                if DEVICE_LOST.swap(false, Ordering::SeqCst) {
                    gpu = None;
                }
                target = make_target(&mut gpu, window);
            }
            let mut shared = shared();
            shared.applied = target_for;
            APPLIED.notify_all();
        }
        if !visible {
            sync_cockpit_visible(&mut last_cockpit_visible, false);
            continue;
        }
        if DEVICE_LOST.swap(false, Ordering::SeqCst) {
            // A new device in the same window (its surface first, then the old device).
            let window = target.take().map(|old| {
                let window = old._window.clone();
                drop(old);
                window
            });
            gpu = None;
            if let Some(window) = window {
                target = make_target(&mut gpu, window);
            }
        }
        let (Some(gpu), Some(target)) = (gpu.as_mut(), target.as_mut()) else {
            sync_cockpit_visible(&mut last_cockpit_visible, false);
            continue;
        };

        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(target.size.0 as f32 / ppp, target.size.1 as f32 / ppp),
            )),
            time: Some(started.elapsed().as_secs_f64()),
            events,
            max_texture_side: Some(gpu.device.limits().max_texture_dimension_2d as usize),
            ..Default::default()
        };
        if let Some(viewport) = raw_input.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.native_pixels_per_point = Some(ppp);
        }
        // The native field's Send, as Enter in Turu's text box.
        raw_input.events.extend(native_field::input_events(&egui));
        // The rail and the tab strip keep clear of a cutout (a punch-hole camera, held sideways).
        turu_egui::gui::set_cutout(cutout.0 / ppp, cutout.1 / ppp);
        let keyboard = keyboard / ppp;
        // Headless Mode's screen over the game, as the Ruffle builds draw it (an opaque page: AIR's
        // view below doesn't show through), under the windows.
        let covered = turu_frontend::turu::headless_mode();
        sync_cockpit_visible(&mut last_cockpit_visible, covered);
        let output = egui.run_ui(raw_input, |root| {
            ui.show_bar(root);
            if covered {
                let top = turu_egui::gui::top_height() as f32;
                turu_egui::gui::turu::show_headless_screen(root.ctx(), top);
            }
            ui.show_windows(root.ctx());
        });
        COVERED.store(covered, Ordering::Relaxed);
        // Turu's text boxes are typed in through a native field; a text box that isn't one of
        // them (egui's own) gets the keyboard's keys, and moves up above it.
        let native = sync_field(&mut field, &egui);
        let ime = output.platform_output.ime.as_ref().filter(|_| !native);
        let ui_typing = ime.is_some();
        panned = follow_text_field(&egui, ime, target.size.1 as f32 / ppp, keyboard, panned);

        // The game's place: right of the rail, below the bar.
        let insets = (
            (turu_egui::gui::left_width() as f32 * ppp).round(),
            (turu_egui::gui::top_height() as f32 * ppp).round(),
        );
        *INSETS.lock().unwrap_or_else(|e| e.into_inner()) = insets;
        let insets = (insets.0 as u32, insets.1 as u32);
        if insets != sent_insets && game_insets(insets) {
            sent_insets = insets;
        }
        if ui_typing != keyboard_shown && soft_keyboard(ui_typing) {
            keyboard_shown = ui_typing;
        }
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copy_text(text);
            }
        }

        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(IDLE_FRAME, |v| v.repaint_delay)
            .min(IDLE_FRAME);
        let clear = field_place.map(|(top, left)| egui::pos2(left / ppp, top / ppp));
        draw(gpu, target, &egui, output, clear);
        next = Instant::now() + delay;
    }
}

/// Keeps the Headless Live Cockpit poller aligned with whether Turu Mas's headless cover is
/// actually on screen, avoiding Tier-1/Tier-2 bridge work while backgrounded or out of Headless Mode.
fn sync_cockpit_visible(last: &mut Option<bool>, visible: bool) {
    if *last != Some(visible) {
        *last = Some(visible);
        let _ = turu_frontend::models::headless_cockpit::act(
            &turu_frontend::turu::bot(),
            turu_frontend::models::headless_cockpit::HeadlessCockpitAct::SetVisible { visible },
        );
    }
}

/// The space kept between a text box and the keyboard, in points.
const PAN_MARGIN: f32 = 8.0;

/// Keeps Turu's own text box above the soft keyboard (the Ruffle build's `pan.rs`): while an egui
/// text field has the focus and the keyboard is up, the window (layer) holding it moves up just
/// enough; it moves back when the keyboard goes down or the field loses the focus. `ime` is the
/// frame's IME output, `height` the screen's and `keyboard` the keyboard's height in points;
/// `before` what was moved, and the result what is now.
fn follow_text_field(
    ctx: &egui::Context,
    ime: Option<&egui::output::IMEOutput>,
    height: f32,
    keyboard: f32,
    before: Option<(egui::LayerId, f32)>,
) -> Option<(egui::LayerId, f32)> {
    use egui::emath::TSTransform;
    let wanted = ime.filter(|_| keyboard > 0.0).and_then(|ime| {
        let layer = ctx.layer_id_at(ime.rect.center())?;
        // Where the field is with the layer where it belongs.
        let moved = match before {
            Some((panned, by)) if panned == layer => by,
            _ => 0.0,
        };
        let bottom = ime.rect.bottom() + moved;
        let top = ime.rect.top() + moved;
        let visible_bottom = height - keyboard - PAN_MARGIN;
        // Not above the screen's top either.
        let by = (bottom - visible_bottom).min(top - PAN_MARGIN).max(0.0);
        (by > 0.0).then_some((layer, by))
    });
    if wanted == before {
        return before;
    }
    if let Some((layer, _)) = before
        && wanted.is_none_or(|(now, _)| now != layer)
    {
        ctx.set_transform_layer(layer, TSTransform::IDENTITY);
    }
    if let Some((layer, by)) = wanted {
        ctx.set_transform_layer(layer, TSTransform::from_translation(egui::vec2(0.0, -by)));
    }
    ctx.request_repaint();
    wanted
}

/// Drains in-flight GPU work before destroying the overlay's surface so drivers
/// (Mali / PowerVR / Adreno) don't race `eglDestroySurface` / `vkDestroySurfaceKHR` with
/// submitted command buffers referencing swapchain images.
fn drop_target(gpu: Option<&Gpu>, target: &mut Option<Target>, device_lost: bool) {
    if target.is_some() {
        if !device_lost && let Some(gpu) = gpu {
            let _ = gpu.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_millis(500)),
            });
        }
        *target = None;
    }
}

fn make_target(gpu: &mut Option<Gpu>, window: NativeWindow) -> Option<Target> {
    // Each way this gives up leaves the UI undrawn until the view's next surface: say so.
    let handle = match window.window_handle() {
        Ok(handle) => handle.as_raw(),
        Err(e) => {
            tracing::error!("Couldn't draw the UI in its view (no window handle): {e}");
            return None;
        }
    };
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
        raw_window_handle: handle,
    };
    if gpu.is_none() {
        *gpu = make_gpu(&target);
    }
    let gpu = gpu.as_mut()?;
    // SAFETY: the window lives in the `Target`, which drops the surface first.
    let surface = match unsafe { gpu.instance.create_surface_unsafe(target) } {
        Ok(surface) => surface,
        Err(e) => {
            tracing::error!("Couldn't draw the UI in its view: {e}");
            return None;
        }
    };
    let formats = surface.get_capabilities(&gpu.adapter).formats;
    // The renderer's format where the new surface has it, so egui's textures stay.
    let kept = gpu.renderer.as_ref().map(|(format, _)| *format);
    let format = kept
        .into_iter()
        .chain([
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
        ])
        .find(|f| formats.contains(f))
        .or_else(|| formats.first().copied());
    let Some(format) = format else {
        tracing::error!("Couldn't draw the UI in its view: its surface offers no format");
        return None;
    };
    if kept != Some(format) {
        if kept.is_some() {
            tracing::warn!("The UI's new surface is {format:?}: its textures are made again");
        }
        let renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );
        gpu.renderer = Some((format, renderer));
        gpu.needs_fonts = true;
    }
    let mut target = Target {
        surface,
        format,
        size: (window.width().max(1) as u32, window.height().max(1) as u32),
        configured: false,
        _window: window,
    };
    configure(gpu, &mut target);
    Some(target)
}

/// Vulkan, else OpenGL ES, as the Ruffle build tries them.
fn make_gpu(target: &wgpu::SurfaceTargetUnsafe) -> Option<Gpu> {
    for backends in [wgpu::Backends::VULKAN, wgpu::Backends::GL] {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let target = match target {
            wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle,
                raw_window_handle,
            } => wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: *raw_display_handle,
                raw_window_handle: *raw_window_handle,
            },
            _ => continue,
        };
        // SAFETY: only to pick an adapter that can draw in the window, dropped right away.
        let Ok(surface) = (unsafe { instance.create_surface_unsafe(target) }) else {
            continue;
        };
        let adapter =
            futures::executor::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                ..Default::default()
            }));
        drop(surface);
        let Ok(adapter) = adapter else {
            continue;
        };
        let device = futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Turu UI"),
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }));
        match device {
            Ok((device, queue)) => {
                device.set_device_lost_callback(|reason, message| {
                    tracing::warn!("The UI's GPU device was lost ({reason:?}): {message}");
                    DEVICE_LOST.store(true, Ordering::SeqCst);
                    let mut shared = shared();
                    if shared.visible {
                        shared.wake = true;
                        drop(shared);
                        WAKE.notify_one();
                    }
                });
                let info = adapter.get_info();
                tracing::info!(
                    "UI drawn with {} on {} (driver {} {})",
                    info.backend.to_str(),
                    info.name,
                    info.driver,
                    info.driver_info
                );
                return Some(Gpu {
                    instance,
                    adapter,
                    device,
                    queue,
                    renderer: None,
                    needs_fonts: false,
                });
            }
            Err(e) => tracing::warn!("UI: {backends:?} has no device: {e}"),
        }
    }
    tracing::error!("No graphics API can draw Turu's UI");
    None
}

/// Configures the surface: see-through where nothing is drawn, so the game shows below.
fn configure(gpu: &Gpu, target: &mut Target) {
    let capabilities = target.surface.get_capabilities(&gpu.adapter);
    let alpha_mode = [
        wgpu::CompositeAlphaMode::PreMultiplied,
        wgpu::CompositeAlphaMode::Inherit,
        wgpu::CompositeAlphaMode::PostMultiplied,
    ]
    .into_iter()
    .find(|mode| capabilities.alpha_modes.contains(mode))
    .unwrap_or_else(|| {
        tracing::warn!(
            "The UI's view can't be see-through ({:?}): the game will be hidden",
            capabilities.alpha_modes
        );
        wgpu::CompositeAlphaMode::Auto
    });
    let validation = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    target.surface.configure(
        &gpu.device,
        &wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: target.format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: target.size.0,
            height: target.size.1,
            present_mode: Default::default(),
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
        },
    );
    let error = futures::executor::block_on(validation.pop());
    target.configured = error.is_none();
    if let Some(error) = error {
        tracing::warn!("Couldn't set up the UI's view for drawing: {error}");
    }
}

/// Draws a frame of the UI; nothing below and right of `clear_from` (points), where a native text
/// field is (what lies only left of it, the rail, still draws).
fn draw(
    gpu: &mut Gpu,
    target: &mut Target,
    egui: &egui::Context,
    output: egui::FullOutput,
    clear_from: Option<egui::Pos2>,
) {
    // egui's texture changes first, whether or not this frame gets drawn: it sends each one once
    // (the fonts' atlas, which every shape is drawn through, at the start), and one dropped with
    // a skipped frame (the surface not ready yet, coming back from the background) left the UI
    // blank for good.
    {
        let Gpu {
            device,
            queue,
            renderer,
            needs_fonts,
            ..
        } = &mut *gpu;
        let Some((_, renderer)) = renderer.as_mut() else {
            return;
        };
        if std::mem::take(needs_fonts) {
            let atlas = egui::epaint::ImageDelta::full(
                egui.fonts(|f| f.image()),
                egui::TextureOptions::LINEAR,
            );
            renderer.update_texture(device, queue, egui::TextureId::default(), &atlas);
        }
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }
    }
    let free = |gpu: &mut Gpu| {
        if let Some((_, renderer)) = gpu.renderer.as_mut() {
            for id in &output.textures_delta.free {
                renderer.free_texture(id);
            }
        }
    };
    if !target.configured {
        configure(gpu, target);
        if !target.configured {
            free(gpu);
            return;
        }
    }
    let frame = match target.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
        wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
            configure(gpu, target);
            free(gpu);
            return;
        }
        _ => {
            free(gpu);
            return;
        }
    };
    let mut primitives = egui.tessellate(output.shapes, output.pixels_per_point);
    if let Some(corner) = clear_from {
        for primitive in &mut primitives {
            let clip = &mut primitive.clip_rect;
            if clip.max.x > corner.x + 0.5 {
                clip.max.y = clip.max.y.min(corner.y).max(clip.min.y);
            }
        }
    }
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [target.size.0, target.size.1],
        pixels_per_point: output.pixels_per_point,
    };
    let Gpu {
        device,
        queue,
        renderer,
        ..
    } = gpu;
    let Some((_, renderer)) = renderer.as_mut() else {
        return;
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Turu UI"),
    });
    let mut buffers = renderer.update_buffers(device, queue, &mut encoder, &primitives, &screen);
    {
        let view = frame.texture.create_view(&Default::default());
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                label: Some("Turu UI"),
                ..Default::default()
            })
            .forget_lifetime();
        renderer.render(&mut pass, &primitives, &screen);
    }
    buffers.push(encoder.finish());
    queue.submit(buffers);
    for id in &output.textures_delta.free {
        renderer.free_texture(id);
    }
    gpu.queue.present(frame);
}

/// Tells Kotlin where the game goes (`Bridge.gameInsets(left, top)`, pixels); false when it
/// couldn't.
fn game_insets((left, top): (u32, u32)) -> bool {
    with_bridge(|env| {
        Bridge::game_insets(env, left as i32, top as i32)?;
        Ok(())
    })
}

/// After a frame: shows, updates or hides the native field to match Turu's focused text box
/// (`Bridge.showUiField`, `updateUiField`, `hideUiField`). True while it's up.
fn sync_field(field: &mut NativeField, egui: &egui::Context) -> bool {
    match field.sync(native_field::take_focused(egui)) {
        Some(Change::Show(focused)) => {
            let kind = match focused.kind {
                Kind::Line => 0,
                Kind::Password => 1,
                Kind::Lines => 2,
                Kind::Number => 3,
            };
            let contents = &focused.contents;
            with_bridge(|env| {
                let text = env.new_string(&contents.text)?;
                let hint = env.new_string(&focused.hint)?;
                Bridge::show_ui_field(
                    env,
                    &text,
                    contents.start as i32,
                    contents.end as i32,
                    kind,
                    &hint,
                )?;
                Ok(())
            });
        }
        Some(Change::Update(contents)) => {
            with_bridge(|env| {
                let text = env.new_string(&contents.text)?;
                Bridge::update_ui_field(env, &text, contents.start as i32, contents.end as i32)?;
                Ok(())
            });
        }
        Some(Change::Hide) => {
            with_bridge(|env| {
                Bridge::hide_ui_field(env)?;
                Ok(())
            });
        }
        None => {}
    }
    field.is_shown()
}

/// Brings the soft keyboard up for the UI's text box, or down (`Bridge.softKeyboard(shown)`).
fn soft_keyboard(shown: bool) -> bool {
    with_bridge(|env| {
        Bridge::soft_keyboard(env, shown)?;
        Ok(())
    })
}

/// `Bridge.copyText(text)`: egui's Copy, cut to what Android's clipboard takes in one go, as
/// the Ruffle build's `copy_text`.
fn copy_text(text: &str) {
    let text = shareable(text, SHARE_BYTES);
    with_bridge(|env| {
        let text = env.new_string(&text)?;
        Bridge::copy_text(env, &text)?;
        Ok(())
    });
}

/// Runs `work` with Kotlin's `Bridge` on this thread; false when it couldn't.
fn with_bridge(work: impl FnOnce(&mut Env) -> jni::errors::Result<()>) -> bool {
    let Some(vm) = BRIDGE.get() else {
        return false;
    };
    crate::android::attach(vm, work)
        .inspect_err(|e| tracing::warn!("A call to Kotlin's Bridge failed: {e}"))
        .is_ok()
}

/// egui's fonts, then Android's for what they lack (arrows, symbols), as the Ruffle build's
/// (`android/src/screen.rs`). Each group is the first of its files that's there.
fn system_fonts() -> egui::FontDefinitions {
    const GROUPS: [&[&str]; 2] = [
        &[
            "RobotoStatic-Regular.ttf",
            "Roboto-Regular.ttf",
            "DroidSans.ttf",
        ],
        &["NotoSansSymbols-Regular-Subsetted.ttf"],
    ];
    let mut fonts = egui::FontDefinitions::default();
    for files in GROUPS {
        let found = files.iter().find_map(|&file| {
            let data = std::fs::read(std::path::Path::new("/system/fonts").join(file)).ok()?;
            Some((file, data))
        });
        let Some((file, data)) = found else {
            tracing::warn!("No system font of {files:?}");
            continue;
        };
        fonts.font_data.insert(
            file.to_owned(),
            std::sync::Arc::new(egui::FontData::from_owned(data)),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push(file.to_owned());
    }
    turu_egui::gui::turu::theme::add_symbol_font(&mut fonts);
    fonts
}
