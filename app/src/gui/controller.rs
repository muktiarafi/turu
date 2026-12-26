use super::dialogs::export_bundle_dialog::ExportBundleDialogConfiguration;
use super::{DialogDescriptor, FilePicker};
use crate::backends::DesktopUiBackend;
use crate::custom_event::RuffleEvent;
use crate::gui::movie::{MovieView, MovieViewRenderer};
use crate::gui::theme::ThemeController;
use crate::gui::{RuffleGui, top_height};
use crate::player::{LaunchOptions, PlayerController};
use crate::preferences::GlobalPreferences;
use anyhow::anyhow;
use egui::{Context, FontData, FontDefinitions, ViewportId};
use fontdb::{Database, Family, Query, Source};
use ruffle_core::events::{ImeCursorArea, ImePurpose};
use ruffle_core::{Player, PlayerEvent};
use ruffle_frontend_utils::content::ContentDescriptor;
use ruffle_render_wgpu::backend::{
    WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device,
};
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::utils::{format_list, get_backend_names};
use std::any::Any;
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};
use url::Url;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{Key, NamedKey};
use winit::window::{ImePurpose as WinitImePurpose, Theme, Window};

/// Turu: acquires in a row that may fail with a validation error before it counts as fatal
/// (about 2 seconds of frames).
const MAX_ACQUIRE_ERRORS: u32 = 120;

/// Integration layer connecting wgpu+winit to egui.
pub struct GuiController {
    descriptors: Arc<Descriptors>,
    egui_winit: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    gui: RuffleGui,
    window: Arc<Window>,
    last_update: Instant,
    repaint_after: Duration,
    surface: wgpu::Surface<'static>,
    surface_format: wgpu::TextureFormat,
    movie_view_renderer: Arc<MovieViewRenderer>,
    // Note that `window.get_inner_size` can change at any point on x11, even between two lines of code.
    // Use this instead.
    size: PhysicalSize<u32>,
    /// If this is set, we should not render the main menu.
    no_gui: bool,
    /// AQW build: whether egui drew anything (menu bar, dialog, context menu, debug UI) in the
    /// last frame. Without any of it, a GUI-only repaint would present the same picture again.
    ui_visible: bool,
    /// Turu: an input event wants the UI repainted (see `handle_event`).
    input_repaint: bool,
    theme_controller: ThemeController,
    /// Turu: the window title last set, to follow the character's name.
    title: String,
    /// Turu: the GPU dropped the device and that was said ([`Self::gpu_lost`]); nothing is drawn
    /// from then on.
    gpu_lost: bool,
    /// Turu: acquires in a row that failed with a validation error while the device still
    /// worked.
    acquire_errors: u32,
    /// AQW build (Mugetsu 2.0.0): how frames go to the screen: v-sync, or not ("uncapped"
    /// frame pacing, see `set_vsync`).
    present_mode: wgpu::PresentMode,
    /// Turu: `TURU_TEST_GPU_LOSS=1` destroys the GPU device at this time (20 s after the start),
    /// to test [`Self::gpu_lost`] (Android's `--test-gpu-loss`).
    test_gpu_loss: Option<Instant>,
    #[cfg(feature = "tracy_images")]
    tracy_frame_captures: crate::tracy::FrameCapturesHolder,
}

