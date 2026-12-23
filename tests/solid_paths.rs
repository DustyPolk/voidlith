use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::save::io::{decode_container, encode_container};
use voidlith::save::{PathModeSave, PathSave, SaveKind, SolidSave, SolidsSave};
use voidlith::sim::Rewind;
use voidlith::sim::bubbles::BubbleShape;
use voidlith::sim::actors::Actors;
use voidlith::world::MapSolid;
use voidlith::world::solids::{MovingSolids, PathMode, PathState, SolidPath};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/solids";
const ONE: i32 = 1 << 16;

thread_local! {
    static LEVEL: RefCell<PathBuf> = RefCell::default();
    static RIDER: RefCell<Option<Vec2>> = const { RefCell::new(None) };
    static PLACED: RefCell<(usize, Vec<MapSolid>)> = RefCell::default();
}

#[derive(Clone)]
struct Crossing {
    rider: Option<ActorId>,
    asks: Vec<(u64, PathBuf)>,
}

impl Game for Crossing {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        for (_, level) in self.asks.iter().filter(|ask| ask.0 == tick) {
            ctx.enter_level(level, "start").unwrap();
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(128.0, 56.0));
    }

    fn level_entered(&mut self, ctx: &mut Ctx) {
        self.rider = RIDER.with_borrow(|at| at.and_then(|feet| ctx.actors.spawn(Actor::at(feet))));
    }
}

