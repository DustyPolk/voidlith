//! What a frame shows of Foresight's film (SPEC.md section 6): the final picture
//! of a real game, driven through the headless runner.
//!
//! - The look: what the film changed is drawn as the real world will be once the action is
//!   committed, over a cold present, with a bar that fills; also with the camera between
//!   two pixels, with a palette, and with a palette of the present's own.
//! - The game's own palette masks and regions keep their pixels through a film.
//! - Nothing is left behind: the picture after a film is the picture of a game that asked
//!   for none, each showing draws the same pictures, and a frame uploads what changed.
//! - A new showing is drawn with what its action and the live game changed: material looks,
//!   a back wall, Moving Solids, tile animations, and tiles placed out of view.

#![cfg(feature = "foresight")]

use voidlith::engine::foresight::{End, Playback, Tuning};
use voidlith::gfx::palette_regions::PaletteId;
use voidlith::gfx::{GrassLook, LayerCfg, MeadowId};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::{Meadow, MeadowPlan};
use voidlith::world::materials::MaterialDef;
use voidlith::world::tilemap::{LayerDesc, TileAnimation, TileFrame, encode_cell};

const ROCK: [u8; 4] = [96, 84, 74, 255];

/// What the game paints over a part of the view in every frame.
#[derive(Copy, Clone, PartialEq)]
enum Painted {
    Nothing,
    /// A palette mask over `PAINTED`, in the palette `REDS`.
    Mask,
    /// A palette region over `PAINTED`, in the palette `REDS`.
    Region,
}

/// Holds the world in the ticks of `hold`, asking in each for a film of `action` at the aim
/// of that tick: the last of `aims` whose tick has come.
#[derive(Clone)]
struct Seer {
    hold: std::ops::Range<u64>,
    action: fn(&mut World, &IVec2, &Tuning),
    aims: Vec<(u64, IVec2)>,
    play: Playback,
    /// Asks for films. A game that does not holds the world all the same.
    films: bool,
    /// Commits the action at its last aim when the hold ends. False cancels.
    commit: bool,
    camera: Vec2,
    /// Sets the palette `COLOURS`, and the slots `COLD` and `REDS`.
    palettes: bool,
    painted: Painted,
    /// `Settings::dither_hold`: above 0 the quantizer keeps each pixel's choice of colour.
    dither_hold: f32,
    /// Adds `BLINKER`, a tile whose animation shows its left half, then its right.
    blinker: bool,
    /// Grows tall grass along the floor, under the sand the wall holds back and beside it.
    meadow: bool,
    /// The meadow of `meadow`, which `game` adds.
    grass: Option<MeadowId>,
}

impl Seer {
    fn new(hold: std::ops::Range<u64>, action: fn(&mut World, &IVec2, &Tuning), aim: IVec2, play: Playback) -> Seer {
        Seer { hold, action, aims: vec![(0, aim)], play, films: true, commit: false, camera: Vec2::new(160.0, 90.0), palettes: false, painted: Painted::Nothing, dither_hold: 0.0, blinker: false, meadow: false, grass: None }
    }
}

impl Game for Seer {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        let aim = self.aims.iter().rev().find(|(from, _)| *from <= tick).expect("an aim from tick 0").1;
        if self.hold.contains(&tick) {
            ctx.time.pause_world(true);
            if self.films {
                ctx.foresee(self.action, aim, self.play);
            }
        } else if tick == self.hold.end {
            if self.commit {
                ctx.commit_foresight(self.action, aim);
            }
            ctx.time.pause_world(false);
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(self.camera);
        let (min, size) = (PAINTED.0.as_vec2(), PAINTED.1.as_vec2());
        match self.painted {
            Painted::Nothing => {}
            Painted::Mask => drop(f.palette_mask(Sprite::WHITE, min, REDS).scale(size.x, size.y)),
            Painted::Region => drop(f.palette_rect(min, min + size, REDS)),
        }
        if let Some(grass) = self.grass {
            f.grass(grass, GrassLook::default());
        }
    }
}

fn config() -> Config {
    let mut cfg = Config::new("foresight picture");
    cfg.gfx = GfxConfig { virtual_size: (W as u32, H as u32), guard: 8, max_sprites: 8192, max_particles: 4096, ..Default::default() };
    cfg
}

/// A film that plays once to its end and stays there, with no wait for the aim to rest.
fn once(ticks: u32, speed: u32) -> Playback {
    playback(ticks, speed, 0, End::Stay)
}

/// A playback with each part given: the film's length and speed, the aim's rest, and what
/// the film does at its last frame.
fn playback(ticks: u32, speed: u32, rest: u32, end: End) -> Playback {
    let mut play = Playback::ticks(ticks);
    (play.speed, play.rest, play.end) = (speed, rest, end);
    play
}

/// The view, in pixels.
const W: i32 = 320;
const H: i32 = 180;

const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];

/// The game's palette in the tests that set one, the palette of the held present in those
/// that name one, and the palette the game paints `PAINTED` with. No colour is in two.
const COLOURS: [u32; 11] = [0x000000, 0x202028, 0x60544a, 0x8a7a72, 0xdcbe6e, 0x286edc, 0xb0c0e0, 0x505a7a, 0x9098b0, 0xf0f0f0, 0xc83c28];
const COLD: PaletteId = PaletteId(1);
const COLD_COLOURS: [u32; 4] = [0x0a0a12, 0x232540, 0x34385a, 0x6a7090];
const REDS: PaletteId = PaletteId(2);
const RED_COLOURS: [u32; 3] = [0x400000, 0xc00000, 0xff6060];
/// What the game paints: the corner and the size of a rectangle of the world, over the wall
/// and the sand.
const PAINTED: (IVec2, IVec2) = (IVec2::new(90, 100), IVec2::new(40, 44));

/// The y-sorted layer of `Seer::meadow`, in front of the terrain's.
const GRASS_LAYER: u8 = 11;

/// Where the tile of `Seer::blinker` is: in the open, far from what a blast reaches.
const BLINKER: IVec2 = IVec2::new(16, 96);

/// A wall that holds sand, and the stems of two blocks that hang from the top edge.
const WALL: IVec2 = IVec2::new(104, 130);
const STEM: IVec2 = IVec2::new(215, 30);
const SMALL_STEM: IVec2 = IVec2::new(42, 20);

