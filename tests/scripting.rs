//! Lua behaviours, run through the real engine loop without a window.

use voidlith::gfx::frame::Light;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::particles::ParticleKind;
use voidlith::world::walk::WalkKind;
use voidlith::tiled::load_tiled;
use voidlith::script::Scripts;

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h
}

/// An actor that neither falls nor collides, so scripts alone decide where it is.
fn floating() -> Actor {
    Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }
}

fn x_of(h: &HeadlessGame<Empty>, id: ActorId) -> f32 {
    h.engine.actors.get(id).unwrap().pos.x
}

const MOVER: &str = "return { update = function(self) self.pos = self.pos + vec2(1, 0) end }";

#[test]
fn update_hook_runs_once_per_tick() {
    let mut h = game();
    h.engine.scripts.load_source("mover", MOVER).unwrap();
    let id = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(x_of(&h, id), 10.0);
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn run_hook_is_a_coroutine_that_waits_in_ticks() {
    let mut h = game();
    let src = "return { run = function(self) wait(5); self.pos = vec2(100, 0); wait(5); self.pos = vec2(200, 0) end }";
    h.engine.scripts.load_source("waiter", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("waiter", floating()).unwrap();
    let mut seen = Vec::new();
    for _ in 0..14 {
        h.step();
        seen.push(x_of(&h, id));
    }
    assert_eq!(seen[3], 0.0);
    assert_eq!(seen[7], 100.0);
    assert_eq!(seen[13], 200.0);
}

#[test]
fn a_script_error_is_reported_and_only_stops_that_actor() {
    let mut h = game();
    h.engine.scripts.load_source("mover", MOVER).unwrap();
    h.engine.scripts.load_source("bad", "return { update = function(self) error('boom') end }").unwrap();
    let good = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    h.engine.ctx().spawn_scripted("bad", floating()).unwrap();
    for _ in 0..5 {
        h.step();
    }
    let errors = h.engine.scripts.take_errors();
    assert_eq!(errors.len(), 1, "the broken actor is disabled after its first error: {errors:?}");
    assert!(errors[0].contains("bad.update") && errors[0].contains("boom"), "{errors:?}");
    assert_eq!(x_of(&h, good), 5.0);
}

#[test]
fn an_infinite_loop_is_stopped() {
    let mut h = game();
    h.engine.scripts.load_source("mover", MOVER).unwrap();
    h.engine.scripts.load_source("stuck", "return { update = function(self) while true do end end }").unwrap();
    let good = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    h.engine.ctx().spawn_scripted("stuck", floating()).unwrap();
    h.step();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("too long"), "{errors:?}");
    assert_eq!(x_of(&h, good), 2.0);
}

#[test]
fn scripts_can_spawn_message_and_remove_actors() {
    let mut h = game();
    let child = "return {
        poke = function(self, n) self.pos = vec2(n, n) end,
        update = function(self) if time.tick() >= 3 then self:despawn() end end,
    }";
    let parent = "return { spawn = function(self)
        self:tag('parent')
        local c = world.spawn('child', vec2(5, 5))
        c.gravity = 0
        c.collides = false
        c:send('poke', 7)
        assert(world.nearest(vec2(0, 0), 'parent', 100).id == self.id)
        assert(#world.find('parent') == 1)
    end }";
    h.engine.scripts.load_source("child", child).unwrap();
    h.engine.scripts.load_source("parent", parent).unwrap();
    h.engine.ctx().spawn_scripted("parent", floating()).unwrap();
    assert_eq!(h.engine.actors.len(), 2);
    let poked = h.engine.actors.iter().any(|(_, a)| a.pos == Vec2::new(7.0, 7.0));
    assert!(poked, "the child should have received the message");
    for _ in 0..6 {
        h.step();
    }
    assert_eq!(h.engine.actors.len(), 1);
    assert_eq!(h.engine.scripts.scripted_actors(), 1);
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn behaviours_load_from_bytecode() {
    let mut h = game();
    let bytecode = Scripts::compile(MOVER).unwrap();
    assert!(!bytecode.starts_with(b"return"));
    h.engine.scripts.load_bytecode("mover", &bytecode).unwrap();
    let id = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(x_of(&h, id), 4.0);
}

#[test]
fn saving_a_script_file_changes_running_actors() {
    let mut h = game();
    h.engine.hot_reload.enabled = true;
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("reload_test.luau");
    std::fs::write(&path, MOVER).unwrap();
    h.engine.scripts.load_file("mover", &path).unwrap();
    let id = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(x_of(&h, id), 5.0);

    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(&path, MOVER.replace("vec2(1, 0)", "vec2(10, 0)")).unwrap();
    for _ in 0..40 {
        h.step(); // the file is checked every 30 ticks
    }
    let before = x_of(&h, id);
    h.step();
    assert_eq!(x_of(&h, id) - before, 10.0);

    // A broken save keeps the previous version running.
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(&path, "return {{{ not lua").unwrap();
    for _ in 0..40 {
        h.step();
    }
    let before = x_of(&h, id);
    h.step();
    assert_eq!(x_of(&h, id) - before, 10.0);
    assert!(h.engine.scripts.take_errors().iter().any(|e| e.contains("keeping the old version")));
}

#[test]
fn scripts_are_sandboxed_and_use_the_engine_random_generator() {
    let mut h = game();
    let src = "return { spawn = function(self)
        assert(io == nil and (os == nil or os.execute == nil), 'file and process access must not exist')
        assert(not pcall(function() world.spawn = nil end), 'engine tables must be read-only')
        assert(not pcall(function() math.floor = nil end), 'standard libraries must be read-only')
        local r = math.random()
        assert(r >= 0 and r < 1)
        self.pos = vec2(math.random(1, 6), 0)
    end }";
    h.engine.scripts.load_source("probe", src).unwrap();
    let a = h.engine.ctx().spawn_scripted("probe", floating()).unwrap();
    assert!(h.engine.scripts.take_errors().is_empty());
    let first = x_of(&h, a);
    assert!((1.0..=6.0).contains(&first));

    // Same seed, same result.
    let mut h2 = game();
    h2.engine.scripts.load_source("probe", src).unwrap();
    let b = h2.engine.ctx().spawn_scripted("probe", floating()).unwrap();
    assert_eq!(x_of(&h2, b), first);
}