impl GuiController {
    pub fn new(
        window: Arc<Window>,
        event_loop: EventLoopProxy<RuffleEvent>,
        preferences: GlobalPreferences,
        font_database: &Database,
        initial_movie_url: Option<Url>,
        no_gui: bool,
    ) -> anyhow::Result<Self> {
        let wanted: wgpu::Backends = preferences.graphics_backends().into();
        let crashed = crate::mugetsu::crashed_graphics();
        // AQW build: a driver crash from here until shortly after the first frame counts as
        // the graphics API crashing at startup (see `mugetsu`); DirectX 12 that can't be
        // started falls back to Vulkan (Mugetsu 2.0.0, `mugetsu::open_gpu`, which has the rest).
        let (instance, surface, adapter, device, queue) =
            crate::mugetsu::open_gpu(wanted, crashed, |wanted, excluded| -> anyhow::Result<_> {
                let (instance, backend) = select_wgpu_backend(wanted, excluded, Some(&window))?;
                #[cfg(windows)]
                crate::windows::test_native_crash();
                let surface = instance.create_surface(window.clone())?;
                let (adapter, device, queue) =
                    futures::executor::block_on(request_adapter_and_device(
                        backend,
                        &instance,
                        Some(&surface),
                        preferences.graphics_power_preference().into(),
                    ))
                    .map_err(|e| anyhow!(e.to_string()))?;
                Ok((instance, surface, adapter, device, queue))
            })?;
        let adapter_info = adapter.get_info();
        crate::crash_uploads::set_gpu_info(&adapter_info);
        crate::mugetsu::set_active_graphics(adapter_info.backend);
        crate::mugetsu::set_adapter_ids(adapter_info.vendor, adapter_info.device);
        #[cfg(not(windows))]
        crate::mugetsu::set_video_memory_adapter(adapter.clone());
        // Which drawing speed-ups are switched off (for test logs). Turu: Safe Drawing first.
        if crate::mugetsu::safe_drawing() {
            tracing::info!("Safe Drawing (a safe-drawing file): the drawing speed-ups are off");
        }
        let off = crate::host::drawing_switches_off();
        if !off.is_empty() {
            tracing::info!("Drawing speed-ups switched off: {off:?}");
        }
        ruffle_render_wgpu::set_transient_textures_enabled(!crate::mugetsu::exe_flag(
            "no-transient-memory",
        ));
        tracing::info!(
            "Using graphics API {} on {} (type: {:?})",
            adapter_info.backend.to_str(),
            adapter_info.name,
            adapter_info.device_type
        );
        if wanted.contains(wgpu::Backends::VULKAN) && adapter_info.backend != wgpu::Backend::Vulkan
        {
            aqw_warn_vulkan_fallback(&preferences, adapter_info.backend, &window);
        } else if crate::mugetsu::note_dx12_fallback(wanted, adapter_info.backend) {
            window.set_title(&crate::window_title());
        }
        crate::mugetsu::check_gpu_choice(
            window.clone(),
            &adapter_info,
            preferences.graphics_power_preference().into(),
        );
        // AQW build (Mugetsu 2.0.0): detailed shapes drawn tiny are tessellated for at least
        // 32 px, as those tessellations stalled a laptop's CPU; with a dedicated card they keep
        // the old 8 px (see core's `tessellation_cache::set_min_size`).
        let shape_min_px = ruffle_core::set_shape_min_px(
            if adapter_info.device_type == wgpu::DeviceType::DiscreteGpu {
                8.0
            } else {
                32.0
            },
        );
        tracing::info!("Detailed shapes are tessellated for at least {shape_min_px} px");
        #[cfg(windows)]
        if crate::mugetsu::plays_aqw() {
            crate::windows::add_graphics_menu(&window);
        }
        let preferred_formats = [
            // by egui
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
        ];
        let supported_formats = surface.get_capabilities(&adapter).formats;
        let surface_format = preferred_formats
            .iter()
            .find(|format| supported_formats.contains(format))
            .copied()
            .unwrap_or_else(|| {
                supported_formats
                    .first()
                    .copied()
                    .expect("At least one format should be supported")
            });
        tracing::info!("Using surface format {:?}", surface_format);
        let size = window.inner_size();
        surface.configure(
            &device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: surface_format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: size.width,
                height: size.height,
                present_mode: Default::default(),
                desired_maximum_frame_latency: 2,
                alpha_mode: Default::default(),
                view_formats: Default::default(),
            },
        );
        let descriptors = Descriptors::new(instance, adapter, device, queue);
        let egui_ctx = Context::default();

        let theme_controller = futures::executor::block_on(ThemeController::new(
            window.clone(),
            preferences.clone(),
            egui_ctx.clone(),
        ));
        let mut egui_winit = egui_winit::State::new(
            egui_ctx,
            ViewportId::ROOT,
            window.as_ref(),
            None,
            None,
            None,
        );
        egui_winit.set_max_texture_side(descriptors.limits.max_texture_dimension_2d as usize);

        let movie_view_renderer = Arc::new(MovieViewRenderer::new(
            &descriptors.device,
            surface_format,
            window.fullscreen().is_none() && !no_gui,
            size.height,
            window.scale_factor(),
        ));
        let egui_renderer = egui_wgpu::Renderer::new(
            &descriptors.device,
            surface_format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );
        let descriptors = Arc::new(descriptors);
        let gui = RuffleGui::new(
            Arc::downgrade(&window),
            event_loop,
            initial_movie_url.map(|url| ContentDescriptor {
                url,
                root_content_path: None,
            }),
            LaunchOptions::from(&preferences),
            preferences.clone(),
        );
        let mut system_fonts = load_system_fonts(font_database, preferences.language());
        // Turu: the symbols Turu's windows draw, whatever the system has.
        turu_egui::gui::turu::theme::add_symbol_font(&mut system_fonts);
        egui_winit.egui_ctx().set_fonts(system_fonts);

        egui_extras::install_image_loaders(egui_winit.egui_ctx());

        #[cfg(feature = "tracy_images")]
        let tracy_frame_captures = crate::tracy::FrameCapturesHolder::new(&descriptors.device);

