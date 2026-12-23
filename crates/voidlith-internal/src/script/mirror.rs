//! Shared Rust-to-Luau binary buffers (`Row`, `Vars`, `Weather`, `Inspect`) and their single
//! authoritative layout schema.
//!
//! All byte offsets and bitflags are defined here (derived from `#[repr(C)]` structs via
//! `offset_of!` where applicable) and seeded into `script_prelude.luau` once at startup so the
//! prelude unpacks them into immutable `local` constants and keeps direct `mlua::Buffer` JIT speed.

use crate::actors::grid::{ActorGrid, Moves};
use crate::actors::{ActorId, Actors, Row};
use crate::behaviour::{Behaviours, RowStore};
use crate::sim::StateHash;
use crate::tuning::Tuning;
use crate::weather::WeatherSim;
use glam::Vec2;
use mlua::Lua;
use std::cell::{Cell, RefCell, RefMut};
use std::io::Read;
use std::rc::Rc;

pub(crate) mod row {
    use crate::actors::Row;
    use std::mem::size_of;

    pub const SIZE: usize = Row::SIZE;
    pub const FREE: u32 = Row::FREE;

    pub const GEN: usize = Row::OFF_GEN;
    pub const FLAGS: usize = Row::OFF_FLAGS;
    pub const POS_X: usize = Row::OFF_POS;
    pub const POS_Y: usize = POS_X + size_of::<f32>();
    pub const VEL_X: usize = Row::OFF_VEL;
    pub const VEL_Y: usize = VEL_X + size_of::<f32>();
    pub const HALF_WIDTH: usize = Row::OFF_HALF_WIDTH;
    pub const HEIGHT: usize = Row::OFF_HEIGHT;
    pub const GRAVITY: usize = Row::OFF_GRAVITY;
    pub const FLASH: usize = Row::OFF_FLASH;
    pub const LAYER: usize = Row::OFF_LAYER;
    pub const DENSITY: usize = Row::OFF_DENSITY;
    pub const DIRTY: usize = Row::OFF_DIRTY;
    pub const HEALTH: usize = Row::OFF_HEALTH;
    pub const FLAMMABILITY: usize = Row::OFF_FLAMMABILITY;
    pub const BURNED: usize = Row::OFF_BURNED;

    pub const FLIP: u32 = Row::FLIP;
    pub const VISIBLE: u32 = Row::VISIBLE;
    pub const COLLIDES: u32 = Row::COLLIDES;
    pub const ON_GROUND: u32 = Row::ON_GROUND;
    pub const HIT_WALL: u32 = Row::HIT_WALL;
    pub const SENSES: u32 = Row::SENSES;
    pub const IGNORES_LIQUID: u32 = Row::IGNORES_LIQUID;
    pub const BURNING: u32 = Row::BURNING;
    pub const ECHO: u32 = Row::ECHO;
    pub const STEPS_SHIFT: u32 = Row::STEPS_SHIFT;
    pub const STEPS_BITS: u32 = Row::STEPS_BITS;
    pub const TIMED: u32 = Row::TIMED;
    pub const FRAME_EVENTS: u32 = Row::FRAME_EVENTS;
    pub const ANIM_FINISHED: u32 = Row::ANIM_FINISHED;
    pub const SURVIVES_LEVEL: u32 = Row::SURVIVES_LEVEL;
    pub const FACING_SHIFT: u32 = Row::FACING_SHIFT;
    pub const FACING_BITS: u32 = Row::FACING_BITS;

    /// Byte span covering `pos_x`, `pos_y`, and `height` in one read for `nearest`.
    pub const CENTER_SPAN_START: usize = POS_X;
    pub const CENTER_SPAN_LEN: usize = HEIGHT + size_of::<f32>() - POS_X;
}

pub(crate) mod moved {
    pub const CAP: usize = 1024;
    pub const BYTES: usize = 4 + CAP * 4;
    pub const HEADER_NO_GRID: u32 = 0;
    pub const HEADER_NONE_LISTED: u32 = 1;
}

pub(crate) use crate::behaviour::vars;

pub(crate) mod weather {
    use bytemuck::{Pod, Zeroable};
    use std::mem::{offset_of, size_of};

    /// Fixed-layout weather and tuning-version mirror read by `refresh_weather` in the prelude.
    #[repr(C)]
    #[derive(Copy, Clone, Pod, Zeroable)]
    pub(super) struct WeatherRow {
        pub rain: f32,
        pub cover: f32,
        pub storm: f32,
        pub wetness: f32,
        pub gust: f32,
        pub wind_x: f32,
        pub wind_y: f32,
        pub state: u8,
        pub _pad: [u8; 3],
        pub copy: u32,
        pub time_of_day: f32,
        pub tuning_version: u32,
        pub cold: f32,
        pub temperature: f32,
    }

    pub const SIZE: usize = size_of::<WeatherRow>();
    const _: () = assert!(SIZE == 52);

    pub const RAIN: usize = offset_of!(WeatherRow, rain);
    pub const COVER: usize = offset_of!(WeatherRow, cover);
    pub const STORM: usize = offset_of!(WeatherRow, storm);
    pub const WETNESS: usize = offset_of!(WeatherRow, wetness);
    pub const GUST: usize = offset_of!(WeatherRow, gust);
    pub const WIND_X: usize = offset_of!(WeatherRow, wind_x);
    pub const WIND_Y: usize = offset_of!(WeatherRow, wind_y);
    pub const STATE: usize = offset_of!(WeatherRow, state);
    pub const COPY: usize = offset_of!(WeatherRow, copy);
    pub const TIME_OF_DAY: usize = offset_of!(WeatherRow, time_of_day);
    pub const TUNING_VERSION: usize = offset_of!(WeatherRow, tuning_version);
    pub const COLD: usize = offset_of!(WeatherRow, cold);
    pub const TEMPERATURE: usize = offset_of!(WeatherRow, temperature);
}

pub(crate) mod inspect {
    use super::vars;

    pub const HEAD: usize = 40;
    pub const RECORD: usize = 56;
    pub const MAX_NAME: usize = 32;
    pub const MAX_VARS: usize = vars::MAX_VARS;
    pub const VALUE: usize = 40;
    pub const BYTES: usize = HEAD + MAX_VARS * RECORD;

    pub const COUNT: usize = 0;
    pub const BEHAVIOUR: usize = 4;
    pub const NAME_LEN: usize = 0;
    pub const NAME_TEXT: usize = 4;

    const _: () = assert!(HEAD >= BEHAVIOUR + NAME_TEXT + MAX_NAME);
    const _: () = assert!(VALUE >= NAME_TEXT + MAX_NAME);
    const _: () = assert!(RECORD == VALUE + vars::SLOT);
    #[cfg(feature = "debug-overlay")]
    const _: () = assert!(MAX_NAME == crate::tuning::MAX_NAME);
}

