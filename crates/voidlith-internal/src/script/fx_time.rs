//! Engine functions about effects and time: shockwaves, flashes, shake, ripples, heat haze,
//! trails, hit-stop, impacts, particle bursts, random numbers, rewinding, time bubbles and the
//! time scale.

use super::host::{Name, Registrar, params, rt};
use super::{Work, charge, probing};
use crate::bubbles::BubbleShape;
use crate::color::Color;
use crate::fx::{Impact, ScriptPrim, ScriptPrimKind, Trail};
use crate::gfx::atlas::Sprite;
use crate::tween::{Ease, Tween, tween};
use crate::world_ctx::WorldCtx;
use glam::Vec2;
use mlua::{Value, Vector};

fn first_frame(w: &WorldCtx, sheet: &str) -> mlua::Result<Sprite> {
    let frames = w.assets.find(sheet).map(|id| &w.assets.sheet(id).frames);
    frames.and_then(|f| f.first().copied()).ok_or_else(|| rt(format!("there is no sprite sheet named '{sheet}' with a frame in it")))
}

params! {
    /// `host.draw_prim`: one pixel-perfect primitive queued in `FxPool` for `ticks` game ticks.
    struct DrawPrimParams {
        kind: u8,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        width: f32,
        color: u32,
        layer: u8,
        emissive: f32,
        gloss: f32,
        opacity: f32,
        unlit: bool,
        casts_shadow: bool,
        ticks: u32,
    }
}

params! {
    /// `host.impact`: one heavy hit (`WorldCtx::impact`), without a shattered sprite: the
    /// prelude shatters one with its own call.
    struct ImpactParams {
        x: f32,
        y: f32,
        radius: f32,
        strength: f32,
        color: u32,
        intensity: f32,
        shake: f32,
        hitstop: u32,
        ticks: u32,
    }
}

params! {
    /// `host.burst`: particles thrown out from a point (`WorldCtx::burst`).
    struct BurstParams {
        x: f32,
        y: f32,
        count: u32,
        speed: f32,
        color: u32,
        kind: u8,
        life: f32,
    }
}

