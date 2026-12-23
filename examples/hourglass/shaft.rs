//! Set piece 2, the Shaft: destructible terrain, falling sand, dust in the fluid,
//! shattering props, hit-stop, contact shadows and cavity shading, and beetles that hear.
//!
//! The miner falls in from the clifftop and digs through gravel that keeps slumping into the
//! pick's holes, then blasts the rock plug under it while a beetle runs for its burrow, and
//! drops to a ledge beside the sand pocket. The pocket rests on a timber deck held up by one
//! post on a stone pier. A bomb thrown from the ledge lands on the pier and stops against the
//! post: the post shatters, the deck creaks and cracks all over, and the whole pocket pours
//! down past the miner in streams that join into a curtain, while the camera holds the shot.
//! At the foot of the chamber a last bomb opens the rubble door on the way out.
//!
//! The whole map is one destructible terrain, made from the map's terrain layers when the
//! level is entered: bedrock in the `ground` layer, and one layer for each of the destructible
//! parts (sand for the gravel and the pocket, rock for the plug, the rubble and the door, wood
//! for the deck and its post). The map's marker rectangles say where those parts are, for the
//! game to read: the gravel, the plug and the rubble on it, the sand pocket, the deck, its post
//! and the pier, the door, and the beetles' burrows. The `back` layer's tiles say where the back
//! wall is, which the piece draws as slabs of dark stone.

use super::art;
use super::autopilot::{Hands, Section, Sight};
use super::piece::{Past, SetPiece, Stage};
use super::tiled::{Shared, TileSheet, clear_tiles, layer_ids, shared};
use voidlith::tiled::TiledMap;
use super::player::Verb;
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::particles::{Impulse, ParticleKind, Shatter, Spawn};
use voidlith::sim::actors::Sensed;
use voidlith::sim::noise::DEFAULT_HEARING;
use voidlith::world::events::{EventGroup, MaterialEvent};
use voidlith::world::terrain::FragmentSettings;
use voidlith::world::thrown::Thrown;
use voidlith::world::walk::WalkKind;
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};

/// Engine layers: the terrain (the `layer` property of the map's terrain layers) behind the
/// hero (60), the beetles in front of it.
const L_TERRAIN: u8 = 20;
const L_BEETLE: u8 = 58;
const L_LANTERN: u8 = 57;
/// Particle kinds: rock and gravel chips, dust motes that ride the air, and the pieces of
/// what shatters.
const K_CHIPS: u8 = 40;
const K_MOTE: u8 = 41;
const K_SHARDS: u8 = 42;
/// A blast this close to the rubble on the plug shatters it, and this close to the post
/// under the deck breaks the post and the deck.
const RUBBLE_REACH: f32 = 26.0;
const POST_REACH: f32 = 30.0;
/// A bomb this close to the rubble door is at the door, and `Thrown::speed` for its blast.
const DOOR_REACH: f32 = 20.0;
const DOOR_PUSH: f32 = 0.03;
/// The deck after the post breaks: for `CREAK_TICKS` it creaks, a crack every `CREAK_EVERY`
/// ticks; then it tears open from the post outward, the gap's half-width growing by
/// `TEAR_SPEED` pixels a tick and faster by `TEAR_PULL` each tick, until nothing is left.
const CREAK_TICKS: u64 = 80;
const CREAK_EVERY: u64 = 8;
const TEAR_SPEED: f32 = 0.3;
const TEAR_PULL: f32 = 0.004;
/// The deck is gone this long after the post breaks.
const DECK_TICKS: u64 = CREAK_TICKS + 130;
/// Every this many ticks, while at least `ROAR_GRAINS` grains land in a tick, the landing
/// makes a noise this loud.
const ROAR_EVERY: u64 = 15;
const ROAR_GRAINS: u32 = 60;
const ROAR: f32 = 4.5;
/// Ticks after a blast at which its dust is photographed, and after the post breaks at
/// which the cascade is.
const DUST_SHOT: u64 = 80;
const CASCADE_SHOT: u64 = CREAK_TICKS + 63;
/// The face of gravel a blow brings down: discs of this radius, this far ahead of the
/// miner's feet and at these heights above them. `ShaftPilot` swings when gravel is in it.
const FACE_AHEAD: f32 = 8.0;
const FACE_RISES: [f32; 3] = [2.0, 8.0, 14.0];
const FACE_RADIUS: f32 = 6.0;
/// Ticks the camera takes to ease into the wide shot of the cascade, and out of it; and
/// after the post breaks, the tick its tilt down to the heap begins, and how long it takes.
const SHOT_TICKS: f32 = 120.0;
const TILT_FROM: f32 = 170.0;
const TILT_TICKS: f32 = 180.0;
/// A dust mote drifts into the light every this many ticks, at most this far from its lamp.
const MOTE_EVERY: u64 = 2;
const MOTE_REACH: f32 = 46.0;
/// The swing of the pick photographed.
const DIG_SHOT: u32 = 9;
/// A blast puts its dust into the air at this many places round it.
const BLAST_DUST: u32 = 18;
/// How loud a bomb is, as a noise: it carries 320 pixels in the open.
const BOMB_NOISE: f32 = 5.0;
/// A beetle runs for its burrow from a noise at least this loud where it is.
const STARTLED: f32 = 0.8;
const BEETLE_WALK: f32 = 0.3;
const BEETLE_RUN: f32 = 1.4;
/// The beetles' box, as the walk map knows it.
const BEETLE_KIND: WalkKind = WalkKind { width: 8.0, height: 6.0, liquid_cost: f32::INFINITY };

/// A rectangle of the world, top-left to bottom-right.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }
    pub fn center(&self) -> Vec2 {
        (self.min + self.max) * 0.5
    }
}

/// The Shaft's named places, read from its Tiled map's object layers (README of
/// `assets/hourglass`): points where feet stand, rectangles where things are.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Spots {
    /// The map's size in pixels.
    pub size: Vec2,
    pub start: Vec2,
    /// The gravel heap under the overhang; its rectangle is the heap's foot and height.
    pub gravel: Rect,
    /// The rock plug across the shaft, and the rubble on it that stops a sliding bomb.
    pub plug: Rect,
    pub rubble: Vec2,
    pub pocket: Rect,
    pub deck: Rect,
    pub post: Rect,
    /// The stone pier the post stands on, and the ledge the miner watches the cascade from.
    pub pier: Rect,
    pub ledge: Rect,
    /// The rubble that shuts the way out, and the way out behind it.
    pub door: Rect,
    pub exit: Rect,
    /// The beetles' homes, and the deep end of the burrow nearest each.
    pub beetles: [Vec2; 2],
    pub hideouts: [Vec2; 2],
    burrows: [Rect; 4],
    /// The timber sets on the back wall: posts at each rectangle's sides, a cap along its top.
    timbers: [Rect; 3],
}