#[test]
fn scripted_actors_collide_with_tiles() {
    let mut h = game();
    load_tiled(&mut h.engine.renderer, &mut h.engine.sim.world, "assets/level.tmj", Vec2::ZERO, 10).unwrap();
    h.engine.scripts.load_source("walker", "return { update = function(self) self.vel = vec2(1, self.vel.y) end }").unwrap();
    // Start in the air above the grass at the left of the level; the crate at x=104 blocks the way.
    let id = h.engine.ctx().spawn_scripted("walker", Actor { step_up: 0, ..Actor::at(Vec2::new(20.0, 80.0)) }).unwrap();
    for _ in 0..200 {
        h.step();
    }
    let a = h.engine.actors.get(id).unwrap();
    assert!(a.on_ground && a.hit_wall, "should be standing against the crate: {a:?}");
    assert_eq!(a.pos.y, 112.0, "standing on the ground row that starts at y=112");
    assert_eq!(a.pos.x + a.half_width, 96.0, "stopped at the left face of the crates");
}

#[test]
fn a_long_pause_between_ticks_is_not_mistaken_for_a_stuck_script() {
    // Regression: the time limit used to stay armed after the last hook, so a pause longer
    // than the budget (hit-stop, a slow frame, a dragged window) made the next tick fail.
    let mut h = game();
    h.engine.scripts.load_source("mover", MOVER).unwrap();
    let id = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    h.step();
    std::thread::sleep(std::time::Duration::from_millis(60));
    h.step();
    h.engine.time.hitstop(3);
    for _ in 0..3 {
        h.step(); // frozen ticks: scripts do not run
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
    h.step();
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    assert_eq!(x_of(&h, id), 3.0);
}

#[test]
fn fields_stay_in_step_between_rust_and_lua() {
    let mut h = game();
    let src = "return {
        update = function(self)
            self.vars.seen = self.pos.x
            self.flash = 0.75
            self.flip = true
            self.layer = 42
            self.vel = vec2(2, 0)
        end,
        report = function(self) self.height = self.vars.seen end,
    }";
    h.engine.scripts.load_source("probe", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("probe", floating()).unwrap();
    // A change made by game code is what the script sees on its next tick...
    h.engine.actors.get_mut(id).unwrap().pos = Vec2::new(50.0, 9.0);
    h.step();
    // ...and what the script wrote is in the actor afterwards.
    let a = *h.engine.actors.get(id).unwrap();
    assert_eq!((a.flip, a.layer, a.vel), (true, 42, Vec2::new(2.0, 0.0)));
    assert!((a.flash - 0.67).abs() < 0.001, "0.75 set by the script, less one tick of fading: {}", a.flash);
    assert_eq!(a.pos, Vec2::new(52.0, 9.0), "moved by the velocity the script set");
    // Fields the script did not touch are left alone.
    assert_eq!((a.gravity, a.collides, a.visible), (0.0, false, true));
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn stale_handles_and_unknown_fields_are_errors_not_corruption() {
    let mut h = game();
    let victim = "return {}";
    let killer = "return {
        spawn = function(self) self.vars.target = world.nearest(vec2(0, 0), 'victim', 100) end,
        update = function(self)
            local t = self.vars.target
            if time.tick() == 1 then t:despawn() end
            if time.tick() == 3 then
                assert(not t:alive())
                assert(not self:overlaps(t))
                t.pos = vec2(999, 999) -- the slot now belongs to another actor
            end
        end,
    }";
    h.engine.scripts.load_source("victim", victim).unwrap();
    h.engine.scripts.load_source("killer", killer).unwrap();
    h.engine.scripts.load_source("typo", "return { update = function(self) self.vel = vec2(self.posx, 0) end }").unwrap();
    let tag = h.engine.actors.tag("victim");
    let v = h.engine.ctx().spawn_scripted("victim", Actor { tags: tag, ..floating() }).unwrap();
    h.engine.ctx().spawn_scripted("killer", floating()).unwrap();
    h.engine.ctx().spawn_scripted("typo", floating()).unwrap();
    h.step();
    h.step();
    assert!(!h.engine.actors.alive(v));
    // Reuse the freed slot, then let the killer write through its stale handle.
    let newcomer = h.engine.actors.spawn(floating()).unwrap();
    h.step();
    h.step();
    assert_eq!(h.engine.actors.get(newcomer).unwrap().pos, Vec2::ZERO, "a stale handle must not move the new actor");
    let errors = h.engine.scripts.take_errors();
    assert!(errors.iter().any(|e| e.contains("killer.update") && e.contains("no longer exists")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("typo.update") && e.contains("no field 'posx'")), "{errors:?}");
}

#[test]
fn a_script_can_slow_time_down() {
    let mut h = game();
    // Moves one pixel per tick; on its third tick it halves the time scale.
    let src = "return { update = function(self)
        self.pos = self.pos + vec2(1, 0)
        if time.tick() == 2 then
            assert(time.scale() == 1)
            time.set_scale(0.5)
        end
    end }";
    h.engine.scripts.load_source("slow", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("slow", floating()).unwrap();
    for _ in 0..3 {
        h.step();
    }
    assert_eq!((x_of(&h, id), h.engine.time.scale()), (3.0, 0.5));
    // Ten more frames are five more ticks.
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(x_of(&h, id), 8.0);
    assert!(h.engine.scripts.take_errors().is_empty());
}

/// A slime that floats in the middle of the view, with the behaviour `src`.
fn slime_game(src: &str) -> HeadlessGame<Empty> {
    let mut h = game();
    let sheet = h.engine.assets.load_sheet(&mut h.engine.renderer, "slime", "assets/slime.aseprite", Pivot::At(8, 12)).unwrap();
    // Pieces that float and neither collide nor fade.
    h.engine.renderer.particles.set_kind(1, ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() });
    h.engine.scripts.load_source("slime", src).unwrap();
    let mut actor = Actor { sheet: Some(sheet), ..floating() };
    actor.anim = h.engine.assets.sheet(sheet).all();
    actor.pos = Vec2::new(0.0, 6.0);
    h.engine.ctx().spawn_scripted("slime", actor).unwrap();
    h
}

