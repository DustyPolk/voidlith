//! The window loop: creates the window and surface, feeds input, and drives the engine.

use crate::engine::{Boot, Config, Ctx, Engine, Game, Init, Stats};
use crate::gfx::Renderer;
use crate::gfx::gpu::{Gpu, color_attachment, instance_flags};
use crate::input::{Input, Key, MouseButton};
use glam::Vec2;
use std::sync::Arc;
use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, Ime, MouseButton as WinitButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};
use crate::window::{WindowMode, WindowState};

/// Non-generic engine seam driven by the window loop so `App`, `State`, `finish`, and
/// `winit::ApplicationHandler` compile once inside `voidlith-internal` instead of
/// monomorphizing per `Game` type.
trait RunningEngine {
    fn renderer(&self) -> &Renderer;
    fn input_mut(&mut self) -> &mut Input;
    fn window_mut(&mut self) -> &mut WindowState;
    fn stats(&self) -> &Stats;
    fn set_boot(&mut self, boot: Boot);
    fn add_boot_phase(&mut self, name: &'static str, ms: f32);
    #[cfg(all(target_arch = "wasm32", feature = "audio"))]
    fn resume_audio(&mut self);
    fn advance(&mut self, dt: f64);
    fn render(&mut self, out: &wgpu::TextureView, out_size: (u32, u32));
    #[cfg(not(target_arch = "wasm32"))]
    fn capture_output(&mut self, size: (u32, u32), format: wgpu::TextureFormat) -> Vec<u8>;
    fn quit_requested(&self) -> bool;
    #[cfg(all(not(target_arch = "wasm32"), feature = "bugs"))]
    fn save_panic_report(&mut self);
    #[cfg(all(not(target_arch = "wasm32"), feature = "bugs"))]
    fn set_bugs_refused(&mut self, refused: Option<String>);
    #[cfg(all(not(target_arch = "wasm32"), feature = "clips"))]
    fn set_clips_refused(&mut self, refused: Option<String>);
}

impl<G: Game> RunningEngine for Engine<G> {
    fn renderer(&self) -> &Renderer {
        &self.renderer
    }
    fn input_mut(&mut self) -> &mut Input {
        &mut self.input
    }
    fn window_mut(&mut self) -> &mut WindowState {
        &mut self.window
    }
    fn stats(&self) -> &Stats {
        &self.stats
    }
    fn set_boot(&mut self, boot: Boot) {
        self.stats.boot = boot;
    }
    fn add_boot_phase(&mut self, name: &'static str, ms: f32) {
        self.stats.boot.add(name, ms);
    }
    #[cfg(all(target_arch = "wasm32", feature = "audio"))]
    fn resume_audio(&mut self) {
        self.audio.resume_device();
    }
    fn advance(&mut self, dt: f64) {
        Engine::advance(self, dt);
    }
    fn render(&mut self, out: &wgpu::TextureView, out_size: (u32, u32)) {
        Engine::render(self, out, out_size);
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn capture_output(&mut self, size: (u32, u32), format: wgpu::TextureFormat) -> Vec<u8> {
        crate::headless::capture_output(self, size, format)
    }
    fn quit_requested(&self) -> bool {
        Engine::quit_requested(self)
    }
    #[cfg(all(not(target_arch = "wasm32"), feature = "bugs"))]
    fn save_panic_report(&mut self) {
        Engine::save_panic_report(self);
    }
    #[cfg(all(not(target_arch = "wasm32"), feature = "bugs"))]
    fn set_bugs_refused(&mut self, refused: Option<String>) {
        self.bugs.refused = refused;
    }
    #[cfg(all(not(target_arch = "wasm32"), feature = "clips"))]
    fn set_clips_refused(&mut self, refused: Option<String>) {
        self.clips.refused = refused;
    }
}

type MakeEngine = Box<dyn FnOnce(Renderer, &Config, crate::audio::Audio, crate::user_dir::UserFiles) -> Box<dyn RunningEngine> + Send + 'static>;

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    surface_cfg: wgpu::SurfaceConfiguration,
    vsync_applied: bool,
    engine: Box<dyn RunningEngine>,
    /// The system's gamepads, read once per frame.
    #[cfg(feature = "gamepad")]
    pads: crate::gamepad::Gamepads,
    /// Whether the window currently has OS input focus; rumble stays silenced while unfocused.
    focused: bool,
    last: Instant,
    started: Instant,
    frames: u64,
    /// When the last boot phase ended; the first frame's phase runs from here.
    booted: Instant,
    /// In a browser: whether sound has been started by a press.
    #[cfg(all(target_arch = "wasm32", feature = "audio"))]
    sound_woken: bool,
}

struct App {
    cfg: Config,
    make: Option<MakeEngine>,
    state: Option<State>,
    /// Exit after this many frames (set by VOIDLITH_FRAMES; used for automated runs).
    frame_limit: Option<u64>,
    /// Keep the keys and mouse buttons when the window loses focus (set by
    /// VOIDLITH_KEEP_KEYS). For a tool that sends keys to a window it does not leave the
    /// focus with: each key it sends is otherwise let go at once, and the game is told of a
    /// lost focus (`Input::focus_lost`) in every tick.
    keep_keys: bool,
    final_image_path: Option<std::path::PathBuf>,
    window_image_path: Option<std::path::PathBuf>,
    error: Option<String>,
    launched: Instant,
    pack_ms: Option<f32>,
    /// In a browser the GPU comes asynchronously: the state, or why it failed, lands here
    /// and the loop takes it on its next event.
    #[cfg(target_arch = "wasm32")]
    pending: std::rc::Rc<std::cell::RefCell<Option<Result<State, String>>>>,
    started_window: bool,
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(any(feature = "bugs", feature = "clips")), allow(dead_code))]
    refuse_saves: Option<String>,
}

