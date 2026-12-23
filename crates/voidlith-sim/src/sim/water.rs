//! Deterministic zero-allocation CPU 1D spring-wave water surface.
//!
//! `WaterSurface` is plain `Copy` data with fixed inline storage (`MAX_WATER_COLS`), so it can be
//! snapshotted directly into `Rewind`, hashed with `WaterSurface::hash_into`, and ticked identically
//! across replays without touching the heap or reading back from the GPU (rules R4, R7).

use crate::bubbles::Bubbles;
use crate::sim::StateHash;
use glam::Vec2;

/// Maximum number of spring-wave columns stored inline in a `WaterSurface`.
pub const MAX_WATER_COLS: usize = 128;

/// Deterministic fixed-capacity CPU 1D spring-wave water surface.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WaterSurface {
    /// Current vertical displacement from rest `surface_y` per column (world pixels, `+y` down).
    pub height: [f32; MAX_WATER_COLS],
    /// Previous tick's vertical displacement per column, for sub-tick render interpolation.
    pub prev_height: [f32; MAX_WATER_COLS],
    /// Current vertical velocity per column (world pixels per tick).
    pub vel: [f32; MAX_WATER_COLS],
    /// Per-column accumulated idle wave phase in ticks, advanced under local Time Bubbles.
    idle_phase: [f32; MAX_WATER_COLS],
    min_x: f32,
    max_x: f32,
    surface_y: f32,
    cols: u8,
    /// Hooke's law restoring spring stiffness per tick squared.
    pub tension: f32,
    /// Velocity damping factor per tick (`0.0..=1.0`).
    pub damping: f32,
    /// Neighbor wave-spread coupling factor (`0.0..=0.25` effective per pass).
    pub spread: f32,
    /// Scaling applied to deterministic `wind_at` gust ripples.
    pub wind_ripple: f32,
    /// Ambient calm-water swell excitation scale (`0.0` keeps calm zero-wind water flat).
    pub idle_wave: f32,
}

/// Default Hooke's law restoring spring stiffness per tick squared.
const DEFAULT_TENSION: f32 = 0.025;
/// Default velocity damping factor per tick.
const DEFAULT_DAMPING: f32 = 0.025;
/// Default neighbor wave-spread coupling factor per pass.
const DEFAULT_SPREAD: f32 = 0.20;
/// Default wind-ripple excitation scale.
const DEFAULT_WIND_RIPPLE: f32 = 0.04;
/// Default ambient calm-water swell excitation scale (~0.5–0.8 px multi-harmonic swell).
const DEFAULT_IDLE_WAVE: f32 = 0.02;
/// Common wrap period (in column-ticks) for the multi-harmonic idle wave phase.
const IDLE_PHASE_PERIOD: f32 = 1024.0;

/// Number of neighbor wave-spread relaxation passes per substep.
const SPREAD_PASSES: usize = 2;

/// Deterministic zero-mean multi-harmonic ambient swell acceleration for column coordinate `x`
/// and accumulated per-column `phase` (in ticks). Temporal frequencies are integer multiples of
/// `TAU / IDLE_PHASE_PERIOD` so wrapping at `IDLE_PHASE_PERIOD` introduces zero phase jump.
#[inline]
fn idle_wave_acc(x: f32, phase: f32, scale: f32) -> f32 {
    let p = phase * (std::f32::consts::TAU / IDLE_PHASE_PERIOD);
    let wave = 0.55 * (x * 0.050 + p * 8.0).sin() + 0.30 * (x * 0.088 - p * 13.0 + 1.3).sin() + 0.15 * (x * 0.138 + p * 19.0 + 2.7).sin();
    wave * scale
}

impl WaterSurface {
    /// Creates a flat water surface spanning `[min_x, max_x]` at rest height `surface_y`, with
    /// `cols` active columns clamped to `2..=MAX_WATER_COLS`. Swaps `min_x` and `max_x` if
    /// `min_x > max_x`.
    pub fn new(min_x: f32, max_x: f32, surface_y: f32, cols: usize) -> Self {
        let a = if min_x.is_finite() { min_x } else { 0.0 };
        let b = if max_x.is_finite() { max_x } else { 0.0 };
        let (min_x, max_x) = if a <= b { (a, b) } else { (b, a) };
        let surface_y = if surface_y.is_finite() { surface_y } else { 0.0 };
        let n = cols.clamp(2, MAX_WATER_COLS) as u8;
        Self {
            height: [0.0; MAX_WATER_COLS],
            prev_height: [0.0; MAX_WATER_COLS],
            vel: [0.0; MAX_WATER_COLS],
            idle_phase: [0.0; MAX_WATER_COLS],
            min_x,
            max_x,
            surface_y,
            cols: n,
            tension: DEFAULT_TENSION,
            damping: DEFAULT_DAMPING,
            spread: DEFAULT_SPREAD,
            wind_ripple: DEFAULT_WIND_RIPPLE,
            idle_wave: DEFAULT_IDLE_WAVE,
        }
    }

    /// Sets Hooke's law restoring spring stiffness (clamped to non-negative finite values).
    pub fn tension(mut self, tension: f32) -> Self {
        self.tension = if tension.is_finite() { tension.max(0.0) } else { 0.0 };
        self
    }

    /// Sets velocity damping factor (clamped to `0.0..=1.0`).
    pub fn damping(mut self, damping: f32) -> Self {
        self.damping = if damping.is_finite() { damping.clamp(0.0, 1.0) } else { 0.0 };
        self
    }

