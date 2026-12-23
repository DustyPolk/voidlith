//! Rendering without a window, for tests, golden images and tools.

pub use crate::headless_sim::HeadlessSim;

use crate::engine::{Config, Ctx, Engine, Game, Init};
use crate::gfx::gpu::Gpu;
use crate::gfx::{BufferView, GfxConfig, Renderer};
use crate::input::{Key, MouseButton};
use crate::user_dir::UserFiles;
use glam::Vec2;
use std::path::Path;

pub use voidlith_sim::image_diff::{
    ColorBounds, GoldenOptions, ImageDiff, PixelRect, RegionStats, UPDATE_GOLDENS_ENV, assert_golden_png, assert_not_blank, assert_region_color_bounds, assert_region_mean_color,
    bgra_to_rgba_in_place, diff_png, diff_rgba, diff_rgba_image, is_blank, region_stats, save_png,
};

/// What a test that needs a GPU asks first, and returns from when the answer is true: whether
/// `VOIDLITH_NO_GPU` is set. It then writes a line naming the test straight to standard
/// error, which `cargo test` shows though the test goes on to pass: the built-in test harness
/// has no way to mark a test ignored while it runs.
#[track_caller]
pub fn skip_without_gpu() -> bool {
    use std::io::Write;
    if std::env::var_os("VOIDLITH_NO_GPU").is_none() {
        return false;
    }
    let at = std::panic::Location::caller();
    let thread = std::thread::current();
    let name = thread.name().filter(|n| *n != "main").unwrap_or("a test");
    let _ = writeln!(std::io::stderr(), "SKIPPED {name} ({}:{}): it needs a GPU and VOIDLITH_NO_GPU is set", at.file(), at.line());
    true
}

/// A renderer plus a standalone CPU `World` (zero-sized when `sim-world` is off) and an offscreen output image at `scale` times the virtual size.
pub struct Headless {
    pub renderer: Renderer,
    pub world: crate::sim_state::WorldSlot,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    size: (u32, u32),
}

impl Headless {
    pub fn new(cfg: GfxConfig, scale: u32) -> Result<Headless, String> {
        Headless::on(Gpu::headless()?, cfg, scale)
    }

    fn on(gpu: Gpu, cfg: GfxConfig, scale: u32) -> Result<Headless, String> {
        let size = (cfg.virtual_size.0 * scale, cfg.virtual_size.1 * scale);
        let (out, out_view) = create_output_texture(&gpu, size, wgpu::TextureFormat::Rgba8UnormSrgb);
        let mut renderer = Renderer::new(gpu, cfg, wgpu::TextureFormat::Rgba8UnormSrgb)?;
        renderer.set_window_size(size);
        Ok(Headless { renderer, world: crate::sim_state::WorldSlot::new(), out, out_view, size })
    }

    /// Renders whatever was recorded since `begin_frame`.
    pub fn render(&mut self) {
        self.renderer.render(&self.out_view, self.size, &self.world);
    }

    /// Renders whatever was recorded since `begin_frame`, passing `bubbles` to GPU particles
    /// and fluid.
    pub fn render_with_bubbles(&mut self, bubbles: &crate::bubbles::Bubbles) {
        self.renderer.render_with_bubbles(&self.out_view, self.size, &self.world, bubbles);
    }

    /// The upscaled output image as RGBA bytes.
    pub fn read_output(&self) -> (u32, u32, Vec<u8>) {
        (self.size.0, self.size.1, self.renderer.gpu.read_rgba8(&self.out))
    }

    pub fn save_output(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let (w, h, px) = self.read_output();
        save_png(path, w, h, &px)
    }

    /// Saves the pixel-exact image at virtual size.
    pub fn save_final(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let (w, h, px) = self.renderer.read_final();
        save_png(path, w, h, &px)
    }

    /// Saves every scene buffer of the last frame; see `save_buffers`.
    pub fn save_buffers(&self, dir: impl AsRef<Path>, prefix: &str) -> Result<(), String> {
        save_buffers(&self.renderer, dir, prefix)
    }
}

