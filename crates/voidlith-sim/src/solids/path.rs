//! A path a Moving Solid follows by itself (SPEC.md section 15.3): points, a speed, what
//! happens at the last point, and how long to wait at each. A level designer draws one in Tiled
//! as a polyline or a polygon (`Ctx::spawn_solid_object`), and a game makes one with
//! `MovingSolids::set_path`.

use super::{MAX_SPEED, ONE, in_world};
use glam::IVec2;
use std::sync::Arc;

/// The most points one path may have.
pub const MAX_PATH_POINTS: usize = 1024;

/// What a solid does at the end of its path.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum PathMode {
    /// Turns round at either end and goes back the way it came, for ever. The default.
    #[default]
    BackAndForth,
    /// Goes from the last point to the first in a straight line and starts again.
    Loop,
    /// Stops at the last point and stays there.
    Once,
}

/// Why a path was not made.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// Fewer than two points that differ from the one before them.
    TooFewPoints,
    /// More than `MAX_PATH_POINTS`.
    TooManyPoints,
    /// A point is more than 2^30 pixels from the origin.
    OutOfWorld,
    /// A speed of 0 or less goes nowhere.
    NoSpeed,
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PathError::TooFewPoints => "the path has fewer than two different points",
            PathError::TooManyPoints => "the path has more than 1024 points",
            PathError::OutOfWorld => "a point of the path is too far from the origin",
            PathError::NoSpeed => "the path's speed is not above 0",
        })
    }
}

impl std::error::Error for PathError {}

/// The fixed part of a path: where a solid's top-left pixel goes and how fast. Cheap to clone:
/// the points are shared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolidPath {
    points: Arc<[IVec2]>,
    lens: Arc<[i64]>,
    speed: i32,
    mode: PathMode,
    wait: u16,
}

impl SolidPath {
    /// A path through `points`, the top-left pixels the solid is at in turn. A point equal to
    /// the one before it is dropped, and so is a last point equal to the first for a `Loop`.
    /// `speed` is in 1/65536 pixel a tick and is held to 16 pixels a tick, as a velocity is.
    /// `wait` is how many ticks the solid stays at each point, the first included.
    pub fn new(points: &[IVec2], speed: i32, mode: PathMode, wait: u16) -> Result<SolidPath, PathError> {
        if speed <= 0 {
            return Err(PathError::NoSpeed);
        }
        if points.len() > MAX_PATH_POINTS {
            return Err(PathError::TooManyPoints);
        }
        if !points.iter().all(|&p| in_world(p)) {
            return Err(PathError::OutOfWorld);
        }
        let mut kept: Vec<IVec2> = Vec::with_capacity(points.len());
        for &p in points {
            if kept.last() != Some(&p) {
                kept.push(p);
            }
        }
        if mode == PathMode::Loop && kept.len() > 1 && kept.last() == kept.first() {
            kept.pop();
        }
        if kept.len() < 2 {
            return Err(PathError::TooFewPoints);
        }
        let legs = if mode == PathMode::Loop { kept.len() } else { kept.len() - 1 };
        let lens = (0..legs)
            .map(|i| {
                let d = (kept[(i + 1) % kept.len()] - kept[i]).as_i64vec2();
                ((((d.x * d.x) as u128 + (d.y * d.y) as u128) << 32).isqrt()) as i64
            })
            .collect();
        Ok(SolidPath { points: kept.into(), lens, speed: speed.min((MAX_SPEED * ONE as f32) as i32), mode, wait })
    }

    pub fn points(&self) -> &[IVec2] {
        &self.points
    }

    /// In 1/65536 pixel a tick.
    pub fn speed(&self) -> i32 {
        self.speed
    }

    pub fn mode(&self) -> PathMode {
        self.mode
    }

    /// Ticks at each point.
    pub fn wait(&self) -> u16 {
        self.wait
    }

    /// The perimeter or the length of the way, in 1/65536 pixel, closing leg included for a `Loop`.
    pub fn length(&self) -> i64 {
        self.lens.iter().sum()
    }

    /// The state of a solid that has just been put at the first point.
    pub fn start(&self) -> PathState {
        PathState { leg: 0, forward: true, along: 0, waiting: self.hold(), done: false }
    }

    fn hold(&self) -> u16 {
        self.wait.saturating_sub(1)
    }

    /// Can a state have come from this path?
    pub fn accepts(&self, s: &PathState) -> bool {
        let Some(&len) = self.lens.get(s.leg as usize) else { return false };
        let inside = if s.done { s.along == len && s.leg as usize == self.lens.len() - 1 } else if s.forward { s.along < len } else { s.along > 0 };
        (0..=len).contains(&s.along)
            && inside
            && s.waiting <= self.hold()
            && (self.mode == PathMode::BackAndForth || s.forward)
            && (self.mode == PathMode::Once || !s.done)
    }

