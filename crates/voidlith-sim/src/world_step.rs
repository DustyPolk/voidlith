//! One tick of the world by itself: the one list of the steps that move a `World`, in their
//! order (`step_world`). It is beside `world`, not in it, because a build without the
//! `sim-world` feature has no `world` and still runs the tick's hooks in this order.
//!
//! The engine's tick runs it for the live world, with what a game adds between the steps
//! (the weather, `Game::update`, the scripts, the actors, sound, particles and the fluid) in
//! the hooks of `WorldTick`. Foresight's film runs it for its copy of the world with no hooks.
//! Both move a world through this function and no other, so a step added here is in both.

use crate::bubbles::Bubbles;
use crate::sim_state::{ActorsSlot, WorldSlot};

/// What a tick moves, and what it moves it by.
pub struct WorldParts<'a> {
    pub world: &'a mut WorldSlot,
    /// The actors the Moving Solids carry and push.
    pub actors: &'a mut ActorsSlot,
    pub bubbles: &'a Bubbles,
    /// The world's clock in this tick (`Time::world_ticks`).
    pub world_tick: u64,
    pub tick_rate: u32,
    /// The wind along the rows, in pixels a tick (`Settings::wind`).
    pub wind_x: f32,
}

/// A tick that moves a world: where the world is, and what the tick does between the world's
/// own steps. Each hook runs once in a `step_world`, at the place its name says.
pub trait WorldTick {
    fn parts(&mut self) -> WorldParts<'_>;

    /// After the Wave Field moved, before the Moving Solids' clocks are set.
    fn after_waves(&mut self) {}

    /// After the Moving Solids' clocks are set, before the materials move.
    fn before_materials(&mut self) {}

    /// After the materials moved, with the blasts, sparks and arcs of the step still listed
    /// (`Terrain::fluid_blasts`, `Terrain::sparks`, `Terrain::arcs`), for a tick that shows
    /// them. It reads the world and leaves it as it is: `step_world` drops the game's
    /// blasts after it.
    fn after_materials(&mut self) {}

    /// After the Moving Solids and the Fragments moved.
    fn after_solids(&mut self) {}
}

/// Moves a world on by one tick: the kept sky line, the Wave Field, the Moving Solids' clocks, the materials,
/// the animated tiles' clock, then the Moving Solids and the Fragments. Without the
/// `sim-world` feature only the hooks run.
pub fn step_world(tick: &mut impl WorldTick) {
    #[cfg(feature = "sim-world")]
    {
        let p = tick.parts();
        // An edit made between ticks reaches the kept sky line here, before the weather's rain
        // reads it in `after_waves`: a session loaded or rewound there starts from the same line.
        p.world.update_sky_line();
        p.world.waves.tick(p.bubbles);
    }
    tick.after_waves();
    #[cfg(feature = "sim-world")]
    {
        let p = tick.parts();
        p.world.solids.clock(p.bubbles);
    }
    tick.before_materials();
    #[cfg(feature = "sim-world")]
    {
        let p = tick.parts();
        p.world.simulate_materials(p.world_tick, p.wind_x, p.bubbles);
    }
    tick.after_materials();
    #[cfg(feature = "sim-world")]
    {
        let p = tick.parts();
        if let Some(terrain) = &mut p.world.terrain {
            terrain.clear_explosions();
        }
        p.world.set_tile_clock_ticks(p.world_tick, p.tick_rate);
        p.world.step_solids(p.actors);
    }
    tick.after_solids();
}