/// The map as the back wall is built from it: the `back` tile layer, the tileset's pixels
/// and the spots. Read once a process (`prepared`); the piece keeps only the spots.
struct Level {
    cols: u32,
    rows: u32,
    tile: u32,
    back: Vec<u32>,
    sheet: TileSheet,
    spots: Spots,
}

/// The map read, and the back wall's pixels made from it, a row after another. They depend
/// only on the Shaft's files.
struct Prepared {
    level: Level,
    wall: Vec<Option<[u8; 3]>>,
}

/// The Shaft's `Prepared`, made once a process: on the worker thread `SetPiece::warm`
/// runs during the fade into the Shaft, or by `setup` if it is not there yet.
fn prepared() -> Result<&'static Prepared, String> {
    static PREPARED: Shared<Prepared> = Shared::new();
    shared(&PREPARED, || {
        let level = Level::read()?;
        let wall = level.back_wall();
        Ok(Prepared { level, wall })
    })
}

impl Level {
    fn read() -> Result<Level, String> {
        let map = TiledMap::read(art::SHAFT.map)?;
        let sheet = TileSheet::of(&map)?;
        let ((cols, rows), tile) = (map.size, map.tile.0);
        let all = |name: &'static str| map.objects_named(name).map(|o| Rect { min: o.pos, max: o.pos + o.size });
        let one = |name: &'static str| all(name).next().ok_or_else(|| format!("the shaft's map has no {name}"));
        let burrows: Vec<Rect> = all("burrow").collect();
        let beetles: Vec<Vec2> = all("beetle").map(|r| r.min).collect();
        let timbers: Vec<Rect> = all("timber").collect();
        let (Ok(burrows), Ok(beetles), Ok(timbers)) = (<[Rect; 4]>::try_from(burrows), <[Vec2; 2]>::try_from(beetles), <[Rect; 3]>::try_from(timbers)) else {
            return Err("the shaft's map needs four burrows, two beetles and three timber sets".into());
        };
        // A beetle hides at the top of the upright burrow nearest it.
        let hideout = |home: Vec2| {
            let up = burrows.iter().filter(|b| b.max.y - b.min.y > b.max.x - b.min.x).min_by(|a, b| a.center().distance(home).total_cmp(&b.center().distance(home)));
            up.map_or(home, |b| Vec2::new(b.center().x, b.min.y + 8.0))
        };
        let spots = Spots {
            size: Vec2::new((cols * tile) as f32, (rows * tile) as f32),
            start: one("start")?.min,
            gravel: one("gravel")?,
            plug: one("plug")?,
            rubble: one("rubble")?.min,
            pocket: one("sand_pocket")?,
            deck: one("deck")?,
            post: one("post")?,
            pier: one("pier")?,
            ledge: one("ledge")?,
            door: one("door")?,
            exit: one("exit")?,
            beetles,
            hideouts: beetles.map(hideout),
            burrows,
            timbers,
        };
        Ok(Level {
            cols,
            rows,
            tile,
            back: layer_ids(&map, "back")?,
            sheet,
            spots,
        })
    }

    /// The pixel of tile `id` (0-based) at (`u`, `v`) in it.
    fn tile_pixel(&self, id: u32, u: u32, v: u32) -> [u8; 4] {
        self.sheet.pixel(id, u, v)
    }

    /// The back wall, row by row: where the map's `back` layer has a tile, broad slabs of
    /// cold dark stone with black cracks between them and a pale lip along each slab's top.
    /// It is calm on purpose: the busy, warm rock in front has to stand out against it, as
    /// the Forge's stone does against its dim brick. Each pixel's slab is found once; the
    /// lip compares it with the slab two rows up.
    fn back_wall(&self) -> Vec<Option<[u8; 3]>> {
        let (w, h) = (self.cols * self.tile, self.rows * self.tile);
        let slabs: Vec<(u32, f32)> = (0..h).flat_map(|y| (0..w).map(move |x| slab(x as f32, y as f32))).collect();
        let mut wall = Vec::with_capacity(slabs.len());
        for y in 0..h {
            for x in 0..w {
                let gid = self.back[((y / self.tile) * self.cols + x / self.tile) as usize];
                let px = if gid < 17 {
                    None
                } else if let Some(px) = self.timber_pixel(x, y) {
                    Some([px[0], px[1], px[2]])
                } else {
                    let (cell, edge) = slabs[(y * w + x) as usize];
                    let lip = y >= 2 && slabs[((y - 2) * w + x) as usize].0 != cell;
                    let c = if edge < 1.2 {
                        BACK[0]
                    } else if lip {
                        BACK[3]
                    } else {
                        BACK[1 + (cell % 2) as usize]
                    };
                    Some([(c >> 16) as u8, (c >> 8) as u8, c as u8])
                };
                wall.push(px);
            }
        }
        wall
    }

    /// The timber sets' pixel at (`x`, `y`), if one is there: the tileset's timber post (tile 23,
    /// columns 5 to 11) stood up at each side, and its beam (tile 22, rows 3 to 9) laid across
    /// the top, a little past the posts.
    fn timber_pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        for t in &self.spots.timbers {
            let px = if (t.min.y..t.min.y + TIMBER).contains(&fy) && (t.min.x - 4.0..t.max.x + 4.0).contains(&fx) {
                self.tile_pixel(22, x % self.tile, 3 + (fy - t.min.y) as u32)
            } else if (t.min.y..t.max.y).contains(&fy) && (t.min.x..t.min.x + TIMBER).contains(&fx) {
                self.tile_pixel(23, 5 + (fx - t.min.x) as u32, y % self.tile)
            } else if (t.min.y..t.max.y).contains(&fy) && (t.max.x - TIMBER..t.max.x).contains(&fx) {
                self.tile_pixel(23, 5 + (fx - (t.max.x - TIMBER)) as u32, y % self.tile)
            } else {
                continue;
            };
            if px[3] > 0 {
                return Some(px);
            }
        }
        None
    }
}