        Ok(Self {
            descriptors,
            egui_winit,
            egui_renderer,
            gui,
            window,
            last_update: Instant::now(),
            repaint_after: Duration::ZERO,
            surface,
            surface_format,
            movie_view_renderer,
            size,
            no_gui,
            ui_visible: true,
            input_repaint: false,
            theme_controller,
            title: crate::window_title(),
            gpu_lost: false,
            acquire_errors: 0,
            present_mode: wgpu::PresentMode::Fifo,
            test_gpu_loss: (std::env::var_os("TURU_TEST_GPU_LOSS").is_some_and(|v| v == "1"))
                .then(|| Instant::now() + Duration::from_secs(20)),
            #[cfg(feature = "tracy_images")]
            tracy_frame_captures,
        })
    }

    pub fn set_theme(&self, theme: Theme) {
        self.theme_controller.set_theme(theme);
    }

    pub fn descriptors(&self) -> &Arc<Descriptors> {
        &self.descriptors
    }

    pub fn file_picker(&self) -> FilePicker {
        self.gui.dialogs.file_picker()
    }

    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width > 0 && size.height > 0 {
            self.size = size;
            self.reconfigure_surface();
        }
    }

    /// AQW build (Mugetsu 2.0.0): frames wait for the monitor's refresh (v-sync), or don't
    /// ("uncapped" frame pacing, see `mugetsu::uncapped`): then the first of immediate (tearing
    /// allowed, what a variable-refresh monitor follows), mailbox (the newest frame at each
    /// refresh) and v-sync that the system has. Says what it got.
    pub fn set_vsync(&mut self, vsync: bool) -> &'static str {
        let (mode, got) = if vsync {
            (wgpu::PresentMode::Fifo, "in step with the monitor (v-sync)")
        } else {
            let has = self
                .surface
                .get_capabilities(&self.descriptors.adapter)
                .present_modes;
            let got = if has.contains(&wgpu::PresentMode::Immediate) {
                "at once (immediate)"
            } else if has.contains(&wgpu::PresentMode::Mailbox) {
                "at once, the newest at each refresh (mailbox)"
            } else {
                "in step with the monitor: this system has no other way"
            };
            (wgpu::PresentMode::AutoNoVsync, got)
        };
        if self.present_mode != mode {
            self.present_mode = mode;
            self.reconfigure_surface();
        }
        got
    }

    pub fn reconfigure_surface(&self) {
        self.surface.configure(
            &self.descriptors.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.surface_format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: self.size.width,
                height: self.size.height,
                present_mode: self.present_mode,
                desired_maximum_frame_latency: 2,
                alpha_mode: Default::default(),
                view_formats: Default::default(),
            },
        );
        self.movie_view_renderer.update_resolution(
            &self.descriptors,
            self.window.fullscreen().is_none() && !self.no_gui,
            self.size.height,
            self.window.scale_factor(),
        );
    }

    #[must_use]
    pub fn handle_event(&mut self, event: &WindowEvent) -> bool {
        if let WindowEvent::Resized(size) = &event {
            self.resize(*size);
        }

        if let WindowEvent::ThemeChanged(theme) = &event {
            self.set_theme(*theme);
        }

        if matches!(
            &event,
            WindowEvent::KeyboardInput {
                event: winit::event::KeyEvent {
                    logical_key: Key::Named(NamedKey::Tab),
                    ..
                },
                ..
            }
        ) && !self.egui_winit.egui_ctx().egui_wants_keyboard_input()
        {
            // Prevent egui from consuming the Tab key.
            // Turu: unless one of its widgets has focus (a text box clicked, or Tab got there):
            // then Tab moves to the next widget, Shift+Tab to the one before.
            return false;
        }

        let response = self.egui_winit.on_window_event(&self.window, event);
        // AQW build: egui asks for a repaint on every mouse move. When it shows nothing, the
        // repaint would only present the movie's last frame again (extra presents that frame
        // counters and frame generation tools such as Lossless Scaling count as frames); the
        // input still reaches egui with the next movie frame.
        // Turu: not drawn at once, but by `MainWindow::check_redraw`, which caps how often the UI
        // alone redraws (a mouse moves at the monitor's rate or faster).
        if response.repaint && self.wants_redraws() {
            self.input_repaint = true;
        }
        response.consumed
    }

    /// Turu: an input event asked for a UI repaint that hasn't been drawn yet.
    pub fn input_repaint_pending(&self) -> bool {
        self.input_repaint
    }

    pub fn close_movie(&mut self, player: &mut PlayerController) {
        player.destroy();
        self.gui.on_player_destroyed();
    }

    pub fn create_movie(
        &mut self,
        player: &mut PlayerController,
        opt: LaunchOptions,
        content_descriptor: ContentDescriptor,
    ) {
        tracing::info!("Opening {}", content_descriptor.describe());

        self.close_movie(player);
        let movie_view = MovieView::new(
            self.movie_view_renderer.clone(),
            &self.descriptors.device,
            self.size.width,
            self.size.height,
            #[cfg(feature = "tracy_images")]
            self.tracy_frame_captures.clone(),
        );
        player.create(&opt, &content_descriptor, movie_view);
        self.gui.on_player_created(
            opt,
            content_descriptor,
            player
                .get()
                .expect("Player must exist after being created."),
        );
    }

    pub fn height_offset(&self) -> f64 {
        if self.window.fullscreen().is_some() || self.no_gui {
            0.0
        } else {
            top_height() as f64 * self.window.scale_factor()
        }
    }

    pub fn window_to_movie_position(&self, position: PhysicalPosition<f64>) -> (f64, f64) {
        let x = position.x;
        let y = position.y - self.height_offset();
        (x, y)
    }

    pub fn movie_to_window_position(&self, x: f64, y: f64) -> PhysicalPosition<f64> {
        // AQW build (Mugetsu 2.0.0): (Performance mode's fewer pixels, see `movie_position`.)
        let scale = crate::mugetsu::render_scale();
        let y = y / scale + self.height_offset();
        PhysicalPosition::new(x / scale, y)
    }

    /// Turu: the GPU dropped the device. Said once: in the log, every tab's debug log, the window
    /// title and to Sentry (a warning of its own, as on Android). The window keeps its last
    /// picture; the game, its scripts and closing the window still work.
    fn gpu_lost(&mut self, why: &str) {
        if std::mem::replace(&mut self.gpu_lost, true) {
            return;
        }
        tracing::error!(
            "The GPU stopped working ({why}); the game goes on without a picture until Turu restarts"
        );
        for (_, bot) in crate::turu::tabs() {
            bot.logs.debug.push(format!(
                "Graphics: the GPU stopped working ({why}); scripts keep running, restart Turu to see the game"
            ));
        }
        self.title = format!(
            "{} - graphics stopped, restart Turu to see the game",
            crate::window_title()
        );
        self.window.set_title(&self.title);
        crate::crash_uploads::gpu_lost(why);
    }

    /// Draws the window: the active tab's movie, or with `tiles` (Grid View: each tab's picture
    /// and its tile, below the top bar) every tab's; then the UI.
    pub fn render(&mut self, mut player: Option<MutexGuard<Player>>) {
        use crate::thread_perf::{Phase, add}; // Turu: `TURU_PERF_LOG`.
        // Turu: the GPU dropped the device (a driver reset: TURU-DESKTOP-5, two clients at once).
        // It can't come back, and the game's shapes and bitmaps lived on it, so the window stops
        // drawing (ruffle-aqw draws nothing either) while the game and its scripts go on.
        if self.test_gpu_loss.is_some_and(|at| Instant::now() >= at) {
            self.test_gpu_loss = None;
            tracing::warn!("TURU_TEST_GPU_LOSS: destroying the GPU device");
            self.descriptors.device.destroy();
        }
        if let Some(why) = ruffle_render_wgpu::device_lost() {
            self.gpu_lost(&why);
            return;
        }
        let acquiring = Instant::now();
        let acquired = self.surface.get_current_texture();
        add(Phase::Acquire, acquiring.elapsed());
        let surface_texture = match acquired {
            wgpu::CurrentSurfaceTexture::Success(surface_texture) => {
                self.acquire_errors = 0;
                surface_texture
            }
            wgpu::CurrentSurfaceTexture::Suboptimal(surface_texture) => {
                // The acquired texture is still usable - no reason to waste
                // this frame. The surface should ideally be reconfigured
                // before the next acquire; usually a resize event arrives and
                // does that, but not always (e.g. on a display transform
                // change) - we accept staying suboptimal in that case for now.
                surface_texture
            }
            state @ (wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated) => {
                // Reconfigure the surface if lost or outdated.
                // Some sources suggest ignoring `Outdated` and waiting for the next frame,
                // but I suspect this advice is related explicitly to resizing,
                // because the future resize event will reconfigure the surface.
                // However, resizing is not the only possible reason for the surface
                // to become outdated (resolution / refresh rate change, some internal
                // platform-specific reasons, wgpu bugs?).
                // Testing on Vulkan shows that reconfiguring the surface works in that case.
                tracing::warn!("Surface became unavailable: {:?}, reconfiguring", state);
                self.reconfigure_surface();
                return;
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                // Acquiring the frame took too long (a full second, as of wgpu 29).
                // The best thing we can do is skip a frame and wait.
                tracing::warn!("Surface acquisition timed out, skipping a frame");
                return;
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                // The window is occluded (e.g. minimized or fully covered by
                // another window), so there is no point in drawing anything.
                // We normally don't even get here, as `WindowEvent::Occluded`
                // makes us skip rendering entirely - but the two can race, and
                // not every platform reports occlusion through winit.
                // Unlike `Timeout`, this returns immediately, so it would repeat
                // at the movie's frame rate: keep it quiet, it's not an error.
                tracing::trace!("Surface is occluded, skipping a frame");
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                // Turu: wgpu reports every error of the acquire this way, a lost device's too
                // (TURU-DESKTOP-5: both clients panicked here on one driver reset). Go on without
                // a picture then; otherwise skip the frame, and give up only when it keeps failing.
                if let Some(why) = ruffle_render_wgpu::device_lost() {
                    self.gpu_lost(&why);
                    return;
                }
                self.acquire_errors += 1;
                if self.acquire_errors < MAX_ACQUIRE_ERRORS {
                    tracing::warn!(
                        "Surface acquisition failed with a validation error, skipping a frame"
                    );
                    return;
                }
                // Generic error, not much we can do.
                panic!("wgpu: Acquiring a texture failed with a validation error");
            }
        };

        #[cfg(feature = "tracy_images")]
        if player.is_none() {
            self.tracy_frame_captures
                .set_target(&self.descriptors.device, None);
        }

        let building_ui = Instant::now();
        self.input_repaint = false;
        let raw_input = self.egui_winit.take_egui_input(&self.window);
        let show_menu = self.window.fullscreen().is_none() && !self.no_gui;
        let mut counter_shapes = 0;
        let counter_top = self.height_offset();
        let mut full_output = self.egui_winit.egui_ctx().run_ui(raw_input, |ui| {
            self.gui.update(
                self.egui_winit.egui_ctx(),
                ui,
                show_menu,
                player.as_deref_mut(),
                if show_menu {
                    top_height() as f64 * self.window.scale_factor()
                } else {
                    0.0
                },
            );
            if crate::mugetsu::show_fps() {
                counter_shapes = fps_counter(ui.ctx(), counter_top);
            }
        });
        add(Phase::Ui, building_ui.elapsed());
        crate::thread_perf::count_repaint_causes(self.egui_winit.egui_ctx().repaint_causes());
        // AQW build: the FPS counter (Mugetsu's settings) is redrawn with the movie's frames
        // only, so on its own it isn't UI that wants repaints (see `wants_redraws`).
        self.ui_visible = full_output.shapes.len() > counter_shapes;
        self.repaint_after = full_output
            .viewport_output
            .get(&ViewportId::ROOT)
            .expect("Root viewport must exist")
            .repaint_delay;

        // If we're not in a UI, tell egui which cursor we prefer to use instead
        if !self.egui_winit.egui_ctx().egui_wants_pointer_input()
            && let Some(player) = player.as_deref()
        {
            full_output.platform_output.cursor_icon =
                <dyn Any>::downcast_ref::<DesktopUiBackend>(player.ui())
                    .unwrap_or_else(|| panic!("UI Backend should be DesktopUiBackend"))
                    .cursor();
        }
        self.egui_winit
            .handle_platform_output(&self.window, full_output.platform_output);

        // Turu: the title follows the character's name (Options > Application).
        let title = crate::window_title();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }

        let clipped_primitives = self
            .egui_winit
            .egui_ctx()
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        let scale_factor = self.window.scale_factor() as f32;
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.size.width, self.size.height],
            pixels_per_point: scale_factor,
        };

        let mut encoder =
            self.descriptors
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("egui encoder"),
                });

        for (id, image_deltas) in full_output.textures_delta.set.drain() {
            for image_delta in &image_deltas {
                self.egui_renderer.update_texture(
                    &self.descriptors.device,
                    &self.descriptors.queue,
                    id,
                    image_delta,
                );
            }
        }

        let mut command_buffers = self.egui_renderer.update_buffers(
            &self.descriptors.device,
            &self.descriptors.queue,
            &mut encoder,
            &clipped_primitives,
            &screen_descriptor,
        );

        let movie_view = if let Some(player) = player.as_deref_mut() {
            let renderer =
                <dyn Any>::downcast_ref::<WgpuRenderBackend<MovieView>>(player.renderer_mut())
                    .expect("Renderer must be correct type");
            Some(renderer.target())
        } else {
            None
        };

        {
            let surface_view = surface_texture.texture.create_view(&Default::default());

            let mut render_pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &surface_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    label: Some("egui_render"),
                    ..Default::default()
                })
                .forget_lifetime();

            if let Some(movie_view) = movie_view {
                movie_view.render(&self.movie_view_renderer, &mut render_pass);
            }

            self.egui_renderer
                .render(&mut render_pass, &clipped_primitives, &screen_descriptor);

            #[cfg(feature = "tracy_images")]
            {
                drop(render_pass);
                self.tracy_frame_captures
                    .capture_frame(&self.descriptors.device, &mut encoder);
            }
        }

        command_buffers.push(encoder.finish());
        let presenting = Instant::now();
        self.descriptors.queue.submit(command_buffers);

        // Free textures only after submitting the command buffer that may still
        // reference them.  Destroying a texture before its usage is submitted
        // causes a wgpu validation panic.
        for id in full_output.textures_delta.free.drain() {
            self.egui_renderer.free_texture(&id);
        }

        self.window.pre_present_notify();
        self.descriptors.queue.present(surface_texture);
        add(Phase::Present, presenting.elapsed());
        crate::mugetsu::frame_presented();
        #[cfg(feature = "tracy")]
        tracing_tracy::client::frame_mark();
        #[cfg(feature = "tracy_images")]
        self.tracy_frame_captures.finish_frame();
    }

    pub fn show_context_menu(
        &mut self,
        menu: Vec<ruffle_core::ContextMenuItem>,
        settings: Option<crate::mugetsu::MenuSettings>,
        close_event: PlayerEvent,
    ) {
        self.gui.show_context_menu(menu, settings, close_event);
        self.window.request_redraw();
    }

    pub fn is_context_menu_visible(&self) -> bool {
        self.gui.is_context_menu_visible()
    }

    /// AQW build: whether GUI-only repaints are useful: egui shows something, or is about to.
    pub fn wants_redraws(&self) -> bool {
        self.ui_visible || self.gui.is_context_menu_visible()
    }

    pub fn needs_render(&self) -> bool {
        Instant::now().duration_since(self.last_update) >= self.repaint_after
    }

    /// Turu: when egui wants its next repaint (an animation, the logs while a script runs), if it
    /// does and it shows something: the event loop wakes for it, not only for the movie's next
    /// frame, 500 ms away at Headless Mode's 2 FPS.
    pub fn next_repaint_at(&self) -> Option<Instant> {
        if !self.wants_redraws() {
            return None;
        }
        self.last_update.checked_add(self.repaint_after)
    }

    pub fn show_open_dialog(&mut self) {
        self.gui.dialogs.open_file_advanced()
    }

    pub fn open_dialog(&mut self, dialog_event: DialogDescriptor) {
        self.gui.dialogs.open_dialog(dialog_event);
        self.window.request_redraw();
    }

    pub fn set_ime_allowed(&self, allowed: bool) {
        self.window.set_ime_allowed(allowed);
    }

    pub fn set_ime_purpose(&self, purpose: ImePurpose) {
        self.window.set_ime_purpose(match purpose {
            ImePurpose::Standard => WinitImePurpose::Normal,
            ImePurpose::Password => WinitImePurpose::Password,
        });
    }

    pub fn set_ime_cursor_area(&self, cursor_area: ImeCursorArea) {
        self.window.set_ime_cursor_area(
            self.movie_to_window_position(cursor_area.x, cursor_area.y),
            PhysicalSize::new(cursor_area.width, cursor_area.height),
        );
    }

    pub fn export_bundle(&mut self) {
        let Some(content_descriptor) = self.gui.dialogs.saved_content_descriptor() else {
            return;
        };

        let launch_options = self.gui.dialogs.saved_launch_options();
        let player_options = launch_options.player.clone();
        self.gui
            .dialogs
            .open_dialog(DialogDescriptor::ExportBundle(Box::new(
                ExportBundleDialogConfiguration::new(content_descriptor, player_options),
            )));
        self.gui.on_player_destroyed();
    }
}

