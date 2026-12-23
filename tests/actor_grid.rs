#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::Rewind;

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

/// Asks six times a tick, which is enough for the grid to be built before later actors ask.
const FILLER: &str = "
return {
    spawn = function(self) self.gravity = 0 self.collides = false self.vars.acc = 0 end,
    update = function(self)
        for i = 1, 6 do
            local t = world.nearest(self.pos + vec2(i * 3, 0), 'mob', 50, self)
            self.vars.acc = (self.vars.acc * 31 + (t and t.id or 0)) % 1000003
        end
    end,
}";

struct Scene {
    h: HeadlessGame<Empty>,
    mob: u32,
}

fn scene(grid: bool, max_actors: usize) -> Scene {
    let mut cfg = Config::new("actor grid");
    cfg.max_actors = max_actors;
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.scripts.budget = u64::MAX;
    h.engine.scripts.grid().set_on(grid);
    h.engine.scripts.load_source("filler", FILLER).unwrap();
    h.engine.scripts.load_source("none", "return {}").unwrap();
    let mob = h.engine.actors.tag("mob");
    Scene { h, mob }
}

impl Scene {
    fn put(&mut self, behaviour: &str, x: f32, y: f32, mob: bool) {
        let tags = if mob { self.mob } else { 0 };
        let actor = Actor { gravity: 0.0, collides: false, tags, height: 0.0, ..Actor::at(Vec2::new(x, y)) };
        self.h.engine.ctx().spawn_scripted(behaviour, actor).expect("actor pool is full");
    }

    fn fillers(&mut self) {
        for i in 0..6 {
            self.put("filler", 5.0 * i as f32, 5000.0, false);
        }
    }

    fn run(&mut self, ticks: u32) -> Vec<u64> {
        let hashes = (0..ticks)
            .map(|_| {
                self.h.step();
                self.h.engine.state_hash()
            })
            .collect();
        let errors = self.h.engine.scripts.take_errors();
        assert!(errors.is_empty(), "{errors:?}");
        hashes
    }
}

fn same_either_way(max_actors: usize, ticks: u32, build: impl Fn(&mut Scene)) {
    let mut runs = Vec::new();
    for grid in [false, true] {
        let mut s = scene(grid, max_actors);
        build(&mut s);
        runs.push(s.run(ticks));
        let builds = s.h.engine.scripts.grid().builds();
        assert_eq!(builds > 0, grid, "grid builds: {builds}");
    }
    assert_eq!(runs[0], runs[1], "the grid changed the game");
}

#[test]
fn the_grid_answers_as_the_linear_scan_for_ten_thousand_queries() {
    const RANDOM: &str = "
    return {
        spawn = function(self) self.gravity = 0 self.collides = false self.vars.acc = 0 end,
        update = function(self)
            local t = world.nearest(vec2(rng.range(-50, 650), rng.range(-50, 450)), 'mob', rng.range(0, 200), self)
            self.vars.acc = (self.vars.acc * 31 + (t and t.id or 0)) % 1000003
        end,
    }";
    same_either_way(1024, 20, |s| {
        s.h.engine.scripts.load_source("random", RANDOM).unwrap();
        s.fillers();
        for i in 0..500u32 {
            let (x, y) = (((i * 7919) % 600) as f32, ((i * 104_729) % 400) as f32);
            s.put("random", x, y, true);
        }
    });
}

#[test]
fn an_actor_moved_by_a_script_mid_tick_is_found_where_it_is_now() {
    const MOVER: &str = "
    return {
        update = function(self)
            local far = world.find('far')[1]
            far.pos = vec2(2000 + time.tick() % 2 * 500, 2000)
        end,
    }";
    const PROBE: &str = "
    return {
        update = function(self)
            local t = world.nearest(vec2(2000 + time.tick() % 2 * 500, 2000), 'far', 10)
            assert(t and t.pos.x == 2000 + time.tick() % 2 * 500, 'the moved actor was not found where it is now')
            assert(world.nearest(vec2(0, 0), 'far', 100) == nil, 'it was found where it was')
        end,
    }";
    same_either_way(64, 10, |s| {
        s.h.engine.scripts.load_source("mover", MOVER).unwrap();
        s.h.engine.scripts.load_source("probe", PROBE).unwrap();
        let far = s.h.engine.actors.tag("far");
        s.put("none", 0.0, 0.0, true);
        s.fillers();
        s.put("mover", 1.0, 1.0, false);
        s.put("probe", 2.0, 2.0, false);
        s.h.engine.ctx().spawn_scripted("none", Actor { gravity: 0.0, collides: false, tags: far, ..Actor::at(Vec2::new(1.0, 1.0)) }).unwrap();
    });
}