/// Saves every scene buffer of the last rendered frame as `<dir>/<prefix><name>.png`, one file per
/// `BufferView::ALL`, each drawn the way the buffer inspector shows it, at virtual size.
pub fn save_buffers(renderer: &Renderer, dir: impl AsRef<Path>, prefix: &str) -> Result<(), String> {
    for view in BufferView::ALL {
        let (w, h, px) = renderer.read_buffer(view);
        save_png(dir.as_ref().join(format!("{prefix}{}.png", view.name())), w, h, &px)?;
    }
    Ok(())
}

/// Creates an offscreen Player Output render target (`RENDER_ATTACHMENT | COPY_SRC`) matching `format`.
pub(crate) fn create_output_texture(gpu: &Gpu, size: (u32, u32), format: wgpu::TextureFormat) -> (wgpu::Texture, wgpu::TextureView) {
    let out = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("player output capture"),
        size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let out_view = out.create_view(&Default::default());
    (out, out_view)
}

/// Reads an offscreen Player Output texture back as straight-alpha RGBA8 bytes, converting BGRA
/// surface formats (`Bgra8Unorm` / `Bgra8UnormSrgb`) into RGBA channel order.
pub(crate) fn read_output_texture(gpu: &Gpu, tex: &wgpu::Texture, format: wgpu::TextureFormat) -> Vec<u8> {
    let mut px = gpu.read_rgba8(tex);
    if matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
        bgra_to_rgba_in_place(&mut px);
    }
    px
}

/// Renders one frame of `engine` into a temporary offscreen target of `size` and `format`
/// (`RENDER_ATTACHMENT | COPY_SRC`) and reads back the upscaled **Player Output** (including HUD
/// overlays and any active debug layer) as straight-alpha RGBA8 bytes.
///
/// `format` must match the `output_format` that `engine.renderer` was created with. Used by
/// `VOIDLITH_OUTPUT_SCREENSHOT` in the windowed runner so Player Output capture works without
/// requiring `COPY_SRC` on the window swapchain.
pub fn capture_output<G: Game>(engine: &mut Engine<G>, size: (u32, u32), format: wgpu::TextureFormat) -> Vec<u8> {
    let size = (size.0.max(1), size.1.max(1));
    let (tex, view) = create_output_texture(&engine.renderer.gpu, size, format);
    engine.render(&view, size);
    read_output_texture(&engine.renderer.gpu, &tex, format)
}

/// Runs a whole game without a window. Each `step` is one displayed frame a tick long: one tick
/// and one rendered frame at the normal time scale, fewer or more ticks at another (`Time::set_scale`).
pub struct HeadlessGame<G: Game> {
    pub engine: Engine<G>,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    size: (u32, u32),
}