// Preserve the preferred order, followed by native APIs before OpenGL.
// AQW build: (plain bit order tried GL before DX12, and wgpu's GL backend is much slower on
// Windows). Vulkan too (Mugetsu 2.0.0): it is what DirectX 12, the default on Windows, falls back
// to. Mugetsu 3.0.0: never one of `excluded`.
fn backend_order(
    preferred: wgpu::Backends,
    excluded: wgpu::Backends,
) -> impl Iterator<Item = wgpu::Backends> {
    let remaining = wgpu::Backends::all() - preferred - excluded;
    let native = [
        wgpu::Backends::DX12,
        wgpu::Backends::VULKAN,
        wgpu::Backends::METAL,
        wgpu::Backends::GL,
    ];
    let rest = native
        .iter()
        .fold(remaining, |rest, backend| rest - *backend);
    (preferred - excluded)
        .iter()
        .chain(native.into_iter().filter(move |b| remaining.contains(*b)))
        .chain(rest.iter())
}

#[test]
fn a_crashed_or_failed_backend_is_not_tried() {
    use wgpu::Backends as B;
    for (first, other) in [(B::VULKAN, B::DX12), (B::DX12, B::VULKAN)] {
        let order: Vec<_> = backend_order(first, B::empty()).collect();
        assert_eq!(order[..2], [first, other]);
        let order: Vec<_> = backend_order(first, other).collect();
        assert_eq!(order.first(), Some(&first));
        assert!(!order.contains(&other));
        let both: Vec<_> = backend_order(first, first | other).collect();
        assert!(!both.contains(&first) && !both.contains(&other));
        assert!(both.contains(&B::GL));
        // Turu: OpenGL where both crashed, and DirectX 12 where OpenGL can't be started then.
        let order: Vec<_> = backend_order(B::GL, first | other).collect();
        assert_eq!(order.first(), Some(&B::GL));
        assert!(!order.contains(&first) && !order.contains(&other));
        let order: Vec<_> = backend_order(first, other | B::GL).collect();
        assert_eq!(order.first(), Some(&first));
        assert!(!order.contains(&other) && !order.contains(&B::GL));
    }
}