/// A spawner after the fillers puts a `born` actor next to the probe and despawns the `doomed`
/// one, and the probe after it asks.
#[test]
fn an_actor_spawned_mid_tick_is_found_and_a_despawned_one_is_not() {
    const BORN: &str = "return { spawn = function(self) self:tag('born') end }";
    const SPAWNER: &str = "
    return {
        update = function(self)
            if time.tick() == 3 then world.spawn('born', vec2(300, 300)) end
            local doomed = world.find('doomed')[1]
            if doomed and time.tick() == 3 then doomed:despawn() end
        end,
    }";
    const PROBE: &str = "
    return {
        update = function(self)
            local born = world.nearest(vec2(300, 300), 'born', 5)
            local doomed = world.nearest(vec2(100, 100), 'doomed', 5)
            if time.tick() >= 3 then
                assert(born ~= nil, 'the spawned actor was not found')
                assert(doomed == nil, 'the despawned actor was found')
            end
        end,
    }";
    same_either_way(64, 8, |s| {
        s.h.engine.scripts.load_source("born", BORN).unwrap();
        s.h.engine.scripts.load_source("spawner", SPAWNER).unwrap();
        s.h.engine.scripts.load_source("probe", PROBE).unwrap();
        s.h.engine.scripts.load_source("doomed", "return { spawn = function(self) self:tag('doomed') end }").unwrap();
        s.fillers();
        s.put("doomed", 100.0, 100.0, false);
        s.put("spawner", 0.0, 0.0, false);
        s.put("probe", 0.0, 0.0, false);
    });
}

#[test]
fn a_far_actor_outside_the_grid_is_found() {
    const PROBE: &str = "
    return {
        update = function(self)
            local t = world.nearest(vec2(100000, -100000), 'mob', 10)
            assert(t ~= nil and t.pos.x == 100000, 'the far actor was not found')
        end,
    }";
    same_either_way(1100, 4, |s| {
        s.h.engine.scripts.load_source("probe", PROBE).unwrap();
        s.fillers();
        for i in 0..1000u32 {
            s.put("none", (i % 40) as f32 * 8.0, (i / 40) as f32 * 8.0, true);
        }
        s.put("none", 100_000.0, -100_000.0, true);
        s.put("probe", 0.0, 0.0, false);
    });
    let mut s = scene(true, 1100);
    s.fillers();
    for i in 0..1000u32 {
        s.put("none", (i % 40) as f32 * 8.0, (i / 40) as f32 * 8.0, true);
    }
    s.put("none", 100_000.0, -100_000.0, true);
    s.run(2);
    let cells = s.h.engine.scripts.grid().cells();
    assert!(cells > 0 && cells <= 128 * 128, "{cells} cells");
}

#[test]
fn a_radius_larger_than_the_world_finds_the_nearest() {
    const PROBE: &str = "
    return {
        update = function(self)
            local t = world.nearest(vec2(10, 10), 'mob', 10000000)
            assert(t ~= nil and t.pos.x == 20, 'the nearest was not found')
            assert(world.nearest(vec2(10, 10), 'mob', 0) == nil, 'radius 0 found one')
            local at = world.nearest(vec2(20, 20), 'mob', 0)
            assert(at ~= nil and at.pos.x == 20, 'radius 0 missed an actor at the point')
        end,
    }";
    same_either_way(64, 4, |s| {
        s.h.engine.scripts.load_source("probe", PROBE).unwrap();
        s.fillers();
        s.put("probe", 0.0, 0.0, false);
        s.put("none", 20.0, 20.0, true);
        s.put("none", 400.0, 400.0, true);
    });
}

#[test]
fn ties_go_to_the_lowest_slot() {
    const PROBE: &str = "
    return {
        update = function(self)
            local t = world.nearest(vec2(50, 50), 'mob', 100, self)
            assert(t ~= nil and t.pos.x == 40, 'a tie went to a later slot')
        end,
    }";
    same_either_way(64, 4, |s| {
        s.h.engine.scripts.load_source("probe", PROBE).unwrap();
        s.fillers();
        s.put("none", 40.0, 50.0, true);
        s.put("none", 60.0, 50.0, true);
        s.put("none", 50.0, 40.0, true);
        s.put("probe", 0.0, 0.0, false);
    });
}