fn config() -> Config {
    let mut cfg = Config::new("solid_paths");
    cfg.gfx = GfxConfig { virtual_size: (256, 112), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

type Yard = HeadlessGame<Crossing>;

fn map(name: &str) -> PathBuf {
    Path::new(DIR).join(name)
}

fn game(name: &str, rider: Option<Vec2>) -> Yard {
    LEVEL.set(map(name));
    RIDER.set(rider);
    HeadlessGame::new(&config(), 1, |ctx: &mut Ctx| {
        ctx.enter_level(LEVEL.with_borrow(Clone::clone), "start").unwrap();
        Crossing { rider: None, asks: Vec::new() }
    })
    .unwrap()
}

fn made(h: &Yard) -> Vec<MapSolid> {
    h.engine.world.level().expect("a level").maps.iter().flat_map(|m| m.solids.iter().copied()).collect()
}

fn by_object(h: &Yard, object: u32) -> SolidId {
    made(h).iter().find(|m| m.object == object).unwrap_or_else(|| panic!("object {object} made no solid")).solid
}

fn pos(h: &Yard, id: SolidId) -> IVec2 {
    h.engine.world.solids.get(id).expect("the solid is there").pos
}

fn ferry() -> Vec2 {
    Vec2::new(68.0, 84.0)
}

fn walk(h: &mut Yard, id: SolidId, ticks: usize) -> Vec<IVec2> {
    let mut at = vec![pos(h, id)];
    for _ in 0..ticks {
        h.step();
        at.push(pos(h, id));
    }
    at
}

#[test]
fn a_platform_on_a_path_moves_and_carries_an_actor() {
    let mut h = game("ferry.tmj", Some(ferry()));
    assert_eq!(h.engine.assets.take_errors(), Vec::<String>::new());
    let (ferry_id, rider) = (by_object(&h, 2), h.engine.game.rider.unwrap());
    for _ in 0..3 {
        h.step();
    }
    assert!(h.engine.actors.get(rider).unwrap().on_ground, "the rider has settled on the platform");
    let (mut last_solid, mut last_rider) = (pos(&h, ferry_id), h.engine.actors.get(rider).unwrap().pos);
    let mut moved = 0;
    for tick in 0..400 {
        h.step();
        let (solid, actor) = (pos(&h, ferry_id), h.engine.actors.get(rider).unwrap());
        assert!(actor.on_ground, "the rider left the platform at tick {tick} (platform at {solid}, rider at {})", actor.pos);
        assert_eq!(actor.pos - last_rider, (solid - last_solid).as_vec2(), "tick {tick}: the rider moves by what the platform moves");
        moved += (solid != last_solid) as u32;
        (last_solid, last_rider) = (solid, actor.pos);
    }
    assert!(moved > 300, "the platform moved on {moved} of 400 ticks");
}

#[test]
fn a_platform_carries_an_actor_every_tick_at_every_speed_and_direction() {
    let tick = |world: &mut World, actors: &mut Actors| {
        world.step_solids(actors);
        actors.step(world, &[], 1000.0 / 60.0);
    };
    let legs: [(&str, [IVec2; 2]); 5] = [
        ("east", [IVec2::new(40, 100), IVec2::new(400, 100)]),
        ("west", [IVec2::new(400, 100), IVec2::new(40, 100)]),
        ("up", [IVec2::new(100, 300), IVec2::new(100, 40)]),
        ("down", [IVec2::new(100, 40), IVec2::new(100, 300)]),
        ("diagonal", [IVec2::new(40, 40), IVec2::new(300, 160)]),
    ];
    for speed in [0.5f32, 1.0, 1.3, 2.0, 3.0, 8.0, 15.9] {
        for (way, [from, to]) in legs {
            let mut world = World::new();
            let mut actors = Actors::new(4);
            world.create_terrain(600, 400, Vec2::ZERO, 10).generate(|_, y| (y >= 380).then_some([90, 80, 70, 255]));
            let id = world.solids.add_box(from, UVec2::new(24, 4)).unwrap();
            assert!(world.solids.set_path(id, SolidPath::new(&[from, to], (speed * ONE as f32) as i32, PathMode::Once, 0).unwrap()));
            let rider = actors.spawn(Actor::at(Vec2::new(from.x as f32 + 12.0, from.y as f32))).unwrap();
            for _ in 0..4 {
                tick(&mut world, &mut actors);
            }
            let ticks = ((to - from).as_vec2().length() / speed) as usize;
            let (mut last_solid, mut last_rider) = (world.solids.get(id).unwrap().pos, actors.get(rider).unwrap().pos);
            for n in 0..ticks {
                tick(&mut world, &mut actors);
                let (solid, actor) = (world.solids.get(id).unwrap().pos, actors.get(rider).unwrap());
                assert!(actor.on_ground, "{way} at {speed}: the rider left the platform at tick {n} (platform {solid}, rider {})", actor.pos);
                assert_eq!(actor.pos - last_rider, (solid - last_solid).as_vec2(), "{way} at {speed}: tick {n}");
                (last_solid, last_rider) = (solid, actor.pos);
            }
        }
    }
}

#[test]
fn a_back_and_forth_path_turns_at_each_end_on_the_point() {
    let mut h = game("ferry.tmj", None);
    let id = by_object(&h, 2);
    let at = walk(&mut h, id, 600);
    let points = [IVec2::new(56, 84), IVec2::new(152, 84), IVec2::new(152, 60)];
    assert_eq!(at[0], points[0]);
    assert_eq!((at[96], at[120]), (points[1], points[2]), "60 pixels a second is a pixel a tick, so each point is reached on the tick it is due");
    assert_eq!((at[144], at[240], at[480]), (points[1], points[0], points[0]), "it turns at the last point and again at the first");
    for p in points {
        assert!(at.contains(&p), "never stood on {p}");
    }
    assert!(at.iter().all(|p| (56..=152).contains(&p.x) && (60..=84).contains(&p.y) && (p.y == 84 || p.x == 152)), "never left the drawn line");
    assert_eq!(h.engine.world.solids.path(id).unwrap().0.mode(), PathMode::BackAndForth);
}

#[test]
fn a_polygon_path_loops() {
    let mut h = game("ferry.tmj", None);
    let id = by_object(&h, 3);
    let (path, _) = h.engine.world.solids.path(id).unwrap();
    assert_eq!((path.mode(), path.length()), (PathMode::Loop, 112 * ONE as i64), "a polygon loops by default and closes its last side");
    let at = walk(&mut h, id, 120);
    let start = IVec2::new(192, 24);
    assert_eq!((at[0], at[56], at[112]), (start, start, start), "the perimeter, 112 pixels, over 2 pixels a tick");
    assert_eq!((at[16], at[28], at[44]), (IVec2::new(224, 24), IVec2::new(224, 48), IVec2::new(192, 48)));
    assert_eq!(at[49], IVec2::new(192, 38), "the closing side goes back up to the start");
}

#[test]
fn a_once_path_stops_at_its_end() {
    let mut h = game("ferry.tmj", None);
    let id = by_object(&h, 4);
    let at = walk(&mut h, id, 300);
    let last = IVec2::new(56, 56);
    let arrival = at.iter().position(|&p| p == last).unwrap();
    assert!(at[arrival..].iter().all(|&p| p == last), "it stays at its last point");
    assert!(h.engine.world.solids.path(id).unwrap().1.done);
    assert_eq!(at[299], last);
}

#[test]
fn wait_holds_the_platform_at_each_point() {
    let mut h = game("ferry.tmj", None);
    let id = by_object(&h, 4);
    let at = walk(&mut h, id, 200);
    let ticks_at = |p: IVec2| at.iter().filter(|&&q| q == p).count();
    assert_eq!(ticks_at(IVec2::new(16, 40)), 30, "500 ms at 60 ticks a second, at the start");
    assert_eq!(ticks_at(IVec2::new(56, 40)), 30, "and at the point in the middle");
    assert_eq!(at[29], IVec2::new(16, 40));
    assert_eq!(at[30], IVec2::new(17, 40));
    assert_eq!((at[69], at[98]), (IVec2::new(56, 40), IVec2::new(56, 40)));
    assert_eq!(at[99], IVec2::new(56, 41));
}

#[test]
fn leaving_and_entering_the_level_puts_the_platform_back_at_its_start() {
    let mut h = game("ferry.tmj", None);
    let first = made(&h).len();
    assert_eq!(first, 3);
    h.step_ticks(120);
    let id = by_object(&h, 2);
    assert_ne!(pos(&h, id), IVec2::new(56, 84));
    let tick = h.engine.time.tick;
    h.engine.game.asks.push((tick + 1, map("lift.tmj")));
    h.step_ticks(3);
    assert!(h.engine.world.solids.path(id).is_none(), "the old handle names nothing");
    h.engine.game.asks.push((h.engine.time.tick + 1, map("ferry.tmj")));
    h.step_ticks(3);
    let again = by_object(&h, 2);
    assert_eq!(made(&h).len(), first, "the same number of Moving Solids");
    assert_eq!(h.engine.world.solids.len(), first);
    let (path, state) = h.engine.world.solids.path(again).unwrap();
    assert!(state.along > 0 || state.leg > 0, "it is moving: {state:?}");
    assert!(pos(&h, again).x <= 56 + 3 && pos(&h, again).x >= 56 && path.points().len() == 3, "it began at its path's start");
}

fn hash(h: &Yard) -> u64 {
    h.engine.state_hash()
}

#[test]
fn a_world_save_mid_path_loads_where_it_was() {
    let mut run = game("ferry.tmj", Some(ferry()));
    let (id, circuit) = (by_object(&run, 2), by_object(&run, 3));
    run.step_ticks(90);
    let save = run.engine.save_world_cpu().unwrap();
    assert!(save.cpu.world.solids.as_ref().unwrap().slots.iter().any(|s| s.solid.as_ref().is_some_and(|s| s.path.is_some())), "the path is in the save");
    let bytes = encode_container(SaveKind::WorldSave, &save, &[]).unwrap();
    let (_, read, _) = decode_container(&bytes, SaveKind::WorldSave).unwrap();
    assert_eq!(read, save, "the disk container keeps the paths");
    let mut seen = Vec::new();
    for _ in 90..200 {
        run.step();
        seen.push((hash(&run), pos(&run, id), pos(&run, circuit)));
    }

    let mut loaded = game("ferry.tmj", Some(ferry()));
    loaded.step_ticks(20);
    loaded.engine.load_world(&read).unwrap();
    assert_eq!(loaded.engine.time.tick, 90);
    for (n, expected) in seen.iter().enumerate() {
        loaded.step();
        assert_eq!((hash(&loaded), pos(&loaded, id), pos(&loaded, circuit)), *expected, "tick {}", 91 + n);
    }
    assert_eq!(loaded.engine.time.tick, 200);
}

#[test]
fn a_save_from_before_paths_loads_and_a_world_without_paths_saves_as_it_did() {
    let mut world = World::new();
    let id = world.solids.add_box(IVec2::new(4, 4), UVec2::new(8, 8)).unwrap();
    world.solids.set_velocity(id, Vec2::new(0.5, 0.0));
    let save = world.solids.to_save().unwrap();
    let json = serde_json::to_string(&save).unwrap();
    assert!(!json.contains("path"), "a solid without a path adds nothing to the file: {json}");
    let back: SolidsSave = serde_json::from_str(&json).unwrap();
    assert_eq!(back, save);
    assert_eq!(back.slots[0].solid.as_ref().map(|s: &SolidSave| s.path.is_none()), Some(true));
    let mut loaded = World::new();
    MovingSolids::check_save(&back).unwrap();
    loaded.solids.load_save(Some(&back));
    assert_eq!(loaded.solids.get(id).unwrap().pos, IVec2::new(4, 4));
    assert!(loaded.solids.path(id).is_none());

    let mut with = back.clone();
    with.slots[0].solid.as_mut().unwrap().path = Some(PathSave {
        points: vec![[4, 4], [20, 4]],
        speed: ONE,
        mode: PathModeSave::Once,
        wait: 0,
        leg: 3,
        forward: true,
        along: 0,
        waiting: 0,
        done: false,
    });
    assert!(MovingSolids::check_save(&with).is_err_and(|e| e.contains("path")), "a path in a state it could not have is refused");
    let slot = with.slots[0].solid.as_mut().unwrap().path.as_mut().unwrap();
    (slot.leg, slot.speed) = (0, 20 * ONE);
    assert!(MovingSolids::check_save(&with).is_err_and(|e| e.contains("path")), "a speed over the limit is refused, not held to it");
}

#[test]
fn a_rewind_mid_path_replays_exactly() {
    let mut h = game("ferry.tmj", Some(ferry()));
    let (id, stairs) = (by_object(&h, 2), by_object(&h, 4));
    let mut ring = Rewind::new(400);
    let mut seen = Vec::new();
    let look = |h: &Yard| (h.engine.time.tick, hash(h), pos(h, id), h.engine.world.solids.path(id).unwrap().1, pos(h, stairs), h.engine.world.solids.path(stairs).unwrap().1);
    for _ in 0..200 {
        h.engine.record(&mut ring);
        seen.push(look(&h));
        h.step();
    }
    let end = look(&h);
    let target = end.0 - 60;
    let from = seen.iter().position(|s| s.0 == target).unwrap();
    assert_eq!(h.engine.rewind(&mut ring, target), Ok(target));
    for first_time in &seen[from..] {
        assert_eq!(look(&h), *first_time, "the replay differs at tick {}", first_time.0);
        h.engine.record(&mut ring);
        h.step();
    }
    assert_eq!(look(&h), end);
}

#[test]
fn a_bad_path_is_reported_and_the_solid_stays_still() {
    let mut h = game("bad_paths.tmj", None);
    let errors = h.engine.assets.take_errors();
    assert_eq!(errors.len(), 4, "{errors:?}");
    for (object, what) in [(2, "object 99, is not in the map"), (3, "object 11, is not a polyline or a polygon"), (4, "2000 pixels a second"), (5, "the mode 'zigzag' of its path, object 13,")] {
        let mine: Vec<_> = errors.iter().filter(|e| e.contains(&format!("map object {object} "))).collect();
        assert_eq!(mine.len(), 1, "one message names object {object}: {errors:?}");
        assert!(mine[0].contains(what), "{mine:?}");
    }
    let (lost, boxed, fast, zigzag) = (by_object(&h, 2), by_object(&h, 3), by_object(&h, 4), by_object(&h, 5));
    assert!([lost, boxed, zigzag].iter().all(|&s| h.engine.world.solids.path(s).is_none()), "the refused ones have no path");
    let before = (pos(&h, lost), pos(&h, boxed), pos(&h, fast), pos(&h, zigzag));
    for n in 1..=12 {
        h.step();
        assert_eq!(pos(&h, fast), before.2 + IVec2::new(16 * n, 0), "2,000 pixels a second is held to 16 pixels a tick (tick {n})");
        assert_eq!((pos(&h, lost), pos(&h, boxed), pos(&h, zigzag)), (before.0, before.1, before.3), "the others stand still");
    }
}

fn placed(level: &'static str, origin: Vec2, before_spawn: fn(&mut Ctx, usize)) -> Yard {
    HeadlessGame::new(&config(), 1, move |ctx: &mut Ctx| {
        let i = ctx.assets.load_tiled(&mut *ctx.gfx, &mut ctx.sim.world, level, origin, 10).unwrap();
        before_spawn(ctx, i);
        PLACED.set((i, ctx.spawn_solids_from_map(i)));
        Crossing { rider: None, asks: Vec::new() }
    })
    .unwrap()
}

fn placed_solid(object: u32) -> SolidId {
    PLACED.with_borrow(|(_, made)| made.iter().find(|m| m.object == object).expect("the object made a solid").solid)
}

#[test]
fn a_map_placed_away_from_zero_has_its_path_points_in_world_pixels_and_speed_defaults_to_60() {
    let unset_speed = |ctx: &mut Ctx, map: usize| {
        let ferry = ctx.sim.world.tilemaps[map].objects.iter_mut().find(|o| o.id == 2).unwrap();
        ferry.props.retain(|(name, _)| name != "speed");
    };
    let mut h = placed("tests/assets/tiled/solids/ferry.tmj", Vec2::new(1000.0, 500.0), unset_speed);
    assert_eq!(h.engine.assets.take_errors(), Vec::<String>::new());
    let map = PLACED.with_borrow(|p| p.0);
    let route = h.engine.world.tilemaps[map].object(10).unwrap();
    assert_eq!(route.pos, Vec2::new(1056.0, 584.0));
    assert_eq!(route.points, [Vec2::new(1056.0, 584.0), Vec2::new(1152.0, 584.0), Vec2::new(1152.0, 560.0)], "the points move with the map");
    let ferry = placed_solid(2);
    let start = h.engine.world.solids.get(ferry).unwrap().pos;
    assert_eq!(start, IVec2::new(1056, 584));
    for n in 1..=10 {
        h.step();
        assert_eq!(h.engine.world.solids.get(ferry).unwrap().pos, start + IVec2::new(n, 0), "with no speed set it goes 60 pixels a second (tick {n})");
    }
}

#[cfg(feature = "lua")]
#[test]
fn the_scripted_lift_with_no_path_reads_no_path_properties_and_still_waits_at_the_top() {
    let load_lift = |ctx: &mut Ctx, _: usize| {
        ctx.scripts.load_file("lift", "assets/scripts/lift.luau").unwrap();
    };
    let mut h = placed("assets/level.tmj", Vec2::ZERO, load_lift);
    let map = PLACED.with_borrow(|p| p.0);
    let object = h.engine.world.tilemaps[map].objects.iter().find(|o| o.name == "lift").unwrap();
    let names: Vec<&str> = object.props.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["behaviour", "color", "travel"], "the solid class fills in no path properties");
    let lift = placed_solid(object.id);
    let (mut longest, mut run, mut last) = (0, 0, h.engine.world.solids.get(lift).unwrap().pos);
    for _ in 0..400 {
        h.step();
        let at = h.engine.world.solids.get(lift).unwrap().pos;
        run = if at == last { run + 1 } else { 0 };
        (longest, last) = (longest.max(run), at);
    }
    assert_eq!(longest, 75, "lift.luau's `self.props.wait or 72` holds it at each end");
}

#[cfg(feature = "lua")]
#[test]
fn a_behaviour_on_a_path_solid_is_told_once_that_its_vel_is_refused_and_runs_on() {
    let mut h = HeadlessGame::new(&config(), 1, |ctx: &mut Ctx| {
        ctx.scripts.load_source("steers", "return { update = function(self) self.vel = vec2(0, 2); self.layer = 7 end }").unwrap();
        let id = ctx.sim.world.solids.add_box(IVec2::ZERO, UVec2::new(8, 4)).unwrap();
        assert!(ctx.sim.world.solids.set_path(id, SolidPath::new(&[IVec2::ZERO, IVec2::new(40, 0)], ONE, PathMode::BackAndForth, 0).unwrap()));
        ctx.attach_solid(id, "steers", &[]);
        PLACED.set((0, vec![MapSolid { object: 0, solid: id }]));
        Crossing { rider: None, asks: Vec::new() }
    })
    .unwrap();
    let id = placed_solid(0);
    for _ in 0..30 {
        h.step();
    }
    let solid = h.engine.world.solids.get(id).unwrap();
    assert_eq!((solid.pos, solid.layer), (IVec2::new(30, 0), 7), "the path moves it and the script goes on past `self.vel`");
    let errors = h.engine.scripts.take_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("steers: a path moves this Moving Solid, so 'vel' is not set"), "{errors:?}");
}