/// A sprite of what the terrain holds in `area` that is not bedrock or sand, for a prop that
/// shatters: the pieces look like the terrain they came from. Its pivot is its top-left corner.
fn sprite_of(gfx: &mut Renderer, world: &World, area: Rect) -> Sprite {
    let (x0, y0) = (area.min.x.floor() as i32, area.min.y.floor() as i32);
    let (w, h) = ((area.max.x.ceil() as i32 - x0).max(1) as u32, (area.max.y.ceil() as i32 - y0).max(1) as u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    if let Some(t) = world.terrain.as_ref() {
        for y in 0..h {
            for x in 0..w {
                let (tx, ty) = (x0 + x as i32, y0 + y as i32);
                if let (Some(px), Some(m)) = (t.pixel(tx, ty), t.material_at(tx, ty))
                    && m != Material::Bedrock
                    && m != Material::Sand
                {
                    rgba[((y * w + x) * 4) as usize..][..4].copy_from_slice(&px);
                }
            }
        }
    }
    gfx.sprite_from_rgba(w, h, &rgba, (0, 0))
}

/// How bright the back wall is drawn against the rock in front.
const BACK_DIM: f32 = 0.9;

/// Whether the disc at `at` holds gravel and nothing a blow would take but gravel.
fn loose(t: &Terrain, at: Vec2, radius: f32) -> bool {
    let mut sand = false;
    for y in (at.y - radius) as i32..=(at.y + radius) as i32 {
        for x in (at.x - radius) as i32..=(at.x + radius) as i32 {
            match t.material_at(x, y) {
                Some(Material::Sand) => sand = true,
                Some(Material::Bedrock) | None => {}
                Some(_) => return false,
            }
        }
    }
    sand
}

/// The back wall's colours: its cracks, its two slabs, and the lip along a slab's top.
const BACK: [u32; 4] = [0x0a0a12, 0x151627, 0x151627, 0x232540];
/// How thick a timber of the back wall's timber sets is: the tileset's post and beam are 7 pixels.
const TIMBER: f32 = 7.0;
/// The back wall's slabs: about this wide, and this much wider than tall, as strata are.
const SLAB: f32 = 26.0;
const SLAB_STRETCH: f32 = 1.8;

/// The back wall's slab at (`x`, `y`), and how far the point is from the slab's edge: which
/// of the jittered points of a grid is nearest (a Voronoi cell), squashed into strata.
fn slab(x: f32, y: f32) -> (u32, f32) {
    let (sx, sy) = (x / SLAB_STRETCH, y);
    let (gx, gy) = ((sx / SLAB).floor() as i32, (sy / SLAB).floor() as i32);
    let (mut near, mut second, mut id) = (f32::MAX, f32::MAX, 0);
    for cy in gy - 1..=gy + 1 {
        for cx in gx - 1..=gx + 1 {
            let h = speckle(cx.wrapping_add(4096) as u32, cy.wrapping_add(4096) as u32);
            let p = Vec2::new((cx as f32 + 0.15 + 0.7 * (h & 0xff) as f32 / 255.0) * SLAB, (cy as f32 + 0.15 + 0.7 * ((h >> 8) & 0xff) as f32 / 255.0) * SLAB);
            let d = Vec2::new((sx - p.x) * SLAB_STRETCH, sy - p.y).length_squared();
            if d < near {
                (second, near, id) = (near, d, h);
            } else if d < second {
                second = d;
            }
        }
    }
    (id, (second.sqrt() - near.sqrt()) * 0.5)
}

/// A number from a pixel's place, the same on every run.
fn speckle(x: u32, y: u32) -> u32 {
    (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(2_654_435_761) >> 16
}

/// One of the beetles. Its body is an actor; it wanders its ledge until a loud noise sends
/// it along a path to the deep end of its burrow.
#[derive(Clone, Debug, PartialEq)]
struct Beetle {
    id: Option<ActorId>,
    home: Vec2,
    hideout: Vec2,
    /// The tick it heard the noise it fled, and where the noise was.
    fled: Option<(u64, Vec2)>,
    /// The path it runs, and the waypoint it runs to.
    path: Vec<Vec2>,
    next: usize,
    hidden: bool,
}

/// The dust put into the air by one blast or one swing: where, and for how many more ticks.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Dust {
    at: Vec2,
    ticks: u32,
    strength: f32,
    radius: f32,
}

#[derive(Clone)]
pub struct Shaft {
    spots: Spots,
    beetles: [Beetle; 2],
    /// The rubble on the plug and the post under the deck, as sprites to shatter. `None` in a
    /// game loaded from a save: the pieces are only seen, never counted.
    rubble_sprite: Option<Sprite>,
    post_sprite: Option<Sprite>,
    lantern: Option<Sprite>,
    /// The hero stood on something at the end of the last tick.
    grounded: bool,
    /// Bombs in flight, as last seen, to know where one went off.
    bombs: Vec<(ActorId, Vec2)>,
    blasts: u32,
    /// Swings of the pick, and the tick of the last.
    digs: u32,
    dug_at: Option<u64>,
    /// The tick of the first blast, of the rubble shattering, and of the deck breaking.
    first_blast: Option<u64>,
    rubble_broke: Option<u64>,
    deck_broke: Option<u64>,
    dust: Vec<Dust>,
    /// How far the camera has eased into the wide shot of the cascade, 0 to 1.
    shot: f32,
}

impl Shaft {
    /// The named places of the map.
    pub fn spots(&self) -> &Spots {
        &self.spots
    }

    /// Swings of the pick so far.
    pub fn digs(&self) -> u32 {
        self.digs
    }

    /// The tick the deck gave way, if it has.
    pub fn deck_broke(&self) -> Option<u64> {
        self.deck_broke
    }

    /// For each beetle: the tick it heard what it fled from and where that noise was, and
    /// whether it has reached its hideout.
    pub fn beetles(&self) -> [(Option<ActorId>, Option<(u64, Vec2)>, bool); 2] {
        self.beetles.clone().map(|b| (b.id, b.fled, b.hidden))
    }
}

impl SetPiece for Shaft {
    fn setup(ctx: &mut Ctx, stage: &mut Stage, _past: &Past) -> Self {
        let Prepared { level, wall } = prepared().expect("the shaft's map and tileset");
        clear_tiles(ctx);
        let spots = level.spots;
        let w = level.cols * level.tile;
        let terrain = ctx.world.terrain.as_mut().expect("the shaft's map has terrain layers");
        terrain.generate_back(|x, y| wall[(y * w + x) as usize]);
        terrain.back_dim = BACK_DIM;
        // Sand falls two pixels a tick: the cascade comes down at 120 pixels a second.
        terrain.material_steps = 2;
        terrain.set_fragments(Some(FragmentSettings::default()));
        ctx.world.enable_walk_map(&[BEETLE_KIND]);
        look(&mut ctx.gfx.settings);
        kinds(ctx.gfx);
        let rubble_sprite = sprite_of(ctx.gfx, &ctx.sim.world, Rect { min: spots.rubble - Vec2::new(9.0, 12.0), max: spots.rubble + Vec2::new(9.0, 0.0) });
        let post_sprite = sprite_of(ctx.gfx, &ctx.sim.world, spots.post);

        stage.bounds = (Vec2::ZERO, spots.size);
        let art = stage.art;
        stage.hero.place(ctx, &art, spots.start);
        if let Some(body) = stage.hero.id.and_then(|id| ctx.actors.get_mut(id)) {
            // The miner's lamp.
            (body.light_radius, body.light_color, body.light_intensity) = (88.0, Color::hex(0xffd166), 0.55);
        }
        let sheet = match ctx.assets.find("shaft_beetle") {
            Some(id) => id,
            None => ctx.assets.load_sheet(ctx.gfx, "shaft_beetle", art::SHAFT_BEETLE, Pivot::BottomCenter).expect("the beetle"),
        };
        let beetles = [0, 1].map(|i| {
            let home = spots.beetles[i];
            // Half a pixel narrower than the walk map's kind on each side, so that a path
            // found for the kind is never shut by a pixel of rounding.
            let body = Actor {
                half_width: 3.5,
                height: 6.0,
                gravity: 0.2,
                collides: true,
                step_up: 2,
                sheet: Some(sheet),
                anim: ctx.assets.sheet(sheet).tag("walk"),
                layer: L_BEETLE,
                hearing: DEFAULT_HEARING,
                flip: i == 1,
                ignores_liquid: true,
                ..Actor::at(home)
            };
            Beetle {
                id: ctx.actors.spawn(body),
                home,
                hideout: spots.hideouts[i],
                fled: None,
                path: Vec::new(),
                next: 0,
                hidden: false,
            }
        });
        Shaft {
            spots,
            beetles,
            rubble_sprite: Some(rubble_sprite),
            post_sprite: Some(post_sprite),
            lantern: Some(lantern(ctx.gfx)),
            grounded: false,
            bombs: Vec::new(),
            blasts: 0,
            digs: 0,
            dug_at: None,
            first_blast: None,
            rubble_broke: None,
            deck_broke: None,
            dust: Vec::new(),
            shot: 0.0,
        }
    }

    fn warm() {
        // An error is kept, for `setup` to report.
        let _ = prepared();
    }

    fn moments() -> &'static [&'static str] {
        &["dig", "dust", "cascade"]
    }

    fn pilot() -> Box<dyn Section> {
        Box::new(ShaftPilot::default())
    }

    fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let tick = ctx.time.tick;
        let hero = stage.hero_at();
        self.grounded = stage.hero.id.and_then(|id| ctx.actors.get(id)).is_some_and(|a| a.on_ground);
        self.prompts(stage, hero);
        self.dig(ctx, stage, tick);
        self.blasts(ctx, stage, tick);
        self.break_deck(ctx, tick);
        self.tick_beetles(ctx, tick);
        self.tick_dust(ctx);
        self.roar(ctx, tick);
        self.motes(ctx, stage, tick);
        self.frame(stage, tick);
        if self.first_blast.is_some_and(|at| tick == at + DUST_SHOT) {
            stage.moment("dust");
        }
        if self.deck_broke.is_some_and(|at| tick == at + CASCADE_SHOT) {
            stage.moment("cascade");
        }
    }

    fn draw(&self, frame: &mut Frame, stage: &Stage) {
        let s = &self.spots;
        // The shaft's mouth: cold storm light falls in from above, through the dust.
        frame.light(Light::spot(Vec2::new(s.start.x, -40.0), 300.0, Vec2::new(0.0, 1.0), 0.4).color(Color::hex(0x8a94ad)).intensity(1.2).volumetric(1.0));
        for at in self.lanterns() {
            if let Some(sprite) = self.lantern {
                frame.sprite(sprite, at).layer(L_LANTERN).unlit();
            }
            frame.light(Light::point(at + Vec2::new(0.0, 3.0), 110.0).color(Color::hex(LANTERN)).intensity(1.6));
        }
        // The miner stands on the rock, not over it: a soft shadow where the feet are.
        if self.grounded {
            frame.contact_shadow(stage.hero_at(), Vec2::new(6.0, 2.0)).strength(0.6).softness(0.5).layer(L_TERRAIN + 1);
        }
    }

    fn done(&self, stage: &Stage) -> bool {
        self.spots.exit.contains(stage.hero_at())
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        ctx.world.enable_walk_map(&[]);
    }

    fn hash_into(&self, hash: &mut StateHash) {
        let n = |v: Option<u64>| v.unwrap_or(u64::MAX);
        hash.write_pod(&[self.blasts as u64, self.digs as u64, n(self.dug_at), n(self.first_blast), n(self.rubble_broke), n(self.deck_broke), self.bombs.len() as u64, self.dust.len() as u64, self.grounded as u64, self.shot.to_bits() as u64]);
        for b in &self.beetles {
            hash.write_pod(&[n(b.fled.map(|f| f.0)), b.next as u64, b.path.len() as u64, b.hidden as u64]);
        }
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        voidlith::save::to_json(&ShaftSave::from(self))
    }

    fn load(bytes: &[u8]) -> Result<Self, String> {
        let save: ShaftSave = voidlith::save::from_json(bytes)?;
        Ok(save.into_shaft(Level::read()?.spots))
    }
}

