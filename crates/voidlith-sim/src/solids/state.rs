//! Moving Solids as simulation state: a snapshot of the store, putting one back, and the
//! store's part of a state hash.

#[cfg(feature = "sim-actors")]
use super::{Crush, MAX_CRUSHES};
use super::path::Follower;
use super::{MovingSolids, Shape, Slot};
use crate::sim::StateHash;

/// The Moving Solids at one moment: every record, the free list, the reports that wait, and
/// the mark of the pixel pools. Holds no memory while no solid was ever made.
#[derive(Debug, Default)]
#[doc(hidden)]
pub struct SolidsSnapshot {
    slots: Vec<Slot>,
    free: Vec<u16>,
    #[cfg(feature = "sim-actors")]
    crushes: Vec<Crush>,
    paths: Vec<Option<Follower>>,
    /// Names the two pools of the pixel shapes as they were. The pools are not copied: the
    /// store's log takes them back to this mark.
    shapes: u64,
}

impl Clone for SolidsSnapshot {
    fn clone(&self) -> Self {
        let mut out = SolidsSnapshot::default();
        out.clone_from(self);
        out
    }

    fn clone_from(&mut self, from: &Self) {
        self.slots.clone_from(&from.slots);
        self.free.clone_from(&from.free);
        #[cfg(feature = "sim-actors")]
        self.crushes.clone_from(&from.crushes);
        self.paths.clone_from(&from.paths);
        self.shapes = from.shapes;
    }
}

impl MovingSolids {
    /// Copies the state into `into`, reusing its memory.
    #[doc(hidden)]
    pub fn save(&self, into: &mut SolidsSnapshot) {
        into.slots.clear();
        into.slots.extend_from_slice(&self.slots);
        // Room for the longest free list and the fullest tick of reports there can be, so
        // that a snapshot kept in a ring allocates nothing when it is next written.
        into.free.clear();
        into.free.reserve(self.slots.len());
        into.free.extend_from_slice(&self.free);
        #[cfg(feature = "sim-actors")]
        {
            into.crushes.clear();
            if !self.crushes.is_empty() {
                into.crushes.reserve(MAX_CRUSHES);
            }
            into.crushes.extend_from_slice(&self.crushes);
        }
        into.paths.clone_from(&self.paths);
        into.shapes = self.log.mark();
    }

    /// Can `restore` take the solids back to `from`? Not if a pixel shape was made or removed
    /// since and `keep_edits` keeps less than that, or a World Save was loaded since. Cheap,
    /// and allocates nothing.
    #[doc(hidden)]
    pub fn can_restore(&self, from: &SolidsSnapshot) -> bool {
        self.log.reaches(from.shapes)
    }

    /// Puts a saved state back: the records, with the generations and the free list, so that
    /// a replay hands out the same ids, the reports, and the pixel pools. The caller asks
    /// `can_restore` first; if it cannot be done, nothing changes.
    #[doc(hidden)]
    pub fn restore(&mut self, from: &SolidsSnapshot) {
        debug_assert!(self.can_restore(from), "restore of Moving Solids without can_restore");
        let pools_before = self.log.mark();
        if !self.log.seek(from.shapes, &mut self.masks, &mut self.texels) {
            return;
        }
        if from.shapes != pools_before {
            self.shape_version = crate::types::Version::next();
        }
        if !from.slots.is_empty() {
            self.reserve();
        }
        self.slots.clear();
        self.slots.extend_from_slice(&from.slots);
        self.free.clear();
        self.free.extend_from_slice(&from.free);
        self.paths.clone_from(&from.paths);
        #[cfg(feature = "sim-actors")]
        {
            self.crushes.clear();
            self.crushes.extend_from_slice(&from.crushes);
        }
        self.records_replaced();
    }

