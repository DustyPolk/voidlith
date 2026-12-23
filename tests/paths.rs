//! Paths over the walk map (SPEC.md section 15.6): `paths().find` finds a
//! cheapest path for a kind of actor, `paths().toward` keeps a flow field that leads many
//! chasers to one target, and Lua's `world.path`, `world.toward` and `self:follow` do the
//! same from scripts. All of it reads only the walk map, so it is deterministic, and all
//! but the Lua and rewind tests run on a `World` alone, with no graphics device.

use voidlith::headless::{HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::sim::actors::Actors;
use voidlith::world::paths::{FLOW_RADIUS, Path};
use voidlith::world::walk::WalkKind;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const W: u32 = 160;
const H: u32 = 96;

/// A small one, 8 by 8 pixels (two by two cells), and a big one, 16 by 16 (four by four).
const KINDS: [WalkKind; 2] = [WalkKind { width: 8.0, height: 8.0, liquid_cost: 2.0 }, WalkKind { width: 16.0, height: 16.0, liquid_cost: 2.0 }];
const SMALL: usize = 0;
const BIG: usize = 1;

fn config() -> Config {
    let mut cfg = Config::new("paths");
    cfg.max_actors = 128;
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    cfg
}

/// A room seen from above, walled round, split by a wall from x 72 to 80 with one gap 12
/// pixels high (y 40 to 52), and a block on the left (x 24 to 56, y 56 to 72) to go round.
#[derive(Clone)]
struct Room;

fn room_rock(x: u32, y: u32) -> bool {
    x < 4 || y < 4 || x >= W - 4 || y >= H - 4 || ((72..80).contains(&x) && !(40..52).contains(&y)) || ((24..56).contains(&x) && (56..72).contains(&y))
}

/// Builds the room in `world`, with its walk map on.
fn build_room(world: &mut World) {
    world.keep_edits(100_000);
    world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(|x, y| room_rock(x, y).then_some((ROCK, Material::Rock)));
    world.enable_walk_map(&KINDS);
}

fn room() -> World {
    let mut world = World::new();
    build_room(&mut world);
    world
}

impl Room {
    fn init(ctx: &mut Ctx) -> Self {
        build_room(&mut ctx.world);
        Room
    }
}

impl Game for Room {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

/// A side-view cave: rock everywhere but a winding tunnel of three rooms joined by shafts.

fn cave_open(x: u32, y: u32) -> bool {
    let (x, y) = (x as i32, y as i32);
    let rooms = [(8, 8, 48, 32), (56, 56, 104, 88), (112, 8, 152, 40)];
    let shafts = [(36, 8, 48, 72), (36, 60, 72, 72), (96, 28, 128, 40), (96, 28, 108, 72)];
    rooms.iter().chain(&shafts).any(|&(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1)
}

fn cave() -> World {
    let mut world = World::new();
    world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(|x, y| (!cave_open(x, y)).then_some((ROCK, Material::Rock)));
    world.enable_walk_map(&KINDS);
    world
}

/// A world and the actors walking in it. `step` moves them as a tick of the engine does
/// (`Actors::step`, at 60 ticks a second), with nothing else running.
struct Walkers {
    world: World,
    actors: Actors,
}

impl Walkers {
    fn new(world: World) -> Walkers {
        Walkers { world, actors: Actors::new(128) }
    }
    fn step(&mut self) {
        self.actors.step(&self.world, &[], 1000.0 / 60.0);
    }
}

fn walker(pos: Vec2, size: f32) -> Actor {
    Actor { gravity: 0.0, collides: true, step_up: 0, half_width: size / 2.0, height: size, ..Actor::at(pos) }
}

/// Whether the box of an actor of `size` with its feet at `pos` touches solid terrain.
fn touches(world: &World, pos: Vec2, size: f32) -> bool {
    let t = world.terrain.as_ref().unwrap();
    let (x0, y0) = ((pos.x - size / 2.0).floor() as i32, (pos.y - size).floor() as i32);
    let (x1, y1) = ((pos.x + size / 2.0).ceil() as i32, pos.y.ceil() as i32);
    (y0..y1).any(|y| (x0..x1).any(|x| t.solid(Vec2::new(x as f32 + 0.5, y as f32 + 0.5))))
}

/// Walks an actor along a path, `speed` pixels a tick; returns the ticks it took, and where
/// it went, or panics if it was stopped by a wall or took too long.
fn walk(h: &mut Walkers, path: &Path, from: Vec2, size: f32, speed: f32) -> (u32, Vec<Vec2>) {
    let id = h.actors.spawn(walker(from, size)).unwrap();
    let mut next = 0;
    let mut trail = vec![from];
    for tick in 0..2000 {
        let pos = h.actors.get(id).unwrap().pos;
        let Some(vel) = path.steer(&mut next, pos, speed) else {
            h.actors.despawn(id);
            return (tick, trail);
        };
        h.actors.get_mut(id).unwrap().vel = vel;
        h.step();
        let a = h.actors.get(id).unwrap();
        assert!(!a.hit_wall, "stopped by a wall at {} ({}) on the way to {:?} in {:?}", a.pos, tick, path.points().get(next), path.points());
        assert!(!touches(&h.world, a.pos, size), "in the rock at {}", a.pos);
        trail.push(a.pos);
    }
    panic!("never got there");
}

/// Draws the walk map's blocked cells, trails and points into `target/shots/67f/<name>`,
/// four pixels a pixel, for a person to look at.
fn picture(world: &World, name: &str, trails: &[(&[Vec2], [u8; 3])], points: &[(Vec2, [u8; 3])]) {
    let s = 4u32;
    let (w, hh) = (W * s, H * s);
    let mut px = vec![0u8; (w * hh * 4) as usize];
    let t = world.terrain.as_ref().unwrap();
    let mut put = |x: i32, y: i32, c: [u8; 3]| {
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < hh {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    };
    for y in 0..hh as i32 {
        for x in 0..w as i32 {
            let solid = t.solid(Vec2::new((x as u32 / s) as f32 + 0.5, (y as u32 / s) as f32 + 0.5));
            put(x, y, if solid { [70, 62, 56] } else { [22, 24, 30] });
        }
    }
    for &(trail, c) in trails {
        for p in trail {
            put((p.x * s as f32) as i32, (p.y * s as f32) as i32, c);
            put((p.x * s as f32) as i32 + 1, (p.y * s as f32) as i32, c);
        }
    }
    for &(p, c) in points {
        for dy in -3..=3 {
            for dx in -3..=3 {
                put((p.x * s as f32) as i32 + dx, (p.y * s as f32) as i32 + dy, c);
            }
        }
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots/67f");
    std::fs::create_dir_all(&dir).unwrap();
    save_png(dir.join(name), w, hh, &px).unwrap();
}

const YELLOW: [u8; 3] = [250, 210, 80];
const RED: [u8; 3] = [230, 80, 70];
const GREEN: [u8; 3] = [90, 220, 120];
const CYAN: [u8; 3] = [90, 200, 230];

#[test]
fn a_path_goes_round_walls_and_through_a_gap_it_fits() {
    let mut h = Walkers::new(room());
    let (from, to) = (Vec2::new(20.0, 84.0), Vec2::new(140.0, 30.0));
    let path = h.world.paths().unwrap().find(SMALL, from, to).expect("a path");
    assert!(path.complete());
    // It turns somewhere in the gap, and ends on the goal's cell.
    let gap = path.points().iter().any(|p| (64.0..=88.0).contains(&p.x) && (44.0..=52.0).contains(&p.y));
    assert!(gap, "{:?}", path.points());
    assert!(path.points().last().unwrap().distance(to) <= 2.0);
    // Its cost is at least the distance as the crow flies, and not much more than the way
    // round through the gap.
    assert!(path.cost() * 4.0 >= from.distance(to) && path.cost() < 50.0, "{}", path.cost());

    // The same question gives the same path.
    assert_eq!(h.world.paths().unwrap().find(SMALL, from, to), Some(path));

    // An actor of that size follows it there without touching the rock.
    let (ticks, trail) = walk(&mut h, &path, from, 8.0, 1.0);
    assert!(ticks < 200, "{ticks}");
    assert!(trail.last().unwrap().distance(to) <= 2.0);

    // The big one does not fit through the gap: there is no way.
    assert_eq!(h.world.paths().unwrap().find(BIG, from, to), None);
    // But it finds its way about on its own side.
    let big = h.world.paths().unwrap().find(BIG, Vec2::new(14.0, 84.0), Vec2::new(40.0, 30.0)).expect("a path round the block");
    let (_, big_trail) = walk(&mut h, &big, Vec2::new(14.0, 84.0), 16.0, 1.0);
    picture(&h.world, "round_walls.png", &[(&trail, YELLOW), (&big_trail, CYAN)], &[(from, GREEN), (to, RED)]);
}

#[test]
fn after_a_tunnel_is_dug_the_path_goes_through_it() {
    let mut h = Walkers::new(room());
    let (from, to) = (Vec2::new(60.0, 84.0), Vec2::new(100.0, 84.0));
    let before = h.world.paths().unwrap().find(SMALL, from, to).unwrap();
    assert!(before.points().iter().any(|p| p.y < 56.0), "up through the gap: {:?}", before.points());
    // A tunnel through the wall near the floor.
    let t = h.world.terrain.as_mut().unwrap();
    for x in 68..84 {
        t.carve_circle(Vec2::new(x as f32, 82.0), 6.0, |_| {});
    }
    let after = h.world.paths().unwrap().find(SMALL, from, to).unwrap();
    assert!(after.points().iter().all(|p| p.y > 70.0), "straight through the tunnel: {:?}", after.points());
    assert!(after.cost() < before.cost() / 2.0, "{} against {}", after.cost(), before.cost());
    let (_, trail) = walk(&mut h, &after, from, 8.0, 1.0);
    let mut old = vec![from];
    old.extend_from_slice(before.points());
    picture(&h.world, "tunnel.png", &[(&old, CYAN), (&trail, YELLOW)], &[(from, GREEN), (to, RED)]);
}

#[test]
fn thirty_two_chasers_follow_one_flow_field_round_a_wall() {
    let mut h = Walkers::new(room());
    // The target behind the wall, below the gap; chasers spread over the left half.
    let target = Vec2::new(100.0, 84.0);
    let mut chasers = Vec::new();
    for i in 0..32 {
        let pos = Vec2::new(10.0 + (i % 8) as f32 * 7.0, 14.0 + (i / 8) as f32 * 9.0);
        chasers.push(h.actors.spawn(walker(pos, 8.0)).unwrap());
    }
    let mut trails: Vec<Vec<Vec2>> = chasers.iter().map(|&c| vec![h.actors.get(c).unwrap().pos]).collect();
    let mut arrived = 0;
    for _ in 0..400 {
        {
            let paths = h.world.paths().unwrap();
            let flow = paths.toward(SMALL, target).unwrap();
            for &c in &chasers {
                let a = h.actors.get_mut(c).unwrap();
                a.vel = flow.steer(a.pos, 1.0);
            }
        }
        h.step();
        for (n, &c) in chasers.iter().enumerate() {
            let a = h.actors.get(c).unwrap();
            assert!(!touches(&h.world, a.pos, 8.0), "chaser {n} in the rock at {}", a.pos);
            trails[n].push(a.pos);
        }
        arrived = chasers.iter().filter(|&&c| h.actors.get(c).unwrap().pos.distance(target) <= 2.0).count();
        if arrived == chasers.len() {
            break;
        }
    }
    assert_eq!(arrived, 32);
    // The target stood still and nothing changed: one field served every tick.
    assert_eq!(h.world.paths().unwrap().counts().1, 1);
    let trails: Vec<(&[Vec2], [u8; 3])> = trails.iter().map(|t| (t.as_slice(), YELLOW)).collect();
    picture(&h.world, "chasers.png", &trails, &[(target, RED)]);
}

#[test]
fn a_flow_field_follows_its_target_and_the_world() {
    let mut world = room();
    let at = Vec2::new(60.0, 84.0);
    let target = Vec2::new(100.0, 84.0);
    let cost = |world: &World, target: Vec2| world.paths().unwrap().toward(SMALL, target).unwrap().cost(at).unwrap();
    let first = cost(&world, target);
    // Agrees with a search.
    let path = world.paths().unwrap().find(SMALL, at, target).unwrap();
    assert!((first - path.cost()).abs() < 0.01, "{first} against {}", path.cost());
    // Within the same cell it is the same field; a cell further, a new one.
    assert_eq!(cost(&world, target + Vec2::new(1.0, 0.0)), first);
    assert_eq!(world.paths().unwrap().counts().1, 1);
    cost(&world, target + Vec2::new(4.0, 0.0));
    assert_eq!(world.paths().unwrap().counts().1, 2);
    // A tunnel through the wall makes it anew, and shorter.
    let t = world.terrain.as_mut().unwrap();
    for x in 68..84 {
        t.carve_circle(Vec2::new(x as f32, 82.0), 6.0, |_| {});
    }
    let through = cost(&world, target);
    assert!(through < first / 2.0, "{through} against {first}");
    // Four fields are kept at once; a fifth held at the same time is refused.
    let paths = world.paths().unwrap();
    let held: Vec<_> = (0..4).map(|i| paths.toward(SMALL, Vec2::new(20.0 + 12.0 * i as f32, 20.0)).unwrap()).collect();
    assert!(paths.toward(SMALL, Vec2::new(120.0, 20.0)).is_none());
    drop(held);
    assert!(paths.toward(SMALL, Vec2::new(120.0, 20.0)).is_some());
}

#[test]
fn a_flier_finds_a_path_through_a_cave() {
    let mut h = Walkers::new(cave());
    let (from, to) = (Vec2::new(16.0, 28.0), Vec2::new(144.0, 20.0));
    let path = h.world.paths().unwrap().find(SMALL, from, to).expect("a way through the cave");
    // Down the first shaft into the low room, and up the second.
    assert!(path.points().iter().any(|p| p.y >= 64.0), "{:?}", path.points());
    let (_, trail) = walk(&mut h, &path, from, 8.0, 1.5);
    assert!(trail.last().unwrap().distance(to) <= 2.0);
    // The big one does not fit the shafts.
    assert_eq!(h.world.paths().unwrap().find(BIG, from, to), None);
    picture(&h.world, "cave.png", &[(&trail, YELLOW)], &[(from, GREEN), (to, RED)]);
}

#[test]
fn no_walk_map_no_paths() {
    let mut world = World::new();
    world.create_terrain(64, 64, Vec2::ZERO, 10);
    assert!(world.paths().is_none());
    // A kind the map does not have, or a point outside it, finds nothing.
    let world = room();
    let paths = world.paths().unwrap();
    assert_eq!(paths.find(3, Vec2::new(20.0, 84.0), Vec2::new(40.0, 84.0)), None);
    assert_eq!(paths.find(SMALL, Vec2::new(-50.0, 84.0), Vec2::new(40.0, 84.0)), None);
    assert!(paths.toward(SMALL, Vec2::new(76.0, 20.0)).is_none(), "the target in the wall");
}

/// A chaser and a walker in Lua: one finds a path and follows it, the other heads for a
/// target by its flow field.
#[cfg(all(feature = "lua", feature = "debug-overlay"))]
#[test]
fn lua_finds_and_follows_paths() {
    use voidlith::engine::tuning::{VarValue, VarsView};
    const WALKER: &str = "local path = nil
    return {
        update = function(self)
            if path == nil then
                path = world.path(0, self.pos, vec2(140, 30))
                self.vars.found = path ~= nil and path.complete and #path > 1
            end
            if self:follow(path, 1) then self.vars.done = true end
        end,
    }";
    const CHASER: &str = "return {
        update = function(self)
            local next = world.toward(0, vec2(100, 84), self.pos)
            if next == nil then self.vel = vec2(0, 0) return end
            local d = next - self.pos
            local l = length(d)
            self.vel = if l > 1 then d / l else d
        end,
    }";
    let mut h = HeadlessGame::new(&config(), 1, Room::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.scripts.load_source("walker", WALKER).unwrap();
    h.engine.scripts.load_source("chaser", CHASER).unwrap();
    let walker_id = h.engine.ctx().spawn_scripted("walker", walker(Vec2::new(20.0, 84.0), 8.0)).unwrap();
    let chaser_id = h.engine.ctx().spawn_scripted("chaser", walker(Vec2::new(20.0, 20.0), 8.0)).unwrap();
    for _ in 0..300 {
        h.step();
    }
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let mut view = VarsView::default();
    h.engine.scripts.inspect(walker_id, &mut view);
    assert!(matches!(view.get("found"), Some(VarValue::Switch(true))), "{:?}", view.get("found"));
    assert!(matches!(view.get("done"), Some(VarValue::Switch(true))), "{:?}", view.get("done"));
    let (w, c) = (h.engine.actors.get(walker_id).unwrap(), h.engine.actors.get(chaser_id).unwrap());
    assert!(w.pos.distance(Vec2::new(140.0, 30.0)) <= 2.0 && w.vel == Vec2::ZERO, "{} {}", w.pos, w.vel);
    assert!(c.pos.distance(Vec2::new(100.0, 84.0)) <= 2.0, "{}", c.pos);
}

/// A rewind puts the world back, and the paths with it: the flow field found after a
/// rewind across a dig is the one found before the dig.
#[test]
fn paths_after_a_rewind_are_the_paths_of_the_world_restored() {
    let mut h = HeadlessGame::new(&config(), 1, Room::init).unwrap();
    let (from, to) = (Vec2::new(60.0, 84.0), Vec2::new(100.0, 84.0));
    h.step();
    let before = h.engine.world.paths().unwrap().find(SMALL, from, to).unwrap();
    let flow_before = h.engine.world.paths().unwrap().toward(SMALL, to).unwrap().cost(from);
    let snap = h.engine.snapshot();
    let t = h.engine.world.terrain.as_mut().unwrap();
    for x in 68..84 {
        t.carve_circle(Vec2::new(x as f32, 82.0), 6.0, |_| {});
    }
    h.step();
    assert_ne!(h.engine.world.paths().unwrap().find(SMALL, from, to), Some(before));
    assert!(h.engine.world.paths().unwrap().toward(SMALL, to).unwrap().cost(from) < flow_before);
    h.engine.restore(&snap).unwrap();
    assert_eq!(h.engine.world.paths().unwrap().find(SMALL, from, to), Some(before));
    assert_eq!(h.engine.world.paths().unwrap().toward(SMALL, to).unwrap().cost(from), flow_before);
}

/// The cost of a search and of a flow field in a cave of 640 by 360 with pillars (SPEC 19.5):
/// `cargo test --release --test paths -- --nocapture cheap`.
#[test]
fn a_search_and_a_flow_field_are_cheap() {
    let mut world = World::new();
    world.create_terrain(640, 360, Vec2::ZERO, 10).generate_materials(|x, y| {
        let wall = x < 8 || y < 8 || x >= 632 || y >= 352;
        // Walls every 80 pixels, open at the top and bottom by turns: a winding way.
        let baffle = x % 80 >= 70 && x % 80 < 78 && if (x / 80) % 2 == 0 { y > 40 } else { y < 320 };
        (wall || baffle).then_some((ROCK, Material::Rock))
    });
    world.enable_walk_map(&KINDS);
    let (from, to) = (Vec2::new(30.0, 340.0), Vec2::new(610.0, 340.0));
    let time = |n: u32, f: &mut dyn FnMut()| {
        let mut times = Vec::new();
        for batch in 0..6 {
            let t = std::time::Instant::now();
            for _ in 0..n {
                f();
            }
            if batch > 0 {
                times.push(t.elapsed().as_secs_f64() / n as f64 * 1e6);
            }
        }
        times.sort_by(f64::total_cmp);
        times[2]
    };
    let r = &world;
    let path = r.paths().unwrap().find(SMALL, from, to).unwrap();
    let search = time(20, &mut || {
        let _ = r.paths().unwrap().find(SMALL, from, to);
    });
    // A short one: round one baffle, some 100 pixels.
    let (near_from, near_to) = (Vec2::new(120.0, 200.0), Vec2::new(200.0, 200.0));
    let near = r.paths().unwrap().find(SMALL, near_from, near_to).unwrap();
    let short = time(200, &mut || {
        let _ = r.paths().unwrap().find(SMALL, near_from, near_to);
    });
    // A field made anew each time: eight targets in turn, more than the four kept.
    let mut i = 0;
    let refresh = time(20, &mut || {
        i += 1;
        let _ = r.paths().unwrap().toward(SMALL, Vec2::new(200.0 + (i % 8) as f32 * 4.0, 200.0));
    });
    assert!(r.paths().unwrap().counts().1 >= 100);
    // A field found made, as each chaser in Lua asks for it every tick.
    let mut n = 0.0;
    let cached = time(200, &mut || {
        n += 1.0;
        let _ = r.paths().unwrap().toward(SMALL, Vec2::new(200.0, 200.0)).unwrap().next(Vec2::new(150.0 + n % 20.0, 180.0));
    });
    let paths = r.paths().unwrap();
    let flow = paths.toward(SMALL, Vec2::new(300.0, 200.0)).unwrap();
    let mut n = 0.0;
    let step = time(200, &mut || {
        n += 1.0;
        let _ = flow.next(Vec2::new(200.0 + n % 50.0, 180.0));
    });
    eprintln!(
        "paths: a search across the cave ({} waypoints, cost {:.0}) {search:.0} us; round one baffle (cost {:.0}) {short:.1} us; a flow field of {} by {} cells made {refresh:.0} us, found made and read {cached:.2} us; a chaser's step {step:.2} us",
        path.points().len(),
        path.cost(),
        near.cost(),
        2 * FLOW_RADIUS + 1,
        2 * FLOW_RADIUS + 1
    );
    assert!(search < 20_000.0 && refresh < 20_000.0, "{search} {refresh}");
}