/// A floor of rock with two walls and sand between them, a basin of water, two blocks that
/// hang by stems (Fragment detection is on), and a tile map of four tiles. Nothing in it moves
/// by itself.
fn yard(ctx: &mut Ctx) {
    let t = ctx.world.create_terrain(320, 200, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 150..) => Some((ROCK, Material::Rock)),
        (62..70, 110..150) | (100..108, 110..150) => Some((ROCK, Material::Rock)),
        (70..100, 112..150) => Some((SAND, Material::Sand)),
        (240..244, 130..150) | (296..300, 130..150) => Some((ROCK, Material::Rock)),
        (244..296, 136..150) => Some((WATER, Material::Water)),
        (212..218, 0..60) | (200..230, 60..80) => Some((ROCK, Material::Rock)),
        (40..44, 0..40) | (30..54, 40..52) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    t.set_fragments(Some(Default::default()));
    let tile = ctx.gfx.sprite_from_rgba(8, 8, &[[200u8, 60, 40, 255]; 64].concat(), (0, 0));
    let cells = vec![encode_cell(Some(tile), 0, true); 4];
    ctx.world.add_tilemap(Vec2::new(144.0, 100.0), (4, 1), (8, 8), vec![LayerDesc { name: "shelf".into(), layer: 12, cells, ..Default::default() }], vec![]);
}

fn game(seer: Seer) -> HeadlessGame<Seer> {
    HeadlessGame::new(&config(), 1, move |ctx| {
        ctx.gfx.settings = Settings::pixel_art();
        yard(ctx);
        ctx.gfx.settings.dither_hold = seer.dither_hold;
        if seer.blinker {
            let half = |left: bool| (0..64).flat_map(|i| if (i % 8 < 4) == left { [240u8, 240, 240, 255] } else { [0; 4] }).collect::<Vec<u8>>();
            let (left, right) = (ctx.gfx.sprite_from_rgba(8, 8, &half(true), (0, 0)), ctx.gfx.sprite_from_rgba(8, 8, &half(false), (0, 0)));
            let map = ctx.world.add_tilemap(BLINKER.as_vec2(), (1, 1), (8, 8), vec![LayerDesc { name: "blinker".into(), layer: 12, cells: vec![encode_cell(Some(left), 0, false)], ..Default::default() }], vec![]);
            let frame = |sprite| TileFrame { sprite, ms: 100, solid: false };
            ctx.world.animate_tiles(map, &[TileAnimation { tile: left, frames: vec![frame(left), frame(right)] }]);
        }
        if seer.palettes {
            ctx.gfx.set_palette(Some(Palette::from_hex(&COLOURS)));
            ctx.gfx.set_palette_slot(COLD, Palette::from_hex(&COLD_COLOURS)).unwrap();
            ctx.gfx.set_palette_slot(REDS, Palette::from_hex(&RED_COLOURS)).unwrap();
        }
        let grass = seer.meadow.then(|| {
            ctx.gfx.set_layer(GRASS_LAYER, LayerCfg { y_sort: true, ..Default::default() });
            let tuft = ctx.gfx.sprite_from_rows(&["GGG"; 6], &[('G', 0x20c020)], (1, 6));
            let plan = MeadowPlan::new(1, IVec2::ZERO, UVec2::new(320, 200)).spacing(UVec2::new(2, 2)).density(1.0).footing(0);
            let meadow = Meadow::bake(&plan, |x, y| if (146..150).contains(&y) && (10..60).contains(&x) || (108..150).contains(&x) && (146..150).contains(&y) { [0, 200, 0, 255] } else { [0, 0, 0, 255] }).unwrap();
            ctx.gfx.add_meadow(&meadow, GRASS_LAYER, &[tuft]).unwrap()
        });
        Seer { grass, ..seer.clone() }
    })
    .unwrap()
}

/// The final picture of the frame just drawn: the view, RGBA, row by row.
fn picture(h: &HeadlessGame<Seer>) -> Vec<u8> {
    h.engine.renderer.read_final().2
}

fn colour(picture: &[u8], x: i32, y: i32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [picture[i], picture[i + 1], picture[i + 2]]
}

fn hex(c: [u8; 3]) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

/// Every pixel of the view.
fn view() -> impl Iterator<Item = (i32, i32)> {
    (0..H).flat_map(|y| (0..W).map(move |x| (x, y)))
}

/// A blast at the aim.
fn blast(world: &mut World, aim: &IVec2, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), 9.0, 140, |_| {});
    }
}

/// The blast, and with the aim at the stem the tile map's first two tiles taken away.
fn blast_and_take_tiles(world: &mut World, aim: &IVec2, tuning: &Tuning) {
    blast(world, aim, tuning);
    if let Some(map) = world.tilemaps.first_mut().filter(|_| *aim == STEM) {
        for tx in 0..2 {
            map.set_cell(0, tx, 0, 0);
        }
    }
}

fn pixels_that_differ(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a != b).count()
}

/// The final picture of each of the first `frames` frames.
fn pictures(seer: &Seer, frames: usize) -> Vec<Vec<u8>> {
    let mut h = game(seer.clone());
    (0..frames)
        .map(|_| {
            h.step();
            picture(&h)
        })
        .collect()
}

/// The picture of the first frame that shows the film at future tick `tick`, for each of
/// the next `showings` showings.
fn film_frames(h: &mut HeadlessGame<Seer>, tick: u32, showings: usize) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut there = false;
    for _ in 0..2000 {
        h.step();
        let now = h.engine.foresight_film().is_some_and(|film| film.shown && film.tick == tick);
        if now && !there {
            frames.push(picture(h));
            if frames.len() == showings {
                return frames;
            }
        }
        there = now;
    }
    panic!("the film reached tick {tick} {} times, not {showings}", frames.len());
}