    /// Adds the solids to a state hash: each slot's generation and record, a pixel shape's
    /// mask and pixels, the free list and the reports that wait.
    #[doc(hidden)]
    pub fn hash_into(&self, hash: &mut StateHash) {
        // Nothing while no solid was ever made: such a world hashes as if the store were not there.
        if self.slots.is_empty() {
            return;
        }
        hash.write_pod(&[6u32, self.slots.len() as u32]);
        for (i, slot) in self.slots.iter().enumerate() {
            hash.write_pod(&slot.generation);
            let Some(solid) = &slot.solid else { continue };
            hash.write_debug(solid);
            if let Some(Some(follower)) = self.paths.get(i) {
                follower.hash_into(hash);
            }
            if let (Shape::Pixels { first, count, .. }, Some(mask)) = (solid.shape, self.mask(i)) {
                hash.write(bytemuck::cast_slice(mask.words));
                for px in self.texels.span(first, count as usize) {
                    hash.write(&px.rgba);
                    hash.write(&[px.material.id()]);
                }
            }
        }
        hash.write_pod(&(self.free.len() as u32));
        hash.write(bytemuck::cast_slice(&self.free));
        #[cfg(feature = "sim-actors")]
        {
            hash.write_pod(&(self.crushes.len() as u32));
            for crush in &self.crushes {
                hash.write_debug(crush);
            }
        }
        #[cfg(not(feature = "sim-actors"))]
        hash.write_pod(&0u32);
    }
}

#[cfg(all(test, feature = "sim-actors"))]
mod tests {
    use super::*;
    use crate::actors::{Actor, Actors, ActorsSnapshot};
    use crate::sim::StateHash;
    use crate::solids::{MovingSolid, MovingSolids, SolidId, SolidPixel};
    use crate::test_alloc::alloc_count;
    use crate::world::materials::Material;
    use crate::world::World;
    use glam::{IVec2, UVec2, Vec2};

    fn tick(world: &mut World, actors: &mut Actors) {
        world.step_solids(actors);
        actors.step(world, &[], 1000.0 / 60.0);
    }

    fn hash(solids: &MovingSolids) -> u64 {
        let mut hash = StateHash::new();
        solids.hash_into(&mut hash);
        hash.finish()
    }

    /// A triangle of pixels, each with a colour of its own, sand on its top row.
    fn triangle(n: u8) -> impl FnMut(u32, u32) -> Option<SolidPixel> {
        move |x, y| {
            (x <= y).then_some(SolidPixel {
                rgba: [n, x as u8, y as u8, 255],
                material: if y == 0 { Material::Sand } else { Material::Rock },
            })
        }
    }

    /// What a game can read of every solid, and the store's hash.
    type Seen = (Vec<(SolidId, MovingSolid)>, Vec<Vec<(UVec2, SolidPixel)>>, Vec<Crush>, u64);

    fn seen(solids: &MovingSolids) -> Seen {
        (
            solids.iter().collect(),
            solids.iter().map(|(id, _)| solids.pixels(id).collect()).collect(),
            solids.crushes().to_vec(),
            hash(solids),
        )
    }

