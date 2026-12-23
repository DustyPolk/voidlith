//! Pure-CPU deterministic simulation crate for `voidlith`.
//!
//! Contains `SimState`, `World` (terrain, pixel grid, Fragments, materials, fields, events,
//! current, contact, growth, thrown pixels, tilemaps, sky line, walk map, pathfinding, glow,
//! Moving Solids, Level data), actors, lights, weather, fx, time/bubbles, noises, input data,
//! pure asset/Tiled decoders, and shared value types — with zero `wgpu`, `winit`, audio,
//! gamepad, or scripting dependencies.

/// Implements `Clone` for a struct field by field, with a `clone_from` that copies each field
/// into the memory it already has (`Vec::clone_from` and the like); a derived `Clone` has a
/// `clone_from` that makes every field anew. A copy of a world into a world kept for it
/// (`World::copy_from`, for Foresight's film) allocates nothing because of it. Every field is
/// named, so a field added to the struct and not to this list does not compile.
#[cfg(feature = "sim-world")]
macro_rules! clone_in_place {
    ($name:ident { $($(#[$attr:meta])* $field:ident),* $(,)? }) => {
        impl Clone for $name {
            fn clone(&self) -> Self {
                let $name { $($(#[$attr])* $field),* } = self;
                $name { $($(#[$attr])* $field: $field.clone()),* }
            }

            fn clone_from(&mut self, from: &Self) {
                let $name { $($(#[$attr])* $field),* } = from;
                $($(#[$attr])* self.$field.clone_from($field);)*
            }
        }
    };
}

#[cfg(feature = "sim-actors")]
pub mod actors;
pub mod assets;
pub mod bubbles;
pub mod camera;
pub mod color;
pub mod error_sink;
pub mod files;
pub mod fx;
pub mod image_diff;
pub mod input;
#[cfg(any(feature = "tiled", feature = "save"))]
pub mod level;
pub mod lights;
pub mod locale;
pub mod menu;
#[cfg(feature = "sim-actors")]
pub mod noise;
pub mod prefs;
#[cfg(feature = "save")]
pub mod save_container;
#[cfg(feature = "sim-actors")]
pub mod script_materials;
pub mod setting_names;
pub mod shader_prep;
pub mod sim;
pub mod sim_state;
#[cfg(feature = "sim-world")]
pub mod solids;
#[doc(hidden)]
pub mod stamp;
pub mod step_sim;
mod text_field;
#[cfg(feature = "tiled")]
pub mod tiled;
pub mod time;
pub mod time_ring;
pub mod transition;
pub mod tween;
pub mod types;
pub mod view;
#[cfg(feature = "sim-weather")]
pub mod weather;
pub mod wind;
pub mod workers;
#[cfg(feature = "sim-world")]
pub mod world;
pub mod world_step;

#[cfg(test)]
pub(crate) mod test_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    }

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;

    pub(crate) fn alloc_count() -> u64 {
        ALLOCATIONS.with(|c| c.get())
    }
}