    /// The pixel the solid's top-left is at, in this state.
    pub fn position(&self, s: &PathState) -> IVec2 {
        let from = self.points[s.leg as usize];
        let d = (self.points[(s.leg as usize + 1) % self.points.len()] - from).as_i64vec2();
        let len = self.lens[s.leg as usize] as i128;
        let at = |from: i32, d: i64| {
            let fixed = from as i64 * ONE as i64 + (d as i128 * ONE as i128 * s.along as i128 / len) as i64;
            ((fixed + ONE as i64 / 2).div_euclid(ONE as i64)) as i32
        };
        IVec2::new(at(from.x, d.x), at(from.y, d.y))
    }

    /// Moves the state along by one step: waits if it is waiting, else goes `speed` along the
    /// path, turning at the points, with whatever is left of the step after a point that has
    /// no wait.
    pub fn advance(&self, s: &mut PathState) {
        if s.done {
            return;
        }
        if s.waiting > 0 {
            s.waiting -= 1;
            return;
        }
        let legs = self.lens.len();
        let mut left = self.speed as i64;
        loop {
            let len = self.lens[s.leg as usize];
            let room = if s.forward { len - s.along } else { s.along };
            if left < room {
                s.along += if s.forward { left } else { -left };
                return;
            }
            left -= room;
            s.along = if s.forward { len } else { 0 };
            match (self.mode, s.forward) {
                (PathMode::Loop, _) => (s.leg, s.along) = (((s.leg as usize + 1) % legs) as u16, 0),
                (PathMode::Once, _) if s.leg as usize + 1 == legs => s.done = true,
                (PathMode::Once, _) => (s.leg, s.along) = (s.leg + 1, 0),
                (PathMode::BackAndForth, true) if s.leg as usize + 1 == legs => s.forward = false,
                (PathMode::BackAndForth, true) => (s.leg, s.along) = (s.leg + 1, 0),
                (PathMode::BackAndForth, false) if s.leg == 0 => s.forward = true,
                (PathMode::BackAndForth, false) => (s.leg, s.along) = (s.leg - 1, self.lens[s.leg as usize - 1]),
            }
            if s.done {
                return;
            }
            if self.wait > 0 {
                s.waiting = self.hold();
                return;
            }
        }
    }
}

/// Where a solid is on its path.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PathState {
    /// The leg it is on: from point `leg` towards point `leg + 1`, and for a `Loop`'s last
    /// leg towards the first.
    pub leg: u16,
    /// Going from `leg`'s first point to its second. Only a `BackAndForth` path turns round.
    pub forward: bool,
    /// How far along the leg from its first point, in 1/65536 pixel.
    pub along: i64,
    /// Ticks still to stand at the point it is at.
    pub waiting: u16,
    /// A `Once` path has reached its last point.
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Follower {
    pub(super) path: SolidPath,
    pub(super) state: PathState,
}

impl Follower {
    pub(super) fn new(path: SolidPath) -> Follower {
        let state = path.start();
        Follower { path, state }
    }

    pub(super) fn advance_goal(&mut self, at: IVec2) -> IVec2 {
        if self.path.position(&self.state) == at {
            self.path.advance(&mut self.state);
        }
        self.path.position(&self.state)
    }