/// Opens a window and runs the game until it is closed.
///
/// `init` is called once the GPU and audio device are ready, and stored so background clip
/// workers (`Config::clip_seconds` / `Engine::keep_clips`) can re-instantiate the game with the
/// same captured startup arguments. Engine-level capabilities (gameplay rewind, debug time
/// controls, clip capture, bug reports, startup replay) live on `Config`.
pub fn run<G: Game>(cfg: Config, init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Result<(), String> {
    let init: Init<G> = std::sync::Arc::new(init);
    let make: MakeEngine = Box::new(move |renderer, cfg, audio, user_files| {
        Box::new(Engine::with_audio_arc(renderer, cfg, audio, user_files, init))
    });
    run_app(cfg, make)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_app(mut cfg: Config, make: MakeEngine) -> Result<(), String> {
    let pack_ms = mount_embedded_pack()?;
    crate::user_dir::fill_user_dir(&mut cfg);
    let in_source_folder = crate::user_dir::is_source_folder(std::path::Path::new("."));
    if !in_source_folder {
        crate::user_dir::rebase_default_dirs(&mut cfg);
    }
    let refuse_saves = crate::user_dir::no_player_folder_reason(&cfg, in_source_folder);
    let [final_image_path, window_image_path] = enter_game_folder(pack_ms.is_some(), ["VOIDLITH_SCREENSHOT", "VOIDLITH_OUTPUT_SCREENSHOT"])?;
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let frame_limit = std::env::var("VOIDLITH_FRAMES").ok().and_then(|v| v.parse().ok());
    let keep_keys = std::env::var_os("VOIDLITH_KEEP_KEYS").is_some();
    let mut app = App { cfg, make: Some(make), state: None, frame_limit, keep_keys, final_image_path, window_image_path, error: None, launched: Instant::now(), pack_ms, started_window: false, refuse_saves };
    run_loop(event_loop, &mut app).map_err(|e| e.to_string())?;
    app.error.map_or(Ok(()), Err)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "bugs"))]
fn run_loop(event_loop: EventLoop<()>, app: &mut App) -> Result<(), winit::error::EventLoopError> {
    crate::bugs::watch_panics();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| event_loop.run_app(&mut *app))) {
        Ok(ran) => ran,
        Err(panic) => {
            if let Some(st) = app.state.as_mut() {
                st.engine.save_panic_report();
            }
            std::panic::resume_unwind(panic)
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(feature = "bugs")))]
fn run_loop(event_loop: EventLoop<()>, app: &mut App) -> Result<(), winit::error::EventLoopError> {
    event_loop.run_app(app)
}

#[cfg(not(target_arch = "wasm32"))]
static EMBEDDED_PACK: &[u8] = include_bytes!(env!("VOIDLITH_EMBEDDED_PACK"));