pub(super) fn register(r: &Registrar) -> mlua::Result<()> {
    r.add("shockwave", |w, (x, y, radius, strength, ticks, after): (f32, f32, f32, f32, u32, u32)| {
        w.fx.shockwave(Vec2::new(x, y), radius, strength, ticks).after(after);
        Ok(())
    })?;
    r.add("flash", |w, (x, y, radius, color, intensity, ticks, after): (f32, f32, f32, u32, f32, u32, u32)| {
        w.fx.flash(Vec2::new(x, y), radius, Color::hex(color), intensity, ticks).after(after);
        Ok(())
    })?;
    r.add("shake", |w, (amplitude, ticks, after): (f32, u32, u32)| {
        w.fx.shake(amplitude, ticks).after(after);
        Ok(())
    })?;
    r.add("ripple", |w, (x, y, radius, strength, ticks, after): (f32, f32, f32, f32, u32, u32)| {
        w.fx.ripple(Vec2::new(x, y), radius, strength, ticks).after(after);
        Ok(())
    })?;
    r.add("haze", |w, (sheet, x, y, strength, ticks, after): (Name, f32, f32, f32, u32, u32)| {
        let mask = first_frame(w, &sheet)?;
        w.fx.haze(mask, Vec2::new(x, y), strength, ticks).after(after);
        Ok(())
    })?;
    r.add("trail", |w, (sheet, x0, y0, x1, y1, ticks, amount, layer, after): (Name, f32, f32, f32, f32, u32, f32, u8, u32)| {
        let sprite = first_frame(w, &sheet)?;
        w.fx.spawn(Trail::new(sprite, tween(Vec2::new(x0, y0), Vec2::new(x1, y1), ticks), amount).layer(layer)).after(after);
        Ok(())
    })?;
    r.add("hitstop", |w, ticks: u32| {
        w.time.hitstop(ticks);
        Ok(())
    })?;
    r.add_params("impact", |w, p: ImpactParams| {
        let hit = Impact {
            pos: Vec2::new(p.x, p.y),
            radius: p.radius,
            strength: p.strength,
            color: Color::hex(p.color),
            intensity: p.intensity,
            shake: p.shake,
            hitstop: p.hitstop,
            ticks: p.ticks,
            shatter: None,
        };
        probing(|| w.impact(hit));
        Ok(())
    })?;
    r.add_params("burst", |w, p: BurstParams| {
        let [_, red, green, blue] = p.color.to_be_bytes();
        charge(Work::Particles(p.count.min(2000) as u64));
        w.burst(Vec2::new(p.x, p.y), p.count, p.speed, [red, green, blue], p.kind, p.life);
        Ok(())
    })?;
    r.add_params("draw_prim", |w, p: DrawPrimParams| {
        let kind = match p.kind {
            0 => ScriptPrimKind::Line,
            1 => ScriptPrimKind::Circle,
            2 => ScriptPrimKind::Ring,
            3 => ScriptPrimKind::Rect,
            _ => return Ok(false),
        };
        Ok(w.fx.push_prim(ScriptPrim {
            kind,
            a: Vec2::new(p.ax, p.ay),
            b: Vec2::new(p.bx, p.by),
            width: p.width,
            color: Color::hex(p.color),
            layer: p.layer,
            emissive: p.emissive,
            gloss: p.gloss,
            opacity: p.opacity,
            unlit: p.unlit,
            casts_shadow: p.casts_shadow,
            age: 0,
            duration: p.ticks,
        }))
    })?;
    r.add("rand", |w, ()| Ok(w.rng.f32()))?;
    r.add_free("tween_at", |_, (from, to, ticks, ease, age): (Value, Value, u32, u32, f32)| tween_at(from, to, ticks, ease, age))?;

    r.add("played", |w, ()| Ok(w.time.played() as f64))?;
    r.add("rewind", |w, ticks: u32| {
        w.time.rewind(ticks as u64);
        Ok(())
    })?;
    r.add("rewind_range", |w, ()| Ok(w.time.rewind_range()))?;
    r.add("rewinding", |w, on: bool| {
        w.time.rewinding(on);
        Ok(())
    })?;
    r.add("set_rewind_speed", |w, snapshots: u32| {
        w.time.set_rewind_speed(snapshots);
        Ok(())
    })?;
    // Time bubbles (SPEC 15.4): a circle, or a rectangle between two corners.
    r.add("bubble", |w, (id, x, y, radius, rate): (u32, f32, f32, f32, f32)| Ok(w.time.bubble(id, BubbleShape::circle(Vec2::new(x, y), radius), rate)))?;
    r.add("bubble_rect", |w, (id, x0, y0, x1, y1, rate): (u32, f32, f32, f32, f32, f32)| {
        Ok(w.time.bubble(id, BubbleShape::rect(Vec2::new(x0, y0), Vec2::new(x1, y1)), rate))
    })?;
    r.add("pop_bubble", |w, id: u32| Ok(w.time.pop_bubble(id)))?;
    r.add("rate_at", |w, (x, y): (f32, f32)| Ok(w.time.rate_at(Vec2::new(x, y))))?;
    r.add("time_scale", |w, ()| Ok(w.time.scale()))?;
    r.add("set_time_scale", |w, scale: f32| {
        w.time.set_scale(scale);
        Ok(())
    })
}

/// `host.tween_at`: `Tween::at` of Rust, in f32, for a number or a vector.
fn tween_at(from: Value, to: Value, ticks: u32, ease: u32, age: f32) -> mlua::Result<Value> {
    let ease = Ease::from_index(ease).ok_or_else(|| mlua::Error::runtime(format!("{ease} is not an ease")))?;
    let at = |from: f32, to: f32| Tween { from, to, ticks, ease }.at(age);
    // Luau holds whole numbers as numbers, but mlua may hand one over as an integer.
    let number = |v: &Value| match *v {
        Value::Number(n) => Some(n as f32),
        Value::Integer(i) => Some(i as f64 as f32),
        _ => None,
    };
    if let (Some(from), Some(to)) = (number(&from), number(&to)) {
        return Ok(Value::Number(at(from, to) as f64));
    }
    match (from, to) {
        (Value::Vector(from), Value::Vector(to)) => Ok(Value::Vector(Vector::new(at(from.x(), to.x()), at(from.y(), to.y()), at(from.z(), to.z())))),
        _ => Err(mlua::Error::runtime("a tween moves between two numbers or two vectors")),
    }
}