#[test]
fn a_script_can_shatter_an_actor_and_land_a_whole_hit() {
    // On its third tick the slime breaks into its own pixels and is removed. The wind is slow,
    // so the pieces have not left yet: the picture is the same as with the slime still there.
    let mut broken = slime_game(
        "return { update = function(self)
            if time.tick() == 2 then
                local pieces = self:shatter({ impulse = 'blow', dir = vec2(0.25, 0), kind = 1 })
                assert(pieces > 20, 'pieces: ' .. pieces)
                self:despawn()
            end
        end }",
    );
    let mut whole = slime_game("return {}");
    for _ in 0..3 {
        broken.step();
        whole.step();
    }
    assert_eq!(broken.engine.scripts.take_errors(), Vec::<String>::new());
    assert_eq!(broken.engine.actors.len(), 0);
    let (a, b) = (broken.engine.renderer.read_final(), whole.engine.renderer.read_final());
    assert!(a.2.as_chunks::<4>().0.iter().any(|px| px[..3] != [0, 0, 0]), "nothing is drawn");
    assert_eq!(a.2, b.2, "the pieces are not the slime");

    // One call for a whole hit: shockwave, flash and shake start, the game freezes, and the
    // actor named in `shatter` goes to pieces. An unknown impulse is a script error.
    let mut h = slime_game(
        "return { update = function(self)
            if time.tick() == 1 then
                local pieces = fx.impact(self.center, { shatter = self, kind = 1, hitstop = 4 })
                assert(pieces > 20, 'pieces: ' .. pieces)
                assert(fx.impact(self.center) == 0)
                self.visible = false
            elseif time.tick() == 3 then
                self:shatter({ impulse = 'melt' })
            end
        end }",
    );
    h.step();
    h.step();
    assert_eq!(h.engine.fx.active(), 6, "two hits of three effects each");
    let tick = h.engine.time.tick;
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, tick, "four ticks of hit-stop");
    assert!(h.engine.scripts.take_errors().is_empty());
    h.step();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("unknown impulse 'melt'"), "{errors:?}");
}

#[test]
fn the_vector_helpers_are_there_for_scripts() {
    let mut h = game();
    let src = "return { spawn = function(self)
        local v = vec2(3, 4)
        assert(length(v) == 5, 'length')
        assert((v + vec2(1, 1)).x == 4 and (v * 2).y == 8 and v == vec2(3, 4), 'arithmetic')
        self.pos = v
    end }";
    h.engine.scripts.load_source("vectors", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("vectors", floating()).unwrap();
    h.step();
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    assert_eq!(x_of(&h, id), 3.0);
}

#[test]
fn scripts_read_actions_by_name_and_keys_as_before() {
    let mut h = game();
    h.engine.input.bind("jump", [Key::Space, Key::Up]);
    h.engine.input.bind_axis("move", Key::A, Key::D);
    // x: the axis. y: 1 while jump is held, plus 10 in the tick it goes down and 100 in the tick it goes up.
    let src = "return { update = function(self)
        local y = if input.down('jump') then 1 else 0
        if input.pressed('jump') then y += 10 end
        if input.released('jump') then y += 100 end
        self.pos = vec2(input.axis('move') + input.axis('a', 'd') * 10, y)
    end }";
    h.engine.scripts.load_source("reader", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("reader", floating()).unwrap();
    let mut seen = Vec::new();
    for (up, d) in [(true, true), (true, false), (false, false)] {
        h.engine.input.set_key(Key::Up, up);
        h.engine.input.set_key(Key::D, d);
        h.step();
        seen.push(h.engine.actors.get(id).unwrap().pos);
    }
    assert_eq!(seen, [Vec2::new(11.0, 11.0), Vec2::new(0.0, 1.0), Vec2::new(0.0, 100.0)]);
    assert!(h.engine.scripts.take_errors().is_empty());

    // A name that is neither an action nor a key is an error that says so.
    h.engine.scripts.load_source("typo", "return { update = function(self) return input.down('jmup') end }").unwrap();
    h.engine.ctx().spawn_scripted("typo", floating()).unwrap();
    h.engine.scripts.load_source("no_axis", "return { update = function(self) return input.axis('steer') end }").unwrap();
    h.engine.ctx().spawn_scripted("no_axis", floating()).unwrap();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 2 && errors[0].contains("unknown key or action 'jmup'") && errors[1].contains("there is no action named 'steer'"), "{errors:?}");
}