    pub(super) fn hash_into(&self, hash: &mut crate::sim::StateHash) {
        let (p, s) = (&self.path, &self.state);
        hash.write_pod(&[7u32, p.mode as u32, p.wait as u32, p.points.len() as u32, s.leg as u32, s.forward as u32, s.waiting as u32, s.done as u32]);
        hash.write_pod(&[p.speed as i64, s.along]);
        for point in p.points.iter() {
            hash.write_pod(&[point.x, point.y]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: i32, y: i32) -> IVec2 {
        IVec2::new(x, y)
    }

    const PX: i32 = ONE;

    fn run(path: &SolidPath, ticks: usize) -> Vec<IVec2> {
        let mut s = path.start();
        let mut at = vec![path.position(&s)];
        for _ in 0..ticks {
            path.advance(&mut s);
            at.push(path.position(&s));
        }
        at
    }

    #[test]
    fn a_leg_is_gone_along_to_its_end_and_the_next_begins_with_what_was_left() {
        let path = SolidPath::new(&[pt(0, 0), pt(10, 0), pt(10, 10)], 4 * PX, PathMode::Once, 0).unwrap();
        let at = run(&path, 8);
        let xs: Vec<_> = at.iter().map(|p| (p.x, p.y)).collect();
        assert_eq!(xs, [(0, 0), (4, 0), (8, 0), (10, 2), (10, 6), (10, 10), (10, 10), (10, 10), (10, 10)]);
    }

    #[test]
    fn it_lands_on_each_point_exactly_at_a_speed_that_does_not_divide_the_leg() {
        let path = SolidPath::new(&[pt(3, 7), pt(20, 7), pt(20, 31)], PX / 3 + 11, PathMode::BackAndForth, 0).unwrap();
        let at = run(&path, 6000);
        for p in [pt(3, 7), pt(20, 7), pt(20, 31)] {
            assert!(at.contains(&p), "it never stood on {p}");
        }
        assert!(at.iter().all(|p| (3..=20).contains(&p.x) && (7..=31).contains(&p.y)));
    }

    #[test]
    fn back_and_forth_turns_at_each_end_and_goes_home() {
        let path = SolidPath::new(&[pt(0, 0), pt(6, 0), pt(6, 6)], 2 * PX, PathMode::BackAndForth, 0).unwrap();
        let at = run(&path, 12);
        let end = at.iter().position(|&p| p == pt(6, 6)).unwrap();
        assert_eq!(end, 6);
        assert_eq!(at[12], pt(0, 0), "back at the start after twice the way");
        assert_eq!(at[7], pt(6, 4), "it turned at the end");
    }

    #[test]
    fn a_loop_closes_from_the_last_point_to_the_first() {
        let path = SolidPath::new(&[pt(0, 0), pt(8, 0), pt(8, 8), pt(0, 8), pt(0, 0)], 2 * PX, PathMode::Loop, 0).unwrap();
        assert_eq!(path.points().len(), 4, "a last point on the first is dropped");
        assert_eq!(path.length(), 32 * PX as i64);
        let at = run(&path, 17);
        assert_eq!(at[16], pt(0, 0));
        assert_eq!(at[17], pt(2, 0));
        assert!(at.contains(&pt(0, 6)), "the closing leg is walked");
    }

    #[test]
    fn once_stops_on_its_last_point_and_stays() {
        let path = SolidPath::new(&[pt(0, 0), pt(5, 0)], 2 * PX, PathMode::Once, 0).unwrap();
        let mut s = path.start();
        for _ in 0..10 {
            path.advance(&mut s);
        }
        assert!(s.done);
        assert_eq!(path.position(&s), pt(5, 0));
    }

    #[test]
    fn wait_holds_the_solid_that_many_ticks_at_each_point() {
        let path = SolidPath::new(&[pt(0, 0), pt(4, 0), pt(8, 0)], 2 * PX, PathMode::Once, 5).unwrap();
        let at = run(&path, 30);
        let run_at = |p: IVec2| at.iter().filter(|&&q| q == p).count();
        assert_eq!((run_at(pt(0, 0)), run_at(pt(4, 0))), (5, 5), "wait counts the tick that got there");
        assert_eq!(at[4], pt(0, 0));
        assert_eq!(at[5], pt(2, 0));
    }

    #[test]
    fn a_point_equal_to_the_one_before_it_is_dropped_and_a_path_must_go_somewhere() {
        let path = SolidPath::new(&[pt(0, 0), pt(0, 0), pt(3, 0), pt(3, 0)], PX, PathMode::Once, 0).unwrap();
        assert_eq!(path.points(), [pt(0, 0), pt(3, 0)]);
        assert_eq!(SolidPath::new(&[pt(1, 1), pt(1, 1)], PX, PathMode::Once, 0), Err(PathError::TooFewPoints));
        assert_eq!(SolidPath::new(&[pt(1, 1)], PX, PathMode::Loop, 0), Err(PathError::TooFewPoints));
        assert_eq!(SolidPath::new(&[pt(0, 0), pt(1, 0)], 0, PathMode::Once, 0), Err(PathError::NoSpeed));
        assert_eq!(SolidPath::new(&[pt(0, 0), pt(1 << 31, 0)], PX, PathMode::Once, 0), Err(PathError::OutOfWorld));
    }

    #[test]
    fn a_speed_over_the_limit_is_held_to_16_pixels_a_tick() {
        let path = SolidPath::new(&[pt(0, 0), pt(1000, 0)], 500 * PX, PathMode::Once, 0).unwrap();
        assert_eq!(path.speed(), 16 * PX);
        assert_eq!(run(&path, 2)[2], pt(32, 0));
    }

    #[test]
    fn a_state_the_path_could_not_have_made_is_refused() {
        let path = SolidPath::new(&[pt(0, 0), pt(4, 0)], PX, PathMode::Loop, 3).unwrap();
        let ok = path.start();
        assert!(path.accepts(&ok));
        for bad in [
            PathState { leg: 2, ..ok },
            PathState { along: -1, ..ok },
            PathState { along: 4 * PX as i64, ..ok },
            PathState { forward: false, ..ok },
            PathState { waiting: 3, ..ok },
            PathState { done: true, ..ok },
        ] {
            assert!(!path.accepts(&bad), "{bad:?}");
        }
    }

    #[test]
    fn a_solid_held_back_is_due_at_the_same_pixel_until_it_gets_there() {
        let mut f = Follower::new(SolidPath::new(&[pt(0, 0), pt(10, 0)], 2 * PX, PathMode::Once, 0).unwrap());
        assert_eq!(f.advance_goal(pt(0, 0)), pt(2, 0));
        assert_eq!(f.advance_goal(pt(1, 0)), pt(2, 0), "one pixel short");
        assert_eq!(f.advance_goal(pt(2, 0)), pt(4, 0));
    }
}
