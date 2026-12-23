//! Echoes (SPEC.md sections 15.4 and 16.1): actors driven by recorded
//! input instead of the live keys. `Input::keep_history` and `track` copy the input of a
//! stretch of ticks played, `Actors::set_input` gives it to an actor, and while that actor's
//! behaviour runs, Lua's `input` reads the track at the actor's own tick; Rust code reads
//! the same frame with `Actors::input` and `Input::with_frame`.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::input::InputFrame;
use voidlith::sim::actors::MAX_ECHOES;
use voidlith::sim::bubbles::BubbleShape;

/// Walks with the action `move` and jumps with `jump`, whoever's input that is.
const WALKER: &str = "return {
    update = function(self)
        local vy = self.vel.y
        if input.pressed('jump') and self.on_ground then
            vy = -3
        end
        self.vel = vec2(input.axis('move'), vy)
    end,
}";

const START: Vec2 = Vec2::new(120.0, 39.0);

/// A hero on a long floor, driven by its Lua behaviour. R in a tick turns the world back to
/// the start of play and, in the first tick after, spawns an echo of everything the hero did
/// before: the ticks played from 0 up to the one R was pressed in.
#[derive(Clone)]
struct Walkers {
    hero: ActorId,
    echo: Option<ActorId>,
    /// The ticks played to echo, carried across the rewind by `rewound`.
    to_echo: Option<(u64, u64)>,
}

impl Walkers {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(400, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.keep_history(600);
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("walker", WALKER).unwrap();
        let hero = ctx.spawn_scripted("walker", Actor::at(START)).unwrap();
        Walkers { hero, echo: None, to_echo: None }
    }
}

impl Game for Walkers {

    fn update(&mut self, ctx: &mut Ctx) {
        if let Some((from, to)) = self.to_echo.take() {
            let echo = ctx.spawn_scripted("walker", Actor::at(START)).unwrap();
            assert!(ctx.sim.actors.set_input(echo, ctx.input.track(from, to)));
            self.echo = Some(echo);
        }
        if ctx.input.key_pressed(Key::R) {
            self.to_echo = Some((0, ctx.time.played()));
            let ticks = ctx.time.tick + 1;
            ctx.time.rewind(ticks);
        }
    }

    fn draw(&self, _: &mut Frame) {}

    fn rewound(&mut self, before: &Self) {
        self.to_echo = before.to_echo;
    }
}

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    cfg
}

fn walkers() -> HeadlessGame<Walkers> {
    let mut h = HeadlessGame::new(&config(), 1, Walkers::init).unwrap();
    h.engine.keep_rewind(600);
    h
}

/// One frame with `keys` held, then let go of.
fn step_with(h: &mut HeadlessGame<Walkers>, keys: &[Key]) {
    for &k in keys {
        h.engine.input.set_key(k, true);
    }
    h.step();
    for &k in keys {
        h.engine.input.set_key(k, false);
    }
}

/// Three seconds to the right with two jumps; R; three seconds with the live hero walking
/// left for one of them. Returns the hero's path in the first three seconds, the echo's in
/// the last three, and the state hash after every frame.
fn play(h: &mut HeadlessGame<Walkers>) -> (Vec<Vec2>, Vec<Vec2>, Vec<u64>) {
    let (mut first, mut echoed, mut hashes) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..180 {
        let jump = i == 30 || i == 100;
        step_with(h, if jump { &[Key::D, Key::Space] } else { &[Key::D] });
        first.push(h.engine.actors.get(h.engine.game.hero).unwrap().pos);
        hashes.push(h.engine.state_hash());
    }
    step_with(h, &[Key::R]);
    hashes.push(h.engine.state_hash());
    for i in 0..180 {
        step_with(h, if i < 60 { &[Key::A] } else { &[] });
        echoed.push(h.engine.actors.get(h.engine.game.echo.unwrap()).unwrap().pos);
        hashes.push(h.engine.state_hash());
    }
    (first, echoed, hashes)
}