    #[test]
    fn a_restored_store_reads_as_it_did_and_replays_to_the_same_ids_and_the_same_state() {
        let mut world = World::new();
        world.solids.keep_edits(1 << 12);
        let mut actors = Actors::new(4);
        // A crusher that pins a floating actor against a post, two shapes of pixels, and a
        // box that is removed before the save, so that a freed slot is part of what is saved.
        world.solids.add_box(IVec2::new(30, 0), UVec2::new(10, 20)).unwrap();
        let gone = world.solids.add_box(IVec2::new(0, 100), UVec2::new(4, 4)).unwrap();
        let crusher = world.solids.add_box(IVec2::new(0, 0), UVec2::new(10, 20)).unwrap();
        let drifting = world.solids.add_pixels_with(IVec2::new(100, 0), UVec2::new(70, 20), triangle(1)).unwrap();
        let small = world.solids.add_pixels_with(IVec2::new(200, 0), UVec2::new(9, 9), triangle(2)).unwrap();
        let victim = actors
            .spawn(Actor {
                gravity: 0.0,
                ..Actor::at(Vec2::new(20.0, 10.0))
            })
            .unwrap();
        world.solids.set_velocity(crusher, Vec2::new(1.0, 0.0));
        world.solids.set_velocity(drifting, Vec2::new(-0.5, 0.25));
        for _ in 0..20 {
            tick(&mut world, &mut actors);
        }
        assert!(world.solids.remove(gone));
        assert_eq!(
            world.solids.crushes().iter().map(|c| (c.solid, c.actor)).collect::<Vec<_>>(),
            [(crusher, victim)],
            "the save holds a report that waits"
        );

        let (mut saved, mut saved_actors) = (SolidsSnapshot::default(), ActorsSnapshot::default());
        world.solids.save(&mut saved);
        actors.save(&mut saved_actors);
        let then = seen(&world.solids);

        // The first run goes on: solids are made, one in the freed slot, a shape is removed,
        // the crusher turns and everything moves.
        let play = |world: &mut World, actors: &mut Actors| {
            let made = [
                world.solids.add_box(IVec2::new(0, 200), UVec2::new(8, 8)).unwrap(),
                world.solids.add_pixels_with(IVec2::new(300, 0), UVec2::new(5, 5), triangle(3)).unwrap(),
            ];
            assert!(world.solids.remove(small));
            world.solids.set_velocity(crusher, Vec2::new(-1.0, 0.5));
            for _ in 0..10 {
                tick(world, actors);
            }
            (made, seen(&world.solids), format!("{:?}", actors.get(victim).unwrap()))
        };
        let first = play(&mut world, &mut actors);
        assert_ne!(first.1, then);
        assert!(first.1.2.is_empty(), "the crusher let go");

        world.solids.clear();
        let other = world.solids.add_pixels_with(IVec2::new(0, 0), UVec2::new(30, 30), triangle(4)).unwrap();
        world.solids.set_velocity(other, Vec2::new(2.0, 2.0));
        tick(&mut world, &mut actors);
        let mut later = SolidsSnapshot::default();
        world.solids.save(&mut later);
        let later_seen = seen(&world.solids);

        for (snapshot, expected) in [(&saved, &then), (&later, &later_seen), (&saved, &then)] {
            assert!(world.solids.can_restore(snapshot));
            world.solids.restore(snapshot);
            assert_eq!(&seen(&world.solids), expected, "back, forward and back again, as a scrubber goes");
        }
        assert_eq!((world.solids.get(gone), world.solids.len()), (None, 4));

        actors.restore(&saved_actors);
        let again = play(&mut world, &mut actors);
        assert_eq!(again, first, "the replay is the first run again, down to the ids it hands out");
        assert!(!world.solids.can_restore(&later), "the replay replaced the future that snapshot was of");
        assert!(world.solids.can_restore(&saved));
    }

    #[test]
    fn a_query_finds_a_restored_solid_before_the_next_step() {
        let mut solids = MovingSolids::default();
        let far = solids.add_box(IVec2::new(1000, 1000), UVec2::new(10, 10)).unwrap();
        let (mut with_far, mut with_none) = (SolidsSnapshot::default(), SolidsSnapshot::default());
        solids.save(&mut with_far);
        assert!(solids.remove(far));
        solids.save(&mut with_none);
        solids.add_box(IVec2::new(0, 0), UVec2::new(10, 10)).unwrap();
        let (there, here) = (Vec2::new(1005.0, 1005.0), Vec2::new(5.0, 5.0));
        assert!(!solids.solid(there) && solids.solid(here));

        solids.restore(&with_far);
        assert!(solids.solid(there) && solids.overlaps(there, there + Vec2::ONE), "the solid is where the snapshot had it");
        assert!(!solids.solid(here) && solids.len() == 1 && solids.get(far).is_some());

        solids.restore(&with_none);
        assert!(solids.is_empty() && !solids.solid(there) && !solids.solid(here) && solids.get(far).is_none());
    }

