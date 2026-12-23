//! Deterministic zero-allocation CPU Wave Field for Terrain Liquids (ADR-0007).
//!
//! `WaveField` is plain `Copy` data with fixed inline storage (`MAX_WAVES`), parallel to
//! `sim::PushField` (ADR-0002). It lives directly on `World::waves`, snapshots into
//! `SimSnapshot` for rewind, hashes into `StateHash`, advances under `Bubbles`, persists
//! through `WaveFieldSave`, and packs into `WaveFieldUniform` for `shaders/terrain.wgsl`
//! without heap allocations on hot paths.

use crate::bubbles::Bubbles;
use crate::sim::StateHash;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// Maximum number of active reactive Wave Impulses stored inline in a `WaveField`.
pub const MAX_WAVES: usize = 64;

/// Default radial propagation speed in virtual pixels per simulated tick for `WaveField::wave`.
pub const DEFAULT_WAVE_SPEED: f32 = 1.25;

/// Default crest-to-crest wavelength in virtual pixels for `WaveField::wave`.
pub const DEFAULT_WAVE_WAVELENGTH: f32 = 12.0;

/// Default impulse lifetime in simulated ticks for `WaveField::wave`.
pub const DEFAULT_WAVE_DECAY_TICKS: f32 = 45.0;

/// One decaying travelling disturbance in a `WaveField` over a Terrain Liquid surface.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WaveImpulse {
    /// World-space origin of the disturbance.
    pub pos: Vec2,
    /// Initial vertical displacement strength in virtual pixels (must be finite and `> 0`).
    pub amplitude: f32,
    /// Propagation speed in virtual pixels per simulated tick (must be finite and `> 0`).
    pub speed: f32,
    /// Crest-to-crest wavelength in virtual pixels (must be finite and `> 0`).
    pub wavelength: f32,
    /// Maximum horizontal reach in virtual pixels (must be finite and `> 0`).
    pub radius: f32,
    /// Simulated ticks elapsed since emission, integrated under `Bubbles` (`>= 0`).
    pub age: f32,
    /// Total lifetime in simulated ticks before expiry (must be finite and `> 0`).
    pub decay_ticks: f32,
    /// Source `Material` ID, or `0` for a generic material-agnostic impulse.
    pub material: u8,
}

impl WaveImpulse {
    const EMPTY: WaveImpulse = WaveImpulse {
        pos: Vec2::ZERO,
        amplitude: 0.0,
        speed: DEFAULT_WAVE_SPEED,
        wavelength: DEFAULT_WAVE_WAVELENGTH,
        radius: 0.0,
        age: 0.0,
        decay_ticks: DEFAULT_WAVE_DECAY_TICKS,
        material: 0,
    };

    /// Creates a `WaveImpulse` at `pos` with initial displacement `amplitude` and reach
    /// `radius`, using default propagation speed, wavelength, and decay duration.
    pub const fn new(pos: Vec2, amplitude: f32, radius: f32) -> WaveImpulse {
        WaveImpulse {
            pos,
            amplitude,
            speed: DEFAULT_WAVE_SPEED,
            wavelength: DEFAULT_WAVE_WAVELENGTH,
            radius,
            age: 0.0,
            decay_ticks: DEFAULT_WAVE_DECAY_TICKS,
            material: 0,
        }
    }

    #[inline]
    fn progress(&self) -> f32 {
        (self.age / self.decay_ticks).clamp(0.0, 1.0)
    }

    #[inline]
    fn remaining_amplitude(&self) -> f32 {
        self.amplitude * (1.0 - self.progress())
    }

    #[inline]
    fn is_valid(&self) -> bool {
        self.pos.is_finite()
            && self.amplitude.is_finite()
            && self.amplitude > 0.0
            && self.speed.is_finite()
            && self.speed > 0.0
            && self.wavelength.is_finite()
            && self.wavelength > 0.0
            && self.radius.is_finite()
            && self.radius > 0.0
            && self.decay_ticks.is_finite()
            && self.decay_ticks > 0.0
            && self.age.is_finite()
            && self.age >= 0.0
            && self.age < self.decay_ticks
    }
}

/// Packed 32-byte uniform representation of one `WaveImpulse` for `shaders/terrain.wgsl`.
///
/// Preserves raw `age` and `decay_ticks` (rather than baking a single scalar envelope on CPU)
/// so the terrain shader can apply per-material `impulse_speed` and `impulse_damping`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
#[doc(hidden)]
pub struct WaveRaw {
    /// `(pos.x, pos.y, age, radius)`.
    pub pos_age_rad: [f32; 4],
    /// `(amplitude, speed, wavelength, decay_ticks)`.
    pub amp_spd_wl_dec: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<WaveRaw>() == 32);