#[test]
fn an_echo_walks_where_the_hero_walked_while_the_hero_goes_its_own_way() {
    let mut h = walkers();
    let (first, echoed, _) = play(&mut h);
    assert!(h.engine.scripts.take_errors().is_empty());
    let hero = h.engine.actors.get(h.engine.game.hero).unwrap().pos;
    // The first time, the hero went right 180 pixels and jumped twice.
    assert_eq!(first[179].x, START.x + 180.0);
    assert!(first[45].y < START.y - 10.0, "it jumped: {:?}", first[45]);
    // The echo, spawned where the hero began, went the same way tick by tick, jumps and all.
    assert_eq!(echoed, first);
    // The live hero walked left for one second from the start, and stood.
    assert_eq!(hero.x, START.x - 60.0);
    // Its track came from ticks played 0 to 180, and the echo has played all of it.
    let echo = h.engine.game.echo.unwrap();
    let (track, at) = h.engine.actors.track(echo).unwrap();
    assert_eq!((track.len(), at), (180, 180));
    // Past its end the track is empty: nothing held.
    assert_eq!(h.engine.actors.input(echo), Some(InputFrame::default()));
    assert_eq!(h.engine.actors.input(h.engine.game.hero), None, "the hero reads the live input");
}

#[test]
fn a_session_with_an_echo_replays_from_its_input() {
    let mut h = walkers();
    h.engine.record_input(400);
    let (_, echoed, hashes) = play(&mut h);
    let log = h.engine.stop_recording().unwrap();
    assert_eq!(log.len(), 361);

    let mut again = walkers();
    again.engine.play_input(log);
    for (frame, expected) in hashes.iter().enumerate() {
        again.step();
        assert_eq!(again.engine.state_hash(), *expected, "at frame {frame}");
    }
    let echo = again.engine.game.echo.unwrap();
    assert_eq!(again.engine.actors.get(echo).unwrap().pos, echoed[179]);
}

#[test]
fn an_echo_is_in_snapshots() {
    let mut h = walkers();
    for _ in 0..40 {
        step_with(&mut h, &[Key::D]);
    }
    step_with(&mut h, &[Key::R]);
    for _ in 0..20 {
        h.step();
    }
    // Half way through the echo: save, play on, put it back, play on again.
    let saved = h.engine.snapshot();
    let at = h.engine.actors.track(h.engine.game.echo.unwrap()).unwrap().1;
    let mut seen = Vec::new();
    for _ in 0..30 {
        h.step();
        seen.push(h.engine.state_hash());
    }
    h.engine.restore(&saved).unwrap();
    assert_eq!(h.engine.actors.track(h.engine.game.echo.unwrap()).unwrap().1, at);
    for expected in &seen {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected);
    }
}

/// Drives an actor from whichever input it is handed: the same code for the hero and an echo.
fn drive(a: &mut Actor, input: &Input) {
    a.vel.x = input.value("move");
    if input.pressed("jump") && a.on_ground {
        a.vel.y = -3.0;
    }
}

/// A room with a switch at its left end and a door that fills the room's height at x 150.
/// Anything standing on the switch opens the door for good. Everything is driven in Rust.
#[derive(Clone)]
struct Door {
    hero: ActorId,
    echo: Option<ActorId>,
    to_echo: Option<(u64, u64)>,
    open: bool,
}

const DOOR_START: Vec2 = Vec2::new(64.0, 39.0);
const SWITCH: (f32, f32) = (8.0, 24.0);

impl Door {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(256, 72, Vec2::ZERO, 10).generate(|x, y| (y >= 40 || (150..156).contains(&x)).then_some([120, 90, 60, 255]));
        ctx.world.keep_edits(4096);
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.keep_history(300);
        let hero = ctx.actors.spawn(Actor::at(DOOR_START)).unwrap();
        Door { hero, echo: None, to_echo: None, open: false }
    }
}

impl Game for Door {

    fn update(&mut self, ctx: &mut Ctx) {
        if let Some((from, to)) = self.to_echo.take() {
            let echo = ctx.sim.actors.spawn(Actor::at(DOOR_START)).unwrap();
            ctx.sim.actors.set_input(echo, ctx.input.track(from, to));
            self.echo = Some(echo);
        }
        if let Some(a) = ctx.sim.actors.get_mut(self.hero) {
            drive(a, ctx.input);
        }
        if let Some(echo) = self.echo
            && let Some(frame) = ctx.sim.actors.input(echo)
        {
            let actors = &mut ctx.sim.actors;
            ctx.input.with_frame(&frame, |input| drive(actors.get_mut(echo).unwrap(), input));
        }
        if !self.open && ctx.actors.iter().any(|(_, a)| a.on_ground && (SWITCH.0..SWITCH.1).contains(&a.pos.x)) {
            ctx.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(153.0, 31.0), 9.0, |_| {});
            self.open = true;
        }
        if ctx.input.key_pressed(Key::R) {
            let next_tick = ctx.time.tick + 1;
            self.to_echo = Some((0, ctx.time.played()));
            ctx.time.rewind(next_tick);
        }
    }

    fn draw(&self, _: &mut Frame) {}

    fn rewound(&mut self, before: &Self) {
        self.to_echo = before.to_echo;
    }
}

