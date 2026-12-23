//! What the materials report (SPEC 13.3): each tick, the simulation
//! counts what happened in each region of 16 by 16 pixels as it goes, and gathers the
//! counts into a few groups for each kind of event, with where each is. Sounds and
//! actors that hear are made from them. The counting rides the step that already
//! looks at the pixels; gathering looks only at the regions where something happened.

use super::materials::Material;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;

/// The side of a region, in pixels: the same regions the simulation wakes and sleeps.
const REGION: usize = 16;

/// The groups kept for each kind of event: the loudest, in order.
pub const MAX_EVENT_GROUPS: usize = 4;

/// How many groups a kind may be gathered into before the loudest are taken. A region
/// that finds them all in use joins the nearest.
const WORKING_GROUPS: usize = 32;

/// A kind of thing that happens in the materials.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MaterialEvent {
    /// A pixel caught fire from the heat round it. Powder that goes off is a `Blast`
    /// instead.
    CaughtFire,
    /// A pixel is burning: each flame is counted once a tick, in the first step its
    /// region takes in the tick.
    Burning,
    /// A pixel of a liquid moved: fell, or ran along.
    Flowed,
    /// A pixel of powder that was falling straight down came to rest on something.
    Landed,
    /// Heat or fire turned a pixel into a gas: water boiling, a flame put out by water,
    /// a soaked material drying in a puff of steam.
    Boiled,
    /// Cold turned a pixel of a liquid into something that does not flow: water into
    /// ice, lava into rock.
    Froze,
    /// Acid ate a pixel.
    Dissolved,
    /// Powder went off. Counted once a blast, at its middle.
    Blast,
}

impl MaterialEvent {
    /// Every kind, in the order of the table.
    pub const ALL: [MaterialEvent; 8] = [
        MaterialEvent::CaughtFire,
        MaterialEvent::Burning,
        MaterialEvent::Flowed,
        MaterialEvent::Landed,
        MaterialEvent::Boiled,
        MaterialEvent::Froze,
        MaterialEvent::Dissolved,
        MaterialEvent::Blast,
    ];
    pub const COUNT: usize = Self::ALL.len();

    /// Does this kind go on from tick to tick (burning, flowing, acid eating), rather than
    /// happen once (catching fire, landing, boiling, freezing, a blast)? Material sounds
    /// (SPEC 16.5) play a lasting kind as a loop and the others as brief sounds.
    pub fn lasts(self) -> bool {
        matches!(self, MaterialEvent::Burning | MaterialEvent::Flowed | MaterialEvent::Dissolved)
    }
}

/// Where the liquid that moved into a region of 16 by 16 pixels went in a tick. Each
/// number stops at the limits of an `i16`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct RegionFlow {
    /// The sum of the steps its pixels took, in pixels, `x` to the right and `y` down.
    pub step: [i16; 2],
    /// How many steps they took.
    pub moves: i16,
    _pad: i16,
}

impl MaterialEvent {
    /// The name scripts and tools use for the kind.
    pub fn name(self) -> &'static str {
        match self {
            MaterialEvent::CaughtFire => "caught_fire",
            MaterialEvent::Burning => "burning",
            MaterialEvent::Flowed => "flowed",
            MaterialEvent::Landed => "landed",
            MaterialEvent::Boiled => "boiled",
            MaterialEvent::Froze => "froze",
            MaterialEvent::Dissolved => "dissolved",
            MaterialEvent::Blast => "blast",
        }
    }

    /// The kind called `name`, as `name` gives it.
    pub fn named(name: &str) -> Option<MaterialEvent> {
        MaterialEvent::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// A group of neighbouring regions where one kind of event happened in a tick.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct EventGroup {
    /// How many pixels it happened to (blasts: how many blasts).
    pub count: u32,
    /// Where, in world pixels: the middle of the pixels it happened to.
    pub middle: Vec2,
    /// The material most of its pixels were: the one that is more than half of them when
    /// there is one, and otherwise one of those counted. Each kind counts what the pixel was
    /// as the event began: the pixel that moved for `Flowed` and `Landed`, the pixel that
    /// caught fire or the liquid that boiled or froze, the pixel acid ate, the powder of a
    /// `Blast`. `Burning` has no before and names the flame.
    pub material: Material,
}

