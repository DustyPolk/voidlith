//! Engine functions about actors: spawning and despawning, broadcasts, fire, echoes,
//! animation, tags, carried lights, hearing, finding actors, and shattering their sprites.

use super::host::{Name, Params, Registrar, params, rt};
use super::mirror::RowMirror;
use super::{Work, charge};
use crate::actors::{Actor, ActorId, Broadcast, HookArg};
use crate::color::Color;
use crate::gfx::particles::{Impulse, Shatter};
use glam::Vec2;

/// A hook argument as it crosses between Rust and Lua: a kind (0 none, 1 a number, 2 a
/// vector, 3 an actor) and up to two numbers.
pub(super) type WireArg = (u8, f64, f64);

pub(super) fn encode(arg: HookArg) -> WireArg {
    match arg {
        HookArg::Number(x) => (1, x, 0.0),
        HookArg::Vector(v) => (2, v.x as f64, v.y as f64),
        HookArg::Actor(a) => (3, a.to_number(), 0.0),
    }
}

fn decode((kind, x, y): WireArg) -> Option<HookArg> {
    match kind {
        1 => Some(HookArg::Number(x)),
        2 => Some(HookArg::Vector(Vec2::new(x as f32, y as f32))),
        3 => Some(HookArg::Actor(ActorId::from_number(x))),
        _ => None,
    }
}

/// `host.broadcast`: a hook's name and up to `Broadcast::MAX_ARGS` arguments; the first
/// argument of kind 0 ends the list.
struct BroadcastParams {
    hook: Name,
    args: [WireArg; Broadcast::MAX_ARGS],
}

impl Params for BroadcastParams {
    type Lua = (Name, u8, f64, f64, u8, f64, f64, u8, f64, f64, u8, f64, f64);
    fn from_lua((hook, k1, x1, y1, k2, x2, y2, k3, x3, y3, k4, x4, y4): Self::Lua) -> Self {
        BroadcastParams { hook, args: [(k1, x1, y1), (k2, x2, y2), (k3, x3, y3), (k4, x4, y4)] }
    }
}

params! {
    /// `host.shatter`: breaks an actor's current frame into pieces. `ax, ay` mean what the
    /// impulse needs: the point to fly away from, the direction of the cut, the row delay, or
    /// the wind.
    struct ShatterParams {
        actor: f64,
        x: f32,
        y: f32,
        flip: bool,
        impulse: Name,
        ax: f32,
        ay: f32,
        speed: f32,
        kind: u8,
        life: f32,
    }
}

