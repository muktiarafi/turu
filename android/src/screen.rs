//! What's on screen, as the desktop's `gui/controller.rs` does it: the game draws into a texture
//! of its own ([`MovieTexture`]), and each frame that texture is drawn below Turu's nav bar with
//! the bot windows (`turu_egui::gui::turu`, egui) over it. Everything here lives on the
//! engine thread, which runs the player (`crate::ENGINE_TLS`).
//!
//! The GPU is set up without a window ([`gpu`]), so the game can run before one exists (started
//! by the service after Android killed the app). A window gets a screen and a surface; a new
//! window only a new surface; the player's renderer and its texture stay. Each finger goes
//! to the UI when it comes down on it (the nav bar, a window), else to the game; keys go to the UI
//! while one of its text boxes has the focus, which also brings up the soft keyboard.
//!
//! The screen is drawn after each tick, unless the game is behind ([`Screen::behind`]). With frame
//! interpolation on (Options > Application) it's presented on every refresh of the display
//! instead, with a new in-between picture on every n-th refresh, paced as on the desktop
//! (`turu_frontend::pacing`, [`Screen::step`]).

use crate::input::{self, Key, Touch};
use ndk::native_window::NativeWindow;
use ruffle_core::events::TouchPhase;
use ruffle_core::{Player, PlayerEvent};
use ruffle_render::backend::ViewportDimensions;
use ruffle_render_wgpu::backend::{
    WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device,
};
use ruffle_render_wgpu::descriptors::Descriptors;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use turu_egui::gui::turu::TuruUi;
use turu_frontend::engine::Step;
pub use turu_frontend::movie_texture::{Blit, MovieTexture};
use turu_frontend::pacing::{self, Pacing};
use turu_frontend::touch::GameTouches;
use turu_frontend::turu;
use turu_frontend::window_target::{PaintTicket, WindowTarget};

/// The longest the screen goes undrawn while the game is behind (see [`Screen::behind`]).
const MAX_DRAW_GAP: Duration = Duration::from_millis(250);
/// The shortest time between two draws of the UI alone, between the game's frames (30 a second).
const UI_FRAME: Duration = Duration::from_millis(33);

/// The longest a window being configured waits for the paints still to come: the next try is
/// [`CONFIGURE_AGAIN`] later, and meanwhile the game goes on.
const CONFIGURE_WAIT: Duration = Duration::from_millis(50);
const CONFIGURE_AGAIN: Duration = Duration::from_millis(250);
/// The longest a window going away waits for them (a render thread stuck on a lost device).
const DETACH_WAIT: Duration = Duration::from_secs(2);

/// The window's surface and the window.
type Target = WindowTarget<WindowSurface, NativeWindow>;

/// The graphics API: `--graphics` in `turu-args.txt`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Graphics {
    /// OpenGL ES, else Vulkan (docs/GL_RENDERER_PROPOSAL.md, G4: phones whose Vulkan driver
    /// crashes or runs out of memory, the Redmi 10's Mali-G52 among them, had nothing to fall
    /// back to). Crashes with OpenGL ES don't put Vulkan first
    /// (`gl_guard::VULKAN_AFTER_CRASHES`).
    Auto,
    Vulkan,
    Gl,
}

impl Graphics {
    /// `--graphics`' value (and `graphics.txt`'s).
    pub fn arg(self) -> &'static str {
        match self {
            Graphics::Auto => "auto",
            Graphics::Vulkan => "vulkan",
            Graphics::Gl => "gl",
        }
    }

    pub fn from_arg(arg: &str) -> Option<Self> {
        match arg.to_ascii_lowercase().as_str() {
            "auto" | "" => Some(Graphics::Auto),
            "vulkan" => Some(Graphics::Vulkan),
            "gl" | "gles" | "opengl" => Some(Graphics::Gl),
            _ => None,
        }
    }
}

pub struct Screen {
    descriptors: Arc<Descriptors>,
    /// The window's surface, while there is a window, with a reference to the window of its own:
    /// the engine may still draw after the shell gave up waiting for it.
    /// Shared with the paint of a frame, which may run on ruffle-aqw's render thread (see
    /// [`Paint`]).
    target: Option<Arc<Target>>,
    format: wgpu::TextureFormat,
    /// The window, in pixels.
    size: (u32, u32),
    pixels_per_point: f32,
    blit: Arc<Blit>,
    pipeline: wgpu::RenderPipeline,
    egui: egui::Context,
    /// Shared with the paint of a frame (see [`Paint`]).
    egui_renderer: Arc<Mutex<egui_wgpu::Renderer>>,
    /// The game's texture's bind group for the blit, and the render thread's target state it
    /// was read at (`render_thread::target_state`; None without a render thread, read each
    /// time then): reading it again would wait for the picture being recorded.
    movie: Option<(Option<u64>, wgpu::BindGroup)>,
    ui: TuruUi,
    events: Vec<egui::Event>,
    started: Instant,
    /// The fingers that came down on the UI (the others are the game's).
    ui_fingers: Vec<i32>,
    /// The fingers on the game, as its one mouse.
    game_touches: GameTouches,
    /// The fingers on the game that are Flash touch points instead (`Player::handle_touch`):
    /// ones that came while another held the mouse, onto something listening for `touchBegin`.
    touch_points: Vec<(i32, (f64, f64))>,
    /// The finger egui follows.
    egui_finger: Option<EguiFinger>,
    keyboard_shown: bool,
    /// Whether a text box of the UI had the focus in the last frame (egui asked for IME then).
    /// Not `egui_wants_keyboard_input`: that's true for any focused widget, such as a modal's
    /// button, which would bring the keyboard up over the modal.
    ui_typing: bool,
    /// The game's focused text field, as a native one above the keyboard.
    pub game_field: crate::game_field::GameField,
    /// Turu's focused text box, as a native one above the keyboard.
    ui_field: crate::ui_field::UiField,
    /// The game's viewport, last set, and Performance mode's share of the game's area's width and
    /// height it was drawn at (`crate::render_scale`): touches on the game are scaled by it.
    movie_size: (u32, u32),
    render_scale: f64,
    /// The game's pictures over 5-second windows, for the graphics tips (`turu_frontend::graphics_tips`).
    pictures: turu_frontend::graphics_tips::PictureCount,
    /// The game's pictures drawn since `fps_since`, and the last second's rate, for Show FPS.
    fps_frames: u32,
    fps_since: Instant,
    fps: f32,
    /// Frame interpolation's pacing, with the display's refresh rate.
    pacing: Pacing,
    /// The display's refresh rate the pacing has (mHz), 0 before the first.
    refresh_millihertz: u32,
    /// When the last draw started.
    draw_started: Instant,
    /// When the last draw for the game's frames started (a draw of the UI alone isn't one): what
    /// the game's own draws are paced by ([`Screen::step`], [`Screen::behind`]).
    picture_started: Instant,
    /// How long a draw of a new picture holds the engine thread, averaged over the last few
    /// ([`Screen::draw_picture`]): what [`Screen::behind`] weighs against the next frame.
    draw_cost: Duration,
    /// When the last tick started ([`Screen::behind`]).
    ticked_at: Instant,
    /// When the UI wants drawing again (egui's repaint delay after the last draw), if it does.
    ui_due: Option<Instant>,
    /// Whether a newly created or attached surface still needs its first paint.
    surface_dirty: bool,
    /// Whether the surface's last `configure` worked, and when to try again if it didn't
    /// ([`Screen::configure`]).
    configured: bool,
    retry_configure: Instant,
    /// The refresh rate last asked of the activity for the game's frame rate (Hz, 0: the system's
    /// choice); `None` until asked in this window.
    asked_refresh: Option<u32>,
    /// The surface frame rate last passed to `ANativeWindow_setFrameRate` (Hz, 0: platform
    /// default); `None` until set in this window.
    asked_surface_fps: Option<u32>,
    /// Accumulated engine-thread draw duration since the last SWF frame tick, reported to ADPF.
    perf_hint_draw: Option<Duration>,
    /// Whether a SWF frame tick skipped its draw because the game was behind.
    last_draw_skipped: bool,
}