/// The pixels of the view, seen from `corner`, that a film changed, as SPEC 6 says it: where
/// the film's terrain holds another material than the present's, but for one that is gone
/// and for gas; the pixels in the air; the Fragments and Moving Solids the present does not
/// have there; and the tile cells that hold another tile.
fn changed(present: &World, film: &World, corner: IVec2) -> Vec<bool> {
    let mut set = vec![false; (W * H) as usize];
    let mut put = |world: IVec2| {
        let at = world - corner;
        if (0..W).contains(&at.x) && (0..H).contains(&at.y) {
            set[(at.y * W + at.x) as usize] = true;
        }
    };
    let (now, then) = (present.terrain.as_ref().unwrap(), film.terrain.as_ref().unwrap());
    for y in 0..200 {
        for x in 0..320 {
            let material = then.material_at(x, y);
            if material.is_some() && material != now.material_at(x, y) && !then.gas_at(x, y) {
                put(IVec2::new(x, y));
            }
        }
    }
    for flying in then.flying() {
        put(flying.pos.floor().as_ivec2());
    }
    for (id, solid) in film.solids.iter() {
        if present.solids.get(id).is_none_or(|now| now.pos != solid.pos) {
            for (pixel, _) in film.solids.pixels(id) {
                put(solid.pos + pixel.as_ivec2());
            }
        }
    }
    for tx in 0..4 {
        if film.tilemaps[0].cell(0, tx, 0) != present.tilemaps[0].cell(0, tx, 0) {
            for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
                put(IVec2::new(144 + tx * 8 + x, 100 + y));
            }
        }
    }
    set
}

/// A set of pixels with the four beside each.
fn widened(set: &[bool]) -> Vec<bool> {
    let has = |x: i32, y: i32| (0..W).contains(&x) && (0..H).contains(&y) && set[(y * W + x) as usize];
    view().map(|(x, y)| has(x, y) || has(x - 1, y) || has(x + 1, y) || has(x, y - 1) || has(x, y + 1)).collect()
}

/// The bar that says how far the film has played: its ground, in the view.
fn in_bar(x: i32, y: i32) -> bool {
    (80..223).contains(&x) && (165..174).contains(&y)
}

/// The cold tint is a blue-grey: no pixel of it has more red or green than blue.
fn is_cold(c: [u8; 3]) -> bool {
    c[2] >= c[0] && c[2] >= c[1]
}

/// What a film's frame is made of, for the tests of the look.
struct Filmed {
    /// The frame that shows the film at its last tick.
    film: Vec<u8>,
    /// A frame of the same hold before the film is shown.
    resting: Vec<u8>,
    /// The frame of a game that committed the same action with no film, when its world had
    /// moved as many ticks as the film has: the film's world, real.
    real: Vec<u8>,
    /// The pixels the film changed, and those with the four beside each.
    changed: Vec<bool>,
    near: Vec<bool>,
    /// The pixels that hold terrain in the present and none in the film's world.
    gone: Vec<bool>,
}

/// Films `ticks` future ticks of `seer`'s action, which the film shows once its aim has
/// rested four ticks, and commits it in a twin game that asks for no film.
fn filmed(seer: &Seer, ticks: u32) -> Filmed {
    let corner = (seer.camera - Vec2::new(W as f32, H as f32) * 0.5).floor().as_ivec2();
    let terrain_hash = |world: &World| {
        let mut hash = voidlith::sim::StateHash::new();
        world.terrain.as_ref().unwrap().hash_into(&mut hash);
        hash.finish()
    };
    let mut with = seer.clone();
    (with.play.ticks, with.play.rest) = (ticks, 4);
    let mut h = game(with.clone());
    while h.engine.sim.time.tick < with.hold.start + 3 {
        h.step();
    }
    assert!(h.engine.foresight_film().is_none(), "the aim rests");
    let resting = picture(&h);
    let film = film_frames(&mut h, ticks, 1).remove(0);
    let (present, future) = (&h.engine.sim.world, h.engine.foresight_film().unwrap().world);
    let changed = changed(present, future, corner);
    let (now, then) = (present.terrain.as_ref().unwrap(), future.terrain.as_ref().unwrap());
    let gone = view().map(|(x, y)| now.material_at(x + corner.x, y + corner.y).is_some() && then.material_at(x + corner.x, y + corner.y).is_none()).collect();
    let (held_at, filmed) = (h.engine.sim.time.world_ticks(), terrain_hash(future));

    let mut twin = game(Seer { films: false, commit: true, ..with });
    while twin.engine.sim.time.world_ticks() < held_at + ticks as u64 {
        twin.step();
    }
    assert_eq!(terrain_hash(&twin.engine.sim.world), filmed, "the real world is the film's last frame");
    Filmed { film, resting, real: picture(&twin), near: widened(&changed), changed, gone }
}

/// The look, for a game with no palette: what the film changed is in the picture as the
/// real world will be, and everything else is the present, cold.
fn assert_the_look(camera: Vec2) {
    // The film ends with the block in flight as a Fragment, the tiles gone and pixels in the air.
    assert_the_look_of(&filmed(&Seer { camera, ..Seer::new(10..60, blast_and_take_tiles, STEM, once(18, 3)) }, 18), 700);
    // The wall is open and sand has run out over the floor: changed pixels lie on rock.
    assert_the_look_of(&filmed(&Seer { camera, ..Seer::new(10..60, blast, WALL, once(60, 3)) }, 60), 50);
}

fn assert_the_look_of(f: &Filmed, at_least: usize) {
    let count = |set: &[bool]| set.iter().filter(|&&on| on).count();
    assert!(count(&f.changed) > at_least, "the film changed {} pixels of the view", count(&f.changed));
    let (mut future, mut warm, mut present, mut as_before) = (0, 0, 0, 0);
    for (i, (x, y)) in view().enumerate().filter(|&(_, (x, y))| !in_bar(x, y)) {
        let (film, real) = (colour(&f.film, x, y), colour(&f.real, x, y));
        if f.changed[i] {
            assert_eq!(film, real, "({x}, {y}): a pixel the film changed is the real world's to come");
            future += 1;
            warm += usize::from(!is_cold(film));
        } else if !f.near[i] {
            assert!(is_cold(film), "({x}, {y}): a pixel the film did not change is cold, not {film:?}");
            present += 1;
            as_before += usize::from(film == colour(&f.resting, x, y));
        } else {
            assert!(film == real || is_cold(film), "({x}, {y}): beside a change, a pixel is the real world's or cold, not {film:?}");
        }
    }
    assert!(warm > at_least * 3 / 4, "{warm} of the {future} changed pixels are in the rock's and the sand's own colours");
    // All but what is gone, and the water, which moves with the film's clock.
    assert!(as_before > 50_000, "{as_before} of the {present} pixels of the present are as they were before the film was shown");
    let gone = view().enumerate().filter(|&(i, (x, y))| f.gone[i] && !f.near[i] && !in_bar(x, y)).inspect(|&(_, (x, y))| assert!(is_cold(colour(&f.film, x, y)))).count();
    assert!(gone > 50, "{gone} pixels of the present are gone in the film, and show cold what is behind them");
    for (x, y) in view() {
        let resting = colour(&f.resting, x, y);
        assert!(is_cold(resting), "({x}, {y}): the held present is cold before the film is shown, not {resting:?}");
    }
    assert!(view().filter(|&(x, y)| !is_cold(colour(&f.real, x, y))).count() > 10_000, "the real world is not cold");
}