/// The look of the shaft: dark rock lit by lamps, global illumination, cavity shading under
/// overhangs and round props, and dust in the air.
fn look(s: &mut Settings) {
    s.lighting = true;
    s.ambient = Color::linear(0.6, 0.56, 0.62);
    s.ramp_lighting = 1.0;
    s.dither = 0.0;
    s.dither_hold = 0.03;
    s.sky_top = Color::hex(0x0a0a12);
    s.sky_bottom = Color::hex(0x151627);
    s.gi = Gi::radiance_cascades();
    s.penetration = 10.0;
    (s.ao_strength, s.ao_radius, s.ao_bias) = (0.65, 12.0, Vec2::new(0.0, -2.0));
    s.fluid = Some(FluidSettings {
        keep_dye: 0.995,
        keep_velocity: 0.97,
        buoyancy: 0.002,
        look: FluidLook {
            thin: Color::hex(0x8a7a72),
            thick: Color::hex(0x665248),
            warm: Color::hex(0x8a7a72),
            hot: Color::hex(0x8a7a72),
            opacity: DUST_OPACITY,
            ..FluidLook::smoke()
        },
        ..Default::default()
    });
}

/// The dust is thin: dye of density 1 is this opaque, so that the dense puff every bomb leaves
/// (`Ctx::impact`) hangs as a faint haze, not a cloud; the Shaft's own dust is put into the
/// air this many times thicker to make up.
const DUST_OPACITY: f32 = 0.12;
const DUST_GAIN: f32 = 2.5;

/// The particle kinds of the shaft.
fn kinds(gfx: &mut Renderer) {
    let p = &mut gfx.particles;
    p.set_kind(K_CHIPS, ParticleKind { gravity: 0.14, drag: 0.01, bounce: 0.3, friction: 0.5, fade_ticks: 30.0, layer: 61, fluid: 0.15, ..Default::default() });
    p.set_kind(K_MOTE, ParticleKind { gravity: 0.002, drag: 0.03, emissive: 0.0, fade_ticks: 60.0, collide: false, layer: 62, fluid: 0.9, flutter: 1.0, ..Default::default() });
    p.set_kind(K_SHARDS, ParticleKind { gravity: 0.16, drag: 0.01, bounce: 0.25, friction: 0.6, fade_ticks: 40.0, layer: 61, ..Default::default() });
}

/// The colour of a lantern's light.
const LANTERN: u32 = 0xf08a24;

/// A miner's lantern, hung by its ring, in the palette.
fn lantern(gfx: &mut Renderer) -> Sprite {
    let rows = ["..k..", ".kkk.", "kuuuk", "kueuk", "kuuuk", ".kkk."];
    gfx.sprite_from_rows(&rows, &[('k', 0x151627), ('u', 0xffd166), ('e', 0xf08a24)], (2, 0))
}

