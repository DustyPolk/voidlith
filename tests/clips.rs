//! Clips of the last seconds (SPEC.md section 18.5):
//! `Engine::keep_clips`, `Engine::save_clip`, `Ctx::save_clip` and the F12 key. A clip is
//! drawn again on a worker thread from the game's `init` and the recorded input, and its
//! frames are the pictures the live game showed. With a palette it is one looping GIF.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::clips::ClipOptions;
use voidlith::gfx::particles::Spawn;
use std::path::{Path, PathBuf};

#[cfg(feature = "lua")]
#[path = "../examples/game.rs"]
#[allow(dead_code)]
mod game;

#[path = "../examples/showcase.rs"]
#[allow(dead_code)]
mod showcase;

/// Creatures that hop about a strip of ground, digging now and then with a burst of sparks,
/// so a clip has terrain that changes and particles in the air. C asks for a clip of five
/// seconds from `update`.
#[derive(Clone)]
struct Diggers {
    hoppers: Vec<ActorId>,
    steps: u32,
}

impl Diggers {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|x, y| (y >= 40).then_some([120 + (x % 7) as u8 * 8, 90, 60, 255]));
        let mut game = Diggers { hoppers: Vec::new(), steps: 0 };
        for i in 0..4 {
            game.hoppers.push(ctx.actors.spawn(Actor::at(Vec2::new(16.0 + i as f32 * 24.0, 30.0))).unwrap());
        }
        game
    }
}

impl Game for Diggers {

    fn update(&mut self, ctx: &mut Ctx) {
        for &id in &self.hoppers {
            let (hop, to) = (ctx.rng.chance(0.1), Vec2::new(ctx.rng.range(-1.5, 1.5), -ctx.rng.range(1.5, 3.0)));
            if let Some(a) = ctx.actors.get_mut(id)
                && a.on_ground
            {
                a.vel = if hop { to } else { Vec2::new(a.vel.x * 0.8, a.vel.y) };
            }
        }
        if self.steps % 20 == 7 {
            let id = self.hoppers[ctx.rng.below(self.hoppers.len() as u32) as usize];
            if let Some(pos) = ctx.actors.get(id).map(|a| a.pos) {
                ctx.world.terrain.as_mut().unwrap().carve_circle(pos + Vec2::new(0.0, 4.0), 4.0, |_| {});
                for i in 0..24 {
                    let vel = Vec2::new(ctx.rng.range(-1.5, 1.5), -ctx.rng.range(0.5, 2.5));
                    ctx.gfx.particles.spawn(Spawn { pos, vel, rgb: [255, 200 - i * 4, 80], life: 50.0, kind: 1 });
                }
            }
        }
        self.steps += 1;
        if ctx.input.key_pressed(Key::C) {
            ctx.save_clip(5.0);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.light(Light::point(Vec2::new(64.0, 20.0), 80.0).color(Color::rgb8(255, 220, 180)));
    }
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn press(h: &mut HeadlessGame<impl Game>, key: Key) {
    h.engine.input.set_key(key, true);
    h.step();
    h.engine.input.set_key(key, false);
}

fn frames_in(folder: &Path) -> usize {
    std::fs::read_dir(folder).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "png")).count()
}