#[test]
fn a_film_shows_what_it_changes_over_a_cold_present() {
    assert_the_look(Vec2::new(160.0, 90.0));
}

#[test]
fn a_film_is_drawn_on_whole_pixels_with_the_camera_between_two() {
    assert_the_look(Vec2::new(163.4, 97.7));
}

/// Tall grass is the game's, recorded in each frame and in no world (SPEC 6): a film's frame
/// draws the present's grass, cold where the film changed nothing and, over what the film
/// changed, as the real frame to come has it.
#[test]
fn a_film_draws_the_grass_of_the_present() {
    let seer = Seer::new(10..60, blast, WALL, once(60, 3));
    let (bare, grown) = (filmed(&seer, 60), filmed(&Seer { meadow: true, ..seer }, 60));
    assert_the_look_of(&grown, 50);
    let (mut cold, mut over_a_change) = (0, 0);
    for (i, (x, y)) in view().enumerate().filter(|&(_, (x, y))| !in_bar(x, y)) {
        let film = colour(&grown.film, x, y);
        if film == colour(&bare.film, x, y) {
            continue;
        }
        if grown.changed[i] {
            over_a_change += 1;
        } else if !grown.near[i] {
            assert_eq!(film, colour(&grown.resting, x, y), "({x}, {y}): grass the film did not reach is the held present's");
            cold += 1;
        }
    }
    assert!(cold > 200 && over_a_change > 10, "grass shows in {cold} pixels of the cold present and over {over_a_change} pixels the film changed");
}

/// The colours of the pixels of `picture` that `which` picks.
fn colours(picture: &[u8], which: impl Fn(usize, i32, i32) -> bool) -> std::collections::BTreeSet<u32> {
    view().enumerate().filter(|&(i, (x, y))| which(i, x, y)).map(|(_, (x, y))| hex(colour(picture, x, y))).collect()
}

fn on(palette: &[u32], colours: &std::collections::BTreeSet<u32>) -> bool {
    colours.iter().all(|c| palette.contains(c))
}

#[test]
fn with_a_palette_every_colour_of_a_film_is_on_it() {
    let seer = Seer { palettes: true, ..Seer::new(10..60, blast_and_take_tiles, STEM, once(18, 3)) };
    let f = filmed(&seer, 18);
    for (name, frame) in [("the held present", &f.resting), ("the film", &f.film), ("the real world", &f.real)] {
        let all = colours(frame, |_, _, _| true);
        assert!(on(&COLOURS, &all), "{name} has colours that are not the palette's: {:x?}", all.iter().filter(|c| !COLOURS.contains(c)).collect::<Vec<_>>());
    }
    assert_ne!(colours(&f.resting, |_, _, _| true), colours(&f.real, |_, _, _| true), "the held present has other colours of the palette than the real world");
    for (x, y) in view().enumerate().filter(|&(i, (x, y))| f.changed[i] && !in_bar(x, y)).map(|(_, at)| at) {
        assert_eq!(colour(&f.film, x, y), colour(&f.real, x, y), "({x}, {y}): a pixel the film changed is the real world's to come");
    }
    // The bar: the palette's darkest and lightest.
    assert_eq!(colours(&f.film, |_, x, y| in_bar(x, y)), [0x000000, 0xf0f0f0].into());
}

#[test]
fn the_held_present_is_drawn_in_the_palette_the_game_names_for_it() {
    let mut seer = Seer { palettes: true, ..Seer::new(10..60, blast_and_take_tiles, STEM, once(18, 3)) };
    seer.play.present = Some(COLD);
    let f = filmed(&seer, 18);
    let resting = colours(&f.resting, |_, _, _| true);
    assert!(on(&COLD_COLOURS, &resting) && resting.len() > 1, "the held present is in its own palette: {resting:x?}");
    let present = colours(&f.film, |i, x, y| !f.near[i] && !in_bar(x, y));
    assert!(on(&COLD_COLOURS, &present), "what the film did not change is in the present's palette: {present:x?}");
    let future = colours(&f.film, |i, x, y| f.changed[i] && !in_bar(x, y));
    assert!(on(&COLOURS, &future) && future.len() > 1, "what the film changed is in the game's palette: {future:x?}");
    for (x, y) in view().enumerate().filter(|&(i, (x, y))| f.changed[i] && !in_bar(x, y)).map(|(_, at)| at) {
        assert_eq!(colour(&f.film, x, y), colour(&f.real, x, y), "({x}, {y}): a pixel the film changed is the real world's to come");
    }
    assert_eq!(colours(&f.film, |_, x, y| in_bar(x, y)), [0x000000, 0xf0f0f0].into(), "the bar is in the game's palette");

    // A slot that holds no palette is no palette: the cold tint, on the game's palette.
    seer.play.present = Some(PaletteId(5));
    let f = filmed(&seer, 18);
    let resting = colours(&f.resting, |_, _, _| true);
    assert!(on(&COLOURS, &resting) && resting.len() > 1, "{resting:x?}");
}