    #[test]
    fn a_snapshot_of_another_store_with_pixel_shapes_is_refused() {
        let (mut ours, mut theirs) = (MovingSolids::default(), MovingSolids::default());
        ours.add_pixels_with(IVec2::ZERO, UVec2::new(4, 4), triangle(1)).unwrap();
        theirs.add_pixels_with(IVec2::ZERO, UVec2::new(30, 30), triangle(2)).unwrap();
        let mut snapshot = SolidsSnapshot::default();
        theirs.save(&mut snapshot);
        assert!(theirs.can_restore(&snapshot) && !ours.can_restore(&snapshot), "its records name pixels that only the other store's pools hold");
    }

    #[test]
    fn a_store_that_never_held_a_solid_adds_nothing_to_a_hash_and_its_snapshot_holds_no_memory() {
        let mut solids = MovingSolids::default();
        solids.keep_edits(1 << 16);
        solids.clear();
        let mut state = StateHash::new();
        state.write(b"the state before the solids");
        let before = state.finish();
        solids.hash_into(&mut state);
        assert_eq!(state.finish(), before);

        let mut snapshot = SolidsSnapshot::default();
        solids.save(&mut snapshot);
        assert_eq!((snapshot.slots.capacity(), snapshot.free.capacity(), snapshot.crushes.capacity()), (0, 0, 0));
        assert!(solids.can_restore(&snapshot) && solids.can_restore(&SolidsSnapshot::default()));
        solids.restore(&snapshot);
        assert!(solids.is_empty());

        // Once one was made it is in the hash, and stays in it when it is gone: the id the
        // next solid gets is state.
        let empty = hash(&solids);
        let id = solids.add_box(IVec2::ZERO, UVec2::new(4, 4)).unwrap();
        let held = hash(&solids);
        assert!(solids.remove(id));
        let after = hash(&solids);
        assert!(empty != held && held != after && after != empty);
    }

    #[test]
    fn the_hash_tells_apart_shapes_that_differ_in_one_pixel() {
        let store = |odd: Option<SolidPixel>, hole: bool| {
            let mut solids = MovingSolids::default();
            let rock = SolidPixel {
                rgba: [9, 9, 9, 255],
                material: Material::Rock,
            };
            solids
                .add_pixels_with(IVec2::ZERO, UVec2::new(70, 3), |x, y| if (x, y) == (65, 2) { odd.or((!hole).then_some(rock)) } else { Some(rock) })
                .unwrap();
            hash(&solids)
        };
        let plain = store(None, false);
        assert_eq!(plain, store(None, false), "equal stores hash equal");
        assert_ne!(
            plain,
            store(
                Some(SolidPixel {
                    rgba: [9, 9, 8, 255],
                    material: Material::Rock
                }),
                false
            ),
            "one pixel's colour"
        );
        assert_ne!(
            plain,
            store(
                Some(SolidPixel {
                    rgba: [9, 9, 9, 255],
                    material: Material::Sand
                }),
                false
            ),
            "one pixel's material"
        );
        assert_ne!(plain, store(None, true), "one pixel missing");
    }

    #[test]
    fn with_nothing_kept_a_restore_crosses_a_box_coming_or_going_and_not_a_shape_of_pixels() {
        let mut solids = MovingSolids::default();
        let slab = solids.add_box(IVec2::ZERO, UVec2::new(8, 8)).unwrap();
        let mut boxes = SolidsSnapshot::default();
        solids.save(&mut boxes);
        assert!(solids.remove(slab));
        solids.add_box(IVec2::new(20, 0), UVec2::new(8, 8)).unwrap();
        assert!(solids.can_restore(&boxes), "boxes keep nothing in the pools");

        let shape = solids.add_pixels_with(IVec2::new(40, 0), UVec2::new(6, 6), triangle(1)).unwrap();
        assert!(!solids.can_restore(&boxes), "a shape of pixels was made since");
        let mut shaped = SolidsSnapshot::default();
        solids.save(&mut shaped);
        solids.set_velocity(shape, Vec2::new(1.0, 0.0));
        assert!(solids.can_restore(&shaped), "moving it changes no pool");
        assert!(solids.remove(shape));
        assert!(!solids.can_restore(&shaped), "it was removed since");

        // The same with edits kept is crossed both ways.
        solids.keep_edits(1 << 10);
        let mut empty = SolidsSnapshot::default();
        solids.save(&mut empty);
        let shape = solids.add_pixels_with(IVec2::new(40, 0), UVec2::new(6, 6), triangle(1)).unwrap();
        let read: Vec<_> = solids.pixels(shape).collect();
        solids.save(&mut shaped);
        solids.clear();
        assert!(solids.can_restore(&empty) && solids.can_restore(&shaped));
        solids.restore(&shaped);
        assert_eq!(solids.pixels(shape).collect::<Vec<_>>(), read);
        solids.restore(&empty);
        assert!(solids.get(shape).is_none() && solids.len() == 1);
    }