impl Shaft {
    /// Where lanterns hang: under the overhang, over the plug where the first bomb goes off,
    /// on the pocket's wall over the ledge, under the deck's far end, on the far wall of the
    /// chamber the sand pours into, from the timber set beside the heap it piles into, and
    /// over the way out.
    fn lanterns(&self) -> [Vec2; 7] {
        let s = &self.spots;
        [
            Vec2::new(s.gravel.min.x + 10.0, s.gravel.min.y + 1.0),
            Vec2::new(s.rubble.x + 26.0, s.plug.min.y - 34.0),
            Vec2::new(s.pocket.min.x - 20.0, s.deck.min.y - 16.0),
            Vec2::new(s.deck.max.x - 22.0, s.deck.max.y + 1.0),
            Vec2::new(s.size.x - 66.0, s.pier.min.y - 30.0),
            Vec2::new(s.timbers[2].center().x, s.timbers[2].min.y + TIMBER),
            Vec2::new(s.exit.center().x, s.exit.min.y),
        ]
    }

    /// The prompts the piece asks for: the pick at the gravel, a bomb on the plug.
    fn prompts(&self, stage: &mut Stage, hero: Vec2) {
        let s = &self.spots;
        if hero.y <= s.gravel.max.y + 1.0 && hero.x < s.gravel.max.x + 24.0 {
            stage.need(Verb::Dig);
        }
        if (hero.y - s.plug.min.y).abs() < 2.0 && self.first_blast.is_none() {
            stage.need(Verb::Bomb);
        }
    }

    /// A swing of the pick, as the hero takes it: chips and dust where it bites.
    fn dig(&mut self, ctx: &mut Ctx, stage: &mut Stage, tick: u64) {
        if !ctx.input.pressed(Verb::Dig.action()) || self.dug_at.is_some_and(|at| tick < at + 12) {
            return;
        }
        let stunned = stage.hero.hurt_at.is_some_and(|at| tick < at + super::player::HURT_TICKS / 2);
        let Some(center) = stage.hero.id.and_then(|id| ctx.actors.get(id)).map(Actor::center) else { return };
        if stunned {
            return;
        }
        self.dug_at = Some(tick);
        self.digs += 1;
        let bite = center + Vec2::new(stage.hero.facing * 7.0, 2.0);
        // Gravel crumbles: a blow at the foot of the heap brings the whole face in front of
        // the miner down, as chips. Only a face of loose gravel, so rock is dug as anywhere.
        let feet = stage.hero_at();
        for rise in FACE_RISES {
            let at = feet + Vec2::new(stage.hero.facing * FACE_AHEAD, -rise);
            if ctx.world.terrain.as_ref().is_some_and(|t| loose(t, at, FACE_RADIUS)) {
                ctx.carve(at, FACE_RADIUS, Some(K_CHIPS));
            }
        }
        self.dust.push(Dust { at: bite, ticks: 12, strength: 0.3, radius: 6.0 });
        ctx.burst(bite, 14, 1.8, [0xa3, 0x80, 0x4f], K_CHIPS, 90.0);
        if self.digs == DIG_SHOT {
            stage.moment("dig");
        }
    }

    /// Notices the bombs that went off since the last tick: their noise, their dust, and
    /// what they break.
    fn blasts(&mut self, ctx: &mut Ctx, stage: &mut Stage, tick: u64) {
        let gone = stage.hero.blasts.saturating_sub(self.blasts);
        self.blasts = stage.hero.blasts;
        let mut went_off = Vec::new();
        self.bombs.retain(|&(id, at)| {
            let alive = ctx.actors.get(id).is_some();
            if !alive {
                went_off.push(at);
            }
            alive
        });
        for at in went_off.into_iter().take(gone as usize) {
            self.blast(ctx, at, tick);
        }
        let bomb = Some(stage.art.bomb);
        for (id, a) in ctx.actors.iter() {
            if a.sheet == bomb {
                match self.bombs.iter_mut().find(|(b, _)| *b == id) {
                    Some(seen) => seen.1 = a.center(),
                    None => self.bombs.push((id, a.center())),
                }
            }
        }
        // A blast pushes the rock it cuts free away from itself, and a Fragment stays on the
        // first thing it touches: the door's top would rise the two pixels to the roof and
        // stay there. So a bomb at the door barely pushes, and the top drops into the doorway.
        let door = self.spots.door;
        let at_door = self.bombs.iter().any(|&(_, at)| (at.x - door.center().x).abs() < DOOR_REACH && at.y > door.min.y - 4.0 && at.y < door.max.y + 4.0);
        if let Some(t) = ctx.world.terrain.as_mut() {
            t.thrown.speed = if at_door { DOOR_PUSH } else { Thrown::default().speed };
        }
    }

    fn blast(&mut self, ctx: &mut Ctx, at: Vec2, tick: u64) {
        let s = self.spots;
        ctx.noise(at, BOMB_NOISE);
        self.first_blast.get_or_insert(tick);
        // The blast's dust spreads wide and thin, to hang in the air as a haze, not a puff.
        for i in 0..BLAST_DUST {
            let turn = i as f32 / BLAST_DUST as f32 * std::f32::consts::TAU;
            let reach = 10.0 + (i % 3) as f32 * 18.0;
            let out = Vec2::new(turn.cos() * 1.6, turn.sin() * 0.8);
            self.dust.push(Dust { at: at + out * reach, ticks: 40, strength: 0.03, radius: 12.0 });
            ctx.gfx.fluid_impulse(at + out * reach, out * 0.5, 14.0);
        }
        ctx.burst(at, 70, 3.2, [0x66, 0x52, 0x48], K_CHIPS, 160.0);
        if self.rubble_broke.is_none() && at.distance(s.rubble) < RUBBLE_REACH {
            self.rubble_broke = Some(tick);
            let pos = s.rubble - Vec2::new(9.0, 12.0);
            let mut hit = Impact::at(at).power(1.2).hitstop(5);
            if let Some(sprite) = self.rubble_sprite {
                hit = hit.shatter(Shatter::sprite(sprite, pos).kind(K_SHARDS).life(120.0).seed(7));
            }
            ctx.impact(hit);
        }
        let post_foot = Vec2::new(s.post.center().x, s.post.max.y);
        let near_post = (at - post_foot).abs().x < POST_REACH && at.y > s.post.min.y - 4.0 && at.y < s.post.max.y + POST_REACH;
        if self.deck_broke.is_none() && near_post {
            self.deck_broke = Some(tick);
            // The post goes first: its wood leaves the terrain and its sprite flies apart.
            if let Some(t) = ctx.world.terrain.as_mut() {
                let mut y = s.post.min.y;
                while y < s.post.max.y + 4.0 {
                    t.carve_circle(Vec2::new(s.post.center().x, y), 5.0, |_| {});
                    y += 4.0;
                }
            }
            let mut hit = Impact::at(post_foot - Vec2::new(0.0, 20.0)).power(1.6).hitstop(8);
            if let Some(sprite) = self.post_sprite {
                let impulse = Impulse::Explode { origin: Vec2::new(0.0, (s.post.max.y - s.post.min.y) * 0.4), speed: 2.6 };
                hit = hit.shatter(Shatter::sprite(sprite, s.post.min).impulse(impulse).kind(K_SHARDS).life(150.0).seed(11));
            }
            ctx.impact(hit);
        }
    }