/// The game's own palette mask, and its palette region, keep their pixels through a film:
/// in the hold, while the film is shown, and after it.
#[test]
fn a_palette_mask_and_a_palette_region_of_the_game_survive_a_film() {
    let painted = |x: i32, y: i32| (PAINTED.0.x..PAINTED.0.x + PAINTED.1.x).contains(&x) && (PAINTED.0.y..PAINTED.0.y + PAINTED.1.y).contains(&y);
    for (how, present) in [(Painted::Mask, None), (Painted::Mask, Some(COLD)), (Painted::Region, None), (Painted::Region, Some(COLD))] {
        let mut seer = Seer { palettes: true, painted: how, ..Seer::new(10..60, blast, WALL, once(30, 3)) };
        seer.play.present = present;
        let f = filmed(&seer, 30);
        let changed = view().enumerate().filter(|&(i, (x, y))| f.changed[i] && painted(x, y)).count();
        assert!(changed > 20, "the film changes {changed} of the pixels the game painted");
        for (name, frame) in [("in the hold", &f.resting), ("in the film", &f.film), ("after the commit", &f.real)] {
            let (inside, outside) = (colours(frame, |_, x, y| painted(x, y)), colours(frame, |_, x, y| !painted(x, y)));
            assert!(on(&RED_COLOURS, &inside) && inside.len() > 1, "{name}: what the game painted is in the palette it painted with: {inside:x?}");
            assert!(!outside.iter().any(|c| RED_COLOURS.contains(c)), "{name}: and nothing else is");
        }
        // The game's palette there is the game's alone: the film leaves the pixels it did
        // not change as they were with no film, in a hold of a game that asks for none.
        let plain = pictures(&Seer { films: false, ..seer.clone() }, 20).remove(19);
        for (i, (x, y)) in view().enumerate().filter(|&(_, (x, y))| painted(x, y)) {
            assert_eq!(colour(&f.resting, x, y), colour(&plain, x, y), "({x}, {y}): a painted pixel in the hold");
            if !f.near[i] && !f.gone[i] {
                assert_eq!(colour(&f.film, x, y), colour(&plain, x, y), "({x}, {y}): a painted pixel the film did not change");
            }
        }
    }
}

#[test]
fn the_bar_fills_as_the_film_plays() {
    let mut h = game(Seer::new(10..200, blast, WALL, playback(60, 3, 2, End::Loop { hold: 3, gap: 4 })));
    // The track is 120 pixels long, three rows high, from (100, 168) in the view.
    let filled = |picture: &[u8]| (100..220).take_while(|&x| (168..171).all(|y| colour(picture, x, y) == [255, 255, 255])).count();
    let mut seen = Vec::new();
    while h.engine.sim.time.tick < 80 {
        h.step();
        let frame = picture(&h);
        match h.engine.foresight_film().filter(|film| film.shown) {
            Some(film) => {
                assert_eq!(filled(&frame), (120 * film.tick / film.ticks) as usize, "at future tick {} of {}", film.tick, film.ticks);
                assert_eq!(colour(&frame, 81, 166), [0, 0, 0], "the bar's ground");
                seen.push(film.tick);
            }
            None => assert!(view().filter(|&(x, y)| in_bar(x, y)).all(|(x, y)| colour(&frame, x, y) != [255, 255, 255]), "no bar while no film is shown"),
        }
    }
    assert!(seen.contains(&3) && seen.contains(&60) && seen.iter().filter(|&&tick| tick == 3).count() >= 2, "two showings were seen from their first frame: {seen:?}");
}

/// Two games that differ only in asking for films draw the same picture in every frame
/// outside the hold: a film leaves nothing behind in what the graphics card holds of the
/// world, terrain, tile cells and Moving Solids included.
#[test]
fn ending_a_film_puts_the_usual_picture_back() {
    let mut ends = Vec::new();
    for commit in [false, true] {
        let with = Seer { commit, ..Seer::new(10..40, blast_and_take_tiles, STEM, once(18, 3)) };
        let without = Seer { films: false, ..with.clone() };
        let (with, without) = (pictures(&with, 80), pictures(&without, 80));
        assert!(pixels_that_differ(&with[35], &without[35]) > 5_000, "the film's picture is another than the present's");
        for frame in (0..10).chain(41..80) {
            assert_eq!(pixels_that_differ(&with[frame], &without[frame]), 0, "frame {frame}, commit {commit}: the picture is the one of a game that asked for no film");
        }
        ends.push(with[79].clone());
    }
    assert!(pixels_that_differ(&ends[0], &ends[1]) > 500, "the committed blast shows in the picture, and the cancelled one does not");
}

/// Each showing is drawn from the world it shows: nothing of the showing before is left in
/// its terrain, its tile cells or the shapes of its Fragments.
#[test]
fn a_film_shown_again_draws_the_same_pictures() {
    // The film loops: three showings, with the present between them.
    let looped = playback(18, 3, 0, End::Loop { hold: 3, gap: 4 });
    let mut h = game(Seer::new(10..2000, blast_and_take_tiles, STEM, looped));
    let showings = film_frames(&mut h, 18, 3);
    for (n, again) in showings.iter().enumerate().skip(1) {
        assert_eq!(pixels_that_differ(&showings[0], again), 0, "showing {n} ends on the picture the first ended on");
    }

    // The film of an aim is the same whatever aim was filmed before it. Each aim's film has
    // one Fragment in flight at its sixth tick, of another shape, and only the stem's takes
    // tiles away.
    let alone = |aim: IVec2| film_frames(&mut game(Seer::new(10..2000, blast_and_take_tiles, aim, once(18, 3))), 6, 1).remove(0);
    let (stem, small) = (alone(STEM), alone(SMALL_STEM));
    assert!(pixels_that_differ(&stem, &small) > 500, "the two aims have different films");
    let mut seer = Seer::new(10..2000, blast_and_take_tiles, STEM, once(18, 3));
    seer.aims = vec![(0, STEM), (60, SMALL_STEM), (120, STEM)];
    let mut h = game(seer);
    for (n, expected) in [&stem, &small, &stem].into_iter().enumerate() {
        let frame = film_frames(&mut h, 6, 1).remove(0);
        assert_eq!(h.engine.foresight_film().unwrap().world.solids.len(), 1, "aim {n} has a Fragment in flight");
        assert_eq!(pixels_that_differ(&frame, expected), 0, "aim {n}: the film is the one a game shows that aimed nowhere else");
    }
}