/// Whether this phone's Vulkan is no way out of OpenGL ES's crashes
/// (`turu_frontend::gl_guard::vulkan_is_worse`). Asks OpenGL ES's adapter, which got as far as the
/// first picture on this phone; the Vulkan driver in question may crash when asked.
fn vulkan_is_worse() -> bool {
    let instance = create_wgpu_instance(wgpu::Backends::GL, Default::default(), None);
    let adapter =
        futures::executor::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }));
    adapter.is_ok_and(|adapter| {
        let info = adapter.get_info();
        turu_frontend::gl_guard::vulkan_is_worse(info.vendor, &info.name)
    })
}

/// The GPU, set up without a window (the API `graphics` asks for), the blit the screen draws the
/// game with, and the renderer the player draws with, at `size`. None when no API works.
/// `vulkan_first`: Automatic tries Vulkan before OpenGL ES (`gl_guard`, whose fallback is off now),
/// unless it's worse there.
pub fn gpu(
    graphics: Graphics,
    vulkan_first: bool,
    size: (u32, u32),
) -> Option<(Arc<Descriptors>, Arc<Blit>, WgpuRenderBackend<MovieTexture>)> {
    let keep_gl = vulkan_first && graphics == Graphics::Auto && vulkan_is_worse();
    if keep_gl {
        turu::bot().logs.debug.push(
            "Graphics: OpenGL ES first after all: Vulkan is worse on this phone's PowerVR graphics",
        );
    }
    let vulkan_first = vulkan_first && !keep_gl;
    let tries: &[wgpu::Backends] = match graphics {
        Graphics::Auto if vulkan_first => &[wgpu::Backends::VULKAN, wgpu::Backends::GL],
        Graphics::Auto => &[wgpu::Backends::GL, wgpu::Backends::VULKAN],
        Graphics::Vulkan => &[wgpu::Backends::VULKAN],
        Graphics::Gl => &[wgpu::Backends::GL],
    };
    let descriptors = tries.iter().find_map(|&backend| {
        let instance = create_wgpu_instance(backend, Default::default(), None);
        let made = futures::executor::block_on(request_adapter_and_device(
            backend,
            &instance,
            None,
            wgpu::PowerPreference::HighPerformance,
        ));
        match made {
            Ok((adapter, device, queue)) => {
                // In the debug log too (Diagnostics > Logs, and its Share), not only logcat: a
                // driver that misdraws says nothing, so a report needs to say which one it was.
                let info = adapter.get_info();
                turu::bot().logs.debug.push(format!(
                    "Graphics: {} on {} ({:?}, vendor {:#06x}, device {:#06x}); driver {} {}",
                    info.backend.to_str(),
                    info.name,
                    info.device_type,
                    info.vendor,
                    info.device,
                    info.driver,
                    info.driver_info,
                ));
                // A phone's graphics are built in: the graphics tips apply.
                turu_frontend::graphics_tips::set_built_in_chip(&info.name);
                let descriptors = Descriptors::new(instance, adapter, device, queue);
                // The API version, flags and limits the renderer depends on.
                turu::bot().logs.debug.push(descriptors.device_summary());
                // Whether Mugetsu's compute blur is on, and the device's limits it depends on
                // (docs/ANDROID.md, "Misdrawing"): nothing else says whether its switch did
                // anything.
                let limits = &descriptors.limits;
                turu::bot().logs.debug.push(format!(
                    "Drawing: compute blur {}; storage buffers {}, storage textures {}, compute \
                     workgroups {} of {} invocations; GPU timestamps {}",
                    if descriptors.filters.batch.blur_sums(&descriptors) {
                        "on"
                    } else {
                        "off"
                    },
                    limits.max_storage_buffers_per_shader_stage,
                    limits.max_storage_textures_per_shader_stage,
                    limits.max_compute_workgroups_per_dimension,
                    limits
                        .max_compute_invocations_per_workgroup
                        .min(limits.max_compute_workgroup_size_x),
                    // What `RUFFLE_GPU_TIMING` needs.
                    if descriptors
                        .device
                        .features()
                        .contains(wgpu::Features::TIMESTAMP_QUERY)
                    {
                        "yes"
                    } else {
                        "no"
                    },
                ));
                Some(Arc::new(descriptors))
            }
            Err(e) => {
                turu::bot()
                    .logs
                    .debug
                    .push(format!("Graphics: {backend:?} failed: {e}"));
                None
            }
        }
    })?;
    let blit = Arc::new(Blit::new(&descriptors.device));
    let target = MovieTexture::new(blit.clone(), &descriptors.device, size.0, size.1);
    match WgpuRenderBackend::new(descriptors.clone(), target) {
        Ok(renderer) => Some((descriptors, blit, renderer)),
        Err(e) => {
            tracing::error!("Couldn't make the game's renderer: {e}");
            None
        }
    }
}

/// How far a finger on the game moves, in points, before it's dragging ([`GameTouches`]).
const TAP_SLOP: f32 = 6.0;

/// The finger egui follows, in window pixels.
#[derive(Clone, Copy)]
struct EguiFinger {
    id: i32,
    /// Whether it came down on the UI.
    on_ui: bool,
    at: (f64, f64),
}