#[test]
fn a_clip_is_refused_when_it_cannot_be_drawn_and_one_asked_for_early_is_what_there_is() {
    let mut h = HeadlessGame::new(&Config::new("clips"), 1, Diggers::init).unwrap();
    h.engine.clips.dir = out_dir("clips_diggers");
    assert!(h.engine.save_clip(1.0).unwrap_err().contains("keep_clips"), "with clips off");
    h.engine.keep_clips(5);
    assert!(h.engine.clips_kept());
    assert!(h.engine.save_clip(1.0).unwrap_err().contains("nothing has been played"));

    // C at the 121st tick: the game asks for five seconds, and two have been played.
    for _ in 0..120 {
        h.step();
    }
    press(&mut h, Key::C);
    let end = h.engine.time.played();
    assert_eq!(end, 121);
    let live = h.engine.renderer.read_final();
    assert!(h.engine.clip_progress().is_some(), "the clip is being drawn");
    assert!(h.engine.save_clip(1.0).unwrap_err().contains("another clip"));
    let clip = h.engine.wait_for_clip().expect("a clip was asked for").unwrap();
    assert_eq!(clip.frames, 61, "every second tick of the 121 played");
    assert!((clip.asked - 5.0).abs() < 1e-6 && (clip.seconds - 61.0 * 2.0 / 60.0).abs() < 1e-4, "{clip:?}");
    assert!(h.engine.clip_message().contains("all there is"), "the line says so: {}", h.engine.clip_message());
    assert_eq!(frames_in(&clip.folder), 61);
    assert!(read_png(&clip.folder.join("0060.png")) == live, "the clip's last frame is the picture shown live at its tick");
    assert!(h.engine.wait_for_clip().is_none(), "how it ended is told once");

    // F12 saves as long a clip as is kept, here five seconds.
    for _ in 0..300 {
        h.step();
    }
    press(&mut h, Key::F12);
    let clip = h.engine.wait_for_clip().unwrap().unwrap();
    assert_eq!((clip.frames, clip.folder.file_name().unwrap().to_str().unwrap()), (150, "clip-002"));
    assert!(h.engine.clip_message().contains("clip-002") && !h.engine.clip_message().contains("all there is"));

    // Clips kept from a later tick have no start to replay from.
    let mut late = HeadlessGame::new(&Config::new("clips"), 1, Diggers::init).unwrap();
    late.engine.clips.dir = out_dir("clips_late");
    late.step();
    late.engine.keep_clips(5);
    late.step();
    assert!(late.engine.save_clip(1.0).unwrap_err().contains("before the first tick"));
}