#[derive(Copy, Clone, Default, PartialEq, Eq)]
struct Vote(u32);

impl Vote {
    const ONE: u32 = 1 << 8;
    const FULL: u32 = u32::MAX & !0xff;

    #[inline]
    fn cast(&mut self, material: Material) {
        let v = self.0;
        self.0 = if v < Self::ONE {
            Self::ONE | material.id() as u32
        } else if v as u8 == material.id() {
            if v & Self::FULL == Self::FULL { v } else { v + Self::ONE }
        } else {
            v - Self::ONE
        };
    }

    fn join(self, other: Vote) -> Vote {
        let (a, b) = (self.0 & Self::FULL, other.0 & Self::FULL);
        if a == 0 {
            return other;
        }
        if b == 0 {
            return self;
        }
        if self.0 as u8 == other.0 as u8 {
            return Vote(a.saturating_add(b) | (self.0 & 0xff));
        }
        match a.cmp(&b) {
            std::cmp::Ordering::Greater => Vote(a - b | (self.0 & 0xff)),
            std::cmp::Ordering::Less => Vote(b - a | (other.0 & 0xff)),
            std::cmp::Ordering::Equal => Vote(self.0 & 0xff),
        }
    }

    fn winner(self) -> Material {
        Material::from_number(self.0 as u8)
    }
}

#[derive(Copy, Clone, Default)]
struct Cell {
    count: u32,
    x_sum: u32,
    y_sum: u32,
    vote: Vote,
}

/// A group being gathered: its box in regions, its count, and the sum of the pixels'
/// places, to take their middle.
#[derive(Copy, Clone, Default)]
struct Gathering {
    left: u16,
    top: u16,
    right: u16,
    bottom: u16,
    count: u32,
    sum: (f64, f64),
    vote: Vote,
}

impl Gathering {
    /// Is the region (`col`, `row`) in the box or next to it?
    fn touches(&self, col: u16, row: u16) -> bool {
        col + 1 >= self.left && col <= self.right + 1 && row + 1 >= self.top && row <= self.bottom + 1
    }

    fn overlaps(&self, other: &Gathering) -> bool {
        other.left <= self.right + 1 && self.left <= other.right + 1 && other.top <= self.bottom + 1 && self.top <= other.bottom + 1
    }

    fn take(&mut self, other: &Gathering) {
        (self.left, self.top) = (self.left.min(other.left), self.top.min(other.top));
        (self.right, self.bottom) = (self.right.max(other.right), self.bottom.max(other.bottom));
        self.count += other.count;
        self.sum = (self.sum.0 + other.sum.0, self.sum.1 + other.sum.1);
        self.vote = self.vote.join(other.vote);
    }

    fn middle(&self) -> Vec2 {
        Vec2::new((self.sum.0 / self.count as f64) as f32, (self.sum.1 / self.count as f64) as f32)
    }
}

/// The table of what happened in the materials in the last tick: `Terrain::events()`.
/// Its size is fixed when the terrain is made, so counting never allocates (rule R4).
pub struct MaterialEvents {
    across: usize,
    regions: usize,
    cells: Vec<Cell>,
    /// For each kind, the regions with a count, in the order they were first counted.
    touched: [Vec<u32>; MaterialEvent::COUNT],
    /// For each kind, its groups, loudest first, and how many there are.
    groups: [[EventGroup; MAX_EVENT_GROUPS]; MaterialEvent::COUNT],
    found: [u8; MaterialEvent::COUNT],
    /// For each kind, how many pixels it happened to in the whole terrain.
    totals: [u32; MaterialEvent::COUNT],
    /// The groups of one kind while they are gathered.
    gathering: Vec<Gathering>,
    /// For each column of pixels, the step and the row a pixel of powder last moved into,
    /// as `step << 32 | row`: a grain that falls onto one that moved in the same step has
    /// not landed, since that one is still falling.
    fell: Vec<u64>,
    /// The steps taken, so that what `fell` holds from earlier steps is told apart.
    steps: u64,
    /// For each region, where the liquid that flowed into it went.
    flow: Vec<RegionFlow>,
}

