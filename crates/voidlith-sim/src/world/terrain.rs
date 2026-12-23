//! Destructible terrain: a world-space pixel grid that can be carved and painted.
//! All state lives on the CPU for collision, simulation and queries; the renderer keeps
//! a lazy GPU mirror (`TerrainGpu`) and uploads changed rectangles once per frame.

use super::contact::{Contact, ContactSim};
use super::current::{Current, CurrentSim};
#[cfg(feature = "save")]
use super::current::CurrentSave;
use super::events::MaterialEvents;
use super::fields::{DEFAULT_FIELD_REGIONS, Field, Fields};
#[cfg(feature = "rewind")]
use super::fields::FieldsSnapshot;
#[cfg(feature = "save")]
use super::fields::FieldChunkSave;
use super::growth::GrowthSim;
use super::materials::{Fire, LIQUID, Material, MaterialDef, MaterialTable, MaterialsSim, Reaction, Spark, TerrainMaterialsUniform};
#[cfg(feature = "save")]
use super::materials::{FireSave, MaterialDefSave, ReactionSave};
use super::pixel_grid::PixelGrid;
#[cfg(feature = "rewind")]
pub(crate) use super::pixel_grid::FragmentsSnapshot;
pub(crate) use super::pixel_grid::Piece;
#[cfg(feature = "save")]
pub use super::pixel_grid::{BlastSave, CursorSave, FragmentsSave};
use super::thrown::{Blast, Flying, Thrown, ThrownSim};
#[cfg(feature = "rewind")]
use super::thrown::ThrownSnapshot;
#[cfg(feature = "save")]
use super::thrown::{FlyingSave, ThrownSave, WaitingBlastSave};
use crate::bubbles::Bubbles;
use crate::sim::StateHash;
use crate::solids::ONE;
use crate::view::View;
use glam::{IVec2, UVec2, Vec2};
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainMeta {
    pub size: (u32, u32),
    pub origin: [f32; 2],
    pub layer: u8,
    pub bevel: f32,
    pub back_dim: f32,
    pub material_steps: u32,
    pub wind: f32,
    pub fire: FireSave,
    pub current: CurrentSave,
    pub thrown: ThrownSave,
    pub ambient_heat: u8,
    pub field_capacity: u32,
    pub thrown_lost: u64,
    pub regions_in_use: bool,
    pub regions_reach: u32,
    pub regions_rising_gas: bool,
    pub regions_soaking: bool,
    pub regions_growing: bool,
    pub regions_seen: u64,
    /// Custom materials appended after the built-in 22 entries.
    pub custom_materials: Vec<MaterialDefSave>,
    /// Built-in or custom material rows that differ from defaults, keyed by material ID.
    pub redefined_materials: Vec<(u8, MaterialDefSave)>,
    /// `Some(all)` when reactions differ from the built-in default table.
    pub reactions: Option<Vec<ReactionSave>>,
    /// Fragment detection, `None` while it is off. Left out of the file then, so a world
    /// that never looked for Fragments saves as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragments: Option<FragmentsSave>,
    /// The blasts the game made with `Terrain::explode` since the last tick, which the next
    /// tick turns into Wave Impulses and fluid. Left out of the file while there are none,
    /// so a world saved with none saves as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_blasts: Vec<WaitingBlastSave>,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainSave {
    pub meta: TerrainMeta,
    /// Full RGBA pixel buffer (`w * h * 4` bytes).
    pub pixels: Vec<u8>,
    /// Optional back-wall RGBA pixel buffer (`w * h * 4` bytes).
    pub back_pixels: Option<Vec<u8>>,
    /// Full material ID grid (`w * h` bytes).
    pub materials: Vec<u8>,
    /// Active sparse `Fields` chunks in `active` iteration order.
    pub field_chunks: Vec<FieldChunkSave>,
    /// Flying pixels currently in the air (`Thrown`).
    pub flying: Vec<FlyingSave>,
}

#[cfg(feature = "save")]
impl TerrainSave {
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<TerrainSave>()
            + self.pixels.len()
            + self.back_pixels.as_ref().map_or(0, Vec::len)
            + self.materials.len()
            + self.field_chunks.iter().map(|c| std::mem::size_of::<FieldChunkSave>() + c.bytes.len()).sum::<usize>()
            + self.flying.len() * std::mem::size_of::<FlyingSave>()
            + self.meta.waiting_blasts.len() * std::mem::size_of::<WaitingBlastSave>()
    }
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// One removed pixel, reported so games can spawn debris.
#[derive(Copy, Clone)]
pub struct Removed {
    pub pos: Vec2,
    pub rgb: [u8; 3],
    /// The pixel was glowing material.
    pub glow: bool,
}

/// How a terrain finds its Fragments, the pieces of it that nothing holds any more
/// (`Terrain::set_fragments`). A piece is held while solid pixels connect it, side to
/// side, to an anchor: an edge of the terrain, a solid tile, or a material whose
/// `MaterialDef::anchor` is true, which `Material::Bedrock` is. Sand connects as rock does.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FragmentSettings {
    /// The most pixels one search reaches. A piece of more counts as held, so this is also
    /// the largest Fragment, and it bounds the work of a tick: about twice as many pixels
    /// at most. 16,000. Held to between 64 and 65,536.
    pub search_pixels: u32,
    /// A free piece of fewer pixels crumbles to sand where it is. 8. Held to between 1
    /// and `search_pixels`.
    pub min_pixels: u32,
    /// What each tick adds to the downward speed of a falling Fragment, in pixels a tick.
    /// 0.15, as for thrown pixels (`Thrown::gravity`). Held to between 0 and 16. With 0 a
    /// piece that is cut free hangs in the air as a Moving Solid.
    pub gravity: f32,
}

impl Default for FragmentSettings {
    fn default() -> FragmentSettings {
        FragmentSettings { search_pixels: 16_000, min_pixels: 8, gravity: 0.15 }
    }
}

impl FragmentSettings {
    /// These settings with each value held to its range. A gravity that is not a number
    /// becomes the default.
    #[doc(hidden)]
    pub fn bounded(self) -> FragmentSettings {
        let search_pixels = self.search_pixels.clamp(64, 65_536);
        let gravity = if self.gravity.is_nan() { FragmentSettings::default().gravity } else { self.gravity.clamp(0.0, 16.0) };
        FragmentSettings { search_pixels, min_pixels: self.min_pixels.clamp(1, search_pixels), gravity }
    }
}

#[derive(Clone)]
pub struct Terrain {
    /// World position of the top-left pixel.
    pub origin: Vec2,
    pub layer: u8,
    /// Strength of the lit rim on edges. 0 turns it off.
    pub bevel: f32,
    /// Brightness of the back wall relative to its stored colour.
    pub back_dim: f32,
    /// Heat, moisture and charge, kept only where they differ from rest.
    pub fields: Fields,
    /// How many times a tick the materials move: sand falls this many pixels a tick.
    pub material_steps: u32,
    /// How fire behaves and looks.
    pub fire: Fire,
    /// The wind along the rows, in pixels a tick (to the right; below 0 to the left):
    /// rising and sinking gas drifts with it and flames heat more downwind. `World::simulate_materials`
    /// sets it from the wind it is given (`Settings::wind`) before each tick's simulation. 0 changes nothing.
    pub wind: f32,
    /// How electricity looks.
    pub current: Current,
    /// How thrown matter flies.
    pub thrown: Thrown,
    /// How the terrain is looked at (SPEC 13.3): from above, nothing falls or rises, and
    /// heat, wet, growth and arcs have no up. The world sets it (`World::create_terrain`,
    /// `World::simulate_materials`); a bare terrain is seen from the side.
    view: View,
    /// Encapsulated pixels, materials, edit log, trackers, and region wakeups.
    grid: PixelGrid,
    /// What each material is and how it moves.
    materials: MaterialTable,
    /// Cellular material step state and per-tick fire sparks.
    materials_sim: MaterialsSim,
    /// Electrical discharge scratch buffers and per-tick arc events.
    current_sim: CurrentSim,
    /// Per-tick discharge strike bitmap and contact queries.
    contact_sim: ContactSim,
    /// Per-tick growth telemetry and simulation.
    growth_sim: GrowthSim,
    /// Flying pixels, blast queues, and per-tick explosion events.
    thrown_sim: ThrownSim,
    /// What happened in the materials in the last call to `simulate`.
    events: MaterialEvents,
    /// How many pixels the last GPU upload sent.
    last_upload: Cell<u32>,
    /// CPU-staged back wall pixels (RGBA, `w * h * 4` bytes), allocated on first `generate_back`.
    back_px: Option<Vec<u8>>,
    /// The version of `back_px`, by which GPU mirrors know when to upload it.
    back_gen: crate::types::Version,
    /// Different for every terrain made, so that what is kept from one, such as the sky line
    /// or the renderer's GPU mirror, is not taken for another put in its place.
    id: u64,
}