    /// Sets neighbor wave-spread coupling factor (clamped to non-negative finite values).
    pub fn spread(mut self, spread: f32) -> Self {
        self.spread = if spread.is_finite() { spread.max(0.0) } else { 0.0 };
        self
    }

    /// Sets wind-ripple excitation scale (clamped to non-negative finite values).
    pub fn wind_ripple(mut self, wind_ripple: f32) -> Self {
        self.wind_ripple = if wind_ripple.is_finite() { wind_ripple.max(0.0) } else { 0.0 };
        self
    }

    /// Sets ambient calm-water swell excitation scale (clamped to non-negative finite values;
    /// `0.0` keeps calm zero-wind water bit-identically flat).
    pub fn idle_wave(mut self, idle_wave: f32) -> Self {
        self.idle_wave = if idle_wave.is_finite() && idle_wave > 0.0 { idle_wave } else { 0.0 };
        self
    }

    /// Active column count (`2..=MAX_WATER_COLS`).
    #[inline]
    pub fn cols(&self) -> usize {
        (self.cols as usize).clamp(2, MAX_WATER_COLS)
    }

    /// Left world X bound of the water surface.
    #[inline]
    pub fn min_x(&self) -> f32 {
        self.min_x
    }

    /// Right world X bound of the water surface.
    #[inline]
    pub fn max_x(&self) -> f32 {
        self.max_x
    }

    /// Rest surface Y coordinate in world pixels.
    #[inline]
    pub fn surface_y(&self) -> f32 {
        self.surface_y
    }

    /// Active column displacements from `surface_y`.
    #[inline]
    pub fn heights(&self) -> &[f32] {
        &self.height[..self.cols()]
    }

    /// Previous tick's active column displacements from `surface_y`.
    #[inline]
    pub fn prev_heights(&self) -> &[f32] {
        &self.prev_height[..self.cols()]
    }

    /// Active column vertical velocities.
    #[inline]
    pub fn velocities(&self) -> &[f32] {
        &self.vel[..self.cols()]
    }

    /// World X coordinate of column `i` (clamped to `0..self.cols()`).
    #[inline]
    pub fn col_x(&self, i: usize) -> f32 {
        let n = self.cols();
        let idx = i.min(n - 1);
        let t = idx as f32 / (n - 1) as f32;
        self.min_x + (self.max_x - self.min_x) * t
    }

    /// Resets all column heights, previous heights, velocities, and idle wave phases to rest (`0.0`).
    pub fn reset(&mut self) {
        self.height = [0.0; MAX_WATER_COLS];
        self.prev_height = [0.0; MAX_WATER_COLS];
        self.vel = [0.0; MAX_WATER_COLS];
        self.idle_phase = [0.0; MAX_WATER_COLS];
    }

    /// Computes `(i0, i1, frac)` for linear interpolation at `world_x`, clamped to `[min_x, max_x]`.
    #[inline]
    fn sample_indices(&self, world_x: f32) -> (usize, usize, f32) {
        let n = self.cols();
        let span = self.max_x - self.min_x;
        if !world_x.is_finite() || span <= 0.0 {
            return (0, 0, 0.0);
        }
        let t = ((world_x - self.min_x) / span).clamp(0.0, 1.0);
        let scaled = t * (n - 1) as f32;
        let i0 = (scaled.floor() as usize).min(n - 1);
        let i1 = (i0 + 1).min(n - 1);
        let frac = scaled - i0 as f32;
        (i0, i1, frac)
    }

    /// Linearly interpolated current world Y of the water surface at `world_x`, clamped to the
    /// endpoint columns outside `[min_x, max_x]`.
    pub fn surface_y_at(&self, world_x: f32) -> f32 {
        let (i0, i1, frac) = self.sample_indices(world_x);
        let h = self.height[i0] + (self.height[i1] - self.height[i0]) * frac;
        self.surface_y + h
    }

