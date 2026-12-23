use crate::sim::StateHash;
use crate::time::Time;
use glam::Vec2;

/// How many characters leave footprints at once.
pub const MAX_TRACKS: usize = 8;
/// How many footprints each character keeps.
pub const STEPS_PER_TRACK: usize = 12;
const STRIDE: f32 = 12.0;
const STEP_TICKS: f32 = 240.0;
const FADE_TICKS: f32 = 60.0;

#[derive(Copy, Clone, Debug, PartialEq)]
struct Step {
    pos: Vec2,
    age_ticks: f32,
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct Track {
    who: u32,
    len: u8,
    since_step: f32,
    steps: [Step; STEPS_PER_TRACK],
}

impl Track {
    const EMPTY: Track = Track { who: 0, len: 0, since_step: 0.0, steps: [Step { pos: Vec2::ZERO, age_ticks: 0.0 }; STEPS_PER_TRACK] };

    fn push(&mut self, pos: Vec2) {
        let n = self.len as usize;
        if n == STEPS_PER_TRACK {
            self.steps.copy_within(1.., 0);
            self.steps[n - 1] = Step { pos, age_ticks: 0.0 };
        } else {
            self.steps[n] = Step { pos, age_ticks: 0.0 };
            self.len += 1;
        }
    }
}

/// Where characters trod lately and how long ago. Each character has a track of its own, so
/// one never erases another's footprints.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Footsteps {
    tracks: [Track; MAX_TRACKS],
}

impl Default for Footsteps {
    fn default() -> Self {
        Footsteps::new()
    }
}

impl Footsteps {
    pub const fn new() -> Footsteps {
        Footsteps { tracks: [Track::EMPTY; MAX_TRACKS] }
    }

    /// Character `who` walked along the ground from `from` to `to` this tick. Any number that
    /// stays the same for a character will do. Call it once a tick for each character on the
    /// ground; leave out one that is jumping. It leaves a footprint at `to` on setting off and
    /// then every 12 pixels, at most one a tick, so a teleport leaves one and not a line.
    /// Standing still leaves none. A full track drops its oldest footprint.
    ///
    /// False when the character moved but every track is in use by others: it leaves no
    /// footprint then, and the others keep theirs. Positions that are not numbers do nothing
    /// and return false.
    pub fn walk(&mut self, who: u32, from: Vec2, to: Vec2) -> bool {
        if !from.is_finite() || !to.is_finite() {
            return false;
        }
        let moved = from.distance(to);
        if moved <= 0.0 {
            return true;
        }
        let own = self.tracks.iter().position(|t| t.len > 0 && t.who == who);
        let Some(i) = own.or_else(|| self.tracks.iter().position(|t| t.len == 0)) else {
            return false;
        };
        let track = &mut self.tracks[i];
        if track.len == 0 {
            *track = Track::EMPTY;
            track.who = who;
            track.push(to);
        } else {
            track.since_step += moved;
            if track.since_step >= STRIDE {
                track.since_step %= STRIDE;
                track.push(to);
            }
        }
        true
    }