fn hold(h: &mut HeadlessGame<Door>, keys: &[Key], frames: u32) {
    for _ in 0..frames {
        for &k in keys {
            h.engine.input.set_key(k, true);
        }
        h.step();
        for &k in keys {
            h.engine.input.set_key(k, false);
        }
    }
}

#[test]
fn an_echo_on_a_switch_opens_the_door_the_hero_then_walks_through() {
    // Alone, the hero walking right is stopped by the door.
    let mut h = HeadlessGame::new(&config(), 1, Door::init).unwrap();
    h.engine.keep_rewind(300);
    hold(&mut h, &[Key::D], 120);
    let hero = *h.engine.actors.get(h.engine.game.hero).unwrap();
    assert!(hero.pos.x < 150.0 && hero.hit_wall && !h.engine.game.open, "{:?}", hero.pos);

    // So: walk left onto the switch, which opens the door; turn time back to the start,
    // which closes it again; and let the echo do the walk to the switch.
    let mut h = HeadlessGame::new(&config(), 1, Door::init).unwrap();
    h.engine.keep_rewind(300);
    hold(&mut h, &[Key::A], 48);
    assert!(h.engine.game.open, "the hero opened the door itself");
    hold(&mut h, &[Key::R], 1);
    assert!(!h.engine.game.open && h.engine.world.terrain.as_ref().unwrap().solid_at(153, 30), "the rewind closed it");
    // Now right, never near the switch: the echo opens the door on its way and the hero
    // walks through.
    hold(&mut h, &[Key::D], 120);
    let echo = h.engine.actors.get(h.engine.game.echo.unwrap()).unwrap().pos;
    let hero = h.engine.actors.get(h.engine.game.hero).unwrap().pos;
    assert!(h.engine.game.open);
    assert_eq!(echo.x, DOOR_START.x - 48.0, "the echo stands on the switch");
    assert_eq!(hero.x, DOOR_START.x + 120.0, "the hero is through the door");
}

/// Copies the move axis into its x each tick; at tick played 40 it gives itself the input of
/// ticks played 10 to 20, looped.
const MIMIC: &str = "return {
    update = function(self)
        self.pos = vec2(self.pos.x + input.axis('move'), self.vars.was_echo and 1 or 0)
        self.vars.was_echo = self.echo
        if time.played() == 40 then
            local from, to = time.history_range()
            assert(from == 0 and to == 41, `kept {from} to {to}`)
            assert(world.set_input(self, 10, 20, true))
        end
    end,
}";

#[derive(Clone)]
struct Plain;

impl Plain {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.keep_history(100);
        Plain
    }
}