#[test]
fn a_path_solid_refuses_a_velocity_until_its_path_is_cleared() {
    let mut world = World::new();
    let id = world.solids.add_box(IVec2::new(0, 0), UVec2::new(8, 4)).unwrap();
    assert!(world.solids.set_path(id, SolidPath::new(&[IVec2::ZERO, IVec2::new(50, 0)], ONE, PathMode::Once, 0).unwrap()));
    assert!(!world.solids.set_velocity(id, Vec2::new(1.0, 0.0)), "the path moves it");
    let mut actors = Actors::new(1);
    for _ in 0..10 {
        world.step_solids(&mut actors);
    }
    assert_eq!(world.solids.get(id).unwrap().pos, IVec2::new(10, 0));
    assert!(world.solids.clear_path(id) && !world.solids.clear_path(id));
    assert!(world.solids.set_velocity(id, Vec2::new(0.0, 2.0)));
    let removed = world.solids.add_box(IVec2::new(100, 0), UVec2::new(8, 4)).unwrap();
    assert!(world.solids.set_path(removed, SolidPath::new(&[IVec2::new(100, 0), IVec2::new(120, 0)], ONE, PathMode::Loop, 0).unwrap()));
    assert!(world.solids.remove(removed));
    assert!(world.solids.path(removed).is_none() && !world.solids.set_path(removed, SolidPath::new(&[IVec2::ZERO, IVec2::new(9, 0)], ONE, PathMode::Once, 0).unwrap()));
    let reused = world.solids.add_box(IVec2::new(100, 0), UVec2::new(8, 4)).unwrap();
    assert!(world.solids.path(reused).is_none(), "a new solid in the freed slot has no path");
}