clone_in_place!(MaterialEvents { across, regions, cells, touched, groups, found, totals, gathering, fell, steps, flow });

impl MaterialEvents {
    pub(super) fn new(w: u32, h: u32) -> MaterialEvents {
        let (across, down) = ((w as usize).div_ceil(REGION), (h as usize).div_ceil(REGION));
        let regions = across * down;
        MaterialEvents {
            across,
            regions,
            cells: vec![Cell::default(); regions * MaterialEvent::COUNT],
            touched: std::array::from_fn(|_| Vec::with_capacity(regions)),
            groups: [[EventGroup::default(); MAX_EVENT_GROUPS]; MaterialEvent::COUNT],
            found: [0; MaterialEvent::COUNT],
            totals: [0; MaterialEvent::COUNT],
            gathering: Vec::with_capacity(WORKING_GROUPS),
            fell: vec![u64::MAX; w as usize],
            steps: 0,
            flow: vec![RegionFlow::default(); regions],
        }
    }

    /// Where the liquid went in the last tick, for each region of 16 by 16 pixels, row by
    /// row, `regions_across` to a row, by the region the liquid moved into.
    pub fn flow(&self) -> &[RegionFlow] {
        &self.flow
    }

    /// How many regions `flow` has in a row.
    pub fn regions_across(&self) -> usize {
        self.across
    }

    /// The groups in which `kind` happened in the last tick, loudest first: at most
    /// `MAX_EVENT_GROUPS`. Empty when it did not happen.
    pub fn groups(&self, kind: MaterialEvent) -> &[EventGroup] {
        &self.groups[kind as usize][..self.found[kind as usize] as usize]
    }

    /// How many pixels `kind` happened to in the last tick, in the whole terrain (blasts:
    /// how many blasts), including those in groups too quiet to be kept.
    pub fn total(&self, kind: MaterialEvent) -> u32 {
        self.totals[kind as usize]
    }

    /// Did nothing happen in the last tick?
    pub fn is_empty(&self) -> bool {
        self.totals.iter().all(|&t| t == 0)
    }

    #[inline]
    pub(super) fn note(&mut self, kind: MaterialEvent, x: usize, y: usize, material: Material) {
        let region = (y / REGION) * self.across + x / REGION;
        let cell = &mut self.cells[kind as usize * self.regions + region];
        if cell.count == 0 {
            self.touched[kind as usize].push(region as u32);
        }
        cell.count += 1;
        cell.x_sum += (x % REGION) as u32;
        cell.y_sum += (y % REGION) as u32;
        cell.vote.cast(material);
    }

    /// Counts a pixel of liquid that flowed from `from` to `to`, and adds its step to the
    /// flow of the region it went into.
    #[inline]
    pub(super) fn flowed(&mut self, from: (usize, usize), to: (usize, usize), material: Material) {
        self.note(MaterialEvent::Flowed, to.0, to.1, material);
        let flow = &mut self.flow[(to.1 / REGION) * self.across + to.0 / REGION];
        flow.step[0] = flow.step[0].saturating_add((to.0 as isize - from.0 as isize) as i16);
        flow.step[1] = flow.step[1].saturating_add((to.1 as isize - from.1 as isize) as i16);
        flow.moves = flow.moves.saturating_add(1);
    }

    /// A step begins.
    #[inline]
    pub(super) fn begin_step(&mut self) {
        self.steps += 1;
    }

    /// A pixel of powder moved into (`x`, `y`) in this step.
    #[inline]
    pub(super) fn powder_moved(&mut self, x: usize, y: usize) {
        self.fell[x] = self.steps << 32 | y as u64;
    }

    /// Did a pixel of powder move into (`x`, `y`) in this step?
    #[inline]
    pub(super) fn powder_moved_into(&self, x: usize, y: usize) -> bool {
        self.fell[x] == self.steps << 32 | y as u64
    }