#[test]
fn a_film_uploads_only_what_changed() {
    let looped = playback(60, 3, 0, End::Loop { hold: 3, gap: 4 });
    let mut h = game(Seer::new(10..200, blast, WALL, looped));
    let whole = 320 * 200;
    let (mut starts, mut first_frames, mut worst) = (0, 0, 0);
    while h.engine.sim.time.tick < 200 {
        h.step();
        let stats = h.engine.foresight_stats();
        let Some(film) = h.engine.foresight_film().filter(|film| film.shown) else {
            assert!(h.engine.sim.time.tick < 5 || h.engine.sim.world.terrain.as_ref().unwrap().last_upload() == 0, "the present is drawn with nothing to upload");
            continue;
        };
        // Past the first showing, whose first frame makes the film's copy on the graphics card.
        if stats.starts > 1 {
            worst = worst.max(film.world.terrain.as_ref().unwrap().last_upload());
            first_frames += usize::from(stats.starts != starts);
        }
        starts = stats.starts;
    }
    assert!(first_frames >= 2, "the film was shown again {first_frames} times");
    assert!(worst > 0 && worst < whole / 4, "a frame of a film uploads at most {worst} of the terrain's {whole} pixels");
    for _ in 0..3 {
        h.step();
        assert_eq!(h.engine.sim.world.terrain.as_ref().unwrap().last_upload(), 0, "the frame after the film uploads nothing");
    }
}

/// The present shown between two showings of a looping film is the present: nothing of the
/// film's world, its tile cells among it, is in the frame.
#[test]
fn the_present_between_two_showings_is_the_held_present() {
    let mut h = game(Seer::new(10..200, blast_and_take_tiles, STEM, playback(18, 3, 2, End::Loop { hold: 3, gap: 4 })));
    while h.engine.sim.time.tick < 12 {
        h.step();
    }
    assert!(h.engine.foresight_film().is_none(), "the aim rests");
    let resting = picture(&h);
    let (mut shown, mut between) = (0, 0);
    while h.engine.sim.time.tick < 100 {
        h.step();
        match h.engine.foresight_film() {
            Some(film) if film.shown => shown += 1,
            Some(_) => {
                assert_eq!(pixels_that_differ(&picture(&h), &resting), 0, "tick {}: the frame between two showings is the held present", h.engine.sim.time.tick);
                between += 1;
            }
            None => {}
        }
    }
    assert!(shown > 20 && between >= 8, "{shown} frames showed the film and {between} the present between two showings");
}

/// A film's frame draws an animated tile in the frame of its animation that the film's world
/// is at, which is the one the real world will be at, not the held present's.
#[test]
fn an_animated_tile_in_a_film_is_at_the_films_clock() {
    let f = filmed(&Seer { blinker: true, ..Seer::new(10..60, blast, WALL, once(18, 3)) }, 18);
    // Which half of the tile is drawn, in a picture whose empty pixels all have one colour.
    let halves = |picture: &[u8]| {
        let empty = colour(picture, BLINKER.x - 4, BLINKER.y);
        let drawn = |xs: std::ops::Range<i32>| xs.flat_map(|x| (0..8).map(move |y| (x, y))).filter(|&(x, y)| colour(picture, BLINKER.x + x, BLINKER.y + y) != empty).count();
        (drawn(0..4), drawn(4..8))
    };
    let (resting, film, real) = (halves(&f.resting), halves(&f.film), halves(&f.real));
    println!("the tile's halves drawn: held present {resting:?}, film {film:?}, real world {real:?}");
    assert!(matches!(real, (32, 0) | (0, 32)), "the real world shows one half of the tile: {real:?}");
    assert_eq!(film, real, "the film shows the half the real world will show");
    assert_ne!(resting, real, "which is not the half the held present shows");
}

/// With `Settings::dither_hold` the quantizer keeps each pixel's choice of colour while its
/// target stays near. The film's frames are drawn by that entry point: every colour is on
/// the palette, and the bar is drawn.
#[test]
fn a_film_drawn_with_the_held_dither_is_on_the_palette() {
    let seer = Seer { palettes: true, dither_hold: 0.2, ..Seer::new(10..60, blast_and_take_tiles, STEM, once(18, 3)) };
    let f = filmed(&seer, 18);
    for (name, frame) in [("the held present", &f.resting), ("the film", &f.film), ("the real world", &f.real)] {
        let all = colours(frame, |_, _, _| true);
        assert!(on(&COLOURS, &all), "{name} has colours that are not the palette's: {:x?}", all.iter().filter(|c| !COLOURS.contains(c)).collect::<Vec<_>>());
    }
    assert_eq!(colours(&f.film, |_, x, y| in_bar(x, y)), [0x000000, 0xf0f0f0].into());
    // A changed pixel whose colour to come is near its present one keeps its choice, as in
    // any frame of a game with the held dither: counted, not refused.
    let changed: Vec<(i32, i32)> = view().enumerate().filter(|&(i, (x, y))| f.changed[i] && !in_bar(x, y)).map(|(_, at)| at).collect();
    let same = changed.iter().filter(|&&(x, y)| colour(&f.film, x, y) == colour(&f.real, x, y)).count();
    println!("{same} of the {} pixels the film changed are the real world's to come", changed.len());
    assert!(same * 10 >= changed.len() * 9, "{same} of {} changed pixels are drawn as the real world's", changed.len());
}

/// The cold tint is another target than a pixel's own colour, however near the two are: a
/// choice the held dither made for one is not kept for the other. So the freeze shows at
/// once, in every pixel, and nothing of it is left when the hold is over.
#[test]
fn with_the_held_dither_the_cold_present_comes_and_goes_at_once() {
    let held = Seer { palettes: true, dither_hold: 0.2, ..Seer::new(10..40, blast, WALL, playback(18, 3, 8, End::Stay)) };
    let (with, plain) = (pictures(&held, 60), pictures(&Seer { films: false, ..held.clone() }, 60));
    let afresh = pictures(&Seer { dither_hold: 0.0, ..held.clone() }, 13);
    assert!(pixels_that_differ(&with[11], &plain[11]) > 5_000, "the held present is not the picture of a hold with no film");
    for frame in [10, 11, 12] {
        assert_eq!(pixels_that_differ(&with[frame], &afresh[frame]), 0, "frame {frame}: the held present is the one a quantizer with no memory draws");
    }
    // After the hold a pixel that was cold chooses afresh, where a game that asked for no
    // film may still keep an older choice: each pixel is drawn as one of the two draws it.
    let fresh = pictures(&Seer { dither_hold: 0.0, films: false, ..held.clone() }, 60);
    for frame in 40..60 {
        let neither = view().filter(|&(x, y)| ![colour(&plain[frame], x, y), colour(&fresh[frame], x, y)].contains(&colour(&with[frame], x, y))).count();
        assert_eq!(neither, 0, "frame {frame}: after the hold no pixel is drawn as neither a game that asked for no film nor a quantizer with no memory draws it");
        assert!(pixels_that_differ(&with[frame], &plain[frame]) < 100, "frame {frame}: and all but a few are the former's");
    }
}