/// A five-second clip of the reference game, its last frame and
/// its first equal to the pictures the live game showed at those ticks. The live game's
/// frame times before and while the clip is drawn are printed (SPEC 19.5).
#[cfg(feature = "lua")]
#[test]
fn a_clip_of_the_reference_game_ends_on_the_picture_shown_live() {
    let mut h = game::headless().unwrap();
    h.engine.clips.dir = out_dir("clips_game");
    h.engine.clips.options.keep_frames = true;
    h.engine.keep_clips(10);
    let mut bot = game::Bot::default();
    game::start(&mut h).unwrap();
    // Play on into the first room, past the pool, and note the picture five seconds before
    // the clip ends, which is its first frame.
    let end = h.engine.time.played() + 480;
    let first = end - 298;
    let mut first_live = None;
    let mut before = Vec::new();
    while h.engine.time.played() < end {
        bot.drive(&mut h).unwrap();
        let t0 = std::time::Instant::now();
        h.step();
        before.push(t0.elapsed().as_secs_f64() * 1000.0);
        if h.engine.time.played() == first {
            first_live = Some(h.engine.renderer.read_final());
        }
    }
    let live = h.engine.renderer.read_final();
    let asked = std::time::Instant::now();
    let folder = h.engine.save_clip(5.0).unwrap();
    // The live game plays on while the clip is drawn.
    let mut during = Vec::new();
    while h.engine.clip_progress().is_some_and(|(done, all)| done < all) && during.len() < 20_000 {
        bot.drive(&mut h).unwrap();
        let t0 = std::time::Instant::now();
        h.step();
        during.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let clip = h.engine.wait_for_clip().unwrap().unwrap();
    let drawn_in = asked.elapsed().as_secs_f64();
    assert_eq!((clip.frames, &clip.folder), (150, &folder));
    let worst = |t: &[f64]| t.iter().cloned().fold(0.0, f64::max);
    let mean = |t: &[f64]| t.iter().sum::<f64>() / t.len().max(1) as f64;
    let before = &before[before.len() - 180..];
    println!(
        "live frames: {:.2} ms on average and {:.2} ms at worst in the last 180 before the clip; {:.2} and {:.2} in the {} while it was drawn; the clip of {} ticks played took {drawn_in:.2} s",
        mean(before),
        worst(before),
        mean(&during),
        worst(&during),
        during.len(),
        end
    );
    let shots = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots/65a");
    std::fs::create_dir_all(&shots).unwrap();
    for (name, frame) in [("clip_first.png", "0000.png"), ("clip_middle.png", "0075.png"), ("clip_last.png", "0149.png")] {
        std::fs::copy(folder.join(frame), shots.join(name)).unwrap();
    }
    let (w, ht, px) = &live;
    voidlith::headless::save_png(shots.join("live_at_the_end.png"), *w, *ht, px).unwrap();
    assert!(read_png(&folder.join("0149.png")) == live, "the clip's last frame is the picture shown live at its tick");
    assert!(read_png(&folder.join("0000.png")) == first_live.unwrap(), "and its first is the one shown five seconds before");

    // The clip is also one GIF, three times as large, each of its
    // frames the PNG frame it came from, with delays of 3, 3 and 4 hundredths in turn.
    let gif = clip.gif.as_ref().expect("the reference game has a palette, so the clip is a GIF");
    assert_eq!(gif, &folder.join("clip-001.gif"));
    assert!(h.engine.clip_message().ends_with("clip-001.gif (5.0 s)"), "{}", h.engine.clip_message());
    let (w, ht, frames) = decode_gif(gif);
    let (pw, ph, _) = read_png(&folder.join("0000.png"));
    assert_eq!((w, ht), (pw * 3, ph * 3));
    assert_eq!(frames.len(), 150);
    for (i, (delay, px)) in frames.iter().enumerate() {
        assert_eq!(*delay, [3, 3, 4][i % 3], "frame {i}'s delay");
        assert!(*px == scaled(&read_png(&folder.join(format!("{i:04}.png"))), 3), "GIF frame {i} is its PNG frame, three times as large");
    }
    let to = shots.parent().unwrap().join("65b");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::copy(gif, to.join("reference_game.gif")).unwrap();
}

/// Decodes a GIF into its width, height and each frame as it is shown, with its delay: the
/// frames drawn over each other, as a browser does with frames kept (`DisposalMethod::Keep`).
fn decode_gif(path: &Path) -> (u32, u32, Vec<(u16, Vec<u8>)>) {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut dec = opts.read_info(std::fs::File::open(path).unwrap()).unwrap();
    assert_eq!(dec.repeat(), gif::Repeat::Infinite, "the GIF loops");
    let (w, h) = (dec.width() as u32, dec.height() as u32);
    let mut canvas = vec![0u8; (w * h * 4) as usize];
    let mut out = Vec::new();
    while let Some(f) = dec.read_next_frame().unwrap() {
        assert_eq!(f.dispose, gif::DisposalMethod::Keep);
        for y in 0..f.height as u32 {
            for x in 0..f.width as u32 {
                let s = ((y * f.width as u32 + x) * 4) as usize;
                if f.buffer[s + 3] != 0 {
                    let d = (((f.top as u32 + y) * w + f.left as u32 + x) * 4) as usize;
                    canvas[d..d + 4].copy_from_slice(&f.buffer[s..s + 4]);
                }
            }
        }
        out.push((f.delay, canvas.clone()));
    }
    (w, h, out)
}

/// A picture drawn `k` times as large, each pixel a square.
fn scaled((w, h, px): &(u32, u32, Vec<u8>), k: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() * (k * k) as usize);
    for y in 0..h * k {
        for x in 0..w * k {
            let s = (((y / k) * w + x / k) * 4) as usize;
            out.extend_from_slice(&px[s..s + 4]);
        }
    }
    out
}

/// How many pixels two pictures of the same size differ in.
fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(p, q)| p != q).count()
}

/// A light that circles a lit floor once every 46 ticks, so the scene loops every 23 frames
/// of a clip; a palette, so that its clip is a GIF.
#[derive(Clone)]
struct Orbit {
    tick: u64,
}

impl Orbit {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.set_palette(Some(Palette::from_hex(&[0x10101c, 0x2c2a3a, 0x4e4a5e, 0x7d6f80, 0xb59a8a, 0xe8cfa6, 0x5b3a29, 0x9c5a34])));
        ctx.gfx.settings.lighting = true;
        ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|x, y| (y >= 36).then_some([150 + (x % 5) as u8 * 10, 120, 90, 255]));
        Orbit { tick: 0 }
    }
}