    /// Ages every footprint by one tick, at the time-bubble rate where it is, and forgets the
    /// old ones. Does nothing while the world is held (`Time::pause_world`). Call it once in
    /// each `update`, never in `draw`.
    pub fn tick(&mut self, time: &Time) {
        if time.world_paused() {
            return;
        }
        for track in &mut self.tracks {
            let n = track.len as usize;
            let mut keep = 0;
            for read in 0..n {
                let mut step = track.steps[read];
                let rate = time.rate_at(step.pos);
                if rate > 0.0 {
                    step.age_ticks += rate;
                }
                if step.age_ticks < STEP_TICKS {
                    track.steps[keep] = step;
                    keep += 1;
                }
            }
            if keep == 0 {
                *track = Track::EMPTY;
            } else {
                track.len = keep as u8;
                for slot in &mut track.steps[keep..n] {
                    *slot = Step { pos: Vec2::ZERO, age_ticks: 0.0 };
                }
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Footsteps::new();
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.iter().all(|t| t.len == 0)
    }

    pub fn hash_into(&self, h: &mut StateHash) {
        for t in &self.tracks {
            h.write_pod(&[t.who, t.len as u32, t.since_step.to_bits()]);
            for s in &t.steps[..t.len as usize] {
                h.write_pod(&[s.pos.x.to_bits(), s.pos.y.to_bits(), s.age_ticks.to_bits()]);
            }
        }
    }

    #[doc(hidden)]
    pub fn steps(&self) -> impl Iterator<Item = (Vec2, f32, f32)> + '_ {
        self.tracks.iter().flat_map(|t| {
            let full = t.len as usize == STEPS_PER_TRACK;
            t.steps[..t.len as usize].iter().enumerate().map(move |(i, s)| {
                let expiring = ((STEP_TICKS - s.age_ticks) / FADE_TICKS).min(1.0);
                let next_to_drop = if full && i == 0 { 1.0 - t.since_step / STRIDE } else { 1.0 };
                (s.pos, s.age_ticks, expiring.min(next_to_drop))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bubbles::BubbleShape;
    use crate::test_alloc::alloc_count;

    fn at(x: f32) -> Vec2 {
        Vec2::new(x, 40.0)
    }

    fn walk_right(f: &mut Footsteps, who: u32, from_x: f32, to_x: f32, per_tick: f32, time: &Time) -> f32 {
        let mut x = from_x;
        while x < to_x {
            f.walk(who, at(x), at(x + per_tick));
            x += per_tick;
            f.tick(time);
        }
        x
    }

    #[test]
    fn walking_leaves_a_footprint_on_setting_off_and_then_every_stride() {
        let time = Time::new(60);
        let mut f = Footsteps::new();
        f.walk(1, at(0.0), at(2.0));
        assert_eq!(f.steps().count(), 1, "setting off leaves one");
        walk_right(&mut f, 1, 2.0, 2.0 + 3.0 * STRIDE, 2.0, &time);
        let xs: Vec<f32> = f.steps().map(|(p, ..)| p.x).collect();
        assert_eq!(xs.len(), 4, "one at the start and one every 12 px: {xs:?}");
        for pair in xs.windows(2) {
            assert!((pair[1] - pair[0] - STRIDE).abs() < 2.0, "{xs:?}");
        }
    }

    #[test]
    fn standing_still_leaves_none_and_a_teleport_leaves_one() {
        let mut f = Footsteps::new();
        assert!(f.walk(3, at(5.0), at(5.0)));
        assert!(f.is_empty());
        f.walk(3, at(5.0), at(6.0));
        f.walk(3, at(6.0), at(900.0));
        assert_eq!(f.steps().count(), 2, "the teleport added one step, not a line of them");
    }

    #[test]
    fn a_footprint_fades_to_nothing_before_it_expires_or_is_dropped() {
        let time = Time::new(60);
        let mut f = Footsteps::new();
        f.walk(1, at(0.0), at(1.0));
        let mut shares = Vec::new();
        while !f.is_empty() {
            let share = f.steps().next().unwrap().2;
            shares.push(share);
            f.tick(&time);
        }
        assert_eq!(shares[0], 1.0);
        assert!(*shares.last().unwrap() < 0.02, "{:?}", shares.last());
        assert!(shares.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < 0.02), "it never jumps");

        let mut f = Footsteps::new();
        let x = walk_right(&mut f, 1, 0.0, STRIDE * 14.0, 1.0, &time);
        let mut oldest = f.steps().next().unwrap();
        for i in 0..24 {
            f.walk(1, at(x + i as f32), at(x + i as f32 + 1.0));
            let now = f.steps().next().unwrap();
            if now.0 != oldest.0 {
                assert!(oldest.2 < 0.1, "the footprint it dropped still had {} of its push", oldest.2);
                return;
            }
            oldest = now;
        }
        panic!("no footprint was dropped");
    }

    #[test]
    fn a_full_track_drops_its_oldest_footprint() {
        let time = Time::new(60);
        let mut f = Footsteps::new();
        walk_right(&mut f, 1, 0.0, STRIDE * 20.0, STRIDE, &time);
        assert_eq!(f.steps().count(), STEPS_PER_TRACK);
        let first = f.steps().next().unwrap().0.x;
        assert!(first > STRIDE * 5.0, "the oldest are gone: {first}");
    }

    #[test]
    fn one_character_cannot_erase_another() {
        let time = Time::new(60);
        let mut f = Footsteps::new();
        walk_right(&mut f, 1, 0.0, STRIDE * 5.0, STRIDE, &time);
        let mine: Vec<_> = f.steps().collect();
        for _ in 0..40 {
            f.walk(2, at(0.0), at(STRIDE));
            f.walk(2, at(STRIDE), at(2.0 * STRIDE));
        }
        let all: Vec<_> = f.steps().collect();
        assert!(mine.iter().all(|m| all.contains(m)), "character 1 kept every footprint");
    }

    #[test]
    fn a_ninth_character_is_refused_until_a_track_frees_up() {
        let time = Time::new(60);
        let mut f = Footsteps::new();
        for who in 0..MAX_TRACKS as u32 {
            assert!(f.walk(who, at(0.0), at(1.0)));
        }
        let before = f;
        assert!(!f.walk(99, at(0.0), at(1.0)), "all tracks belong to others");
        assert_eq!(f, before, "the others keep their footprints");
        assert!(f.walk(4, at(0.0), at(1.0)), "a character that has a track still walks");
        for _ in 0..STEP_TICKS as usize + 1 {
            f.tick(&time);
        }
        assert!(f.is_empty());
        assert!(f.walk(99, at(0.0), at(1.0)));
    }

    #[test]
    fn ages_follow_the_bubble_rate_and_a_held_world_holds_them() {
        let mut time = Time::new(60);
        time.bubble(1, BubbleShape::circle(at(0.0), 8.0), 0.0);
        let mut f = Footsteps::new();
        f.walk(1, at(-2.0), at(0.0));
        f.walk(2, at(98.0), at(100.0));
        f.tick(&time);
        f.tick(&time);
        let ages: Vec<f32> = f.steps().map(|(_, a, _)| a).collect();
        assert_eq!(ages, vec![0.0, 2.0], "rate 0 holds an age, rate 1 ages by a tick");

        time.pop_bubble(1);
        time.pause_world(true);
        f.tick(&time);
        assert_eq!(f.steps().map(|(_, a, _)| a).collect::<Vec<_>>(), ages, "a held world holds every footprint");
    }

    #[test]
    fn old_footprints_are_forgotten_and_a_settled_field_equals_a_new_one() {
        let time = Time::new(60);
        let mut f = Footsteps::new();
        f.walk(7, at(0.0), at(3.0));
        for _ in 0..STEP_TICKS as usize + 1 {
            f.tick(&time);
        }
        assert_eq!(f, Footsteps::new());
    }

    #[test]
    fn non_finite_positions_do_nothing() {
        let mut f = Footsteps::new();
        assert!(!f.walk(1, Vec2::new(f32::NAN, 0.0), at(1.0)));
        assert!(!f.walk(1, at(0.0), Vec2::new(f32::INFINITY, 0.0)));
        assert!(f.is_empty());
    }

    #[cfg(feature = "rewind")]
    #[test]
    fn a_rewind_round_trip_gives_back_the_footprints_of_that_tick() {
        use crate::sim::Rewind;
        let time = Time::new(60);
        let mut f = Footsteps::new();
        let mut ring: Rewind<Footsteps> = Rewind::new(16);
        let mut x = 0.0;
        for tick in 0..10u64 {
            f.walk(1, at(x), at(x + 4.0));
            x += 4.0;
            f.tick(&time);
            ring.record(tick, &f);
        }
        let at_five = *ring.get(5).unwrap().1;
        assert_ne!(f, at_five);
        ring.restore(5, &mut f);
        assert_eq!(f, at_five);
        let (mut a, mut b) = (StateHash::new(), StateHash::new());
        f.hash_into(&mut a);
        at_five.hash_into(&mut b);
        assert_eq!(a.finish(), b.finish());
    }

    #[test]
    fn two_runs_hash_the_same_and_nothing_allocates() {
        let time = Time::new(60);
        let run = || {
            let mut f = Footsteps::new();
            for i in 0..200 {
                f.walk(i % 3, at(i as f32), at(i as f32 + 2.5));
                f.tick(&time);
            }
            let mut h = StateHash::new();
            f.hash_into(&mut h);
            h.finish()
        };
        assert_eq!(run(), run());

        let mut f = Footsteps::new();
        let before = alloc_count();
        for i in 0..400 {
            f.walk(i % 8, at(i as f32), at(i as f32 + 5.0));
            f.tick(&time);
            let mut h = StateHash::new();
            f.hash_into(&mut h);
            let _ = f.steps().count();
        }
        assert_eq!(alloc_count() - before, 0);
    }
}