    /// Forgets the last tick: only the regions that were counted are looked at.
    pub(super) fn clear(&mut self) {
        for &region in &self.touched[MaterialEvent::Flowed as usize] {
            self.flow[region as usize] = RegionFlow::default();
        }
        for kind in 0..MaterialEvent::COUNT {
            for &region in &self.touched[kind] {
                self.cells[kind * self.regions + region as usize] = Cell::default();
            }
            self.touched[kind].clear();
        }
        self.found = [0; MaterialEvent::COUNT];
        self.totals = [0; MaterialEvent::COUNT];
    }

    /// Gathers the tick's counts into groups of neighbouring regions and keeps the
    /// loudest of each kind, with their middles in world pixels (the terrain's top-left
    /// pixel is at `origin`). Looks only at the regions that were counted.
    pub(super) fn gather(&mut self, origin: Vec2) {
        for kind in 0..MaterialEvent::COUNT {
            if self.touched[kind].is_empty() {
                continue;
            }
            // In the order of the regions, so that the groups do not depend on the order
            // in which the step came to them.
            self.touched[kind].sort_unstable();
            self.gathering.clear();
            let mut total = 0;
            for &region in &self.touched[kind] {
                let Cell { count, x_sum, y_sum, vote } = self.cells[kind * self.regions + region as usize];
                let (col, row) = (region as usize % self.across, region as usize / self.across);
                let (x0, y0) = ((col * REGION) as f64, (row * REGION) as f64);
                let this = Gathering {
                    left: col as u16,
                    top: row as u16,
                    right: col as u16,
                    bottom: row as u16,
                    count,
                    sum: ((x0 + 0.5) * count as f64 + x_sum as f64, (y0 + 0.5) * count as f64 + y_sum as f64),
                    vote,
                };
                total += count;
                if let Some(group) = self.gathering.iter_mut().find(|g| g.touches(col as u16, row as u16)) {
                    group.take(&this);
                } else if self.gathering.len() < WORKING_GROUPS {
                    self.gathering.push(this);
                } else {
                    let at = Vec2::new(col as f32, row as f32);
                    let centre = |g: &Gathering| Vec2::new(g.left as f32 + g.right as f32, g.top as f32 + g.bottom as f32) * 0.5;
                    let nearest = (0..self.gathering.len()).min_by(|&a, &b| centre(&self.gathering[a]).distance_squared(at).total_cmp(&centre(&self.gathering[b]).distance_squared(at))).expect("groups are full");
                    self.gathering[nearest].take(&this);
                }
            }
            // A group that grew may now touch another that began apart from it.
            let mut i = 0;
            while i < self.gathering.len() {
                if let Some(j) = (i + 1..self.gathering.len()).find(|&j| self.gathering[i].overlaps(&self.gathering[j])) {
                    let other = self.gathering.swap_remove(j);
                    self.gathering[i].take(&other);
                    i = 0;
                } else {
                    i += 1;
                }
            }
            // Loudest first; of two alike, the one nearer the top-left.
            self.gathering.sort_unstable_by(|a, b| b.count.cmp(&a.count).then((a.top, a.left).cmp(&(b.top, b.left))));
            let found = self.gathering.len().min(MAX_EVENT_GROUPS);
            for (slot, g) in self.groups[kind].iter_mut().zip(&self.gathering[..found]) {
                *slot = EventGroup { count: g.count, middle: origin + g.middle(), material: g.vote.winner() };
            }
            self.found[kind] = found as u8;
            self.totals[kind] = total;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::terrain::Terrain;
    use super::*;

    const ROCK: [u8; 4] = [90, 80, 70, 255];
    const WATER: [u8; 4] = [40, 110, 220, 255];

    /// A floor along the bottom, and water where `wet` says.
    fn basin(wet: impl Fn(u32, u32) -> bool) -> Terrain {
        let mut t = Terrain::new(96, 48, Vec2::ZERO, 0);
        t.generate_materials(|x, y| match (x, y) {
            (_, 47) => Some((ROCK, Material::Rock)),
            _ if wet(x, y) => Some((WATER, Material::Water)),
            _ => None,
        });
        t
    }

    /// The flow summed over every region in each of `ticks` ticks, and summed over the ticks.
    fn flow_over(t: &mut Terrain, ticks: u64) -> [i64; 2] {
        let mut total = [0i64; 2];
        for tick in 0..ticks {
            t.simulate(tick);
            let events = t.events();
            let moved = events.total(MaterialEvent::Flowed);
            let sum = events.flow().iter().fold([0i64; 2], |s, f| [s[0] + f.step[0] as i64, s[1] + f.step[1] as i64]);
            let moves: u32 = events.flow().iter().map(|f| f.moves as u32).sum();
            assert_eq!(moves, moved, "tick {tick}: every pixel that flowed is a move");
            total = [total[0] + sum[0], total[1] + sum[1]];
        }
        total
    }

    #[test]
    fn flow_sums_follow_the_liquid() {
        let mut left = basin(|x, y| x < 12 && y >= 20);
        let to_the_right = flow_over(&mut left, 40);
        assert!(to_the_right[0] > 100, "water let go at the left runs right: {to_the_right:?}");
        assert!(to_the_right[1] > 0, "and its column falls as it spreads: {to_the_right:?}");

        let mut right = basin(|x, y| x >= 84 && y >= 20);
        let to_the_left = flow_over(&mut right, 40);
        assert!(to_the_left[0] < -100, "water let go at the right runs left: {to_the_left:?}");
        assert!(to_the_left[1] > 0, "{to_the_left:?}");

        let mut falling = basin(|x, y| (40..56).contains(&x) && y < 8);
        let down = flow_over(&mut falling, 20);
        println!("flow {to_the_right:?} from the left, {to_the_left:?} from the right, {down:?} dropped");
        assert!(down[1] > 100 && down[1] > 4 * down[0].abs(), "water dropped from the top falls: {down:?}");

        let mut full = Terrain::new(32, 32, Vec2::ZERO, 0);
        full.generate_materials(|x, y| Some(if x == 0 || x == 31 || y == 31 { (ROCK, Material::Rock) } else { (WATER, Material::Water) }));
        assert_eq!(flow_over(&mut full, 20), [0, 0], "a still pool flows nowhere");

        left.generate_materials(|_, y| (y == 47).then_some((ROCK, Material::Rock)));
        left.simulate(40);
        assert!(left.events().flow().iter().all(|&f| f == RegionFlow::default()), "the sums are cleared each tick");
        assert_eq!(left.events().flow().len(), 6 * 3);
        assert_eq!(left.events().regions_across(), 6);
    }

    fn vote_of(materials: &[Material]) -> Vote {
        let mut vote = Vote::default();
        materials.iter().for_each(|&m| vote.cast(m));
        vote
    }

    #[test]
    fn a_material_that_is_more_than_half_wins_however_the_pixels_are_split() {
        let (lava, water, sand) = (Material::Lava, Material::Water, Material::Sand);
        let pixels: Vec<Material> = (0..101).map(|i| if i % 3 == 0 { water } else if i % 7 == 0 { sand } else { lava }).collect();
        let lava_count = pixels.iter().filter(|&&m| m == lava).count();
        assert!(lava_count * 2 > pixels.len());
        for cut in 0..=pixels.len() {
            for cut2 in cut..=pixels.len() {
                let whole = vote_of(&pixels[..cut]).join(vote_of(&pixels[cut..cut2])).join(vote_of(&pixels[cut2..]));
                assert_eq!(whole.winner(), lava, "cuts at {cut} and {cut2}");
            }
        }
    }

    #[test]
    fn an_empty_vote_joins_as_the_other_and_a_tie_keeps_a_candidate_with_no_lead() {
        let a = vote_of(&[Material::Water]);
        assert!(Vote::default().join(a) == a && a.join(Vote::default()) == a);
        let tied = a.join(vote_of(&[Material::Lava]));
        assert_eq!(tied.0 >> 8, 0);
        assert_eq!(tied.winner(), Material::Water);
    }
}