impl Screen {
    /// The screen in `window`, on the GPU [`gpu`] set up. None when the window can't be drawn in.
    pub fn new(
        descriptors: Arc<Descriptors>,
        blit: Arc<Blit>,
        window: &NativeWindow,
        pixels_per_point: f32,
    ) -> Option<Self> {
        if let Some(why) = ruffle_render_wgpu::device_lost() {
            tracing::warn!("Skipping screen setup because the GPU device is lost: {why}");
            return None;
        }
        // SAFETY: the target keeps a reference to the window as long as the surface.
        let surface = match unsafe {
            descriptors
                .wgpu_instance
                .create_surface_unsafe(crate::surface_target(window))
        } {
            Ok(surface) => WindowSurface::new(surface, &descriptors),
            Err(e) => {
                tracing::error!("Couldn't draw in the window: {e}");
                return None;
            }
        };
        let formats = surface.get_capabilities(&descriptors.adapter).formats;
        let format = [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
        ]
        .into_iter()
        .find(|f| formats.contains(f))
        .or_else(|| formats.first().copied())?;
        let pipeline = blit.pipeline(&descriptors.device, format);
        let egui = egui::Context::default();
        egui.set_fonts(system_fonts());
        let egui_renderer = egui_wgpu::Renderer::new(
            &descriptors.device,
            format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );
        let screen = Self {
            descriptors,
            target: Some(WindowTarget::new(surface, window.clone())),
            format,
            size: crate::window_size(window),
            pixels_per_point,
            blit,
            pipeline,
            egui,
            egui_renderer: Arc::new(Mutex::new(egui_renderer)),
            movie: None,
            ui: TuruUi::new(),
            events: Vec::new(),
            started: Instant::now(),
            ui_fingers: Vec::new(),
            game_touches: GameTouches::new(f64::from(TAP_SLOP * pixels_per_point)),
            touch_points: Vec::new(),
            egui_finger: None,
            keyboard_shown: false,
            ui_typing: false,
            game_field: Default::default(),
            ui_field: Default::default(),
            movie_size: (0, 0),
            render_scale: 1.0,
            pictures: Default::default(),
            fps_frames: 0,
            fps_since: Instant::now(),
            fps: 0.0,
            pacing: Pacing::new(),
            refresh_millihertz: 0,
            draw_started: Instant::now(),
            picture_started: Instant::now(),
            draw_cost: Duration::ZERO,
            ticked_at: Instant::now(),
            ui_due: Some(Instant::now()),
            surface_dirty: true,
            configured: false,
            retry_configure: Instant::now(),
            asked_refresh: None,
            asked_surface_fps: None,
            perf_hint_draw: None,
            last_draw_skipped: false,
        };
        let mut screen = screen;
        screen.configure();
        screen.say_target();
        Some(screen)
    }