impl Game for Plain {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_script_can_make_an_echo_of_its_own_input_that_loops() {
    let mut h = HeadlessGame::new(&config(), 1, Plain::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.scripts.load_source("mimic", MIMIC).unwrap();
    let id = h.engine.ctx().spawn_scripted("mimic", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
    // D held in ticks 10 to 14, nothing in 15 to 19, A held from 20 on.
    let mut xs = Vec::new();
    for t in 0..80u32 {
        let key = match t {
            10..15 => Some(Key::D),
            20.. => Some(Key::A),
            _ => None,
        };
        if let Some(k) = key {
            h.engine.input.set_key(k, true);
        }
        h.step();
        if let Some(k) = key {
            h.engine.input.set_key(k, false);
        }
        xs.push(h.engine.actors.get(id).unwrap().pos);
    }
    assert!(h.engine.scripts.take_errors().is_empty(), "{:?}", h.engine.scripts.take_errors());
    // Live up to tick 40: five right, twenty-one left.
    assert_eq!(xs[40].x, 5.0 - 21.0);
    // From tick 41 the track, which loops every 10 ticks: five right, five still, while A is
    // still held live. Its first frame is read in tick 41, not lost in the tick it was given.
    assert_eq!((xs[45].x, xs[50].x, xs[60].x, xs[79].x), (-11.0, -11.0, -6.0, 4.0));
    // `self.echo` is true in the hooks of an actor driven by a track.
    assert_eq!((xs[41].y, xs[42].y), (0.0, 1.0));
}

#[test]
fn tracks_and_the_echo_table_have_limits() {
    let mut h = HeadlessGame::new(&config(), 1, Plain::init).unwrap();
    h.engine.input.keep_history(8);
    for t in 0..20 {
        h.engine.input.set_key(Key::D, t % 2 == 0);
        h.step();
    }
    // Only the last 8 ticks played are kept; a track asked for further back is shorter.
    assert_eq!(h.engine.input.history_range(), 12..20);
    let track = h.engine.input.track(0, 16);
    assert_eq!(track.len(), 4);
    assert!(track.frames()[0].key_down(Key::D) && !track.frames()[1].key_down(Key::D));
    // Without a history there is nothing to copy.
    h.engine.input.keep_history(0);
    assert!(h.engine.input.track(0, 20).is_empty());

    // A looped track wraps; one that is not goes empty.
    let looped = track.clone().looped(true);
    assert_eq!((looped.frame(5), looped.frame(4)), (track.frame(1), track.frame(0)));
    assert_eq!(track.frame(4), InputFrame::default());

    // Up to MAX_ECHOES actors at once; a gone actor takes none; a cleared one reads live.
    let ids: Vec<_> = (0..MAX_ECHOES + 1).map(|_| h.engine.actors.spawn(Actor::default()).unwrap()).collect();
    for &id in &ids[..MAX_ECHOES] {
        assert!(h.engine.actors.set_input(id, track.clone()));
    }
    assert!(!h.engine.actors.set_input(ids[MAX_ECHOES], track.clone()), "the table is full");
    assert!(h.engine.actors.clear_input(ids[0]));
    assert_eq!(h.engine.actors.input(ids[0]), None);
    h.engine.actors.despawn(ids[1]);
    assert!(!h.engine.actors.set_input(ids[1], track.clone()));
    assert_eq!(h.engine.actors.echoes().count(), MAX_ECHOES - 2);
    assert!(h.engine.actors.set_input(ids[MAX_ECHOES], track));
}

/// The cost of echoes, for SPEC 19.5: 32 scripted walkers driven live, then the same 32
/// driven by looped tracks, with and without the history. Run it in a release build:
/// `cargo test --release --test echoes -- --ignored --nocapture`.
#[test]
#[ignore]
fn what_echoes_cost() {
    #[derive(Clone)]
    struct Crowd(Vec<ActorId>);
    impl Crowd {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.create_terrain(400, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
            ctx.input.bind_axis("move", Key::A, Key::D);
            ctx.input.bind("jump", [Key::Space]);
            ctx.hot_reload.enabled = false;
            ctx.scripts.load_source("walker", WALKER).unwrap();
            Crowd((0..32).map(|i| ctx.spawn_scripted("walker", Actor::at(Vec2::new(40.0 + i as f32 * 10.0, 39.0))).unwrap()).collect())
        }
    }

    impl Game for Crowd {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let run = |history: bool, echoes: bool| {
        let mut h = HeadlessGame::new(&config(), 1, Crowd::init).unwrap();
        if history {
            h.engine.input.keep_history(600);
        }
        for t in 0..120 {
            h.engine.input.set_key(if t % 40 < 20 { Key::A } else { Key::D }, true);
            h.engine.tick();
            h.engine.input.set_key(Key::A, false);
            h.engine.input.set_key(Key::D, false);
        }
        if echoes {
            let track = h.engine.input.track(0, 120).looped(true);
            assert_eq!(track.len(), 120);
            for &id in &h.engine.game.0.clone() {
                h.engine.actors.set_input(id, track.clone());
            }
        }
        let mut best = f64::MAX;
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            for _ in 0..600 {
                h.engine.tick();
            }
            best = best.min(t0.elapsed().as_secs_f64() * 1e6 / 600.0);
        }
        best
    };
    let live = run(false, false);
    let kept = run(true, false);
    let echoed = run(true, true);
    println!("32 scripted walkers, µs a tick: live {live:.2}, live with a history of 600 {kept:.2}, all 32 echoes {echoed:.2}");
}

#[test]
fn echoes_despawning_on_step_zero_in_fast_bubble_restore_live_input_and_skip_step_one() {
    let mut h = HeadlessGame::new(&config(), 1, Plain::init).unwrap();
    h.engine.hot_reload.enabled = false;

    // Record an input track with Key::A held (and Key::D released).
    for _ in 0..4 {
        h.engine.input.set_key(Key::A, true);
        h.step();
        h.engine.input.set_key(Key::A, false);
    }
    let track = h.engine.input.track(0, 4);
    assert_eq!(track.len(), 4);
    assert!(track.frames().iter().all(|f| f.key_down(Key::A) && !f.key_down(Key::D)));

    // Place a 2x fast time bubble (steps == 2) covering all four actors.
    assert!(h.engine.ctx().time.bubble(1, BubbleShape::circle(Vec2::ZERO, 64.0), 2.0));

    let echo_dies_in_update = "local updates = 0
return {
    update = function(self)
        updates += 1
        if updates > 1 then
            error('echo_dies_in_update.update ran on step 1')
        end
        if input.down('a') and not input.down('d') then
            self:despawn()
        else
            error('echo_dies_in_update did not see recorded Key::A')
        end
    end,
    run = function(self)
        error('echo_dies_in_update.run should not execute after update despawn')
    end,
}";
    let echo_dies_in_run = "local updates = 0
return {
    update = function(self)
        updates += 1
        if updates > 1 then
            error('echo_dies_in_run.update ran on step 1')
        end
        if not (input.down('a') and not input.down('d')) then
            error('echo_dies_in_run.update did not see recorded Key::A')
        end
    end,
    run = function(self)
        if input.down('a') and not input.down('d') then
            self:despawn()
        else
            error('echo_dies_in_run.run did not see recorded Key::A')
        end
        wait(1)
        error('echo_dies_in_run.run resumed on step 1')
    end,
}";
    let live_watcher = "return {
    update = function(self)
        if input.down('d') and not input.down('a') then
            self.pos = self.pos + vec2(1, 0)
        elseif input.down('a') then
            self.pos = self.pos + vec2(0, 1)
        end
    end,
}";
    h.engine.scripts.load_source("echo_dies_in_update", echo_dies_in_update).unwrap();
    h.engine.scripts.load_source("echo_dies_in_run", echo_dies_in_run).unwrap();
    h.engine.scripts.load_source("live_watcher", live_watcher).unwrap();

    let plain_actor = || Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) };
    let echo_update = h.engine.ctx().spawn_scripted("echo_dies_in_update", plain_actor()).unwrap();
    let watcher_after_update = h.engine.ctx().spawn_scripted("live_watcher", plain_actor()).unwrap();
    let echo_run = h.engine.ctx().spawn_scripted("echo_dies_in_run", plain_actor()).unwrap();
    let watcher = h.engine.ctx().spawn_scripted("live_watcher", plain_actor()).unwrap();
    assert!(h.engine.actors.set_input(echo_update, track.clone()));
    assert!(h.engine.actors.set_input(echo_run, track));