impl WaveRaw {
    #[inline]
    fn from_impulse(e: &WaveImpulse) -> WaveRaw {
        WaveRaw {
            pos_age_rad: [e.pos.x, e.pos.y, e.age, e.radius],
            amp_spd_wl_dec: [e.amplitude, e.speed, e.wavelength, e.decay_ticks],
        }
    }
}

/// Uniform buffer layout of active `WaveField` impulses for `shaders/terrain.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
#[doc(hidden)]
pub struct WaveFieldUniform {
    /// `[active_wave_count, 0, 0, 0]`.
    pub count: [u32; 4],
    pub items: [WaveRaw; MAX_WAVES],
}

const _: () = assert!(std::mem::size_of::<WaveFieldUniform>() == 16 + MAX_WAVES * 32);
const _: () = assert!(std::mem::size_of::<WaveFieldUniform>() == 2064);

/// World Save DTO for one active [`WaveImpulse`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaveImpulseSave {
    pub pos: [f32; 2],
    pub amplitude: f32,
    pub speed: f32,
    pub wavelength: f32,
    pub radius: f32,
    pub age: f32,
    pub decay_ticks: f32,
    #[serde(default)]
    pub material: u8,
}

/// World Save DTO for [`WaveField`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WaveFieldSave {
    #[serde(default)]
    pub impulses: Vec<WaveImpulseSave>,
}

#[cfg(feature = "save")]
impl WaveFieldSave {
    /// Whether this saved Wave Field contains no active impulses.
    pub fn is_empty(&self) -> bool {
        self.impulses.is_empty()
    }

    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<WaveFieldSave>() + self.impulses.len() * std::mem::size_of::<WaveImpulseSave>()
    }
}

/// Deterministic fixed-capacity CPU Wave Field of decaying [`WaveImpulse`] entries layered
/// over Terrain Liquids.
///
/// Plain `Copy` data with zero heap allocations during `push`, `wave`, `tick`, `clear`,
/// `hash_into`, and `pack_uniform`.
#[derive(Copy, Clone, Debug)]
pub struct WaveField {
    entries: [WaveImpulse; MAX_WAVES],
    len: u8,
    /// Diagnostic count of impulses evicted due to capacity overflow since start: not
    /// simulation state, so it is excluded from `PartialEq`, `StateHash`, rewind, and save.
    dropped: u32,
}

impl Default for WaveField {
    fn default() -> Self {
        WaveField::new()
    }
}

impl PartialEq for WaveField {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.entries[..self.len()] == other.entries[..other.len()]
    }
}

impl WaveField {
    /// Creates an empty `WaveField`.
    pub const fn new() -> WaveField {
        WaveField { entries: [WaveImpulse::EMPTY; MAX_WAVES], len: 0, dropped: 0 }
    }

    /// Number of currently active impulses (`0..=MAX_WAVES`).
    #[inline]
    pub fn len(&self) -> usize {
        (self.len as usize).min(MAX_WAVES)
    }

    /// Whether no impulses are active.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many impulses were evicted because the field was already full at `MAX_WAVES`,
    /// counted since start.
    #[inline]
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Removes all active impulses without allocating.
    pub fn clear(&mut self) {
        let n = self.len();
        for slot in &mut self.entries[..n] {
            *slot = WaveImpulse::EMPTY;
        }
        self.len = 0;
    }

    /// Active impulses in deterministic insertion order.
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, WaveImpulse> {
        self.entries[..self.len()].iter()
    }

    /// Active impulses as a contiguous slice in deterministic insertion order.
    #[inline]
    pub fn as_slice(&self) -> &[WaveImpulse] {
        &self.entries[..self.len()]
    }

    /// Adds a custom [`WaveImpulse`] to the field.
    ///
    /// Non-finite inputs, non-positive `amplitude`/`speed`/`wavelength`/`radius`/`decay_ticks`,
    /// negative `age`, or already-expired impulses (`age >= decay_ticks`) are silently ignored.
    /// When full at `MAX_WAVES`, deterministically evicts the entry with the smallest remaining
    /// amplitude (tie-breaking by highest `age / decay_ticks`, then lowest index) and increments
    /// [`WaveField::dropped`].
    pub fn push(&mut self, impulse: WaveImpulse) {
        if !impulse.is_valid() {
            return;
        }
        let len = self.len();
        if len < MAX_WAVES {
            self.entries[len] = impulse;
            self.len = (len + 1) as u8;
            return;
        }
        let mut evict = 0usize;
        let mut worst_rem = self.entries[0].remaining_amplitude();
        let mut worst_prog = self.entries[0].progress();
        for i in 1..MAX_WAVES {
            let rem = self.entries[i].remaining_amplitude();
            let prog = self.entries[i].progress();
            if rem < worst_rem || (rem == worst_rem && prog > worst_prog) {
                worst_rem = rem;
                worst_prog = prog;
                evict = i;
            }
        }
        self.dropped = self.dropped.saturating_add(1);
        self.entries.copy_within(evict + 1..MAX_WAVES, evict);
        self.entries[MAX_WAVES - 1] = impulse;
    }