    /// Configures the surface for the window's size. A failed `configure` isn't fatal: wgpu
    /// reports the error but leaves the surface without its error sink, and the next
    /// `get_current_texture` then aborted (Sentry TURU-ANDROID-9: an Infinix back in front after
    /// running out of GPU memory; TURU-ANDROID-8: an OPPO whose window "does not support the
    /// adapter's queue family", one going away). So it runs in error scopes; until it works, the
    /// screen isn't drawn and `draw` tries again once a second ([`CONFIGURE_AGAIN`] after waiting
    /// for a paint in vain).
    fn configure(&mut self) {
        let Some(target) = self.target.as_ref().filter(|target| !target.retired()) else {
            self.configured = false;
            return;
        };
        // Not under a paint still to come, which may hold the surface's texture (wgpu can't
        // configure it then). Nothing new is drawn until it is, so a late paint is the last.
        if !target.drained(CONFIGURE_WAIT) {
            self.configured = false;
            self.surface_dirty = true;
            self.retry_configure = Instant::now() + CONFIGURE_AGAIN;
            return;
        }
        // Said by a paint done by now: it belonged to the previous configuration.
        target.take_lost();
        // Nor while the render thread submits (`render_thread::reconfiguring`).
        let _gate = ruffle_render_wgpu::render_thread::reconfiguring();
        let device = &self.descriptors.device;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        target.surface().configure(
            device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: self.size.0,
                height: self.size.1,
                present_mode: Default::default(),
                desired_maximum_frame_latency: 2,
                alpha_mode: Default::default(),
                view_formats: Vec::new(),
            },
        );
        let error = pop_error_scope(memory).or(pop_error_scope(validation));
        self.configured = error.is_none();
        if !self.configured {
            // Keep `next_ui_draw` scheduling retries at `retry_configure` even while idle.
            self.surface_dirty = true;
        }
        self.retry_configure = Instant::now() + Duration::from_secs(1);
        if let Some(error) = error {
            tracing::warn!(
                target: "ruffle_aqw_perf",
                "Couldn't set up the window for drawing ({}x{}); trying again: {error}",
                self.size.0,
                self.size.1
            );
        }
    }

    /// Lets the window go: the paints still to come draw nothing in it any more. One that still has
    /// the surface after [`DETACH_WAIT`] takes it along, and lets it go ([`WindowSurface`]).
    /// Whether it's let go.
    fn drop_surface(&mut self) -> bool {
        let Some(target) = self.target.take() else {
            return true;
        };
        target.retire();
        self.configured = false;
        let drained = target.drained(DETACH_WAIT);
        if !drained {
            tracing::warn!("A picture is still drawn in the window that went away");
        }
        drained
    }

    /// The target can be retired before the engine gets to the detach (`window::detach`).
    fn say_target(&self) {
        if let Some(target) = &self.target {
            crate::window::draws_in(target.retirer());
        }
    }

    /// Draws in `window` from now on (unless it already does: Vulkan allows one surface a window).
    /// Whether there's a surface in it: one that can't be configured yet is, [`Screen::step`] tries
    /// that again.
    pub fn attach(&mut self, window: &NativeWindow) -> bool {
        if self
            .target
            .as_ref()
            .is_some_and(|target| !target.retired() && target.window().ptr() == window.ptr())
        {
            return true;
        }
        self.detach();
        if let Some(why) = ruffle_render_wgpu::device_lost() {
            tracing::warn!("Not attaching new window: GPU device was lost ({why})");
            return false;
        }
        // SAFETY: the target keeps a reference to the window as long as the surface.
        match unsafe {
            self.descriptors
                .wgpu_instance
                .create_surface_unsafe(crate::surface_target(window))
        } {
            Ok(surface) => {
                let surface = WindowSurface::new(surface, &self.descriptors);
                self.target = Some(WindowTarget::new(surface, window.clone()));
                self.say_target();
                // A new window (the activity came back): its display mode is asked for again.
                self.asked_refresh = None;
                self.asked_surface_fps = None;
                self.size = crate::window_size(window);
                self.configure();
                self.surface_dirty = true;
                self.request_repaint();
                true
            }
            Err(e) => {
                tracing::error!("Couldn't draw in the new window: {e}");
                false
            }
        }
    }

    /// The window was asked back, and the engine gets to that next ([`Screen::detach`]): it isn't
    /// configured or drawn in any more.
    fn going_away(&self) -> bool {
        self.target.as_ref().is_some_and(|target| target.retired())
    }

    /// Whether the slot is on screen (it has the shell's surface to draw in).
    pub fn has_surface(&self) -> bool {
        self.target.is_some()
    }

    /// Draws the UI again soon (the shell's tab list changed, say).
    pub fn request_repaint(&mut self) {
        self.ui_due = Some(Instant::now());
    }

    /// The window is going away: no more drawing in it. Whether it's let go.
    pub fn detach(&mut self) -> bool {
        if let Some(target) = &self.target {
            crate::perf_hint::set_window_frame_rate(target.window(), 0.0);
        }
        let gone = self.drop_surface();
        self.asked_surface_fps = None;
        self.perf_hint_draw = None;
        self.last_draw_skipped = false;
        self.surface_dirty = false;
        self.keyboard_shown = false;
        gone
    }

    /// Android said the window may have changed (resized, content rect or configuration changed).
    /// Only a new size reconfigures the surface: that drops its pictures, and some drivers then
    /// show black until the next draw (up to a SWF frame, ~40 ms, later), so the game flickered
    /// on every inset change (the keyboard, the system bars). A new size is drawn right away.
    pub fn resize(&mut self, player: &mut Player) {
        let Some(target) = self.target.as_ref().filter(|target| !target.retired()) else {
            return;
        };
        let size = crate::window_size(target.window());
        if size == self.size {
            return;
        }
        tracing::info!(
            "window now {}x{} (was {}x{})",
            size.0,
            size.1,
            self.size.0,
            self.size.1
        );
        self.size = size;
        // (Nothing is configured or drawn on a lost GPU device: `draw`.)
        if ruffle_render_wgpu::device_lost().is_some() {
            return;
        }
        self.configure();
        if self.target.is_some() {
            self.draw(player, true);
        }
    }

    /// What of Turu is above the game (the tab strip, with tabs), in pixels.
    fn top(&self) -> f32 {
        turu_egui::gui::top_height() as f32 * self.pixels_per_point
    }

    /// Turu's nav rail left of the game, in pixels: the game keeps the screen's height.
    fn left(&self) -> f32 {
        turu_egui::gui::left_width() as f32 * self.pixels_per_point
    }

    /// The game's part of the window, in pixels.
    fn movie_area(&self) -> (u32, u32) {
        let top = self.top().round() as u32;
        let left = self.left().round() as u32;
        (
            self.size.0.saturating_sub(left).max(1),
            self.size.1.saturating_sub(top).max(1),
        )
    }

    /// A finger: the UI's when it comes down on the nav rail or on a window, menu or popup, else
    /// the game's. The root UI covers the whole screen on egui's background layer, so that layer
    /// doesn't count. The game's fingers share its one mouse ([`GameTouches`]: a finger tapping a
    /// skill button while another drags the joystick); a finger that comes while another holds
    /// the mouse is first a Flash touch point, and only a tap when nothing under it listens for
    /// touches (AQW's dash button and keys do, and dash in the joystick's direction). egui follows one finger, the first one
    /// down, or one on the UI over one on the game (a tap on the nav bar while the joystick is
    /// held); it sees the game's too: one on the game closes an open menu, as a click elsewhere
    /// does on the desktop.
    pub fn touch(&mut self, player: &mut Player, touch: Touch) {
        let top = f64::from(self.top());
        let left = f64::from(self.left());
        // In the game's own pixels: fewer in Performance mode (see `draw`).
        let scale = self.render_scale;
        let mouse = match touch {
            Touch::Down(id, x, y) => {
                let pos = egui::pos2(
                    x as f32 / self.pixels_per_point,
                    y as f32 / self.pixels_per_point,
                );
                let on_layer = self
                    .egui
                    .layer_id_at(pos)
                    .is_some_and(|layer| layer.order != egui::Order::Background);
                let on_ui = y < top || x < left || on_layer;
                match self.egui_finger {
                    Some(finger) if finger.on_ui || !on_ui => {}
                    other => {
                        if let Some(finger) = other {
                            self.egui_touch(egui::TouchPhase::End, finger.at);
                        }
                        self.egui_finger = Some(EguiFinger {
                            id,
                            on_ui,
                            at: (x, y),
                        });
                        self.egui_touch(egui::TouchPhase::Start, (x, y));
                    }
                }
                if on_ui {
                    self.ui_fingers.push(id);
                    Vec::new()
                } else if self.game_touches.holding()
                    && player.handle_touch(
                        TouchPhase::Begin,
                        id,
                        (x - left) * scale,
                        (y - top) * scale,
                    )
                {
                    self.touch_points.push((id, (x, y)));
                    Vec::new()
                } else {
                    self.game_touches.down(id, x, y)
                }
            }
            Touch::Move(id, x, y) => {
                // A finger on the game moves without egui: each move would draw the UI alone
                // (`next_ui_draw`), dozens a second while the joystick is held.
                if let Some(finger) = self.egui_finger.as_mut().filter(|finger| finger.id == id) {
                    finger.at = (x, y);
                    if finger.on_ui {
                        self.egui_touch(egui::TouchPhase::Move, (x, y));
                    }
                }
                if let Some((_, at)) = self
                    .touch_points
                    .iter_mut()
                    .find(|(finger, _)| *finger == id)
                {
                    *at = (x, y);
                    player.handle_touch(
                        TouchPhase::Move,
                        id,
                        (x - left) * scale,
                        (y - top) * scale,
                    );
                    Vec::new()
                } else if self.ui_fingers.contains(&id) {
                    Vec::new()
                } else {
                    self.game_touches.moved(id, x, y)
                }
            }
            Touch::Up(id, x, y) => {
                if self.egui_finger.is_some_and(|finger| finger.id == id) {
                    self.egui_finger = None;
                    self.egui_touch(egui::TouchPhase::End, (x, y));
                }
                if let Some(i) = self
                    .touch_points
                    .iter()
                    .position(|&(finger, _)| finger == id)
                {
                    self.touch_points.swap_remove(i);
                    player.handle_touch(TouchPhase::End, id, (x - left) * scale, (y - top) * scale);
                    Vec::new()
                } else if let Some(i) = self.ui_fingers.iter().position(|&finger| finger == id) {
                    self.ui_fingers.swap_remove(i);
                    Vec::new()
                } else {
                    self.game_touches.up(id, x, y)
                }
            }
            Touch::Cancel => {
                if let Some(finger) = self.egui_finger.take() {
                    self.egui_touch(egui::TouchPhase::Cancel, finger.at);
                }
                self.ui_fingers.clear();
                for (id, (x, y)) in std::mem::take(&mut self.touch_points) {
                    player.handle_touch(TouchPhase::End, id, (x - left) * scale, (y - top) * scale);
                }
                self.game_touches.cancel()
            }
        };
        for mouse in mouse {
            player.handle_event(input::player_event(mouse, left, top, scale));
        }
    }

    fn egui_touch(&mut self, phase: egui::TouchPhase, (x, y): (f64, f64)) {
        self.events
            .extend(input::egui_events(phase, x, y, self.pixels_per_point));
    }

    /// A key: the UI's while a text box of it has the focus, else the game's (and egui's, e.g. Escape). A game text field
    /// takes no more characters once it's full ([`crate::game_field::MAX_CHARS`]).
    pub fn key(&mut self, player: &mut Player, key: &Key) {
        if self.ui_typing {
            self.events.extend(key.egui_events());
            return;
        }
        // egui sees the press too (no text: nothing types into a window).
        self.events.extend(key.egui_key_events());
        let full =
            key.typed.is_some() && key.control.is_none() && crate::game_field::is_full(player);
        for event in key.player_events() {
            if !(full && matches!(event, PlayerEvent::TextInput { .. })) {
                player.handle_event(event);
            }
        }
    }

    /// After a tick, or at the time it asked for: draws, and with frame interpolation on says
    /// when to draw next. Without interpolation the screen is drawn after each tick (the game
    /// rendered again when it changed). With it, it's presented on every refresh of the display
    /// (presenting waits for vsync), with a new in-between picture when [`Pacing`] says one is
    /// due; ticks only plan (as the desktop's `pace_interpolation`).
    pub fn step(&mut self, player: &mut Player, step: Step) -> Option<Instant> {
        if let Step::Ticked {
            frame_ms,
            frames,
            started,
        } = step
        {
            self.ticked_at = started;
            if let Some(tick_ms) = frame_ms
                && frames > 0
            {
                self.pacing.record_frame(tick_ms / frames as f64);
            }
        }
        // The graphics tips count only windows in which the game's pictures were drawn all along,
        // one per game frame: not without a window (another slot on screen), in Headless Mode,
        // with frame interpolation (its in-between pictures), or while the phone cools (drawn
        // lightly for heat: `thermal.rs`, which would otherwise be offered Performance mode for
        // good).
        if self.target.is_none()
            || turu::headless_mode()
            || ruffle_core::frame_interpolation::enabled()
            || crate::thermal::cooling()
        {
            self.pictures.not_shown();
        }
        self.target.as_ref()?;
        self.prefer_refresh_rate(player.frame_rate());
        // Headless Mode's screen hides the game: nothing to interpolate.
        let interpolating = ruffle_core::frame_interpolation::enabled()
            && player.is_playing()
            && !turu::headless_mode()
            && {
                self.update_refresh_rate();
                self.pacing.plan(Instant::now(), player.frame_rate())
            };
        self.sync_surface_frame_rate(player.frame_rate(), interpolating);
        match (step, interpolating) {
            (Step::Ticked { frames, .. }, false) => {
                // An AS3 timer-only tick with nothing new to render: don't run a wasted egui +
                // swapchain pass or overwrite `picture_started` (which would skip a real frame
                // arriving less than 0.75 refreshes later), unless a newly attached surface or a
                // due UI repaint is waiting (otherwise rapid timers would starve `Step::Due`).
                if !player.needs_render() {
                    if self.surface_dirty
                        || self.ui_due.is_some_and(|due| {
                            due.max(self.draw_started + UI_FRAME) <= Instant::now()
                        })
                    {
                        self.draw_picture(player, false);
                    }
                    return self.next_ui_draw();
                }
                // Faster than the display (Set FPS above its refresh rate): presenting each tick
                // would wait for vsync and hold the game back to the display's rate. The game
                // ticks at its rate and the screen shows the newest picture once a refresh.
                self.update_refresh_rate();
                let refresh = self.pacing.refresh_interval();
                if self.picture_started.elapsed() < refresh.mul_f32(0.75) {
                    return self.next_ui_draw();
                }
                if self.behind(player) {
                    // Counted only when an actual SWF frame ran on this tick: when a previous
                    // frame's draw was skipped, `needs_render()` stays true across subsequent
                    // timer-only ticks.
                    if frames > 0 {
                        crate::frame_perf::skipped();
                        self.last_draw_skipped = true;
                    }
                    return self.next_ui_draw();
                }
                self.picture_started = Instant::now();
                self.draw_picture(player, true);
                self.next_ui_draw()
            }
            // Turu: the UI is drawn on its own between the game's frames when it asks (a touch,
            // egui's animations, the logs while a script runs), as the desktop's window repaints
            // it: at Headless Mode's 2 FPS it was drawn only with the game's frames, 500 ms apart.
            // A game frame not drawn yet (its tick came too soon after the last picture, above) is
            // drawn with it, unless the game is behind.
            (Step::Due, false) => {
                if self.surface_dirty || self.ui_due.is_some_and(|due| due <= Instant::now()) {
                    let new_picture = player.needs_render() && !self.behind(player);
                    if new_picture {
                        self.picture_started = Instant::now();
                    }
                    self.draw_picture(player, new_picture);
                }
                self.next_ui_draw()
            }
            (Step::Event, false) => {
                if self.surface_dirty {
                    let new_picture = player.needs_render() && !self.behind(player);
                    if new_picture {
                        self.picture_started = Instant::now();
                    }
                    self.draw_picture(player, new_picture);
                }
                self.next_ui_draw()
            }
            (Step::Ticked { .. } | Step::Event, true) => {
                self.last_draw_skipped = false;
                Some(self.draw_started + self.pacing.refresh_interval() / 2)
            }
            (Step::Due, true) => {
                let started = Instant::now();
                let new_picture = self.pacing.new_picture_due(started);
                self.draw(player, new_picture);
                let took = started.elapsed();
                *self.perf_hint_draw.get_or_insert(Duration::ZERO) += took;
                self.last_draw_skipped = false;
                // Asked for right away, keeping the display's queue of pictures full so a busy
                // moment doesn't miss a refresh: the next present waits for its refresh.
                Some(self.draw_started + self.pacing.refresh_interval() / 2)
            }
        }
    }

    /// Returns `(drawn_engine, skipped_draw_estimate)` for ADPF frame reporting after a tick.
    pub fn take_perf_hint_step(&mut self) -> (Option<Duration>, Option<Duration>) {
        let skipped = std::mem::take(&mut self.last_draw_skipped);
        let drawn = self.perf_hint_draw.take();
        let estimate = if drawn.is_none() && skipped && !self.draw_cost.is_zero() {
            Some(self.draw_cost)
        } else {
            None
        };
        (drawn, estimate)
    }

    /// A 5-second window of the game's pictures that has ended, for the graphics tips
    /// (`graphics_tips::PictureCount::take`), with the most pictures a second the display shows
    /// (its refresh rate; `None` before it's known).
    pub fn take_picture_window(&mut self) -> Option<(Option<f64>, Option<f64>)> {
        let refresh =
            (self.refresh_millihertz > 0).then(|| f64::from(self.refresh_millihertz) / 1000.0);
        self.pictures.take().map(|fps| (fps, refresh))
    }

    /// The game's area in the window, in pixels, as last drawn.
    pub fn movie_size(&self) -> (u32, u32) {
        self.movie_size
    }

    /// When to draw the UI alone next, if it wants drawing: when egui asked, or now after input,
    /// but at most every [`UI_FRAME`].
    fn next_ui_draw(&mut self) -> Option<Instant> {
        // Nothing is drawn without a GPU device, nor in a window going away (`draw`).
        if self.going_away() || ruffle_render_wgpu::device_lost().is_some() {
            return None;
        }
        if self.surface_dirty {
            return Some(if self.configured {
                Instant::now()
            } else {
                self.retry_configure
            });
        }
        if !self.events.is_empty() {
            self.ui_due = Some(Instant::now());
        }
        self.ui_due.map(|due| due.max(self.draw_started + UI_FRAME))
    }

    /// [`Screen::draw`], timing how long a new picture holds the engine thread (handing it to the
    /// render thread, waiting for that thread's last one, the UI) into [`Screen::draw_cost`].
    fn draw_picture(&mut self, player: &mut Player, new_picture: bool) {
        let started = Instant::now();
        self.draw(player, new_picture);
        if new_picture {
            let took = started.elapsed();
            *self.perf_hint_draw.get_or_insert(Duration::ZERO) += took;
            self.last_draw_skipped = false;
            self.draw_cost = if self.draw_cost.is_zero() {
                took
            } else {
                // One-off slow draws (e.g. room-join shape tessellation) count at most 3x the
                // running average, matching `Pacing::record_draw`.
                let clamped = took.min(self.draw_cost.saturating_mul(3));
                (self.draw_cost * 3 + clamped) / 4
            };
        }
    }

    /// Whether to skip this tick's draw because the game is behind: the draw would still hold
    /// the engine thread when the game's next frame is due ([`Screen::draw_cost`]), or with a draw
    /// dearer than most of a frame, make it late by more than the game can take
    /// (`pacing::skip_draw`). A phone that
    /// renders a crowded room in more than a frame (50 ms on the emulator in battleon, 280
    /// render passes) otherwise ran one game frame per render (`Player::max_frames_per_tick`
    /// leaves no time to catch up), so the game itself played at 15-18 FPS instead of 30, in
    /// slow motion. Skipping the draws that would make the game later keeps it at full speed and
    /// draws as often as the rest of the time allows. A draw that fits before the next frame
    /// never skips; the screen is drawn at least every [`MAX_DRAW_GAP`].
    ///
    /// Turu: the movie's own frame time (`time_til_next_movie_frame`), not `time_til_next_frame`,
    /// which is clamped to the next AS3 timer: with "half a frame left" as the test, AQW's timers
    /// falling due soon skipped 17-21 draws a second on the emulator in a light room (a render
    /// ~5 ms), with nothing late. And the draw's own cost, not half a frame: in a crowded room
    /// (a render ~30 ms) the movie's time against half a frame drew more, and the game's hitches
    /// went up.
    ///
    /// Turu: a draw dearer than a frame never fits, and 0.4.0-beta.5 skipped all of those but
    /// the forced ones (`pacing::skip_draw` says more). The player counts the time to the next
    /// frame as of the tick's start, so the time since then ([`Screen::ticked_at`]) is taken off.
    fn behind(&self, player: &Player) -> bool {
        let frame = Duration::from_secs_f64(1.0 / player.frame_rate().max(1.0));
        player.is_playing()
            && self.picture_started.elapsed() < MAX_DRAW_GAP
            && pacing::skip_draw(
                player.time_til_next_movie_frame(),
                self.ticked_at.elapsed(),
                self.draw_cost,
                frame,
                self.pacing.frame_cost(),
                player.max_frames_per_tick(),
            )
    }

    /// A game running faster than 60 FPS (Options > Game > Set FPS) asks the activity for a display
    /// mode that keeps up with it: many 90 and 120 Hz phones hold an app at 60 Hz unless it asks.
    /// At 60 or less the system chooses again (saving battery).
    fn prefer_refresh_rate(&mut self, frame_rate: f64) {
        let want = if frame_rate > 61.0 {
            frame_rate.round() as u32
        } else {
            0
        };
        if self.asked_refresh != Some(want) {
            self.asked_refresh = Some(want);
            crate::ui::prefer_refresh_rate(want);
        }
    }

    /// Tells SurfaceFlinger the game's target frame rate (`ANativeWindow_setFrameRate`, API 30+)
    /// so the display can pick a refresh rate that divides it evenly; `0` lets the panel run at
    /// its own rate (Headless Mode or frame interpolation).
    fn sync_surface_frame_rate(&mut self, frame_rate: f64, interpolating: bool) {
        let want_hz = if turu::headless_mode() || interpolating || !frame_rate.is_finite() {
            0
        } else {
            frame_rate.clamp(1.0, 240.0).round() as u32
        };
        if self.asked_surface_fps != Some(want_hz)
            && let Some(window) = self.target.as_ref().map(|target| target.window())
        {
            crate::perf_hint::set_window_frame_rate(window, want_hz as f32);
            self.asked_surface_fps = Some(want_hz);
        }
    }

    /// The display's refresh rate, from the activity (`ui::refresh_millihertz`).
    fn update_refresh_rate(&mut self) {
        let millihertz = crate::ui::refresh_millihertz();
        if millihertz != self.refresh_millihertz {
            self.refresh_millihertz = millihertz;
            self.pacing.set_refresh_rate(millihertz);
            tracing::info!(target: "ruffle_aqw_perf", "display refreshes at {:.1} Hz", millihertz as f64 / 1000.0);
        }
    }

    /// Draws a frame, when there's a window: the game (rendered again with `new_picture`) below
    /// the bar, the UI over it.
    fn draw(&mut self, player: &mut Player, mut new_picture: bool) {
        let started = Instant::now();
        self.draw_started = started;
        // A lost GPU device draws nothing (`memory::gpu_lost`): configuring the window again
        // every second would only make warnings.
        if self.target.is_none() || self.going_away() || ruffle_render_wgpu::device_lost().is_some()
        {
            return;
        }
        // A surface the last paint found lost or out of date: reconfigure before queuing a new
        // game render so `player.render()` doesn't race `surface.configure()` on the render thread
        // or waste GPU work when the surface isn't configured yet.
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.take_lost())
            && self.configured
        {
            self.configure();
        }
        if !self.configured {
            if Instant::now() < self.retry_configure {
                return;
            }
            self.configure();
            if !self.configured {
                return;
            }
        }
        // The rail and the tab strip keep clear of a cutout (a punch-hole camera, held sideways).
        let (cutout_left, cutout_right) = crate::ui::cutout();
        turu_egui::gui::set_cutout(
            cutout_left as f32 / self.pixels_per_point,
            cutout_right as f32 / self.pixels_per_point,
        );
        let movie_size = self.movie_area();
        // Mugetsu 2.0.0's Performance mode: the game drawn with fewer pixels, stretched over its
        // area by the blit below (as a desktop's tab, `ClientScreen::draw`).
        let scale =
            turu_frontend::layout::effective_render_scale(movie_size, crate::render_scale());
        if movie_size != self.movie_size || scale != self.render_scale {
            self.movie_size = movie_size;
            self.render_scale = scale;
            turu_frontend::layout::set_drawn_movie(movie_size, scale);
            let drawn = |len: u32| ((f64::from(len) * scale).round() as u32).max(1);
            player.set_viewport_dimensions(ViewportDimensions {
                width: drawn(movie_size.0),
                height: drawn(movie_size.1),
                scale_factor: f64::from(self.pixels_per_point) * scale,
            });
            // The resize made the game's texture anew, empty: drawn without a new picture, it
            // flashed black (or stretched) until the next frame rendered.
            new_picture = true;
            tracing::info!(
                "game area now {}x{}, drawn at {:.0} %",
                movie_size.0,
                movie_size.1,
                scale * 100.0
            );
        }
        // With OpenGL ES and `current` in `RUFFLE_GL_LEVERS` (off by default), the GL context
        // stays current through the render and the UI's submit below (`with_gl_context_held`)
        // instead of being made current and released at each of their ~70 locks
        // (docs/GL_RENDERER_PROPOSAL.md, G5b). Not around configure or present.
        let descriptors = self.descriptors.clone();
        // Headless Mode's screen hides the game: it isn't rendered, as on the desktop (`app.rs`).
        if new_picture && !turu::headless_mode() {
            // The slot marks that it draws with OpenGL ES, if `gl_guard`'s fallback is on.
            crate::gl_guard::before_picture();
            if render_thread() {
                // Only handed to the render thread: recorded there while the game goes on.
                player.render();
            } else {
                ruffle_render_wgpu::with_gl_context_held(&descriptors.device, || player.render());
            }
            self.pictures.drawn();
            // Pictures of the game a second, for Show FPS (as a desktop tab counts them).
            self.fps_frames += 1;
            let elapsed = self.fps_since.elapsed().as_secs_f32();
            if elapsed >= 1.0 {
                self.fps = self.fps_frames as f32 / elapsed;
                self.fps_frames = 0;
                self.fps_since = Instant::now();
            }
            let took = started.elapsed();
            crate::frame_perf::add(crate::frame_perf::Phase::Render, took);
            // With the render thread, what a picture takes there (its last one), not the handing.
            let picture_ms = ruffle_render_wgpu::render_thread::picture_micros::<MovieTexture>(
                player.renderer(),
            )
            .map_or(took.as_secs_f64() * 1000.0, |micros| micros as f64 / 1000.0);
            self.pacing.record_draw(picture_ms);
        }

        let ui_started = Instant::now();
        let ppp = self.pixels_per_point;
        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size.0 as f32 / ppp, self.size.1 as f32 / ppp),
            )),
            time: Some(self.started.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            max_texture_side: Some(self.descriptors.limits.max_texture_dimension_2d as usize),
            ..Default::default()
        };
        if let Some(viewport) = raw_input.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.native_pixels_per_point = Some(ppp);
        }
        // The native field's Send, as Enter in Turu's text box (`ui_field.rs`).
        raw_input
            .events
            .extend(turu_egui::gui::turu::native_field::input_events(&self.egui));
        let top = self.top() / ppp;
        let keyboard = crate::ui::keyboard_height() as f32 / ppp;
        // The game's focused text field, as a native one above the keyboard (`game_field.rs`);
        // not while one of Turu's text boxes has it.
        self.game_field.sync(player, self.ui_field.is_shown());
        let fps = crate::show_fps().then_some(self.fps);
        let left = self.left() / ppp;
        let ui = &mut self.ui;
        let output = self.egui.run_ui(raw_input, |root| {
            ui.show_bar(root);
            if let Some(fps) = fps {
                turu_egui::gui::turu::fps_badge_at(root.ctx(), left, top, fps);
            }
            // In Android slots the native Compose shell renders HeadlessCockpit over the surface;
            // skip egui's cover so it doesn't paint invisibly or contend over SetPane / repaints.
            if turu::headless_mode() && crate::slots::slot().is_none() {
                turu_egui::gui::turu::show_headless_screen(root.ctx(), top);
            }
            ui.show_windows(root.ctx());
        });
        // Duration::MAX (nothing to animate or update) overflows: no draw wanted.
        self.ui_due = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        // Turu's text boxes are typed in through a native field (`ui_field.rs`); a text box that
        // isn't one of them (egui's own) gets the keyboard's keys, and moves up above it.
        let native = self.ui_field.sync(&self.egui);
        let ime = output.platform_output.ime.as_ref().filter(|_| !native);
        self.ui_typing = ime.is_some();
        crate::pan::follow_text_field(&self.egui, ime, self.size.1 as f32 / ppp, keyboard);
        self.soft_keyboard();
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                crate::platform::copy_text(text);
            }
        }

        let primitives = self.egui.tessellate(output.shapes, output.pixels_per_point);
        crate::frame_perf::add(crate::frame_perf::Phase::Ui, ui_started.elapsed());
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.size.0, self.size.1],
            pixels_per_point: output.pixels_per_point,
        };
        let movie = self.movie_bind_group(player).map(|bind_group| {
            (
                bind_group,
                [
                    self.left().round(),
                    self.top(),
                    movie_size.0 as f32,
                    movie_size.1 as f32,
                ],
            )
        });
        self.surface_dirty = false;
        let Some(target) = self.target.as_ref().map(WindowTarget::paint) else {
            return;
        };
        let paint = Paint {
            descriptors: descriptors.clone(),
            target,
            egui_renderer: self.egui_renderer.clone(),
            blit: self.blit.clone(),
            pipeline: self.pipeline.clone(),
            movie,
            size: self.size,
            primitives,
            screen,
            textures: output.textures_delta,
            started,
        };
        if render_thread() {
            // After the picture's own submit, on the render thread: the blit reads the picture.
            ruffle_render_wgpu::render_thread::run_after_picture::<MovieTexture>(
                player.renderer_mut(),
                Box::new(move || paint.run()),
            );
        } else {
            ruffle_render_wgpu::with_gl_context_held(&descriptors.device, move || paint.run());
        }
    }

    /// The game's texture's bind group for the blit, without waiting for the picture being
    /// recorded unless the texture may have changed (as a desktop tab, `ClientScreen`).
    fn movie_bind_group(&mut self, player: &mut Player) -> Option<wgpu::BindGroup> {
        use ruffle_render_wgpu::render_thread;
        let renderer = player.renderer_mut();
        let state = render_thread::target_state::<MovieTexture>(renderer);
        if let (Some(state), Some((Some(cached), bind_group))) = (state, &self.movie)
            && state == *cached
        {
            return Some(bind_group.clone());
        }
        let bind_group =
            render_thread::with_wgpu_backend::<MovieTexture, _>(renderer, |renderer| {
                renderer.target().bind_group.clone()
            })?;
        // (Reading it counts as a change of the target: the state after it is the one kept.)
        self.movie = Some((
            render_thread::target_state::<MovieTexture>(renderer),
            bind_group.clone(),
        ));
        Some(bind_group)
    }

    /// Turu's native text field and the UI's context (`ui_field.rs`).
    pub(crate) fn ui_field(&mut self) -> (&mut crate::ui_field::UiField, &egui::Context) {
        (&mut self.ui_field, &self.egui)
    }

    /// Brings the soft keyboard up while a text box of the UI has the focus.
    fn soft_keyboard(&mut self) {
        let wanted = self.ui_typing;
        if wanted != self.keyboard_shown {
            self.keyboard_shown = wanted;
            crate::ui::soft_keyboard(wanted);
        }
    }
}