    /// The deck gives way from the post outward, a little each tick, and the sand above
    /// comes down through the gap.
    fn break_deck(&mut self, ctx: &mut Ctx, tick: u64) {
        let Some(at) = self.deck_broke else { return };
        let k = tick - at;
        if k > DECK_TICKS {
            return;
        }
        let s = self.spots;
        let mid = (s.deck.min.y + s.deck.max.y) * 0.5;
        // A crack goes through the beam, top to bottom, and no further: the circle stays inside
        // the beam's rows, and only where the beam still is, so that it never cuts the sand
        // pouring through the cracks already made.
        let crack = |ctx: &mut Ctx, x: f32, r: f32| {
            let rows = s.deck.min.y as i32..s.deck.max.y as i32;
            let wood = ctx.world.terrain.as_ref().is_some_and(|t| rows.clone().any(|y| t.material_at(x as i32, y) == Some(Material::Wood)));
            if wood {
                ctx.carve(Vec2::new(x, mid), r.min((s.deck.max.y - s.deck.min.y) * 0.5 - 0.1), Some(K_CHIPS));
            }
        };
        if k < CREAK_TICKS {
            // The deck creaks: a crack here and there, and a thin stream of sand through each.
            if k % CREAK_EVERY == 0 {
                let n = speckle(k as u32 * 7, 5);
                crack(ctx, s.deck.min.x + 2.0 + (n % (s.deck.max.x - s.deck.min.x - 4.0) as u32) as f32, 1.6);
            }
        } else {
            // Then it tears open from the post outward, faster and faster, and the pocket pours
            // through the widening gap as one curtain.
            let j = (k - CREAK_TICKS) as f32;
            let reach = 4.0 + TEAR_SPEED * j + TEAR_PULL * j * j;
            let post = s.post.center().x;
            let mut x = (post - reach).max(s.deck.min.x);
            while x <= (post + reach).min(s.deck.max.x) {
                crack(ctx, x, 3.4);
                x += 2.0;
            }
            // The sand tears the air as it goes: dust rolls off both edges of the gap.
            if (k - CREAK_TICKS).is_multiple_of(3) {
                for side in [-1.0, 1.0] {
                    let edge = post + side * reach;
                    if (s.pocket.min.x..=s.pocket.max.x).contains(&edge) {
                        self.dust.push(Dust { at: Vec2::new(edge, s.deck.max.y + 6.0), ticks: 20, strength: 0.12, radius: 8.0 });
                    }
                }
            }
        }
        if k < CREAK_TICKS && k % CREAK_EVERY == 0 {
            ctx.fx.shake(1.0, 6).unscaled();
        }
        if k == CREAK_TICKS {
            ctx.fx.shake(3.5, 60).unscaled();
            ctx.noise(s.deck.center(), BOMB_NOISE);
        }
    }

    /// While the miner watches from the ledge, the camera eases into one wide shot that holds
    /// the miner, the whole pocket and the drop the curtain pours down: its bounds close in
    /// on a window the size of the view over `SHOT_TICKS`, and open again once the miner
    /// leaves the ledge. Once the pocket has poured out, the shot tilts down after the sand
    /// to the heap at the chamber's foot, where the miner then drops in.
    fn frame(&mut self, stage: &mut Stage, tick: u64) {
        let (s, hero) = (self.spots, stage.hero_at());
        let watching = self.first_blast.is_some() && hero.x <= s.ledge.max.x + 8.0 && (s.ledge.min.y - 8.0..=s.ledge.max.y).contains(&hero.y);
        let step = if watching { 1.0 } else { -1.0 } / SHOT_TICKS;
        self.shot = (self.shot + step).clamp(0.0, 1.0);
        let ease = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let since = self.deck_broke.map_or(0.0, |at| tick.saturating_sub(at) as f32);
        let tilt = ease((since - TILT_FROM) / TILT_TICKS);
        let half = stage.cam.view * 0.5;
        let x = (s.ledge.min.x + s.pocket.max.x) * 0.5 + 8.0;
        let watch = Vec2::new(x, s.pocket.min.y - 12.0 + half.y);
        let heap = Vec2::new(x, s.size.y - 16.0 - half.y);
        let center = watch.lerp(heap, tilt);
        let k = ease(self.shot);
        stage.cam.bounds = Some((Vec2::ZERO.lerp(center - half, k), s.size.lerp(center + half, k)));
    }

    /// Motes of dust hang in the lamplight: each new one drifts in the light of a lantern in
    /// view, or of the shaft's mouth, glinting there and riding the air that the blasts and
    /// the falling sand stir. The dark between the lamps stays dark.
    fn motes(&mut self, ctx: &mut Ctx, stage: &Stage, tick: u64) {
        if !tick.is_multiple_of(MOTE_EVERY) {
            return;
        }
        let (min, max) = stage.cam.view_rect();
        let mouth = Vec2::new(self.spots.start.x, 40.0);
        let lamps: Vec<Vec2> = self.lanterns().into_iter().chain([mouth]).filter(|p| p.x > min.x - MOTE_REACH && p.x < max.x + MOTE_REACH && p.y > min.y - MOTE_REACH && p.y < max.y + MOTE_REACH).collect();
        let rng = &mut ctx.sim.rng;
        let Some(&lamp) = lamps.get(rng.below(lamps.len() as u32) as usize) else { return };
        let pos = lamp + rng.unit() * rng.range(4.0, MOTE_REACH);
        let vel = rng.unit() * 0.05;
        let life = rng.range(200.0, 360.0);
        ctx.gfx.particles.spawn(Spawn { pos, vel, rgb: [0xd4, 0xb2, 0x7a], life, kind: K_MOTE });
    }

    /// The avalanche is loud where it lands: a roar from the heaviest landing, now and then.
    fn roar(&mut self, ctx: &mut Ctx, tick: u64) {
        if !tick.is_multiple_of(ROAR_EVERY) {
            return;
        }
        let Some(t) = ctx.world.terrain.as_ref() else { return };
        let events = t.events();
        if events.total(MaterialEvent::Landed) < ROAR_GRAINS {
            return;
        }
        if let Some(g) = events.groups(MaterialEvent::Landed).iter().max_by_key(|g| g.count) {
            let at = g.middle;
            ctx.noise(at, ROAR);
        }
    }