    /// Emits a [`WaveImpulse`] at `pos` with initial strength `strength` (in virtual pixels)
    /// and horizontal reach `radius`, using default speed, wavelength, and decay duration.
    pub fn wave(&mut self, pos: Vec2, strength: f32, radius: f32) {
        self.push(WaveImpulse::new(pos, strength, radius));
    }

    /// Advances every active impulse's `age` by `bubbles.rate_at(entry.pos)` (freezing
    /// bit-identically at rate `0.0`) and removes expired entries (`age >= decay_ticks`) by
    /// compacting in place while preserving deterministic order. Zero heap allocations.
    pub fn tick(&mut self, bubbles: &Bubbles) {
        let old_len = self.len();
        let mut write = 0usize;
        for read in 0..old_len {
            let mut e = self.entries[read];
            let rate = bubbles.rate_at(e.pos);
            if rate > 0.0 {
                e.age += rate;
            }
            if e.age < e.decay_ticks {
                self.entries[write] = e;
                write += 1;
            }
        }
        for slot in &mut self.entries[write..old_len] {
            *slot = WaveImpulse::EMPTY;
        }
        self.len = write as u8;
    }

    /// Writes the full simulation state of this Wave Field into `hash` with zero heap allocations.
    pub fn hash_into(&self, hash: &mut StateHash) {
        let n = self.len();
        hash.write_pod(&(n as u8));
        for e in &self.entries[..n] {
            hash.write_pod(&[
                e.pos.x.to_bits(),
                e.pos.y.to_bits(),
                e.amplitude.to_bits(),
                e.speed.to_bits(),
                e.wavelength.to_bits(),
                e.radius.to_bits(),
                e.age.to_bits(),
                e.decay_ticks.to_bits(),
            ]);
            hash.write_pod(&e.material);
        }
    }