impl Drop for Screen {
    /// The paints still to come draw nothing any more.
    fn drop(&mut self) {
        self.drop_surface();
    }
}

/// egui's fonts, then Android's for what they lack (arrows, symbols), as the desktop's
/// `load_system_fonts` adds the system's. Each group is the first of its files that's there.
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
        fonts
            .font_data
            .insert(file.to_owned(), Arc::new(egui::FontData::from_owned(data)));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push(file.to_owned());
    }
    turu_egui::gui::turu::theme::add_symbol_font(&mut fonts);
    fonts
}

/// The error a popped scope caught, if any. On native wgpu the future is ready at once, so it's
/// polled once here (an executor's `block_on` panics inside another executor).
fn pop_error_scope(scope: wgpu::ErrorScopeGuard) -> Option<wgpu::Error> {
    let future = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match std::future::Future::poll(future, &mut context) {
        std::task::Poll::Ready(error) => error,
        std::task::Poll::Pending => None,
    }
}

/// Whether the game's pictures are recorded on ruffle-aqw's render thread (`RUFFLE_RENDER_THREAD`,
/// docs/GL_RENDERER_PROPOSAL.md, "Step 4"): the GL replay then runs there too, beside the game's
/// scripts on this thread, and so does each frame's [`Paint`].
fn render_thread() -> bool {
    ruffle_render_wgpu::render_thread::enabled()
}

