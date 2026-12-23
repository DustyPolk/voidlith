//! Engine functions about the world: placed lights, noises, solid ground, the light at a
//! point, the weather's questions about a point, fire, paths, contact and carving.

use super::host::{Params, Registrar, params};
use super::{Work, charge, probing};
use crate::color::Color;
use crate::gfx::frame::Light;
use crate::lights::LightId;
use crate::world_ctx::WorldCtx;
use glam::Vec2;

params! {
    /// A placed light (`world.lights`, SPEC 9.4): a point light, or a spot along (dx, dy)
    /// when `angle` is above 0.
    struct LightParams {
        x: f32,
        y: f32,
        radius: f32,
        color: u32,
        intensity: f32,
        height: f32,
        dx: f32,
        dy: f32,
        angle: f32,
    }
}

impl LightParams {
    fn light(&self) -> Light {
        let pos = Vec2::new(self.x, self.y);
        let light = if self.angle > 0.0 {
            Light::spot(pos, self.radius, Vec2::new(self.dx, self.dy).normalize_or(Vec2::X), self.angle.min(std::f32::consts::PI))
        } else {
            Light::point(pos, self.radius)
        };
        light.color(Color::hex(self.color)).intensity(self.intensity).height(self.height)
    }
}

/// `host.light_set`: a placed light's handle, then the light as `light_place` takes it.
struct SetLightParams {
    id: f64,
    light: LightParams,
}

impl Params for SetLightParams {
    type Lua = (f64, f32, f32, f32, u32, f32, f32, f32, f32, f32);
    fn from_lua((id, x, y, radius, color, intensity, height, dx, dy, angle): Self::Lua) -> Self {
        SetLightParams { id, light: LightParams { x, y, radius, color, intensity, height, dx, dy, angle } }
    }
}

fn terrain_pixels(w: &WorldCtx, min: Vec2, max: Vec2) -> u64 {
    let Some(terrain) = w.world.terrain.as_ref() else { return 0 };
    let (width, height) = terrain.size();
    let size = (max - terrain.origin).min(Vec2::new(width as f32, height as f32)) - (min - terrain.origin).max(Vec2::ZERO);
    size.x.max(0.0) as u64 * size.y.max(0.0) as u64
}

pub(super) fn register(r: &Registrar) -> mlua::Result<()> {
    // Placed lights; handles pass as numbers.
    r.add_params("light_place", |w, p: LightParams| Ok(w.lights.place(p.light()).map(LightId::to_number)))?;
    r.add_params("light_set", |w, p: SetLightParams| Ok(w.lights.set(LightId::from_number(p.id), p.light.light())))?;
    r.add("light_move", |w, (n, x, y): (f64, f32, f32)| Ok(w.lights.move_to(LightId::from_number(n), Vec2::new(x, y))))?;
    r.add("light_remove", |w, n: f64| Ok(w.lights.remove(LightId::from_number(n))))?;

    // Noises (`world.noise`, SPEC 15.4).
    r.add("noise", |w, (x, y, loudness): (f32, f32, f32)| Ok(w.noise(Vec2::new(x, y), loudness)))?;
    r.add("solid", |w, (x, y): (f32, f32)| Ok(w.world.solid_point(Vec2::new(x, y))))?;
    // The light at a point, read from the game's state (SPEC 9.4): its linear r, g, b.
    r.add("light_at", |w, (x, y): (f32, f32)| {
        charge(Work::Lights(w.lights.len() as u64));
        charge(Work::Actors(w.actors.high_water() as u64));
        let c = probing(|| w.light_at(Vec2::new(x, y)));
        Ok((c.r, c.g, c.b))
    })?;
    // The weather's two questions about a point (`weather.exposed`, `weather.wind_at`).
    r.add("exposed", |w, (x, y): (f32, f32)| Ok(probing(|| w.world.exposed(Vec2::new(x, y)))))?;
    r.add("wind_at", |w, x: f32| {
        let wind = w.weather.wind_at(x, w.time.world_ticks());
        Ok((wind.x, wind.y))
    })?;
    // Sets light to what burns in a disc of the destructible terrain (`ignite_circle`).
    // Returns how many pixels caught.
    r.add("ignite", |w, (x, y, radius): (f32, f32, f32)| {
        let center = Vec2::new(x, y);
        charge(Work::DiscPixels(terrain_pixels(w, center - radius, center + radius)));
        Ok(w.world.terrain.as_mut().map_or(0, |t| t.ignite_circle(center, radius)))
    })?;
    // Paths over the walk map (`world.path`, `world.toward`, SPEC 15.6). A path comes back
    // as its waypoints' x and y in one list, whether it is complete, and its cost; nil with
    // the walk map off or no way.
    r.add("path", |w, (kind, x0, y0, x1, y1): (usize, f32, f32, f32, f32)| {
        let Some(paths) = w.world.paths() else { return Ok((None, false, 0.0)) };
        let before = paths.cells();
        let path = paths.find(kind, Vec2::new(x0, y0), Vec2::new(x1, y1));
        charge(Work::PathCells(paths.cells() - before));
        Ok(match path {
            Some(p) => (Some(p.points().iter().flat_map(|q| [q.x, q.y]).collect::<Vec<f32>>()), p.complete(), p.cost()),
            None => (None, false, 0.0),
        })
    })?;
    // Where an actor of the kind at (x, y) heads next toward the target, by its flow field.
    r.add("toward", |w, (kind, tx, ty, x, y): (usize, f32, f32, f32, f32)| {
        let Some(paths) = w.world.paths() else { return Ok((None, None)) };
        let before = paths.cells();
        let next = paths.toward(kind, Vec2::new(tx, ty)).and_then(|f| f.next(Vec2::new(x, y)));
        charge(Work::PathCells(paths.cells() - before));
        Ok((next.map(|p| p.x), next.map(|p| p.y)))
    })?;
    // What a box touches in the terrain (`Terrain::contact`): the share in a liquid, the
    // liquid's number or nil, whether anything burns, the highest heat and charge, the
    // highest charge a discharge just gave, the gas's number or nil, and the depth.
    r.add("contact", |w, (x0, y0, x1, y1): (f32, f32, f32, f32)| {
        let (min, max) = (Vec2::new(x0, y0), Vec2::new(x1, y1));
        charge(Work::BoxPixels(terrain_pixels(w, min, max)));
        let c = w.world.terrain.as_ref().map(|t| t.contact(min, max)).unwrap_or_default();
        Ok((c.liquid, c.liquid_material.map(|m| m.id()), c.burning, c.heat, c.charge, c.struck, c.gas.map(|m| m.id()), c.depth))
    })?;
    // Digs a hole in the destructible terrain (`WorldCtx::carve`).
    r.add("carve", |w, (x, y, radius, debris): (f32, f32, f32, Option<u8>)| {
        let center = Vec2::new(x, y);
        charge(Work::DiscPixels(terrain_pixels(w, center - radius, center + radius)));
        Ok(w.carve(center, radius, debris))
    })?;
    // Emits a Wave Impulse into the Terrain Liquid Wave Field (`World::wave`).
    r.add("wave", |w, (x, y, strength, radius): (f32, f32, f32, f32)| {
        w.world.wave(Vec2::new(x, y), strength, radius);
        Ok(())
    })
}