// Turu: also the shell's and its clients' choice (`shell.rs`, `client.rs`), so that all three
// choose alike; a client has no window (`None`), so its instance has no display handle.
pub(crate) fn select_wgpu_backend(
    preferred_backends: wgpu::Backends,
    excluded: wgpu::Backends,
    window: Option<&Arc<Window>>,
) -> anyhow::Result<(wgpu::Instance, wgpu::Backends)> {
    for backend in backend_order(preferred_backends, excluded) {
        // Mugetsu 3.0.0: driver code can run while creating the instance or enumerating
        // adapters: a crash there counts as this API's.
        crate::mugetsu::graphics_startup_begin(
            backend.contains(wgpu::Backends::VULKAN),
            backend.contains(wgpu::Backends::DX12),
        );
        if let Some(instance) = try_wgpu_backend(backend, window.cloned()) {
            let name = format_list(&get_backend_names(backend), "and");
            if preferred_backends.contains(backend) {
                tracing::info!("Using preferred backend {name}");
            } else {
                tracing::warn!(
                    "Preferred backend(s) of {} not available; using fallback backend {name}",
                    format_list(&get_backend_names(preferred_backends), "or")
                );
            }
            return Ok((instance, backend));
        }
    }

    crate::mugetsu::graphics_startup_begin(false, false);
    Err(anyhow!(
        "No compatible graphics backends of any kind were available"
    ))
}