/// The end of a frame: egui's textures and buffers, the window's next picture, the game's
/// texture blitted into it with Turu's UI over it, submitted and presented. Made on the engine
/// thread; run there, or with the render thread after the game's picture has been submitted
/// (the blit reads it), on the render thread.
struct Paint {
    descriptors: Arc<Descriptors>,
    target: PaintTicket<WindowSurface, NativeWindow>,
    egui_renderer: Arc<Mutex<egui_wgpu::Renderer>>,
    blit: Arc<Blit>,
    pipeline: wgpu::RenderPipeline,
    /// The game's texture and where it goes (x, y, width, height in pixels).
    movie: Option<(wgpu::BindGroup, [f32; 4])>,
    size: (u32, u32),
    primitives: Vec<egui::ClippedPrimitive>,
    screen: egui_wgpu::ScreenDescriptor,
    textures: egui::TexturesDelta,
    /// When the draw started, for the perf log's draw time.
    started: Instant,
}

/// A window's surface. Whatever lets go of it last (the screen, or a paint that outlived the
/// window, run or not) does so after the GPU work in flight, and while nothing is submitted
/// (`render_thread::reconfiguring`), so drivers (Mali / PowerVR / Adreno) don't race
/// `eglDestroySurface` / `vkDestroySurfaceKHR` with submitted command buffers referencing swapchain
/// images.
struct WindowSurface {
    surface: std::mem::ManuallyDrop<wgpu::Surface<'static>>,
    descriptors: Arc<Descriptors>,
}