#[test]
fn a_query_by_tag_that_excludes_the_asker_returns_only_tagged_others() {
    const ASKER: &str = "
    return {
        update = function(self)
            local t = world.nearest(self.pos, 'tenth', 1000, self)
            assert(t ~= nil and t.id ~= self.id and t:has_tag('tenth'), 'a wrong answer')
        end,
    }";
    same_either_way(300, 5, |s| {
        s.h.engine.scripts.load_source("asker", ASKER).unwrap();
        let tenth = s.h.engine.actors.tag("tenth");
        s.fillers();
        for i in 0..200u32 {
            let actor = Actor { gravity: 0.0, collides: false, tags: if i % 10 == 0 { tenth } else { 0 }, ..Actor::at(Vec2::new((i * 13 % 300) as f32, (i * 7 % 200) as f32)) };
            s.h.engine.ctx().spawn_scripted("asker", actor).unwrap();
        }
    });
}

#[test]
fn a_rewound_run_replays_the_same_hashes() {
    let mut s = scene(true, 1024);
    s.h.engine.scripts.load_source("seeker", "return { spawn = function(self) self.vars.n = 0 self.vel = vec2(0.3, 0.1) end, update = function(self) local t = world.nearest(self.pos, 'mob', 64, self) self.vars.n = (self.vars.n * 31 + (t and t.id or 0)) % 1000003 end }").unwrap();
    for i in 0..400u32 {
        s.put("seeker", ((i * 7919) % 600) as f32, ((i * 104_729) % 400) as f32, true);
    }
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for _ in 0..200 {
        s.h.engine.record(&mut ring);
        seen.push(s.h.engine.state_hash());
        s.h.step();
    }
    assert_eq!(s.h.engine.rewind(&mut ring, 80), Ok(80));
    for expected in &seen[81..] {
        s.h.step();
        assert_eq!(s.h.engine.state_hash(), *expected, "at tick {}", s.h.engine.time.tick);
    }
    assert!(s.h.engine.scripts.take_errors().is_empty());
    assert!(s.h.engine.scripts.grid().builds() > 0);
}

#[test]
fn a_game_that_never_asks_never_builds_the_grid() {
    let mut s = scene(true, 1100);
    for i in 0..1000u32 {
        s.put("none", (i % 40) as f32 * 8.0, (i / 40) as f32 * 8.0, true);
    }
    s.run(60);
    assert_eq!(s.h.engine.scripts.grid().builds(), 0);
}

#[test]
fn a_tick_with_a_few_queries_scans_and_builds_nothing() {
    let mut s = scene(true, 64);
    s.h.engine.scripts.load_source("few", "return { update = function(self) for i = 1, 4 do world.nearest(self.pos, 'mob', 50, self) end end }").unwrap();
    s.put("few", 0.0, 0.0, false);
    s.put("none", 10.0, 0.0, true);
    s.run(30);
    assert_eq!(s.h.engine.scripts.grid().builds(), 0, "four queries a tick scan, the fifth builds");
}

const ASK_ORIGIN: &str = "
return {
    update = function(self)
        for i = 1, 6 do
            local t = world.nearest(vec2(1, 1), 'mob', 50)
            assert(t ~= nil and t.pos.x == 1, 'the actor at the origin was not found')
        end
    end,
}";

#[test]
fn far_actors_at_any_finite_place_are_found_as_the_scan_finds_them() {
    const MAX: f32 = f32::MAX;
    for far in [&[(1e21, 1.0)][..], &[(1e30, -1e30)], &[(MAX, 1.0)], &[(-MAX, -MAX)], &[(1e21, 1e21), (-1e30, 1.0), (MAX, -MAX), (-MAX, MAX), (5.0, 1e30)]] {
        same_either_way(64, 3, |s| {
            s.h.engine.scripts.load_source("ask_origin", ASK_ORIGIN).unwrap();
            s.put("none", 1.0, 1.0, true);
            for &(x, y) in far {
                s.put("none", x, y, true);
            }
            for i in 0..6 {
                s.put("ask_origin", 200.0 + i as f32, 1.0, false);
            }
        });
    }
}