/// The film's copy of the terrain on the graphics card is kept from one film to the next
/// and is of one terrain: it is freed when that terrain is replaced or removed, in a hold
/// or out of one, and a later film makes one of the new terrain's size.
#[test]
fn the_films_terrain_on_the_graphics_card_goes_with_its_terrain() {
    let looped = playback(18, 3, 0, End::Loop { hold: 3, gap: 4 });
    let smaller = |h: &mut HeadlessGame<Seer>| {
        h.engine.world.create_terrain(160, 100, Vec2::ZERO, 10).generate_materials(|_, y| (y > 80).then_some((ROCK, Material::Rock)));
    };
    let showing_after = |h: &mut HeadlessGame<Seer>, starts: u64| {
        for _ in 0..200 {
            h.step();
            if h.engine.foresight_stats().starts > starts && h.engine.foresight_film().is_some_and(|film| film.shown) {
                return;
            }
        }
        panic!("no showing came");
    };
    for remove in [false, true] {
        // Out of a hold: the film is over, and its copy is kept for the next one.
        let mut h = game(Seer::new(10..40, blast, WALL, looped));
        assert_eq!(h.engine.renderer.film_terrain_pixels(), 0, "none before the first film");
        while h.engine.sim.time.tick < 50 {
            h.step();
        }
        assert_eq!(h.engine.renderer.film_terrain_pixels(), 320 * 200, "kept after the film");
        if remove { h.engine.world.terrain = None } else { smaller(&mut h) }
        h.step();
        assert_eq!(h.engine.renderer.film_terrain_pixels(), 0, "freed with the terrain it was of (removed: {remove})");
    }
    // In a hold: the next showing is of the new terrain, at its size, and of none once it is removed.
    let mut h = game(Seer::new(10..2000, blast, WALL, looped));
    showing_after(&mut h, 0);
    assert_eq!(h.engine.renderer.film_terrain_pixels(), 320 * 200);
    smaller(&mut h);
    let starts = h.engine.foresight_stats().starts;
    showing_after(&mut h, starts);
    assert_eq!(h.engine.renderer.film_terrain_pixels(), 160 * 100);
    h.engine.world.terrain = None;
    let starts = h.engine.foresight_stats().starts;
    showing_after(&mut h, starts);
    assert_eq!(h.engine.renderer.film_terrain_pixels(), 0, "no terrain, no copy of one");
}

/// A basin of water held by rock, over a back wall of black and white squares that shows
/// through the water, and a shelf of four tiles in the open air above it.
struct Basin {
    tile: Sprite,
    /// Two 8 by 8 tiles of one colour each, white and black: far apart in the cold present.
    frames: [Sprite; 2],
}

fn basin(ctx: &mut Ctx) -> Basin {
    let t = ctx.world.create_terrain(320, 200, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 150..) | (36..40, 56..150) | (280..284, 56..150) => Some((ROCK, Material::Rock)),
        (40..280, 60..150) => Some((WATER, Material::Water)),
        _ => None,
    });
    t.generate_back(|x, y| (y >= 56).then_some(if (x / 8 + y / 8) % 2 == 0 { [250, 250, 250] } else { [10, 10, 10] }));
    let solid = |ctx: &mut Ctx, c: [u8; 4]| ctx.gfx.sprite_from_rgba(8, 8, &[c; 64].concat(), (0, 0));
    let tile = solid(ctx, [200, 60, 40, 255]);
    let frames = [solid(ctx, [240, 240, 240, 255]), solid(ctx, [10, 10, 10, 255])];
    ctx.world.add_tilemap(Vec2::new(144.0, 30.0), (4, 1), (8, 8), vec![LayerDesc { name: "shelf".into(), layer: 12, cells: vec![encode_cell(Some(tile), 0, true); 4], ..Default::default() }], vec![]);
    Basin { tile, frames }
}

/// Holds the world from tick 5 and asks in each held tick for a film of `action`, which
/// plays 4 ticks and stays: with `first` until tick 30, then with `second`, which starts a
/// new showing from a fresh copy of the world. `between` lets the world go in ticks 20 to
/// 29 and changes the real world in the first of them.
#[derive(Clone)]
struct Showings<V> {
    action: fn(&mut World, &V, &Tuning),
    first: V,
    second: V,
    between: Option<fn(&mut World)>,
}

impl<V: Clone + PartialEq + 'static> Game for Showings<V> {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        let free = self.between.is_some() && (20..30).contains(&tick);
        if let Some(change) = self.between.filter(|_| tick == 20) {
            change(&mut ctx.world);
        }
        let held = tick >= 5 && !free;
        ctx.time.pause_world(held);
        if held {
            let value = if tick < 30 { &self.first } else { &self.second };
            ctx.foresee(self.action, value.clone(), once(4, 1));
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(160.0, 90.0));
    }
}

/// The picture of tick 60, the second showing's last frame, of a game that showed `first`
/// and then `second`, of one that showed `second` both times, and of one that showed
/// `first` both times. Each value is picked from the basin's tiles.
fn second_showings<V: Clone + PartialEq + 'static>(action: fn(&mut World, &V, &Tuning), first: fn(&Basin) -> V, second: fn(&Basin) -> V, between: Option<fn(&mut World)>) -> [Vec<u8>; 3] {
    let shown = |a: fn(&Basin) -> V, b: fn(&Basin) -> V| {
        let mut h = HeadlessGame::new(&config(), 1, move |ctx| {
            let basin = basin(ctx);
            Showings { action, first: a(&basin), second: b(&basin), between }
        })
        .unwrap();
        for _ in 0..60 {
            h.step();
        }
        let film = h.engine.foresight_film().map(|film| (film.shown, film.tick));
        assert_eq!(film, Some((true, 4)), "the second showing is at its last frame");
        h.engine.renderer.read_final().2
    };
    [shown(first, second), shown(second, second), shown(first, first)]
}