    fn tick_beetles(&mut self, ctx: &mut Ctx, tick: u64) {
        for b in &mut self.beetles {
            let Some(id) = b.id else { continue };
            let heard = ctx.actors.sensed().iter().find_map(|e| match e.what {
                Sensed::Heard { pos, loudness } if e.actor == id && loudness >= STARTLED => Some(pos),
                _ => None,
            });
            let Some(pos) = ctx.actors.get(id).map(|a| a.pos) else { continue };
            if b.fled.is_none()
                && let Some(from) = heard
            {
                b.fled = Some((tick, from));
                b.path = ctx.world.paths().and_then(|p| p.find(0, pos, b.hideout)).map_or_else(Vec::new, |p| p.points().to_vec());
                b.next = 0;
                if let Some(a) = ctx.actors.get_mut(id) {
                    a.gravity = 0.0;
                }
                let sheet = ctx.actors.get(id).and_then(|a| a.sheet);
                if let Some(sheet) = sheet {
                    let anim = ctx.assets.sheet(sheet).tag("flee");
                    if let Some(a) = ctx.actors.get_mut(id) {
                        a.anim = anim;
                    }
                }
            }
            let Some(a) = ctx.sim.actors.get_mut(id) else { continue };
            if b.hidden {
                a.vel = Vec2::ZERO;
                continue;
            }
            if b.fled.is_some() {
                match b.path.get(b.next) {
                    Some(&to) => {
                        let d = to - a.pos;
                        if d.length() <= BEETLE_RUN {
                            a.vel = d;
                            b.next += 1;
                        } else {
                            a.vel = d / d.length() * BEETLE_RUN;
                        }
                        if d.x.abs() > 0.1 {
                            a.flip = d.x < 0.0;
                        }
                    }
                    None => {
                        a.vel = Vec2::ZERO;
                        a.visible = false;
                        b.hidden = true;
                    }
                }
                continue;
            }
            // Wandering: up and down its ledge, turning at walls and at the ends of its beat.
            let dir = if a.flip { -1.0 } else { 1.0 };
            let edge = a.on_ground && ctx.sim.world.terrain.as_ref().is_some_and(|t| !t.solid_at((a.pos.x + dir * 6.0) as i32, a.pos.y as i32 + 1));
            if a.hit_wall || edge || (a.pos.x - b.home.x) * dir > 22.0 {
                a.flip = !a.flip;
            }
            a.vel.x = if a.flip { -BEETLE_WALK } else { BEETLE_WALK };
        }
    }

    /// Puts each dust source's share into the air, and the dust of sand landing.
    fn tick_dust(&mut self, ctx: &mut Ctx) {
        let gfx = &mut *ctx.gfx;
        for d in &mut self.dust {
            gfx.fluid_emit(d.at, [d.strength * DUST_GAIN, 0.0, 0.0, 0.0], d.radius);
            d.ticks -= 1;
        }
        self.dust.retain(|d| d.ticks > 0);
        let landed: Vec<EventGroup> = ctx.sim.world.terrain.as_ref().map(|t| t.events().groups(MaterialEvent::Landed).iter().take(12).copied().collect()).unwrap_or_default();
        for g in landed {
            gfx.fluid_emit(g.middle, [0.05 * DUST_GAIN * (g.count as f32).sqrt(), 0.0, 0.0, 0.0], 5.0);
        }
        if let Some(at) = self.deck_broke {
            let k = ctx.sim.time.tick - at;
            if k < 150 {
                // The falling sand drags the air down with it.
                let s = self.spots;
                gfx.fluid_impulse(Vec2::new(s.pocket.center().x, s.deck.max.y + 30.0), Vec2::new(0.0, 0.5), 40.0);
            }
        }
    }
}

/// What a save keeps of the Shaft. The spots come back from the map.
#[derive(Serialize, Deserialize)]
struct ShaftSave {
    beetles: Vec<BeetleSave>,
    bombs: Vec<(f64, [f32; 2])>,
    blasts: u32,
    digs: u32,
    dug_at: Option<u64>,
    first_blast: Option<u64>,
    rubble_broke: Option<u64>,
    deck_broke: Option<u64>,
    dust: Vec<([f32; 2], u32, f32, f32)>,
    grounded: bool,
    shot: f32,
}

#[derive(Serialize, Deserialize)]
struct BeetleSave {
    id: Option<f64>,
    home: [f32; 2],
    hideout: [f32; 2],
    fled: Option<(u64, [f32; 2])>,
    path: Vec<[f32; 2]>,
    next: usize,
    hidden: bool,
}

impl From<&Shaft> for ShaftSave {
    fn from(s: &Shaft) -> ShaftSave {
        ShaftSave {
            beetles: s
                .beetles
                .iter()
                .map(|b| BeetleSave {
                    id: b.id.map(ActorId::to_number),
                    home: b.home.into(),
                    hideout: b.hideout.into(),
                    fled: b.fled.map(|(t, p)| (t, p.into())),
                    path: b.path.iter().map(|&p| p.into()).collect(),
                    next: b.next,
                    hidden: b.hidden,
                })
                .collect(),
            bombs: s.bombs.iter().map(|&(id, at)| (id.to_number(), at.into())).collect(),
            blasts: s.blasts,
            digs: s.digs,
            dug_at: s.dug_at,
            first_blast: s.first_blast,
            rubble_broke: s.rubble_broke,
            deck_broke: s.deck_broke,
            dust: s.dust.iter().map(|d| (d.at.into(), d.ticks, d.strength, d.radius)).collect(),
            grounded: s.grounded,
            shot: s.shot,
        }
    }
}

impl ShaftSave {
    fn into_shaft(self, spots: Spots) -> Shaft {
        let beetle = |b: &BeetleSave| Beetle {
            id: b.id.map(ActorId::from_number),
            home: b.home.into(),
            hideout: b.hideout.into(),
            fled: b.fled.map(|(t, p)| (t, p.into())),
            path: b.path.iter().map(|&p| p.into()).collect(),
            next: b.next,
            hidden: b.hidden,
        };
        let beetles = [beetle(&self.beetles[0]), beetle(&self.beetles[1])];
        Shaft {
            spots,
            beetles,
            rubble_sprite: None,
            post_sprite: None,
            lantern: None,
            grounded: self.grounded,
            bombs: self.bombs.iter().map(|&(id, at)| (ActorId::from_number(id), at.into())).collect(),
            blasts: self.blasts,
            digs: self.digs,
            dug_at: self.dug_at,
            first_blast: self.first_blast,
            rubble_broke: self.rubble_broke,
            deck_broke: self.deck_broke,
            dust: self.dust.iter().map(|&(at, ticks, strength, radius)| Dust { at: at.into(), ticks, strength, radius }).collect(),
            shot: self.shot,
        }
    }
}

/// The Shaft's part of the Autopilot: a miner who looks, then acts, with a person's pauses.
#[derive(Default)]
struct ShaftPilot {
    step: u8,
    /// Nothing is done before this tick.
    until: u64,
    /// The tick of the last swing of the pick, and how many.
    swung: u64,
    swings: u32,
    /// Ticks the hero has stood against something it cannot dig.
    stuck: u32,
    blasts: u32,
}