#[cfg(not(target_arch = "wasm32"))]
fn mount_embedded_pack() -> Result<Option<f32>, String> {
    use voidlith_sim::files;
    if EMBEDDED_PACK.is_empty() {
        return Ok(None);
    }
    let start = Instant::now();
    let pack = files::Pack::from_static(EMBEDDED_PACK).map_err(|e| format!("the asset pack inside the executable: {e}"))?;
    if cfg!(debug_assertions) { files::mount_beneath_disk(pack) } else { files::mount(pack) }?;
    Ok(Some(start.elapsed().as_secs_f32() * 1000.0))
}

#[cfg(not(target_arch = "wasm32"))]
fn is_game_folder(exe_folder: &std::path::Path, embedded: bool) -> bool {
    embedded || exe_folder.join("assets").is_dir()
}

#[cfg(not(target_arch = "wasm32"))]
fn enter_game_folder<const N: usize>(embedded: bool, path_vars: [&str; N]) -> Result<[Option<std::path::PathBuf>; N], String> {
    use std::path::Path;
    let paths = path_vars.map(|var| std::env::var_os(var).filter(|p| !p.is_empty()).and_then(|p| std::path::absolute(p).ok()));
    if Path::new("assets").is_dir() {
        return Ok(paths);
    }
    let Some(folder) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) else { return Ok(paths) };
    if !is_game_folder(&folder, embedded) {
        return Ok(paths);
    }
    std::env::set_current_dir(&folder).map_err(|e| format!("{}: cannot run the game from its folder: {e}", folder.display()))?;
    Ok(paths)
}

/// In a browser the event loop is handed to the page and this returns at once; the game
/// runs on in the page's animation frames. Errors go to the browser's console.
#[cfg(target_arch = "wasm32")]
fn run_app(cfg: Config, make: MakeEngine) -> Result<(), String> {
    use winit::platform::web::EventLoopExtWebSys;
    // Without this a panic in a browser reads only "unreachable".
    std::panic::set_hook(Box::new(|info| report(&info.to_string())));
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = mount_asset_pack().await {
            report(&e);
        }
        let event_loop = match EventLoop::new() {
            Ok(l) => l,
            Err(e) => return report(&e.to_string()),
        };
        event_loop.set_control_flow(ControlFlow::Poll);
        let app = App { cfg, make: Some(make), state: None, frame_limit: None, keep_keys: false, final_image_path: None, window_image_path: None, error: None, launched: Instant::now(), pack_ms: None, pending: Default::default(), started_window: false };
        event_loop.spawn_app(app);
    });
    Ok(())
}

#[cfg(target_arch = "wasm32")]
async fn mount_asset_pack() -> Result<(), String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    let js = |e: wasm_bindgen::JsValue| format!("assets.pack: {e:?}");
    let window = web_sys::window().ok_or("assets.pack: no window to fetch it from")?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str("assets.pack")).await.map_err(js)?.dyn_into().map_err(js)?;
    if response.status() == 404 {
        return Ok(());
    }
    if !response.ok() {
        return Err(format!("assets.pack: the server answered {}", response.status()));
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(js)?).await.map_err(js)?;
    let pack = voidlith_sim::files::Pack::from_bytes(&js_sys::Uint8Array::new(&buffer).to_vec()).map_err(|e| format!("assets.pack: {e}"))?;
    voidlith_sim::files::mount(pack)
}

#[cfg(not(target_arch = "wasm32"))]
fn window_icon(path: &std::path::Path) -> Result<winit::window::Icon, String> {
    let (w, h, rgba) = crate::assets::decode_png(path)?;
    winit::window::Icon::from_rgba(rgba, w, h).map_err(|e| format!("{}: {e}", path.display()))
}

/// Says something where the person running the game can see it: the terminal, or the
/// browser's console.
fn report(message: &str) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::error_1(&message.into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{message}");
}