fn try_wgpu_backend(
    backend: wgpu::Backends,
    window: Option<Arc<Window>>,
) -> Option<wgpu::Instance> {
    let instance = create_wgpu_instance(
        backend,
        wgpu::BackendOptions::default(),
        window.map(|window| Box::new(window) as Box<dyn wgpu::wgt::WgpuHasDisplayHandle>),
    );
    if futures::executor::block_on(instance.enumerate_adapters(backend)).is_empty() {
        None
    } else {
        Some(instance)
    }
}

// Load fallback fonts
fn load_system_fonts(
    font_database: &Database,
    locale: unic_langid::LanguageIdentifier,
) -> egui::FontDefinitions {
    let mut fd: FontDefinitions = egui::FontDefinitions::default();

    let lang = locale.language.as_str();
    let is_ja = lang == "ja";
    let is_ko = lang == "ko";
    let is_zh = lang == "zh";
    let is_sc = is_zh && locale.to_string().as_str() == "zh-CN";
    let is_tc = is_zh && !is_sc;

    let mut queries: PrioritizedQueries = Vec::new();

    // The main font
    queries.push((1, vec![Family::SansSerif]));

    // Pan-CJK fonts
    queries.push((
        2,
        vec![
            Family::Name("Noto Sans CJK"),     // Open font
            Family::Name("Source Han Sans"),   // Open font, same as Noto Sans CJK
            Family::Name("WenQuanYi Zen Hei"), // Open font
            Family::Name("Arial Unicode MS"),  // MacOS
        ],
    ));

    // Korean
    queries.push((
        3 + if is_ko { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK KR"), // Open font
            Family::Name("Malgun Gothic"),    // Windows
        ],
    ));

    // Japanese
    queries.push((
        3 + if is_ja { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK JP"), // Open font
            Family::Name("MS UI Gothic"),     // Windows
        ],
    ));

    // Chinese Simplified
    queries.push((
        3 + if is_sc { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK SC"), // Open font
            Family::Name("Microsoft YaHei"),  // Windows
        ],
    ));

    // Chinese Traditional
    queries.push((
        3 + if is_tc { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK TC"),   // Open font
            Family::Name("Microsoft JhengHei"), // Windows
        ],
    ));

    // Hebrew
    queries.push((
        4,
        vec![
            Family::Name("Noto Sans Hebrew"), // Open font
            Family::Name("Tahoma"),           // Windows
        ],
    ));

    // Arabic
    queries.push((
        5,
        vec![
            Family::Name("Noto Sans Arabic"), // Open font
            Family::Name("Tahoma"),           // Windows
        ],
    ));

    // Thai
    queries.push((
        6,
        vec![
            Family::Name("Noto Sans Thai"), // Open font
            Family::Name("Tahoma"),         // Windows
        ],
    ));

    register_family(
        font_database,
        &mut fd,
        egui::FontFamily::Proportional,
        queries,
    );

    fd
}