impl WindowSurface {
    fn new(surface: wgpu::Surface<'static>, descriptors: &Arc<Descriptors>) -> Self {
        Self {
            surface: std::mem::ManuallyDrop::new(surface),
            descriptors: descriptors.clone(),
        }
    }
}

impl std::ops::Deref for WindowSurface {
    type Target = wgpu::Surface<'static>;

    fn deref(&self) -> &Self::Target {
        &self.surface
    }
}

impl Drop for WindowSurface {
    fn drop(&mut self) {
        let _gate = ruffle_render_wgpu::render_thread::reconfiguring();
        if ruffle_render_wgpu::device_lost().is_none() {
            let _ = self.descriptors.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_millis(500)),
            });
        }
        // SAFETY: dropped only here, and not used after.
        unsafe { std::mem::ManuallyDrop::drop(&mut self.surface) };
    }
}

impl Paint {
    fn run(self) {
        // Nothing is drawn on a lost GPU device, as in `Screen::draw`.
        if ruffle_render_wgpu::device_lost().is_some() {
            return;
        }
        let device = &self.descriptors.device;
        let queue = &self.descriptors.queue;
        let mut renderer = self.egui_renderer.lock().unwrap_or_else(|e| e.into_inner());
        // egui's new textures whether or not the window can be drawn now: they're made once.
        for (id, deltas) in &self.textures.set {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }
        let acquire_started = Instant::now();
        // None: the window went away before this ran.
        let acquired = self
            .target
            .surface()
            .map(|surface| surface.get_current_texture());
        crate::frame_perf::add(crate::frame_perf::Phase::Acquire, acquire_started.elapsed());
        let frame = match acquired {
            Some(
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame),
            ) => Some(frame),
            Some(wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated) => {
                self.target.lost();
                None
            }
            _ => None,
        };
        // It can have gone away while this waited for the picture: nothing is drawn in it then.
        let frame = frame.filter(|_| self.target.surface().is_some());
        let Some(frame) = frame else {
            for id in &self.textures.free {
                renderer.free_texture(id);
            }
            return;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Turu screen"),
        });
        let mut buffers =
            renderer.update_buffers(device, queue, &mut encoder, &self.primitives, &self.screen);
        {
            let view = frame.texture.create_view(&Default::default());
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    label: Some("Turu screen"),
                    ..Default::default()
                })
                .forget_lifetime();
            if let Some((bind_group, [x, y, width, height])) = &self.movie {
                pass.set_viewport(*x, *y, *width, *height, 0.0, 1.0);
                self.blit.draw(&self.pipeline, bind_group, &mut pass);
                pass.set_viewport(0.0, 0.0, self.size.0 as f32, self.size.1 as f32, 0.0, 1.0);
            }
            renderer.render(&mut pass, &self.primitives, &self.screen);
        }
        buffers.push(encoder.finish());
        let present_started = Instant::now();
        {
            // Another window's surface may be configured or let go of now (`Screen::configure`).
            let _gate = ruffle_render_wgpu::render_thread::submitting();
            queue.submit(buffers);
        }
        for id in &self.textures.free {
            renderer.free_texture(id);
        }
        drop(renderer);
        // The window can have gone away meanwhile: its picture is dropped then.
        if self.target.surface().is_some() {
            queue.present(frame);
        } else {
            drop(frame);
        }
        crate::frame_perf::add(crate::frame_perf::Phase::Present, present_started.elapsed());
        crate::frame_perf::add(crate::frame_perf::Phase::Draw, self.started.elapsed());
    }
}