pub(super) fn register(r: &Registrar, rows: &RowMirror) -> mlua::Result<()> {
    let id = ActorId::from_number;

    r.add_params("broadcast", move |w, p: BroadcastParams| {
        let hook = w.actors.hook(&p.hook);
        let mut args = [HookArg::Number(0.0); Broadcast::MAX_ARGS];
        let mut count = 0;
        for arg in p.args.into_iter().map_while(decode) {
            args[count] = arg;
            count += 1;
        }
        Ok(w.actors.broadcast(hook, &args[..count]))
    })?;

    let rm = rows.clone();
    r.add("spawn", move |w, (sheet, x, y): (Name, f32, f32)| {
        let mut actor = Actor::at(Vec2::new(x, y));
        if let Some(s) = w.assets.find(&sheet) {
            actor.sheet = Some(s);
            actor.anim = w.assets.sheet(s).all();
        }
        let Some(new) = w.actors.spawn(actor) else { return Ok(None) };
        // Lua must see the new actor's row at once.
        rm.sync_spawned(new, &w.actors);
        Ok(Some(new.to_number()))
    })?;
    // An actor's fire (`Actors::ignite`, `extinguish`). Lua may have set the flammability in
    // this tick, in the row, so the row's value is taken first; the row's burning flag is set
    // at once, so that `self.burning` reads true straight after.
    let rm = rows.clone();
    r.add("ignite_actor", move |w, (n, ticks): (f64, u32)| Ok(rm.ignite_actor(&mut w.actors, id(n), ticks)))?;
    let rm = rows.clone();
    r.add("extinguish_actor", move |w, n: f64| Ok(rm.extinguish_actor(&mut w.actors, id(n))))?;
    let rm = rows.clone();
    r.add("despawn", move |w, n: f64| {
        rm.despawn(&mut w.actors, id(n));
        Ok(())
    })?;

    // Echoes (SPEC 15.4): the run loop brackets the hooks of an actor driven by a track with
    // these two, so that `input` reads the track's frame for its tick, and for each step of
    // it in a fast time bubble.
    r.add("echo_begin", move |w, (n, step): (f64, Option<u32>)| {
        if let Some(frame) = w.actors.input_at_step(id(n), step.unwrap_or(0)) {
            w.input.read_as(&frame);
        }
        Ok(())
    })?;
    r.add("echo_end", |w, ()| {
        w.input.read_live();
        Ok(())
    })?;
    // Drives an actor by the input of the ticks played from `from` to `to`, from the next
    // tick on: its hooks may have run in this one already.
    r.add("set_input", move |w, (n, from, to, looped): (f64, f64, f64, Option<bool>)| {
        let track = w.input.track(from.max(0.0) as u64, to.max(0.0) as u64).looped(looped.unwrap_or(false));
        charge(Work::InputTicks(track.len() as u64));
        Ok(w.actors.set_input_next_tick(id(n), track))
    })?;
    let rm = rows.clone();
    r.add("clear_input", move |w, n: f64| Ok(rm.clear_input(&mut w.actors, id(n))))?;

    // Plays a tag; the one it plays already goes on, unless `restart` is true.
    r.add("play", move |w, (n, tag, restart): (f64, Name, Option<bool>)| {
        if let Some(a) = w.sim.actors.get_mut(id(n))
            && let Some(s) = a.sheet
        {
            let next = w.assets.sheet(s).tag(&tag);
            if restart == Some(true) || (next.tag, next.from, next.to) != (a.anim.tag, a.anim.from, a.anim.to) {
                a.anim = next;
            }
        }
        Ok(())
    })?;
    r.add("tag", move |w, (n, name): (f64, Name)| {
        let Some(bit) = w.actors.try_tag(&name) else {
            return Err(rt(format!("cannot add the tag '{name}': at most 32 actor tags are supported")));
        };
        if let Some(a) = w.actors.get_mut(id(n)) {
            a.tags |= bit;
        }
        Ok(())
    })?;
    r.add("has_tag", move |w, (n, name): (f64, Name)| {
        Ok(w.actors.tag_bit(&name).is_some_and(|bit| w.actors.get(id(n)).is_some_and(|a| a.tags & bit != 0)))
    })?;

    r.add("light", move |w, (n, radius, color, intensity): (f64, f32, u32, f32)| {
        if let Some(a) = w.actors.get_mut(id(n)) {
            (a.light_radius, a.light_color, a.light_intensity) = (radius, Color::hex(color), intensity);
        }
        Ok(())
    })?;
    // Turns an actor's carried light into a spot along (dx, dy), within `angle` radians of
    // it; 0 makes it a point light again, and a negative angle keeps the one it has (0.5 if
    // it had none).
    r.add("aim_light", move |w, (n, dx, dy, angle): (f64, f32, f32, f32)| {
        if let Some(a) = w.actors.get_mut(id(n)) {
            a.light_dir = Vec2::new(dx, dy).normalize_or(a.light_dir);
            a.light_angle = if angle < 0.0 { if a.light_angle > 0.0 { a.light_angle } else { 0.5 } } else { angle.min(std::f32::consts::PI) };
        }
        Ok(())
    })?;

    // An actor's hearing (`self.hearing`), which is not in the shared rows.
    r.add("hearing", move |w, n: f64| Ok(w.actors.get(id(n)).map_or(0.0, |a| a.hearing)))?;
    r.add("set_hearing", move |w, (n, hearing): (f64, f32)| {
        if let Some(a) = w.actors.get_mut(id(n)) {
            a.hearing = if hearing.is_finite() { hearing.max(0.0) } else { 0.0 };
        }
        Ok(())
    })?;
    // A behaviour with a `heard` hook gives an actor that hears nothing the default hearing.
    r.add("listen", move |w, n: f64| {
        if let Some(a) = w.actors.get_mut(id(n))
            && a.hearing <= 0.0
        {
            a.hearing = crate::noise::DEFAULT_HEARING;
        }
        Ok(())
    })?;

    let rm = rows.clone();
    r.add("nearest", move |w, (x, y, tag, radius, exclude): (f32, f32, Name, f32, Option<f64>)| {
        charge(Work::Actors(w.actors.high_water() as u64));
        Ok(rm.nearest(&w.actors, Vec2::new(x, y), &tag, radius, exclude.map(id)).map(ActorId::to_number))
    })?;
    // The ids of the actors with a tag, in the table `world.find` returns.
    r.add_lua("find", |lua, w, tag: Name| {
        charge(Work::Actors(w.actors.high_water() as u64));
        let bit = w.actors.tag_bit(&tag).unwrap_or(0);
        lua.create_sequence_from(w.actors.iter().filter(|(_, a)| a.tags & bit != 0).map(|(i, _)| i.to_number()))
    })?;

    // Only a drawn world has sprites to break: in a bare one nothing shatters.
    r.add_params("shatter", move |w, p: ShatterParams| {
        let Some(actor) = w.actors.get(id(p.actor)) else { return Ok(0) };
        let Some(sheet) = actor.sheet.and_then(|s| w.assets.sheets().get(s.0 as usize)) else { return Ok(0) };
        let mut what = Shatter::sprite(sheet.sprite(&actor.anim), Vec2::new(p.x, p.y)).kind(p.kind).life(p.life).flip_x(p.flip);
        // A different seed for every actor and tick of the world's clock, the same on every run.
        what.seed = (w.time.world_ticks() as u32).wrapping_mul(31).wrapping_add(p.actor as u32);
        let (ax, ay, speed) = (p.ax, p.ay, p.speed);
        // An explosion's origin is measured from the sprite's middle, which the renderer knows.
        let impulse = match &*p.impulse {
            "explode" => None,
            "slice" => Some(Impulse::Slice { dir: Vec2::new(ax, ay), speed }),
            "crumble" => Some(Impulse::Crumble { row_delay: ax }),
            "blow" => Some(Impulse::BlowAway { wind: Vec2::new(ax, ay) }),
            other => return Err(rt(format!("unknown impulse '{other}': use explode, slice, crumble or blow"))),
        };
        let Some(gfx) = w.gfx.as_deref_mut() else { return Ok(0) };
        what.impulse = impulse.unwrap_or_else(|| Impulse::Explode { origin: Vec2::new(ax, ay) - gfx.center_of(&what), speed });
        let pieces = gfx.shatter(what);
        charge(Work::Particles(pieces as u64));
        Ok(pieces)
    })
}
