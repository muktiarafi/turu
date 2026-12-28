use ruffle_render::{
    backend::RenderBackend,
    commands::{CommandHandler, CommandList, RenderBlendMode},
    matrix::Matrix,
};
use ruffle_render_wgpu::{backend::WgpuRenderBackend, perf_counters as pc, wgpu};
use swf::{BlendMode, Color, Twips};

// Turu renderer review. Use the actual command builder, stage cache and backend.
fn rect(cmd: &mut CommandList, x: i32, y: i32, color: Color) {
    cmd.draw_rect(
        color,
        Matrix::translate(Twips::from_pixels(x as f64), Twips::from_pixels(y as f64))
            * Matrix::scale(8., 8.),
    );
}

fn main() {
    let full = std::env::var_os("FILL_STAGE").is_some();
    let expected = if full { 320 * 128 } else { 64 };
    let mut renderer = WgpuRenderBackend::for_offscreen(
        (320, 128),
        match std::env::args().nth(1).as_deref() {
            Some("vk") => wgpu::Backends::VULKAN,
            Some("gl") => wgpu::Backends::GL,
            _ => wgpu::Backends::METAL,
        },
        wgpu::PowerPreference::default(),
    )
    .unwrap();
    let info = renderer.descriptors().adapter.get_info();
    println!(
        "Backend {:?} on {} {}",
        info.backend, info.name, info.driver_info
    );
    for n in 0..6 {
        let mut cmd = CommandList::new();
        // Keep the list above the normal threshold for the stage cache.
        for i in 0..160 {
            rect(&mut cmd, 160 + (i % 16) * 9, 5 + (i / 16) * 9, Color::WHITE);
        }
        // Removing these two objects after the base is built dirties two separate tiles.
        if n < 2 {
            rect(&mut cmd, 36, 20, Color::WHITE);
            rect(&mut cmd, 100, 20, Color::WHITE);
        }
        // Tile A emits a scissor. Tile B has a blend that draws nothing without a parent layer.
        rect(&mut cmd, 36, 20, Color::from_rgb(0xff0000, 255));
        if std::env::var_os("OMIT_ALPHA").is_none() {
            let mut alpha = CommandList::new();
            rect(&mut alpha, 100, 20, Color::WHITE);
            cmd.blend(alpha, RenderBlendMode::Builtin(BlendMode::Alpha));
        }
        let x = 12 + 10 * n;
        // This final draw moves every frame and must be able to draw outside tile A.
        if full {
            cmd.draw_rect(
                Color::from_rgb(0x00ff00, 255),
                Matrix::scale(320.0 + n as f32, 128.0),
            );
        } else {
            rect(&mut cmd, x, 84, Color::from_rgb(0x00ff00, 255));
        }
        renderer.submit_frame(Color::BLACK, cmd, Vec::new());
        let image = renderer.capture_frame().unwrap();
        let counts = pc::take();
        let green = image.pixels().filter(|p| p[1] > 200 && p[0] < 40).count();
        println!(
            "frame {n} kept={} repairs={} skipped_alpha={} green={green}/{expected} center={:?}",
            counts[pc::STILL_PICTURES],
            counts[pc::STILL_REPAIRS],
            counts[pc::ALPHA_ERASE_SKIPPED],
            image.get_pixel((x + 4) as u32, 88)
        );
        if n == 0 {
            std::thread::sleep(std::time::Duration::from_millis(130));
        }
    }

    // On a short Android test, allow the independent pipeline warm-up to leave GL before exit.
    #[cfg(target_os = "android")]
    if info.backend == wgpu::Backend::Gl {
        let start = std::time::Instant::now();
        loop {
            let warming = std::fs::read_dir("/proc/self/task")
                .unwrap()
                .flatten()
                .any(|t| {
                    std::fs::read_to_string(t.path().join("comm"))
                        .is_ok_and(|s| s.trim() == "gl warm-up")
                });
            if !warming {
                break;
            }
            assert!(start.elapsed().as_secs() < 10, "GL warm-up still running");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        println!("GL warm-up finished before exit");
    }
}