#[test]
fn far_actors_leave_the_grid_as_it_is_without_them() {
    let cells = |far: &[(f32, f32)]| {
        let mut s = scene(true, 1100);
        s.fillers();
        for i in 0..1000u32 {
            s.put("none", (i % 40) as f32 * 8.0, (i / 40) as f32 * 8.0, true);
        }
        for &(x, y) in far {
            s.put("none", x, y, true);
        }
        s.run(2);
        s.h.engine.scripts.grid().cells()
    };
    let alone = cells(&[]);
    assert_eq!(cells(&[(100_000.0, -100_000.0)]), alone, "one far actor changed the grid");
    assert_eq!(cells(&[(100_000.0, -100_000.0), (-60_000.0, 5.0), (40.0, 90_000.0), (1e21, 1e21), (-f32::MAX, 3.0)]), alone, "five far actors changed the grid");
}

#[test]
fn a_bad_height_write_names_the_script_line() {
    let mut s = scene(true, 16);
    s.h.engine.scripts.load_source("tall", "return {\n    update = function(self)\n        self.height = 'x'\n    end,\n}").unwrap();
    s.put("tall", 0.0, 0.0, false);
    s.h.step();
    let errors = s.h.engine.scripts.take_errors();
    assert!(errors.iter().any(|e| e.contains("tall:3") && e.contains("'height' must be a number")), "{errors:?}");
}

#[test]
fn a_fresh_scripts_over_the_same_actors_finds_them_where_they_are_now() {
    const ASKER: &str = "
    return {
        update = function(self)
            local t
            for i = 1, 6 do t = world.nearest(vec2(0, 0), 'mob', 50) end
            self.health = t and t.pos.x or -1
        end,
    }";
    for writes in 0..12 {
        let mut s = scene(true, 64);
        s.h.engine.scripts.load_source("asker", ASKER).unwrap();
        let mob = s.mob;
        let at = |s: &mut Scene, x: f32| s.h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, tags: mob, height: 0.0, ..Actor::at(Vec2::new(x, 0.0)) }).unwrap();
        let (a, b) = (at(&mut s, 0.0), at(&mut s, 1000.0));
        let first = s.h.engine.ctx().spawn_scripted("asker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(500.0, 3000.0)) }).unwrap();
        s.run(3);
        assert_eq!(s.h.engine.actors.get(first).unwrap().health, 0.0);

        let mut fresh = voidlith::script::Scripts::new(64).unwrap();
        fresh.budget = u64::MAX;
        fresh.load_source("asker", ASKER).unwrap();
        fresh.load_source("none", "return {}").unwrap();
        s.h.engine.scripts = fresh;
        s.h.engine.actors.get_mut(a).unwrap().pos = Vec2::new(5000.0, 5000.0);
        s.h.engine.actors.get_mut(b).unwrap().pos = Vec2::ZERO;
        s.h.engine.actors.despawn(first);
        for i in 0..writes {
            s.put("none", 3000.0 + i as f32, 3000.0, false);
        }
        let second = s.h.engine.ctx().spawn_scripted("asker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(500.0, 3000.0)) }).unwrap();
        s.run(1);
        assert_eq!(s.h.engine.actors.get(second).unwrap().health, 0.0, "after {writes} writes of the rows, the fresh scripts found a stale place");
    }
}

#[test]
fn position_writes_before_the_build_leave_the_grid_answering() {
    let mut s = scene(true, 1200);
    s.h.engine.scripts.load_source("mover", "return { update = function(self) self.pos = self.pos end }").unwrap();
    for i in 0..1100u32 {
        s.put("mover", (i % 50) as f32 * 6.0, (i / 50) as f32 * 6.0, true);
    }
    s.fillers();
    s.run(1);
    let (ticks, queries_a_tick, scanned_before_the_build) = (3, 6 * 6, 4);
    let before = s.h.engine.scripts.grid().answers();
    s.run(ticks);
    assert_eq!(s.h.engine.scripts.grid().answers() - before, u64::from(ticks * (queries_a_tick - scanned_before_the_build)), "the scan answered after the build");
}

#[test]
fn actors_can_be_shared_between_threads() {
    fn sync<T: Sync>() {}
    sync::<voidlith::sim::actors::Actors>();
}