    /// Linearly interpolated world Y of the water surface at `world_x`, blended between
    /// `prev_height` (`alpha = 0.0`) and `height` (`alpha = 1.0`), clamped outside `[min_x, max_x]`.
    pub fn surface_y_interpolated(&self, world_x: f32, alpha: f32) -> f32 {
        let a = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 1.0 };
        let (i0, i1, frac) = self.sample_indices(world_x);
        let h0 = self.prev_height[i0] + (self.height[i0] - self.prev_height[i0]) * a;
        let h1 = self.prev_height[i1] + (self.height[i1] - self.prev_height[i1]) * a;
        self.surface_y + h0 + (h1 - h0) * frac
    }

    /// Imparts a smooth vertical velocity impulse centered at `world_x` over `radius`.
    /// Columns within `radius` receive `velocity` weighted by a cubic smoothstep falloff
    /// (`1.0` at `world_x`, tapering smoothly to `0.0` at `radius`). If `world_x` lies inside
    /// `[min_x, max_x]` and `radius` hits no column (e.g. `radius <= 0.0` or narrower than half
    /// the column spacing), the nearest column receives `velocity`.
    pub fn splash(&mut self, world_x: f32, velocity: f32, radius: f32) {
        if !world_x.is_finite() || !velocity.is_finite() || velocity == 0.0 {
            return;
        }
        let n = self.cols();
        let r = if radius.is_finite() { radius.max(0.0) } else { 0.0 };
        let mut applied = false;
        if r > 0.0 {
            for i in 0..n {
                let dist = (self.col_x(i) - world_x).abs();
                if dist < r {
                    let t = 1.0 - dist / r;
                    let w = t * t * (3.0 - 2.0 * t);
                    self.vel[i] += velocity * w;
                    applied = true;
                }
            }
        }
        if !applied && world_x >= self.min_x && world_x <= self.max_x {
            let span = self.max_x - self.min_x;
            let idx = if span > 0.0 {
                let t = ((world_x - self.min_x) / span).clamp(0.0, 1.0);
                (t * (n - 1) as f32).round() as usize
            } else {
                0
            };
            self.vel[idx.min(n - 1)] += velocity;
        }
    }

    /// Advances the water surface by one deterministic fixed tick under spring restoration,
    /// damping, neighbor wave spread, ambient idle swell (`idle_wave`), optional wind ripples
    /// (`wind_at`), and per-column Time Bubbles (`Bubbles::rate_at`).
    pub fn tick(&mut self, bubbles: &Bubbles, wind: f32, gust: f32, gust_len: f32, gust_speed: f32, tick: u64) {
        let n = self.cols();
        // Record previous heights once before sub-stepping so frozen columns keep prev == cur
        // with zero drift and fast-bubble columns interpolate smoothly across the whole tick.
        self.prev_height[..n].copy_from_slice(&self.height[..n]);

        let mut rates = [1.0f32; MAX_WATER_COLS];
        let mut max_rate = 0.0f32;
        for (i, rate) in rates.iter_mut().take(n).enumerate() {
            let r = bubbles.rate_at(Vec2::new(self.col_x(i), self.surface_y));
            *rate = r;
            if r > max_rate {
                max_rate = r;
            }
        }
        if max_rate <= 0.0 {
            return;
        }

        let tension = if self.tension.is_finite() { self.tension.clamp(0.0, 1.0) } else { 0.0 };
        let damping = if self.damping.is_finite() { self.damping.clamp(0.0, 1.0) } else { 0.0 };
        let spread = if self.spread.is_finite() { self.spread.max(0.0) } else { 0.0 };
        let wind_ripple = if self.wind_ripple.is_finite() { self.wind_ripple.max(0.0) } else { 0.0 };
        let idle_wave = if self.idle_wave.is_finite() && self.idle_wave > 0.0 { self.idle_wave } else { 0.0 };
        let use_wind = wind_ripple > 0.0 && wind.is_finite() && wind != 0.0;
        let gtick = crate::wind::gust_tick(tick);
        let wind_vec = Vec2::new(wind, 0.0);
        let eff_gust = if gust.is_finite() { gust.abs().max(0.25) } else { 0.25 };
        let eff_gust_len = if gust_len.is_finite() { gust_len.max(1.0) } else { crate::wind::GUST_LENGTH };
        let eff_gust_speed = if gust_speed.is_finite() { gust_speed } else { 0.0 };

        // Sub-step fast Time Bubbles (`rate > 1`) in slices of at most 1.0 tick so waves stay
        // unconditionally stable up to `rate = 4.0` and match multi-tick normal evolution.
        let steps = if max_rate > 1.0 { max_rate.ceil().min(4.0) as u32 } else { 1 };
        let mut remaining = rates;
        let mut sub = [0.0f32; MAX_WATER_COLS];
        let mut deltas = [0.0f32; MAX_WATER_COLS];

        for _ in 0..steps {
            for i in 0..n {
                let s = remaining[i].min(1.0);
                remaining[i] -= s;
                sub[i] = s;
                if s <= 0.0 {
                    continue;
                }
                let wind_acc = if use_wind {
                    let w = crate::wind::wind_at(self.col_x(i), gtick, wind_vec, eff_gust, eff_gust_len, eff_gust_speed).x - wind;
                    w * wind_ripple
                } else {
                    0.0
                };
                let idle_acc = if idle_wave > 0.0 {
                    let mut phase = self.idle_phase[i] + s;
                    if phase >= IDLE_PHASE_PERIOD {
                        phase -= IDLE_PHASE_PERIOD;
                    }
                    self.idle_phase[i] = phase;
                    idle_wave_acc(self.col_x(i), phase, idle_wave)
                } else {
                    0.0
                };
                let acc = -tension * self.height[i] + wind_acc + idle_acc;
                self.vel[i] = (self.vel[i] + acc * s) * (1.0 - damping * s);
                self.height[i] += self.vel[i] * s;
            }

            if spread > 0.0 {
                for _ in 0..SPREAD_PASSES {
                    for i in 0..n {
                        let s = sub[i];
                        if s <= 0.0 {
                            continue;
                        }
                        let k = (spread * s).min(0.25);
                        let mut d = 0.0f32;
                        if i > 0 {
                            d += k * (self.height[i - 1] - self.height[i]);
                        }
                        if i + 1 < n {
                            d += k * (self.height[i + 1] - self.height[i]);
                        }
                        deltas[i] = d;
                    }
                    for i in 0..n {
                        if sub[i] > 0.0 {
                            self.vel[i] += deltas[i];
                            self.height[i] += deltas[i];
                        }
                    }
                }
            }
        }
    }

    /// Writes the water surface's full simulation state into `hash` without heap allocation.
    pub fn hash_into(&self, hash: &mut StateHash) {
        let n = self.cols();
        hash.write_pod(&self.cols);
        for i in 0..n {
            hash.write_pod(&[self.height[i].to_bits(), self.prev_height[i].to_bits(), self.vel[i].to_bits(), self.idle_phase[i].to_bits()]);
        }
        hash.write_pod(&[
            self.min_x.to_bits(),
            self.max_x.to_bits(),
            self.surface_y.to_bits(),
            self.tension.to_bits(),
            self.damping.to_bits(),
            self.spread.to_bits(),
            self.wind_ripple.to_bits(),
            self.idle_wave.to_bits(),
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructor_clamps_columns_normalizes_bounds_and_sets_defaults() {
        let tiny = WaterSurface::new(50.0, 10.0, 120.0, 0);
        assert_eq!(tiny.cols(), 2);
        assert_eq!(tiny.min_x(), 10.0);
        assert_eq!(tiny.max_x(), 50.0);
        assert_eq!(tiny.surface_y(), 120.0);
        assert_eq!(tiny.heights(), &[0.0, 0.0]);
        assert_eq!(tiny.prev_heights(), &[0.0, 0.0]);
        assert_eq!(tiny.velocities(), &[0.0, 0.0]);
        assert_eq!(tiny.col_x(0), 10.0);
        assert_eq!(tiny.col_x(1), 50.0);
        assert!(tiny.tension > 0.0);
        assert!(tiny.damping > 0.0);
        assert!(tiny.spread > 0.0);
        assert!(tiny.wind_ripple > 0.0);

        let huge = WaterSurface::new(0.0, 127.0, 80.0, 999);
        assert_eq!(huge.cols(), MAX_WATER_COLS);
        assert_eq!(huge.col_x(0), 0.0);
        assert_eq!(huge.col_x(MAX_WATER_COLS - 1), 127.0);

        let custom = WaterSurface::new(0.0, 40.0, 60.0, 5).tension(0.04).damping(0.03).spread(0.22).wind_ripple(0.0).idle_wave(0.03);
        assert_eq!(custom.tension, 0.04);
        assert_eq!(custom.damping, 0.03);
        assert_eq!(custom.spread, 0.22);
        assert_eq!(custom.wind_ripple, 0.0);
        assert_eq!(custom.idle_wave, 0.03);
        assert!(tiny.idle_wave > 0.0, "default idle_wave must be subtle non-zero");

        // Clamping non-finite and negative idle_wave to 0.0.
        assert_eq!(WaterSurface::new(0.0, 40.0, 60.0, 5).idle_wave(-1.0).idle_wave, 0.0);
        assert_eq!(WaterSurface::new(0.0, 40.0, 60.0, 5).idle_wave(f32::NAN).idle_wave, 0.0);
        assert_eq!(WaterSurface::new(0.0, 40.0, 60.0, 5).idle_wave(f32::INFINITY).idle_wave, 0.0);
        assert_eq!(WaterSurface::new(0.0, 40.0, 60.0, 5).idle_wave(f32::NEG_INFINITY).idle_wave, 0.0);
    }

    #[test]
    fn default_idle_wave_develops_gentle_bounded_swell_and_zero_stays_flat() {
        let mut living = WaterSurface::new(10.0, 70.0, 32.0, 31);
        let mut flat = WaterSurface::new(10.0, 70.0, 32.0, 31).idle_wave(0.0);

        let mut min_h = 0.0f32;
        let mut max_h = 0.0f32;
        for tick in 0..300 {
            living.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            flat.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            for &h in living.heights() {
                assert!(h.is_finite(), "idle wave height must stay finite");
                min_h = min_h.min(h);
                max_h = max_h.max(h);
            }
            for (&h, &v) in flat.heights().iter().zip(flat.velocities()) {
                assert_eq!(h.to_bits(), 0.0f32.to_bits(), "idle_wave(0.0) must stay bit-identically flat");
                assert_eq!(v.to_bits(), 0.0f32.to_bits(), "idle_wave(0.0) velocity must stay bit-identically 0.0");
            }
        }
        assert!(max_h >= 0.5 && max_h <= 1.2, "default idle swell peak should be gentle ~0.5-0.8 px, got max={max_h}");
        assert!(min_h <= -0.5 && min_h >= -1.2, "default idle swell trough should be gentle ~-0.5 to -0.8 px, got min={min_h}");
    }

    #[test]
    fn idle_wave_obeys_time_bubbles_freeze_unfreeze_slow_and_fast_equivalence() {
        use crate::bubbles::BubbleShape;

        // 1. Frozen 0.0 Time Bubble holds bit-identically and resumes with zero phase jump on unfreeze.
        let mut unfrozen = WaterSurface::new(0.0, 64.0, 100.0, 17);
        let mut paused = unfrozen;
        for tick in 0..20 {
            unfrozen.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            paused.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        }
        let mut freeze_all = Bubbles::default();
        assert!(freeze_all.set(1, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(80.0, 120.0)), 0.0));
        let snap = paused;
        for tick in 20..70 {
            paused.tick(&freeze_all, 0.0, 0.0, 160.0, 0.01, tick);
            assert_eq!(paused.heights(), snap.heights(), "frozen idle_wave heights drifted at tick {tick}");
            assert_eq!(paused.velocities(), snap.velocities(), "frozen idle_wave velocities drifted at tick {tick}");
        }
        // Unfreeze paused at tick 70 and advance both by 30 ticks; global tick differs, yet state must match bit-for-bit.
        for step in 0..30 {
            unfrozen.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, 20 + step);
            paused.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, 70 + step);
        }
        assert_eq!(paused, unfrozen, "unfreezing idle_wave must resume with zero phase jump");

        // 2. Equivalence: 20 ticks at rate = 1.0 matches 10 ticks at rate = 2.0 bit-identically under zero wind.
        let mut base = WaterSurface::new(10.0, 70.0, 32.0, 31);
        let mut double = base;
        let mut fast2 = Bubbles::default();
        assert!(fast2.set(2, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(80.0, 64.0)), 2.0));
        for tick in 0..20 {
            base.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        }
        for tick in 0..10 {
            double.tick(&fast2, 0.0, 0.0, 160.0, 0.01, tick);
        }
        assert_eq!(base.heights(), double.heights(), "20 ticks at 1x must match 10 ticks at 2x bit-identically");
        assert_eq!(base.velocities(), double.velocities(), "20 ticks at 1x vel must match 10 ticks at 2x bit-identically");

        // 3. Partial freeze, slow (0.25), and fast (4.0) bubbles stay locally scaled and bounded under zero wind.
        let mut half_frozen = WaterSurface::new(0.0, 128.0, 100.0, 33);
        let mut freeze_right = Bubbles::default();
        assert!(freeze_right.set(3, BubbleShape::rect(Vec2::new(64.0, 80.0), Vec2::new(140.0, 120.0)), 0.0));
        for tick in 0..80 {
            half_frozen.tick(&freeze_right, 0.0, 0.0, 160.0, 0.01, tick);
        }
        for i in 16..33 {
            assert_eq!(half_frozen.heights()[i].to_bits(), 0.0f32.to_bits(), "frozen col {i} must stay 0.0");
            assert_eq!(half_frozen.velocities()[i].to_bits(), 0.0f32.to_bits(), "frozen col {i} vel must stay 0.0");
        }
        assert!(half_frozen.heights()[..16].iter().any(|h| h.abs() > 0.1), "unfrozen half must swell under idle_wave");

        let mut normal_early = WaterSurface::new(0.0, 64.0, 100.0, 17);
        let mut slow_early = normal_early;
        let mut slow = Bubbles::default();
        assert!(slow.set(4, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(80.0, 120.0)), 0.25));
        for tick in 0..12 {
            normal_early.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            slow_early.tick(&slow, 0.0, 0.0, 160.0, 0.01, tick);
        }
        let normal_peak = normal_early.heights().iter().map(|h| h.abs()).fold(0.0f32, f32::max);
        let slow_peak = slow_early.heights().iter().map(|h| h.abs()).fold(0.0f32, f32::max);
        assert!(slow_peak > 0.0 && slow_peak < normal_peak * 0.5, "slow bubble must ramp idle swell slower: slow={slow_peak} normal={normal_peak}");

        let mut fast4_surf = WaterSurface::new(0.0, 128.0, 100.0, 64);
        let mut fast4 = Bubbles::default();
        assert!(fast4.set(5, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(140.0, 120.0)), 4.0));
        for tick in 0..200 {
            fast4_surf.tick(&fast4, 0.0, 0.0, 160.0, 0.01, tick);
            for &h in fast4_surf.heights() {
                assert!(h.is_finite() && h.abs() < 2.0, "4x idle_wave must stay gently bounded, got {h} at tick {tick}");
            }
        }
    }

    #[test]
    fn idle_wave_and_phase_participate_in_state_hash_and_reset() {
        let hash_of = |w: &WaterSurface| {
            let mut h = StateHash::new();
            w.hash_into(&mut h);
            h.finish()
        };

        let fresh = WaterSurface::new(0.0, 64.0, 100.0, 17);
        let flat = fresh.idle_wave(0.0);
        assert_ne!(hash_of(&fresh), hash_of(&flat), "idle_wave config must affect StateHash");

        let mut ticked = fresh;
        for tick in 0..25 {
            ticked.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        }
        assert_ne!(hash_of(&ticked), hash_of(&fresh));

        // Even if heights/velocities are cleared manually, advanced idle_phase still changes StateHash.
        let mut phase_only = ticked;
        phase_only.height = [0.0; MAX_WATER_COLS];
        phase_only.prev_height = [0.0; MAX_WATER_COLS];
        phase_only.vel = [0.0; MAX_WATER_COLS];
        assert_ne!(hash_of(&phase_only), hash_of(&fresh), "idle_phase must participate in StateHash");

        // reset() clears idle_phase as well as heights and velocities.
        ticked.reset();
        assert_eq!(ticked, fresh, "reset() must restore surface to fresh state including idle_phase");
        assert_eq!(hash_of(&ticked), hash_of(&fresh));
    }

    #[test]
    fn surface_y_at_and_interpolated_blend_linearly_and_clamp_endpoints() {
        let mut w = WaterSurface::new(10.0, 50.0, 100.0, 5);
        // Columns at x = 10, 20, 30, 40, 50
        w.prev_height[0] = -2.0;
        w.prev_height[1] = 2.0;
        w.prev_height[2] = 6.0;
        w.prev_height[3] = 0.0;
        w.prev_height[4] = -4.0;

        w.height[0] = 2.0;
        w.height[1] = 6.0;
        w.height[2] = 2.0;
        w.height[3] = -4.0;
        w.height[4] = 4.0;

        // Exact column queries and midpoint interpolation.
        assert!((w.surface_y_at(10.0) - 102.0).abs() < 1e-5);
        assert!((w.surface_y_at(15.0) - 104.0).abs() < 1e-5);
        assert!((w.surface_y_at(25.0) - 104.0).abs() < 1e-5);
        assert!((w.surface_y_at(35.0) - 99.0).abs() < 1e-5);
        assert!((w.surface_y_at(50.0) - 104.0).abs() < 1e-5);

        // Clamped outside [min_x, max_x].
        assert!((w.surface_y_at(-100.0) - 102.0).abs() < 1e-5);
        assert!((w.surface_y_at(500.0) - 104.0).abs() < 1e-5);

        // Temporal interpolation at alpha = 0.0, 0.5, 1.0.
        assert!((w.surface_y_interpolated(15.0, 0.0) - 100.0).abs() < 1e-5);
        assert!((w.surface_y_interpolated(15.0, 0.5) - 102.0).abs() < 1e-5);
        assert!((w.surface_y_interpolated(15.0, 1.0) - 104.0).abs() < 1e-5);
        assert!((w.surface_y_interpolated(-50.0, 0.5) - 100.0).abs() < 1e-5);
        assert!((w.surface_y_interpolated(999.0, 0.5) - 100.0).abs() < 1e-5);
    }

    #[test]
    fn splash_imparts_smooth_profile_within_radius_and_ignores_distant_impacts() {
        let mut w = WaterSurface::new(0.0, 64.0, 100.0, 33); // 2 px spacing
        // Splash at center (x = 32, col 16) with radius 6 px (affects cols 14, 15, 16, 17, 18).
        w.splash(32.0, 4.0, 6.0);
        assert!((w.velocities()[16] - 4.0).abs() < 1e-5, "center column gets full velocity");
        assert!(w.velocities()[15] > 0.0 && w.velocities()[15] < 4.0, "adjacent column gets tapered velocity");
        assert!((w.velocities()[15] - w.velocities()[17]).abs() < 1e-5, "splash must be symmetric");
        assert!(w.velocities()[14] > 0.0 && w.velocities()[14] < w.velocities()[15], "outer column tapers further");
        assert_eq!(w.velocities()[13], 0.0, "column at distance == radius gets 0");
        assert_eq!(w.velocities()[19], 0.0, "column at distance == radius gets 0");

        // Far outside [min_x, max_x] does nothing.
        let before = w;
        w.splash(200.0, 10.0, 8.0);
        assert_eq!(w, before);

        // Zero-radius splash inside bounds hits nearest column.
        let mut point = WaterSurface::new(0.0, 20.0, 50.0, 11); // 2 px spacing
        point.splash(10.2, -3.0, 0.0);
        assert_eq!(point.velocities()[5], -3.0);
        assert_eq!(point.velocities()[4], 0.0);
        assert_eq!(point.velocities()[6], 0.0);
    }

    #[test]
    fn hooke_oscillation_overshoots_and_damps_back_to_rest() {
        // Pure single-column spring behavior (spread = 0, idle_wave = 0) to observe clean oscillation + damping.
        let mut w = WaterSurface::new(0.0, 40.0, 100.0, 9).spread(0.0).idle_wave(0.0);
        w.splash(20.0, 5.0, 0.0);

        let mut max_pos = 0.0f32;
        let mut min_neg = 0.0f32;
        for tick in 0..80 {
            w.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            let h = w.heights()[4];
            max_pos = max_pos.max(h);
            min_neg = min_neg.min(h);
        }
        assert!(max_pos > 10.0, "downward splash must push surface positive, got {max_pos}");
        assert!(min_neg < -5.0, "Hooke's law must overshoot into negative displacement, got {min_neg}");

        // Continue ticking until damped back near rest.
        for tick in 80..600 {
            w.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        }
        assert!(
            w.heights()[4].abs() < 0.05 && w.velocities()[4].abs() < 0.05,
            "oscillation must damp back to rest, got h={} v={}",
            w.heights()[4],
            w.velocities()[4]
        );
    }

    #[test]
    fn splash_propagates_symmetrically_across_neighboring_columns() {
        let mut w = WaterSurface::new(0.0, 128.0, 100.0, 33).idle_wave(0.0);
        w.splash(64.0, 6.0, 4.0);
        // Distant columns start at rest.
        assert_eq!(w.heights()[8], 0.0);
        assert_eq!(w.heights()[24], 0.0);

        let mut peak_left = 0.0f32;
        let mut peak_right = 0.0f32;
        for tick in 0..40 {
            w.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            peak_left = peak_left.max(w.heights()[8].abs());
            peak_right = peak_right.max(w.heights()[24].abs());
            // Symmetry holds bit-for-bit at every tick.
            assert!(
                (w.heights()[8] - w.heights()[24]).abs() < 1e-6,
                "tick {tick}: asymmetric wave left={} right={}",
                w.heights()[8],
                w.heights()[24]
            );
        }
        assert!(peak_left > 0.25, "wave must propagate to distant left column, peak={peak_left}");
        assert!(peak_right > 0.25, "wave must propagate to distant right column, peak={peak_right}");
    }

    #[test]
    fn time_bubble_freeze_preserves_columns_bit_identically_while_outside_moves() {
        use crate::bubbles::BubbleShape;

        let mut w = WaterSurface::new(0.0, 128.0, 100.0, 33); // 4 px spacing
        // Splash on both sides so frozen half already has nonzero height and velocity.
        w.splash(24.0, 5.0, 8.0);
        w.splash(104.0, 5.0, 8.0);
        for tick in 0..5 {
            w.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        }

        // Freeze right half: x in [64, 140], covering columns 16..=32.
        let mut bubbles = Bubbles::default();
        assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(64.0, 80.0), Vec2::new(140.0, 120.0)), 0.0));

        let frozen_h: [u32; MAX_WATER_COLS] = std::array::from_fn(|i| w.height[i].to_bits());
        let frozen_v: [u32; MAX_WATER_COLS] = std::array::from_fn(|i| w.vel[i].to_bits());
        let unfrozen_h_before = w.height[6];

        for tick in 5..35 {
            w.tick(&bubbles, 0.0, 0.0, 160.0, 0.01, tick);
        }

        for i in 16..33 {
            assert_eq!(w.height[i].to_bits(), frozen_h[i], "frozen col {i} height must stay bit-identical");
            assert_eq!(w.vel[i].to_bits(), frozen_v[i], "frozen col {i} vel must stay bit-identical");
            assert_eq!(w.prev_height[i].to_bits(), frozen_h[i], "frozen col {i} prev_height must equal height");
        }
        assert!(
            (w.height[6] - unfrozen_h_before).abs() > 1.0,
            "unfrozen side must keep oscillating, before={unfrozen_h_before} after={}",
            w.height[6]
        );
    }

    #[test]
    fn time_bubble_slow_reduces_wave_propagation_locally() {
        use crate::bubbles::BubbleShape;

        let mut normal = WaterSurface::new(0.0, 128.0, 100.0, 33).idle_wave(0.0);
        normal.splash(64.0, 6.0, 4.0);
        let mut slowed = normal;

        // Slow bubble (rate = 0.25) covering the right side x in [68, 140]; left side is rate = 1.0.
        let mut bubbles = Bubbles::default();
        assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(68.0, 80.0), Vec2::new(140.0, 120.0)), 0.25));

        for tick in 0..16 {
            normal.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
            slowed.tick(&bubbles, 0.0, 0.0, 160.0, 0.01, tick);
        }

        // Compare wave arrival at col 24 (x = 96, inside slow bubble) vs col 8 (x = 32, outside).
        let left_amp = slowed.heights()[8].abs();
        let right_amp = slowed.heights()[24].abs();
        let normal_right_amp = normal.heights()[24].abs();
        assert!(left_amp > 0.2, "unfrozen left side must propagate normally, got {left_amp}");
        assert!(right_amp < normal_right_amp * 0.5, "slowed right side ({right_amp}) must lag well behind normal ({normal_right_amp})");
        // And a column inside the slow bubble closer to the splash (col 18) still moves slowly.
        assert!(slowed.heights()[18].abs() > 0.05, "slowed column must still move, got {}", slowed.heights()[18]);
    }

    #[test]
    fn time_bubble_fast_rate_4_is_stable_and_accelerates_evolution() {
        use crate::bubbles::BubbleShape;

        // 1. Stability at rate = 4.0 under repeated heavy splashes.
        let mut fast = WaterSurface::new(0.0, 128.0, 100.0, 64).idle_wave(0.0);
        let mut bubbles = Bubbles::default();
        assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(140.0, 120.0)), 4.0));

        fast.splash(32.0, 12.0, 6.0);
        fast.splash(96.0, -12.0, 6.0);
        for tick in 0..200 {
            fast.tick(&bubbles, 0.0, 0.0, 160.0, 0.01, tick);
            for (i, (&h, &v)) in fast.heights().iter().zip(fast.velocities()).enumerate() {
                assert!(h.is_finite() && h.abs() < 100.0, "unstable height at tick {tick} col {i}: {h}");
                assert!(v.is_finite() && v.abs() < 100.0, "unstable vel at tick {tick} col {i}: {v}");
            }
        }
        // Must have damped smoothly near rest after 200 ticks at 4x (= 800 normal ticks).
        let max_residual = fast.heights().iter().map(|h| h.abs()).fold(0.0f32, f32::max);
        assert!(max_residual < 0.05, "4x fast bubble must damp cleanly to rest, residual={max_residual}");

        // 2. Equivalence: 10 ticks at uniform rate = 2.0 matches 20 ticks at rate = 1.0.
        let mut base = WaterSurface::new(0.0, 64.0, 100.0, 17);
        base.splash(32.0, 5.0, 6.0);
        let mut double = base;
        let mut fast2 = Bubbles::default();
        assert!(fast2.set(2, BubbleShape::rect(Vec2::new(-10.0, 80.0), Vec2::new(80.0, 120.0)), 2.0));

        for tick in 0..20 {
            base.tick(&Bubbles::EMPTY, 0.0, 0.0, 160.0, 0.01, tick);
        }
        for tick in 0..10 {
            double.tick(&fast2, 0.0, 0.0, 160.0, 0.01, tick);
        }
        for i in 0..base.cols() {
            assert!(
                (base.heights()[i] - double.heights()[i]).abs() < 1e-5,
                "col {i}: 20 ticks at 1x ({}) should match 10 ticks at 2x ({})",
                base.heights()[i],
                double.heights()[i]
            );
        }
    }

    #[test]
    fn wind_excites_bounded_ripples_and_respects_wind_ripple_and_freeze() {
        use crate::bubbles::BubbleShape;

        let mut calm = WaterSurface::new(0.0, 128.0, 100.0, 33).idle_wave(0.0);
        let mut disabled = WaterSurface::new(0.0, 128.0, 100.0, 33).wind_ripple(0.0).idle_wave(0.0);
        let mut breezy = WaterSurface::new(0.0, 128.0, 100.0, 33);
        let mut half_frozen = WaterSurface::new(0.0, 128.0, 100.0, 33);

        let mut freeze = Bubbles::default();
        assert!(freeze.set(1, BubbleShape::rect(Vec2::new(64.0, 80.0), Vec2::new(140.0, 120.0)), 0.0));

        let mut max_abs = 0.0f32;
        let mut saw_pos = false;
        let mut saw_neg = false;
        for tick in 0..120 {
            calm.tick(&Bubbles::EMPTY, 0.0, 0.6, 48.0, 0.04, tick);
            disabled.tick(&Bubbles::EMPTY, 2.0, 0.6, 48.0, 0.04, tick);
            breezy.tick(&Bubbles::EMPTY, 2.0, 0.6, 48.0, 0.04, tick);
            half_frozen.tick(&freeze, 2.0, 0.6, 48.0, 0.04, tick);

            for &h in breezy.heights() {
                max_abs = max_abs.max(h.abs());
                saw_pos |= h > 0.05;
                saw_neg |= h < -0.05;
            }
        }

        assert!(calm.heights().iter().all(|&h| h == 0.0), "zero wind must keep calm water flat");
        assert!(disabled.heights().iter().all(|&h| h == 0.0), "wind_ripple=0 must keep water flat");
        assert!(max_abs > 0.1 && max_abs < 20.0, "breezy water must form bounded ripples, max_abs={max_abs}");
        assert!(saw_pos && saw_neg, "wind ripples must oscillate above and below rest surface");
        // Mean displacement stays near rest (zero-mean gust perturbation, not constant sink).
        let mean: f32 = breezy.heights().iter().sum::<f32>() / breezy.cols() as f32;
        assert!(mean.abs() < 2.0, "wind ripples should stay centered near rest, got mean={mean}");

        // Frozen columns stay bit-identically 0.0 even under wind, while unfrozen columns ripple.
        for i in 16..33 {
            assert_eq!(half_frozen.heights()[i].to_bits(), 0.0f32.to_bits());
            assert_eq!(half_frozen.velocities()[i].to_bits(), 0.0f32.to_bits());
        }
        assert!(half_frozen.heights()[..16].iter().any(|h| h.abs() > 0.05), "unfrozen half must ripple under wind");
    }

    #[test]
    fn hash_into_captures_state_and_rewind_replay_is_bit_identical() {
        use crate::bubbles::BubbleShape;

        let hash_of = |w: &WaterSurface| {
            let mut h = StateHash::new();
            w.hash_into(&mut h);
            h.finish()
        };

        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(40.0, 100.0), 16.0), 0.25);

        let mut w = WaterSurface::new(0.0, 128.0, 100.0, 48);
        let h_rest = hash_of(&w);
        assert_ne!(h_rest, StateHash::new().finish(), "hash_into must feed state into StateHash");

        w.splash(64.0, 5.0, 10.0);
        assert_ne!(hash_of(&w), h_rest, "splash must change StateHash");

        for tick in 0..25 {
            w.tick(&bubbles, 1.4, 0.5, 64.0, 0.05, tick);
        }
        let snap = w;
        let h_25 = hash_of(&snap);

        for tick in 25..75 {
            w.tick(&bubbles, 1.4, 0.5, 64.0, 0.05, tick);
        }
        let first_end = w;
        let h_75_first = hash_of(&first_end);
        assert_ne!(h_25, h_75_first);

        // Rewind to tick 25 and replay ticks 25..75.
        w = snap;
        assert_eq!(hash_of(&w), h_25);
        for tick in 25..75 {
            w.tick(&bubbles, 1.4, 0.5, 64.0, 0.05, tick);
        }
        assert_eq!(w, first_end);
        assert_eq!(hash_of(&w), h_75_first);

        // Changing config parameters changes hash too.
        let mut tweaked = w;
        tweaked.tension += 0.005;
        assert_ne!(hash_of(&tweaked), h_75_first);
    }

    #[test]
    fn water_surface_tick_splash_query_and_hash_allocate_nothing() {
        use crate::bubbles::BubbleShape;
        use crate::test_alloc::alloc_count;

        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(64.0, 100.0), 20.0), 0.25);
        bubbles.set(2, BubbleShape::rect(Vec2::new(100.0, 80.0), Vec2::new(140.0, 120.0)), 4.0);

        let mut w = WaterSurface::new(0.0, 128.0, 100.0, MAX_WATER_COLS);
        w.splash(32.0, 4.0, 8.0);
        for tick in 0..10 {
            w.tick(&bubbles, 1.2, 0.4, 64.0, 0.04, tick);
        }
        let mut h = StateHash::new();
        w.hash_into(&mut h);
        let _ = h.finish();

        let before = alloc_count();
        let mut fresh = WaterSurface::new(0.0, 128.0, 100.0, MAX_WATER_COLS);
        fresh.splash(48.0, 3.0, 6.0);
        for tick in 10..110 {
            if tick % 25 == 0 {
                w.splash(64.0, 2.5, 8.0);
            }
            w.tick(&bubbles, 1.2, 0.4, 64.0, 0.04, tick);
            let y0 = w.surface_y_at(55.5);
            let y1 = w.surface_y_interpolated(55.5, 0.5);
            assert!(y0.is_finite() && y1.is_finite());
            let mut hash = StateHash::new();
            w.hash_into(&mut hash);
            assert_ne!(hash.finish(), 0);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "WaterSurface operations allocated {} times", after - before);
    }
}