    // Switch live input to Key::D held and run one tick inside the 2x fast bubble.
    h.engine.input.set_key(Key::D, true);
    h.step();
    h.engine.input.set_key(Key::D, false);

    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "expected no script errors on fast-bubble echo despawn, got: {errors:?}");
    assert!(!h.engine.actors.alive(echo_update), "update-despawning echo should be dead");
    assert!(!h.engine.actors.alive(echo_run), "run-despawning echo should be dead");
    assert!(h.engine.actors.alive(watcher_after_update), "watcher after update-despawner should remain alive");
    assert!(h.engine.actors.alive(watcher), "live watcher after both echoes should remain alive");
    assert_eq!(h.engine.scripts.scripted_actors(), 2, "dead echoes should compact out on the same tick");

    for (label, id) in [("watcher after update-despawner", watcher_after_update), ("watcher after both echoes", watcher)] {
        let w = h.engine.actors.get(id).unwrap();
        assert_eq!(w.time.steps, 2, "{label}: actors inside the 2x bubble must take 2 steps");
        assert_eq!(w.pos, Vec2::new(2.0, 0.0), "{label}: must observe Key::D (not echo Key::A) on both steps");
    }

    // A following tick with Key::D held keeps running cleanly with no leaked echo state.
    h.engine.input.set_key(Key::D, true);
    h.step();
    h.engine.input.set_key(Key::D, false);
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "expected no script errors on following tick, got: {errors:?}");
    assert_eq!(h.engine.actors.get(watcher_after_update).unwrap().pos, Vec2::new(4.0, 0.0));
    assert_eq!(h.engine.actors.get(watcher).unwrap().pos, Vec2::new(4.0, 0.0));
}