impl Game for Orbit {

    fn update(&mut self, _ctx: &mut Ctx) {
        self.tick += 1;
    }

    fn draw(&self, frame: &mut Frame) {
        let a = (self.tick % 46) as f32 / 46.0 * std::f32::consts::TAU;
        frame.light(Light::point(Vec2::new(64.0 + 44.0 * a.cos(), 30.0 + 4.0 * a.sin()), 40.0).color(Color::rgb8(255, 210, 150)));
    }
}

/// A seamless clip of a looping scene ends so that its first frame comes
/// next as the scene would have; without a palette a clip stays as PNG frames and says why.
#[test]
fn a_seamless_clip_of_a_looping_scene_ends_where_it_loops() {
    let mut h = HeadlessGame::new(&Config::new("clips"), 1, Orbit::init).unwrap();
    h.engine.clips.dir = out_dir("clips_orbit");
    h.engine.clips.options = ClipOptions { scale: 2, seamless: true, keep_frames: false };
    h.engine.keep_clips(3);
    // Play 4 seconds, and note every second tick of the last three, as the clip will draw.
    let end = 240;
    let first = end - 178;
    let mut live = Vec::new();
    while h.engine.time.played() < end {
        h.step();
        let at = h.engine.time.played();
        if at >= first && (at - first).is_multiple_of(2) {
            live.push(h.engine.renderer.read_final());
        }
    }
    assert_eq!(live.len(), 90);
    h.engine.save_clip(3.0).unwrap();
    let clip = h.engine.wait_for_clip().unwrap().unwrap();
    // The scene comes back to its first frame at frame 69, in the clip's last second, so the
    // clip ends on frame 68 and its first frame comes after as frame 69 would have.
    let apart: Vec<usize> = (60..90).map(|j| pixels_apart(&live[j].2, &live[0].2)).collect();
    println!("pixels apart from the first frame, frames 60 to 89: {apart:?}");
    assert_eq!(clip.frames, 69, "{clip:?}");
    assert!(pixels_apart(&live[69].2, &live[0].2) <= 4, "the frame after the clip's last is within a few pixels of its first");
    assert!((clip.seconds - 69.0 * 2.0 / 60.0).abs() < 1e-4);
    assert!(!h.engine.clip_message().contains("all there is"), "{}", h.engine.clip_message());
    let gif = clip.gif.as_ref().unwrap();
    assert_eq!(frames_in(&clip.folder), 0, "a GIF alone, without its PNG frames");
    let (w, ht, frames) = decode_gif(gif);
    assert_eq!((w, ht, frames.len()), (live[0].0 * 2, live[0].1 * 2, 69));
    for (i, (_, px)) in frames.iter().enumerate() {
        assert!(*px == scaled(&live[i], 2), "GIF frame {i} is the picture shown live");
    }
    let shots = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots/65b");
    std::fs::create_dir_all(&shots).unwrap();
    std::fs::copy(gif, shots.join("seamless_orbit.gif")).unwrap();
    for (name, i) in [("orbit_first.png", 0), ("orbit_last.png", 68), ("orbit_after_the_end.png", 69)] {
        let (w, ht, px) = &live[i];
        voidlith::headless::save_png(shots.join(name), *w, *ht, px).unwrap();
    }

    // Without a palette the clip stays as PNG frames, and the line says why.
    let mut plain = HeadlessGame::new(&Config::new("clips"), 1, Diggers::init).unwrap();
    plain.engine.clips.dir = out_dir("clips_plain");
    plain.engine.keep_clips(1);
    for _ in 0..30 {
        plain.step();
    }
    let clip = {
        plain.engine.save_clip(1.0).unwrap();
        plain.engine.wait_for_clip().unwrap().unwrap()
    };
    assert_eq!(clip.gif, Err("the palette is off".to_string()));
    assert_eq!(frames_in(&clip.folder), 15);
    assert!(plain.engine.clip_message().contains("as PNG frames, as the palette is off"), "{}", plain.engine.clip_message());
}