type FamilyQuery<'a> = Vec<Family<'a>>;
type PrioritizedQueries<'a> = Vec<(usize, FamilyQuery<'a>)>;

fn register_family(
    font_database: &Database,
    fd: &mut FontDefinitions,
    family: egui::FontFamily,
    mut queries: PrioritizedQueries<'_>,
) {
    queries.sort_by_key(|(priority, _)| *priority);
    for (_, query) in queries {
        register_family_font(font_database, fd, family.clone(), &query);
    }
}

fn register_family_font(
    font_database: &Database,
    fd: &mut FontDefinitions,
    family: egui::FontFamily,
    query: &FamilyQuery<'_>,
) {
    let (name, fontdata) = match load_system_font(font_database, query) {
        Ok((name, fontdata)) => (name, fontdata),
        Err(e) => {
            tracing::warn!("Failed to register {query:?} as {family}: {e}");
            return;
        }
    };

    tracing::debug!("Registering font {name} as {family}");

    fd.font_data.insert(name.clone(), fontdata.into());
    fd.families.entry(family).or_default().push(name);
}

fn load_system_font(
    font_database: &Database,
    families: &Vec<Family<'_>>,
) -> anyhow::Result<(String, FontData)> {
    let system_unicode_fonts = Query {
        families,
        ..Query::default()
    };

    let id = font_database
        .query(&system_unicode_fonts)
        .ok_or(anyhow!("no unicode fonts found!"))?;
    let (name, src, index) = font_database
        .face(id)
        .map(|f| (f.post_script_name.clone(), f.source.clone(), f.index))
        .expect("id not found in font database");

    let mut fontdata = match src {
        Source::File(path) | Source::SharedFile(path, _) => {
            let data = mmap_system_font(&path)?;

            // egui accepts only static data, so we have to leak mmapped fonts.
            // This is acceptable, as we're doing it only once.
            let data = Box::leak(Box::new(data));

            egui::FontData::from_static(data)
        }
        Source::Binary(bin) => {
            let data = bin.as_ref().as_ref().to_vec();
            egui::FontData::from_owned(data)
        }
    };
    fontdata.index = index;

    Ok((name, fontdata))
}