#[test]
fn a_platform_held_back_does_not_run_ahead_of_itself() {
    let mut world = World::new();
    let mut actors = Actors::new(1);
    let id = world.solids.add_box(IVec2::new(0, 0), UVec2::new(8, 4)).unwrap();
    let wall = world.solids.add_box(IVec2::new(30, 0), UVec2::new(4, 4)).unwrap();
    world.solids.set_path(id, SolidPath::new(&[IVec2::ZERO, IVec2::new(100, 0)], 2 * ONE, PathMode::Once, 0).unwrap());
    for _ in 0..40 {
        world.step_solids(&mut actors);
    }
    assert_eq!(world.solids.get(id).unwrap().pos, IVec2::new(22, 0), "it stopped against the wall");
    assert!(world.solids.remove(wall));
    world.step_solids(&mut actors);
    assert_eq!(world.solids.get(id).unwrap().pos, IVec2::new(24, 0), "it goes on from where it was, at its own speed");
    let state: PathState = world.solids.path(id).unwrap().1;
    assert!(state.along < 30 * ONE as i64, "its progress waited for it: {state:?}");
}

#[test]
fn a_slow_time_bubble_slows_the_path() {
    let mut h = game("ferry.tmj", None);
    let id = by_object(&h, 2);
    h.engine.time.bubble(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(256.0, 112.0)), 0.5);
    h.step_ticks(60);
    assert_eq!(pos(&h, id), IVec2::new(56 + 30, 84), "half the speed in half-rate time");
}