#[derive(Clone)]
struct Visits {
    count: u32,
}

impl Visits {
    fn init(ctx: &mut Ctx) -> Self {
        let files = ctx.user_files();
        let before: u32 = files.read("visits.txt").unwrap().map_or(0, |b| String::from_utf8(b).unwrap().parse().unwrap());
        files.write("visits.txt", (before + 1).to_string().as_bytes()).unwrap();
        Visits { count: before + 1 }
    }
}

impl Game for Visits {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 20 {
            ctx.user_files().write("progress.txt", b"tick 20").unwrap();
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.rect(Vec2::new(4.0, 4.0), Vec2::new(10.0 * self.count as f32, 8.0), Color::WHITE);
    }
}

fn files_in(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect();
    files.sort();
    files
}

#[test]
fn a_clip_draws_what_the_player_saw_and_leaves_the_players_files_alone() {
    let player = out_dir("clips_player_files");
    std::fs::create_dir_all(&player).unwrap();
    std::fs::write(player.join("visits.txt"), "1").unwrap();
    let mut h = HeadlessGame::new(&Config::new("clips").user_dir(&player), 1, Visits::init).unwrap();
    h.engine.clips.dir = out_dir("clips_visits");
    h.engine.clips.options.keep_frames = true;
    h.engine.keep_clips(1);
    let mut live = Vec::new();
    while h.engine.time.played() < 40 {
        h.step();
        if h.engine.time.played().is_multiple_of(2) {
            live.push(h.engine.renderer.read_final());
        }
    }
    assert_eq!(h.engine.game.count, 2);
    let before = files_in(&player);
    assert_eq!(before, [("progress.txt".to_string(), b"tick 20".to_vec()), ("visits.txt".to_string(), b"2".to_vec())]);

    h.engine.save_clip(1.0).unwrap();
    let clip = h.engine.wait_for_clip().unwrap().unwrap();

    assert_eq!(files_in(&player), before, "drawing the clip wrote no player file");
    assert_eq!(frames_in(&clip.folder), live.len());
    for (i, shown) in live.iter().enumerate() {
        assert!(read_png(&clip.folder.join(format!("{i:04}.png"))) == *shown, "clip frame {i} is the picture shown live");
    }
}

/// A ten-second clip of the showcase's first exhibits, and the
/// size of its GIF (SPEC 19.5).
#[test]
fn a_ten_second_clip_of_the_showcase_is_a_small_gif() {
    let mut h = showcase::headless().unwrap();
    h.engine.clips.dir = out_dir("clips_showcase");
    h.engine.keep_clips(10);
    let mut bot = showcase::Bot::default();
    while h.engine.time.played() < 900 {
        bot.drive(&mut h);
        h.step();
    }
    let asked = std::time::Instant::now();
    h.engine.save_clip(10.0).unwrap();
    let clip = h.engine.wait_for_clip().unwrap().unwrap();
    let gif = clip.gif.as_ref().expect("the showcase has a palette");
    let bytes = std::fs::metadata(gif).unwrap().len();
    let (w, ht, frames) = decode_gif(gif);
    println!("a {:.1} s clip of the showcase, {} frames of {w} x {ht}: {bytes} bytes ({:.0} KB), drawn and written in {:.2} s", clip.seconds, frames.len(), bytes as f64 / 1024.0, asked.elapsed().as_secs_f64());
    assert_eq!((clip.frames, frames.len()), (300, 300));
    assert_eq!((w, ht), (showcase::W * 3, showcase::H * 3));
    let shots = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots/65b");
    std::fs::create_dir_all(&shots).unwrap();
    std::fs::copy(gif, shots.join("showcase_ten_seconds.gif")).unwrap();
    for (name, i) in [("showcase_gif_first.png", 0), ("showcase_gif_middle.png", 150), ("showcase_gif_last.png", 299)] {
        voidlith::headless::save_png(shots.join(name), w, ht, &frames[i].1).unwrap();
    }
}