#[test]
fn scripts_read_function_keys_backspace_and_escape_aliases() {
    let mut h = game();
    let src = "return { update = function(self)
        local bits = 0
        if input.down('backspace') then bits += 1 end
        if input.pressed('F1') then bits += 2 end
        if input.down('f12') then bits += 4 end
        if input.released('esc') then bits += 8 end
        if input.down('ESCAPE') then bits += 16 end
        self.pos = vec2(bits, 0)
    end }";
    h.engine.scripts.load_source("keys", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("keys", floating()).unwrap();

    h.engine.input.set_key(Key::Backspace, true);
    h.engine.input.set_key(Key::F1, true);
    h.engine.input.set_key(Key::F12, true);
    h.engine.input.set_key(Key::Escape, true);
    h.step();
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    assert_eq!(x_of(&h, id), 23.0);

    h.engine.input.set_key(Key::Escape, false);
    h.step();
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    assert_eq!(x_of(&h, id), 13.0);
}

/// The Lua `audio` table, heard through an offline output instead of a sound device.
#[test]
fn a_script_plays_a_named_sound_and_stops_it() {
    let mut h = game();
    let mut output = h.engine.audio.connect_offline(48_000);
    h.engine.audio.add("tone", Sound::from_samples(48_000, 1, vec![0.5; 48_000]).unwrap());
    // Tick 0: play, to the right at half volume. Tick 2: stop it.
    let src = "return { update = function(self)
        if time.tick() == 0 then
            self.vars.voice = audio.play('tone', { volume = 0.5, pan = 1, loop = true })
        elseif time.tick() == 2 then
            audio.stop(self.vars.voice)
        end
    end }";
    h.engine.scripts.load_source("player", src).unwrap();
    h.engine.ctx().spawn_scripted("player", floating()).unwrap();
    let mut heard = Vec::new();
    for _ in 0..5 {
        h.step();
        let mut out = vec![0.0f32; 800 * 2];
        output.render(&mut out);
        heard.push((out[0], out[1], out[1598], out[1599]));
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    // Left stays silent; the right holds 0.25 until the stop, then fades to nothing.
    assert_eq!(heard[0], (0.0, 0.25, 0.0, 0.25));
    assert_eq!(heard[1], (0.0, 0.25, 0.0, 0.25));
    assert!(heard[2].1 < 0.25 && heard[2].3 == 0.0, "{:?}", heard[2]);
    assert_eq!((heard[4], output.mixer().active()), ((0.0, 0.0, 0.0, 0.0), 0));

    // A bus volume from a script, and the errors for names that do not exist.
    h.engine.scripts.load_source("mixer", "return { spawn = function(self) audio.volume('effects', 0.5); audio.volume('master', 0.5); audio.play('tone') end }").unwrap();
    h.engine.ctx().spawn_scripted("mixer", floating()).unwrap();
    let mut out = vec![0.0f32; 16];
    output.render(&mut out);
    assert_eq!(out[0], 0.5 * 0.5 * 0.5);
    h.engine.scripts.load_source("typo", "return { spawn = function(self) audio.play('tune') end }").unwrap();
    h.engine.ctx().spawn_scripted("typo", floating()).unwrap();
    h.engine.scripts.load_source("bus", "return { spawn = function(self) audio.volume('drums', 1) end }").unwrap();
    h.engine.ctx().spawn_scripted("bus", floating()).unwrap();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 2 && errors[0].contains("there is no sound named 'tune'") && errors[1].contains("no sound bus named 'drums'"), "{errors:?}");
}

#[cfg(feature = "audio")]
#[test]
fn a_script_gives_a_sound_a_reverb_send_of_its_own() {
    let click = || Sound::from_samples(48_000, 1, std::iter::once(0.5).chain(std::iter::repeat_n(0.0, 47)).collect()).unwrap();
    let mut h = game();
    let mut output = h.engine.audio.connect_offline(48_000);
    h.engine.audio.add("click", click());
    h.engine.audio.set_reverb(0.5, 1.0);
    let src = "return { spawn = function(self) audio.play('click', { bus = 'music', reverb = 1 }) end }";
    h.engine.scripts.load_source("sender", src).unwrap();
    h.engine.ctx().spawn_scripted("sender", floating()).unwrap();
    h.step();
    assert!(h.engine.scripts.take_errors().is_empty());
    let mut heard = vec![0.0f32; 9600];
    output.render(&mut heard);

    let mut want = voidlith::audio::Mixer::new(48_000);
    want.apply(voidlith::audio::Command::Reverb { amount: 0.5, seconds: 1.0 });
    want.play(Play::new(&click()).bus(voidlith::audio::Bus::Music).reverb(1.0));
    let mut expected = vec![0.0f32; 9600];
    want.render(&mut expected);
    assert_eq!(heard, expected);
    assert!(heard[2400..].iter().any(|&s| s != 0.0), "a send of 1 on the music bus leaves a tail");
}