/// How far from the rubble door the miner throws the last bomb.
const DOOR_THROW: f32 = 64.0;

/// Ticks the miner watches the cascade from the post breaking: at least, and at most; it
/// goes on sooner than the most once the pocket is empty.
const WATCH_LEAST: u64 = 600;
const WATCH_MOST: u64 = 720;

/// The beats between swings of the pick, in ticks, as a person's hand keeps them.
const CADENCE: [u64; 6] = [17, 21, 16, 24, 18, 20];

impl ShaftPilot {
    fn wait(&mut self, sight: &Sight, ticks: u64) {
        self.until = sight.tick + ticks;
    }
}

impl Section for ShaftPilot {
    fn drive(&mut self, sight: &Sight, hands: &mut Hands) {
        let (Some(shaft), Some(hero)) = (sight.piece::<Shaft>(), sight.hero()) else { return };
        if sight.tick < self.until {
            return;
        }
        let s = *shaft.spots();
        let (at, ground) = (hero.pos, hero.on_ground);
        let facing = sight.stage().hero.facing;
        let blasts = sight.stage().hero.blasts;
        // Walks toward `x`; true when there.
        let toward = |hands: &mut Hands, x: f32| {
            let d = x - at.x;
            hands.walk(if d.abs() < 2.0 { 0.0 } else { d });
            d.abs() < 2.0
        };
        match self.step {
            // Falls in, lands, and looks round.
            0 => {
                if ground {
                    self.step = 1;
                    self.wait(sight, 70);
                }
            }
            // Left along shelf A to the gravel, digging what is in the way.
            1 => {
                if !ground && at.y > s.gravel.max.y + 4.0 {
                    self.step = 2;
                    return;
                }
                // Gravel at the feet is dug, never climbed: walking up the heap would wedge
                // the miner under the overhang.
                let sand = |dx: std::ops::Range<i32>, dy: std::ops::Range<i32>| {
                    sight.world.terrain.as_ref().is_some_and(|t| dx.clone().any(|x| dy.clone().any(|y| t.material_at(at.x as i32 - x, at.y as i32 - y) == Some(Material::Sand))))
                };
                if ground && (sand(5..13, 1..15) || hero.hit_wall) {
                    let beat = CADENCE[self.swings as usize % CADENCE.len()];
                    if sight.tick >= self.swung + beat {
                        if facing > 0.0 {
                            hands.walk(-1.0);
                        } else {
                            hands.hold(Verb::Dig);
                            self.swung = sight.tick;
                            self.swings += 1;
                        }
                    }
                    return;
                }
                hands.walk(-1.0);
                if hero.hit_wall && ground {
                    self.stuck += 1;
                    if self.stuck > 20 {
                        hands.hold(Verb::Jump);
                        self.stuck = 0;
                    }
                }
            }
            // Down the drop to the plug.
            2 => {
                if ground && at.y >= s.plug.min.y - 2.0 {
                    self.step = 3;
                    self.wait(sight, 110);
                }
            }
            // Steps back from the rubble, faces it, and throws.
            3 => {
                if toward(hands, s.rubble.x - 88.0) {
                    if facing < 0.0 {
                        hands.walk(1.0);
                        return;
                    }
                    self.blasts = blasts;
                    self.step = 4;
                    self.wait(sight, 35);
                }
            }
            4 => {
                hands.hold(Verb::Bomb);
                self.step = 5;
            }
            // Waits for it to go off and the dust to hang, then walks into the hole.
            5 => {
                if blasts > self.blasts {
                    self.step = 6;
                    self.wait(sight, 150);
                }
            }
            6 => {
                // Over the hole, stop pressing on: drop straight through it.
                hands.walk(if ground { 1.0 } else { 0.0 });
                if at.y > s.plug.max.y + 6.0 {
                    self.step = 7;
                }
            }
            // Lands on the ledge beside the pocket, walks back along it, turns and throws.
            7 => {
                if ground && at.y >= s.ledge.min.y - 2.0 {
                    self.step = 8;
                    self.wait(sight, 70);
                }
            }
            8 => {
                if toward(hands, s.ledge.min.x + 52.0) {
                    if facing < 0.0 {
                        hands.walk(1.0);
                        return;
                    }
                    self.blasts = blasts;
                    self.step = 9;
                    self.wait(sight, 35);
                }
            }
            9 => {
                hands.hold(Verb::Bomb);
                self.step = 10;
            }
            // Watches the pocket come down and pour away.
            10 => {
                // Watches the pocket come down, then goes on once it is empty.
                let pocket = sight.world.terrain.as_ref().map_or(0, |t| {
                    let mut sand = 0;
                    for y in (s.pocket.min.y as i32..s.pocket.max.y as i32).step_by(2) {
                        for x in (s.pocket.min.x as i32..s.pocket.max.x as i32).step_by(2) {
                            sand += (t.material_at(x, y) == Some(Material::Sand)) as u32;
                        }
                    }
                    sand
                });
                if let Some(broke) = shaft.deck_broke() {
                    let watched = sight.tick - broke;
                    if (watched > WATCH_LEAST && pocket == 0) || watched > WATCH_MOST {
                        self.step = 11;
                        self.wait(sight, 30);
                    }
                } else if blasts > self.blasts {
                    // The bomb missed the post: try again.
                    self.step = 8;
                }
            }
            // Off the ledge's end, down into the chamber.
            11 => {
                hands.walk(if ground { 1.0 } else { 0.0 });
                if at.y > s.ledge.max.y + 24.0 {
                    self.step = 12;
                }
            }
            // Lands on the pile in the chamber below (or rides it, while sand still pours on
            // it), then makes for the way out.
            12 => {
                if ground {
                    self.step = 13;
                    self.wait(sight, 100);
                }
            }
            // Walks to a bomb's throw from the rubble door, facing it, and throws.
            13 => {
                if toward(hands, s.door.max.x + DOOR_THROW) {
                    if facing > 0.0 {
                        hands.walk(-1.0);
                        return;
                    }
                    self.blasts = blasts;
                    self.step = 14;
                    self.wait(sight, 35);
                }
            }
            14 => {
                hands.hold(Verb::Bomb);
                self.step = 15;
            }
            15 => {
                if blasts > self.blasts {
                    self.step = 16;
                    self.wait(sight, 130);
                }
            }
            // Out through the doorway. What the blast left of the door has dropped into it:
            // the pick clears that, and a low step is hopped.
            _ => {
                toward(hands, s.exit.center().x);
                if hero.hit_wall && ground {
                    let rock = sight.world.terrain.as_ref().is_some_and(|t| t.solid_at(at.x as i32 - 6, at.y as i32 - 8));
                    if !rock {
                        hands.hold(Verb::Jump);
                    } else if sight.tick >= self.swung + CADENCE[self.swings as usize % CADENCE.len()] {
                        hands.hold(Verb::Dig);
                        (self.swung, self.swings) = (sight.tick, self.swings + 1);
                    }
                }
            }
        }
    }
}