impl Terrain {
    /// Creates an empty `w` × `h` destructible terrain whose top-left pixel sits at `origin`.
    pub fn new(w: u32, h: u32, origin: Vec2, layer: u8) -> Terrain {
        Terrain {
            origin,
            layer,
            bevel: 0.45,
            back_dim: 0.55,
            fields: Fields::new(w, h, DEFAULT_FIELD_REGIONS),
            material_steps: 1,
            fire: Fire::default(),
            wind: 0.0,
            current: Current::default(),
            thrown: Thrown::default(),
            view: View::Side,
            grid: PixelGrid::new(w, h),
            materials: MaterialTable::new(),
            materials_sim: MaterialsSim::new(),
            current_sim: CurrentSim::new(w, h),
            contact_sim: ContactSim::new(w, h),
            growth_sim: GrowthSim::new(),
            thrown_sim: ThrownSim::new(),
            events: MaterialEvents::new(w, h),
            last_upload: Cell::new(0),
            back_px: None,
            back_gen: Default::default(),
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// How the terrain is looked at (SPEC 13.3). A terrain made by a world takes its view.
    pub fn view(&self) -> View {
        self.view
    }

    /// Looks at the terrain this way. `World::create_terrain` and `World::simulate_materials`
    /// call this; it is for a terrain driven without a world, as tests do.
    pub fn set_view(&mut self, view: View) {
        self.view = view;
    }

    /// `World::copy_from` for a terrain: everything but the history of edits, the terrain's
    /// identity (`id`) included, so that what is kept by it takes the copy for the same
    /// terrain.
    #[cfg(feature = "foresight")]
    pub(crate) fn copy_from(&mut self, from: &Terrain) {
        let Terrain {
            origin,
            layer,
            bevel,
            back_dim,
            fields,
            material_steps,
            fire,
            wind,
            current,
            thrown,
            view,
            grid,
            materials,
            materials_sim,
            current_sim,
            contact_sim,
            growth_sim,
            thrown_sim,
            events,
            last_upload,
            back_px,
            back_gen,
            id,
        } = from;
        (self.origin, self.layer, self.bevel, self.back_dim) = (*origin, *layer, *bevel, *back_dim);
        self.fields.clone_from(fields);
        (self.material_steps, self.fire, self.wind, self.current, self.thrown) = (*material_steps, *fire, *wind, *current, *thrown);
        self.view = *view;
        self.grid.copy_from(grid);
        self.materials.clone_from(materials);
        self.materials_sim.clone_from(materials_sim);
        self.current_sim.clone_from(current_sim);
        self.contact_sim.clone_from(contact_sim);
        self.growth_sim.clone_from(growth_sim);
        self.thrown_sim.clone_from(thrown_sim);
        self.events.clone_from(events);
        self.last_upload.set(last_upload.get());
        self.back_px.clone_from(back_px);
        (self.back_gen, self.id) = (*back_gen, *id);
    }

    /// Keeps the last `pixels` changed pixels so that carving, scorching, painting and
    /// the movement of materials can be undone with `undo_edits`. 0, the default, keeps
    /// none. Each pixel kept takes 12 bytes. A grain of sand that moves changes two pixels.
    pub fn keep_edits(&mut self, pixels: usize) {
        self.grid.keep_edits(pixels);
    }

    /// The present state of the terrain, as a number to hand to `undo_edits` later.
    pub fn edit_mark(&self) -> u64 {
        self.grid.edit_mark()
    }

    /// Whether `undo_edits(mark)` would succeed.
    pub fn can_undo_edits(&self, mark: u64) -> bool {
        self.grid.can_undo_edits(mark)
    }

    /// Takes the terrain to how it was at `mark`: back, or forward again to a mark that an
    /// earlier call went back past, as long as nothing was edited in between. Returns
    /// false, changing nothing, if more pixels changed since than `keep_edits` keeps, or
    /// if the terrain was regenerated.
    ///
    /// It takes back pixels only. With Fragment detection on (`set_fragments`), a pixel
    /// that was lifted out as a Fragment comes back while the Fragment stays in
    /// `World::solids`, and what was waiting to be looked at is not put back: a game that
    /// calls this itself removes those Fragments too. An engine rewind does all three.
    pub fn undo_edits(&mut self, mark: u64) -> bool {
        self.grid.undo_edits(mark)
    }

    /// Adds every pixel to a state hash, and what it is made of if any pixel is not rock.
    pub fn hash_into(&self, hash: &mut StateHash) {
        self.grid.hash_into(hash);
        self.fields.hash_into(hash);
        self.thrown_sim.hash_into(hash);
        self.grid.hash_fragments(hash);
    }

    /// Sets how many regions of 16 by 16 pixels can hold heat, moisture and charge at
    /// once (4,096 when a terrain is made, 768 bytes each). It makes the pool anew, which
    /// allocates, and forgets every value: call it before the game starts.
    pub fn set_field_capacity(&mut self, regions: usize) {
        let (w, h) = self.size();
        let ambient = self.fields.ambient_heat();
        self.fields = Fields::new(w, h, regions);
        self.fields.set_ambient_heat(ambient);
    }

    /// Copies heat, moisture and charge for an engine snapshot.
    #[cfg(feature = "rewind")]
    pub(crate) fn save_fields(&self, into: &mut FieldsSnapshot) {
        self.fields.save(into);
    }

    /// Puts back heat, moisture and charge from an engine snapshot.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore_fields(&mut self, from: &FieldsSnapshot) {
        self.fields.restore(from);
    }

    /// Copies what is in the air for an engine snapshot, into room it already has once warm.
    #[cfg(feature = "rewind")]
    pub(crate) fn save_thrown(&self, into: &mut ThrownSnapshot) {
        self.thrown_sim.save(into);
    }

    /// Puts back what was in the air from an engine snapshot.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore_thrown(&mut self, from: &ThrownSnapshot) {
        self.thrown_sim.restore(from);
    }

    /// Copies what Fragment detection keeps from tick to tick for an engine snapshot, into
    /// room it already has once warm.
    #[cfg(feature = "rewind")]
    pub(crate) fn save_fragments(&self, into: &mut FragmentsSnapshot) {
        self.grid.save_fragments(into);
    }

