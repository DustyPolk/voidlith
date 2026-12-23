//! Lightweight deterministic wind-gust and PCG hash helpers shared across simulation,
//! ropes, water surfaces, and rendering without requiring the full `WeatherSim` subsystem.

use glam::Vec2;

/// The width of a gust band in pixels, and how fast the bands travel, in band widths a
/// tick: the defaults of `Settings::gust_length` and `gust_speed`.
pub const GUST_LENGTH: f32 = 160.0;
pub const GUST_SPEED: f32 = 0.01;

/// A number from 0 to 1 for `n`, question `what`: a PCG hash. The one the weather's
/// simulation and its look (`crate::world::weather_look`) both take their numbers from.
#[inline]
#[doc(hidden)]
pub fn unit(n: u32, what: u32) -> f32 {
    let state = (n.wrapping_mul(0x9e37_79b9) ^ what.wrapping_mul(0x85eb_ca6b)).wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    ((word >> 22) ^ word) as f32 / 4_294_967_296.0
}

fn wind_hash(i: i32) -> f32 {
    let mut x = (i as u32).wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277_803_737);
    x ^= x >> 22;
    (x >> 8) as f32 / 16_777_216.0
}

fn wind_noise(u: f32) -> f32 {
    let i = u.floor();
    let f = u - i;
    let s = f * f * (3.0 - 2.0 * f);
    let (a, b) = (wind_hash(i as i32), wind_hash(i as i32 + 1));
    a + (b - a) * s
}

/// A tick as the gusts count it, for `wind_at`: the tick itself for the first 2^24 ticks
/// (78 hours at 60 a second), and then counted again from 0. An `f32` holds every tick
/// only up to 2^24; past it the gusts would stand still on every other tick, and then on
/// more. Counting again moves the gust bands once, by a jump, every 78 hours.
pub fn gust_tick(tick: u64) -> f32 {
    (tick % (1 << 24)) as f32
}

/// The wind at world x in tick `tick` (from `gust_tick`): `wind` varied by `gust` in bands
/// `gust_length` pixels wide that travel with the wind at `gust_speed` band widths a tick.
/// The same function as `wind_at` in the particle shader, on the same integer hash; the
/// blend between hash values is floating point, so the two agree closely, not bit for bit
/// (SPEC 15.5).
pub fn wind_at(x: f32, tick: f32, wind: Vec2, gust: f32, gust_length: f32, gust_speed: f32) -> Vec2 {
    if wind == Vec2::ZERO {
        return Vec2::ZERO;
    }
    let sign = if wind.x > 0.0 {
        1.0
    } else if wind.x < 0.0 {
        -1.0
    } else {
        0.0
    };
    let u = x / gust_length.max(1.0) - tick * gust_speed * sign;
    wind * (1.0 + gust * (2.0 * wind_noise(u) - 1.0))
}