/// Asserts that a game that showed `first` and then `second` draws the second showing as a
/// game draws it that showed only `second`, where `first` draws otherwise.
fn assert_the_second_showing_is_its_own(name: &str, [switched, second, first]: [Vec<u8>; 3]) {
    let apart = pixels_that_differ(&first, &second);
    assert!(apart >= 100, "{name}: the two values draw differently ({apart} pixels)");
    assert_eq!(pixels_that_differ(&switched, &second), 0, "{name}: the second showing is drawn as a game draws it that showed only it ({} pixels are the first showing's)", pixels_that_differ(&switched, &first));
}

/// Water that the eye sees through, or does not, by the action's value.
fn water_seen_through(world: &mut World, clear: &bool, _: &Tuning) {
    let Some(t) = world.terrain.as_mut() else { return };
    let water = *t.material_def(Material::Water);
    t.redefine_material(Material::Water, MaterialDef { opacity: if *clear { 0.0 } else { 1.0 }, ..water });
}

/// Each showing starts from a fresh copy of the world, and is drawn with what its own action
/// made of the copy: here the looks of a material that two showings redefine as often.
#[test]
fn a_new_showing_is_drawn_with_the_material_looks_its_action_set() {
    assert_the_second_showing_is_its_own("water", second_showings(water_seen_through, |_| false, |_| true, None));
}

/// The same when the live game changed what the last showing's action changed, and the next
/// showing's action changes nothing.
#[test]
fn a_new_showing_is_drawn_with_the_material_looks_the_live_game_set_since_the_last() {
    fn opaque_or_nothing(world: &mut World, opaque: &bool, tuning: &Tuning) {
        if *opaque {
            water_seen_through(world, &false, tuning);
        }
    }
    let clear = |world: &mut World| water_seen_through(world, &true, &Tuning::default());
    assert_the_second_showing_is_its_own("water", second_showings(opaque_or_nothing, |_| true, |_| false, Some(clear)));
}

/// A back wall that the action makes, of squares by its value.
fn back_wall(world: &mut World, size: &u32, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.generate_back(|x, y| Some(if (x / size + y / size) % 2 == 0 { [250, 250, 250] } else { [10, 10, 10] }));
    }
}

#[test]
fn a_new_showing_is_drawn_with_the_back_wall_its_action_made() {
    assert_the_second_showing_is_its_own("back wall", second_showings(back_wall, |_| 3, |_| 5, None));
}

/// A Moving Solid of pixels in the air, in the action's colour.
fn solid_of(world: &mut World, colour: &[u8; 4], _: &Tuning) {
    world.solids.add_pixels(IVec2::new(60, 10), 12, 12, &[*colour; 144].concat()).expect("room for a solid");
}

#[test]
fn a_new_showing_is_drawn_with_the_moving_solids_its_action_added() {
    assert_the_second_showing_is_its_own("solids", second_showings(solid_of, |_| [240, 240, 240, 255], |_| [10, 10, 10, 255], None));
}

/// The shelf's tile animated to show the action's frame.
fn shelf_shows(world: &mut World, (tile, frame): &(Sprite, Sprite), _: &Tuning) {
    world.animate_tiles(0, &[TileAnimation { tile: *tile, frames: vec![TileFrame { sprite: *frame, ms: 100, solid: true }] }]);
}

#[test]
fn a_new_showing_is_drawn_with_the_tile_animations_its_action_set() {
    assert_the_second_showing_is_its_own("tiles", second_showings(shelf_shows, |b| (b.tile, b.frames[0]), |b| (b.tile, b.frames[1]), None));
}

/// A tile map of two chunks side by side, tiles in the first only, for the film's mirror
/// of a chunk that the live map fills while it is out of view. The film places a tile in
/// the second chunk in a hold over it (when `first_film`), the live game places another
/// there while the camera is away, and a second hold over the chunk films it again.
#[derive(Clone)]
struct FarChunk {
    tile: u32,
    first_film: bool,
    camera: Vec2,
}

fn place_tile(world: &mut World, (at, cell): &(IVec2, u32), _: &Tuning) {
    world.tilemaps[0].set_cell(0, at.x, at.y, *cell);
}

impl Game for FarChunk {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        if tick == 25 {
            place_tile(&mut ctx.world, &(IVec2::new(290, 2), self.tile), &Tuning::default());
        }
        self.camera = if (20..40).contains(&tick) { Vec2::new(160.0, 16.0) } else { Vec2::new(2200.0, 16.0) };
        let held = (5..20).contains(&tick) || tick >= 45;
        ctx.time.pause_world(held);
        if held && (tick >= 45 || self.first_film) {
            ctx.foresee(place_tile, (IVec2::new(270, 1), self.tile), once(4, 1));
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(self.camera);
    }
}

#[test]
fn a_film_shows_tiles_the_live_game_placed_out_of_view_in_a_chunk_an_earlier_film_filled() {
    let shown = |first_film: bool| {
        let mut h = HeadlessGame::new(&config(), 1, move |ctx| {
            let sprite = ctx.gfx.sprite_from_rgba(8, 8, &[[240u8, 240, 240, 255]; 64].concat(), (0, 0));
            let tile = encode_cell(Some(sprite), 0, false);
            let cells = (0..300 * 4).map(|i| if i < 20 { tile } else { 0 }).collect();
            ctx.world.add_tilemap(Vec2::ZERO, (300, 4), (8, 8), vec![LayerDesc { name: "long".into(), layer: 12, cells, ..Default::default() }], vec![]);
            FarChunk { tile, first_film, camera: Vec2::ZERO }
        })
        .unwrap();
        for _ in 0..70 {
            h.step();
        }
        assert_eq!(h.engine.foresight_film().map(|film| (film.shown, film.tick)), Some((true, 4)), "the second hold's film is at its last frame");
        h.engine.renderer.read_final().2
    };
    let (after_a_film, first) = (shown(true), shown(false));
    assert_eq!(pixels_that_differ(&after_a_film, &first), 0, "the second hold's film is drawn as it is by a game whose first hold showed no film");
}