/// Starts `make` on a thread of its own and returns how to wait for what it makes. A
/// browser has one thread, so there `make` runs when it is waited for.
#[cfg(not(target_arch = "wasm32"))]
fn start<T: Send + 'static>(make: impl FnOnce() -> T + Send + 'static) -> impl FnOnce() -> T {
    let thread = std::thread::spawn(make);
    move || thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[cfg(target_arch = "wasm32")]
fn start<T>(make: impl FnOnce() -> T) -> impl FnOnce() -> T {
    make
}

/// Clears the window to black and shows it, so that it has a picture while everything a
/// first frame of the game needs is still being made. On Wayland a window is not on the
/// screen at all before its first picture.
fn show_black(gpu: &Gpu, surface: &wgpu::Surface, view_format: wgpu::TextureFormat) {
    use wgpu::CurrentSurfaceTexture as Cur;
    let (Cur::Success(tex) | Cur::Suboptimal(tex)) = surface.get_current_texture() else { return };
    let view = tex.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(view_format), ..Default::default() });
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("blank frame"), color_attachments: &[color_attachment(&view, Some(wgpu::Color::BLACK))], ..Default::default() }));
    gpu.queue.submit([enc.finish()]);
    gpu.queue.present(tex);
}

/// The GPU, the surface's setup, the renderer and the engine for a window: everything
/// after the window that has to wait on the GPU.
async fn finish(window: Arc<Window>, instance: wgpu::Instance, surface: wgpu::Surface<'static>, cfg: Config, make: MakeEngine, mut boot: Boot) -> Result<State, String> {
    let mut lap = Instant::now();
    let mut phase = |boot: &mut Boot, name: &'static str| {
        boot.add(name, lap.elapsed().as_secs_f32() * 1000.0);
        lap = Instant::now();
    };
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, compatible_surface: Some(&surface), ..Default::default() })
        .await
        .map_err(|e| format!("no GPU adapter: {e}"))?;
    let gpu = Gpu::from_adapter_async(&adapter).await?;
    phase(&mut boot, "gpu");

    let size = window.inner_size();
    let mut surface_cfg = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).ok_or("the window surface is not supported by this GPU")?;
    let caps = surface.get_capabilities(&adapter);
    if let Some(f) = caps.formats.iter().copied().find(|f| f.is_srgb()) {
        surface_cfg.format = f;
    } else if let Some(f) = caps.formats.first().map(|f| f.add_srgb_suffix()) {
        // A browser offers no sRGB surface; the engine writes sRGB, so it draws through an
        // sRGB view of it.
        if f != surface_cfg.format {
            surface_cfg.view_formats.push(f);
        }
    }
    surface_cfg.present_mode = if cfg.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
    surface.configure(&gpu.device, &surface_cfg);
    let view_format = surface_cfg.view_formats.first().copied().unwrap_or(surface_cfg.format);
    show_black(&gpu, &surface, view_format);
    phase(&mut boot, "blank frame");

    // The renderer waits on the graphics card and the rest on the system, so the renderer
    // is made on a thread of its own while this one opens the sound device and the gamepads.
    let gfx = cfg.gfx.clone();
    let renderer = start(move || Renderer::new(gpu, gfx, view_format));
    // The sound device is opened before the game is made, so that what `init` plays
    // is heard. A game with no sound device is still a game.
    #[allow(unused_mut)]
    let mut audio = crate::audio::Audio::silent();
    #[cfg(feature = "audio")]
    if cfg.audio
        && let Err(e) = audio.open_device()
    {
        report(&format!("voidlith: sound is off: {e}"));
    }
    #[cfg(feature = "gamepad")]
    let pads = crate::gamepad::Gamepads::new();
    let renderer = renderer()?;
    phase(&mut boot, "renderer with sound and gamepads");
    let mut engine = make(renderer, &cfg, audio, crate::user_dir::UserFiles::new(&cfg));
    phase(&mut boot, "game init");
    engine.set_boot(boot);
    window.request_redraw();
    Ok(State {
        window,
        surface,
        surface_cfg,
        vsync_applied: cfg.vsync,
        engine,
        #[cfg(feature = "gamepad")]
        pads,
        focused: true,
        last: Instant::now(),
        started: Instant::now(),
        frames: 0,
        booted: Instant::now(),
        #[cfg(all(target_arch = "wasm32", feature = "audio"))]
        sound_woken: false,
    })
}