impl<G: Game> HeadlessGame<G> {
    pub fn new(cfg: &Config, scale: u32, init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Result<HeadlessGame<G>, String> {
        HeadlessGame::with_audio(cfg, scale, crate::audio::Audio::silent(), init)
    }

    /// `new` with an `Audio` made beforehand. Pass one from `Audio::offline` to hear, in a
    /// test, what the game plays from its boot closure on.
    pub fn with_audio(cfg: &Config, scale: u32, audio: crate::audio::Audio, init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Result<HeadlessGame<G>, String> {
        HeadlessGame::with_audio_arc(cfg, scale, audio, UserFiles::new(cfg), std::sync::Arc::new(init))
    }

    pub(crate) fn with_audio_arc(cfg: &Config, scale: u32, audio: crate::audio::Audio, user_files: UserFiles, init: Init<G>) -> Result<HeadlessGame<G>, String> {
        HeadlessGame::on(Gpu::headless()?, cfg, scale, audio, user_files, init)
    }

    /// `new` on a device that draws nothing (`Gpu::noop`): the whole game with no GPU, for
    /// tests of what the game does. It needs no graphics driver and runs under
    /// `VOIDLITH_NO_GPU`. The boot closure, `update`, `draw` and every hook run as they do
    /// under `new`, on the same engine, and the game's state comes out the same
    /// (`Engine::state_hash`): the frame is recorded and no pixel is written. Reading the
    /// picture (`read_output`, `save_output`, `save_final`, `save_buffers`,
    /// `Renderer::read_final`) panics. Nothing runs on the graphics card, so what lives only
    /// there (particles, the fluid, paint) is not simulated.
    ///
    /// It needs a build that compiles WGSL (`wgpu-wgsl`, which every preset has): one with
    /// `gfx-precompiled-spirv` alone returns an error.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn without_gpu(cfg: &Config, scale: u32, init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Result<HeadlessGame<G>, String> {
        HeadlessGame::on(Gpu::noop()?, cfg, scale, crate::audio::Audio::silent(), UserFiles::new(cfg), std::sync::Arc::new(init))
    }

    fn on(gpu: Gpu, cfg: &Config, scale: u32, audio: crate::audio::Audio, user_files: UserFiles, init: Init<G>) -> Result<HeadlessGame<G>, String> {
        let Headless { renderer, world: _, out, out_view, size } = Headless::on(gpu, cfg.gfx.clone(), scale)?;
        Ok(HeadlessGame { engine: Engine::with_audio_arc(renderer, cfg, audio, user_files, init), out, out_view, size })
    }

    pub fn step(&mut self) {
        let frame = 1.0 / self.engine.time.tick_rate as f64;
        self.engine.advance(frame);
        self.engine.render(&self.out_view, self.size);
    }

    /// Steps the headless game forward by `n` frames (one tick per frame at normal time scale).
    pub fn step_ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.step();
        }
    }

    /// Steps at most `max_ticks` times until `pred(&self.engine)` returns `true`.
    /// Checks `pred` before stepping so an already-satisfied condition performs zero steps.
    /// Returns `true` if `pred` matched within the budget, or `false` otherwise.
    pub fn step_until(&mut self, max_ticks: u32, mut pred: impl FnMut(&Engine<G>) -> bool) -> bool {
        if pred(&self.engine) {
            return true;
        }
        for _ in 0..max_ticks {
            self.step();
            if pred(&self.engine) {
                return true;
            }
        }
        false
    }

    /// Presses `key`, steps one tick so the game sees `Input::key_pressed` and `Input::key_down`,
    /// then releases `key` (the following step sees `Input::key_released`).
    pub fn tap_key(&mut self, key: Key) {
        self.engine.input.set_key(key, true);
        self.step();
        self.engine.input.set_key(key, false);
    }

    /// Holds `key` down for `ticks` stepped frames, then releases it (the following step sees
    /// `Input::key_released`). Does nothing when `ticks == 0`.
    pub fn hold_key(&mut self, key: Key, ticks: u32) {
        if ticks == 0 {
            return;
        }
        self.engine.input.set_key(key, true);
        self.step_ticks(ticks);
        self.engine.input.set_key(key, false);
    }

    /// Moves the mouse cursor to `pos` in output/window pixels (`Input::set_cursor(Some(pos))`),
    /// matching `Input::mouse_window` and the upscaled Player Output dimensions. Does not step a
    /// tick; the next tick sees `Input::mouse_window == pos` and `Input::mouse_world` mapped
    /// through the last rendered view.
    pub fn move_mouse(&mut self, pos: Vec2) {
        self.engine.input.set_cursor(Some(pos));
    }

    /// Moves the cursor to `pos` (in output/window pixels), presses `button`, steps one tick so
    /// the game sees `Input::mouse_pressed` and `Input::mouse_down`, then releases `button` (the
    /// following step sees `Input::mouse_released`).
    pub fn click_mouse(&mut self, pos: Vec2, button: MouseButton) {
        self.move_mouse(pos);
        self.engine.input.set_mouse_button(button, true);
        self.step();
        self.engine.input.set_mouse_button(button, false);
    }

    /// Draws a frame without letting any time pass: after changing the game from outside,
    /// such as restoring a snapshot, to see the result.
    pub fn render(&mut self) {
        self.engine.render(&self.out_view, self.size);
    }

    /// The last frame as the player would see it, overlay text included: width, height, RGBA bytes.
    pub fn read_output(&self) -> (u32, u32, Vec<u8>) {
        (self.size.0, self.size.1, self.engine.renderer.gpu.read_rgba8(&self.out))
    }

    pub fn save_output(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let px = self.engine.renderer.gpu.read_rgba8(&self.out);
        save_png(path, self.size.0, self.size.1, &px)
    }

    pub fn save_final(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let (w, h, px) = self.engine.renderer.read_final();
        save_png(path, w, h, &px)
    }

    /// Saves every scene buffer of the last frame; see `save_buffers`.
    pub fn save_buffers(&self, dir: impl AsRef<Path>, prefix: &str) -> Result<(), String> {
        save_buffers(&self.engine.renderer, dir, prefix)
    }
}