/// Music from a script: `audio.music` puts a new piece in place of the
/// old one with a cross-fade, loop points are in frames, and a sound can fade in and out.
#[test]
fn a_script_plays_music_with_a_loop_point_and_fades_from_one_piece_to_the_next() {
    let mut h = game();
    let mut output = h.engine.audio.connect_offline(48_000);
    // Two frames of introduction at 0.4, then 0.2 for ever.
    h.engine.audio.add("first", Sound::from_samples(48_000, 1, vec![0.4, 0.4, 0.2, 0.2]).unwrap());
    h.engine.audio.add("second", Sound::from_samples(48_000, 1, vec![0.1; 64]).unwrap());
    let src = "return { update = function(self)
        local tick = time.tick()
        if tick == 0 then
            audio.music('first', { loop_start = 2 })
        elseif tick == 1 then
            audio.music('second', { fade = 0.01, volume = 0.5 })
        elseif tick == 3 then
            audio.stop_music(0.01)
        elseif tick == 4 then
            self.vars.voice = audio.play('second', { fade = 0.01, loop_end = 8 })
        elseif tick == 5 then
            audio.stop(self.vars.voice, 0.01)
        end
    end }";
    h.engine.scripts.load_source("band", src).unwrap();
    h.engine.ctx().spawn_scripted("band", floating()).unwrap();
    // Of each tick's 800 frames: the first, the 240th, where a fade of a hundredth of a
    // second is half done, and the last.
    let mut heard = Vec::new();
    for _ in 0..6 {
        h.step();
        let mut out = vec![0.0f32; 800 * 2];
        output.render(&mut out);
        heard.push([out[0], out[480], out[1598]]);
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    let want = [
        [0.4, 0.2, 0.2],     // the introduction once, then the loop
        [0.2, 0.125, 0.05],  // the first piece going, the second coming, at half volume
        [0.05, 0.05, 0.05],  // the second piece alone
        [0.05, 0.025, 0.0],  // the music fading out
        [0.0, 0.05, 0.1],    // a sound fading in
        [0.1, 0.05, 0.0],    // and out again
    ];
    for (tick, (got, want)) in heard.iter().zip(want).enumerate() {
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-5), "tick {tick}: {got:?} against {want:?}");
    }
    assert_eq!(output.mixer().active(), 0);
}

/// Sounds with a place, from a script: `at` puts a sound in the world,
/// `audio.listener` says where it is heard from, and `audio.move` moves it.
#[test]
fn a_script_plays_a_sound_at_a_place_and_moves_it() {
    let mut h = game();
    let mut output = h.engine.audio.connect_offline(48_000);
    h.engine.audio.add("tone", Sound::from_samples(48_000, 1, vec![0.5; 64]).unwrap());
    let src = "return { update = function(self)
        local tick = time.tick()
        if tick == 0 then
            audio.listener(vec2(10, 0))
            self.vars.voice = audio.play('tone', { at = vec2(130, 0), loop = true })
        elseif tick == 1 then
            audio.move(self.vars.voice, vec2(-230, 0))
        elseif tick == 2 then
            audio.stop(self.vars.voice)
        end
    end }";
    h.engine.scripts.load_source("caller", src).unwrap();
    h.engine.ctx().spawn_scripted("caller", floating()).unwrap();
    let mut heard = Vec::new();
    for _ in 0..4 {
        h.step();
        let mut out = vec![0.0f32; 800 * 2];
        output.render(&mut out);
        heard.push((out[1598], out[1599]));
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    assert_eq!(h.engine.audio.listener(), Some(Vec2::new(10.0, 0.0)));
    // 120 pixels to the right: distance leaves (420 - 120) / 372 of it, and the left side has half of that.
    let near = 0.5 * 300.0 / 372.0;
    assert!((heard[0].0 - near * 0.5).abs() < 1e-5 && (heard[0].1 - near).abs() < 1e-5, "{:?}", heard[0]);
    // 240 pixels to the left: further, and wholly on the left.
    let far = 0.5 * 180.0 / 372.0;
    assert!((heard[1].0 - far).abs() < 1e-5 && heard[1].1.abs() < 1e-5, "{:?}", heard[1]);
    assert_eq!((heard[3], output.mixer().active()), ((0.0, 0.0), 0));
}

/// The reverb from a script: `audio.reverb(amount, seconds)`.
#[test]
fn a_script_sets_the_reverb() {
    let mut h = game();
    let mut output = h.engine.audio.connect_offline(48_000);
    h.engine.audio.add("click", Sound::from_samples(48_000, 1, vec![0.8, 0.0, 0.0, 0.0]).unwrap());
    let src = "return { update = function(self)
        local tick = time.tick()
        if tick == 0 then
            audio.play('click')
        elseif tick == 30 then
            audio.reverb(0.5, 1)
            audio.play('click')
        elseif tick == 120 then
            audio.reverb(0)
        end
    end }";
    h.engine.scripts.load_source("room", src).unwrap();
    h.engine.ctx().spawn_scripted("room", floating()).unwrap();
    // How loud each tick is.
    let mut loud = Vec::new();
    for _ in 0..150 {
        h.step();
        let mut out = vec![0.0f32; 800 * 2];
        output.render(&mut out);
        loud.push(out.iter().fold(0.0f32, |most, s| s.abs().max(most)));
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    // Dry, the click is over within its tick. In the reverb it rings for half a second and more.
    assert!(loud[0] == 0.8 && loud[1..30].iter().all(|&l| l == 0.0), "{:?}", &loud[..4]);
    assert!(loud[30] == 0.8 && loud[32..60].iter().all(|&l| l > 1e-4), "{:?}", &loud[30..40]);
    assert_eq!(loud[149], 0.0, "the reverb is off again");
}