impl App {
    /// Makes the window and its surface, then the rest: at once, or in a browser when the
    /// GPU answers.
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let (vw, vh) = self.cfg.gfx.virtual_size;
        let scale = self.cfg.window_scale.max(1);
        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes().with_title(self.cfg.title.clone()).with_inner_size(PhysicalSize::new(vw * scale, vh * scale));
        if self.cfg.window == WindowMode::Fullscreen {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        #[cfg(target_arch = "wasm32")]
        {
            // The page gets a canvas of its own.
            use winit::platform::web::WindowAttributesExtWebSys;
            attrs = attrs.with_append(true);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = &self.cfg.icon {
            match window_icon(path) {
                Ok(icon) => attrs = attrs.with_window_icon(Some(icon)),
                Err(e) => report(&format!("voidlith: window icon {e}; the window opens without one. Add the PNG, or set Config::icon to None")),
            }
        }
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        window.set_ime_allowed(true);
        let mut inst_desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(event_loop.owned_display_handle()));
        inst_desc.flags = instance_flags();
        let instance = wgpu::Instance::new(inst_desc);
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let mut boot = Boot::default();
        if let Some(ms) = self.pack_ms {
            boot.add("asset pack", ms);
        }
        boot.add("window", self.launched.elapsed().as_secs_f32() * 1000.0);
        let make = self.make.take().ok_or_else(|| "game init closure already consumed".to_string())?;
        let work = finish(window, instance, surface, self.cfg.clone(), make, boot);
        #[cfg(not(target_arch = "wasm32"))]
        {
            #[cfg_attr(not(any(feature = "bugs", feature = "clips")), allow(unused_mut))]
            let mut state = pollster::block_on(work)?;
            #[cfg(feature = "bugs")]
            state.engine.set_bugs_refused(self.refuse_saves.clone());
            #[cfg(feature = "clips")]
            state.engine.set_clips_refused(self.refuse_saves.clone());
            self.state = Some(state);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let pending = self.pending.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let result = work.await;
                if let Err(e) = &result {
                    report(&format!("voidlith: {e}"));
                }
                *pending.borrow_mut() = Some(result);
            });
        }
        Ok(())
    }

    /// In a browser: takes the state once the GPU has answered.
    fn take_pending(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_arch = "wasm32")]
        if self.state.is_none()
            && let Some(result) = self.pending.borrow_mut().take()
        {
            match result {
                Ok(state) => self.state = Some(state),
                Err(e) => {
                    self.error = Some(e);
                    event_loop.exit();
                }
            }
        }
        let _ = event_loop;
    }
}

impl State {
    fn apply_window_asks(&mut self) {
        if let Some(mode) = self.engine.window_mut().take_ask() {
            self.window.set_fullscreen((mode == WindowMode::Fullscreen).then_some(Fullscreen::Borderless(None)));
        }
        // A browser sends no event when its own key leaves fullscreen and a canvas of the same
        // size does not resize, so there the mode is read every frame.
        if self.engine.window_mut().in_flight() || cfg!(target_arch = "wasm32") {
            self.read_back_mode();
        }
        let vsync = self.engine.window_mut().vsync();
        if vsync != self.vsync_applied {
            self.vsync_applied = vsync;
            // A browser presents with vsync only, so there the value is kept and nothing changes.
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.surface_cfg.present_mode = if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
                self.surface.configure(&self.engine.renderer().gpu.device, &self.surface_cfg);
            }
        }
    }

    /// On X11 winit reports only what this program last set, so a window manager's own
    /// fullscreen key is not seen there; Wayland and the browser report the real state.
    fn read_back_mode(&mut self) {
        let mode = if self.window.fullscreen().is_some() { WindowMode::Fullscreen } else { WindowMode::Windowed };
        self.engine.window_mut().report_shown(mode);
    }
}