fn mmap_system_font(path: &Path) -> anyhow::Result<memmap2::Mmap> {
    let file = File::open(path).map_err(|e| anyhow!("Couldn't open font file at {path:?}: {e}"))?;

    // SAFETY: We have to assume that the font file won't change.
    // This assumption is realistic, as we're using system fonts only.
    let mmap = unsafe { memmap2::Mmap::map(&file) };

    let mmap = mmap.map_err(|e| anyhow!("Failed to mmap font file at {path:?}: {e}"))?;
    Ok(mmap)
}

/// AQW build: Vulkan was asked for (Mugetsu always does) but this PC doesn't have it, so Ruffle
/// fell back to another API. Says so in the window title, and once in a message box (a marker
/// file in the config directory remembers it was shown). DirectX 12 runs about as well as
/// Vulkan since Mugetsu 1.1; OpenGL is much slower.
fn aqw_warn_vulkan_fallback(
    preferences: &GlobalPreferences,
    backend: wgpu::Backend,
    window: &Window,
) {
    let (name, slower) = match backend {
        wgpu::Backend::Dx12 => ("DirectX 12", false),
        wgpu::Backend::Gl => ("OpenGL", true),
        other => (other.to_str(), true),
    };
    tracing::warn!("Vulkan is not available; using {name}");
    crate::mugetsu::add_title_note(if slower {
        format!("{name}, slower: Vulkan not available")
    } else {
        format!("{name}: Vulkan not available")
    });
    window.set_title(&crate::window_title());

    let marker = preferences.cli.config.join("mugetsu-vulkan-warning-shown");
    if marker.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&preferences.cli.config);
    let _ = std::fs::write(&marker, name);
    let how_well = if slower {
        "It works, but it's much slower than Vulkan: lower FPS in crowded rooms."
    } else {
        "It runs about as well as Vulkan."
    };
    let description = format!(
        "Vulkan isn't available on this PC, so Mugetsu is using {name} instead.\n\n\
        {how_well}\n\n\
        Updating your graphics driver usually makes Vulkan available (NVIDIA GTX 600, \
        AMD Radeon HD 7000, Intel 6th-gen Core or newer).\n\n\
        This message is only shown once."
    );
    // On its own thread so the game keeps loading behind it.
    std::thread::spawn(move || {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title("Mugetsu")
            .set_description(description)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
    });
}

/// AQW build: draws the FPS counter (a small badge in the top-left corner of the game, shared
/// with a process tab's client: `turu_egui::gui::turu::fps_badge`); returns how
/// many shapes it added.
fn fps_counter(ctx: &egui::Context, top: f64) -> usize {
    let fps = f32::from_bits(crate::mugetsu::SHOWN_FPS.load(std::sync::atomic::Ordering::Relaxed));
    turu_egui::gui::turu::fps_badge(ctx, top as f32 / ctx.pixels_per_point(), fps)
}