#[test]
fn a_polygon_read_from_xml_is_turned_by_its_rotation() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("solid_paths_xml");
    std::fs::create_dir_all(&dir).unwrap();
    let cells = vec!["0"; 16].join(",");
    let tmx = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" orientation="orthogonal" renderorder="right-down" width="4" height="4" tilewidth="8" tileheight="8" infinite="0">
 <layer id="1" name="ground" width="4" height="4"><data encoding="csv">{cells}</data></layer>
 <objectgroup id="2" name="things" offsetx="2" offsety="0">
  <object id="1" x="10" y="20" rotation="90"><polygon points="0,0 10,0 10,5"/></object>
  <object id="2" x="0" y="0"><polyline points="0,0 4,0"/></object>
  <object id="3" x="0" y="0" width="8" height="8"/>
 </objectgroup>
</map>"#
    );
    std::fs::write(dir.join("turned.tmx"), tmx).unwrap();
    let map = voidlith::tiled::TiledMap::read(&dir.join("turned.tmx")).unwrap();
    let by_id = |id: u32| map.objects.iter().find(|o| o.id == id).unwrap();
    let want = [Vec2::new(12.0, 20.0), Vec2::new(12.0, 30.0), Vec2::new(7.0, 30.0)];
    let got = &by_id(1).points;
    assert!(by_id(1).closed && got.len() == 3 && got.iter().zip(want).all(|(a, b)| a.distance(b) < 1e-4), "turned 90 degrees clockwise about (10, 20), then the layer's offset: {got:?}");
    assert!(!by_id(2).closed && by_id(2).points == [Vec2::new(2.0, 0.0), Vec2::new(6.0, 0.0)], "a polyline is open");
    assert!(by_id(3).points.is_empty() && !by_id(3).closed, "a rectangle has no points");
}