fn map_key(code: KeyCode) -> Option<Key> {
    use KeyCode as K;
    Some(match code {
        K::KeyA => Key::A, K::KeyB => Key::B, K::KeyC => Key::C, K::KeyD => Key::D, K::KeyE => Key::E,
        K::KeyF => Key::F, K::KeyG => Key::G, K::KeyH => Key::H, K::KeyI => Key::I, K::KeyJ => Key::J,
        K::KeyK => Key::K, K::KeyL => Key::L, K::KeyM => Key::M, K::KeyN => Key::N, K::KeyO => Key::O,
        K::KeyP => Key::P, K::KeyQ => Key::Q, K::KeyR => Key::R, K::KeyS => Key::S, K::KeyT => Key::T,
        K::KeyU => Key::U, K::KeyV => Key::V, K::KeyW => Key::W, K::KeyX => Key::X, K::KeyY => Key::Y,
        K::KeyZ => Key::Z,
        K::Digit0 => Key::Num0, K::Digit1 => Key::Num1, K::Digit2 => Key::Num2, K::Digit3 => Key::Num3,
        K::Digit4 => Key::Num4, K::Digit5 => Key::Num5, K::Digit6 => Key::Num6, K::Digit7 => Key::Num7,
        K::Digit8 => Key::Num8, K::Digit9 => Key::Num9,
        K::ArrowLeft => Key::Left, K::ArrowRight => Key::Right, K::ArrowUp => Key::Up, K::ArrowDown => Key::Down,
        K::Space => Key::Space, K::Enter => Key::Enter, K::Escape => Key::Escape, K::Tab => Key::Tab,
        K::Backspace => Key::Backspace, K::Delete => Key::Delete, K::Home => Key::Home, K::End => Key::End,
        K::ShiftLeft | K::ShiftRight => Key::Shift,
        K::ControlLeft | K::ControlRight => Key::Ctrl,
        K::AltLeft | K::AltRight => Key::Alt,
        K::F1 => Key::F1, K::F2 => Key::F2, K::F3 => Key::F3, K::F4 => Key::F4, K::F5 => Key::F5, K::F6 => Key::F6,
        K::F7 => Key::F7, K::F8 => Key::F8, K::F9 => Key::F9, K::F10 => Key::F10, K::F11 => Key::F11, K::F12 => Key::F12,
        _ => return None,
    })
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.started_window {
            return;
        }
        self.started_window = true;
        if let Err(e) = self.start(event_loop) {
            // On the desktop `run` returns the error; in a browser it has returned already.
            #[cfg(target_arch = "wasm32")]
            report(&format!("voidlith: {e}"));
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        self.take_pending(event_loop);
        let Some(st) = self.state.as_mut() else { return };
        // A browser lets a page make sound only after a press, so the first one starts it.
        #[cfg(all(target_arch = "wasm32", feature = "audio"))]
        if !st.sound_woken && matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. }) {
            st.sound_woken = true;
            st.engine.resume_audio();
        }
        match event {
            WindowEvent::CloseRequested => {
                #[cfg(feature = "gamepad")]
                st.pads.stop_rumble();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    st.surface_cfg.width = size.width;
                    st.surface_cfg.height = size.height;
                    st.surface.configure(&st.engine.renderer().gpu.device, &st.surface_cfg);
                }
                st.read_back_mode();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let (PhysicalKey::Code(code), false) = (event.physical_key, event.repeat)
                    && let Some(key) = map_key(code) {
                        st.engine.input_mut().set_key(key, event.state == ElementState::Pressed);
                    }
                if let (ElementState::Pressed, Some(text)) = (event.state, &event.text) {
                    st.engine.input_mut().type_text(text);
                }
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Enabled => {}
                Ime::Preedit(text, cursor) => st.engine.input_mut().set_composing(&text, cursor),
                Ime::Commit(text) => {
                    st.engine.input_mut().clear_composing();
                    st.engine.input_mut().type_text(&text);
                }
                Ime::Disabled => st.engine.input_mut().clear_composing(),
            },
            WindowEvent::Focused(focused) => {
                st.focused = focused;
                if !focused {
                    if !self.keep_keys {
                        st.engine.input_mut().lose_focus();
                    } else {
                        st.engine.input_mut().stop_rumble();
                    }
                    #[cfg(feature = "gamepad")]
                    st.pads.stop_rumble();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                st.engine.input_mut().set_cursor(Some(Vec2::new(position.x as f32, position.y as f32)));
            }
            WindowEvent::CursorLeft { .. } => st.engine.input_mut().set_cursor(None),
            WindowEvent::MouseWheel { delta, .. } => st.engine.input_mut().scroll(match delta {
                MouseScrollDelta::LineDelta(_, lines) => lines,
                MouseScrollDelta::PixelDelta(px) => px.y as f32 / 20.0,
            }),
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    WinitButton::Left => Some(MouseButton::Left),
                    WinitButton::Right => Some(MouseButton::Right),
                    WinitButton::Middle => Some(MouseButton::Middle),
                    _ => None,
                };
                if let Some(b) = b {
                    st.engine.input_mut().set_mouse_button(b, state == ElementState::Pressed);
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = now.duration_since(st.last).as_secs_f64().min(0.25);
                st.last = now;
                #[cfg(feature = "gamepad")]
                st.pads.poll(st.engine.input_mut());
                st.engine.advance(dt);
                if !st.focused {
                    st.engine.input_mut().stop_rumble();
                }
                #[cfg(feature = "gamepad")]
                if st.focused {
                    st.pads.sync_rumble(st.engine.input_mut());
                } else {
                    st.pads.stop_rumble();
                }
                st.apply_window_asks();

                let limit_hit = self.frame_limit.is_some_and(|n| st.frames + 1 >= n);
                #[cfg(not(target_arch = "wasm32"))]
                let captured = if let Some(out_path) = self.window_image_path.as_ref().filter(|_| limit_hit) {
                    let size = (st.surface_cfg.width, st.surface_cfg.height);
                    let format = st.surface_cfg.view_formats.first().copied().unwrap_or(st.surface_cfg.format);
                    let px = st.engine.capture_output(size, format);
                    if let Err(e) = crate::headless::save_png(out_path, size.0, size.1, &px) {
                        eprintln!("voidlith: output screenshot failed: {e}");
                    }
                    true
                } else {
                    false
                };
                #[cfg(target_arch = "wasm32")]
                let captured = false;
                if !captured {
                    use wgpu::CurrentSurfaceTexture as Cur;
                    match st.surface.get_current_texture() {
                        Cur::Success(tex) | Cur::Suboptimal(tex) => {
                            // Through an sRGB view where the surface itself is not sRGB (a browser's).
                            let format = st.surface_cfg.view_formats.first().copied();
                            let view = tex.texture.create_view(&wgpu::TextureViewDescriptor { format, ..Default::default() });
                            st.engine.render(&view, (st.surface_cfg.width, st.surface_cfg.height));
                            st.engine.renderer().gpu.queue.present(tex);
                        }
                        Cur::Outdated | Cur::Lost => {
                            st.surface.configure(&st.engine.renderer().gpu.device, &st.surface_cfg);
                        }
                        _ => {}
                    }
                }

                if st.frames == 0 {
                    st.engine.add_boot_phase("first frame", st.booted.elapsed().as_secs_f32() * 1000.0);
                }
                st.frames += 1;
                if limit_hit {
                    let secs = st.started.elapsed().as_secs_f64();
                    let s = st.engine.stats();
                    println!(
                        "voidlith: {} frames in {:.2}s ({:.1} fps); update {:.3} ms/tick, draw {:.3} ms/frame; adapter {}",
                        st.frames,
                        secs,
                        st.frames as f64 / secs,
                        s.update_ms,
                        s.draw_ms,
                        st.engine.renderer().gpu.info.name
                    );
                    let spread = |name: &str, r: &crate::engine::TimeRing| {
                        let p = r.spread();
                        format!("{name} p50 {:.2} p99 {:.2} max {:.2}", p.p50, p.p99, p.max)
                    };
                    println!("voidlith: last {} frames, ms: {}; {}; {}", s.frames.len(), spread("frame", &s.frames), spread("update", &s.updates), spread("draw", &s.draws));
                    let phases: Vec<String> = s.boot.phases().iter().map(|(name, ms)| format!("{name} {ms:.1}")).collect();
                    println!("voidlith: boot {:.1} ms to the first frame: {}", s.boot.total_ms(), phases.join(", "));
                    if let Some(path) = &self.final_image_path {
                        let (w, h, px) = st.engine.renderer().read_final();
                        if let Err(e) = crate::headless::save_png(path, w, h, &px) {
                            eprintln!("voidlith: screenshot failed: {e}");
                        }
                    }
                }
                if limit_hit || st.engine.quit_requested() {
                    #[cfg(feature = "gamepad")]
                    st.pads.stop_rumble();
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.take_pending(event_loop);
        if let Some(st) = &self.state {
            st.window.request_redraw();
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::is_game_folder;

    #[test]
    fn an_embedded_game_owns_its_executables_folder_without_assets() {
        let empty = std::env::temp_dir().join("voidlith-no-assets-folder");
        assert!(!is_game_folder(&empty, false));
        assert!(is_game_folder(&empty, true));
        assert!(is_game_folder(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), false), "a folder with assets/ is the game's");
    }
}