#[test]
fn a_runaway_velocity_is_capped_and_cannot_hang_a_tick() {
    let mut h = game();
    h.engine.scripts.load_source("fast", "return { update = function(self) self.vel = vec2(1e5, -1e5) end }").unwrap();
    h.engine.scripts.load_source("broken", "return { update = function(self) self.vel = vec2(math.huge, 0 / 0) end }").unwrap();
    let still = Actor { gravity: 0.0, ..Actor::at(Vec2::new(32.0, 30.0)) };
    let fast = h.engine.ctx().spawn_scripted("fast", still).unwrap();
    h.step();
    let moved = h.engine.actors.get(fast).unwrap().pos - Vec2::new(32.0, 30.0);
    assert!(moved.x.abs() <= 16.0 && moved.y.abs() <= 16.0, "at most 16 pixels a tick on each axis: {moved}");
    let broken = h.engine.ctx().spawn_scripted("broken", still).unwrap();
    h.step();
    let a = h.engine.actors.get(broken).unwrap();
    assert_eq!((a.pos, a.vel), (Vec2::new(32.0, 30.0), Vec2::ZERO), "a velocity that is not a number moves nothing");
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn asking_about_a_tag_does_not_use_up_a_tag_name() {
    let mut h = game();
    let asker = "return { spawn = function(self)
        for i = 1, 40 do
            local name = 'unknown' .. i
            assert(not self:has_tag(name) and world.nearest(self.pos, name) == nil and #world.find(name) == 0)
        end
    end }";
    h.engine.scripts.load_source("asker", asker).unwrap();
    h.engine.ctx().spawn_scripted("asker", floating()).unwrap();
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    // Questions registered nothing, so game code still has every tag.
    for i in 0..32 {
        h.engine.actors.tag(&format!("game{i}"));
    }
    // One tag too many is an error in the script that asked for it, not a crash.
    let tagger = "return { spawn = function(self) self:tag('one_too_many') end }";
    h.engine.scripts.load_source("tagger", tagger).unwrap();
    h.engine.ctx().spawn_scripted("tagger", floating()).unwrap();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("tagger.spawn") && errors[0].contains("32"), "{errors:?}");
}

#[test]
fn a_new_step_budget_still_holds_after_a_script_error() {
    let mut h = game();
    let steps = h.engine.scripts.budget + 1_000;
    h.engine.scripts.budget = 2 * steps;
    h.engine.scripts.load_source("faulty", "return { update = function(self) error('boom') end }").unwrap();
    let slow = format!("return {{ update = function(self) for i = 1, {steps} do end end }}");
    h.engine.scripts.load_source("slow", &slow).unwrap();
    h.engine.ctx().spawn_scripted("faulty", floating()).unwrap();
    h.engine.ctx().spawn_scripted("slow", floating()).unwrap();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("faulty.update"), "only the faulty script fails, within twice the default budget: {errors:?}");
}

#[test]
fn a_script_cannot_catch_its_way_past_the_budget() {
    for caught in [
        "pcall(function() while true do end end)",
        "local co = coroutine.create(function() while true do coroutine.yield() end end) for i = 1, 3000000 do coroutine.resume(co) end",
        "pcall(loadstring('while true do end', '@prelude'))",
    ] {
        let mut h = game();
        h.engine.scripts.budget = 100_000;
        h.engine.scripts.load_source("catcher", &format!("return {{ update = function(self) {caught} for i = 1, 1000 do self.health = i end end }}")).unwrap();
        h.engine.scripts.load_source("mover", MOVER).unwrap();
        let catcher = h.engine.ctx().spawn_scripted("catcher", floating()).unwrap();
        let mover = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
        h.step();
        let errors = h.engine.scripts.take_errors();
        assert!(errors.len() == 1 && errors[0].starts_with("catcher.update") && errors[0].contains("ran too long"), "{caught}: {errors:?}");
        assert!(h.engine.actors.get(catcher).unwrap().health <= 1.0, "{caught}: stopped at its next step after the catch");
        assert_eq!(x_of(&h, mover), 1.0, "{caught}: the actor after it runs in the same tick");
    }
}

#[test]
fn a_hook_that_fails_inside_another_hook_does_not_refill_its_budget() {
    for spawn in ["world.spawn", "coroutine.wrap(world.spawn)"] {
        let mut h = game();
        h.engine.scripts.budget = 100_000;
        h.engine.scripts.load_source("bad", "return { spawn = function(self) self:despawn() error('bad spawn') end }").unwrap();
        let spawner = format!(
            "return {{ update = function(self)
                for lap = 1, 1000 do
                    for i = 1, 40000 do end
                    {spawn}('bad', vec2(0, 0))
                    self.health = lap
                end
            end }}"
        );
        h.engine.scripts.load_source("spawner", &spawner).unwrap();
        let id = h.engine.ctx().spawn_scripted("spawner", floating()).unwrap();
        h.step();
        let errors = h.engine.scripts.take_errors();
        assert!(errors.iter().any(|e| e.starts_with("spawner.update") && e.contains("ran too long")), "{spawn}: {errors:?}");
        assert_eq!(h.engine.actors.get(id).unwrap().health, 2.0, "{spawn}: two laps of 40,000 steps fit in 100,000, whatever the hooks it starts do");
    }

    let mut h = game();
    h.engine.scripts.budget = 100_000;
    h.engine.scripts.load_source("victim", "return { boom = function(self) error('boom') end }").unwrap();
    let sender = "return { update = function(self)
        for i = 1, 60000 do end
        world.find('victim')[1]:send('boom')
        for i = 1, 60000 do end
        self.health = 1
    end }";
    h.engine.scripts.load_source("sender", sender).unwrap();
    let victim = h.engine.ctx().spawn_scripted("victim", floating()).unwrap();
    h.engine.actors.get_mut(victim).unwrap().tags = h.engine.actors.tag("victim");
    let id = h.engine.ctx().spawn_scripted("sender", floating()).unwrap();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 2 && errors[0].starts_with("victim.boom") && errors[1].starts_with("sender.update") && errors[1].contains("ran too long"), "{errors:?}");
    assert_eq!(h.engine.actors.get(id).unwrap().health, 0.0, "120,000 steps do not fit in 100,000 because a hook it sent failed");
}