    /// Restores active impulses from a snapshot while preserving this field's diagnostic
    /// `dropped` counter.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore(&mut self, from: &WaveField) {
        self.entries = from.entries;
        self.len = from.len;
    }

    /// Packs all active impulses into a zero-padded uniform buffer block for `shaders/terrain.wgsl`.
    #[doc(hidden)]
    pub fn pack_uniform(&self) -> WaveFieldUniform {
        let mut out = WaveFieldUniform::zeroed();
        let n = self.len();
        out.count[0] = n as u32;
        for i in 0..n {
            out.items[i] = WaveRaw::from_impulse(&self.entries[i]);
        }
        out
    }

    /// Captures all active impulses into a serializable [`WaveFieldSave`].
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> WaveFieldSave {
        let impulses = self
            .iter()
            .map(|e| WaveImpulseSave {
                pos: e.pos.to_array(),
                amplitude: e.amplitude,
                speed: e.speed,
                wavelength: e.wavelength,
                radius: e.radius,
                age: e.age,
                decay_ticks: e.decay_ticks,
                material: e.material,
            })
            .collect();
        WaveFieldSave { impulses }
    }

    /// Validates a [`WaveFieldSave`] without mutating any live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &WaveFieldSave) -> Result<(), String> {
        if save.impulses.len() > MAX_WAVES {
            return Err(format!("wave field save has {} impulses (max {MAX_WAVES})", save.impulses.len()));
        }
        for (i, w) in save.impulses.iter().enumerate() {
            if !w.pos[0].is_finite() || !w.pos[1].is_finite() {
                return Err(format!("wave impulse {i} has non-finite position {:?}", w.pos));
            }
            if !w.amplitude.is_finite() || w.amplitude <= 0.0 {
                return Err(format!("wave impulse {i} has invalid amplitude {}", w.amplitude));
            }
            if !w.speed.is_finite() || w.speed <= 0.0 {
                return Err(format!("wave impulse {i} has invalid speed {}", w.speed));
            }
            if !w.wavelength.is_finite() || w.wavelength <= 0.0 {
                return Err(format!("wave impulse {i} has invalid wavelength {}", w.wavelength));
            }
            if !w.radius.is_finite() || w.radius <= 0.0 {
                return Err(format!("wave impulse {i} has invalid radius {}", w.radius));
            }
            if !w.decay_ticks.is_finite() || w.decay_ticks <= 0.0 {
                return Err(format!("wave impulse {i} has invalid decay_ticks {}", w.decay_ticks));
            }
            if !w.age.is_finite() || w.age < 0.0 {
                return Err(format!("wave impulse {i} has invalid age {}", w.age));
            }
            if w.age >= w.decay_ticks {
                return Err(format!("wave impulse {i} is already expired (age {} >= decay_ticks {})", w.age, w.decay_ticks));
            }
        }
        Ok(())
    }

    /// Restores active impulses from a validated [`WaveFieldSave`].
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &WaveFieldSave) {
        self.clear();
        let count = save.impulses.len().min(MAX_WAVES);
        for (dst, src) in self.entries[..count].iter_mut().zip(&save.impulses[..count]) {
            *dst = WaveImpulse {
                pos: Vec2::from_array(src.pos),
                amplitude: src.amplitude,
                speed: src.speed,
                wavelength: src.wavelength,
                radius: src.radius,
                age: src.age,
                decay_ticks: src.decay_ticks,
                material: src.material,
            };
        }
        self.len = count as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bubbles::BubbleShape;
    use crate::test_alloc::alloc_count;

    #[cfg(feature = "rewind")]
    fn hash_of(field: &WaveField) -> u64 {
        let mut h = StateHash::new();
        field.hash_into(&mut h);
        h.finish()
    }

    #[test]
    fn push_sanitizes_invalid_inputs_and_records_valid_impulses() {
        let mut field = WaveField::new();
        assert!(field.is_empty());
        assert_eq!(field.len(), 0);
        assert_eq!(field.dropped(), 0);

        let base = WaveImpulse::new(Vec2::new(10.0, 20.0), 2.0, 24.0);
        let invalid = [
            WaveImpulse { pos: Vec2::new(f32::NAN, 0.0), ..base },
            WaveImpulse { pos: Vec2::new(0.0, f32::INFINITY), ..base },
            WaveImpulse { amplitude: 0.0, ..base },
            WaveImpulse { amplitude: -1.0, ..base },
            WaveImpulse { amplitude: f32::NAN, ..base },
            WaveImpulse { speed: 0.0, ..base },
            WaveImpulse { speed: -0.5, ..base },
            WaveImpulse { wavelength: 0.0, ..base },
            WaveImpulse { wavelength: -4.0, ..base },
            WaveImpulse { radius: 0.0, ..base },
            WaveImpulse { radius: -8.0, ..base },
            WaveImpulse { decay_ticks: 0.0, ..base },
            WaveImpulse { decay_ticks: -10.0, ..base },
            WaveImpulse { age: -0.1, ..base },
            WaveImpulse { age: f32::NAN, ..base },
            WaveImpulse { age: base.decay_ticks, ..base },
            WaveImpulse { age: base.decay_ticks + 5.0, ..base },
        ];
        for bad in invalid {
            field.push(bad);
        }
        assert!(field.is_empty());
        assert_eq!(field.dropped(), 0);

        field.wave(Vec2::new(16.0, 32.0), 1.5, 28.0);
        assert_eq!(field.len(), 1);
        assert!(!field.is_empty());
        let first = field.iter().next().copied().unwrap();
        assert_eq!(first.pos, Vec2::new(16.0, 32.0));
        assert_eq!(first.amplitude, 1.5);
        assert_eq!(first.radius, 28.0);
        assert_eq!(first.age, 0.0);
        assert_eq!(first.speed, DEFAULT_WAVE_SPEED);
        assert_eq!(first.wavelength, DEFAULT_WAVE_WAVELENGTH);
        assert_eq!(first.decay_ticks, DEFAULT_WAVE_DECAY_TICKS);
        assert_eq!(first.material, 0);

        field.clear();
        assert!(field.is_empty());
        assert_eq!(field.len(), 0);
    }

    #[test]
    fn overflow_evicts_weakest_remaining_amplitude_then_oldest_and_counts_drops() {
        let mut field = WaveField::new();
        for i in 0..MAX_WAVES {
            field.push(WaveImpulse {
                pos: Vec2::new(i as f32, 10.0),
                amplitude: if i == 7 { 0.25 } else { 2.0 },
                decay_ticks: 40.0,
                ..WaveImpulse::new(Vec2::ZERO, 2.0, 20.0)
            });
        }
        assert_eq!(field.len(), MAX_WAVES);
        assert_eq!(field.dropped(), 0);

        // Weakest remaining amplitude (slot 7 with amplitude 0.25) is evicted first.
        field.push(WaveImpulse::new(Vec2::new(999.0, 10.0), 3.0, 30.0));
        assert_eq!(field.len(), MAX_WAVES);
        assert_eq!(field.dropped(), 1);
        assert!(field.iter().all(|w| w.pos.x != 7.0), "weakest entry must be evicted");
        assert_eq!(field.as_slice()[MAX_WAVES - 1].pos.x, 999.0);

        // Next overflow: remaining slots 0..63 all have amplitude >= 2.0 and age 0.0;
        // tie-break evicts lowest index (pos.x == 0.0).
        field.push(WaveImpulse::new(Vec2::new(1000.0, 10.0), 2.0, 20.0));
        assert_eq!(field.dropped(), 2);
        assert!(field.iter().all(|w| w.pos.x != 0.0), "oldest tied entry must be evicted");
        assert_eq!(field.as_slice()[MAX_WAVES - 1].pos.x, 1000.0);

        // An older entry with higher initial amplitude can still be evicted when its
        // remaining amplitude is smaller than fresher entries.
        let mut field2 = WaveField::new();
        for i in 0..MAX_WAVES {
            field2.push(WaveImpulse {
                pos: Vec2::new(i as f32, 0.0),
                amplitude: 2.0,
                age: if i == 12 { 35.0 } else { 0.0 },
                decay_ticks: 40.0,
                ..WaveImpulse::new(Vec2::ZERO, 2.0, 20.0)
            });
        }
        field2.push(WaveImpulse::new(Vec2::new(500.0, 0.0), 2.0, 20.0));
        assert_eq!(field2.dropped(), 1);
        assert!(field2.iter().all(|w| w.pos.x != 12.0), "nearly-expired entry must be evicted first");
    }

    #[test]
    fn tick_respects_time_bubbles_freeze_slow_fast_and_expiry() {
        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(10.0, 0.0), 5.0), 0.0);
        bubbles.set(2, BubbleShape::circle(Vec2::new(30.0, 0.0), 5.0), 0.25);
        bubbles.set(3, BubbleShape::circle(Vec2::new(50.0, 0.0), 5.0), 4.0);

        let mut field = WaveField::new();
        field.push(WaveImpulse { decay_ticks: 8.0, ..WaveImpulse::new(Vec2::new(10.0, 0.0), 1.5, 16.0) }); // frozen
        field.push(WaveImpulse { decay_ticks: 8.0, ..WaveImpulse::new(Vec2::new(30.0, 0.0), 1.5, 16.0) }); // 0.25x
        field.push(WaveImpulse { decay_ticks: 8.0, ..WaveImpulse::new(Vec2::new(50.0, 0.0), 1.5, 16.0) }); // 4.0x
        field.push(WaveImpulse { decay_ticks: 8.0, ..WaveImpulse::new(Vec2::new(80.0, 0.0), 1.5, 16.0) }); // 1.0x

        // After 1 tick: 0.0 stays at 0.0 (bit-identical), 0.25 -> 0.25, 4.0 -> 4.0, 1.0 -> 1.0.
        field.tick(&bubbles);
        assert_eq!(field.len(), 4);
        assert_eq!(field.as_slice()[0].age.to_bits(), 0.0f32.to_bits());
        assert_eq!(field.as_slice()[1].age, 0.25);
        assert_eq!(field.as_slice()[2].age, 4.0);
        assert_eq!(field.as_slice()[3].age, 1.0);

        // After 2nd tick: 4.0x reaches 8.0 >= decay_ticks and expires cleanly in place.
        field.tick(&bubbles);
        assert_eq!(field.len(), 3);
        assert_eq!(field.as_slice()[0].pos.x, 10.0);
        assert_eq!(field.as_slice()[0].age.to_bits(), 0.0f32.to_bits());
        assert_eq!(field.as_slice()[1].pos.x, 30.0);
        assert_eq!(field.as_slice()[1].age, 0.5);
        assert_eq!(field.as_slice()[2].pos.x, 80.0);
        assert_eq!(field.as_slice()[2].age, 2.0);

        // Equivalence: 4 ticks at 0.25x == 1 tick at 1.0x; 1 tick at 4.0x == 4 ticks at 1.0x.
        let mut slow = WaveField::new();
        let mut normal_from_slow = WaveField::new();
        let mut fast = WaveField::new();
        let mut normal_from_fast = WaveField::new();
        let imp_slow = WaveImpulse::new(Vec2::new(30.0, 0.0), 2.0, 24.0);
        let imp_fast = WaveImpulse::new(Vec2::new(50.0, 0.0), 2.0, 24.0);
        slow.push(imp_slow);
        normal_from_slow.push(imp_slow);
        fast.push(imp_fast);
        normal_from_fast.push(imp_fast);

        let flat = Bubbles::default();
        for _ in 0..4 {
            slow.tick(&bubbles);
        }
        normal_from_slow.tick(&flat);
        assert_eq!(slow.as_slice()[0].age.to_bits(), normal_from_slow.as_slice()[0].age.to_bits());

        fast.tick(&bubbles);
        for _ in 0..4 {
            normal_from_fast.tick(&flat);
        }
        assert_eq!(fast.as_slice()[0].age.to_bits(), normal_from_fast.as_slice()[0].age.to_bits());
    }

    #[cfg(feature = "rewind")]
    #[test]
    fn state_hash_and_rewind_replay_are_deterministic_and_ignore_dropped_counter() {
        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(20.0, 20.0), 12.0), 0.5);

        let mut field = WaveField::new();
        field.wave(Vec2::new(20.0, 20.0), 2.0, 24.0);
        field.push(WaveImpulse { material: 2, ..WaveImpulse::new(Vec2::new(60.0, 20.0), 1.25, 18.0) });

        let snap = field;
        let snap_hash = hash_of(&field);

        // Run 10 ticks forward.
        for _ in 0..10 {
            field.tick(&bubbles);
        }
        let end_hash = hash_of(&field);
        assert_ne!(end_hash, snap_hash);

        // Overflow to bump `dropped`, then restore from snapshot and replay.
        for i in 0..(MAX_WAVES + 5) {
            field.wave(Vec2::new(i as f32, 0.0), 1.0, 10.0);
        }
        assert!(field.dropped() >= 5);

        field.restore(&snap);
        assert!(field.dropped() >= 5, "diagnostic dropped counter is preserved across rewind");
        assert_eq!(field, snap, "PartialEq compares active wave state");
        assert_eq!(hash_of(&field), snap_hash, "StateHash matches snapshot bit-identically");

        for _ in 0..10 {
            field.tick(&bubbles);
        }
        assert_eq!(hash_of(&field), end_hash, "replayed forward state hash matches bit-identically");
    }

    #[test]
    fn pack_uniform_preserves_raw_age_and_decay_ticks_with_zeroed_tail() {
        let mut field = WaveField::new();
        field.push(WaveImpulse {
            pos: Vec2::new(12.5, 34.25),
            amplitude: 2.5,
            speed: 1.5,
            wavelength: 10.0,
            radius: 32.0,
            age: 7.25,
            decay_ticks: 50.0,
            material: 2,
        });

        let u = field.pack_uniform();
        assert_eq!(u.count, [1, 0, 0, 0]);
        assert_eq!(u.items[0].pos_age_rad, [12.5, 34.25, 7.25, 32.0]);
        assert_eq!(u.items[0].amp_spd_wl_dec, [2.5, 1.5, 10.0, 50.0]);
        assert_eq!(u.items[1], WaveRaw::zeroed());
        assert_eq!(u.items[MAX_WAVES - 1], WaveRaw::zeroed());
    }

    #[cfg(feature = "save")]
    #[test]
    fn save_round_trips_and_check_save_rejects_invalid_payloads_without_mutation() {
        let mut src = WaveField::new();
        src.push(WaveImpulse {
            pos: Vec2::new(14.0, 28.0),
            amplitude: 2.25,
            speed: 1.4,
            wavelength: 11.0,
            radius: 30.0,
            age: 4.5,
            decay_ticks: 42.0,
            material: 12,
        });
        src.wave(Vec2::new(50.0, 28.0), 1.0, 16.0);

        let save = src.to_save();
        assert!(!save.is_empty());
        assert!(save.approx_bytes() > std::mem::size_of::<WaveFieldSave>());

        // Round-trip through JSON.
        let json = serde_json::to_string(&save).unwrap();
        let decoded: WaveFieldSave = serde_json::from_str(&json).unwrap();
        WaveField::check_save(&decoded).unwrap();

        let mut dst = WaveField::new();
        dst.wave(Vec2::new(1.0, 2.0), 0.5, 8.0);
        dst.load_save(&decoded);
        assert_eq!(dst, src);
        assert_eq!(hash_of(&dst), hash_of(&src));

        // Empty JSON object deserializes cleanly via `#[serde(default)]`.
        let empty: WaveFieldSave = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
        WaveField::check_save(&empty).unwrap();

        // Invalid payloads are rejected by `check_save` without mutating `dst`.
        let before = dst;
        let base_item = save.impulses[0].clone();

        let too_many = WaveFieldSave { impulses: vec![base_item.clone(); MAX_WAVES + 1] };
        assert!(WaveField::check_save(&too_many).is_err());

        let bad_cases = [
            WaveImpulseSave { pos: [f32::NAN, 0.0], ..base_item.clone() },
            WaveImpulseSave { pos: [0.0, f32::INFINITY], ..base_item.clone() },
            WaveImpulseSave { amplitude: 0.0, ..base_item.clone() },
            WaveImpulseSave { amplitude: -2.0, ..base_item.clone() },
            WaveImpulseSave { speed: 0.0, ..base_item.clone() },
            WaveImpulseSave { speed: f32::NAN, ..base_item.clone() },
            WaveImpulseSave { wavelength: 0.0, ..base_item.clone() },
            WaveImpulseSave { wavelength: -1.0, ..base_item.clone() },
            WaveImpulseSave { radius: 0.0, ..base_item.clone() },
            WaveImpulseSave { radius: -5.0, ..base_item.clone() },
            WaveImpulseSave { decay_ticks: 0.0, ..base_item.clone() },
            WaveImpulseSave { decay_ticks: -10.0, ..base_item.clone() },
            WaveImpulseSave { age: -0.01, ..base_item.clone() },
            WaveImpulseSave { age: f32::INFINITY, ..base_item.clone() },
            WaveImpulseSave { age: base_item.decay_ticks, ..base_item.clone() },
            WaveImpulseSave { age: base_item.decay_ticks + 5.0, ..base_item.clone() },
        ];
        for bad in bad_cases {
            let bad_save = WaveFieldSave { impulses: vec![bad] };
            assert!(WaveField::check_save(&bad_save).is_err());
        }
        assert_eq!(dst, before);
    }

    #[cfg(feature = "save")]
    #[test]
    fn check_save_rejects_expired_impulses_without_mutating_live_state() {
        let mut live = WaveField::new();
        live.push(WaveImpulse {
            pos: Vec2::new(24.0, 32.0),
            amplitude: 2.0,
            speed: 1.25,
            wavelength: 12.0,
            radius: 28.0,
            age: 3.0,
            decay_ticks: 40.0,
            material: 2,
        });
        let before = live;
        let before_hash = hash_of(&live);

        let base = live.to_save().impulses[0].clone();
        for expired_age in [base.decay_ticks, base.decay_ticks + 0.001, base.decay_ticks + 25.0] {
            let save = WaveFieldSave { impulses: vec![WaveImpulseSave { age: expired_age, ..base.clone() }] };
            let err = WaveField::check_save(&save).expect_err("already-expired impulse must be rejected");
            assert!(err.contains("expired"), "unexpected error message: {err}");
            if WaveField::check_save(&save).is_ok() {
                live.load_save(&save);
            }
            assert_eq!(live, before, "live WaveField must not be mutated on rejected save");
            assert_eq!(hash_of(&live), before_hash);
        }
    }

    #[test]
    fn wave_field_hot_path_operations_allocate_nothing() {
        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(64.0, 50.0), 16.0), 0.25);

        let mut field = WaveField::new();
        for i in 0..MAX_WAVES {
            field.wave(Vec2::new(i as f32 * 2.0, 50.0), 1.5, 24.0);
        }

        // Warm-up.
        field.tick(&bubbles);
        let mut h = StateHash::new();
        field.hash_into(&mut h);
        let _ = h.finish();
        let _ = field.pack_uniform();

        let before = alloc_count();
        for i in 0..128 {
            field.wave(Vec2::new(i as f32, 50.0), 1.0 + (i % 4) as f32 * 0.5, 20.0);
            field.tick(&bubbles);
            let mut hash = StateHash::new();
            field.hash_into(&mut hash);
            assert_ne!(hash.finish(), 0);
            let uniform = field.pack_uniform();
            assert!(uniform.count[0] <= MAX_WAVES as u32);
        }
        field.clear();
        let after = alloc_count();
        assert_eq!(after - before, 0, "WaveField hot-path operations allocated {} times", after - before);
    }

    #[cfg(all(feature = "sim-actors", feature = "sim-weather"))]
    #[test]
    fn all_automatic_wave_triggers_allocate_nothing_in_steady_state() {
        use crate::actors::{Actor, Actors};
        use crate::weather::{Readings, WeatherSim};
        use crate::world::World;
        use crate::world::materials::Material;
        use glam::{IVec2, UVec2};

        let mut world = World::new();
        {
            let t = world.create_terrain(96, 64, Vec2::ZERO, 4);
            t.generate_materials(|x, y| {
                if y >= 58 || ((10..12).contains(&x) || (84..86).contains(&x)) && y >= 32 {
                    Some(([90, 90, 100, 255], Material::Rock))
                } else if (12..84).contains(&x) && (36..58).contains(&y) {
                    Some(([40, 110, 200, 1], Material::Water))
                } else {
                    None
                }
            });
        }
        world.enable_sky_line();

        let mut actors = Actors::new(8);
        let wader = actors
            .spawn(Actor {
                pos: Vec2::new(24.0, 42.0),
                prev: Vec2::new(24.0, 42.0),
                vel: Vec2::new(1.0, 0.0),
                half_width: 4.0,
                height: 12.0,
                gravity: 0.0,
                collides: true,
                ..Actor::at(Vec2::new(24.0, 42.0))
            })
            .unwrap();
        let bobber = actors
            .spawn(Actor {
                pos: Vec2::new(60.0, 35.0),
                prev: Vec2::new(60.0, 35.0),
                vel: Vec2::new(0.0, 3.0),
                half_width: 4.0,
                height: 12.0,
                gravity: 0.0,
                collides: true,
                ..Actor::at(Vec2::new(60.0, 35.0))
            })
            .unwrap();

        let sweeper = world.solids.add_box(IVec2::new(36, 33), UVec2::new(10, 6)).unwrap();
        world.solids.set_velocity(sweeper, Vec2::new(1.0, 0.0));

        let mut weather = WeatherSim::new(140);
        weather.set_focus(Vec2::new(48.0, 32.0));
        weather.set(Readings { cover: 1.0, rain: 1.0, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.5, cold: 0.0 });
        weather.rainfall.max_rain_cells = 0;

        let mut rng = crate::time::Rng::new(140);
        let bubbles = Bubbles::default();

        let step_all = |world: &mut World, actors: &mut Actors, weather: &mut WeatherSim, rng: &mut crate::time::Rng, tick: u64| {
            world.waves.tick(&bubbles);
            weather.before_update(world, tick, 60, 96.0);
            actors.clear_splashes();

            // Reverse wader & sweeper gently inside the basin so they never leave or jam.
            let wx = actors.get(wader).unwrap().pos.x;
            let wdir = if wx > 72.0 { -1.2 } else if wx < 20.0 { 1.2 } else if actors.get(wader).unwrap().vel.x >= 0.0 { 1.2 } else { -1.2 };
            actors.get_mut(wader).unwrap().vel = Vec2::new(wdir, 0.0);

            // Bobber crosses in and out of water every 4 ticks to exercise entry & exit splashes.
            let by = if (tick / 4) % 2 == 0 { 3.0 } else { -3.0 };
            actors.get_mut(bobber).unwrap().vel = Vec2::new(0.0, by);
            if actors.get(bobber).unwrap().pos.y < 30.0 {
                actors.get_mut(bobber).unwrap().pos.y = 30.0;
            } else if actors.get(bobber).unwrap().pos.y > 44.0 {
                actors.get_mut(bobber).unwrap().pos.y = 44.0;
            }

            let sx = world.solids.get(sweeper).unwrap().pos.x;
            if sx > 66 {
                world.solids.set_velocity(sweeper, Vec2::new(-1.0, 0.0));
            } else if sx < 20 {
                world.solids.set_velocity(sweeper, Vec2::new(1.0, 0.0));
            }

            actors.sense(world, 1.0, rng);
            world.simulate_materials(tick, 0.0, &bubbles);
            world.step_solids(actors);
            actors.step(world, &[], 1000.0 / 60.0);
            world.emit_actor_waves(actors, tick);
            if tick % 10 == 0 {
                world.emit_carve_wave(Vec2::new(48.0, 38.0), 6.0);
                world.emit_impact_wave(Vec2::new(48.0, 35.0), 32.0, 4.0);
            }
        };

        // Warm up caches (terrain dirty/regions, actor pools, moving solid buffers, weather probes).
        for tick in 0..16u64 {
            step_all(&mut world, &mut actors, &mut weather, &mut rng, tick);
        }
        assert!(!world.waves.is_empty(), "steady-state triggers must actively emit waves");

        let before = alloc_count();
        for tick in 16..76u64 {
            step_all(&mut world, &mut actors, &mut weather, &mut rng, tick);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "automatic wave triggers allocated {} times in steady state", after - before);
    }
}