    /// Puts back what Fragment detection kept from an engine snapshot. The settings stay as
    /// they are: a rewind does not turn detection on or off.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore_fragments(&mut self, from: &FragmentsSnapshot) {
        self.grid.restore_fragments(from);
    }

    /// Captures all deterministic terrain state (pixels, back wall, materials, fields,
    /// flying pixels, and Fragment detection) into a self-contained World Save DTO.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> TerrainSave {
        let (custom_materials, redefined_materials, reactions) = self.materials.to_save();
        let (in_use, reach, rising_gas, soaking, growing, seen) = self.grid.export_region_flags();
        let (flying, thrown_lost, waiting_blasts) = self.thrown_sim.to_save();
        let meta = TerrainMeta {
            size: self.size(),
            origin: self.origin.into(),
            layer: self.layer,
            bevel: self.bevel,
            back_dim: self.back_dim,
            material_steps: self.material_steps,
            wind: self.wind,
            fire: self.fire.to_save(),
            current: self.current.to_save(),
            thrown: self.thrown.to_save(),
            ambient_heat: self.fields.ambient_heat(),
            field_capacity: self.fields.capacity() as u32,
            thrown_lost,
            regions_in_use: in_use,
            regions_reach: reach as u32,
            regions_rising_gas: rising_gas,
            regions_soaking: soaking,
            regions_growing: growing,
            regions_seen: seen,
            custom_materials,
            redefined_materials,
            reactions,
            fragments: self.grid.fragments_save(),
            waiting_blasts,
        };
        TerrainSave {
            meta,
            pixels: self.grid.px().to_vec(),
            back_pixels: self.back_px.clone(),
            materials: self.grid.mat().to_vec(),
            field_chunks: self.fields.to_save(),
            flying,
        }
    }

    /// Validates a saved terrain payload without mutating any live state.
    #[cfg(feature = "save")]
    pub fn check_save(save: &TerrainSave) -> Result<(), String> {
        let (w, h) = save.meta.size;
        if w == 0 || h == 0 {
            return Err(format!("world save terrain has zero dimension {w}x{h}"));
        }
        let pixels = (w as usize)
            .checked_mul(h as usize)
            .ok_or_else(|| format!("world save terrain dimensions {w}x{h} overflow"))?;
        let rgba_len = pixels
            .checked_mul(4)
            .ok_or_else(|| format!("world save terrain byte size for {w}x{h} overflows"))?;
        if save.pixels.len() != rgba_len {
            return Err(format!(
                "world save terrain pixel buffer length {} does not match {}x{}x4 ({})",
                save.pixels.len(),
                w,
                h,
                rgba_len
            ));
        }
        if save.materials.len() != pixels {
            return Err(format!(
                "world save terrain material buffer length {} does not match {}x{} ({})",
                save.materials.len(),
                w,
                h,
                pixels
            ));
        }
        if let Some(back) = &save.back_pixels
            && back.len() != rgba_len
        {
            return Err(format!(
                "world save terrain back-wall buffer length {} does not match {}x{}x4 ({})",
                back.len(),
                w,
                h,
                rgba_len
            ));
        }
        MaterialTable::check_save(&save.meta.custom_materials, &save.meta.redefined_materials, save.meta.reactions.as_deref())?;
        Fields::check_save(&save.field_chunks, w, h, save.meta.field_capacity)?;
        ThrownSim::check_save(&save.flying, &save.meta.waiting_blasts)?;
        if let Some(fragments) = &save.meta.fragments {
            PixelGrid::check_fragments_save(fragments, w, h)?;
        }
        Ok(())
    }

    /// Reconstructs a `Terrain` from a validated `TerrainSave` with the given undo edit-log
    /// capacity (`World::keep_edits`).
    #[cfg(feature = "save")]
    pub fn from_save(save: &TerrainSave, edit_log_capacity: usize) -> Terrain {
        let m = &save.meta;
        let mut t = Terrain::new(m.size.0, m.size.1, m.origin.into(), m.layer);
        t.bevel = m.bevel;
        t.back_dim = m.back_dim;
        t.material_steps = m.material_steps;
        t.wind = m.wind;
        t.fire = Fire::from_save(&m.fire);
        t.current = Current::from_save(&m.current);
        t.thrown = Thrown::from_save(&m.thrown);
        t.materials.load_save(&m.custom_materials, &m.redefined_materials, m.reactions.as_deref());
        t.grid.keep_edits(edit_log_capacity);
        let region_flags = (m.regions_in_use, m.regions_reach as usize, m.regions_rising_gas, m.regions_soaking, m.regions_growing, m.regions_seen);
        t.grid.restore_raw(&save.pixels, &save.materials, &t.materials, region_flags);
        if let Some(back) = &save.back_pixels {
            t.back_px = Some(back.clone());
            t.back_gen = crate::types::Version::next();
        }
        t.fields.load_save(m.size.0, m.size.1, m.ambient_heat, m.field_capacity, &save.field_chunks);
        t.thrown_sim.load_save(&save.flying, m.thrown_lost, &m.waiting_blasts);
        if let Some(fragments) = &m.fragments {
            t.set_fragments(Some(FragmentSettings {
                search_pixels: fragments.search_pixels,
                min_pixels: fragments.min_pixels,
                gravity: fragments.gravity,
            }));
            t.grid.load_fragments(fragments);
        }
        t
    }

    /// Replaces this terrain in place from a validated `TerrainSave`, keeping its current
    /// edit-log capacity.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &TerrainSave) {
        let cap = self.grid.edit_log_capacity();
        *self = Terrain::from_save(save, cap);
    }

    pub fn size(&self) -> (u32, u32) {
        self.grid.size()
    }

    /// Turns Fragment detection on with these settings, each held to its range, or off
    /// with `None`, which is how a terrain is made. From then on, terrain that a carve, a
    /// blast, burning, melting, a reaction or sand flowing away leaves connected to no
    /// anchor is found within a few ticks, the same ones on every replay. Only a removal
    /// is looked into: what `generate` made floating stays until something beside it goes.
    ///
    /// On takes its memory here, once: a quarter of a byte for each pixel of the terrain
    /// and 12 bytes for each pixel of `search_pixels`. Off frees it, and then a tick does
    /// no work for it. Changing the settings keeps what is waiting to be looked at.
    pub fn set_fragments(&mut self, settings: Option<FragmentSettings>) {
        self.grid.set_fragments(settings.map(FragmentSettings::bounded));
    }

    /// The settings of Fragment detection as they are held, or `None` while it is off.
    pub fn fragments(&self) -> Option<FragmentSettings> {
        self.grid.fragments()
    }

    /// The work Fragment detection did in its last tick: the pixels its searches reached
    /// and the pixels it looked at for a place to begin one. 0 while it is off, and when
    /// nothing was removed.
    pub fn fragment_pixels_searched(&self) -> u32 {
        let (reached, looked) = self.grid.fragment_work();
        reached + looked
    }

    /// One tick of Fragment detection. It looks at the parts of the terrain that lost
    /// solid pixels, up to the tick's share of work, and deals with each free piece it
    /// finds. One of fewer than `FragmentSettings::min_pixels` pixels crumbles to sand.
    /// Any other is offered to `take`: if that returns true the piece is lifted out of the
    /// terrain, as one removal in the edit log, and if false it crumbles too. Nothing
    /// while detection is off or nothing was removed.
    ///
    /// `tile_solid` says whether a solid tile is at a world position: terrain on or beside
    /// one is held. `None` when the world has no tile maps.
    pub(crate) fn break_off(&mut self, tile_solid: Option<&dyn Fn(Vec2) -> bool>, take: impl FnMut(&Piece<'_>) -> bool) {
        self.grid.break_off(&self.materials, self.origin, self.whole_origin(), self.layer, tile_solid, take);
    }

    /// Writes pixels back into the terrain, as a Fragment that landed: each with its four
    /// bytes and its material, as one write in the edit log. `pos` is the world pixel of
    /// the top-left corner of their box, as `Piece::pos` is, and each pixel comes with its
    /// place in that box, top row first. A pixel outside the terrain is left out. A pixel
    /// takes the heat of the place it is written to. Returns how many were written.
    ///
    /// What lies in those pixels is not written over. The liquid the Fragment sank through,
    /// and any sand that fell into it, is moved to the first empty pixel above the Fragment
    /// in the same column, past liquid, gas and powder, so a pool rises by the room the
    /// Fragment takes and loses nothing. Where something firm closes the column above, the
    /// pixel goes below the Fragment in that column. Failing both, it goes to the columns
    /// beside, out from the middle of the Fragment, right before left, as far to each side
    /// as the row of its lowest pixels is not walled off: each such pixel one column further
    /// out than the one before, then one more to each column that had room, nearest first,
    /// so the liquid comes out a row at a time over the pool beside the Fragment. Only when
    /// none of those columns has an empty pixel is what lay there lost.
    #[doc(hidden)]
    pub fn stamp(&mut self, pos: IVec2, pixels: impl Iterator<Item = (UVec2, [u8; 4], Material)> + Clone) -> u32 {
        self.grid.land(pos - self.whole_origin(), pixels, &self.materials)
    }

    /// The share of its speed that a Fragment loses in one step to the liquid it is in, in
    /// 1/65536. `cells` are its pixels in a box whose top-left corner is the world pixel
    /// `pos`. Each pixel that lies in a liquid counts with that liquid's `MaterialDef::drag`,
    /// so a Fragment half in water is slowed half as much as one under it, and one in lava
    /// more than one in water. A terrain that has held no liquid since it was made is not
    /// looked at: the answer is 0 either way.
    #[doc(hidden)]
    pub fn fragment_drag(&self, pos: IVec2, cells: impl Iterator<Item = (u32, u32)>) -> i32 {
        if !self.has_liquid_seen() {
            return 0;
        }
        let corner = pos - self.whole_origin();
        let (mut pixels, mut drag) = (0u64, 0u64);
        for (x, y) in cells {
            pixels += 1;
            if let Some(at) = self.grid.index(corner.x + x as i32, corner.y + y as i32)
                && self.grid.alpha(at) == LIQUID
            {
                let material = self.grid.material_id(at) as usize;
                if self.materials.liquid_phase[material] {
                    drag += (self.materials.drag[material] * ONE as f32) as u64;
                }
            }
        }
        (drag / pixels.max(1)) as i32
    }

    /// Whether this terrain has ever held any `Phase::Liquid` pixel since it was made or
    /// generated. One bitmask test, letting worlds with no liquids skip wave surface scans.
    #[inline]
    pub(crate) fn has_liquid_seen(&self) -> bool {
        let mut liquids = 0u64;
        for id in 0..Material::MAX {
            if self.materials.liquid_phase[id] {
                liquids |= 1u64 << id;
            }
        }
        self.grid.seen_mask() & liquids != 0
    }

    /// Walks up a contiguous column of liquid pixels from `(x, y)` (stopping at air, solid,
    /// or `MAX_SCAN` rows) and returns the world-space centre and material of the top pixel.
    #[inline]
    pub(crate) fn liquid_column_surface(&self, x: i32, y: i32) -> (Vec2, Material) {
        const MAX_SCAN: i32 = 256;
        let mut sy = y;
        let mut steps = 0;
        while sy > 0 && steps < MAX_SCAN && self.liquid_at(x, sy - 1) {
            sy -= 1;
            steps += 1;
        }
        super::probed(steps as u32);
        let mat = self.grid.index(x, sy).map_or(Material::Water, |i| self.grid.material(i));
        (self.origin + Vec2::new(x as f32 + 0.5, sy as f32 + 0.5), mat)
    }

    /// If any liquid pixel lies inside the world box `[min, max)`, returns `(surface_pos,
    /// material)` for the topmost liquid pixel in the box (walking up any contiguous liquid
    /// above it to reach the open-air surface). Zero heap allocations.
    pub(crate) fn liquid_surface_in_box(&self, min: Vec2, max: Vec2) -> Option<(Vec2, Material)> {
        if !self.has_liquid_seen() {
            return None;
        }
        let (w, h) = self.grid.size();
        let a = min - self.origin;
        let b = max - self.origin - Vec2::splat(0.001);
        let x0 = super::floor(a.x).max(0);
        let y0 = super::floor(a.y).max(0);
        let x1 = super::floor(b.x).min(w as i32 - 1);
        let y1 = super::floor(b.y).min(h as i32 - 1);
        if x0 > x1 || y0 > y1 {
            return None;
        }
        let stride_x = ((x1 - x0 + 1) / 24).max(1);
        let stride_y = ((y1 - y0 + 1) / 24).max(1);
        let mut y = y0;
        while y <= y1 {
            let mut sum_x = 0i64;
            let mut count = 0i64;
            let mut sample_x = x0;
            let mut x = x0;
            while x <= x1 {
                if self.liquid_at(x, y) {
                    sum_x += x as i64;
                    count += 1;
                    sample_x = x;
                }
                if x == x1 {
                    break;
                }
                x = (x + stride_x).min(x1);
            }
            if count > 0 {
                let mid_x = (sum_x / count) as i32;
                let chosen_x = if self.liquid_at(mid_x, y) { mid_x } else { sample_x };
                return Some(self.liquid_column_surface(chosen_x, y));
            }
            if y == y1 {
                break;
            }
            y = (y + stride_y).min(y1);
        }
        None
    }

    /// Finds the nearest liquid pixel within `reach` of `center`, walks up its contiguous
    /// liquid column to the open-air surface, and returns `(surface_pos, material, distance)`.
    /// Zero heap allocations.
    pub(crate) fn nearest_liquid_surface(&self, center: Vec2, reach: f32) -> Option<(Vec2, Material, f32)> {
        if !self.has_liquid_seen() || !center.is_finite() || !reach.is_finite() || reach <= 0.0 {
            return None;
        }
        let r = reach.min(96.0);
        let (w, h) = self.grid.size();
        let c = center - self.origin;
        let x0 = super::floor(c.x - r).max(0);
        let y0 = super::floor(c.y - r).max(0);
        let x1 = super::floor(c.x + r).min(w as i32 - 1);
        let y1 = super::floor(c.y + r).min(h as i32 - 1);
        if x0 > x1 || y0 > y1 {
            return None;
        }
        let stride = (r as i32 / 16).clamp(1, 3);
        super::probed((((x1 - x0) / stride + 1) * ((y1 - y0) / stride + 1)) as u32);
        let r2 = r * r;
        let mut best: Option<(f32, i32, i32)> = None;
        let mut y = y0;
        while y <= y1 {
            let dy = (y as f32 + 0.5) - c.y;
            let dy2 = dy * dy;
            if dy2 <= r2 {
                let mut x = x0;
                while x <= x1 {
                    let dx = (x as f32 + 0.5) - c.x;
                    let d2 = dx * dx + dy2;
                    if d2 <= r2
                        && best.is_none_or(|(bd2, by, bx)| d2 < bd2 || (d2 == bd2 && (y, x) < (by, bx)))
                        && self.liquid_at(x, y)
                    {
                        best = Some((d2, y, x));
                    }
                    if x == x1 {
                        break;
                    }
                    x = (x + stride).min(x1);
                }
            }
            if y == y1 {
                break;
            }
            y = (y + stride).min(y1);
        }
        let (d2, by, bx) = best?;
        let (surface, mat) = self.liquid_column_surface(bx, by);
        Some((surface, mat, d2.sqrt()))
    }

    /// The world pixel that the terrain's pixel (0, 0) counts as for a Fragment: the one
    /// its centre is in. A piece is lifted and stamped by this one whole number, so the
    /// two undo each other exactly wherever `origin` is.
    fn whole_origin(&self) -> IVec2 {
        (self.origin + 0.5).floor().as_ivec2()
    }

    /// The world box that covers the terrain pixels `stamp` writes the whole world pixels
    /// from `min` to `max` to, and no others: what `overlaps` is asked for them. It is a
    /// quarter of a pixel inside those pixels, so that rounding reaches no neighbour.
    #[doc(hidden)]
    pub fn stamped_box(&self, min: Vec2, max: Vec2) -> (Vec2, Vec2) {
        let shift = self.origin - self.whole_origin().as_vec2();
        (min + shift + 0.25, max + shift - 0.25)
    }

    /// Does the world box from `min` to `max` lie wholly inside the terrain, by the rule
    /// `stamp` places pixels with? A Moving Solid that stays inside loses no pixel when it
    /// is stamped.
    #[doc(hidden)]
    pub fn contains_box(&self, min: Vec2, max: Vec2) -> bool {
        let (w, h) = self.grid.size();
        let corner = self.whole_origin().as_vec2();
        min.cmpge(corner).all() && max.cmple(corner + Vec2::new(w as f32, h as f32)).all()
    }

    /// Adds the glow of the terrain's pixels within `GLOW_REACH` of the world point `at` to
    /// `sum`, before `emissive_scale` and the strength of global illumination.
    #[doc(hidden)]
    pub fn read_glow(&self, at: Vec2, transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3], sum: &mut [f32; 3]) {
        self.grid.read_glow(self.origin, &self.materials, at, transmittance, sum);
    }

    /// How many cells of 8 by 8 pixels the light the game reads has worked out the glow of,
    /// since the terrain was made: every cell at the first reading, then only those with
    /// pixels changed since the reading before.
    pub fn glow_cells_refreshed(&self) -> u64 {
        self.grid.glow_cells_refreshed()
    }

    /// Fills every pixel from a function of its coordinates. Return `None` for empty space.
    /// The fourth byte is solidity: 255 for normal material, lower values, down to 2,
    /// glow. Every pixel is rock, which stays where it is.
    pub fn generate(&mut self, mut f: impl FnMut(u32, u32) -> Option<[u8; 4]>) {
        self.generate_materials(|x, y| f(x, y).map(|rgba| (rgba, Material::Rock)));
    }

    /// `generate`, saying of each pixel what it is made of as well: rock, which stays
    /// where it is, or a material that moves, such as sand.
    pub fn generate_materials(&mut self, mut f: impl FnMut(u32, u32) -> Option<([u8; 4], Material)>) {
        self.fields.clear();
        self.thrown_sim.clear();
        self.contact_sim.clear(self.grid.width());
        let Terrain { grid, materials, fields, .. } = self;
        grid.reset_with(materials, |x, y| {
            let (v, material) = f(x, y).map_or(([0; 4], Material::Rock), |(c, m)| ([c[0], c[1], c[2], materials.solidity(m, c[3])], m));
            // A material made hotter or colder than the ambient heat, such as ice.
            let heat = materials.made_at(material);
            if heat != 0 && v[3] != 0 {
                fields.set(Field::Heat, x as i32, y as i32, heat);
            }
            // A material that is what another becomes when wet, such as mud, is made wet.
            if v[3] != 0 && materials.made_wet(material) {
                fields.set(Field::Moisture, x as i32, y as i32, 255);
            }
            (v, material)
        });
    }

    /// Makes the one pixel at (`x`, `y`) again, as `generate_materials` makes each pixel of its
    /// terrain: its colour and what it is made of (`None` for empty), at the heat and moisture
    /// the material's row makes it at, as the table is now. For a game that changes a few pixels
    /// of the terrain a level made, or a row that decides how they are made, and does not want
    /// the whole terrain made again. The change goes through the edit log, so a rewind can undo
    /// it like any edit. Outside the terrain, it does nothing.
    pub fn remake_pixel(&mut self, x: u32, y: u32, pixel: Option<([u8; 4], Material)>) {
        let Terrain { grid, materials, fields, .. } = self;
        let (w, h) = grid.size();
        if x >= w || y >= h {
            return;
        }
        let (v, material) = pixel.map_or(([0; 4], Material::Rock), |(c, m)| ([c[0], c[1], c[2], materials.solidity(m, c[3])], m));
        grid.write_pixel((y * w + x) as usize, v, material, materials);
        let (made, wet) = (materials.made_at(material), materials.made_wet(material));
        let solid = v[3] != 0;
        let heat = if solid && made != 0 { made } else { fields.rest(Field::Heat) };
        fields.set(Field::Heat, x as i32, y as i32, heat);
        fields.set(Field::Moisture, x as i32, y as i32, if solid && wet { 255 } else { 0 });
    }

    /// What the pixel at a terrain coordinate is made of, if there is anything there.
    pub fn material_at(&self, x: i32, y: i32) -> Option<Material> {
        self.grid.material_at(x, y)
    }

    /// Fills the back wall: the surface that shows through wherever the terrain is empty or carved.
    /// It is lit and shadowed but never blocks anything. Return `None` for open sky.
    /// Staged on the CPU and uploaded lazily by the renderer on the next draw.
    pub fn generate_back(&mut self, mut f: impl FnMut(u32, u32) -> Option<[u8; 3]>) {
        let (w, h) = self.grid.size();
        let len = (w * h * 4) as usize;
        let data = self.back_px.get_or_insert_with(|| vec![0u8; len]);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let v = f(x, y).map_or([0; 4], |c| [c[0], c[1], c[2], 255]);
                data[i..i + 4].copy_from_slice(&v);
            }
        }
        self.back_gen = crate::types::Version::next();
    }

    /// The stored back-wall pixel at a terrain coordinate (`[r, g, b, 255]`, or `[0; 4]` for
    /// open sky / no back wall), or `None` outside the terrain.
    pub fn back_pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        self.grid.index(x, y).map(|at| match &self.back_px {
            Some(data) => {
                let i = at * 4;
                [data[i], data[i + 1], data[i + 2], data[i + 3]]
            }
            None => [0; 4],
        })
    }

    /// The stored pixel at a terrain coordinate: colour plus solidity (0 = empty, 1 = liquid or gas,
    /// 255 = solid, between = solid and glowing).
    pub fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        self.grid.pixel(x, y)
    }

    /// Is the pixel at this terrain coordinate solid? Water is not.
    pub fn solid_at(&self, x: i32, y: i32) -> bool {
        self.grid.is_solid_at(x, y)
    }

    /// Is the pixel at this terrain coordinate a liquid: water?
    pub fn liquid_at(&self, x: i32, y: i32) -> bool {
        self.grid
            .index(x, y)
            .is_some_and(|i| self.grid.alpha(i) == LIQUID && self.materials.is_liquid(self.grid.material(i)))
    }

    /// Is the pixel at a terrain coordinate a gas, such as smoke?
    pub fn gas_at(&self, x: i32, y: i32) -> bool {
        self.grid
            .index(x, y)
            .is_some_and(|i| self.grid.alpha(i) == LIQUID && self.materials.is_gas(self.grid.material(i)))
    }

    /// Is the world position in water?
    pub fn liquid(&self, world: Vec2) -> bool {
        let p = (world - self.origin).floor();
        self.liquid_at(p.x as i32, p.y as i32)
    }

    /// Whether the terrain has held a liquid that takes light away (`MaterialDef::light_absorb`):
    /// until it has, light crosses it unchanged but for the solids.
    #[inline]
    pub fn dims_light(&self) -> bool {
        self.materials.light_dim_mask() & self.grid.seen_mask() != 0
    }

    /// What light meets at a world position, from one look at the pixel: `None` in solid
    /// terrain, else the optical depth per pixel, for red, green and blue, of the liquid there,
    /// `-ln(1 - light_absorb)`, zeros where there is none. Light that crosses pixels sums these,
    /// and keeps `exp(-sum)`.
    #[inline]
    pub fn light_meets(&self, world: Vec2) -> Option<[f32; 3]> {
        let p = world - self.origin;
        let Some(i) = self.grid.index(super::floor(p.x), super::floor(p.y)) else { return Some([0.0; 3]) };
        match self.grid.alpha(i) {
            0 => Some([0.0; 3]),
            LIQUID => Some(self.materials.light_tau(self.grid.material(i))),
            _ => None,
        }
    }

    /// Is the world position inside solid terrain?
    pub fn solid(&self, world: Vec2) -> bool {
        let p = world - self.origin;
        self.solid_at(super::floor(p.x), super::floor(p.y))
    }

    /// Does a world-space box overlap any solid pixel?
    pub fn overlaps(&self, min: Vec2, max: Vec2) -> bool {
        let a = (min - self.origin).floor();
        let b = (max - self.origin - Vec2::splat(0.001)).floor();
        for y in a.y as i32..=b.y as i32 {
            for x in a.x as i32..=b.x as i32 {
                if self.solid_at(x, y) {
                    return true;
                }
            }
        }
        false
    }

    /// `overlaps`, leaving out the pixels of a material that lies on the floor of a world
    /// seen from above (lying snow): what stops a walker there (`World::blocks_walker`).
    pub fn blocks_from_above(&self, min: Vec2, max: Vec2) -> bool {
        let a = (min - self.origin).floor();
        let b = (max - self.origin - Vec2::splat(0.001)).floor();
        (a.y as i32..=b.y as i32).any(|y| (a.x as i32..=b.x as i32).any(|x| self.grid.index(x, y).is_some_and(|i| self.grid.alpha(i) > LIQUID && !super::materials::lies(self.grid.material_id(i)))))
    }

    /// Walks from `from` towards `to` and returns the first solid position, if any.
    pub fn raycast(&self, from: Vec2, to: Vec2) -> Option<Vec2> {
        let d = to - from;
        let steps = d.abs().max_element().ceil().max(1.0) as i32;
        (0..=steps).map(|i| from + d * (i as f32 / steps as f32)).find(|&p| self.solid(p))
    }

    /// Calls `f` for every pixel in a disc with the pixel's four bytes, its material, its
    /// coordinates and its distance from the centre, and logs, notes and uploads what `f` changed.
    #[doc(hidden)]
    pub fn for_circle(&mut self, center: Vec2, radius: f32, f: impl FnMut(&mut [u8], &mut u8, i32, i32, f32)) {
        self.grid.edit_circle(self.origin, center, radius, &self.materials, f);
    }

    /// Removes a disc of terrain. `removed` is called for every pixel destroyed. Water is
    /// left where it is, and runs into the hole. Bedrock is left too, and so is any material
    /// whose hardness is 255.
    pub fn carve_circle(&mut self, center: Vec2, radius: f32, mut removed: impl FnMut(Removed)) {
        let origin = self.origin;
        let hardness: [u8; Material::MAX] = std::array::from_fn(|i| self.materials.get(Material::from_number(i as u8)).hardness);
        self.for_circle(center, radius, |p, material, x, y, _| {
            if p[3] > LIQUID && hardness.get(*material as usize).copied().unwrap_or(0) != 255 {
                removed(Removed { pos: origin + Vec2::new(x as f32 + 0.5, y as f32 + 0.5), rgb: [p[0], p[1], p[2]], glow: p[3] != 255 });
                p.copy_from_slice(&[0; 4]);
                *material = 0;
            }
        });
    }

    /// Brings every pixel in a disc that is not empty up to at least `heat`, as a blast or
    /// a lightning strike does: what it reaches catches, melts or boils as its row says, in
    /// the next steps. Heat is kept in engine snapshots, not the edit log (13.3).
    pub fn heat_circle(&mut self, center: Vec2, radius: f32, heat: u8) {
        let (w, h) = self.grid.size();
        let c = center - self.origin;
        let (x0, y0) = (((c.x - radius).floor() as i32).max(0), ((c.y - radius).floor() as i32).max(0));
        let (x1, y1) = (((c.x + radius).ceil() as i32).min(w as i32 - 1), ((c.y + radius).ceil() as i32).min(h as i32 - 1));
        if x0 > x1 || y0 > y1 {
            return;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                let inside = (Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - c).length() <= radius;
                if inside && self.grid.alpha((y as u32 * w + x as u32) as usize) != 0 && self.fields.get(Field::Heat, x, y) < heat {
                    self.fields.set(Field::Heat, x, y, heat);
                }
            }
        }
        // Wake it, so that the heat put there is acted on.
        self.grid.wake(x0 as u32, y0 as u32, x1 as u32 + 1, y1 as u32 + 1);
    }

    /// Darkens solid pixels in a disc; strongest at the centre. `amount` is 0..1.
    pub fn scorch_circle(&mut self, center: Vec2, radius: f32, amount: f32) {
        self.for_circle(center, radius, |p, _, _, _, d| {
            if p[3] > LIQUID {
                let k = 1.0 - amount * (1.0 - d / radius).clamp(0.0, 1.0).sqrt();
                for c in &mut p[..3] {
                    *c = (*c as f32 * k) as u8;
                }
            }
        });
    }

    /// Adds rock in a disc, filling empty pixels only.
    pub fn paint_circle(&mut self, center: Vec2, radius: f32, rgba: [u8; 4]) {
        self.paint_material(center, radius, rgba, Material::Rock);
    }

    /// Adds a material in a disc, filling empty pixels only. The fourth byte of `rgba` is
    /// solidity, as for `paint_circle`. A material whose row has a `heat` is made at that
    /// heat.
    pub fn paint_material(&mut self, center: Vec2, radius: f32, rgba: [u8; 4], material: Material) {
        MaterialsSim::paint_material(self.origin, &mut self.grid, &self.materials, &mut self.fields, center, radius, rgba, material);
    }

    /// Pours `count` pixels of a liquid (or any material) at `center` (world coordinates):
    /// each goes to the empty pixel nearest the pour that can be reached from it through
    /// empty pixels and liquid, side to side, so liquid poured into a channel runs along it
    /// and fills it, held by walls. Seen from above this is how liquid spreads (SPEC 13.3):
    /// a pool lies where it was poured and does not move on its own. From the side what is
    /// poured falls by the usual rules. Returns how many pixels were placed: fewer when the
    /// pour is shut in, and none when `center` is outside the terrain or in something solid.
    pub fn pour(&mut self, center: Vec2, count: u32, rgba: [u8; 4], material: Material) -> u32 {
        /// The most pixels one pour looks through.
        const MOST: usize = 1 << 16;
        let Terrain { grid, materials, fields, origin, .. } = self;
        let (w, h) = (grid.width() as usize, grid.height() as usize);
        let c = center - *origin;
        if c.x < 0.0 || c.y < 0.0 || c.x as usize >= w || c.y as usize >= h || count == 0 {
            return 0;
        }
        let start = c.y as usize * w + c.x as usize;
        let through = |grid: &PixelGrid, i: usize| grid.alpha(i) == 0 || grid.alpha(i) == LIQUID;
        if !through(grid, start) {
            return 0;
        }
        let (solidity, heat) = (materials.solidity(material, rgba[3]), materials.made_at(material));
        let mut seen = std::collections::HashSet::with_capacity(count as usize * 2);
        let mut queue = std::collections::VecDeque::from([start]);
        seen.insert(start);
        let mut placed = 0;
        while let Some(i) = queue.pop_front() {
            if grid.alpha(i) == 0 {
                grid.write_pixel(i, [rgba[0], rgba[1], rgba[2], solidity], material, materials);
                if heat != 0 {
                    fields.set(Field::Heat, (i % w) as i32, (i / w) as i32, heat);
                }
                placed += 1;
                if placed == count {
                    break;
                }
            }
            let (x, y) = (i % w, i / w);
            for (ok, n) in [(x > 0, i.wrapping_sub(1)), (x + 1 < w, i + 1), (y > 0, i.wrapping_sub(w)), (y + 1 < h, i + w)] {
                if ok && seen.len() < MOST && through(grid, n) && seen.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        placed
    }

    /// Adds a material to the table and returns it, or `None` when the table already
    /// holds `Material::MAX`. It moves by the rules of its phase from then on. Define
    /// materials before making terrain of them: changing the table does not change the
    /// pixels already made.
    pub fn define_material(&mut self, def: MaterialDef) -> Option<Material> {
        self.materials.define(def)
    }

    /// The material whose row of the table is called `name`, whatever the case of its letters:
    /// a built-in one, or one added with `define_material`.
    pub fn material_named(&self, name: &str) -> Option<Material> {
        self.materials.find(name)
    }

    /// Makes the pixels at `pixels` (row by row) of `material`, as `generate_materials` made
    /// them, where they are still the rock they were made as: one carved away or changed since
    /// stays as it is.
    #[doc(hidden)]
    pub fn remake_rock_as(&mut self, pixels: &[u32], material: Material) {
        let Terrain { grid, materials, fields, .. } = self;
        let (heat, wet) = (materials.made_at(material), materials.made_wet(material));
        let w = grid.width();
        for &at in pixels {
            let at = at as usize;
            let rgba = grid.rgba(at);
            if rgba[3] == 0 || grid.material(at) != Material::Rock {
                continue;
            }
            grid.write_pixel(at, [rgba[0], rgba[1], rgba[2], materials.solidity(material, rgba[3])], material, materials);
            let (x, y) = ((at as u32 % w) as i32, (at as u32 / w) as i32);
            if heat != 0 {
                fields.set(Field::Heat, x, y, heat);
            }
            if wet {
                fields.set(Field::Moisture, x, y, 255);
            }
        }
    }

    /// The table's row for a material.
    pub fn material_def(&self, material: Material) -> &MaterialDef {
        self.materials.get(material)
    }

    /// How many materials the table holds, the built-in ones included.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    /// Turns the rock in a disc into sand, which keeps its colour and falls if there is
    /// room below it. Returns how many pixels were loosened.
    pub fn loosen_circle(&mut self, center: Vec2, radius: f32) -> u32 {
        MaterialsSim::loosen_circle(self.origin, &mut self.grid, &self.materials, center, radius)
    }

    /// Sets light to everything in a disc that burns (whose `ignite_at` is above 0): each
    /// pixel becomes the flame its row names. What explodes when it catches (a `blast`
    /// above 0, such as powder) is brought a little over the heat at which it catches
    /// instead, and goes off in the next tick. Returns how many pixels caught fire.
    pub fn ignite_circle(&mut self, center: Vec2, radius: f32) -> u32 {
        MaterialsSim::ignite_circle(self.origin, self.fire, &mut self.grid, &self.materials, &mut self.fields, center, radius)
    }

    /// Adds a reaction: when `a` touches `b`, with its chance in a step, each turns into
    /// what it says (`None` for empty space). False when the table holds `MAX_REACTIONS`
    /// (16) already; acid's five are built in. At least one of the two must be able to
    /// move. Add reactions before making terrain of what they act on, or wake it.
    pub fn add_reaction(&mut self, reaction: Reaction) -> bool {
        self.materials.add_reaction(reaction)
    }

    /// Changes a material's row of the table: to make fire hotter or slower, or wood
    /// catch sooner, as well as a game's own rows. False if the table has no such row.
    /// Pixels already made of it keep their colour and solidity; set it up before making
    /// terrain of it.
    pub fn redefine_material(&mut self, material: Material, def: MaterialDef) -> bool {
        self.materials.redefine(material, def)
    }

    /// Where fire gave off sparks in the last call to `simulate`: none unless
    /// `fire.sparks` is above 0, and 256 at most.
    pub fn sparks(&self) -> &[Spark] {
        self.materials_sim.sparks()
    }

    /// Has every region looked at again in the next step. Nothing needs this: carving,
    /// painting and undoing wake what they touch. It is for tests, and for a game that
    /// changes the terrain some way of its own.
    pub fn wake_materials(&mut self) {
        self.grid.wake_all();
    }

    /// What happened in the materials in the last call to `simulate` (SPEC 13.3): for each
    /// kind of event, how many pixels and the loudest few groups of neighbouring regions,
    /// with their middles. Empty when nothing happened, and when nothing is awake.
    pub fn events(&self) -> &MaterialEvents {
        &self.events
    }

    /// How many regions of 16 by 16 pixels the next step will look at. 0 when everything
    /// has come to rest.
    pub fn awake_regions(&self) -> usize {
        self.grid.waiting_regions()
    }

    /// Sets the ambient heat that every pixel drifts towards and that pixels without heat
    /// of their own have. Pixels already holding heat keep it. A region holding a material
    /// that the new ambient heat would change (water when it falls to 4 or below, say) is
    /// given heat of its own at the old ambient heat first, so that it cools or warms
    /// towards the new one and changes as it gets there, rather than all at once: so a
    /// pool freezes from its surface down. That looks once at every pixel of the terrain.
    pub fn set_ambient_heat(&mut self, heat: u8) {
        MaterialsSim::set_ambient_heat(&self.grid, &self.materials, &mut self.fields, heat);
    }

    /// Moves the materials on by one tick, with no time bubbles, and returns how many pixels
    /// moved. The engine calls `simulate_in` once a tick, after `update` and the scripts and
    /// before actors move. With nothing awake it returns at once.
    pub fn simulate(&mut self, tick: u64) -> u32 {
        self.simulate_in(tick, &Bubbles::default())
    }

    /// `simulate` with time bubbles in the world (SPEC 13.3): each region of 16 by 16
    /// pixels takes as many steps of its own as the rate at its middle gives, so in a bubble
    /// at 0.25 sand falls a pixel every fourth tick, and in a frozen one nothing moves,
    /// burns, warms or dries. With no bubbles it is `simulate`. The engine calls this.
    pub fn simulate_in(&mut self, tick: u64, bubbles: &Bubbles) -> u32 {
        self.materials_sim.clear_sparks();
        self.current_sim.clear_arcs();
        self.thrown_sim.clear_blasts();
        self.contact_sim.clear(self.grid.width());
        self.events.clear();
        // Nothing awake, nothing warm, wet or live, nothing that grows and nothing in the
        // air: nothing to do.
        if self.grid.waiting_regions() == 0 && self.fields.regions_in_use() == 0 && !self.grid.is_growing() && self.thrown_sim.is_empty() {
            return 0;
        }
        let passes = self.grid.clock_regions(tick, bubbles, self.origin);
        self.simulate_tick(tick, passes)
    }

    /// The rest of `simulate`, kept apart so that a terrain at rest costs a few tests.
    #[inline(never)]
    fn simulate_tick(&mut self, tick: u64, passes: u8) -> u32 {
        // What is in the air flies on first, so what lands moves in this tick's steps.
        let mut moved = if self.thrown_sim.is_empty() {
            0
        } else {
            self.thrown_sim.fly(self.thrown, self.view, &mut self.grid, &self.materials, &mut self.fields)
        };
        let steps = self.material_steps.clamp(1, 8) as u64;
        // One pass for each step the fastest region takes in this tick: with no time
        // bubbles, one. A region takes part in as many passes as it has steps.
        for pass in 0..passes {
            self.grid.set_pass(pass);
            // A pass after the first is told apart from the ticks after by a high bit, which
            // keeps the low one, so that the direction still alternates step by step.
            let extra = (pass as u64) << 56;
            for step in 0..steps {
                if self.grid.waiting_regions() == 0 {
                    break;
                }
                // Steps are numbered on through the ticks, so that their direction alternates.
                let k = pass as u64 * steps + step;
                // Burning is counted once a tick, in the first step: every region that moves
                // at all in a tick takes part in its first pass.
                moved += self.materials_sim.step(
                    self.origin,
                    self.fire,
                    self.wind,
                    &mut self.grid,
                    &self.materials,
                    &mut self.fields,
                    &mut self.events,
                    tick.wrapping_mul(steps).wrapping_add(k) ^ extra,
                    k == 0,
                    self.view,
                );
            }
            // Heat moves on, where there is any.
            if self.fields.regions_in_use() > 0 {
                moved += MaterialsSim::heat_tick(
                    self.origin,
                    self.fire,
                    self.current,
                    self.thrown,
                    &mut self.grid,
                    &self.materials,
                    &mut self.fields,
                    &mut self.current_sim,
                    &mut self.thrown_sim,
                    &mut self.events,
                    tick ^ extra,
                    self.view,
                );
            }
        }
        if self.grid.is_growing() {
            // Growth is slow and visits a region now and then: a region that sits this tick
            // out (a slow or frozen bubble) grows nothing, and a fast one grows at 1.
            self.grid.set_pass(0);
            moved += self.growth_sim.grow(&mut self.grid, &self.materials, &self.fields, tick, self.view);
        }
        self.events.gather(self.origin);
        moved
    }

    /// A blast: carves a disc of `radius` around `center` (world coordinates), throws what
    /// it carved, and heats the ground round it, up to two and a half times the radius,
    /// towards `heat` at the edge of the disc and less further out, so what burns there
    /// catches. Sand, water and every material that moves are thrown, and `Thrown::solids`
    /// of the solids; the rest of the solids, and the flames, are removed and reported to
    /// `removed`, for debris. Gases are blown away. Bedrock, and any material whose hardness
    /// is 255, stay. When the air is full (`MAX_THROWN` pixels), what moves stays where it
    /// is. Returns how many pixels were thrown. The same blast in the same place throws the
    /// same way. A `center` or `radius` that is not finite makes no blast and returns 0.
    pub fn explode(&mut self, center: Vec2, radius: f32, heat: u8, mut removed: impl FnMut(Removed)) -> u32 {
        if !center.is_finite() || !radius.is_finite() {
            return 0;
        }
        self.thrown_sim.explode(self.thrown, self.view, self.origin, &mut self.grid, &self.materials, &mut self.fields, center, radius, heat, &mut removed)
    }

    /// What is in the air: pixels a blast threw that have not landed yet.
    pub fn flying(&self) -> &[Flying] {
        self.thrown_sim.flying()
    }

    /// How many thrown pixels have left the terrain by a side or the bottom, or found
    /// nowhere to land, since it was made or generated.
    pub fn thrown_lost(&self) -> u64 {
        self.thrown_sim.lost()
    }

    /// The blasts of powder in the last call to `simulate`: none unless powder caught, and
    /// `MAX_BLASTS` at most. A blast a game makes with `explode` is not listed.
    pub fn blasts(&self) -> &[Blast] {
        self.thrown_sim.blasts()
    }

    /// How many pixels growth looked at in the last tick: `GROWTH_REGIONS` regions' worth,
    /// whatever the size of the terrain, once it has held something that grows.
    pub fn growth_looked_at(&self) -> usize {
        self.growth_sim.looked_at()
    }

    /// Sends current into the terrain at a world position, with a strength from 0 to 255.
    /// From the pixel struck it walks through every connected pixel that conducts (water
    /// and metal fully, lava less, anything wet by how wet it is), each pixel passing on its
    /// share of the strength (`MaterialDef::conducts`), and gives each the charge that
    /// reached it, if that is more than it has. Each pixel it passes through is heated, more
    /// the worse it conducts: water and metal not at all, wet wood enough to dry and catch. A pixel
    /// struck that does not conduct takes the heat of the strike, the strength itself, so a
    /// strong discharge melts sand to glass where it lands; empty space takes nothing.
    /// Returns how many pixels the current reached.
    pub fn discharge(&mut self, pos: Vec2, strength: u8) -> usize {
        self.current_sim.discharge(self.origin, &mut self.grid, &self.materials, &mut self.fields, &mut self.contact_sim, pos, strength)
    }

    /// The charge of the pixel at a terrain coordinate: 0 (dead) to 255.
    pub fn charge_at(&self, x: i32, y: i32) -> u8 {
        self.fields.get(Field::Charge, x, y)
    }

    /// How many discharges reached `MAX_DISCHARGE` pixels and were cut short, since the
    /// terrain was made.
    pub fn cut_discharges(&self) -> u64 {
        self.current_sim.cut_discharges()
    }

    /// The arcs live surfaces gave off in the last call to `simulate`: none unless
    /// `current.arcs` is above 0, and 64 at most. The engine makes a particle of each.
    pub fn arcs(&self) -> &[Spark] {
        self.current_sim.arcs()
    }

    /// What the box from `min` to `max` (world coordinates) touches: every pixel whose
    /// centre is inside it is looked at, so a box of 16 by 24 pixels looks at 384.
    pub fn contact(&self, min: Vec2, max: Vec2) -> Contact {
        self.contact_sim.contact(self.origin, &self.grid, &self.materials, &self.fields, min, max)
    }

    /// How many pixels were sent to the graphics card at the last frame: those of the
    /// smallest rectangle holding every pixel that changed since the frame before, or 0.
    pub fn last_upload(&self) -> u32 {
        self.last_upload.get()
    }

    // --- Narrow internal seams for sibling `gfx` modules ---

    #[inline]
    #[doc(hidden)]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[doc(hidden)]
    pub fn move_pixel(&mut self, from: (i32, i32), to: (i32, i32)) -> bool {
        MaterialsSim::move_pixel(&mut self.grid, &mut self.fields, from, to)
    }

    /// Adds rain moisture to absorbent pixels around `(x, y)` and wakes that neighbourhood.
    #[doc(hidden)]
    pub fn soak_around(&mut self, x: i32, y: i32, soak: u8) {
        for (dx, dy) in [(0, 0), (-1, 0), (1, 0), (0, 1), (0, -1), (-1, 1), (1, 1)] {
            let (px, py) = (x + dx, y + dy);
            if let Some(m) = self.material_at(px, py)
                && self.materials.absorbs[m.id() as usize] > 0
            {
                let wet = self.fields.get(Field::Moisture, px, py);
                self.fields.set(Field::Moisture, px, py, wet.saturating_add(soak));
            }
        }
        self.grid.mark_soaking();
        self.grid.wake((x - 1).max(0) as u32, (y - 1).max(0) as u32, (x + 2).max(0) as u32, (y + 2).max(0) as u32);
    }

    #[inline]
    #[doc(hidden)]
    pub fn has_seen(&self, material: Material) -> bool {
        self.grid.has_seen(material)
    }

    /// Walks up column `lx` from `bottom - 1` through contiguous non-empty pixels and returns
    /// the highest row holding a liquid, if any.
    #[doc(hidden)]
    pub fn surface_water_above(&self, lx: i32, bottom: i32) -> Option<i32> {
        let (w, h) = self.grid.size();
        if lx < 0 || (lx as u32) >= w {
            return None;
        }
        let w = w as usize;
        let mut surface = None;
        let mut ly = bottom.min(h as i32) - 1;
        while ly >= 0 {
            let i = ly as usize * w + lx as usize;
            if self.grid.alpha(i) == 0 {
                break;
            }
            if self.materials.liquid_phase[self.grid.material_id(i) as usize] {
                surface = Some(ly);
            }
            ly -= 1;
        }
        surface
    }

    /// Walk-map summary for a world box: `(blocked, wet)`. Seen from above, a material that
    /// lies on the floor does not block, as in `blocks_from_above`.
    pub(super) fn walk_box_flags(&self, min: Vec2, max: Vec2, view: View) -> (bool, bool) {
        let (w, h) = self.grid.size();
        let (a, b) = ((min - self.origin).floor(), (max - self.origin - Vec2::splat(0.001)).floor());
        let (x0, y0, x1, y1) = ((a.x as i32).max(0), (a.y as i32).max(0), (b.x as i32).min(w as i32 - 1), (b.y as i32).min(h as i32 - 1));
        let mut wet = false;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = (y as u32 * w + x as u32) as usize;
                match self.grid.alpha(i) {
                    0 => {}
                    LIQUID => {
                        if self.materials.is_liquid(self.grid.material(i)) {
                            wet = true;
                        }
                    }
                    _ if view == View::TopDown && super::materials::lies(self.grid.material_id(i)) => {}
                    _ => return (true, false),
                }
            }
        }
        (false, wet)
    }

    pub(super) fn take_walk_stale(&self, f: impl FnMut(u32, u32)) {
        self.grid.take_walk_stale(f);
    }

    pub(super) fn start_walk_stale(&self) {
        self.grid.start_walk_stale();
    }

    /// The blasts to show after a step of the materials: the game's since the step before
    /// (`Terrain::explode`), until `clear_explosions` drops them, and the powder's of the step.
    #[doc(hidden)]
    pub fn fluid_blasts(&self) -> impl Iterator<Item = Blast> + '_ {
        self.thrown_sim.fluid_blasts()
    }

    #[inline]
    pub(crate) fn has_wave_blasts(&self) -> bool {
        self.thrown_sim.has_wave_blasts()
    }

    pub(crate) fn drain_wave_explosions(&mut self, f: impl FnMut(Blast)) {
        self.thrown_sim.drain_wave_explosions(f);
    }

    #[doc(hidden)]
    pub fn clear_explosions(&mut self) {
        self.thrown_sim.clear_explosions();
    }

    #[doc(hidden)]
    pub fn take_dirty(&self) -> Option<(u32, u32, u32, u32)> {
        self.grid.take_dirty()
    }

    pub(super) fn take_sky_dirty(&mut self) -> Option<(u32, u32, u32)> {
        self.grid.take_sky_dirty()
    }

    #[doc(hidden)]
    pub fn set_last_upload(&self, pixels: u32) {
        self.last_upload.set(pixels);
    }

    #[doc(hidden)]
    pub fn clear_walk_stale(&mut self) {
        self.grid.clear_walk_stale();
    }

    #[doc(hidden)]
    pub fn px_bytes(&self) -> &[u8] {
        self.grid.px()
    }

    #[doc(hidden)]
    pub fn mat_bytes(&self) -> &[u8] {
        self.grid.mat()
    }

    /// What a rain/weather probe meets at world position `p`: `Some(false)` for solid
    /// terrain, `Some(true)` for a liquid pixel, `None` for air, gas, or outside the terrain.
    #[doc(hidden)]
    pub fn probe_at(&self, p: Vec2) -> Option<bool> {
        let (x, y) = (super::floor(p.x - self.origin.x), super::floor(p.y - self.origin.y));
        let i = self.grid.index(x, y)?;
        let alpha = self.grid.alpha(i);
        if alpha > LIQUID {
            return Some(false);
        }
        if alpha == LIQUID && self.materials.liquid_phase[self.grid.material_id(i) as usize] {
            return Some(true);
        }
        None
    }

    #[doc(hidden)]
    pub fn back_px(&self) -> Option<&[u8]> {
        self.back_px.as_deref()
    }

    #[doc(hidden)]
    pub fn back_gen(&self) -> crate::types::Version {
        self.back_gen
    }

    #[doc(hidden)]
    pub fn see_through_gen(&self) -> crate::types::Version {
        self.materials.see_through_gen
    }

    #[doc(hidden)]
    pub fn see_through(&self) -> &[[f32; 4]; Material::MAX / 2] {
        self.materials.see_through()
    }

    #[doc(hidden)]
    pub fn gpu_materials(&self) -> &TerrainMaterialsUniform {
        self.materials.gpu_materials()
    }

    #[cfg(test)]
    pub(super) fn step_heat_on(&mut self, workers: &crate::workers::Workers, turn: u64, air_cooling: u32, arcs: u32) {
        self.fields.heat_step(workers, &self.grid, &self.materials, turn, air_cooling, arcs, self.view);
    }

    #[cfg(test)]
    pub(super) fn clock_regions_for_test(&mut self, tick: u64, bubbles: &Bubbles) {
        self.grid.clock_regions(tick, bubbles, self.origin);
        self.grid.set_pass(0);
    }

    #[cfg(test)]
    pub(super) fn pixel_region_idle_for_test(&self, x: usize, y: usize) -> bool {
        self.grid.pixel_region_idle(x, y)
    }

    /// Pixels the Fragment searches of the last detection tick reached, and seeds it
    /// looked at.
    #[cfg(test)]
    pub(super) fn fragment_work_for_test(&self) -> (u32, u32) {
        self.grid.fragment_work()
    }

    /// Is the working memory of the Fragment search empty, as it must be between ticks?
    #[cfg(test)]
    pub(super) fn fragments_at_rest_for_test(&self) -> bool {
        self.grid.fragments_at_rest()
    }
}