#[test]
fn a_loop_in_the_prelude_is_stopped_too() {
    let mut h = game();
    h.engine.scripts.budget = 100_000;
    let follower = "return { update = function(self)
        local path = setmetatable({ self.pos }, { __index = { next = 1 }, __newindex = {} })
        self:follow(path, 1)
        self.health = 1
    end }";
    h.engine.scripts.load_source("follower", follower).unwrap();
    h.engine.scripts.load_source("mover", MOVER).unwrap();
    let follower = h.engine.ctx().spawn_scripted("follower", floating()).unwrap();
    let mover = h.engine.ctx().spawn_scripted("mover", floating()).unwrap();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].starts_with("follower.update") && errors[0].contains("ran too long"), "a path whose next never moves: {errors:?}");
    assert_eq!(h.engine.actors.get(follower).unwrap().health, 0.0, "follow never returned");
    assert_eq!(x_of(&h, mover), 1.0, "the actor after it runs in the same tick");
}

#[test]
fn engine_functions_and_memory_take_steps_for_the_work_they_do() {
    type Setup = fn(&mut HeadlessGame<Empty>);
    const ROCK: ([u8; 4], Material) = ([90, 80, 70, 255], Material::Rock);
    let rock: Setup = |h| h.engine.world.create_terrain(256, 256, Vec2::ZERO, 10).generate_materials(|_, _| Some(ROCK));
    let crowd: Setup = |h| {
        for _ in 0..199 {
            h.engine.actors.spawn(floating());
        }
    };
    let lamps: Setup = |h| {
        for _ in 0..255 {
            h.engine.lights.place(Light::point(Vec2::ZERO, 8.0)).unwrap();
        }
    };
    let walled: Setup = |h| {
        h.engine.world.create_terrain(256, 256, Vec2::ZERO, 10).generate_materials(|x, y| (x < 4 || y < 4 || x >= 252 || y >= 252 || (200..208).contains(&x)).then_some(ROCK));
        h.engine.world.enable_walk_map(&[WalkKind { width: 8.0, height: 8.0, liquid_cost: 2.0 }]);
    };
    let far_lamp: Setup = |h| {
        h.engine.lights.place(Light::point(Vec2::ZERO, 20_000.0)).unwrap();
    };
    let tall: Setup = |h| {
        h.engine.world.create_terrain(64, 2048, Vec2::ZERO, 10).generate_materials(|_, y| (y == 2047).then_some(ROCK));
    };
    let pond: Setup = |h| {
        h.engine.world.create_terrain(512, 512, Vec2::ZERO, 10).generate_materials(|x, y| (x >= 500 && y >= 500).then_some(([40, 60, 200, 255], Material::Water)));
    };
    struct Stuck {
        before: &'static str,
        lap: &'static str,
        setup: Setup,
        work_steps: u64,
    }
    let none: Setup = |_| {};
    let loops = [
        Stuck { before: "", lap: "world.solid(self.pos)", setup: none, work_steps: 0 },
        Stuck { before: "", lap: "world.carve(vec2(128, 128), 64)", setup: rock, work_steps: 128 * 128 / 8 },
        Stuck { before: "", lap: "world.ignite(vec2(128, 128), 64)", setup: rock, work_steps: 128 * 128 / 8 },
        Stuck { before: "", lap: "self.half_width = 64 self.height = 128 self.pos = vec2(128, 192) world.contact(self)", setup: rock, work_steps: 128 * 128 / 32 },
        Stuck { before: "", lap: "world.nearest(self.pos, 'nobody')", setup: crowd, work_steps: 200 / 8 },
        Stuck { before: "", lap: "world.find('nobody')", setup: crowd, work_steps: 200 / 8 },
        Stuck { before: "", lap: "world.light_at(self.pos)", setup: lamps, work_steps: 255 / 8 },
        Stuck { before: "", lap: "fx.burst(self.pos, { count = 2000 })", setup: none, work_steps: 2000 / 8 },
        Stuck { before: "", lap: "local t = table.create(1000, 0)", setup: none, work_steps: 1000 * 16 / 128 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.sort(t)", setup: none, work_steps: 6400 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.find(t, 1)", setup: none, work_steps: 6400 / 8 },
        Stuck { before: "local t = table.create(6400, 0) t[3200] = 1", lap: "table.find(t, 1)", setup: none, work_steps: 3200 / 8 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.find(t, 0)", setup: none, work_steps: 0 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.move(t, 1, 6400, 1)", setup: none, work_steps: 6400 / 64 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.move(t, 1, 1, 1)", setup: none, work_steps: 0 },
        Stuck { before: "local t = {}", lap: "table.move(t, 1, 6400, 2)", setup: none, work_steps: 6400 / 2 },
        Stuck { before: "local t, u = table.create(6400, 0), {}", lap: "table.move(t, 1, 6400, 1, u)", setup: none, work_steps: 6400 / 64 },
        Stuck { before: "local t = table.create(6401, 0)", lap: "table.remove(t, 1) table.insert(t, 1, 0)", setup: none, work_steps: 2 * 6400 / 64 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.insert(t, 0) table.remove(t)", setup: none, work_steps: 0 },
        Stuck { before: "", lap: "world.light_at(vec2(16000, 0))", setup: far_lamp, work_steps: 16000 / 2 / 8 },
        Stuck { before: "", lap: "weather.exposed(vec2(32, 2040))", setup: tall, work_steps: 2047 / 8 },
        Stuck { before: "", lap: "fx.impact(vec2(128, 128), { radius = 64, strength = 2 })", setup: pond, work_steps: 49 * 49 / 8 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.clear(t)", setup: none, work_steps: 6400 / 64 },
        Stuck { before: "local t = table.create(6400, 0)", lap: "table.maxn(t)", setup: none, work_steps: 6400 / 64 },
        Stuck { before: "local t = table.create(1600, 0)", lap: "local n = select('#', table.unpack(t))", setup: none, work_steps: 1600 / 16 },
        Stuck { before: "local t = table.create(1600, 0)", lap: "local n = select('#', unpack(t))", setup: none, work_steps: 1600 / 16 },
        Stuck { before: "local s = string.rep('a', 1600)", lap: "local n = select('#', s:byte(1, 1600))", setup: none, work_steps: 1600 / 16 },
        Stuck { before: "local s = string.rep('a', 102400)", lap: "local i = s:find('b', 1, true)", setup: none, work_steps: 102400 / 1024 },
        Stuck { before: "local s = string.rep('a', 102400)", lap: "local i = s:find('b')", setup: none, work_steps: 102400 / 1024 },
        Stuck { before: "local s = string.rep('a', 6400)", lap: "local n = utf8.len(s)", setup: none, work_steps: 6400 / 64 },
        Stuck { before: "local s = string.rep('a', 6400)", lap: "local i = utf8.offset(s, 1600)", setup: none, work_steps: 6400 / 64 },
        Stuck { before: "local b = buffer.create(102400)", lap: "buffer.fill(b, 0, 1)", setup: none, work_steps: 102400 / 1024 },
        Stuck { before: "local b, c = buffer.create(102400), buffer.create(102400)", lap: "buffer.copy(c, 0, b)", setup: none, work_steps: 102400 / 1024 },
        Stuck { before: "local b, s = buffer.create(102400), string.rep('a', 102400)", lap: "buffer.writestring(b, 0, s)", setup: none, work_steps: 102400 / 1024 },
    ];
    // The steps a lap takes lie between the two numbers: the stop lands part way through a lap.
    let steps_a_lap = |setup: Setup, before: &str, body: &str| {
        let mut h = game();
        setup(&mut h);
        let src = format!("return {{ update = function(self) local laps = 0 {before} while true do laps += 1 self.health = laps {body} end end }}");
        h.engine.scripts.load_source("stuck", &src).unwrap();
        let id = h.engine.ctx().spawn_scripted("stuck", floating()).unwrap();
        h.step();
        let errors = h.engine.scripts.take_errors();
        assert!(errors.len() == 1 && errors[0].contains("ran too long"), "{body}: {errors:?}");
        let (budget, laps) = (h.engine.scripts.budget as f32, h.engine.actors.get(id).unwrap().health);
        (budget / laps, budget / (laps - 1.0), h)
    };
    for Stuck { before, lap, setup, work_steps } in loops {
        let (least, most, _) = steps_a_lap(setup, before, lap);
        assert!(most >= work_steps as f32 && least <= work_steps as f32 + 24.0, "{lap}: {least} to {most} steps a lap, {work_steps} of them for the work");
    }
    let (least, most, h) = steps_a_lap(walled, "", "world.path(0, vec2(20, 20), vec2(240, 240))");
    let paths = h.engine.world.paths().unwrap();
    let cells = paths.cells() as f32 / paths.counts().0 as f32;
    assert!(cells > 1000.0 && most >= cells && least <= cells + 24.0, "a search with no way looks at {cells} cells and takes {least} to {most} steps");
}

#[test]
fn a_spawn_hook_that_changes_another_actor_keeps_that_actors_movement() {
    let mut h = game();
    let tag = h.engine.actors.tag("target");
    let target = h.engine.actors.spawn(Actor { vel: Vec2::new(1.0, 0.0), tags: tag, ..floating() }).unwrap();
    h.step();
    h.step();
    assert_eq!(h.engine.actors.get(target).unwrap().pos, Vec2::new(2.0, 0.0));
    h.engine.actors.get_mut(target).unwrap().pos.y = 20.0;
    h.engine.scripts.load_source("poker", "return { spawn = function(self) world.find('target')[1].flash = 0.5 end }").unwrap();
    h.engine.ctx().spawn_scripted("poker", floating()).unwrap();
    h.step();
    let a = *h.engine.actors.get(target).unwrap();
    assert_eq!(a.pos, Vec2::new(3.0, 20.0), "kept its movement and the change game code made");
    assert!((a.flash - 0.42).abs() < 0.001, "0.5 set by the hook, less one tick of fading: {}", a.flash);
    assert!(h.engine.scripts.take_errors().is_empty());
}