    /// Rule R4 for the solids as state: with edits kept, shapes of pixels that come and go, a
    /// ring of snapshots written every tick, restores back and forward and the hash allocate
    /// nothing once warm.
    #[test]
    fn snapshots_restores_and_shapes_that_come_and_go_allocate_nothing_once_warm() {
        let mut world = World::new();
        world
            .create_terrain(800, 200, Vec2::ZERO, 10)
            .generate_materials(|_, y| (y >= 150).then_some(([90, 80, 70, 255], Material::Rock)));
        world.solids.keep_edits(1 << 15);
        let mut actors = Actors::new(128);
        // More actors under a press than the Crush list holds, so that snapshots hold a full list.
        for i in 0..80 {
            actors.spawn(Actor::at(Vec2::new(10.0 + i as f32 * 8.0, 150.0))).unwrap();
        }
        let press = |solids: &mut MovingSolids| {
            let press = solids.add_box(IVec2::new(0, 100), UVec2::new(700, 10)).unwrap();
            solids.set_velocity(press, Vec2::new(0.0, 1.5));
        };
        // Removes every shape of pixels and makes two new ones: edits a restore has to cross.
        let reshape = |solids: &mut MovingSolids, n: usize| {
            let mut old = [None; 4];
            for (slot, (id, _)) in old.iter_mut().zip(solids.iter().filter(|(_, s)| s.pixels > 0)) {
                *slot = Some(id);
            }
            for id in old.into_iter().flatten() {
                solids.remove(id);
            }
            solids.add_pixels_with(IVec2::new(400 + (n % 50) as i32, -100), UVec2::new(32, 16), triangle(1)).unwrap();
            solids.add_pixels_with(IVec2::new(500, -300 + (n % 30) as i32), UVec2::new(120, 100), triangle(2)).unwrap();
        };
        press(&mut world.solids);
        reshape(&mut world.solids, 0);
        let mut ring: Vec<SolidsSnapshot> = (0..16).map(|_| SolidsSnapshot::default()).collect();
        for slot in &mut ring {
            world.solids.save(slot);
        }
        let (mut restored, mut refused, mut full) = (0, 0, false);
        let mut run = |ticks: std::ops::Range<usize>| {
            for n in ticks {
                world.solids.save(&mut ring[n % 16]);
                if n % 7 == 0 {
                    reshape(&mut world.solids, n);
                }
                if n % 31 == 0 {
                    world.solids.clear();
                    press(&mut world.solids);
                    reshape(&mut world.solids, n);
                }
                tick(&mut world, &mut actors);
                full |= world.solids.crushes().len() == MAX_CRUSHES;
                std::hint::black_box(hash(&world.solids));
                if n % 11 == 5 {
                    // Back as far as the ring goes, then forward again, as a scrubber goes.
                    for back in [15, 9, 3, 12] {
                        let snapshot = &ring[(n - back) % 16];
                        if world.solids.can_restore(snapshot) {
                            world.solids.restore(snapshot);
                            restored += 1;
                        } else {
                            refused += 1;
                        }
                    }
                }
            }
        };
        run(16..200);
        let before = alloc_count();
        run(200..900);
        let after = alloc_count();
        assert_eq!(after - before, 0, "the solids as state allocated {} times once warm", after - before);
        assert!(restored > 100 && refused > 0 && full, "{restored} restores, {refused} refused, a full Crush list: {full}");
    }
}