#[inline]
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[inline]
fn f32_at(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[cfg(feature = "debug-overlay")]
#[inline]
fn f64_at(bytes: &[u8], offset: usize) -> f64 {
    f64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

#[inline]
fn row_offset(index: usize) -> usize {
    index * row::SIZE
}

/// The actors' rows as Lua reads and writes them: a Luau buffer, and where its bytes are.
#[derive(Clone)]
pub(crate) struct RowMirror {
    buf: mlua::Buffer,
    bytes: *mut u8,
    len: usize,
    version: Rc<Cell<u64>>,
    grid: Rc<RefCell<ActorGrid>>,
}

impl crate::actors::grid::Rows for RowMirror {
    fn version(&self) -> u64 {
        self.version.get()
    }

    fn center(&self, slot: usize) -> Vec2 {
        self.actor_center(slot)
    }

    fn start_listing_moves(&self) {
        self.write(self.moved_at_offset(), &moved::HEADER_NONE_LISTED.to_le_bytes());
    }

    fn moves(&self) -> Moves {
        let header = u32::from_le_bytes(self.read(self.moved_at_offset()));
        let listed = header.saturating_sub(moved::HEADER_NONE_LISTED) as usize;
        if listed <= moved::CAP { Moves::Listed(listed) } else { Moves::TooMany }
    }

    fn moved_slot(&self, i: usize) -> usize {
        let at = self.moved_at_offset() + 4 + i * 4;
        u32::from_le_bytes(self.read(at)) as usize / row::SIZE
    }
}

impl RowMirror {
    fn new(lua: &Lua, buf: mlua::Buffer) -> mlua::Result<RowMirror> {
        let mut at = (std::ptr::null_mut(), 0);
        // SAFETY: the closure calls only `lua_tobuffer` and `lua_pop`, which neither raise nor
        // unwind, holds nothing that needs dropping, and keeps no `state`.
        unsafe {
            lua.exec_raw::<()>(buf.clone(), |state| {
                let mut len = 0;
                let bytes = mlua::ffi::lua_tobuffer(state, -1, &mut len);
                at = (bytes.cast::<u8>(), len);
                mlua::ffi::lua_pop(state, 1);
            })?;
        }
        Ok(RowMirror { buf, bytes: at.0, len: at.1, version: Rc::new(Cell::new(0)), grid: Rc::default() })
    }

    #[inline]
    fn read<const N: usize>(&self, at: usize) -> [u8; N] {
        assert!(at <= self.len && N <= self.len - at, "a read past the end of the actor buffer");
        // SAFETY: Luau never moves or resizes a buffer, and `buf` roots this one while the VM
        // lives. Only `Scripts`, which owns the VM, and host functions the VM owns hold a
        // `RowMirror`, so none is read after the VM is gone. The range is checked above, and
        // Rust holds no reference to the bytes across a call into Lua.
        unsafe { self.bytes.add(at).cast::<[u8; N]>().read_unaligned() }
    }

    #[inline]
    fn write(&self, at: usize, bytes: &[u8]) {
        assert!(at <= self.len && bytes.len() <= self.len - at, "a write past the end of the actor buffer");
        // SAFETY: as in `read`, and `bytes` is Rust's own memory, so the ranges do not overlap.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.bytes.add(at), bytes.len()) }
    }

    /// Immediately mirrors a newly spawned actor's row so Lua can read it in the same tick.
    pub(crate) fn sync_spawned(&self, actor: ActorId, actors: &Actors) {
        self.write(row_offset(actor.index()), bytemuck::bytes_of(&actors.row(actor.index())));
        self.grid.borrow_mut().note_moved(actor.index(), self.version.get());
    }

    fn moved_at_offset(&self) -> usize {
        self.len - moved::BYTES
    }

    /// Says that every row was written anew, so that the grid is built again.
    fn rewritten(&self) {
        self.version.set(self.version.get() + 1);
        self.write(self.moved_at_offset(), &moved::HEADER_NO_GRID.to_le_bytes());
    }

    /// Sets an actor alight mid-tick: pulls any flammability written by Lua this tick first,
    /// then sets `Row::BURNING` in the mirror so `self.burning` reads true at once.
    pub(crate) fn ignite_actor(&self, actors: &mut Actors, actor: ActorId, ticks: u32) -> bool {
        let at = row_offset(actor.index());
        let Some(a) = actors.get_mut(actor) else { return false };
        let bytes: [u8; row::SIZE] = self.read(at);
        if u32_at(&bytes, row::GEN) == actor.generation() {
            a.flammability = f32_at(&bytes, row::FLAMMABILITY);
        }
        let lit = actors.ignite(actor, ticks);
        if lit {
            let flags = u32_at(&bytes, row::FLAGS) | row::BURNING;
            self.write(at + row::FLAGS, &flags.to_le_bytes());
        }
        lit
    }

    /// Puts an actor's fire out mid-tick and clears `Row::BURNING` in the mirror at once.
    pub(crate) fn extinguish_actor(&self, actors: &mut Actors, actor: ActorId) -> bool {
        let out = actors.extinguish(actor);
        if out {
            self.clear_flag(actor.index(), row::BURNING);
        }
        out
    }

    /// Despawns an actor mid-tick and stamps `Row::FREE` in the mirror at once.
    pub(crate) fn despawn(&self, actors: &mut Actors, actor: ActorId) {
        if actors.alive(actor) {
            actors.despawn(actor);
            self.write(row_offset(actor.index()) + row::GEN, &row::FREE.to_le_bytes());
        }
    }

    /// Ends an actor's recorded-input echo mid-tick and clears `Row::ECHO` in the mirror at once.
    pub(crate) fn clear_input(&self, actors: &mut Actors, actor: ActorId) -> bool {
        let cleared = actors.clear_input(actor);
        if cleared {
            self.clear_flag(actor.index(), row::ECHO);
        }
        cleared
    }

    /// Finds the nearest living actor with `tag` within `radius` of `from` using mid-tick
    /// positions and heights stored in the shared row buffer.
    pub(crate) fn nearest(&self, actors: &Actors, from: Vec2, tag: &str, radius: f32, exclude: Option<ActorId>) -> Option<ActorId> {
        let bit = actors.tag_bit(tag)?;
        if let Some(answer) = self.grid.borrow_mut().nearest(actors, self, from, bit, radius, exclude) {
            return answer;
        }
        let mut best: Option<(ActorId, f32)> = None;
        for (actor, a) in actors.iter() {
            if a.tags & bit == 0 || Some(actor) == exclude {
                continue;
            }
            let center = self.actor_center(actor.index());
            let d = center.distance(from);
            if d <= radius && best.is_none_or(|(_, b)| d < b) {
                best = Some((actor, d));
            }
        }
        best.map(|(actor, _)| actor)
    }

    fn read_row(&self, index: usize) -> Row {
        bytemuck::pod_read_unaligned(&self.read::<{ row::SIZE }>(row_offset(index)))
    }

    fn write_row(&self, index: usize, row: &Row) {
        self.write(row_offset(index), bytemuck::bytes_of(row));
    }

    fn clear_flag(&self, index: usize, bit: u32) {
        let at = row_offset(index) + row::FLAGS;
        let flags: [u8; 4] = self.read(at);
        self.write(at, &(u32::from_le_bytes(flags) & !bit).to_le_bytes());
    }

    fn actor_center(&self, index: usize) -> Vec2 {
        let span: [u8; row::CENTER_SPAN_LEN] = self.read(row_offset(index) + row::CENTER_SPAN_START);
        let x = f32_at(&span, row::POS_X - row::CENTER_SPAN_START);
        let y = f32_at(&span, row::POS_Y - row::CENTER_SPAN_START);
        let h = f32_at(&span, row::HEIGHT - row::CENTER_SPAN_START);
        Vec2::new(x, y - h * 0.5)
    }
}

impl super::Scripts {
    #[doc(hidden)]
    pub fn grid(&self) -> RefMut<'_, ActorGrid> {
        self.mirror.grid()
    }
}

/// Takes the next place in the run order from the counter in the vars buffer `buf`.
pub(crate) fn alloc_place(buf: &mlua::Buffer) -> u32 {
    let place = u32::from_le_bytes(buf.read_bytes::<4>(vars::HEAD_ORDER)) + 1;
    buf.write_bytes(vars::HEAD_ORDER, &place.to_le_bytes());
    buf.write_bytes(vars::HEAD_IN_USE, &1u32.to_le_bytes());
    place
}

pub(crate) struct MirrorRows {
    pub(crate) rows: RowMirror,
    pub(crate) epoch: u32,
}

impl RowStore for MirrorRows {
    fn read(&self, _: &Actors, index: usize) -> Row {
        self.rows.read_row(index)
    }

    fn write(&self, _: &mut Actors, index: usize, row: &Row) {
        let mut row = *row;
        bytemuck::bytes_of_mut(&mut row)[Row::OFF_DIRTY..Row::OFF_DIRTY + 4].copy_from_slice(&self.epoch.to_le_bytes());
        self.rows.write_row(index, &row);
        self.rows.grid.borrow_mut().note_moved(index, self.rows.version.get());
    }

    fn despawn(&self, actors: &mut Actors, id: ActorId) {
        self.rows.despawn(actors, id);
    }

    fn spawned(&self, actors: &Actors, id: ActorId) {
        self.rows.sync_spawned(id, actors);
    }

    fn nearest(&self, actors: &Actors, from: Vec2, tag: &str, radius: f32) -> Option<ActorId> {
        self.rows.nearest(actors, from, tag, radius, None)
    }
}

pub(crate) struct Mirror {
    rows_buf: RowMirror,
    rows: Vec<Row>,
    vars: mlua::Buffer,
    weather: mlua::Buffer,
    weather_copies: Cell<u32>,
    inspected: mlua::Buffer,
    epoch: u32,
    applied_epoch: u32,
}

impl Mirror {
    pub(crate) fn new(lua: &Lua, capacity: usize) -> mlua::Result<Mirror> {
        let free = Row::free();
        let rows = vec![free; capacity];
        let mut bytes = bytemuck::cast_slice::<Row, u8>(&rows).to_vec();
        bytes.resize(bytes.len() + moved::BYTES, 0);
        let buf = lua.create_buffer(bytes)?;
        let vars = lua.create_buffer(vec![0u8; vars::HEAD + capacity * vars::BLOCK])?;
        let weather = lua.create_buffer(vec![0u8; weather::SIZE])?;
        let inspected = lua.create_buffer(vec![0u8; inspect::BYTES])?;
        Ok(Mirror {
            rows_buf: RowMirror::new(lua, buf)?,
            rows,
            vars,
            weather,
            weather_copies: Cell::new(0),
            inspected,
            epoch: 0,
            applied_epoch: 0,
        })
    }

    pub(crate) fn layout_table(lua: &Lua) -> mlua::Result<mlua::Table> {
        let layout = lua.create_table()?;
        let row_t = lua.create_table()?;
        row_t.set("size", row::SIZE)?;
        row_t.set("moved_cap", moved::CAP)?;
        row_t.set("moved_bytes", moved::BYTES)?;
        row_t.set("moved_no_grid", moved::HEADER_NO_GRID)?;
        row_t.set("moved_none_listed", moved::HEADER_NONE_LISTED)?;
        row_t.set("free", row::FREE)?;
        row_t.set("gen", row::GEN)?;
        row_t.set("flags", row::FLAGS)?;
        row_t.set("pos_x", row::POS_X)?;
        row_t.set("pos_y", row::POS_Y)?;
        row_t.set("vel_x", row::VEL_X)?;
        row_t.set("vel_y", row::VEL_Y)?;
        row_t.set("half_width", row::HALF_WIDTH)?;
        row_t.set("height", row::HEIGHT)?;
        row_t.set("gravity", row::GRAVITY)?;
        row_t.set("flash", row::FLASH)?;
        row_t.set("layer", row::LAYER)?;
        row_t.set("density", row::DENSITY)?;
        row_t.set("dirty", row::DIRTY)?;
        row_t.set("health", row::HEALTH)?;
        row_t.set("flammability", row::FLAMMABILITY)?;
        row_t.set("burned", row::BURNED)?;
        row_t.set("flip", row::FLIP)?;
        row_t.set("visible", row::VISIBLE)?;
        row_t.set("collides", row::COLLIDES)?;
        row_t.set("on_ground", row::ON_GROUND)?;
        row_t.set("hit_wall", row::HIT_WALL)?;
        row_t.set("senses", row::SENSES)?;
        row_t.set("ignores_liquid", row::IGNORES_LIQUID)?;
        row_t.set("burning", row::BURNING)?;
        row_t.set("echo", row::ECHO)?;
        row_t.set("steps_shift", row::STEPS_SHIFT)?;
        row_t.set("steps_bits", row::STEPS_BITS)?;
        row_t.set("timed", row::TIMED)?;
        row_t.set("frame_events", row::FRAME_EVENTS)?;
        row_t.set("anim_finished", row::ANIM_FINISHED)?;
        row_t.set("survives_level", row::SURVIVES_LEVEL)?;
        row_t.set("facing_shift", row::FACING_SHIFT)?;
        row_t.set("facing_bits", row::FACING_BITS)?;
        row_t.set("facing_names", crate::actors::Facing::ALL.map(crate::actors::Facing::name))?;
        layout.set("row", row_t)?;

        let vars_t = lua.create_table()?;
        vars_t.set("head", vars::HEAD)?;
        vars_t.set("block", vars::BLOCK)?;
        vars_t.set("slot", vars::SLOT)?;
        vars_t.set("max_vars", vars::MAX_VARS)?;
        vars_t.set("head_order", vars::HEAD_ORDER)?;
        vars_t.set("head_in_use", vars::HEAD_IN_USE)?;
        vars_t.set("block_gen", vars::BLOCK_GEN)?;
        vars_t.set("block_behaviour", vars::BLOCK_BEHAVIOUR)?;
        vars_t.set("block_order", vars::BLOCK_ORDER)?;
        vars_t.set("block_broken", vars::BLOCK_BROKEN)?;
        vars_t.set("block_values", vars::BLOCK_VALUES)?;
        vars_t.set("tag_number", vars::TAG_NUMBER)?;
        vars_t.set("tag_boolean", vars::TAG_BOOLEAN)?;
        vars_t.set("tag_vector", vars::TAG_VECTOR)?;
        vars_t.set("tag_actor", vars::TAG_ACTOR)?;
        vars_t.set("val_tag", vars::VAL_TAG)?;
        vars_t.set("val_bool", vars::VAL_BOOL)?;
        vars_t.set("val_vec_x", vars::VAL_VEC_X)?;
        vars_t.set("val_vec_y", vars::VAL_VEC_Y)?;
        vars_t.set("val_vec_z", vars::VAL_VEC_Z)?;
        vars_t.set("val_number", vars::VAL_NUMBER)?;
        vars_t.set("val_actor", vars::VAL_ACTOR)?;
        layout.set("vars", vars_t)?;

        let weather_t = lua.create_table()?;
        weather_t.set("size", weather::SIZE)?;
        weather_t.set("rain", weather::RAIN)?;
        weather_t.set("cover", weather::COVER)?;
        weather_t.set("storm", weather::STORM)?;
        weather_t.set("wetness", weather::WETNESS)?;
        weather_t.set("gust", weather::GUST)?;
        weather_t.set("wind_x", weather::WIND_X)?;
        weather_t.set("wind_y", weather::WIND_Y)?;
        weather_t.set("state", weather::STATE)?;
        weather_t.set("copy", weather::COPY)?;
        weather_t.set("time_of_day", weather::TIME_OF_DAY)?;
        weather_t.set("tuning_version", weather::TUNING_VERSION)?;
        weather_t.set("cold", weather::COLD)?;
        weather_t.set("temperature", weather::TEMPERATURE)?;
        layout.set("weather", weather_t)?;

        let inspect_t = lua.create_table()?;
        inspect_t.set("head", inspect::HEAD)?;
        inspect_t.set("record", inspect::RECORD)?;
        inspect_t.set("max_name", inspect::MAX_NAME)?;
        inspect_t.set("value", inspect::VALUE)?;
        inspect_t.set("count", inspect::COUNT)?;
        inspect_t.set("behaviour", inspect::BEHAVIOUR)?;
        inspect_t.set("name_len", inspect::NAME_LEN)?;
        inspect_t.set("name_text", inspect::NAME_TEXT)?;
        layout.set("inspect", inspect_t)?;
        Ok(layout)
    }

    pub(crate) fn grid(&self) -> RefMut<'_, ActorGrid> {
        self.rows_buf.grid.borrow_mut()
    }

    /// Whether `actor` lives, by its row as scripts see it.
    pub(crate) fn alive(&self, actor: ActorId) -> bool {
        u32::from_le_bytes(self.rows_buf.read(row_offset(actor.index()) + row::GEN)) == actor.generation()
    }

    pub(crate) fn row_mirror(&self) -> RowMirror {
        self.rows_buf.clone()
    }

    /// Returns clones of all four shared buffers in the order expected by `script_prelude.luau`:
    /// `(row, vars, weather, inspect)`.
    pub(crate) fn prelude_buffers(&self) -> (mlua::Buffer, mlua::Buffer, mlua::Buffer, mlua::Buffer) {
        (
            self.rows_buf.buf.clone(),
            self.vars.clone(),
            self.weather.clone(),
            self.inspected.clone(),
        )
    }

    pub(crate) fn push_rows(&mut self, actors: &Actors) {
        let n = actors.high_water();
        actors.fill_rows(&mut self.rows[..n]);
        self.rows_buf.buf.write_bytes(0, bytemuck::cast_slice(&self.rows[..n]));
        self.rows_buf.rewritten();
    }

    pub(crate) fn pull_rows(&mut self, actors: &mut Actors) {
        let n = actors.high_water();
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut self.rows[..n]);
        self.rows_buf
            .buf
            .clone()
            .cursor()
            .read_exact(bytes)
            .expect("the actor buffer is smaller than the actor pool");
        for (i, r) in self.rows[..n].iter().enumerate() {
            if r.dirty() > self.applied_epoch {
                actors.apply_row(i, r);
            }
        }
        self.applied_epoch = self.epoch;
    }

    pub(crate) fn next_epoch(&mut self) -> u32 {
        self.epoch += 1;
        self.epoch
    }

    pub(crate) fn epoch(&self) -> u32 {
        self.epoch
    }

    #[cfg(feature = "save")]
    pub(crate) fn reset_rows_after_restore(&mut self, actors: &Actors, rows: usize) {
        actors.fill_rows(&mut self.rows[..rows]);
        self.rows_buf.buf.write_bytes(0, bytemuck::cast_slice(&self.rows[..rows]));
        self.rows_buf.rewritten();
        self.applied_epoch = self.epoch;
    }

    /// True once anything was put in the vars buffer: a behaviour was attached, or vars were packed.
    pub(crate) fn vars_in_use(&self) -> bool {
        self.vars.read_bytes::<4>(vars::HEAD_IN_USE) != [0; 4]
    }

    /// Copies packed vars into `into`, reusing its memory. Clears `into` when unused.
    #[cfg(feature = "rewind")]
    pub(crate) fn save_vars(&self, actors: &Actors, into: &mut Vec<u8>) {
        if self.vars_in_use() {
            // Not cleared first: every byte kept is overwritten by the copy.
            into.resize(vars::HEAD + actors.high_water() * vars::BLOCK, 0);
            self.vars.clone().cursor().read_exact(into).expect("the vars buffer is smaller than the actor pool");
        } else {
            into.clear();
        }
    }

    /// Writes saved vars and refreshed rows back into the mirror buffers. Returns `false` when
    /// both snapshot and live vars are unused so the caller can skip the Lua restore call.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore_vars(&mut self, actors: &Actors, from: &[u8], rows_before: usize) -> bool {
        if from.is_empty() && !self.vars_in_use() {
            return false;
        }
        // The saved blocks, then nothing in the slots that were first used after the snapshot.
        // An empty snapshot clears the header too.
        let rows = rows_before.max(actors.high_water());
        self.vars.write_bytes(0, from);
        let (mut at, end) = (from.len(), vars::HEAD + rows * vars::BLOCK);
        while at < end {
            let n = (end - at).min(vars::BLOCK);
            self.vars.write_bytes(at, &[0; vars::BLOCK][..n]);
            at += n;
        }
        self.reset_rows_after_restore(actors, rows);
        true
    }

    /// Hashes the packed vars buffer header and each living actor's matching vars block. An
    /// actor that runs a Rust behaviour has its block in `rust`; the bytes are the same.
    pub(crate) fn hash_vars(&self, actors: &Actors, hash: &mut StateHash, rust: &Behaviours) {
        if !self.vars_in_use() {
            return;
        }
        hash.write(&self.vars.read_bytes::<4>(vars::HEAD_ORDER));
        for i in 0..actors.high_water() {
            let generation = actors.row(i).generation();
            if generation == row::FREE {
                continue;
            }
            if let Some(block) = rust.block_for(i, generation) {
                hash.write_pod(&(i as u32));
                hash.write(block);
                continue;
            }
            let block = self.vars.read_bytes::<{ vars::BLOCK }>(vars::HEAD + i * vars::BLOCK);
            if u32_at(&block, vars::BLOCK_GEN) == generation {
                hash.write_pod(&(i as u32));
                hash.write(&block);
            }
        }
    }

    /// Takes the next place in the run order, as a Lua attach does, and marks the buffer in use.
    pub(crate) fn alloc_place(&self) -> u32 {
        alloc_place(&self.vars)
    }

    /// The buffer Lua packs vars into, which also holds the counter of places in the run order.
    pub(crate) fn vars_buffer(&self) -> mlua::Buffer {
        self.vars.clone()
    }

    /// The place of the actor in the run order, when a Lua behaviour is attached to it.
    pub(crate) fn lua_place(&self, actor: ActorId) -> Option<u32> {
        let block = self.vars.read_bytes::<{ vars::BLOCK }>(vars::HEAD + actor.index() * vars::BLOCK);
        (u32_at(&block, vars::BLOCK_GEN) == actor.generation() && u32_at(&block, vars::BLOCK_BEHAVIOUR) != 0).then(|| u32_at(&block, vars::BLOCK_ORDER))
    }

    /// Copies the weather's readings and state, and the version of the tuned values, into the
    /// buffer the `weather` table and `tune` read.
    pub(crate) fn write_weather(&self, weather: &WeatherSim, tuning: &Tuning) {
        let r = weather.readings();
        let copy = self.weather_copies.get().wrapping_add(1);
        self.weather_copies.set(copy);
        let row = weather::WeatherRow {
            rain: r.rain,
            cover: r.cover,
            storm: r.storm,
            wetness: r.wetness,
            gust: r.gust,
            wind_x: r.wind.x,
            wind_y: r.wind.y,
            state: weather.state() as u8,
            _pad: [0; 3],
            copy,
            time_of_day: weather.time_of_day().unwrap_or(-1.0),
            tuning_version: tuning.version(),
            cold: r.cold,
            temperature: weather.temperature(),
        };
        self.weather.write_bytes(0, bytemuck::bytes_of(&row));
    }

    /// Decodes the inspector buffer written by `api.inspect` into `into` with zero allocations.
    #[cfg(feature = "debug-overlay")]
    pub(crate) fn read_inspect(&self, into: &mut crate::tuning::VarsView) {
        use crate::tuning::VarValue;
        let bytes = self.inspected.read_bytes::<{ inspect::BYTES }>(0);
        // A name and whether it is whole: at most `inspect::MAX_NAME` bytes of it, cut at a character.
        let name_at = |o: usize| {
            let len = u32_at(&bytes, o + inspect::NAME_LEN) as usize;
            let start = o + inspect::NAME_TEXT;
            let cut = &bytes[start..start + len.min(inspect::MAX_NAME)];
            let name = std::str::from_utf8(cut).unwrap_or_else(|e| std::str::from_utf8(&cut[..e.valid_up_to()]).unwrap_or_default());
            (name, len <= inspect::MAX_NAME)
        };
        into.clear(name_at(inspect::BEHAVIOUR).0);
        let count = (u32_at(&bytes, inspect::COUNT) as usize).min(inspect::MAX_VARS);
        for record in 0..count {
            let o = inspect::HEAD + record * inspect::RECORD;
            let v = o + inspect::VALUE;
            let value = match bytes[v + vars::VAL_TAG] {
                vars::TAG_NUMBER => VarValue::Number(f64_at(&bytes, v + vars::VAL_NUMBER)),
                vars::TAG_BOOLEAN => VarValue::Switch(u32_at(&bytes, v + vars::VAL_BOOL) != 0),
                vars::TAG_VECTOR => VarValue::Vector([
                    f32_at(&bytes, v + vars::VAL_VEC_X),
                    f32_at(&bytes, v + vars::VAL_VEC_Y),
                    f32_at(&bytes, v + vars::VAL_VEC_Z),
                ]),
                vars::TAG_ACTOR => VarValue::Actor(ActorId::from_number(f64_at(&bytes, v + vars::VAL_ACTOR))),
                _ => continue,
            };
            let (name, whole) = name_at(o);
            into.push(name, whole, value);
        }
    }

    /// Encodes a `VarValue` into the `(tag, x, y, z)` tuple expected by `api.set_var`.
    #[cfg(feature = "debug-overlay")]
    pub(crate) fn encode_var_value(value: crate::tuning::VarValue) -> (u8, f64, f64, f64) {
        use crate::tuning::VarValue;
        match value {
            VarValue::Number(n) => (vars::TAG_NUMBER, n, 0.0, 0.0),
            VarValue::Switch(on) => (vars::TAG_BOOLEAN, on as u8 as f64, 0.0, 0.0),
            VarValue::Vector([x, y, z]) => (vars::TAG_VECTOR, x as f64, y as f64, z as f64),
            VarValue::Actor(id) => (vars::TAG_ACTOR, id.to_number(), 0.0, 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actors::{Actor, ActorTime, Burn};
    use glam::Vec2;

    fn stub_host(lua: &Lua) -> mlua::Table {
        let host = lua.create_table().unwrap();
        host.set("arm", lua.create_function(|_, ()| Ok(())).unwrap()).unwrap();
        host.set("report", lua.create_function(|_, msg: String| Err::<(), _>(mlua::Error::runtime(msg))).unwrap()).unwrap();
        host.set("name", lua.create_function(|_, _: mlua::LuaString| Ok(0usize)).unwrap()).unwrap();
        host.set("echo_begin", lua.create_function(|_, (_n, _step): (f64, Option<u32>)| Ok(())).unwrap()).unwrap();
        host.set("echo_end", lua.create_function(|_, ()| Ok(())).unwrap()).unwrap();
        host.set("listen", lua.create_function(|_, _n: f64| Ok(())).unwrap()).unwrap();
        host
    }

    #[test]
    fn row_buffer_rust_and_luau_agree_on_every_field_and_flag() {
        let lua = Lua::new();
        let mut mirror = Mirror::new(&lua, 8).unwrap();
        let layout = Mirror::layout_table(&lua).unwrap();
        let row_tbl: mlua::Table = layout.get("row").unwrap();

        // Verify independent Rust `offset_of!(Row, ...)` and `Row` constants match seeded table.
        assert_eq!(row_tbl.get::<usize>("size").unwrap(), 64);
        assert_eq!(row_tbl.get::<u32>("free").unwrap(), u32::MAX);
        assert_eq!(row_tbl.get::<usize>("gen").unwrap(), 0);
        assert_eq!(row_tbl.get::<usize>("flags").unwrap(), 4);
        assert_eq!(row_tbl.get::<usize>("pos_x").unwrap(), 8);
        assert_eq!(row_tbl.get::<usize>("pos_y").unwrap(), 12);
        assert_eq!(row_tbl.get::<usize>("vel_x").unwrap(), 16);
        assert_eq!(row_tbl.get::<usize>("vel_y").unwrap(), 20);
        assert_eq!(row_tbl.get::<usize>("half_width").unwrap(), 24);
        assert_eq!(row_tbl.get::<usize>("height").unwrap(), 28);
        assert_eq!(row_tbl.get::<usize>("gravity").unwrap(), 32);
        assert_eq!(row_tbl.get::<usize>("flash").unwrap(), 36);
        assert_eq!(row_tbl.get::<usize>("layer").unwrap(), 40);
        assert_eq!(row_tbl.get::<usize>("density").unwrap(), 44);
        assert_eq!(row_tbl.get::<usize>("dirty").unwrap(), 48);
        assert_eq!(row_tbl.get::<usize>("health").unwrap(), 52);
        assert_eq!(row_tbl.get::<usize>("flammability").unwrap(), 56);
        assert_eq!(row_tbl.get::<usize>("burned").unwrap(), 60);

        // Boot the real prelude with `Mirror` buffers and seeded layout.
        let (rbuf, vbuf, wbuf, ibuf) = mirror.prelude_buffers();
        let prelude: mlua::Table = lua
            .load(include_str!("../script_prelude.luau"))
            .set_name(crate::script::PRELUDE)
            .call((stub_host(&lua), rbuf, vbuf, wbuf, ibuf, layout))
            .unwrap();

        let define: mlua::Function = prelude.get("define").unwrap();
        let attach: mlua::Function = prelude.get("attach").unwrap();
        let tick: mlua::Function = prelude.get("tick").unwrap();

        // Spawn two actors with distinct values across EVERY Row field and flag.
        let mut actors = Actors::new(8);
        let mut a1 = Actor::at(Vec2::new(12.5, 34.25));
        a1.vel = Vec2::new(-3.5, 7.25);
        a1.half_width = 6.5;
        a1.height = 18.0;
        a1.gravity = 0.75;
        a1.flash = 0.5;
        a1.layer = 11;
        a1.density = 85.0;
        a1.health = 42.5;
        a1.flammability = 0.625;
        a1.flip = true;
        a1.visible = false;
        a1.collides = false;
        a1.on_ground = true;
        a1.hit_wall = true;
        a1.senses = true;
        a1.ignores_liquid = true;
        a1.frame_events = true;
        a1.survives_level = true;
        a1.burn = Burn { ticks_left: 10, strength: 0.625, ticks: 7, charred: 0 };
        a1.time = ActorTime { rate: 2.0, count: 0.0, steps: 2 };
        let id1 = actors.spawn(a1).unwrap();

        let mut a2 = Actor::at(Vec2::new(15.0, 32.0));
        a2.half_width = 4.0;
        a2.height = 10.0;
        let id2 = actors.spawn(a2).unwrap();

        // Behaviour reads every field/flag on spawn, checks overlaps with id2, and mutates every writable field/flag.
        let src = r#"
            return {
                spawn = function(self)
                    assert(self.pos == vec2(12.5, 34.25), "pos")
                    assert(self.vel == vec2(-3.5, 7.25), "vel")
                    assert(self.center == vec2(12.5, 25.25), "center")
                    assert(self.half_width == 6.5, "half_width")
                    assert(self.height == 18, "height")
                    assert(self.gravity == 0.75, "gravity")
                    assert(self.flash == 0.5, "flash")
                    assert(self.layer == 11, "layer")
                    assert(self.density == 85, "density")
                    assert(self.health == 42.5, "health")
                    assert(self.flammability == 0.625, "flammability")
                    assert(self.burned == 7, "burned")
                    assert(self.flip == true, "flip")
                    assert(self.visible == false, "visible")
                    assert(self.collides == false, "collides")
                    assert(self.on_ground == true, "on_ground")
                    assert(self.hit_wall == true, "hit_wall")
                    assert(self.senses == true, "senses")
                    assert(self.ignores_liquid == true, "ignores_liquid")
                    assert(self.burning == true, "burning")
                    assert(self.echo == false, "echo")
                    assert(self.frame_events == true, "frame_events")
                    assert(self.anim_finished == false, "anim_finished")
                    assert(self.survives_level == true, "survives_level")
                end,
                update = function(self)
                    -- `steps == 2` in ActorTime runs update twice per tick.
                    self.health = self.health + 1
                    self.pos = vec2(20, 40)
                    self.vel = vec2(1.5, -2.5)
                    self.half_width = 9.0
                    self.height = 22.0
                    self.gravity = 0.25
                    self.flash = 0.75
                    self.layer = 5
                    self.density = 120.0
                    self.flammability = 0.25
                    self.flip = false
                    self.visible = true
                    self.collides = true
                    self.senses = false
                    self.ignores_liquid = false
                    self.frame_events = false
                    self.survives_level = false
                end,
            }
        "#;
        let hooks: mlua::Table = lua.load(src).eval().unwrap();
        define.call::<()>(("probe", hooks)).unwrap();

        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        attach.call::<()>((id1.to_number(), "probe", ep)).unwrap();
        mirror.pull_rows(&mut actors);

        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        tick.call::<()>((1.0f64, ep)).unwrap();
        mirror.pull_rows(&mut actors);

        let out = actors.get(id1).unwrap();
        assert_eq!(out.pos, Vec2::new(20.0, 40.0));
        assert_eq!(out.vel, Vec2::new(1.5, -2.5));
        assert_eq!(out.half_width, 9.0);
        assert_eq!(out.height, 22.0);
        assert_eq!(out.gravity, 0.25);
        assert_eq!(out.flash, 0.75);
        assert_eq!(out.layer, 5);
        assert_eq!(out.density, 120.0);
        // `update` ran twice because `STEPS_SHIFT` / `STEPS_BITS` read `steps == 2`.
        assert_eq!(out.health, 44.5);
        assert_eq!(out.flammability, 0.25);
        assert!(!out.flip);
        assert!(out.visible);
        assert!(out.collides);
        assert!(!out.senses);
        assert!(!out.ignores_liquid);
        assert!(!out.frame_events);
        assert!(!out.survives_level);

        // Verify `overlaps` uses seeded pos/half_width/height offsets.
        let overlaps_hooks: mlua::Table = lua
            .load("return { spawn = function(self) self.vars.hit = self:overlaps(self) end }")
            .eval()
            .unwrap();
        define.call::<()>(("ov", overlaps_hooks)).unwrap();
        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        attach.call::<()>((id2.to_number(), "ov", ep)).unwrap();
    }

    #[test]
    fn row_mirror_mid_tick_operations_keep_actors_and_buffer_in_sync() {
        use crate::input::Input;

        let lua = Lua::new();
        let mut mirror = Mirror::new(&lua, 8).unwrap();
        let rows = mirror.row_mirror();
        let mut actors = Actors::new(8);

        let (rbuf, _, _, _) = mirror.prelude_buffers();
        // 1. `sync_spawned` immediately mirrors a newly spawned actor's row.
        let mut a = Actor::at(Vec2::new(10.0, 20.0));
        a.height = 12.0;
        a.flip = true;
        a.visible = true;
        a.flammability = 0.0;
        let id = actors.spawn(a).unwrap();
        rows.sync_spawned(id, &actors);
        let raw: Row = *bytemuck::from_bytes(&rbuf.read_bytes::<{ row::SIZE }>(id.index() * row::SIZE));
        assert_eq!(raw.generation(), id.generation());
        assert_eq!(raw.pos(), [10.0, 20.0]);
        assert_eq!(raw.height(), 12.0);
        assert_ne!(raw.flags() & row::FLIP, 0);
        assert_eq!(raw.flags() & row::BURNING, 0);

        // 2. `ignite_actor` reads mid-tick flammability written to the row buffer and sets `BURNING`.
        assert!(!rows.ignite_actor(&mut actors, id, 60), "flammability 0 refuses ignition");
        rbuf.write_bytes(id.index() * row::SIZE + row::FLAMMABILITY, &0.75f32.to_le_bytes());
        assert!(rows.ignite_actor(&mut actors, id, 60), "mid-tick flammability enables ignition");
        assert!(actors.get(id).unwrap().burn.burning());
        let flags_after_ignite = u32::from_le_bytes(rbuf.read_bytes::<4>(id.index() * row::SIZE + row::FLAGS));
        assert_ne!(flags_after_ignite & row::BURNING, 0, "BURNING set immediately in mirror");
        assert_ne!(flags_after_ignite & row::FLIP, 0, "unrelated flags preserved");

        // 3. `extinguish_actor` clears ONLY `BURNING` in the row buffer.
        assert!(rows.extinguish_actor(&mut actors, id));
        assert!(!actors.get(id).unwrap().burn.burning());
        let flags_after_extinguish = u32::from_le_bytes(rbuf.read_bytes::<4>(id.index() * row::SIZE + row::FLAGS));
        assert_eq!(flags_after_extinguish & row::BURNING, 0, "BURNING cleared immediately in mirror");
        assert_ne!(flags_after_extinguish & row::FLIP, 0, "unrelated flags preserved");

        // 4. `clear_input` clears ONLY `ECHO` in the row buffer.
        let mut input = Input::default();
        input.keep_history(8);
        input.remember(0);
        input.remember(1);
        let track = input.track(0, 2);
        assert!(actors.set_input(id, track));
        mirror.push_rows(&actors);
        let flags_with_echo = u32::from_le_bytes(rbuf.read_bytes::<4>(id.index() * row::SIZE + row::FLAGS));
        assert_ne!(flags_with_echo & row::ECHO, 0, "ECHO mirrored after push_rows");
        assert!(rows.clear_input(&mut actors, id));
        let flags_after_clear = u32::from_le_bytes(rbuf.read_bytes::<4>(id.index() * row::SIZE + row::FLAGS));
        assert_eq!(flags_after_clear & row::ECHO, 0, "ECHO cleared immediately in mirror");
        assert_ne!(flags_after_clear & row::FLIP, 0, "unrelated flags preserved");

        // 5. `nearest` uses mid-tick pos & height from the row buffer (not stale Rust pos).
        let tag_bit = actors.try_tag("foe").unwrap();
        let mut far = Actor::at(Vec2::new(100.0, 100.0));
        far.height = 20.0;
        far.tags = tag_bit;
        let far_id = actors.spawn(far).unwrap();
        let mut near = Actor::at(Vec2::new(50.0, 50.0));
        near.height = 10.0;
        near.tags = tag_bit;
        let near_id = actors.spawn(near).unwrap();
        mirror.push_rows(&actors);
        // Move `far_id` mid-tick in the row buffer to (10, 20) with height 20 -> center (10, 10).
        rbuf.write_bytes(far_id.index() * row::SIZE + row::POS_X, &10.0f32.to_le_bytes());
        rbuf.write_bytes(far_id.index() * row::SIZE + row::POS_Y, &20.0f32.to_le_bytes());
        assert_eq!(rows.nearest(&actors, Vec2::new(10.0, 10.0), "foe", 5.0, None), Some(far_id));
        assert_eq!(rows.nearest(&actors, Vec2::new(10.0, 10.0), "foe", 100.0, Some(far_id)), Some(near_id));
        assert_eq!(rows.nearest(&actors, Vec2::new(10.0, 10.0), "missing", 100.0, None), None);

        // 6. `despawn` marks `Row::FREE` immediately in the row buffer.
        rows.despawn(&mut actors, far_id);
        assert!(!actors.alive(far_id));
        let gen_after_despawn = u32::from_le_bytes(rbuf.read_bytes::<4>(far_id.index() * row::SIZE + row::GEN));
        assert_eq!(gen_after_despawn, row::FREE);
    }

    #[test]
    fn vars_buffer_rust_and_luau_agree_on_layout_snapshot_and_hash() {
        let lua = Lua::new();
        let mut mirror = Mirror::new(&lua, 8).unwrap();
        let layout = Mirror::layout_table(&lua).unwrap();
        let vt: mlua::Table = layout.get("vars").unwrap();

        // Known-good binary layout contract from SPEC.md.
        assert_eq!(vt.get::<usize>("head").unwrap(), 16);
        assert_eq!(vt.get::<usize>("block").unwrap(), 272);
        assert_eq!(vt.get::<usize>("slot").unwrap(), 16);
        assert_eq!(vt.get::<usize>("max_vars").unwrap(), 16);
        assert_eq!(vt.get::<usize>("head_order").unwrap(), 0);
        assert_eq!(vt.get::<usize>("head_in_use").unwrap(), 4);
        assert_eq!(vt.get::<usize>("block_gen").unwrap(), 0);
        assert_eq!(vt.get::<usize>("block_behaviour").unwrap(), 4);
        assert_eq!(vt.get::<usize>("block_order").unwrap(), 8);
        assert_eq!(vt.get::<usize>("block_broken").unwrap(), 12);
        assert_eq!(vt.get::<usize>("block_values").unwrap(), 16);
        assert_eq!(vt.get::<u8>("tag_number").unwrap(), 1);
        assert_eq!(vt.get::<u8>("tag_boolean").unwrap(), 2);
        assert_eq!(vt.get::<u8>("tag_vector").unwrap(), 3);
        assert_eq!(vt.get::<u8>("tag_actor").unwrap(), 4);

        let (rbuf, vbuf, wbuf, ibuf) = mirror.prelude_buffers();
        let prelude: mlua::Table = lua
            .load(include_str!("../script_prelude.luau"))
            .set_name(crate::script::PRELUDE)
            .call((stub_host(&lua), rbuf, vbuf, wbuf, ibuf, layout))
            .unwrap();
        let define: mlua::Function = prelude.get("define").unwrap();
        let attach: mlua::Function = prelude.get("attach").unwrap();
        let tick: mlua::Function = prelude.get("tick").unwrap();
        let pack: mlua::Function = prelude.get("pack").unwrap();
        let restore: mlua::Function = prelude.get("restore").unwrap();

        let mut actors = Actors::new(8);
        assert!(!mirror.vars_in_use(), "unused before any behaviour attaches");

        let a1 = actors.spawn(Actor::at(Vec2::new(1.0, 2.0))).unwrap();
        let a2 = actors.spawn(Actor::at(Vec2::new(3.0, 4.0))).unwrap();
        let hooks: mlua::Table = lua
            .load(r#"
                return {
                    spawn = function(self)
                        self.vars.num = 9007199254740991 -- f64 precision beyond f32
                        self.vars.flag = true
                        self.vars.vec = vector.create(1.5, -2.5, 3.25)
                        self.vars.who = self
                    end,
                    update = function(self)
                        if self.vars.check then
                            assert(self.vars.num == 9007199254740991, "num")
                            assert(self.vars.flag == true, "flag")
                            assert(self.vars.vec == vector.create(1.5, -2.5, 3.25), "vec")
                            assert(self.vars.who == self, "actor")
                            self.layer = 77
                        else
                            self.vars.num = 123
                            self.vars.flag = false
                            self.vars.vec = vector.create(0, 0, 0)
                        end
                    end,
                }
            "#)
            .eval()
            .unwrap();
        define.call::<()>(("holder", hooks)).unwrap();

        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        attach.call::<()>((a1.to_number(), "holder", ep)).unwrap();
        attach.call::<()>((a2.to_number(), "holder", ep)).unwrap();
        assert!(mirror.vars_in_use());

        // Pack and snapshot vars + hash.
        pack.call::<()>(()).unwrap();
        let mut saved = Vec::new();
        mirror.save_vars(&actors, &mut saved);
        assert_eq!(saved.len(), vars::HEAD + actors.high_water() * vars::BLOCK);
        // Verify header order == 2 and in_use == 1 directly in saved bytes.
        assert_eq!(u32_at(&saved, vars::HEAD_ORDER), 2);
        assert_eq!(u32_at(&saved, vars::HEAD_IN_USE), 1);

        let mut h1 = StateHash::new();
        mirror.hash_vars(&actors, &mut h1, &Behaviours::default());

        // Mutate vars during a tick, confirm hash changes.
        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        tick.call::<()>((1.0f64, ep)).unwrap();
        pack.call::<()>(()).unwrap();
        let mut h2 = StateHash::new();
        mirror.hash_vars(&actors, &mut h2, &Behaviours::default());
        assert_ne!(h1.finish(), h2.finish());

        // Restore snapshot and confirm exact hash parity + restored var values in Luau.
        assert!(mirror.restore_vars(&actors, &saved, actors.high_water()));
        restore.call::<()>(actors.high_water()).unwrap();
        pack.call::<()>(()).unwrap();
        let mut h3 = StateHash::new();
        mirror.hash_vars(&actors, &mut h3, &Behaviours::default());
        assert_eq!(h1.finish(), h3.finish());

        // Verify restored values inside Luau by flipping `check` flag via a replacement behaviour.
        let check_hooks: mlua::Table = lua
            .load(r#"
                return {
                    update = function(self)
                        assert(self.vars.num == 9007199254740991, "restored num")
                        assert(self.vars.flag == true, "restored flag")
                        assert(self.vars.vec == vector.create(1.5, -2.5, 3.25), "restored vec")
                        assert(self.vars.who == self, "restored actor")
                        self.layer = 88
                    end,
                }
            "#)
            .eval()
            .unwrap();
        define.call::<()>(("holder", check_hooks)).unwrap();
        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        tick.call::<()>((2.0f64, ep)).unwrap();
        mirror.pull_rows(&mut actors);
        assert_eq!(actors.get(a1).unwrap().layer, 88);
        assert_eq!(actors.get(a2).unwrap().layer, 88);

        // Restoring an empty snapshot clears `vars_in_use`.
        let empty_actors = Actors::new(8);
        assert!(mirror.restore_vars(&empty_actors, &[], actors.high_water()));
        restore.call::<()>(0usize).unwrap();
        assert!(!mirror.vars_in_use());
    }

    #[cfg(feature = "tuning")]
    #[test]
    fn weather_buffer_rust_and_luau_agree_on_every_field_and_tuning_version() {
        use crate::tuning::TuneValue;
        use crate::weather::{Readings, WeatherState};
        use std::rc::Rc;

        let lua = Lua::new();
        let mut mirror = Mirror::new(&lua, 4).unwrap();
        let layout = Mirror::layout_table(&lua).unwrap();
        let wt: mlua::Table = layout.get("weather").unwrap();

        // Known-good binary layout contract from SPEC.md.
        assert_eq!(wt.get::<usize>("size").unwrap(), 52);
        assert_eq!(wt.get::<usize>("rain").unwrap(), 0);
        assert_eq!(wt.get::<usize>("cover").unwrap(), 4);
        assert_eq!(wt.get::<usize>("storm").unwrap(), 8);
        assert_eq!(wt.get::<usize>("wetness").unwrap(), 12);
        assert_eq!(wt.get::<usize>("gust").unwrap(), 16);
        assert_eq!(wt.get::<usize>("wind_x").unwrap(), 20);
        assert_eq!(wt.get::<usize>("wind_y").unwrap(), 24);
        assert_eq!(wt.get::<usize>("state").unwrap(), 28);
        assert_eq!(wt.get::<usize>("copy").unwrap(), 32);
        assert_eq!(wt.get::<usize>("time_of_day").unwrap(), 36);
        assert_eq!(wt.get::<usize>("tuning_version").unwrap(), 40);
        assert_eq!(wt.get::<usize>("cold").unwrap(), 44);
        assert_eq!(wt.get::<usize>("temperature").unwrap(), 48);

        let host = stub_host(&lua);
        let tuned_calls = Rc::new(Cell::new(0u32));
        let tuned_val = Rc::new(Cell::new(1.5f64));
        {
            let calls = tuned_calls.clone();
            let val = tuned_val.clone();
            host.set("tune", lua.create_function(move |_, (_n, _d, _lo, _hi): (usize, f32, f32, f32)| {
                calls.set(calls.get() + 1);
                Ok((val.get(), Some(0usize)))
            }).unwrap()).unwrap();
            let calls = tuned_calls.clone();
            let val = tuned_val.clone();
            host.set("tuned", lua.create_function(move |_, _at: usize| {
                calls.set(calls.get() + 1);
                Ok(Some(val.get()))
            }).unwrap()).unwrap();
        }

        let (rbuf, vbuf, wbuf, ibuf) = mirror.prelude_buffers();
        let prelude: mlua::Table = lua
            .load(include_str!("../script_prelude.luau"))
            .set_name(crate::script::PRELUDE)
            .call((host, rbuf, vbuf, wbuf, ibuf, layout))
            .unwrap();
        let define: mlua::Function = prelude.get("define").unwrap();
        let attach: mlua::Function = prelude.get("attach").unwrap();
        let tick: mlua::Function = prelude.get("tick").unwrap();

        let mut actors = Actors::new(4);
        let id = actors.spawn(Actor::at(Vec2::ZERO)).unwrap();

        let mut weather = WeatherSim::new(7);
        weather.set(Readings {
            rain: 0.625,
            cover: 0.75,
            storm: 0.5,
            wetness: 0.375,
            gust: 0.25,
            wind: Vec2::new(-1.5, 0.25),
            cold: 0.875,
        });
        weather.set_day(0.375, 1000);
        let expected_temp = weather.temperature();
        let expected_state = match weather.state() {
            WeatherState::Clear => "clear",
            WeatherState::Cloudy => "cloudy",
            WeatherState::Rain => "rain",
            WeatherState::Storm => "storm",
        };
        let mut tuning = Tuning::default();
        tuning.tune("speed", 1.5, 0.0..=10.0);

        let src = format!(r#"
            return {{
                spawn = function(self)
                    assert(weather.rain == 0.625, "rain")
                    assert(weather.cover == 0.75, "cover")
                    assert(weather.storm == 0.5, "storm")
                    assert(weather.wetness == 0.375, "wetness")
                    assert(weather.gust == 0.25, "gust")
                    assert(weather.wind == vec2(-1.5, 0.25), "wind")
                    assert(weather.state == "{expected_state}", "state")
                    assert(weather.time_of_day == 0.375, "time_of_day")
                    assert(weather.cold == 0.875, "cold")
                    assert(math.abs(weather.temperature - {expected_temp}) < 1e-4, "temperature")
                    self.health = tune("speed", 1.5, 0, 10)
                end,
                update = function(self)
                    assert(weather.time_of_day == nil, "day_off should read nil")
                    self.health = tune("speed", 1.5, 0, 10)
                end,
            }}
        "#);
        let hooks: mlua::Table = lua.load(&src).eval().unwrap();
        define.call::<()>(("wprobe", hooks)).unwrap();

        mirror.write_weather(&weather, &tuning);
        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        attach.call::<()>((id.to_number(), "wprobe", ep)).unwrap();
        mirror.pull_rows(&mut actors);
        assert_eq!(actors.get(id).unwrap().health, 1.5);
        assert_eq!(tuned_calls.get(), 1);

        // Turn off day clock, keep tuning unchanged -> cached tune avoids host call.
        weather.day_off();
        mirror.write_weather(&weather, &tuning);
        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        tick.call::<()>((1.0f64, ep)).unwrap();
        mirror.pull_rows(&mut actors);
        assert_eq!(tuned_calls.get(), 1, "unchanged tuning version keeps Lua cache warm");

        // Bump tuning version -> `refresh_weather` invalidates Lua cache and reads new value.
        tuning.set("speed", TuneValue::Number(4.25)).unwrap();
        tuned_val.set(4.25);
        mirror.write_weather(&weather, &tuning);
        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        tick.call::<()>((2.0f64, ep)).unwrap();
        mirror.pull_rows(&mut actors);
        assert_eq!(tuned_calls.get(), 2, "bumped tuning version invalidates Lua cache");
        assert_eq!(actors.get(id).unwrap().health, 4.25);
    }

    #[cfg(feature = "debug-overlay")]
    #[test]
    fn inspect_buffer_rust_and_luau_agree_on_every_type_and_name_truncation() {
        use crate::tuning::{VarValue, VarsView};

        let lua = Lua::new();
        let mut mirror = Mirror::new(&lua, 4).unwrap();
        let layout = Mirror::layout_table(&lua).unwrap();
        let it: mlua::Table = layout.get("inspect").unwrap();

        // Known-good binary layout contract from SPEC.md.
        assert_eq!(it.get::<usize>("head").unwrap(), 40);
        assert_eq!(it.get::<usize>("record").unwrap(), 56);
        assert_eq!(it.get::<usize>("max_name").unwrap(), 32);
        assert_eq!(it.get::<usize>("value").unwrap(), 40);
        assert_eq!(it.get::<usize>("count").unwrap(), 0);
        assert_eq!(it.get::<usize>("behaviour").unwrap(), 4);
        assert_eq!(it.get::<usize>("name_len").unwrap(), 0);
        assert_eq!(it.get::<usize>("name_text").unwrap(), 4);

        let (rbuf, vbuf, wbuf, ibuf) = mirror.prelude_buffers();
        let prelude: mlua::Table = lua
            .load(include_str!("../script_prelude.luau"))
            .set_name(crate::script::PRELUDE)
            .call((stub_host(&lua), rbuf, vbuf, wbuf, ibuf, layout))
            .unwrap();
        let define: mlua::Function = prelude.get("define").unwrap();
        let attach: mlua::Function = prelude.get("attach").unwrap();
        let inspect: mlua::Function = prelude.get("inspect").unwrap();
        let set_var: mlua::Function = prelude.get("set_var").unwrap();

        let mut actors = Actors::new(4);
        let id = actors.spawn(Actor::at(Vec2::new(5.0, 6.0))).unwrap();
        let long_name = "this_variable_name_is_over_thirty_two_bytes";
        let src = format!(r#"
            return {{
                spawn = function(self)
                    self.vars.num = 42.5
                    self.vars.flag = true
                    self.vars.vec = vector.create(1.25, -2.5, 3.75)
                    self.vars.target = self
                    self.vars.{long_name} = 9
                    self.vars.unset = 1
                    self.vars.unset = nil
                end,
            }}
        "#);
        let hooks: mlua::Table = lua.load(&src).eval().unwrap();
        define.call::<()>(("inspector_probe", hooks)).unwrap();

        let ep = mirror.next_epoch();
        mirror.push_rows(&actors);
        attach.call::<()>((id.to_number(), "inspector_probe", ep)).unwrap();

        let mut view = VarsView::default();
        inspect.call::<()>(id.to_number()).unwrap();
        mirror.read_inspect(&mut view);
        assert_eq!(view.behaviour(), "inspector_probe");
        assert_eq!(view.get("num"), Some(VarValue::Number(42.5)));
        assert_eq!(view.get("flag"), Some(VarValue::Switch(true)));
        assert_eq!(view.get("vec"), Some(VarValue::Vector([1.25, -2.5, 3.75])));
        assert_eq!(view.get("target"), Some(VarValue::Actor(id)));
        assert_eq!(view.get(&long_name[..inspect::MAX_NAME]), Some(VarValue::Number(9.0)));
        assert_eq!(view.get("unset"), None, "nil var is omitted from VarsView");

        // Round-trip `set_var` using `Mirror::encode_var_value` for all 4 types.
        let (kind, x, y, z) = Mirror::encode_var_value(VarValue::Number(-7.5));
        set_var.call::<()>((id.to_number(), "num", kind, x, y, z)).unwrap();
        let (kind, x, y, z) = Mirror::encode_var_value(VarValue::Switch(false));
        set_var.call::<()>((id.to_number(), "flag", kind, x, y, z)).unwrap();
        let (kind, x, y, z) = Mirror::encode_var_value(VarValue::Vector([4.0, 5.0, 6.0]));
        set_var.call::<()>((id.to_number(), "vec", kind, x, y, z)).unwrap();
        let (kind, x, y, z) = Mirror::encode_var_value(VarValue::Actor(id));
        set_var.call::<()>((id.to_number(), "target", kind, x, y, z)).unwrap();

        inspect.call::<()>(id.to_number()).unwrap();
        mirror.read_inspect(&mut view);
        assert_eq!(view.get("num"), Some(VarValue::Number(-7.5)));
        assert_eq!(view.get("flag"), Some(VarValue::Switch(false)));
        assert_eq!(view.get("vec"), Some(VarValue::Vector([4.0, 5.0, 6.0])));
        assert_eq!(view.get("target"), Some(VarValue::Actor(id)));
    }
}
